//! JSON-RPC client for `codex app-server` over stdio.
//!
//! One app-server process is shared by every agent thread in a project (rate
//! limits are account-wide anyway). Incoming traffic is demultiplexed by
//! `threadId` into per-thread unbounded channels so no agent loop can miss an
//! event because another one is slow.

use super::protocol::*;
use anyhow::{anyhow, bail, Context, Result};
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

/// Everything the server sends that is not a response to one of our requests.
#[derive(Debug, Clone)]
pub enum ServerEvent {
    Notification { method: String, params: Value },
    /// Server → client request; answer with [`CodexAppServer::respond`].
    Request { id: RequestId, method: String, params: Value },
    Stderr(String),
    TextProgressDropped { turn_id: String, item_id: String },
    Exited(Option<i32>),
}

impl ServerEvent {
    fn disposable(&self) -> bool {
        matches!(self, Self::Stderr(_)) || matches!(self, Self::Notification { method, .. } if matches!(
            method.as_str(), method::COMMAND_OUTPUT_DELTA | method::REASONING_SUMMARY_DELTA
                | method::MCP_TOOL_CALL_PROGRESS | method::TURN_PLAN_UPDATED | method::TURN_DIFF_UPDATED
                | "item/fileChange/outputDelta" | "item/reasoning/textDelta"
        ))
    }
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            ServerEvent::Notification { params, .. } | ServerEvent::Request { params, .. } => {
                params.get("threadId").and_then(Value::as_str)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SpawnOptions {
    /// Path to `codex.exe` (resolved from PATH when `None`).
    pub codex_path: Option<PathBuf>,
    pub cwd: PathBuf,
    /// Extra `-c key=value` overrides passed on the command line.
    pub config_overrides: Vec<(String, String)>,
    pub env: Vec<(String, String)>,
    pub request_timeout: Duration,
    /// Start the app-server through another program instead of `codex app-server` — a remote
    /// runner's `ssh -T … host <codex app-server>` (JSON-RPC over that session's stdio;
    /// `config_overrides` are then part of the remote command, see `crate::remote`).
    pub launcher: Option<(PathBuf, Vec<String>)>,
}

impl SpawnOptions {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            codex_path: None,
            cwd: cwd.into(),
            config_overrides: vec![],
            env: vec![],
            request_timeout: Duration::from_secs(120),
            launcher: None,
        }
    }
}

// GUI applications may inherit a soft limit of just 256 files. Each active
// agent needs pipes, sockets and locks. Change only the local child, without
// changing the desktop, the login session, or the configured hard limit.
#[cfg(unix)]
fn worker_file_limit(cmd: &mut tokio::process::Command) {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: getrlimit writes one initialized rlimit. The pre-exec closure
    // performs only the setrlimit syscall with a captured plain value.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 { return; }
        let requested = limit.rlim_max.min(8192);
        if requested <= limit.rlim_cur { return; }
        limit.rlim_cur = requested;
        cmd.pre_exec(move || {
            // A restricted launcher may decline an increase. Keep its limit
            // and allow the normal resource wait to handle pressure.
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            Ok(())
        });
    }
}

type Pending = Arc<Mutex<HashMap<RequestId, oneshot::Sender<Result<Value, JsonRpcError>>>>>;
struct ThreadSubscription {
    tx: mpsc::Sender<ServerEvent>,
    last_gap: Option<(String, String)>,
}

impl ThreadSubscription {
    fn deliver(&mut self, event: &ServerEvent) -> bool {
        if self.tx.capacity() < 32 {
            if event.disposable() {
                return true;
            }
            if let ServerEvent::Notification { method, params } = event {
                if method == method::AGENT_MESSAGE_DELTA {
                    if let (Some(turn), Some(item)) = (params["turnId"].as_str(), params["itemId"].as_str()) {
                        let already_reported = self.last_gap.as_ref()
                            .is_some_and(|(previous_turn, previous_item)| previous_turn == turn && previous_item == item);
                        if already_reported {
                            return true;
                        }
                        let gap = ServerEvent::TextProgressDropped {
                            turn_id: turn.to_owned(),
                            item_id: item.to_owned(),
                        };
                        self.last_gap = Some((turn.to_owned(), item.to_owned()));
                        return self.tx.try_send(gap).is_ok();
                    }
                }
            }
        }
        // Final messages, approvals, actions, and terminal events retain
        // ordering. If those overwhelm the queue we still fail closed.
        self.tx.try_send(event.clone()).is_ok()
    }
}

