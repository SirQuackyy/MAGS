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
    Exited(Option<i32>),
}

impl ServerEvent {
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
type ThreadSubs = Arc<Mutex<HashMap<String, mpsc::UnboundedSender<ServerEvent>>>>;

pub struct CodexAppServer {
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    next_id: AtomicI64,
    thread_subs: ThreadSubs,
    global_subs: Arc<Mutex<Vec<mpsc::UnboundedSender<ServerEvent>>>>,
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
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let server = Arc::new(Self {
            out: out_tx,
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
            while let Some(line) = out_rx.recv().await {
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
            for sub in s.thread_subs.lock().values() {
                let _ = sub.send(ev.clone());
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

    fn route(&self, ev: ServerEvent) {
        let mut delivered = false;
        if let Some(tid) = ev.thread_id() {
            let mut subs = self.thread_subs.lock();
            if let Some(tx) = subs.get(tid) {
                if tx.send(ev.clone()).is_ok() {
                    delivered = true;
                } else {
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
        self.global_subs.lock().retain(|tx| tx.send(ev.clone()).is_ok());
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Every event (all threads) — used by the UI's JSON-RPC event stream.
    pub fn subscribe_all(&self) -> mpsc::UnboundedReceiver<ServerEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.global_subs.lock().push(tx);
        rx
    }

    /// Events for one thread (notifications + server requests).
    pub fn subscribe_thread(&self, thread_id: &str) -> mpsc::UnboundedReceiver<ServerEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.thread_subs.lock().insert(thread_id.to_owned(), tx);
        rx
    }

    /// Release the server subscription as well as the local event route.
    /// A replacement subscription closes the old receiver. Its delayed Drop
    /// must never detach the new owner. Queue synchronously before a resume.
    pub(super) fn release_thread(&self, thread_id: &str, rx: &mpsc::UnboundedReceiver<ServerEvent>) {
        let mut subs = self.thread_subs.lock();
        if rx.is_closed() || subs.remove(thread_id).is_none() || !self.is_alive() {
            return;
        }
        // No pending waiter for this best-effort cleanup. Unsubscribe leaves
        // the recorded thread and its history available for thread/resume.
        let id = RequestId::Integer(self.next_id.fetch_add(1, Ordering::SeqCst));
        let _ = self.out.send(encode_request(&id, "thread/unsubscribe", &serde_json::json!({"threadId":thread_id})));
    }

    pub async fn request_value(&self, method: &str, params: Value) -> Result<Value> {
        if !self.is_alive() {
            bail!("codex app-server is not running");
        }
        let id = RequestId::Integer(self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id.clone(), tx);
        self.out
            .send(encode_request(&id, method, &params))
            .map_err(|_| anyhow!("app-server stdin closed"))?;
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

    pub fn notify(&self, method: &str, params: Option<&Value>) {
        let _ = self.out.send(encode_notification(method, params));
    }

    pub fn respond(&self, id: &RequestId, result: &Value) {
        let _ = self.out.send(encode_response(id, result));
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
