//! In-Editor chat: the engine side of `crate::editor_chat`.
//!
//! A poller claims `Library/AgentBridge/chat/inbox/*.json` (Unity's Agent Studio window or the
//! studio's Chat tab) and:
//! * **Ask** — a read-only Ideation turn (route `ideation-chat`, so it can run on a local model)
//!   on the conversation's own Codex thread (resumed for follow-ups; restarted with a short
//!   transcript when that fails). The reply streams into `stream/<message>.json`.
//! * **Edit** — a Quick Edit in its own worktree. Its agent text streams into the same file
//!   (tapped from the engine's sink); when the merge queue passes, the reply becomes "ready"
//!   with the diff stats and Apply / Review buttons.
//! * **Apply / Review / Discard** — the existing Quick Edit flows ([`Studio::merge_to_main`],
//!   the diff review, [`Studio::discard`]). Apply is confirmed in the UI before the action is
//!   written.

use super::*;
use crate::editor_chat::{self as ec, ChatActionKind, ChatHistory, ChatMessage, ChatMode, ChatRequest, ChatRole, DiffStat, MsgState, Route as ChatRoute, StreamWriter};
use std::collections::HashMap;
use std::sync::LazyLock;

/// Live writers of Edit replies, by (project root, Quick Edit idea) — idea ids repeat across
/// projects, and the workspace runs several projects' engines in one process (fed from [`tap`]).
type TapKey = (PathBuf, String);
static TAPS: LazyLock<parking_lot::Mutex<HashMap<TapKey, Arc<parking_lot::Mutex<StreamWriter>>>>> = LazyLock::new(Default::default);
fn tap_key(root: &Path, idea: &str) -> TapKey {
    (root.to_path_buf(), idea.to_owned())
}
/// Live writers of Ask replies, by reply id (the poller flushes text that arrived since the
/// last throttled write).
static ASKS: LazyLock<parking_lot::Mutex<HashMap<TapKey, Arc<parking_lot::Mutex<StreamWriter>>>>> = LazyLock::new(Default::default);
/// One `history.json` writer at a time.
static HISTORY: LazyLock<parking_lot::Mutex<()>> = LazyLock::new(Default::default);
/// One Ask turn per conversation at a time (follow-ups queue behind the running answer).
static CONVERSATIONS: LazyLock<parking_lot::Mutex<HashMap<TapKey, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);

/// `meta` key: a running chat Edit (`{conversation, message}`), so a restart can finish it.
fn edit_key(idea: &str) -> String {
    format!("editor-chat-edit:{idea}")
}

/// Called from the engine's sink for every agent text delta.
pub fn tap(root: &Path, idea: Option<&str>, delta: &str) {
    let Some(idea) = idea else { return };
    let w = TAPS.lock().get(&tap_key(root, idea)).cloned();
    if let Some(w) = w {
        let _ = w.lock().push(delta);
    }
}

fn reply_id(user_msg: &str) -> String {
    format!("{user_msg}-r")
}

fn update_history(root: &Path, f: impl FnOnce(&mut ChatHistory)) {
    let _g = HISTORY.lock();
    let mut h = ChatHistory::load(root);
    f(&mut h);
    if let Err(e) = h.save(root) {
        tracing::warn!("editor chat history: {e:#}");
    }
}

fn assistant(id: &str, reply_to: &str, mode: ChatMode, state: MsgState, text: &str) -> ChatMessage {
    ChatMessage { id: id.to_owned(), role: ChatRole::Assistant, mode, text: text.to_owned(), ts: ec::now_ms(), state, reply_to: Some(reply_to.to_owned()), ..Default::default() }
}

fn system(conversation_hint: &str, text: String) -> ChatMessage {
    ChatMessage { id: format!("sys-{}-{}", conversation_hint, ec::now_ms()), role: ChatRole::System, text, ts: ec::now_ms(), state: MsgState::Done, ..Default::default() }
}