type ThreadSubs = Arc<Mutex<HashMap<String, ThreadSubscription>>>;

pub struct CodexAppServer {
    out: mpsc::Sender<(String,tokio::sync::OwnedSemaphorePermit)>,
    urgent: mpsc::Sender<String>,
    bytes: Arc<tokio::sync::Semaphore>,
    receipts:std::sync::OnceLock<(crate::db::Db,String)>,
    pending: Pending,
    next_id: AtomicI64,
    thread_subs: ThreadSubs,
    global_subs: Arc<Mutex<Vec<mpsc::Sender<ServerEvent>>>>,
    alive: Arc<AtomicBool>,
    request_timeout: Duration,
    child: Mutex<Option<tokio::process::Child>>,
}

impl CodexAppServer {
    /// Spawn `codex app-server` (hidden console window on Windows) and run the
    /// `initialize` handshake. Auth comes from the user's existing
    /// `codex login` (ChatGPT subscription) — no API keys are handled here.
    pub async fn spawn(opts: SpawnOptions) -> Result<Arc<Self>> {
        let (program, mut cmd) = match &opts.launcher {
            Some((prog, args)) => {
                let mut cmd = studio_proc::tokio_command(prog);
                cmd.args(args);
                (prog.clone(), cmd)
            }
            None => {
                let program = studio_proc::Tool::Codex
                    .resolve(opts.codex_path.as_deref())
                    .ok_or_else(|| anyhow!("codex executable not found; install the Codex CLI and run `codex login`"))?;
                let mut cmd = studio_proc::tokio_command(&program);
                cmd.arg("app-server");
                for (k, v) in &opts.config_overrides {
                    cmd.arg("-c").arg(format!("{k}={v}"));
                }
                (program, cmd)
            }
        };
        #[cfg(unix)]
        if opts.launcher.is_none() {
            worker_file_limit(&mut cmd);
        }
        cmd.current_dir(&opts.cwd)
            .envs(opts.env.iter().cloned())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawning {} app-server", program.display()))?;
        let stdin = child.stdin.take().context("stdin")?;
        let stdout = child.stdout.take().context("stdout")?;
        let stderr = child.stderr.take().context("stderr")?;
        let server = Self::connect_io(stdout, stdin, opts.request_timeout);
        {
            let s = server.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    s.broadcast_global(ServerEvent::Stderr(line));
                }
            });
        }
        *server.child.lock() = Some(child);
        server.initialize().await?;
        Ok(server)
    }

    /// Attach to an arbitrary reader/writer pair (used by tests with an
    /// in-memory fake server). Does not perform the handshake.
    pub fn connect_io<R, W>(reader: R, writer: W, request_timeout: Duration) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (out_tx, mut out_rx) = mpsc::channel::<(String,tokio::sync::OwnedSemaphorePermit)>(128);
        let (urgent,mut replies)=mpsc::channel::<String>(64);
        let server = Arc::new(Self {
            out: out_tx, urgent, bytes:Arc::new(tokio::sync::Semaphore::new(16*1024*1024)),
            receipts:Default::default(),
            pending: Default::default(),
            next_id: AtomicI64::new(1),
            thread_subs: Default::default(),
            global_subs: Default::default(),
            alive: Arc::new(AtomicBool::new(true)),
            request_timeout,
            child: Mutex::new(None),
        });

        // writer task
        tokio::spawn(async move {
            let mut w = writer;
            loop {
                let line=tokio::select!{
                    biased;
                    Some(line)=replies.recv()=>line,
                    Some((line,_permit))=out_rx.recv()=>line,
                    else=>break,
                };
                if w.write_all(line.as_bytes()).await.is_err()
                    || w.write_all(b"\n").await.is_err()
                    || w.flush().await.is_err()
                {
                    break;
                }
            }
        });

        // reader task
        let s = server.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) if line.trim().is_empty() => continue,
                    Ok(Some(line)) => s.dispatch(&line),
                    Ok(None) | Err(_) => break,
                }
            }
            s.alive.store(false, Ordering::SeqCst);
            let code = match s.child.lock().as_mut() {
                Some(c) => c.try_wait().ok().flatten().and_then(|st| st.code()),
                None => None,
            };
            // fail all in-flight requests
            for (_, tx) in s.pending.lock().drain() {
                let _ = tx.send(Err(JsonRpcError {
                    code: -32000,
                    message: "codex app-server exited".into(),
                    data: None,
                }));
            }
            let ev = ServerEvent::Exited(code);
            for sub in s.thread_subs.lock().drain().map(|(_,v)|v) {
                let _ = sub.tx.try_send(ev.clone());
            }
            s.broadcast_global(ev);
        });
        server
    }

    fn dispatch(&self, line: &str) {
        let msg = match Incoming::parse(line) {
            Ok(m) => m,
            Err(e) => {
                self.broadcast_global(ServerEvent::Stderr(format!("unparseable line ({e}): {line}")));
                return;
            }
        };
        match msg {
            Incoming::Response { id, result } => {
                if let Some(tx) = self.pending.lock().remove(&id) {
                    let _ = tx.send(Ok(result));
                }
            }
            Incoming::Error { id, error } => {
                if let Some(tx) = self.pending.lock().remove(&id) {
                    let _ = tx.send(Err(error));
                }
            }
            Incoming::Notification { method, params } => {
                self.route(ServerEvent::Notification { method, params })
            }
            Incoming::Request { id, method, params } => {
                self.route(ServerEvent::Request { id, method, params })
            }
        }
    }

    pub(crate) fn journal(&self,db:crate::db::Db) {
        let _=self.receipts.set((db,format!("{}-{}-{:?}",std::process::id(),crate::db::now_ms(),self.child_pid())));
    }
    // Record only digests. No arguments, tokens, source code, prompts or
    // provider responses may be recovered through a diagnostic export.
    fn persist(&self,kind:&str,subject:&str,value:&Value)->Result<()>{
        let Some((db,session))=self.receipts.get() else{return Ok(())};
        use sha2::{Digest,Sha256};
        let hash=|input:&[u8]|Sha256::digest(input).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let subject=hash(subject.as_bytes());
        let digest=hash(&serde_json::to_vec(value)?);
        db.with(|c|c.execute("INSERT OR IGNORE INTO transport_receipts_v2(at_ms,session,kind,subject,digest) VALUES(?,?,?,?,?)",
          rusqlite::params![crate::db::now_ms(),session,kind,subject,digest]))?;
        Ok(())
    }

    fn route(&self, ev: ServerEvent) {
        let receipt=match &ev{
            ServerEvent::Notification{method,params} if matches!(method.as_str(),"turn/completed"|"error")=>
                self.persist(method,params.pointer("/turn/id").or_else(||params.get("turnId")).and_then(Value::as_str).or_else(||ev.thread_id()).unwrap_or("unknown"),params),
            ServerEvent::Request{id,params,..}=>self.persist("request",&id.to_string(),params),
            _=>Ok(())
        };
        if let Err(e)=receipt{
            tracing::error!("Could not save critical agent event: {e}");
            if let ServerEvent::Request{id,method,..}=&ev{
                let _=self.urgent.try_send(encode_response(id,&decline_response(method)));
                return
            }
            // Always allow the active consumer to checkpoint the terminal
            // result, even if the secondary diagnostic store is unavailable.
        }
        let mut delivered = false;
        if let Some(tid) = ev.thread_id() {
            let mut subs = self.thread_subs.lock();
            if let Some(sub) = subs.get_mut(tid) {
                delivered = sub.deliver(&ev);
                if !delivered {
                    subs.remove(tid);
                }
            }
        }
        // Unclaimed server requests must still be answered or the turn hangs.
        if let ServerEvent::Request { id, method, .. } = &ev {
            if !delivered {
                let decline = decline_response(method);
                tracing::warn!(%method, "no subscriber for server request; declining");
                self.respond(id, &decline);
            }
        }
        self.broadcast_global(ev);
    }

    fn broadcast_global(&self, ev: ServerEvent) {
        // Global observers feed timeline and usage displays. A slow SQLite
        // write must not detach the observer for the lifetime of the worker.
        // Leave headroom for control events. Per-turn delivery and durable
        // terminal receipts are independent of this bounded display channel.
        let priority = match &ev {
            ServerEvent::Notification { method, .. } => matches!(method.as_str(),
                method::TURN_STARTED | method::TURN_COMPLETED | method::ERROR
                | method::ACCOUNT_LOGIN_COMPLETED | method::ACCOUNT_RATE_LIMITS_UPDATED),
            ServerEvent::Stderr(_) => false,
            _ => true,
        };
        self.global_subs.lock().retain(|tx| {
            if tx.is_closed() { return false; }
            if !priority && tx.capacity() <= 32 { return true; }
            !matches!(tx.try_send(ev.clone()), Err(mpsc::error::TrySendError::Closed(_)))
        });
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Every event (all threads) — used by the UI's JSON-RPC event stream.
    pub fn subscribe_all(&self) -> mpsc::Receiver<ServerEvent> {
        let (tx, rx) = mpsc::channel(256);
        self.global_subs.lock().push(tx);
        rx
    }

    /// Events for one thread (notifications + server requests).
    pub fn subscribe_thread(&self, thread_id: &str) -> mpsc::Receiver<ServerEvent> {
        let (tx, rx) = mpsc::channel(256);
        self.thread_subs.lock().insert(thread_id.to_owned(), ThreadSubscription { tx, last_gap: None });
        rx
    }

    /// Release the server subscription as well as the local event route.
    /// A replacement subscription closes the old receiver. Its delayed Drop
    /// must never detach the new owner. Queue synchronously before a resume.
    pub(super) fn release_thread(&self, thread_id: &str, rx: &mpsc::Receiver<ServerEvent>) {
        let mut subs = self.thread_subs.lock();
        if rx.is_closed() || subs.remove(thread_id).is_none() || !self.is_alive() {
            return;
        }
        // No pending waiter for this best-effort cleanup. Unsubscribe leaves
        // the recorded thread and its history available for thread/resume.
        let id = RequestId::Integer(self.next_id.fetch_add(1, Ordering::SeqCst));
        let _ = self.enqueue(encode_request(&id, "thread/unsubscribe", &serde_json::json!({"threadId":thread_id})));
    }

    pub async fn request_value(&self, method: &str, params: Value) -> Result<Value> {
        if !self.is_alive() {
            bail!("codex app-server is not running");
        }
        let id = RequestId::Integer(self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        {
            let mut outstanding=self.pending.lock();
            if outstanding.len()>=256 {bail!("Agent request capacity reached")}
            outstanding.insert(id.clone(),tx);
        }
        struct PendingGuard<'a>(&'a Pending,RequestId);
        impl Drop for PendingGuard<'_>{fn drop(&mut self){self.0.lock().remove(&self.1);}}
        let _guard=PendingGuard(&self.pending,id.clone());
        let line=encode_request(&id,method,&params);
        if method=="turn/interrupt" {self.urgent.try_send(line).map_err(|_|anyhow!("Agent control queue unavailable"))?;}
        else { self.enqueue(line)?; }
        match tokio::time::timeout(self.request_timeout, rx).await {
            Err(_) => {
                self.pending.lock().remove(&id);
                bail!("{method} timed out after {:?}", self.request_timeout)
            }
            Ok(Err(_)) => bail!("{method}: response channel dropped"),
            Ok(Ok(Err(e))) => bail!("{method} failed ({}): {}", e.code, e.message),
            Ok(Ok(Ok(v))) => Ok(v),
        }
    }

    pub async fn request<P: Serialize, R: DeserializeOwned>(&self, method: &str, params: &P) -> Result<R> {
        let v = self.request_value(method, serde_json::to_value(params)?).await?;
        serde_json::from_value(v).with_context(|| format!("decoding {method} response"))
    }

    fn enqueue(&self,line:String)->Result<()> {
        let size=u32::try_from(line.len())?;
        let permit=self.bytes.clone().try_acquire_many_owned(size).map_err(|_|anyhow!("Agent request byte budget exhausted"))?;
        self.out.try_send((line,permit)).map_err(|_|anyhow!("Agent request queue unavailable"))
    }
    pub fn child_pid(&self)->Option<u32>{self.child.lock().as_ref().and_then(|c|c.id())}
    pub fn notify(&self, method: &str, params: Option<&Value>) {
        if let Err(e)=self.enqueue(encode_notification(method,params)){tracing::warn!("Agent notification deferred: {e}")}
    }

    pub fn respond(&self, id: &RequestId, result: &Value) {
        if let Err(e)=self.persist("response",&id.to_string(),result) {
            tracing::error!("Cannot durably acknowledge this request: {e}");
            let _=self.urgent.try_send(encode_response(id,&serde_json::json!({"decision":"decline"})));
            return
        }
        if self.urgent.try_send(encode_response(id,result)).is_err(){
            tracing::error!("Agent control queue unavailable. Awaiting the existing turn watchdog.");
            self.alive.store(false,Ordering::SeqCst);
        }
    }

    pub async fn initialize(&self) -> Result<Value> {
        let params = InitializeParams {
            client_info: ClientInfo {
                name: "gamedev_agent_studio".into(),
                title: Some("MAGS".into()),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            capabilities: Some(InitializeCapabilities { experimental_api: false }),
        };
        let v = self.request_value(method::INITIALIZE, serde_json::to_value(params)?).await?;
        self.notify(method::INITIALIZED, None);
        Ok(v)
    }

    pub async fn thread_start(&self, p: &ThreadStartParams) -> Result<ThreadStartResponse> {
        self.request(method::THREAD_START, p).await
    }

    pub async fn thread_resume(&self, thread_id: &str) -> Result<Value> {
        self.request(method::THREAD_RESUME, &ThreadResumeParams { thread_id: thread_id.into() }).await
    }

    pub async fn thread_revert(&self, thread_id: &str, before_turn_id: &str) -> Result<Value> {
        self.request(
            method::THREAD_REVERT,
            &ThreadRevertParams { thread_id: thread_id.into(), before_turn_id: before_turn_id.into() },
        )
        .await
    }

    pub async fn thread_compact(&self, thread_id: &str) -> Result<Value> {
        self.request(method::THREAD_COMPACT_START, &ThreadCompactStartParams { thread_id: thread_id.into() })
            .await
    }

    pub async fn turn_start(&self, p: &TurnStartParams) -> Result<TurnStartResponse> {
        self.request(method::TURN_START, p).await
    }

    pub async fn turn_steer(&self, thread_id: &str, turn_id: &str, text: &str) -> Result<Value> {
        self.request(
            method::TURN_STEER,
            &TurnSteerParams { thread_id: thread_id.into(), input: vec![UserInput::text(text)], expected_turn_id: turn_id.into() },
        )
        .await
    }

    pub async fn turn_interrupt(&self, thread_id: &str, turn_id: &str) -> Result<Value> {
        self.request(
            method::TURN_INTERRUPT,
            &TurnInterruptParams { thread_id: thread_id.into(), turn_id: turn_id.into() },
        )
        .await
    }

    pub async fn rate_limits(&self) -> Result<Value> {
        self.request_value(method::ACCOUNT_RATE_LIMITS_READ, Value::Null).await
    }

    pub async fn account(&self) -> Result<Value> {
        self.request_value(method::ACCOUNT_READ, serde_json::json!({})).await
    }

    pub async fn account_state(&self) -> Result<AccountState> {
        Ok(AccountState::from_value(&self.account().await?))
    }

    /// Start the ChatGPT browser sign-in (subscription auth). Open `auth_url`
    /// and wait for `account/login/completed` on [`Self::subscribe_all`].
    pub async fn login_chatgpt(&self) -> Result<ChatGptLogin> {
        let v = self.request_value(method::ACCOUNT_LOGIN_START, serde_json::json!({ "type": "chatgpt" })).await?;
        serde_json::from_value(v).context("decoding account/login/start response")
    }

    pub async fn login_cancel(&self, login_id: &str) -> Result<Value> {
        self.request_value(method::ACCOUNT_LOGIN_CANCEL, serde_json::json!({ "loginId": login_id })).await
    }

    pub async fn windows_sandbox_readiness(&self) -> Result<WindowsSandboxReadiness> {
        let v = self.request_value(method::WINDOWS_SANDBOX_READINESS, Value::Null).await?;
        serde_json::from_value(v.get("status").cloned().unwrap_or(Value::Null)).context("decoding windowsSandbox/readiness")
    }

    /// Completion arrives as `windowsSandbox/setupCompleted`.
    pub async fn windows_sandbox_setup(&self, mode: WindowsSandboxSetupMode, cwd: Option<&std::path::Path>) -> Result<Value> {
        self.request_value(method::WINDOWS_SANDBOX_SETUP_START, serde_json::json!({ "mode": mode, "cwd": cwd })).await
    }

    /// `model/list`, following `nextCursor` (bounded) so every page of the catalog is returned.
    pub async fn models(&self) -> Result<Vec<ModelInfo>> {
        let mut out: Vec<ModelInfo> = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let params = match &cursor {
                Some(c) => serde_json::json!({ "cursor": c }),
                None => serde_json::json!({}),
            };
            let v = self.request_value(method::MODEL_LIST, params).await?;
            let page: Vec<ModelInfo> = serde_json::from_value(v.get("data").cloned().unwrap_or_else(|| serde_json::json!([]))).unwrap_or_default();
            out.extend(page);
            match v.get("nextCursor").and_then(Value::as_str) {
                Some(c) if !c.is_empty() && cursor.as_deref() != Some(c) => cursor = Some(c.to_owned()),
                _ => break,
            }
        }
        Ok(out)
    }

    /// `thread/fork`: a new thread with the history of `p.thread_id` through `p.last_turn_id`.
    pub async fn thread_fork(&self, p: &ThreadForkParams) -> Result<ThreadForkResponse> {
        self.request(method::THREAD_FORK, p).await
    }

    /// Extra skill roots for this app-server (e.g. the main project's `.agents/skills`, so agents
    /// in git worktrees see skills that are not committed yet).
    pub async fn skills_extra_roots_set(&self, roots: &[std::path::PathBuf]) -> Result<Value> {
        self.request_value(method::SKILLS_EXTRA_ROOTS_SET, serde_json::json!({ "extraRoots": roots })).await
    }

    /// Names of the skills Codex sees for `cwd` (forces a re-scan).
    pub async fn skills_list(&self, cwd: &std::path::Path) -> Result<Vec<String>> {
        let v = self.request_value(method::SKILLS_LIST, serde_json::json!({ "cwds": [cwd], "forceReload": true })).await?;
        Ok(v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|e| e["skills"].as_array().cloned().unwrap_or_default())
            .filter(|s| s["enabled"].as_bool().unwrap_or(true))
            .filter_map(|s| s["name"].as_str().map(String::from))
            .collect())
    }

    pub async fn shutdown(&self) {
        let child = self.child.lock().take();
        if let Some(mut c) = child {
            let _ = c.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(5), c.wait()).await;
        }
    }
}

