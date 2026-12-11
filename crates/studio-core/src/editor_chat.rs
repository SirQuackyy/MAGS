//! In-Editor chat mailbox (Unity Agent Studio window → Chat tab, and the studio's Chat tab).
//!
//! Plain files under `Library/AgentBridge/chat/` (no sockets, like the rest of the bridge):
//!
//! * `inbox/<id>.json` — a message or an action, written atomically (tmp + rename) by Unity or
//!   by the studio's own Chat tab. The studio claims it by renaming to `<id>.json.taken`.
//! * `stream/<message>.json` — the reply being written: full text so far + a sequence number,
//!   rewritten atomically at most every [`FLUSH_MS`] while the agent streams. Unity polls it.
//! * `history.json` — every conversation (single writer: the studio). Both UIs render it, so
//!   they always show the same conversation.
//!
//! Modes: **Ask** = a read-only answer (no files change), **Edit** = a Quick Edit in its own
//! worktree whose result you review and apply, **Auto** = pick by the wording ([`route`]).
//! Everything that comes from Unity is capped here again (sizes, counts) before it reaches a
//! prompt.

use crate::gitops::DiffSummary;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Stream files are rewritten at most this often while text arrives.
pub const FLUSH_MS: i64 = 200;
pub const MAX_REQUEST_BYTES: u64 = 256 * 1024;
pub const MAX_TEXT_CHARS: usize = 8_000;
pub const MAX_COPIED_CHARS: usize = 4_000;
pub const MAX_CONSOLE: usize = 10;
pub const MAX_OBJECTS: usize = 20;
pub const MAX_COMPONENTS: usize = 16;
pub const MAX_FIELDS: usize = 24;
pub const MAX_VALUE_CHARS: usize = 160;
pub const MAX_ASSETS: usize = 40;
/// Selection block in a prompt (characters).
pub const MAX_SELECTION_PROMPT: usize = 12_000;
/// Reply text kept in a stream file / history message.
pub const MAX_REPLY_CHARS: usize = 60_000;
pub const MAX_CONVERSATIONS: usize = 30;
pub const MAX_MESSAGES: usize = 200;
/// Earlier messages of the conversation included when a thread has to be restarted.
pub const HISTORY_IN_PROMPT: usize = 8;
/// Requests older than this are dropped (stale clicks).
pub const MAX_REQUEST_AGE_MS: i64 = 24 * 60 * 60 * 1000;