impl Studio {
    /// Background task: claims chat requests, finishes Edit replies, purges old files.
    pub(crate) async fn editor_chat_poller(self: Arc<Self>) {
        let root = self.paths.root.clone();
        self.restore_chat_edits();
        let mut tick = tokio::time::interval(Duration::from_millis(400));
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            for req in ec::claim(&root) {
                self.clone().handle_chat(req);
            }
            self.check_chat_edits();
            let asks: Vec<_> = ASKS.lock().iter().filter(|((r, _), _)| *r == root).map(|(_, w)| w.clone()).collect();
            for w in asks {
                let _ = w.lock().flush(false);
            }
            n += 1;
            if n % 9_000 == 1 {
                ec::purge(&root, 3 * 24 * 3_600 * 1_000);
            }
        }
    }

    fn handle_chat(self: Arc<Self>, req: ChatRequest) {
        let root = self.paths.root.clone();
        match ec::route(&req) {
            ChatRoute::Ignore => {}
            ChatRoute::Action(kind) => self.chat_action(&req, kind),
            route @ (ChatRoute::Ask | ChatRoute::Edit) => {
                let mode = if route == ChatRoute::Ask { ChatMode::Ask } else { ChatMode::Edit };
                let user = ChatMessage {
                    id: req.id.clone(),
                    role: ChatRole::User,
                    mode,
                    text: req.text.clone(),
                    ts: ec::now_ms(),
                    state: MsgState::Sent,
                    selection_summary: req.selection.as_ref().filter(|s| !s.is_empty()).map(|s| s.summary()),
                    from: req.from,
                    ..Default::default()
                };
                let rid = reply_id(&req.id);
                let first = if mode == ChatMode::Ask { MsgState::Thinking } else { MsgState::Working };
                update_history(&root, |h| {
                    h.upsert(&req.conversation, user);
                    h.upsert(&req.conversation, assistant(&rid, &req.id, mode, first, ""));
                });
                let mut w = StreamWriter::new(&root, &req.conversation, &rid, first);
                let _ = w.flush(true);
                if mode == ChatMode::Ask {
                    tokio::spawn(async move { self.chat_ask(req, w).await });
                } else {
                    self.chat_edit(req, w);
                }
            }
        }
    }

    async fn chat_ask(self: Arc<Self>, req: ChatRequest, w: StreamWriter) {
        let root = self.paths.root.clone();
        let lock = CONVERSATIONS.lock().entry(tap_key(&root, &req.conversation)).or_default().clone();
        let _turn = lock.lock().await;
        let rid = w.state.id.clone();
        let w = Arc::new(parking_lot::Mutex::new(w));
        ASKS.lock().insert(tap_key(&root, &rid), w.clone());
        let result = self.chat_ask_turn(&req, &w).await;
        ASKS.lock().remove(&tap_key(&root, &rid));
        let mut wl = w.lock();
        let (state, text) = match result {
            Ok(text) => (MsgState::Done, if text.trim().is_empty() { wl.state.text.clone() } else { text }),
            Err(e) => {
                wl.state.error = Some(format!("{e:#}"));
                (MsgState::Error, format!("{}{}Could not answer: {e:#}", wl.state.text, if wl.state.text.is_empty() { "" } else { "\n\n" }))
            }
        };
        wl.set_text(&text);
        wl.set_state(state);
        let _ = wl.flush(true);
        drop(wl);
        update_history(&root, |h| h.upsert(&req.conversation, assistant(&rid, &req.id, ChatMode::Ask, state, &text)));
    }

    /// One Ask turn on the conversation's thread; returns the final answer.
    async fn chat_ask_turn(self: &Arc<Self>, req: &ChatRequest, w: &Arc<parking_lot::Mutex<StreamWriter>>) -> Result<String> {
        let root = self.paths.root.clone();
        let role = Role::IdeationGeneralist;
        let spec = self.spec(role, None, Some("editor-chat"), &root, SandboxMode::ReadOnly, Some(ec::ASK_INSTRUCTIONS));
        let (thread, earlier) = {
            let h = ChatHistory::load(&root);
            let c = h.conversation(&req.conversation);
            let earlier: Vec<ChatMessage> = c
                .map(|c| c.messages.iter().filter(|m| m.id != req.id && m.id != reply_id(&req.id) && m.role != ChatRole::System && !m.text.trim().is_empty()).cloned().collect())
                .unwrap_or_default();
            (c.and_then(|c| c.thread_id.clone()), earlier)
        };
        let mut resumed = false;
        let mut session = match &thread {
            Some(t) => match self.server().await {
                Ok(server) => match AgentSession::resume(server, spec.clone(), t).await {
                    Ok(s) => {
                        resumed = true;
                        s
                    }
                    Err(e) => {
                        tracing::info!("editor chat: thread {t} not resumable ({e:#}); starting a new one");
                        self.new_session(spec).await?
                    }
                },
                Err(e) => return Err(e),
            },
            None => self.new_session(spec).await?,
        };
        if !resumed {
            let tid = session.thread_id.clone();
            update_history(&root, |h| {
                if let Some(c) = h.conversations.iter_mut().find(|c| c.id == req.conversation) {
                    c.thread_id = Some(tid);
                }
            });
        }
        let prompt = ec::ask_prompt(req, if resumed { &[] } else { &earlier });
        let base = self.sink(role, None, Some("editor-chat".into()));
        let w2 = w.clone();
        let sink: Sink = Arc::new(move |e: AgentEvent| {
            if let AgentEvent::Delta { text } = &e {
                let _ = w2.lock().push(text);
            }
            base(e)
        });
        let ctl = self.ctl(sink);
        let out = session.drive(&prompt, None, &ctl).await?;
        if let Some(err) = &out.error {
            if out.final_message.trim().is_empty() {
                bail!("{}", err.message);
            }
        }
        Ok(out.final_message)
    }

    fn chat_edit(self: Arc<Self>, req: ChatRequest, mut w: StreamWriter) {
        let root = self.paths.root.clone();
        let rid = w.state.id.clone();
        match self.start_quick_edit(&ec::edit_prompt(&req), Some(format!("unity:chat:{}", req.id))) {
            Ok(idea) => {
                w.state.idea = Some(idea.clone());
                w.set_text(&format!("Quick Edit {idea} is working in its own worktree — your project is untouched until you apply it.\n\n"));
                let _ = w.flush(true);
                let _ = self.db.meta_set(&edit_key(&idea), &json!({"conversation": req.conversation, "message": rid, "user": req.id}).to_string());
                TAPS.lock().insert(tap_key(&root, &idea), Arc::new(parking_lot::Mutex::new(w)));
                update_history(&root, |h| {
                    if let Some(m) = h.message_mut(&req.conversation, &rid) {
                        m.idea = Some(idea.clone());
                    }
                });
            }
            Err(e) => {
                let text = format!("Could not start the edit: {e:#}");
                w.set_text(&text);
                w.state.error = Some(text.clone());
                w.set_state(MsgState::Error);
                let _ = w.flush(true);
                update_history(&root, |h| h.upsert(&req.conversation, assistant(&rid, &req.id, ChatMode::Edit, MsgState::Error, &text)));
            }
        }
    }

    /// After a restart: re-attach writers for chat Edits that were still running.
    fn restore_chat_edits(&self) {
        let Ok(rows) = self.db.meta_prefixed("editor-chat-edit:") else { return };
        for (k, v) in rows {
            let idea = k.trim_start_matches("editor-chat-edit:").to_owned();
            let v: Value = serde_json::from_str(&v).unwrap_or_default();
            let (Some(conv), Some(msg)) = (v["conversation"].as_str(), v["message"].as_str()) else { continue };
            let mut w = StreamWriter::new(&self.paths.root, conv, msg, MsgState::Working);
            if let Some(s) = ec::read_stream(&self.paths.root, msg) {
                w.set_text(&s.text);
            }
            w.state.idea = Some(idea.clone());
            // Under the TAPS lock: only if the edit is still pending (finishing deletes the meta row
            // before dropping its writer), and never replacing a writer that is already live.
            let mut taps = TAPS.lock();
            if self.db.meta_get(&edit_key(&idea)).ok().flatten().is_some() {
                taps.entry(tap_key(&self.paths.root, &idea)).or_insert_with(|| Arc::new(parking_lot::Mutex::new(w)));
            }
        }
    }

    /// Flush running Edit replies and finish the ones whose Quick Edit is done or failed.
    fn check_chat_edits(&self) {
        let root = self.paths.root.clone();
        let ideas: Vec<(String, Arc<parking_lot::Mutex<StreamWriter>>)> =
            TAPS.lock().iter().filter(|((r, _), _)| *r == root).map(|((_, i), v)| (i.clone(), v.clone())).collect();
        for (idea, w) in ideas {
            let outcome = self.chat_edit_outcome(&idea);
            let mut wl = w.lock();
            let Some((state, note)) = outcome else {
                let _ = wl.flush(false);
                continue;
            };
            let (conv, rid) = (wl.state.conversation.clone(), wl.state.id.clone());
            let user = rid.strip_suffix("-r").unwrap_or(&rid).to_owned();
            let diff = if state == MsgState::Ready { self.feature_diff(&idea).ok() } else { None };
            let stat = diff.as_ref().map(DiffStat::from);
            let mut text = wl.state.text.trim_end().to_owned();
            text += &format!("\n\n{note}");
            if let Some(d) = &diff {
                text += &format!("\n\n**{}**", d.headline());
                for f in d.files.iter().take(12) {
                    text += &format!("\n- `{}` ({}, +{} −{})", f.path, f.status, f.insertions, f.deletions);
                }
                if d.files.len() > 12 {
                    text += &format!("\n- … and {} more", d.files.len() - 12);
                }
            }
            wl.set_text(&text);
            wl.state.diff = stat;
            wl.set_state(state);
            let _ = wl.flush(true);
            drop(wl);
            // meta first, then the writer: a concurrent restore re-checks the meta row under the lock
            let _ = self.db.meta_delete(&edit_key(&idea));
            TAPS.lock().remove(&tap_key(&self.paths.root, &idea));
            let root = self.paths.root.clone();
            update_history(&root, |h| {
                let mut m = assistant(&rid, &user, ChatMode::Edit, state, &text);
                m.idea = Some(idea.clone());
                m.diff = stat;
                h.upsert(&conv, m);
            });
        }
    }

    /// `Some((state, note))` once a chat Edit's Quick Edit finished.
    fn chat_edit_outcome(&self, idea: &str) -> Option<(MsgState, String)> {
        if self.db.meta_get(&format!("merge-done:{idea}")).ok().flatten().is_some() {
            return Some((MsgState::Ready, "Ready — review the diff, then Apply to merge it into your project (Unity re-imports on focus).".into()));
        }
        if self.db.meta_get(&format!("discarded:{idea}")).ok().flatten().is_some() {
            return Some((MsgState::Discarded, "Discarded.".into()));
        }
        self.db.idea(idea).ok().flatten()?;
        let tasks = self.db.tasks(idea).ok()?;
        let running = self.running.lock().iter().any(|(i, _)| i == idea);
        if !running && !tasks.is_empty() && tasks.iter().any(|(t, _, _)| matches!(t.status, TaskStatus::Failed | TaskStatus::Cancelled)) && tasks.iter().all(|(t, _, _)| t.status.is_terminal()) {
            return Some((MsgState::Error, "The edit failed — see the studio's log for the agent's last error; nothing was changed in your project.".into()));
        }
        None
    }

    fn chat_action(self: Arc<Self>, req: &ChatRequest, kind: ChatActionKind) {
        let root = self.paths.root.clone();
        let Some(a) = &req.action else { return };
        let conv = req.conversation.clone();
        let idea = a.idea.clone().unwrap_or_default();
        let note = |this: &Self, state: Option<MsgState>, text: String| {
            update_history(&this.paths.root, |h| {
                if let (Some(s), Some(mid)) = (state, a.message.as_deref()) {
                    if let Some(m) = h.message_mut(&conv, mid) {
                        m.state = s;
                    }
                }
                h.upsert(&conv, system(&conv, text));
            });
        };
        match kind {
            ChatActionKind::NewConversation => update_history(&root, |h| {
                let now = ec::now_ms();
                let c = h.conversation_mut(&conv, if req.text.is_empty() { "New chat" } else { &req.text }, now);
                c.updated_ms = now;
            }),
            ChatActionKind::Apply => match self.merge_to_main(&idea) {
                Ok(msg) => note(&self, Some(MsgState::Applied), format!("Applied {idea}: {msg}. Undo merge is on the studio's feature card.")),
                Err(e) => note(&self, None, format!("Could not apply {idea}: {e:#}")),
            },
            ChatActionKind::Review => match self.feature_diff(&idea) {
                Ok(diff) => {
                    self.emit(StudioEvent::DiffReady { idea: idea.clone(), quick: true, diff });
                    self.toast("Review requested from Unity", &format!("{idea}: the Quick Edit result is open in the studio"));
                    note(&self, None, format!("Opened {idea} in the studio for review."));
                }
                Err(e) => note(&self, None, format!("Could not open {idea}: {e:#}")),
            },
            ChatActionKind::Discard => match self.discard(&idea) {
                Ok(()) => note(&self, Some(MsgState::Discarded), format!("Discarded {idea}.")),
                Err(e) => note(&self, None, format!("Could not discard {idea}: {e:#}")),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::client::fake::{pair, FakeServer};

    async fn fixture() -> (Arc<Studio>, PathBuf, tempfile::TempDir, FakeServer) {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path().to_path_buf();
        std::fs::write(root.join(".gitignore"), "/worktrees/\n/Library/\n/_Staging/\n/.gamedev-studio/\n").unwrap();
        std::fs::create_dir_all(root.join(".gamedev-agent")).unwrap();
        std::fs::write(root.join(".gamedev-agent/GLOBAL_RULES.md"), "rules").unwrap();
        crate::worktree::commit_all(&root, "bundle").unwrap();
        let mut cfg = StudioConfig::default();
        cfg.harness.notifications = false;
        let (tx, _rx) = crate::events::channel();
        std::mem::forget(_rx);
        let studio = Studio::open(&root, cfg, tx).await.unwrap();
        let (client, fake) = pair();
        studio.inject_server(client).await;
        (studio, root, repo, fake)
    }

    async fn wait_for(fake: &mut FakeServer, want: &str) -> Value {
        loop {
            let m = tokio::time::timeout(Duration::from_secs(30), fake.recv()).await.unwrap_or_else(|_| panic!("no {want}"));
            if m["method"] == want {
                return m;
            }
            if m.get("id").is_some() && m.get("method").is_some() {
                fake.reply(&m, json!({})).await;
            }
        }
    }

    async fn wait_until(mut f: impl FnMut() -> bool, what: &str) {
        for _ in 0..600 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    fn reply_of(root: &Path, conv: &str, user: &str) -> Option<ChatMessage> {
        ChatHistory::load(root).conversation(conv)?.messages.iter().find(|m| m.id == reply_id(user)).cloned()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn ask_streams_into_the_mailbox_and_follow_ups_resume_the_thread() {
        let (_studio, root, _repo, mut fake) = fixture().await;
        let ask = |id: &str, text: &str| ChatRequest { id: id.into(), conversation: "c1".into(), mode: ChatMode::Ask, text: text.into(), created_at: ec::now_ms(), ..Default::default() };
        ec::send(&root, &ask("m1", "why is the jump floaty?")).unwrap();

        let ts = wait_for(&mut fake, "thread/start").await;
        assert_eq!(ts["params"]["sandbox"], "read-only", "Ask never writes files");
        assert!(ts["params"]["developerInstructions"].as_str().unwrap().contains("Read-only: do not create, edit or delete files"));
        fake.reply(&ts, json!({"thread": {"id": "th-chat"}, "model": "m"})).await;
        let turn = wait_for(&mut fake, "turn/start").await;
        assert!(turn["params"]["input"][0]["text"].as_str().unwrap().contains("Question from the Unity Editor chat: why is the jump floaty?"));
        fake.reply(&turn, json!({"turn": {"id": "u1", "items": [], "status": "inProgress"}})).await;
        // the reply is visible while it streams
        wait_until(|| reply_of(&root, "c1", "m1").is_some_and(|m| m.state == MsgState::Thinking), "placeholder reply").await;
        fake.send(json!({"method": "item/agentMessage/delta", "params": {"threadId": "th-chat", "turnId": "u1", "itemId": "a", "delta": "Gravity scale "}})).await;
        wait_until(|| ec::read_stream(&root, "m1-r").is_some_and(|s| s.text.contains("Gravity scale")), "streamed text").await;
        fake.send(json!({"method": "item/agentMessage/delta", "params": {"threadId": "th-chat", "turnId": "u1", "itemId": "a", "delta": "is 3."}})).await;
        fake.send(json!({"method": "turn/completed", "params": {"threadId": "th-chat", "turn": {"id": "u1", "items": [], "status": "completed"}}})).await;
        wait_until(|| reply_of(&root, "c1", "m1").is_some_and(|m| m.state == MsgState::Done), "final answer").await;
        assert_eq!(reply_of(&root, "c1", "m1").unwrap().text, "Gravity scale is 3.");
        let s = ec::read_stream(&root, "m1-r").unwrap();
        assert_eq!((s.state, s.text.as_str()), (MsgState::Done, "Gravity scale is 3."));
        assert_eq!(ChatHistory::load(&root).conversation("c1").unwrap().thread_id.as_deref(), Some("th-chat"));

        // follow-up: same conversation → the thread is resumed, not restarted
        ec::send(&root, &ask("m2", "and the fall speed?")).unwrap();
        let resume = wait_for(&mut fake, "thread/resume").await;
        assert_eq!(resume["params"]["threadId"], "th-chat");
        fake.reply(&resume, json!({})).await;
        let turn = wait_for(&mut fake, "turn/start").await;
        let text = turn["params"]["input"][0]["text"].as_str().unwrap();
        assert!(!text.contains("Earlier in this conversation"), "a resumed thread already has the history");
        fake.reply(&turn, json!({"turn": {"id": "u2", "items": [], "status": "inProgress"}})).await;
        fake.send(json!({"method": "item/agentMessage/delta", "params": {"threadId": "th-chat", "turnId": "u2", "itemId": "b", "delta": "Terminal velocity 20."}})).await;
        fake.send(json!({"method": "turn/completed", "params": {"threadId": "th-chat", "turn": {"id": "u2", "items": [], "status": "completed"}}})).await;
        wait_until(|| reply_of(&root, "c1", "m2").is_some_and(|m| m.state == MsgState::Done), "second answer").await;
        let conv = ChatHistory::load(&root).conversation("c1").unwrap().clone();
        assert_eq!(conv.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["m1", "m1-r", "m2", "m2-r"]);
        assert_eq!(conv.title, "why is the jump floaty?");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn edit_replies_stream_and_become_ready_when_the_quick_edit_passes() {
        let (studio, root, _repo, _fake) = fixture().await;
        // an Edit reply whose Quick Edit is running (what chat_edit sets up)
        update_history(&root, |h| {
            h.upsert("c2", ChatMessage { id: "e1".into(), text: "make the jump higher".into(), mode: ChatMode::Edit, ..Default::default() });
            h.upsert("c2", assistant("e1-r", "e1", ChatMode::Edit, MsgState::Working, ""));
        });
        let mut w = StreamWriter::new(&root, "c2", "e1-r", MsgState::Working);
        w.state.idea = Some("idea-0042-jump".into());
        // keyed by the studio's own (canonical) root, like chat_edit does — on macOS / Windows the
        // temp path differs from the canonical one
        let sroot = studio.paths.root.clone();
        TAPS.lock().insert(tap_key(&sroot, "idea-0042-jump"), Arc::new(parking_lot::Mutex::new(w)));
        studio.db.meta_set(&edit_key("idea-0042-jump"), &json!({"conversation": "c2", "message": "e1-r"}).to_string()).unwrap();

        // the engine's sink taps agent text into the reply
        tap(&sroot, Some("idea-0042-jump"), "Raised jumpHeight to 7.");
        tap(&sroot, Some("idea-other"), "ignored");
        tap(&sroot, None, "ignored");
        tap(Path::new("/some/other/project"), Some("idea-0042-jump"), "ignored");
        studio.check_chat_edits();
        assert!(reply_of(&root, "c2", "e1").is_some_and(|m| m.state == MsgState::Working), "still running");
        // the merge queue passed → ready to review/apply
        studio.db.meta_set("merge-done:idea-0042-jump", "1").unwrap();
        // the background poller may get there first — either way the reply turns Ready
        // A late-starting background poller may restore the edit from `meta` right as it finishes;
        // the next check finishes it again — wait until it is Ready *and* forgotten.
        wait_until(
            || {
                studio.check_chat_edits();
                reply_of(&root, "c2", "e1").is_some_and(|m| m.state == MsgState::Ready)
                    && TAPS.lock().get(&tap_key(&sroot, "idea-0042-jump")).is_none()
                    && studio.db.meta_get(&edit_key("idea-0042-jump")).unwrap().is_none()
            },
            "ready + forgotten reply",
        )
        .await;
        let m = reply_of(&root, "c2", "e1").unwrap();
        assert_eq!(m.state, MsgState::Ready);
        assert_eq!(m.idea.as_deref(), Some("idea-0042-jump"));
        assert!(m.text.contains("Raised jumpHeight to 7.") && m.text.contains("Apply"), "{}", m.text);
        assert!(!m.text.contains("ignored"));
        assert_eq!(ec::read_stream(&root, "e1-r").unwrap().state, MsgState::Ready);
        assert!(TAPS.lock().get(&tap_key(&sroot, "idea-0042-jump")).is_none() && studio.db.meta_get(&edit_key("idea-0042-jump")).unwrap().is_none(), "finished edits are forgotten");

        // a broken Apply (nothing to merge) is reported in the conversation, not lost
        let apply = ChatRequest {
            id: "act1".into(),
            conversation: "c2".into(),
            kind: ec::ChatRequestKind::Action,
            action: Some(ec::ChatAction { kind: ChatActionKind::Apply, idea: Some("idea-0042-jump".into()), message: Some("e1-r".into()) }),
            created_at: ec::now_ms(),
            ..Default::default()
        };
        studio.clone().handle_chat(apply);
        let conv = ChatHistory::load(&root).conversation("c2").unwrap().clone();
        let last = conv.messages.last().unwrap();
        assert_eq!(last.role, ChatRole::System);
        assert!(last.text.starts_with("Could not apply idea-0042-jump"), "{}", last.text);
    }
}