#[cfg(any(test, all(debug_assertions, feature = "quick-compile-lab")))]
pub(crate) mod fake {
    //! Minimal scripted app-server for tests.
    use super::*;
    use tokio::io::DuplexStream;

    pub struct FakeServer {
        pub lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<DuplexStream>>>,
        pub w: tokio::io::WriteHalf<DuplexStream>,
    }

    impl FakeServer {
        pub async fn recv_raw(&mut self) -> Value {
            let line = self.lines.next_line().await.unwrap().unwrap();
            serde_json::from_str(&line).unwrap()
        }
        pub async fn recv(&mut self) -> Value {
            loop {
                let msg = self.recv_raw().await;
                if msg["method"] != "thread/unsubscribe" { return msg; }
                assert!(msg["params"]["threadId"].as_str().is_some_and(|s| !s.is_empty()));
                self.reply(&msg,serde_json::json!({"status":"unsubscribed"})).await;
            }
        }
        pub async fn send(&mut self, v: Value) {
            self.w.write_all(v.to_string().as_bytes()).await.unwrap();
            self.w.write_all(b"\n").await.unwrap();
            self.w.flush().await.unwrap();
        }
        pub async fn reply(&mut self, req: &Value, result: Value) {
            self.send(serde_json::json!({"id": req["id"], "result": result})).await;
        }
    }