pub fn chat_dir(root: &Path) -> PathBuf {
    root.join("Library").join("AgentBridge").join("chat")
}
pub fn inbox_dir(root: &Path) -> PathBuf {
    chat_dir(root).join("inbox")
}
pub fn stream_dir(root: &Path) -> PathBuf {
    chat_dir(root).join("stream")
}
pub fn history_path(root: &Path) -> PathBuf {
    chat_dir(root).join("history.json")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatMode {
    #[default]
    Ask,
    Edit,
    Auto,
}

impl ChatMode {
    pub fn label(self) -> &'static str {
        match self {
            ChatMode::Ask => "Ask",
            ChatMode::Edit => "Edit",
            ChatMode::Auto => "Auto",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatFrom {
    #[default]
    Unity,
    Studio,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FieldInfo {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ComponentInfo {
    #[serde(rename = "type")]
    pub type_name: String,
    pub enabled: Option<bool>,
    pub fields: Vec<FieldInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SelectionObject {
    pub hierarchy_path: String,
    pub active: bool,
    pub tag: String,
    pub layer: String,
    pub prefab: Option<String>,
    pub components: Vec<ComponentInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SelectionAsset {
    pub path: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub guid: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatSelection {
    pub objects: Vec<SelectionObject>,
    pub assets: Vec<SelectionAsset>,
    /// Unity (or [`sanitize_selection`]) dropped something to stay under the caps.
    pub truncated: bool,
}

impl ChatSelection {
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.assets.is_empty()
    }

    /// `2 objects · 1 asset`.
    pub fn summary(&self) -> String {
        let mut parts = vec![];
        if !self.objects.is_empty() {
            parts.push(format!("{} object{}", self.objects.len(), if self.objects.len() == 1 { "" } else { "s" }));
        }
        if !self.assets.is_empty() {
            parts.push(format!("{} asset{}", self.assets.len(), if self.assets.len() == 1 { "" } else { "s" }));
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatConsole {
    pub level: String,
    pub message: String,
    pub stack: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatRequestKind {
    #[default]
    Message,
    Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatActionKind {
    /// Merge a finished Edit into the project (the UI asked for confirmation first).
    Apply,
    /// Show the diff in the studio (the Quick Edit result card / diff review).
    Review,
    /// Throw a finished Edit away.
    Discard,
    /// Start a new conversation (the next message gets a fresh agent thread).
    NewConversation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatAction {
    #[serde(rename = "type")]
    pub kind: ChatActionKind,
    #[serde(default)]
    pub idea: Option<String>,
    /// The assistant message the action belongs to.
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatRequest {
    pub id: String,
    pub conversation: String,
    pub kind: ChatRequestKind,
    pub mode: ChatMode,
    pub text: String,
    pub selection: Option<ChatSelection>,
    pub scene: String,
    pub play_mode: bool,
    pub console: Vec<ChatConsole>,
    /// Text the developer copied (e.g. a Console entry with Ctrl+C) and chose to include.
    pub copied: Option<String>,
    pub action: Option<ChatAction>,
    pub from: ChatFrom,
    pub created_at: i64,
    pub unity_version: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatRole {
    #[default]
    User,
    Assistant,
    /// Studio notes (applied, errors, mode switches).
    System,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MsgState {
    #[default]
    Sent,
    /// Waiting for the first token.
    Thinking,
    Streaming,
    /// An Edit is running (Quick Edit worktree).
    Working,
    /// An Edit finished: diff ready to review / apply.
    Ready,
    Done,
    Applied,
    Discarded,
    Error,
}

impl MsgState {
    pub fn is_pending(self) -> bool {
        matches!(self, MsgState::Thinking | MsgState::Streaming | MsgState::Working)
    }
    pub fn label(self) -> &'static str {
        match self {
            MsgState::Sent => "sent",
            MsgState::Thinking => "thinking…",
            MsgState::Streaming => "writing…",
            MsgState::Working => "editing in a worktree…",
            MsgState::Ready => "ready to review",
            MsgState::Done => "done",
            MsgState::Applied => "applied",
            MsgState::Discarded => "discarded",
            MsgState::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffStat {
    pub files: usize,
    pub insertions: usize,
    pub deletions: usize,
}

impl From<&DiffSummary> for DiffStat {
    fn from(d: &DiffSummary) -> Self {
        Self { files: d.files.len(), insertions: d.insertions, deletions: d.deletions }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatMessage {
    pub id: String,
    pub role: ChatRole,
    pub mode: ChatMode,
    pub text: String,
    pub ts: i64,
    pub state: MsgState,
    /// The Quick Edit idea of an Edit reply.
    pub idea: Option<String>,
    pub reply_to: Option<String>,
    pub selection_summary: Option<String>,
    pub diff: Option<DiffStat>,
    pub from: ChatFrom,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// Codex thread of the Ask answers (resumed for follow-ups).
    pub thread_id: Option<String>,
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatHistory {
    pub version: u32,
    pub conversations: Vec<Conversation>,
}

impl Default for ChatHistory {
    fn default() -> Self {
        Self { version: 1, conversations: vec![] }
    }
}

/// What the streaming reply looks like right now (`stream/<message>.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamState {
    pub id: String,
    pub conversation: String,
    pub seq: u64,
    pub state: MsgState,
    pub text: String,
    pub idea: Option<String>,
    pub diff: Option<DiffStat>,
    pub error: Option<String>,
    pub updated_ms: i64,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && id != "." && id != ".."
}

/// Enforce the caps on a selection (Unity caps too; this is the trust boundary).
pub fn sanitize_selection(s: &mut ChatSelection) {
    let cut = |v: &mut String, n: usize| {
        if v.chars().count() > n {
            *v = truncate(v, n);
        }
    };
    if s.objects.len() > MAX_OBJECTS {
        s.objects.truncate(MAX_OBJECTS);
        s.truncated = true;
    }
    if s.assets.len() > MAX_ASSETS {
        s.assets.truncate(MAX_ASSETS);
        s.truncated = true;
    }
    for o in &mut s.objects {
        cut(&mut o.hierarchy_path, 300);
        cut(&mut o.tag, 60);
        cut(&mut o.layer, 60);
        if let Some(p) = &mut o.prefab {
            cut(p, 300);
        }
        if o.components.len() > MAX_COMPONENTS {
            o.components.truncate(MAX_COMPONENTS);
            s.truncated = true;
        }
        for c in &mut o.components {
            cut(&mut c.type_name, 120);
            if c.fields.len() > MAX_FIELDS {
                c.fields.truncate(MAX_FIELDS);
                s.truncated = true;
            }
            for f in &mut c.fields {
                cut(&mut f.name, 80);
                cut(&mut f.value, MAX_VALUE_CHARS);
            }
        }
    }
    for a in &mut s.assets {
        cut(&mut a.path, 300);
        cut(&mut a.type_name, 120);
        cut(&mut a.guid, 40);
    }
}

/// Enforce every cap of a claimed request.
pub fn sanitize(r: &mut ChatRequest) {
    r.text = truncate(r.text.trim(), MAX_TEXT_CHARS);
    if let Some(c) = &mut r.copied {
        *c = truncate(c.trim(), MAX_COPIED_CHARS);
    }
    if r.copied.as_deref().is_some_and(str::is_empty) {
        r.copied = None;
    }
    if r.console.len() > MAX_CONSOLE {
        let drop = r.console.len() - MAX_CONSOLE;
        r.console.drain(..drop);
    }
    for c in &mut r.console {
        c.message = truncate(c.message.trim(), 600);
        c.stack = truncate(c.stack.trim(), 600);
    }
    if let Some(s) = &mut r.selection {
        sanitize_selection(s);
    }
    r.scene = truncate(&r.scene, 300);
    if !is_safe_id(&r.conversation) {
        r.conversation = "default".into();
    }
}

/// Markdown block describing the selection (≤ [`MAX_SELECTION_PROMPT`] characters).
pub fn selection_block(s: &ChatSelection) -> String {
    let mut out = String::from("Selected in the Unity Editor:");
    for o in &s.objects {
        let mut line = format!("\n- scene object `{}`", o.hierarchy_path);
        let mut tags = vec![];
        if !o.active {
            tags.push("inactive".to_owned());
        }
        if !o.tag.is_empty() && o.tag != "Untagged" {
            tags.push(format!("tag {}", o.tag));
        }
        if !o.layer.is_empty() && o.layer != "Default" {
            tags.push(format!("layer {}", o.layer));
        }
        if let Some(p) = &o.prefab {
            tags.push(format!("prefab `{p}`"));
        }
        if !tags.is_empty() {
            line += &format!(" ({})", tags.join(", "));
        }
        for c in &o.components {
            line += &format!("\n  - {}{}", c.type_name, if c.enabled == Some(false) { " (disabled)" } else { "" });
            if !c.fields.is_empty() {
                let f: Vec<String> = c.fields.iter().map(|f| format!("{} = {}", f.name, f.value)).collect();
                line += &format!(": {}", f.join("; "));
            }
        }
        if out.chars().count() + line.chars().count() > MAX_SELECTION_PROMPT {
            out += "\n- … (more selected objects omitted)";
            return out;
        }
        out += &line;
    }
    for a in &s.assets {
        let line = format!("\n- asset `{}` ({})", a.path, a.type_name);
        if out.chars().count() + line.chars().count() > MAX_SELECTION_PROMPT {
            out += "\n- … (more selected assets omitted)";
            return out;
        }
        out += &line;
    }
    if s.truncated {
        out += "\n- (the selection was larger; only the first items are listed)";
    }
    out
}

/// What a request should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Ask,
    Edit,
    Action(ChatActionKind),
    /// Nothing to do (empty message, broken action).
    Ignore,
}

const QUESTION_STARTS: &[&str] = &["what", "why", "how", "where", "which", "who", "when", "is ", "are ", "does", "do ", "can ", "could", "should", "explain", "tell me", "show me", "describe", "list"];
const EDIT_STARTS: &[&str] = &[
    "make", "add", "change", "set", "fix", "increase", "decrease", "raise", "lower", "rename", "remove", "delete", "move", "replace", "refactor", "implement", "create", "update", "turn", "double",
    "halve", "slow", "speed", "use", "wire", "hook", "spawn", "give",
];

/// Ask vs Edit (Auto picks by wording: questions → Ask, imperative changes → Edit, else Ask).
pub fn route(r: &ChatRequest) -> Route {
    match r.kind {
        ChatRequestKind::Action => match &r.action {
            Some(a) => match a.kind {
                ChatActionKind::NewConversation => Route::Action(a.kind),
                _ if a.idea.as_deref().is_some_and(is_safe_id) => Route::Action(a.kind),
                _ => Route::Ignore,
            },
            None => Route::Ignore,
        },
        ChatRequestKind::Message if r.text.trim().is_empty() => Route::Ignore,
        ChatRequestKind::Message => match r.mode {
            ChatMode::Ask => Route::Ask,
            ChatMode::Edit => Route::Edit,
            ChatMode::Auto => {
                let t = r.text.trim().to_ascii_lowercase();
                if t.ends_with('?') || QUESTION_STARTS.iter().any(|q| t.starts_with(q)) {
                    Route::Ask
                } else if EDIT_STARTS.iter().any(|v| t.starts_with(v) && t[v.len()..].starts_with([' ', ','])) || t.starts_with("please ") {
                    Route::Edit
                } else {
                    Route::Ask
                }
            }
        },
    }
}

/// Context lines shared by Ask and Edit prompts (scene, selection, console, copied text).
fn context_block(r: &ChatRequest) -> String {
    let mut p = String::new();
    if !r.scene.is_empty() {
        p += &format!("\n\nActive scene: `{}`{}", r.scene, if r.play_mode { " (Play Mode)" } else { "" });
    }
    if let Some(s) = r.selection.as_ref().filter(|s| !s.is_empty()) {
        p += "\n\n";
        p += &selection_block(s);
    }
    if !r.console.is_empty() {
        p += "\n\nUnity Console (most recent last):";
        for c in &r.console {
            p += &format!("\n[{}] {}", c.level, c.message);
            if let Some(first) = c.stack.lines().find(|l| !l.trim().is_empty()) {
                p += &format!("\n    at {}", first.trim());
            }
        }
    }
    if let Some(c) = &r.copied {
        p += &format!("\n\nText the developer copied (e.g. a Console entry):\n```\n{c}\n```");
    }
    p
}

/// Developer instructions appended for Ask answers.
pub const ASK_INSTRUCTIONS: &str = "You are answering in the chat panel inside the Unity Editor (or the studio's Chat tab). \
Read-only: do not create, edit or delete files and do not start other agents. Read the project's code, scenes and docs as \
needed, then answer concisely in Markdown (short paragraphs, bullet lists, ```csharp code blocks for code). When the \
developer wants something changed, explain what you would change and tell them to switch the chat to Edit mode.";

/// The Ask prompt: the question plus context; `earlier` is used only when the conversation's
/// thread had to be restarted (the agent has no memory of it).
pub fn ask_prompt(r: &ChatRequest, earlier: &[ChatMessage]) -> String {
    let mut p = String::new();
    if !earlier.is_empty() {
        p += "Earlier in this conversation:\n";
        for m in earlier.iter().rev().take(HISTORY_IN_PROMPT).rev() {
            let who = match m.role {
                ChatRole::User => "Developer",
                ChatRole::Assistant => "You",
                ChatRole::System => "Studio",
            };
            p += &format!("{who}: {}\n", truncate(&m.text, 1_500));
        }
        p += "\n";
    }
    p += &format!("Question from the Unity Editor chat: {}", r.text);
    p + &context_block(r)
}

/// The Edit prompt handed to Quick Edit.
pub fn edit_prompt(r: &ChatRequest) -> String {
    format!("{}{}", r.text, context_block(r))
}

/// Short conversation title from the first message.
pub fn title_from(text: &str) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("Chat").trim();
    truncate(first, 60)
}

// --------------------------------------------------------------------- mailbox

/// Claim every pending request (oldest first). Each `<id>.json` is renamed to `.taken` before it
/// is parsed; unreadable, oversized or stale files become `.bad`.
pub fn claim(root: &Path) -> Vec<ChatRequest> {
    let dir = inbox_dir(root);
    let Ok(rd) = std::fs::read_dir(&dir) else { return vec![] };
    let now = now_ms();
    let mut out = vec![];
    for entry in rd.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
        let Some(stem) = name.strip_suffix(".json") else { continue };
        if !is_safe_id(stem) || !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let taken = dir.join(format!("{name}.taken"));
        if std::fs::rename(&path, &taken).is_err() {
            continue;
        }
        match read_request(&taken, stem) {
            Some(r) if r.created_at == 0 || now - r.created_at <= MAX_REQUEST_AGE_MS => out.push(r),
            _ => {
                let _ = std::fs::rename(&taken, dir.join(format!("{name}.bad")));
            }
        }
    }
    out.sort_by_key(|r| r.created_at);
    out
}

fn read_request(path: &Path, fallback_id: &str) -> Option<ChatRequest> {
    if std::fs::metadata(path).ok()?.len() > MAX_REQUEST_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let mut r: ChatRequest = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if !is_safe_id(&r.id) {
        r.id = fallback_id.to_owned();
    }
    sanitize(&mut r);
    Some(r)
}

/// Write a request into the inbox (the studio's own Chat tab uses this; Unity writes the same format).
pub fn send(root: &Path, r: &ChatRequest) -> Result<()> {
    if !is_safe_id(&r.id) {
        anyhow::bail!("bad chat request id");
    }
    let dir = inbox_dir(root);
    std::fs::create_dir_all(&dir)?;
    crate::unity::atomic_write(&dir.join(format!("{}.json", r.id)), serde_json::to_string_pretty(r)?.as_bytes())
}

/// Delete claimed inbox files and stream files older than `max_age_ms`.
pub fn purge(root: &Path, max_age_ms: u64) -> usize {
    let mut n = 0;
    for (dir, finished_only) in [(inbox_dir(root), true), (stream_dir(root), false)] {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
            if finished_only && !(name.ends_with(".taken") || name.ends_with(".bad")) {
                continue;
            }
            let old = e.metadata().and_then(|m| m.modified()).map(|t| t.elapsed().unwrap_or_default().as_millis() as u64 >= max_age_ms).unwrap_or(false);
            if old && std::fs::remove_file(&p).is_ok() {
                n += 1;
            }
        }
    }
    n
}

// --------------------------------------------------------------------- history

impl ChatHistory {
    pub fn load(root: &Path) -> Self {
        std::fs::read(history_path(root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&mut self, root: &Path) -> Result<()> {
        self.cap();
        let p = history_path(root);
        std::fs::create_dir_all(p.parent().context("chat dir")?)?;
        crate::unity::atomic_write(&p, serde_json::to_string_pretty(self)?.as_bytes())
    }

    /// Keep the newest conversations and messages; long texts are cut.
    pub fn cap(&mut self) {
        self.conversations.sort_by_key(|c| std::cmp::Reverse(c.updated_ms));
        self.conversations.truncate(MAX_CONVERSATIONS);
        for c in &mut self.conversations {
            if c.messages.len() > MAX_MESSAGES {
                let drop = c.messages.len() - MAX_MESSAGES;
                c.messages.drain(..drop);
            }
            for m in &mut c.messages {
                if m.text.chars().count() > MAX_REPLY_CHARS {
                    m.text = truncate(&m.text, MAX_REPLY_CHARS);
                }
            }
        }
    }

    pub fn conversation(&self, id: &str) -> Option<&Conversation> {
        self.conversations.iter().find(|c| c.id == id)
    }

    /// The conversation, created (titled from `first_text`) if missing.
    pub fn conversation_mut(&mut self, id: &str, first_text: &str, now: i64) -> &mut Conversation {
        if let Some(i) = self.conversations.iter().position(|c| c.id == id) {
            return &mut self.conversations[i];
        }
        self.conversations.push(Conversation { id: id.to_owned(), title: title_from(first_text), created_ms: now, updated_ms: now, thread_id: None, messages: vec![] });
        self.conversations.last_mut().unwrap()
    }

    /// Insert or replace a message (by id) and bump the conversation.
    pub fn upsert(&mut self, conversation: &str, msg: ChatMessage) {
        let now = msg.ts.max(now_ms());
        let c = self.conversation_mut(conversation, &msg.text, now);
        c.updated_ms = now;
        match c.messages.iter_mut().find(|m| m.id == msg.id) {
            Some(m) => *m = msg,
            None => c.messages.push(msg),
        }
    }

    pub fn message_mut(&mut self, conversation: &str, id: &str) -> Option<&mut ChatMessage> {
        self.conversations.iter_mut().find(|c| c.id == conversation)?.messages.iter_mut().find(|m| m.id == id)
    }
}

// ---------------------------------------------------------------------- stream

pub fn stream_path(root: &Path, message: &str) -> PathBuf {
    stream_dir(root).join(format!("{message}.json"))
}

pub fn read_stream(root: &Path, message: &str) -> Option<StreamState> {
    if !is_safe_id(message) {
        return None;
    }
    std::fs::read(stream_path(root, message)).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// Accumulates streamed text for one reply and rewrites its stream file, throttled.
#[derive(Debug)]
pub struct StreamWriter {
    root: PathBuf,
    pub state: StreamState,
    last_flush_ms: i64,
    dirty: bool,
    max_chars: usize,
    chars: usize,
}

impl StreamWriter {
    pub fn new(root: &Path, conversation: &str, message: &str, state: MsgState) -> Self {
        Self {
            root: root.to_path_buf(),
            state: StreamState { id: message.to_owned(), conversation: conversation.to_owned(), state, updated_ms: now_ms(), ..Default::default() },
            last_flush_ms: 0,
            dirty: true,
            max_chars: MAX_REPLY_CHARS,
            chars: 0,
        }
    }

    pub fn with_max_chars(mut self, n: usize) -> Self {
        self.max_chars = n;
        self
    }

    /// Append a delta; flushes when [`FLUSH_MS`] passed since the last write.
    pub fn push_at(&mut self, delta: &str, now: i64) -> Result<bool> {
        if self.chars < self.max_chars {
            let room = self.max_chars - self.chars;
            let n = delta.chars().count();
            if n <= room {
                self.state.text.push_str(delta);
                self.chars += n;
            } else {
                self.state.text.extend(delta.chars().take(room));
                self.state.text.push('…');
                self.chars = self.max_chars;
            }
            self.dirty = true;
        }
        if self.state.state == MsgState::Thinking {
            self.state.state = MsgState::Streaming;
        }
        self.flush_at(now, false)
    }

    pub fn push(&mut self, delta: &str) -> Result<bool> {
        self.push_at(delta, now_ms())
    }

    pub fn set_state(&mut self, s: MsgState) {
        if self.state.state != s {
            self.state.state = s;
            self.dirty = true;
        }
    }

    /// Replace the whole text (final answers, Edit summaries).
    pub fn set_text(&mut self, text: &str) {
        self.state.text = truncate(text, self.max_chars);
        self.chars = self.state.text.chars().count();
        self.dirty = true;
    }

    /// Write if dirty and (forced or throttle elapsed). Returns whether a write happened.
    pub fn flush_at(&mut self, now: i64, force: bool) -> Result<bool> {
        if !self.dirty || (!force && now - self.last_flush_ms < FLUSH_MS) {
            return Ok(false);
        }
        self.state.seq += 1;
        self.state.updated_ms = now;
        let p = stream_path(&self.root, &self.state.id);
        std::fs::create_dir_all(p.parent().context("stream dir")?)?;
        crate::unity::atomic_write(&p, serde_json::to_string(&self.state)?.as_bytes())?;
        self.last_flush_ms = now;
        self.dirty = false;
        Ok(true)
    }

    pub fn flush(&mut self, force: bool) -> Result<bool> {
        self.flush_at(now_ms(), force)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(json: serde_json::Value) -> ChatRequest {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn request_round_trip_through_the_inbox() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // the exact shape the Unity window writes
        let unity = serde_json::json!({
            "id": "a1b2c3", "conversation": "conv-1", "kind": "message", "mode": "edit",
            "text": "  make the jump higher  ",
            "selection": {"objects": [{"hierarchyPath": "Level/Player", "active": true, "tag": "Player", "layer": "Default",
                "components": [{"type": "PlayerController", "enabled": true, "fields": [{"name": "jumpHeight", "value": "2.5"}]}]}],
                "assets": [{"path": "Assets/_Project/Prefabs/Player.prefab", "type": "GameObject", "guid": "0123abcd"}]},
            "scene": "Assets/_Project/Scenes/Main.unity", "playMode": false,
            "console": [{"level": "error", "message": "NullReferenceException", "stack": "PlayerController.Update () (at Assets/Player.cs:42)"}],
            "copied": "", "from": "unity", "createdAt": now_ms(), "unityVersion": "6000.3.30f1"
        });
        std::fs::create_dir_all(inbox_dir(root)).unwrap();
        std::fs::write(inbox_dir(root).join("a1b2c3.json"), unity.to_string()).unwrap();
        std::fs::write(inbox_dir(root).join("partial.json.tmp"), "{").unwrap();
        std::fs::write(inbox_dir(root).join("broken.json"), "{not json").unwrap();
        let studio = ChatRequest { id: "s-1".into(), conversation: "conv-1".into(), text: "why?".into(), from: ChatFrom::Studio, created_at: now_ms() + 1, ..Default::default() };
        send(root, &studio).unwrap();

        let got = claim(root);
        assert_eq!(got.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["a1b2c3", "s-1"], "oldest first, tmp ignored, broken dropped");
        let r = &got[0];
        assert_eq!(r.text, "make the jump higher");
        assert_eq!(r.mode, ChatMode::Edit);
        assert_eq!(r.copied, None, "empty copied text is dropped");
        let sel = r.selection.as_ref().unwrap();
        assert_eq!(sel.objects[0].components[0].fields[0].value, "2.5");
        assert_eq!(sel.summary(), "1 object · 1 asset");
        assert!(inbox_dir(root).join("a1b2c3.json.taken").is_file() && inbox_dir(root).join("broken.json.bad").is_file());
        assert!(claim(root).is_empty(), "claimed once");
        assert_eq!(got[1].from, ChatFrom::Studio);
    }

    #[test]
    fn selection_is_capped() {
        let field = FieldInfo { name: "n".repeat(200), value: "v".repeat(1_000) };
        let comp = ComponentInfo { type_name: "C".into(), enabled: Some(true), fields: vec![field; 60] };
        let obj = SelectionObject { hierarchy_path: "Root/Obj".into(), active: true, components: vec![comp; 40], ..Default::default() };
        let mut s = ChatSelection { objects: vec![obj; 50], assets: vec![SelectionAsset { path: "Assets/a.png".into(), type_name: "Texture2D".into(), guid: "g".into() }; 90], truncated: false };
        sanitize_selection(&mut s);
        assert!(s.truncated);
        assert_eq!((s.objects.len(), s.assets.len()), (MAX_OBJECTS, MAX_ASSETS));
        assert_eq!(s.objects[0].components.len(), MAX_COMPONENTS);
        assert_eq!(s.objects[0].components[0].fields.len(), MAX_FIELDS);
        assert!(s.objects[0].components[0].fields[0].value.chars().count() <= MAX_VALUE_CHARS + 1);
        let block = selection_block(&s);
        assert!(block.chars().count() <= MAX_SELECTION_PROMPT + 60, "{}", block.chars().count());
        assert!(block.contains("omitted"), "the prompt says what was left out");

        let mut r = ChatRequest { text: "x".repeat(20_000), copied: Some("c".repeat(9_000)), console: vec![ChatConsole::default(); 25], conversation: "../evil".into(), ..Default::default() };
        sanitize(&mut r);
        assert_eq!(r.text.chars().count(), MAX_TEXT_CHARS + 1);
        assert_eq!(r.copied.unwrap().chars().count(), MAX_COPIED_CHARS + 1);
        assert_eq!(r.console.len(), MAX_CONSOLE);
        assert_eq!(r.conversation, "default", "unsafe conversation ids never become paths");
    }

    #[test]
    fn routing_ask_vs_edit() {
        let m = |mode: &str, text: &str| route(&req(serde_json::json!({"id": "x", "mode": mode, "text": text})));
        assert_eq!(m("ask", "make the jump higher"), Route::Ask, "explicit Ask never edits");
        assert_eq!(m("edit", "why does it fall through the floor?"), Route::Edit, "explicit Edit always edits");
        assert_eq!(m("auto", "Why does the player fall through the floor?"), Route::Ask);
        assert_eq!(m("auto", "explain the enemy AI"), Route::Ask);
        assert_eq!(m("auto", "make the jump higher"), Route::Edit);
        assert_eq!(m("auto", "Increase the jump height to 7"), Route::Edit);
        assert_eq!(m("auto", "please add a double jump"), Route::Edit);
        assert_eq!(m("auto", "the player feels floaty"), Route::Ask, "unclear → answer, don't edit");
        assert_eq!(m("auto", "settings menu"), Route::Ask, "`set` must be a whole word");
        assert_eq!(m("edit", "   "), Route::Ignore);
        let a = |json| route(&req(json));
        assert_eq!(a(serde_json::json!({"id": "x", "kind": "action", "action": {"type": "apply", "idea": "idea-0003"}})), Route::Action(ChatActionKind::Apply));
        assert_eq!(a(serde_json::json!({"id": "x", "kind": "action", "action": {"type": "apply", "idea": "../x"}})), Route::Ignore);
        assert_eq!(a(serde_json::json!({"id": "x", "kind": "action", "action": {"type": "new-conversation"}})), Route::Action(ChatActionKind::NewConversation));
        assert_eq!(a(serde_json::json!({"id": "x", "kind": "action"})), Route::Ignore);
    }

    #[test]
    fn prompts_carry_context_and_earlier_turns() {
        let r = req(serde_json::json!({"id": "x", "text": "what does this do?", "scene": "Assets/S.unity", "playMode": true,
            "selection": {"objects": [{"hierarchyPath": "Enemy", "active": false, "tag": "Enemy", "components": [{"type": "EnemyAI", "fields": [{"name": "speed", "value": "3"}]}]}]},
            "copied": "NullReferenceException: Object reference not set"}));
        let earlier = vec![
            ChatMessage { role: ChatRole::User, text: "hi".into(), ..Default::default() },
            ChatMessage { role: ChatRole::Assistant, text: "hello".into(), ..Default::default() },
        ];
        let p = ask_prompt(&r, &earlier);
        assert!(p.starts_with("Earlier in this conversation:\nDeveloper: hi\nYou: hello"), "{p}");
        assert!(p.contains("Question from the Unity Editor chat: what does this do?"));
        assert!(p.contains("`Assets/S.unity` (Play Mode)") && p.contains("`Enemy` (inactive, tag Enemy)") && p.contains("EnemyAI: speed = 3"), "{p}");
        assert!(p.contains("NullReferenceException"));
        assert!(!ask_prompt(&r, &[]).contains("Earlier"));
        let e = edit_prompt(&req(serde_json::json!({"id": "x", "text": "speed it up"})));
        assert_eq!(e, "speed it up");
        assert_eq!(title_from("\n  Make the jump higher please, it is far too low for the level design we have  \nmore"), format!("{}…", &"Make the jump higher please, it is far too low for the level design we have"[..60]));
    }

    #[test]
    fn stream_chunks_assemble_throttled_and_capped() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut w = StreamWriter::new(root, "conv-1", "m1-r", MsgState::Thinking).with_max_chars(12);
        assert!(w.flush_at(1_000, true).unwrap(), "initial state written");
        assert_eq!(read_stream(root, "m1-r").unwrap().state, MsgState::Thinking);
        assert!(!w.push_at("Hel", 1_050).unwrap(), "throttled");
        assert!(w.push_at("lo, ", 1_250).unwrap(), "flushed after FLUSH_MS");
        let s = read_stream(root, "m1-r").unwrap();
        assert_eq!((s.text.as_str(), s.state, s.seq), ("Hello, ", MsgState::Streaming, 2));
        w.push_at("world and more", 1_300).unwrap();
        w.set_state(MsgState::Done);
        assert!(w.flush_at(1_310, true).unwrap());
        let s = read_stream(root, "m1-r").unwrap();
        assert_eq!(s.text, "Hello, world…", "capped at max_chars with an ellipsis");
        assert_eq!((s.state, s.seq), (MsgState::Done, 3));
        assert!(!w.flush_at(5_000, true).unwrap(), "nothing new → no write");
        assert!(read_stream(root, "../x").is_none());
    }

    #[test]
    fn history_upsert_and_caps() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = ChatHistory::default();
        let msg = |id: &str, text: &str, ts| ChatMessage { id: id.into(), text: text.into(), ts, ..Default::default() };
        for i in 0..(MAX_CONVERSATIONS + 3) {
            h.upsert(&format!("other-{i}"), msg("a", "y", 1));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.upsert("c1", msg("u1", "Why is the jump floaty?", 10));
        h.upsert("c1", ChatMessage { role: ChatRole::Assistant, state: MsgState::Thinking, ..msg("u1-r", "", 11) });
        h.message_mut("c1", "u1-r").unwrap().state = MsgState::Done;
        h.upsert("c1", ChatMessage { role: ChatRole::Assistant, state: MsgState::Done, ..msg("u1-r", "Gravity scale is 3.", 12) });
        let c = h.conversation("c1").unwrap();
        assert_eq!(c.title, "Why is the jump floaty?");
        assert_eq!(c.messages.len(), 2);
        assert_eq!(c.messages[1].text, "Gravity scale is 3.");
        for i in 0..(MAX_MESSAGES + 5) {
            h.upsert("c1", msg(&format!("m{i}"), "x", 20 + i as i64));
        }
        h.save(tmp.path()).unwrap();
        let back = ChatHistory::load(tmp.path());
        assert_eq!(back.conversations.len(), MAX_CONVERSATIONS);
        let c1 = back.conversation("c1").unwrap();
        assert_eq!(c1.messages.len(), MAX_MESSAGES);
        assert_eq!(c1.messages.last().unwrap().id, format!("m{}", MAX_MESSAGES + 4));
        assert_eq!(ChatHistory::load(&tmp.path().join("nope")), ChatHistory::default());
    }
}