    pub fn pair() -> (Arc<CodexAppServer>, FakeServer) {
        let (client_io, server_io) = tokio::io::duplex(1 << 20);
        let (cr, cw) = tokio::io::split(client_io);
        let (sr, sw) = tokio::io::split(server_io);
        let client = CodexAppServer::connect_io(cr, cw, Duration::from_secs(5));
        (client, FakeServer { lines: BufReader::new(sr).lines(), w: sw })
    }
}

#[cfg(test)]
mod tests {
    use super::fake::pair;
    use super::*;

    #[tokio::test]
    async fn terminal_and_control_receipts_are_durable_and_redacted() {
        let (client,_)=pair();
        let db=crate::db::Db::open_in_memory().unwrap();
        client.journal(db.clone());
        for _ in 0..2{
            client.route(ServerEvent::Notification{method:"turn/completed".into(),params:serde_json::json!({"turn":{"id":"private"},"threadId":"secret"})});
        }
        client.respond(&RequestId::Integer(91),&serde_json::json!({"decision":"secret"}));
        let (count,leaks)=db.with(|c|c.query_row("SELECT count(*),sum(subject LIKE '%private%' OR digest LIKE '%secret%') FROM transport_receipts_v2",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))).unwrap();
        assert_eq!((count,leaks),(2,0));
    }
    #[tokio::test]
    async fn global_timeline_recovers_after_full_queue_without_detaching() {
        let (client, _server) = pair();
        let mut observer = client.subscribe_all();
        let event = |m: &str| ServerEvent::Notification {
            method: m.into(), params: serde_json::json!({"threadId":"T"}),
        };
        for _ in 0..1024 { client.broadcast_global(event("item/completed")); }
        assert!(observer.capacity() >= 32);
        client.broadcast_global(event(method::ACCOUNT_RATE_LIMITS_UPDATED));
        for _ in 0..300 { client.broadcast_global(event(method::TURN_COMPLETED)); }
        let mut usage = false;
        while let Ok(ev) = observer.try_recv() {
            usage |= matches!(ev, ServerEvent::Notification { method, .. } if method == method::ACCOUNT_RATE_LIMITS_UPDATED);
        }
        assert!(usage && !observer.is_closed());
        client.broadcast_global(event(method::TURN_STARTED));
        assert!(matches!(observer.try_recv(), Ok(ServerEvent::Notification { method, .. }) if method == method::TURN_STARTED));
        drop(observer);
        client.broadcast_global(event("item/completed"));
        assert!(client.global_subs.lock().is_empty());
    }

    #[tokio::test]
    async fn progress_flood_preserves_terminal_capacity() {
        let (client,_server)=pair();
        let mut slow=client.subscribe_thread("T");
        let event=|m:&str|ServerEvent::Notification{method:m.to_owned(),params:serde_json::json!({"threadId":"T"})};
        for _ in 0..10000{client.route(event("item/commandExecution/outputDelta"))}
        assert!(slow.capacity()>=31);
        client.route(event("turn/completed"));
        let mut count=0;
        while let Ok(ev)=slow.try_recv(){if matches!(ev,ServerEvent::Notification{method,..} if method=="turn/completed"){count+=1;}}
        assert_eq!(count,1);
    }

    #[tokio::test]
    async fn text_flood_preserves_full_message_and_completion() {
        let (client, _server) = pair();
        let mut slow = client.subscribe_thread("T");
        let event = |method: &str| ServerEvent::Notification {
            method: method.to_owned(),
            params: serde_json::json!({"threadId":"T","turnId":"turn","itemId":"message"}),
        };
        for _ in 0..10_000 {
            client.route(event(method::AGENT_MESSAGE_DELTA));
        }
        client.route(event(method::ITEM_COMPLETED));
        client.route(event(method::TURN_COMPLETED));
        let mut tail = vec![];
        while let Ok(event) = slow.try_recv() {
            match event {
                ServerEvent::TextProgressDropped { turn_id, item_id } => {
                    assert_eq!(turn_id, "turn");
                    assert_eq!(item_id, "message");
                    tail.push("gap".to_owned());
                }
                ServerEvent::Notification { method, .. } if method != method::AGENT_MESSAGE_DELTA => tail.push(method),
                _ => {}
            }
        }
        assert_eq!(tail, ["gap", method::ITEM_COMPLETED, method::TURN_COMPLETED]);
        assert!(!slow.is_closed());
    }

    #[tokio::test]
    async fn releasing_threads_does_not_evict_a_replacement_or_keep_waiters() {
        let (client,mut fake)=pair();
        for i in 0..300 {
            let id=format!("thread-{i}");
            let old=client.subscribe_thread(&id);
            let new=client.subscribe_thread(&id);
            client.release_thread(&id,&old);
            assert!(!new.is_closed());
            client.release_thread(&id,&new);
            let request=fake.recv_raw().await;
            assert_eq!(request["method"],"thread/unsubscribe");
            assert_eq!(request["params"]["threadId"],id);
        }
        assert!(client.thread_subs.lock().is_empty());
        assert!(client.pending.lock().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_limit_only_raises_soft_capacity() {
        let mut cmd=tokio::process::Command::new("/bin/sh");
        cmd.args(["-c","ulimit -n"]);
        worker_file_limit(&mut cmd);
        let out=cmd.output().await.unwrap();
        let reported=String::from_utf8(out.stdout).unwrap();
        let mut old=libc::rlimit{rlim_cur:0,rlim_max:0};
        assert_eq!(unsafe{libc::getrlimit(libc::RLIMIT_NOFILE,&mut old)},0);
        assert!(reported.trim()=="unlimited" || reported.trim().parse::<u64>().unwrap()>=old.rlim_max.min(8192) as u64);
    }

    #[tokio::test]
    async fn request_response_and_thread_routing() {
        let (client, mut fake) = pair();
        let c = client.clone();
        let h = tokio::spawn(async move { c.initialize().await.unwrap() });
        let req = fake.recv().await;
        assert_eq!(req["method"], "initialize");
        assert_eq!(req["params"]["clientInfo"]["name"], "gamedev_agent_studio");
        assert!(req.get("jsonrpc").is_none());
        fake.reply(&req, serde_json::json!({"userAgent":"x"})).await;
        h.await.unwrap();
        assert_eq!(fake.recv().await["method"], "initialized");

        let mut t1 = client.subscribe_thread("t1");
        let mut all = client.subscribe_all();
        fake.send(serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"t1","turnId":"u","itemId":"i","delta":"hi"}})).await;
        match t1.recv().await.unwrap() {
            ServerEvent::Notification { method, .. } => assert_eq!(method, "item/agentMessage/delta"),
            e => panic!("{e:?}"),
        }
        assert!(matches!(all.recv().await.unwrap(), ServerEvent::Notification { .. }));
    }

    #[tokio::test]
    async fn unclaimed_approval_is_declined() {
        let (_client, mut fake) = pair();
        fake.send(serde_json::json!({"id":77,"method":"item/fileChange/requestApproval","params":{"threadId":"nobody","turnId":"u","itemId":"i","startedAtMs":0}})).await;
        let resp = fake.recv().await;
        assert_eq!(resp["id"], 77);
        assert_eq!(resp["result"]["decision"], "decline");
    }

    #[tokio::test]
    async fn rpc_error_surfaces() {
        let (client, mut fake) = pair();
        let c = client.clone();
        let h = tokio::spawn(async move { c.thread_compact("t").await });
        let req = fake.recv().await;
        assert_eq!(req["method"], "thread/compact/start");
        fake.send(serde_json::json!({"id": req["id"], "error": {"code": -32601, "message":"nope"}})).await;
        let err = h.await.unwrap().unwrap_err().to_string();
        assert!(err.contains("nope"), "{err}");
    }
}
