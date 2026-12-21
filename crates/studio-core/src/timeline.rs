//! Agent run timeline: what every Codex thread did, turn by turn.
//!
//! * [`Recorder`] taps the app-server's global event stream (the same one the JSON-RPC
//!   inspector reads) and appends one row per finished item — prompts, agent messages,
//!   reasoning summaries, commands, file changes (with their patches), MCP tool calls (args and
//!   result), approval requests, errors — plus turn start/finish markers with the turn's token
//!   usage and aggregated diff. Rows are append-only in `thread_events`; large outputs are cut
//!   to [`BODY_CAP`] (head + tail) and a thread stops storing bodies after [`THREAD_BYTES_CAP`]
//!   (titles keep coming) so a runaway thread cannot bloat `studio.db`.
//! * [`snapshot_turn`] pins the worktree as it was at `turn/completed` (tracked + untracked,
//!   without touching HEAD or the index) at `refs/studio-turns/<turn>` — the "commit per turn".
//! * "Fork from here" ([`crate::engine::Studio::fork_from_turn`]) starts a new Quick-Edit-style
//!   idea whose integration branch begins at that turn's snapshot and whose Codex thread is a
//!   `thread/fork` of the original through that turn. If the fork request fails, a fresh thread
//!   is seeded with a [`seed_summary`] of the transcript instead.

use crate::codex::agent::AgentSession;
use crate::codex::protocol::{method, SandboxMode};
use crate::codex::ServerEvent;
use crate::db::Db;
use crate::roles::Role;
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Per-event body cap (head two thirds + tail third are kept).
pub const BODY_CAP: usize = 12 * 1024;
/// Stored body bytes per thread before bodies are dropped (titles are still recorded).
pub const THREAD_BYTES_CAP: i64 = 4 * 1024 * 1024;
/// Events per thread before only turn markers and errors are recorded.
pub const THREAD_EVENTS_CAP: i64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    Turn,
    UserMessage,
    AgentMessage,
    Reasoning,
    Command,
    FileChange,
    ToolCall,
    Approval,
    Usage,
    Error,
    Other,
}

impl EventKind {
    pub const ALL: [EventKind; 11] = [
        EventKind::Turn,
        EventKind::UserMessage,
        EventKind::AgentMessage,
        EventKind::Reasoning,
        EventKind::Command,
        EventKind::FileChange,
        EventKind::ToolCall,
        EventKind::Approval,
        EventKind::Usage,
        EventKind::Error,
        EventKind::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Turn => "turn",
            EventKind::UserMessage => "user-message",
            EventKind::AgentMessage => "agent-message",
            EventKind::Reasoning => "reasoning",
            EventKind::Command => "command",
            EventKind::FileChange => "file-change",
            EventKind::ToolCall => "tool-call",
            EventKind::Approval => "approval",
            EventKind::Usage => "usage",
            EventKind::Error => "error",
            EventKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> EventKind {
        EventKind::ALL.into_iter().find(|k| k.as_str() == s).unwrap_or(EventKind::Other)
    }

    pub fn label(self) -> &'static str {
        match self {
            EventKind::Turn => "Turns",
            EventKind::UserMessage => "Prompts",
            EventKind::AgentMessage => "Messages",
            EventKind::Reasoning => "Reasoning",
            EventKind::Command => "Commands",
            EventKind::FileChange => "File changes",
            EventKind::ToolCall => "Tool calls",
            EventKind::Approval => "Approvals",
            EventKind::Usage => "Tokens",
            EventKind::Error => "Errors",
            EventKind::Other => "Other",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            EventKind::Turn => "◆",
            EventKind::UserMessage => "»",
            EventKind::AgentMessage => "✎",
            EventKind::Reasoning => "…",
            EventKind::Command => "$",
            EventKind::FileChange => "±",
            EventKind::ToolCall => "⚙",
            EventKind::Approval => "?",
            EventKind::Usage => "#",
            EventKind::Error => "!",
            EventKind::Other => "·",
        }
    }
}

/// A row to append.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub thread_id: String,
    pub turn_id: Option<String>,
    /// Dedupe key (item id, `turn-diff:<turn>`…); a second row with the same key is ignored.
    pub item_id: Option<String>,
    pub ts_ms: i64,
    pub kind: EventKind,
    pub title: String,
    pub body: String,
    pub status: Option<String>,
    pub duration_ms: Option<i64>,
    pub tokens: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    pub id: i64,
    pub thread_id: String,
    pub turn_id: Option<String>,
    pub item_id: Option<String>,
    pub ts_ms: i64,
    pub kind: EventKind,
    pub title: String,
    pub body: String,
    pub status: Option<String>,
    pub duration_ms: Option<i64>,
    pub tokens: Option<i64>,
    pub truncated: bool,
}

impl TimelineEvent {
    /// `turn/completed` marker (not the turn start).
    pub fn is_turn_end(&self) -> bool {
        self.kind == EventKind::Turn && self.status.as_deref().is_some_and(|s| s != "inProgress")
    }
}

/// Cut `s` to about `cap` bytes, keeping the head and the tail (char-boundary safe).
pub fn cap_body(s: &str, cap: usize) -> (String, bool) {
    if s.len() <= cap {
        return (s.to_owned(), false);
    }
    let head_len = cap * 2 / 3;
    let tail_len = cap - head_len;
    let mut h = head_len.min(s.len());
    while !s.is_char_boundary(h) {
        h -= 1;
    }
    let mut t = s.len().saturating_sub(tail_len);
    while !s.is_char_boundary(t) {
        t += 1;
    }
    let dropped = t.saturating_sub(h);
    (format!("{}\n… [{dropped} bytes truncated] …\n{}", &s[..h], &s[t..]), true)
}

fn one_line(s: &str, n: usize) -> String {
    let first = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if first.chars().count() > n {
        format!("{}…", first.chars().take(n).collect::<String>())
    } else {
        first.to_owned()
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn status_str(v: &Value) -> Option<String> {
    v.get("status").map(|x| x.as_str().map(str::to_owned).unwrap_or_else(|| x.to_string()))
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

/// Text of an MCP `CallToolResult` (`content[]` text parts, else `structuredContent`).
fn mcp_result_text(r: &Value) -> String {
    let parts: Vec<String> = r
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|c| match c.get("type").and_then(Value::as_str) {
            Some("text") => s(c, "text").to_owned(),
            Some(t) => format!("[{t}]"),
            None => c.to_string(),
        })
        .collect();
    if !parts.is_empty() {
        return parts.join("\n");
    }
    r.get("structuredContent").map(pretty).unwrap_or_default()
}

// Some managed tools attach a thumbnail alongside one JSON text block.
fn mcp_json_result(result: &Value) -> Option<Value> {
    if let Some(structured) = result.get("structuredContent").filter(|value| !value.is_null()) {
        return Some(structured.clone());
    }
    let mut text = result.get("content")?.as_array()?.iter().filter_map(|part| {
        (part.get("type")?.as_str()? == "text").then(|| s(part, "text"))
    });
    let payload = text.next()?;
    if text.next().is_some() {
        return None;
    }
    serde_json::from_str(payload).ok()
}

/// Timeline row for a finished (`item/completed`) `ThreadItem`.
pub fn describe_item(item: &Value) -> (EventKind, String, String, Option<String>, Option<i64>) {
    let dur = item.get("durationMs").and_then(Value::as_i64);
    let st = status_str(item);
    match s(item, "type") {
        "userMessage" => {
            let text: Vec<String> = item
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|c| match s(c, "type") {
                    "text" => s(c, "text").to_owned(),
                    "skill" => format!("[skill {}]", s(c, "name")),
                    "localImage" | "image" => format!("[image {}]", c.get("path").or_else(|| c.get("url")).and_then(Value::as_str).unwrap_or_default()),
                    t => format!("[{t}]"),
                })
                .collect();
            let body = text.join("\n");
            (EventKind::UserMessage, format!("Prompt: {}", one_line(&body, 100)), body, None, None)
        }
        "agentMessage" => {
            let t = s(item, "text");
            (EventKind::AgentMessage, one_line(t, 120), t.to_owned(), None, None)
        }
        "reasoning" => {
            let sum: Vec<&str> = item.get("summary").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            let body = sum.join("\n\n");
            let title = if body.is_empty() { "Reasoning".to_owned() } else { format!("Reasoning: {}", one_line(&body, 100)) };
            (EventKind::Reasoning, title, body, None, None)
        }
        "commandExecution" => {
            let cmd = match item.get("command") {
                Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
                Some(v) => v.as_str().unwrap_or_default().to_owned(),
                None => String::new(),
            };
            let exit = item.get("exitCode").and_then(Value::as_i64).map(|c| format!(" → exit {c}")).unwrap_or_default();
            let mut body = String::new();
            if let Some(cwd) = item.get("cwd").and_then(Value::as_str) {
                body.push_str(&format!("cwd: {cwd}\n"));
            }
            body.push_str(&format!("$ {cmd}\n"));
            body.push_str(s(item, "aggregatedOutput"));
            (EventKind::Command, format!("$ {}{exit}", one_line(&cmd, 100)), body, st, dur)
        }
        "fileChange" => {
            let changes: Vec<&Value> = item.get("changes").and_then(Value::as_array).into_iter().flatten().collect();
            let mut names = vec![];
            let mut body = String::new();
            for c in &changes {
                let path = s(c, "path");
                let kind = c.get("kind").map(|k| s(k, "type").to_owned()).unwrap_or_default();
                let moved = c.get("kind").and_then(|k| k.get("move_path").or_else(|| k.get("movePath"))).and_then(Value::as_str);
                names.push(path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned());
                body.push_str(&format!("=== {path} ({kind}{})\n", moved.map(|m| format!(" → {m}")).unwrap_or_default()));
                body.push_str(s(c, "diff"));
                if !body.ends_with('\n') {
                    body.push('\n');
                }
            }
            let shown: Vec<String> = names.iter().take(4).cloned().collect();
            let more = if names.len() > 4 { format!(" +{}", names.len() - 4) } else { String::new() };
            (EventKind::FileChange, format!("Edited {} file(s): {}{more}", changes.len(), shown.join(", ")), body, st, dur)
        }
        "mcpToolCall" => {
            let mut body = format!("arguments:\n{}\n", item.get("arguments").map(pretty).unwrap_or_default());
            if let Some(e) = item.get("error").filter(|e| !e.is_null()) {
                body.push_str(&format!("\nerror: {}\n", s(e, "message")));
            }
            if let Some(r) = item.get("result").filter(|r| !r.is_null()) {
                let mut result = mcp_result_text(r);
                if s(item, "server") == crate::codex::agent::STUDIO_MCP_SERVER
                    && st.as_deref() == Some("completed")
                    && item.get("error").is_none_or(Value::is_null)
                    && r.get("isError").and_then(Value::as_bool) != Some(true)
                {
                    let tool = s(item, "tool");
                    let preview_kind = crate::tool_preview::Kind::for_tool(tool);
                    if preview_kind.is_some() || matches!(tool, "submit_for_review" | "model_from_image" | "extmodels_import") {
                        if let Some(payload) = mcp_json_result(r) {
                            let line = if let Some(kind) = preview_kind {
                                payload.get("previewReceipt").cloned()
                                    .and_then(crate::tool_preview::Reference::parse)
                                    .filter(|r| r.kind() == kind)
                                    .and_then(|r| r.event_line())
                            } else {
                                crate::review::submission::SubmissionLink::from_result(tool, &payload)
                                    .and_then(|link| link.event_line())
                            };
                            if let Some(receipt) = line {
                                body.insert_str(0, &receipt);
                                result = pretty(&payload);
                            }
                        }
                    }
                }
                body.push_str(&format!("\nresult:\n{result}\n"));
            }
            (EventKind::ToolCall, format!("⚙ {}.{}", s(item, "server"), s(item, "tool")), body, st, dur)
        }
        "dynamicToolCall" => {
            let body = format!("arguments:\n{}\n", item.get("arguments").map(pretty).unwrap_or_default());
            (EventKind::ToolCall, format!("⚙ {}", s(item, "tool")), body, st, dur)
        }
        "webSearch" => (EventKind::Other, format!("Web search: {}", one_line(s(item, "query"), 100)), String::new(), None, None),
        "imageView" => (EventKind::Other, format!("Viewed image {}", s(item, "path")), String::new(), None, None),
        "contextCompaction" => (EventKind::Other, "Context compacted".into(), String::new(), None, None),
        "plan" => (EventKind::Other, "Plan".into(), s(item, "text").to_owned(), None, None),
        other => (EventKind::Other, if other.is_empty() { "item".into() } else { other.to_owned() }, String::new(), st, dur),
    }
}

/// Approval / input requests the server sends while a turn runs.
pub fn describe_request(method_name: &str, params: &Value) -> Option<NewEvent> {
    let thread = params.get("threadId").and_then(Value::as_str)?;
    let (title, body) = match method_name {
        method::COMMAND_APPROVAL => {
            let cmd = match params.get("command") {
                Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
                Some(v) => v.as_str().unwrap_or_default().to_owned(),
                None => String::new(),
            };
            (format!("Approval requested: $ {}", one_line(&cmd, 90)), s(params, "reason").to_owned())
        }
        method::FILE_CHANGE_APPROVAL => ("Approval requested: file changes".to_owned(), s(params, "reason").to_owned()),
        method::PERMISSIONS_APPROVAL => ("Permissions requested".to_owned(), pretty(params)),
        m => (format!("Request: {m}"), String::new()),
    };
    Some(NewEvent {
        thread_id: thread.to_owned(),
        turn_id: params.get("turnId").and_then(Value::as_str).map(str::to_owned),
        item_id: None,
        ts_ms: crate::db::now_ms(),
        kind: EventKind::Approval,
        title,
        body,
        status: None,
        duration_ms: None,
        tokens: None,
    })
}

#[derive(Debug, Default)]
struct Budget {
    events: i64,
    bytes: i64,
}

/// Appends timeline rows for every thread of one app-server.
pub struct Recorder {
    db: Db,
    started: HashMap<String, i64>,
    /// Latest `thread/tokenUsage/updated` per turn: (total tokens, title).
    usage: HashMap<String, (i64, String)>,
    /// Latest `turn/diff/updated` per turn.
    diffs: HashMap<String, String>,
    budgets: HashMap<String, Budget>,
}

impl Recorder {
    pub fn new(db: Db) -> Self {
        Self { db, started: HashMap::new(), usage: HashMap::new(), diffs: HashMap::new(), budgets: HashMap::new() }
    }

    pub fn on_event(&mut self, ev: &ServerEvent) {
        match ev {
            ServerEvent::Notification { method, params } => self.on_notification(method, params),
            ServerEvent::Request { method, params, .. } => {
                if let Some(e) = describe_request(method, params) {
                    self.insert(e);
                }
            }
            _ => {}
        }
    }

    pub fn on_notification(&mut self, method_name: &str, p: &Value) {
        let now = crate::db::now_ms();
        let Some(thread) = p.get("threadId").and_then(Value::as_str).map(str::to_owned) else { return };
        let turn = p.get("turnId").and_then(Value::as_str).map(str::to_owned).or_else(|| p.get("turn").and_then(|t| t.get("id")).and_then(Value::as_str).map(str::to_owned));
        let ev = |kind, title: String, body: String| NewEvent {
            thread_id: thread.clone(),
            turn_id: turn.clone(),
            item_id: None,
            ts_ms: now,
            kind,
            title,
            body,
            status: None,
            duration_ms: None,
            tokens: None,
        };
        match method_name {
            method::ITEM_STARTED => {
                if let Some(id) = p.get("item").and_then(|i| i.get("id")).and_then(Value::as_str) {
                    self.started.insert(id.to_owned(), now);
                }
            }
            method::ITEM_COMPLETED => {
                let Some(item) = p.get("item") else { return };
                let id = item.get("id").and_then(Value::as_str).map(str::to_owned);
                let started = id.as_ref().and_then(|i| self.started.remove(i));
                let (kind, title, body, status, dur) = describe_item(item);
                let mut e = ev(kind, title, body);
                e.item_id = id;
                e.status = status;
                e.duration_ms = dur.or_else(|| started.map(|s| (now - s).max(0)));
                self.insert(e);
            }
            method::TURN_STARTED => {
                let mut e = ev(EventKind::Turn, "Turn started".into(), String::new());
                e.status = Some("inProgress".into());
                e.item_id = turn.as_ref().map(|t| format!("turn-start:{t}"));
                self.insert(e);
            }
            method::TURN_COMPLETED => {
                let Some(t) = turn.clone() else { return };
                if let Some(diff) = self.diffs.remove(&t).filter(|d| !d.trim().is_empty()) {
                    let files = diff.lines().filter(|l| l.starts_with("diff --git ")).count();
                    let mut e = ev(EventKind::FileChange, format!("Turn diff: {files} file(s)"), diff);
                    e.item_id = Some(format!("turn-diff:{t}"));
                    self.insert(e);
                }
                if let Some((tokens, title)) = self.usage.remove(&t) {
                    let mut e = ev(EventKind::Usage, title, String::new());
                    e.tokens = Some(tokens);
                    e.item_id = Some(format!("turn-usage:{t}"));
                    self.insert(e);
                }
                let turn_v = p.get("turn").cloned().unwrap_or(Value::Null);
                let status = status_str(&turn_v).unwrap_or_else(|| "completed".into());
                let err = turn_v.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or_default().to_owned();
                let mut e = ev(EventKind::Turn, format!("Turn {status}"), err);
                e.status = Some(status);
                e.duration_ms = turn_v.get("durationMs").and_then(Value::as_i64);
                e.item_id = Some(format!("turn-end:{t}"));
                self.insert(e);
            }
            method::TURN_DIFF_UPDATED => {
                if let (Some(t), Some(d)) = (turn.clone(), p.get("diff").and_then(Value::as_str)) {
                    self.diffs.insert(t, d.to_owned());
                }
            }
            method::THREAD_TOKEN_USAGE_UPDATED => {
                let (Some(t), Some(u)) = (turn.clone(), p.get("tokenUsage")) else { return };
                let n = |k: &str| u.get("total").and_then(|x| x.get(k)).and_then(Value::as_i64).unwrap_or(0);
                let title = format!(
                    "Tokens: {} total (in {} · cached {} · out {} · reasoning {})",
                    n("totalTokens"),
                    n("inputTokens"),
                    n("cachedInputTokens"),
                    n("outputTokens"),
                    n("reasoningOutputTokens")
                );
                self.usage.insert(t, (n("totalTokens"), title));
            }
            method::ERROR => {
                let msg = p.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or("error").to_owned();
                let retry = p.get("willRetry").and_then(Value::as_bool).unwrap_or(false);
                let mut e = ev(EventKind::Error, one_line(&msg, 140), msg);
                e.status = Some(if retry { "will retry".into() } else { "fatal".into() });
                self.insert(e);
            }
            method::THREAD_COMPACTED => self.insert(ev(EventKind::Other, "Context compacted".into(), String::new())),
            _ => {}
        }
    }

    fn insert(&mut self, mut e: NewEvent) {
        let db = self.db.clone();
        let b = self.budgets.entry(e.thread_id.clone()).or_insert_with(|| {
            db.with(|c| {
                c.query_row("SELECT COUNT(*), COALESCE(SUM(LENGTH(CAST(body AS BLOB))),0) FROM thread_events WHERE thread_id=?1", [&e.thread_id], |r| Ok(Budget { events: r.get(0)?, bytes: r.get(1)? }))
            })
            .unwrap_or_default()
        });
        if b.events >= THREAD_EVENTS_CAP && !matches!(e.kind, EventKind::Turn | EventKind::Error) {
            return;
        }
        let (mut body, mut truncated) = cap_body(&e.body, BODY_CAP);
        if b.bytes + body.len() as i64 > THREAD_BYTES_CAP && !body.is_empty() {
            body.clear(); // shown as "not stored (size cap)"; the title is kept
            truncated = true;
        }
        e.body = body;
        match append(&self.db, &e, truncated) {
            Ok(true) => {
                b.events += 1;
                b.bytes += e.body.len() as i64;
            }
            Ok(false) => {}
            Err(err) => tracing::warn!("timeline: {err:#}"),
        }
    }
}

/// Append one row; `false` when its dedupe key was already stored.
pub fn append(db: &Db, e: &NewEvent, truncated: bool) -> Result<bool> {
    db.with(|c| {
        c.execute(
            "INSERT OR IGNORE INTO thread_events(thread_id,turn_id,item_id,ts_ms,kind,title,body,status,duration_ms,tokens,truncated)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![e.thread_id, e.turn_id, e.item_id, e.ts_ms, e.kind.as_str(), e.title, e.body, e.status, e.duration_ms, e.tokens, truncated as i64],
        )
        .map(|n| n > 0)
    })
}

pub fn events(db: &Db, thread: &str) -> Result<Vec<TimelineEvent>> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id,thread_id,turn_id,item_id,ts_ms,kind,title,body,status,duration_ms,tokens,truncated FROM thread_events WHERE thread_id=?1 ORDER BY id",
        )?;
        let rows = st.query_map([thread], |r| {
            Ok(TimelineEvent {
                id: r.get(0)?,
                thread_id: r.get(1)?,
                turn_id: r.get(2)?,
                item_id: r.get(3)?,
                ts_ms: r.get(4)?,
                kind: EventKind::parse(&r.get::<_, String>(5)?),
                title: r.get(6)?,
                body: r.get(7)?,
                status: r.get(8)?,
                duration_ms: r.get(9)?,
                tokens: r.get(10)?,
                truncated: r.get::<_, i64>(11)? != 0,
            })
        })?;
        rows.collect()
    })
}

/// A Codex thread the studio started (the `threads` table).
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadInfo {
    pub thread_id: String,
    pub idea: Option<String>,
    pub task: Option<String>,
    pub role: Role,
    pub cwd: PathBuf,
    pub started_ms: i64,
    pub retired: bool,
    /// Previous thread (fresh-worker handoff) or the thread this one was forked from.
    pub handoff_from: Option<String>,
}

fn thread_row(r: &rusqlite::Row) -> rusqlite::Result<ThreadInfo> {
    Ok(ThreadInfo {
        thread_id: r.get(0)?,
        idea: r.get(1)?,
        task: r.get(2)?,
        role: r.get::<_, String>(3)?.parse().unwrap_or(Role::Orchestrator),
        cwd: PathBuf::from(r.get::<_, String>(4)?),
        started_ms: r.get(5)?,
        retired: r.get::<_, i64>(6)? != 0,
        handoff_from: r.get(7)?,
    })
}

const THREAD_COLS: &str = "thread_id,idea_id,task_id,role,cwd,started_ms,retired,handoff_from";

pub fn idea_threads(db: &Db, idea: &str) -> Result<Vec<ThreadInfo>> {
    db.with(|c| {
        let mut st = c.prepare(&format!("SELECT {THREAD_COLS} FROM threads WHERE idea_id=?1 ORDER BY started_ms"))?;
        let rows = st.query_map([idea], thread_row)?;
        rows.collect()
    })
}

pub fn thread_info(db: &Db, thread: &str) -> Result<Option<ThreadInfo>> {
    db.with(|c| c.query_row(&format!("SELECT {THREAD_COLS} FROM threads WHERE thread_id=?1"), [thread], thread_row).optional())
}

// --------------------------------------------------------------- per-turn commits

/// `refs/studio-turns/<turn>` (turn ids are UUIDv7; anything else is made ref-safe).
pub fn turn_ref(turn_id: &str) -> String {
    let safe: String = turn_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("refs/studio-turns/{safe}")
}

pub fn record_turn_commit(db: &Db, turn_id: &str, thread: Option<&str>, worktree: &Path, commit: &str) -> Result<()> {
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO turn_commits(turn_id,thread_id,worktree,commit_oid,ref_name,ts_ms) VALUES(?1,?2,?3,?4,?5,?6)",
            params![turn_id, thread, worktree.to_string_lossy(), commit, turn_ref(turn_id), crate::db::now_ms()],
        )
        .map(|_| ())
    })
}

/// Snapshot of the worktree right after `turn_id` (tracked + untracked; HEAD and the index are
/// left alone), pinned at [`turn_ref`] and recorded in `turn_commits`.
pub fn snapshot_turn(db: &Db, worktree: &Path, thread: Option<&str>, turn_id: &str) -> Result<String> {
    let oid = crate::checkpoint::snapshot_worktree(worktree, &format!("turn {turn_id}"))?;
    let repo = git2::Repository::open(worktree)?;
    repo.reference(&turn_ref(turn_id), oid, true, "studio turn snapshot")?;
    let commit = oid.to_string();
    record_turn_commit(db, turn_id, thread, worktree, &commit)?;
    Ok(commit)
}

/// Commit recorded for a turn: (commit, worktree).
pub fn turn_commit(db: &Db, turn_id: &str) -> Result<Option<(String, PathBuf)>> {
    db.with(|c| {
        c.query_row("SELECT commit_oid, worktree FROM turn_commits WHERE turn_id=?1", [turn_id], |r| Ok((r.get::<_, String>(0)?, PathBuf::from(r.get::<_, String>(1)?))))
            .optional()
    })
}

/// Turn ids of a thread in order (from the turn markers).
pub fn turn_ids(events: &[TimelineEvent]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in events.iter().filter(|e| e.kind == EventKind::Turn) {
        if let Some(t) = &e.turn_id {
            if !out.contains(t) {
                out.push(t.clone());
            }
        }
    }
    out
}

/// (base, head) commits that show what `turn_id` changed: the previous turn's snapshot (or the
/// snapshot's parent — HEAD when the turn ran) → this turn's snapshot.
pub fn turn_diff_range(db: &Db, events: &[TimelineEvent], turn_id: &str) -> Result<Option<(String, String)>> {
    let Some((head, wt)) = turn_commit(db, turn_id)? else { return Ok(None) };
    let ids = turn_ids(events);
    let pos = ids.iter().position(|t| t == turn_id).unwrap_or(0);
    for prev in ids[..pos].iter().rev() {
        if let Some((c, _)) = turn_commit(db, prev)? {
            return Ok(Some((c, head)));
        }
    }
    let repo = git2::Repository::open(&wt).or_else(|_| git2::Repository::discover(&wt))?;
    let parent = repo.find_commit(git2::Oid::from_str(&head)?)?.parent_id(0)?.to_string();
    Ok(Some((parent, head)))
}

/// Review a finished turn only when its thread and snapshot belong to the selected task.
pub fn task_turn_diff_range(
    db: &Db, idea: &str, task: &str, thread: &str, turn: &str,
) -> Result<Option<(String, String)>> {
    let bound = db.with(|conn| {
        conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM threads th JOIN turn_commits tc ON tc.thread_id=th.thread_id
                WHERE th.idea_id=?1 AND th.task_id=?2 AND th.thread_id=?3 AND tc.turn_id=?4
            )",
            params![idea, task, thread, turn],
            |row| row.get::<_, bool>(0),
        )
    })?;
    if !bound {
        return Ok(None);
    }
    let history = events(db, thread)?;
    if !history.iter().any(|event| event.turn_id.as_deref() == Some(turn) && event.is_turn_end()) {
        return Ok(None);
    }
    turn_diff_range(db, &history, turn)
}

/// Short transcript of a thread through `through_turn`, newest kept when it must be cut — seeds
/// a fresh thread when `thread/fork` is unavailable.
pub fn seed_summary(events: &[TimelineEvent], through_turn: &str, max_chars: usize) -> String {
    let last = events.iter().rposition(|e| e.turn_id.as_deref() == Some(through_turn)).unwrap_or(events.len().saturating_sub(1));
    let mut lines = vec![];
    let mut turn_no = 0;
    for e in events.iter().take(last + 1) {
        let clip = |t: &str, n: usize| -> String {
            let t = t.trim();
            if t.chars().count() > n { format!("{}…", t.chars().take(n).collect::<String>()) } else { t.to_owned() }
        };
        match e.kind {
            EventKind::Turn if e.status.as_deref() == Some("inProgress") => {
                turn_no += 1;
                lines.push(format!("## Turn {turn_no}"));
            }
            EventKind::UserMessage => lines.push(format!("PROMPT: {}", clip(&e.body, 700))),
            EventKind::AgentMessage => lines.push(format!("AGENT: {}", clip(&e.body, 700))),
            EventKind::Command | EventKind::ToolCall | EventKind::Approval => lines.push(format!("- {}", e.title)),
            EventKind::FileChange if !e.item_id.as_deref().unwrap_or_default().starts_with("turn-diff:") => lines.push(format!("- {}", e.title)),
            EventKind::Error => lines.push(format!("ERROR: {}", e.title)),
            _ => {}
        }
    }
    let mut text = lines.join("\n");
    if text.chars().count() > max_chars {
        let keep: String = text.chars().rev().take(max_chars).collect::<Vec<_>>().into_iter().rev().collect();
        text = format!("…(earlier history omitted)\n{keep}");
    }
    text
}

/// 1-based number of `turn_id` within its thread.
pub fn turn_number(events: &[TimelineEvent], turn_id: &str) -> Option<usize> {
    turn_ids(events).iter().position(|t| t == turn_id).map(|i| i + 1)
}

fn short(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_owned() }
}

/// How a fork was created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkInfo {
    pub source_idea: String,
    pub source_thread: String,
    pub turn_id: String,
    pub turn_number: usize,
    pub commit: String,
    /// Files restored exactly as at that turn (a per-turn snapshot existed).
    pub exact_files: bool,
    /// The Codex thread was forked (`thread/fork`); otherwise seeded with a summary.
    pub thread_forked: bool,
    pub instruction: String,
}

pub fn fork_key(idea: &str) -> String {
    format!("fork-of:{idea}")
}

pub fn fork_info(db: &Db, idea: &str) -> Option<ForkInfo> {
    db.meta_get(&fork_key(idea)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
}

impl crate::engine::Studio {
    pub fn timeline_threads(&self, idea: &str) -> Result<Vec<ThreadInfo>> {
        idea_threads(&self.db, idea)
    }

    pub fn timeline_events(&self, thread: &str) -> Result<Vec<TimelineEvent>> {
        events(&self.db, thread)
    }

    /// (base, head) commits for the visual diff of one turn, if it was snapshotted.
    pub fn turn_diff_range(&self, thread: &str, turn_id: &str) -> Result<Option<(String, String)>> {
        let ev = events(&self.db, thread)?;
        turn_diff_range(&self.db, &ev, turn_id)
    }

    /// "Fork from here": a new Quick-Edit-style idea that continues `thread` after `turn_id`
    /// with `instruction`, from the files as they were at that turn.
    pub async fn fork_from_turn(self: Arc<Self>, thread: String, turn_id: String, instruction: String) -> Result<String> {
        use crate::blueprint::GateState;
        use crate::events::{Level, StudioEvent};
        if instruction.trim().is_empty() {
            bail!("say what the fork should do differently");
        }
        let info = thread_info(&self.db, &thread)?.context("unknown thread")?;
        let role = info.role;
        if !role.needs_worktree() {
            bail!("{} works in your project folder, not a worktree — forking is available for worktree agents", role.display_name());
        }
        let src_idea = info.idea.clone().context("this thread is not part of a feature")?;
        let ev = events(&self.db, &thread)?;
        let ended = ev.iter().any(|e| e.turn_id.as_deref() == Some(turn_id.as_str()) && e.is_turn_end());
        if !ended {
            bail!("that turn has not finished yet — fork from a completed turn");
        }
        let n = turn_number(&ev, &turn_id).unwrap_or(0);
        let (commit, exact) = match turn_commit(&self.db, &turn_id)? {
            Some((c, _)) => (c, true),
            None => {
                let branch = crate::worktree::role_branch(&src_idea, role);
                let c = crate::worktree::git(&self.paths.root, &["rev-parse", &branch]).with_context(|| format!("no snapshot for that turn and no branch {branch}"))?;
                (c.trim().to_owned(), false)
            }
        };
        let src_title = self.db.idea(&src_idea)?.map(|r| r.blueprint.map(|b| b.title).unwrap_or(r.title)).unwrap_or_else(|| src_idea.clone());

        let mut bp = crate::blueprint::quick_edit_blueprint(&instruction);
        bp.title = format!("Fork: {}", short(&instruction, 60));
        bp.summary = format!("Fork of “{src_title}” ({}) after turn {n}: {instruction}", role.display_name());
        bp.activated_agents = vec![role];
        bp.constraints = vec![format!("Fork of {src_idea} after turn {n} — keep the earlier work unless told otherwise")];
        let task_id = bp.tasks[0].id.clone();
        let base_detail = format!(
            "FORK FROM HERE — you continue an earlier attempt ({src_idea}, {role_name}) right after its turn {n}. \
             The worktree holds the files {how}. The developer wants this done differently from that point:\n\n{instruction}\n\n\
             Rules: keep the work that was already done unless the instruction says otherwise; follow your AGENT.md; \
             after C# edits call unity_compile until it reports 0 errors; finish with a short summary of what you changed \
             compared to the original attempt. Reply `STATUS: BLOCKED` with the reason if the instruction cannot be done.",
            role_name = role.display_name(),
            how = if exact { "exactly as they were at that point" } else { "of the original attempt's latest commit (that turn had no snapshot)" },
        );
        bp.tasks[0].role = role;
        bp.tasks[0].title = short(&instruction, 60);
        bp.tasks[0].detail = base_detail.clone();

        let idea = self.db.create_idea(&bp.title, &instruction, crate::router::TaskKind::QuickEdit.label(), Some(&format!("fork:{thread}:{turn_id}")))?;
        self.db.meta_set(&format!("quick-edit:{idea}"), "1")?;
        self.db.meta_set(&crate::models::no_auto_merge_key(&idea), "1")?;
        if let Some(o) = crate::models::override_for(&self.db, &src_idea) {
            crate::models::prepare_arm(&self.db, &idea, &o)?; // an A/B arm's fork keeps that arm's model
        }
        crate::worktree::git(&self.paths.root, &["branch", &crate::worktree::integration_branch(&idea), &commit])?;
        let wt = self.worktrees.ensure(role, &idea)?;
        if wt.created && matches!(role, Role::UnitySystems | Role::QaTelemetry) {
            let (main, path, max) = (self.paths.root.clone(), wt.path.clone(), self.config().harness.seed_library_max_gb);
            if let Ok(Err(e)) = tokio::task::spawn_blocking(move || crate::unity_meta::seed_library(&main, &path, max)).await {
                self.log(Level::Warn, "worktree", format!("Library seed skipped: {e:#}"));
            }
        }

        let spec = self.spec(role, Some(&idea), Some(&task_id), &wt.path, SandboxMode::WorkspaceWrite, None);
        let forked = match self.server().await {
            Ok(server) => AgentSession::fork(server, spec, &thread, &turn_id).await,
            Err(e) => Err(e),
        };
        let thread_forked = match forked {
            Ok(s) => {
                self.db.record_thread(&s.thread_id, Some(&idea), Some(&task_id), role, &wt.path, Some(&thread))?;
                if s.spec.local.is_some() {
                    crate::local_models::mark_thread(&self.db, &s.thread_id, s.spec.model.as_deref())?;
                }
                self.log(Level::Info, "timeline", format!("{idea}: forked thread {thread} after turn {n} → {}", s.thread_id));
                self.sessions.lock().await.insert(Self::worker_session_key(&idea, role, &wt.path, None, Some(&task_id)), Arc::new(tokio::sync::Mutex::new(s)));
                true
            }
            Err(e) => {
                self.log(Level::Warn, "timeline", format!("{idea}: thread/fork failed ({e:#}) — starting a fresh thread seeded with the transcript"));
                bp.tasks[0].detail = format!("{base_detail}\n\nWHAT THE ORIGINAL ATTEMPT DID UP TO THAT POINT (summary of its transcript):\n{}", seed_summary(&ev, &turn_id, 8_000));
                false
            }
        };
        let fi = ForkInfo { source_idea: src_idea, source_thread: thread, turn_id, turn_number: n, commit, exact_files: exact, thread_forked, instruction };
        self.db.meta_set(&fork_key(&idea), &serde_json::to_string(&fi)?)?;
        self.db.set_blueprint(&idea, &bp)?;
        let nodes: Vec<_> = bp.to_dag()?.nodes().cloned().collect();
        self.db.upsert_tasks(&idea, &nodes)?;
        self.set_gate(&idea, GateState::Approved)?;
        self.emit(StudioEvent::IdeaCreated { idea: idea.clone(), title: bp.title.clone() });
        self.emit(StudioEvent::BlueprintReady { idea: idea.clone(), blueprint: Box::new(bp) });
        self.emit(StudioEvent::Dag { idea: idea.clone(), nodes });
        tokio::spawn(self.clone().execute(idea.clone()));
        Ok(idea)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn submission_receipt_is_bound_to_successful_managed_tools_and_survives_truncation() {
        use crate::review::submission::SubmissionLink;
        let report = serde_json::json!({
            "queued": true, "reviewItemId": 29,
            "submissionReceipt": {"id": 29, "revision": 2, "sha256": "a".repeat(64)},
            "report": "fixture ".repeat(4000)
        });
        let tool = |name: &str, payload: serde_json::Value| serde_json::json!({
            "type":"mcpToolCall", "status":"completed",
            "server":crate::codex::agent::STUDIO_MCP_SERVER, "tool":name,
            "arguments":{"private":"example"}, "result":{"structuredContent":payload}
        });
        for mut item in [
            tool("submit_for_review", report.clone()),
            tool("model_from_image", serde_json::json!({"review":report})),
            tool("extmodels_import", serde_json::json!({"review":report})),
        ] {
            let (body, truncated) = cap_body(&describe_item(&item).2, BODY_CAP);
            assert!(truncated && SubmissionLink::in_event(&body).is_some());
            item["result"]["isError"] = serde_json::json!(true);
            assert!(SubmissionLink::in_event(&describe_item(&item).2).is_none());
        }
        for item in [
            tool("unity_console", report.clone()),
            tool("model_from_image", report.clone()),
            tool("submit_for_review", serde_json::json!({"queued":true,"reviewItemId":29})),
        ] {
            assert!(SubmissionLink::in_event(&describe_item(&item).2).is_none());
        }
    }

    #[test]
    fn model_receipt_and_report_survive_a_thumbnail_in_the_same_response() {
        let report = json!({"review": {
            "queued": true, "reviewItemId": 29,
            "submissionReceipt": {"id": 29, "revision": 2, "sha256": "a".repeat(64)}
        }});
        let mut item = json!({
            "type": "mcpToolCall", "status": "completed",
            "server": crate::codex::agent::STUDIO_MCP_SERVER, "tool": "extmodels_import",
            "result": {"content": [
                {"type": "text", "text": report.to_string()},
                {"type": "image", "mimeType": "image/png", "data": "fixture_image_bytes"}
            ], "isError": false}
        });
        let body = describe_item(&item).2;
        assert!(crate::review::submission::SubmissionLink::in_event(&body).is_some());
        assert_eq!(serde_json::from_str::<Value>(body.split_once("\nresult:\n").unwrap().1).unwrap(), report);
        assert!(!body.contains("fixture_image_bytes"));
        item["result"]["content"].as_array_mut().unwrap().push(
            json!({"type": "text", "text": "a second and ambiguous text block"})
        );
        assert!(crate::review::submission::SubmissionLink::in_event(&describe_item(&item).2).is_none());
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn generated_image_receipt_survives_thumbnail_and_only_accepts_successful_image_calls() {
        use crate::tool_preview::{Kind, Reference};
        let receipt = json!({
            "kind": Kind::ImageGenerate,
            "effect": "generated-images",
            "capture": "capture-1",
            "sha256": "a".repeat(64)
        });
        let output = json!({"previewReceipt": receipt, "description": "fixture ".repeat(4000)});
        let item = json!({
            "type": "mcpToolCall", "status": "completed",
            "server": crate::codex::agent::STUDIO_MCP_SERVER, "tool": "image_generate",
            "result": {"content": [
                {"type": "text", "text": output.to_string()},
                {"type": "image", "mimeType": "image/png", "data": "fixture_thumbnail"}
            ]}
        });
        let body = describe_item(&item).2;
        assert!(!body.contains("fixture_thumbnail"));
        let (body, truncated) = cap_body(&body, BODY_CAP);
        assert!(truncated);
        assert_eq!(Reference::in_event(&body).unwrap(), Reference::parse(receipt).unwrap());
        for (path, value) in [
            ("/tool", json!("level_generate")),
            ("/server", json!("other-server")),
            ("/status", json!("failed")),
        ] {
            let mut rejected = item.clone();
            *rejected.pointer_mut(path).unwrap() = value;
            assert!(Reference::in_event(&describe_item(&rejected).2).is_none());
        }
        let mut failed = item;
        failed["result"]["isError"] = json!(true);
        assert!(Reference::in_event(&describe_item(&failed).2).is_none());
    }

    fn note(rec: &mut Recorder, m: &str, p: Value) {
        rec.on_notification(m, &p);
    }

    #[test]
    fn body_cap_keeps_head_and_tail() {
        let (s, t) = cap_body("short", 100);
        assert_eq!((s.as_str(), t), ("short", false));
        let long = format!("HEAD{}TAIL", "é".repeat(5000));
        let (s, t) = cap_body(&long, 600);
        assert!(t && s.starts_with("HEAD") && s.ends_with("TAIL"));
        assert!(s.len() < 700, "{}", s.len());
        assert!(s.contains("bytes truncated"));
    }

    #[test]
    fn items_become_readable_rows() {
        let (k, t, b, st, d) = describe_item(&json!({"type":"commandExecution","id":"c1","command":"dotnet build","cwd":"/w","aggregatedOutput":"ok\n","exitCode":0,"durationMs":1500,"status":"completed"}));
        assert_eq!(k, EventKind::Command);
        assert_eq!(t, "$ dotnet build → exit 0");
        assert!(b.contains("cwd: /w") && b.ends_with("ok\n"));
        assert_eq!((st.as_deref(), d), (Some("completed"), Some(1500)));
        let (k, t, b, ..) = describe_item(&json!({"type":"fileChange","id":"f1","status":"completed","changes":[
            {"path":"Assets/Scripts/Player.cs","kind":{"type":"update","move_path":null},"diff":"@@ -1 +1 @@\n-a\n+b\n"},
            {"path":"Assets/Scripts/New.cs","kind":{"type":"add"},"diff":"+class New {}"}]}));
        assert_eq!(k, EventKind::FileChange);
        assert_eq!(t, "Edited 2 file(s): Player.cs, New.cs");
        assert!(b.contains("=== Assets/Scripts/Player.cs (update)\n@@ -1 +1 @@") && b.contains("=== Assets/Scripts/New.cs (add)\n+class New {}\n"));
        let (k, t, b, ..) = describe_item(&json!({"type":"mcpToolCall","id":"m1","server":"gamedev-studio","tool":"unity_compile","status":"completed",
            "arguments":{"wait":true},"result":{"content":[{"type":"text","text":"0 errors"}]},"durationMs":20}));
        assert_eq!((k, t.as_str()), (EventKind::ToolCall, "⚙ gamedev-studio.unity_compile"));
        assert!(b.contains("\"wait\": true") && b.contains("result:\n0 errors"));
        let (k, t, ..) = describe_item(&json!({"type":"userMessage","id":"u1","content":[{"type":"text","text":"Make the hook\nmore"},{"type":"skill","name":"recast","path":"/s"}]}));
        assert_eq!((k, t.as_str()), (EventKind::UserMessage, "Prompt: Make the hook"));
        let (k, t, b, ..) = describe_item(&json!({"type":"reasoning","id":"r1","summary":["Look at Player first"],"content":[]}));
        assert_eq!((k, t.as_str(), b.as_str()), (EventKind::Reasoning, "Reasoning: Look at Player first", "Look at Player first"));
        assert_eq!(describe_item(&json!({"type":"brandNew","id":"x"})).0, EventKind::Other);
        let a = describe_request(method::COMMAND_APPROVAL, &json!({"threadId":"t","turnId":"u","itemId":"c","command":"rm -rf Library","reason":"needs write"})).unwrap();
        assert_eq!((a.kind, a.title.as_str(), a.body.as_str()), (EventKind::Approval, "Approval requested: $ rm -rf Library", "needs write"));
    }

    #[test]
    fn recorder_persists_a_turn_with_usage_diff_and_dedupe() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = Recorder::new(db.clone());
        note(&mut rec, method::TURN_STARTED, json!({"threadId":"t1","turn":{"id":"u1","items":[],"status":"inProgress"}}));
        note(&mut rec, method::ITEM_STARTED, json!({"threadId":"t1","turnId":"u1","item":{"type":"agentMessage","id":"a1","text":""}}));
        note(&mut rec, method::AGENT_MESSAGE_DELTA, json!({"threadId":"t1","turnId":"u1","itemId":"a1","delta":"Hi"}));
        let done = json!({"threadId":"t1","turnId":"u1","item":{"type":"agentMessage","id":"a1","text":"Done: jump is 7"}});
        note(&mut rec, method::ITEM_COMPLETED, done.clone());
        note(&mut rec, method::ITEM_COMPLETED, done); // replayed → ignored
        note(&mut rec, method::TURN_DIFF_UPDATED, json!({"threadId":"t1","turnId":"u1","diff":"diff --git a/x b/x\n+1\n"}));
        note(&mut rec, method::THREAD_TOKEN_USAGE_UPDATED, json!({"threadId":"t1","turnId":"u1","tokenUsage":{"total":{"totalTokens":900,"inputTokens":800,"cachedInputTokens":100,"outputTokens":100,"reasoningOutputTokens":20},"last":{"totalTokens":900,"inputTokens":800,"cachedInputTokens":100,"outputTokens":100}}}));
        note(&mut rec, method::THREAD_TOKEN_USAGE_UPDATED, json!({"threadId":"t1","turnId":"u1","tokenUsage":{"total":{"totalTokens":1500,"inputTokens":1300,"cachedInputTokens":100,"outputTokens":200},"last":{"totalTokens":600,"inputTokens":500,"cachedInputTokens":0,"outputTokens":100}}}));
        note(&mut rec, method::ERROR, json!({"threadId":"t1","turnId":"u1","willRetry":true,"error":{"message":"stream disconnected"}}));
        note(&mut rec, method::TURN_COMPLETED, json!({"threadId":"t1","turn":{"id":"u1","items":[],"status":"completed","durationMs":4200}}));
        note(&mut rec, method::ITEM_COMPLETED, json!({"turnId":"u9","item":{"type":"agentMessage","id":"z"}})); // no thread → dropped
        let ev = events(&db, "t1").unwrap();
        let kinds: Vec<EventKind> = ev.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, vec![EventKind::Turn, EventKind::AgentMessage, EventKind::Error, EventKind::FileChange, EventKind::Usage, EventKind::Turn]);
        assert_eq!(ev[1].title, "Done: jump is 7");
        assert!(ev[1].duration_ms.is_some());
        assert_eq!(ev[2].status.as_deref(), Some("will retry"));
        assert_eq!(ev[3].title, "Turn diff: 1 file(s)");
        assert_eq!(ev[4].tokens, Some(1500));
        assert!(ev[5].is_turn_end() && ev[5].duration_ms == Some(4200) && ev[5].title == "Turn completed");
        assert!(!ev[0].is_turn_end());
        assert_eq!(turn_ids(&ev), vec!["u1"]);
        assert_eq!(turn_number(&ev, "u1"), Some(1));
        assert!(rec.started.is_empty() && rec.usage.is_empty() && rec.diffs.is_empty(), "per-turn buffers are released");
    }

    #[test]
    fn per_thread_caps_truncate_and_drop_bodies() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = Recorder::new(db.clone());
        let big = "x".repeat(BODY_CAP * 3);
        for i in 0..400 {
            note(&mut rec, method::ITEM_COMPLETED, json!({"threadId":"t1","turnId":"u1","item":{"type":"agentMessage","id":format!("a{i}"),"text":big}}));
        }
        let ev = events(&db, "t1").unwrap();
        assert_eq!(ev.len(), 400, "titles keep coming after the byte cap");
        assert!(ev.iter().all(|e| e.truncated));
        assert!(ev[0].body.len() <= BODY_CAP + 64);
        let stored: i64 = ev.iter().map(|e| e.body.len() as i64).sum();
        assert!(stored <= THREAD_BYTES_CAP, "{stored}");
        assert!(ev.last().unwrap().body.is_empty());
        // another thread has its own budget
        note(&mut rec, method::ITEM_COMPLETED, json!({"threadId":"t2","turnId":"u2","item":{"type":"agentMessage","id":"b","text":"hello"}}));
        assert_eq!(events(&db, "t2").unwrap()[0].body, "hello");
        // a fresh recorder resumes the stored budget from the db
        let mut rec2 = Recorder::new(db.clone());
        note(&mut rec2, method::ITEM_COMPLETED, json!({"threadId":"t1","turnId":"u1","item":{"type":"agentMessage","id":"late","text":format!("late {big}")}}));
        assert_eq!(rec2.budgets["t1"].bytes, stored);
        let last = events(&db, "t1").unwrap().pop().unwrap();
        assert!(last.body.is_empty() && last.truncated && last.title.starts_with("late x"));
    }

    #[test]
    fn event_count_cap_keeps_turn_markers() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = Recorder::new(db.clone());
        rec.budgets.insert("t".into(), Budget { events: THREAD_EVENTS_CAP, bytes: 0 });
        note(&mut rec, method::ITEM_COMPLETED, json!({"threadId":"t","turnId":"u","item":{"type":"agentMessage","id":"a","text":"x"}}));
        note(&mut rec, method::TURN_COMPLETED, json!({"threadId":"t","turn":{"id":"u","items":[],"status":"failed","error":{"message":"boom"}}}));
        let ev = events(&db, "t").unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!((ev[0].title.as_str(), ev[0].body.as_str()), ("Turn failed", "boom"));
    }

    #[test]
    fn turn_snapshots_map_turns_to_commits_and_diff_ranges() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        let db = Db::open_in_memory().unwrap();
        let head0 = crate::worktree::git(root, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();
        let mut rec = Recorder::new(db.clone());
        for (turn, content) in [("u1", "one"), ("u2", "two")] {
            note(&mut rec, method::TURN_STARTED, json!({"threadId":"t1","turn":{"id":turn,"items":[],"status":"inProgress"}}));
            std::fs::write(root.join("note.txt"), content).unwrap();
            note(&mut rec, method::TURN_COMPLETED, json!({"threadId":"t1","turn":{"id":turn,"items":[],"status":"completed"}}));
            snapshot_turn(&db, root, Some("t1"), turn).unwrap();
        }
        // HEAD and the index were not touched; the snapshot pins the untracked file
        assert_eq!(crate::worktree::git(root, &["rev-parse", "HEAD"]).unwrap().trim(), head0);
        assert!(crate::worktree::git(root, &["status", "--porcelain"]).unwrap().contains("?? note.txt"));
        let (c2, wt) = turn_commit(&db, "u2").unwrap().unwrap();
        assert_eq!(wt, root);
        assert_eq!(crate::worktree::git(root, &["rev-parse", &turn_ref("u2")]).unwrap().trim(), c2);
        assert_eq!(crate::worktree::git(root, &["show", &format!("{c2}:note.txt")]).unwrap(), "two");
        let ev = events(&db, "t1").unwrap();
        let (c1, _) = turn_commit(&db, "u1").unwrap().unwrap();
        assert_eq!(turn_diff_range(&db, &ev, "u2").unwrap(), Some((c1.clone(), c2)));
        assert_eq!(turn_diff_range(&db, &ev, "u1").unwrap(), Some((head0, c1)));
        assert_eq!(turn_diff_range(&db, &ev, "nope").unwrap(), None);
        db.record_thread("t1", Some("idea"), Some("task"), Role::UnitySystems, root, None).unwrap();
        assert_eq!(task_turn_diff_range(&db, "idea", "task", "t1", "u2").unwrap(),
            Some((turn_commit(&db, "u1").unwrap().unwrap().0, turn_commit(&db, "u2").unwrap().unwrap().0)));
        assert!(task_turn_diff_range(&db, "idea", "sibling", "t1", "u2").unwrap().is_none());
        assert!(task_turn_diff_range(&db, "other-idea", "task", "t1", "u2").unwrap().is_none());
        assert!(task_turn_diff_range(&db, "idea", "task", "other-thread", "u2").unwrap().is_none());
        snapshot_turn(&db, root, Some("t1"), "unfinished").unwrap();
        assert!(task_turn_diff_range(&db, "idea", "task", "t1", "unfinished").unwrap().is_none());
        record_turn_commit(&db, "u2", Some("other-thread"), root, &turn_commit(&db, "u2").unwrap().unwrap().0).unwrap();
        assert!(task_turn_diff_range(&db, "idea", "task", "t1", "u2").unwrap().is_none());
        assert_eq!(turn_ref("a/b:c"), "refs/studio-turns/a_b_c");
    }

    #[test]
    fn seed_summary_is_bounded_and_stops_at_the_turn() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = Recorder::new(db.clone());
        for (i, t) in ["u1", "u2"].iter().enumerate() {
            note(&mut rec, method::TURN_STARTED, json!({"threadId":"t","turn":{"id":t,"items":[],"status":"inProgress"}}));
            note(&mut rec, method::ITEM_COMPLETED, json!({"threadId":"t","turnId":t,"item":{"type":"userMessage","id":format!("p{i}"),"content":[{"type":"text","text":format!("prompt {i}")}]}}));
            note(&mut rec, method::ITEM_COMPLETED, json!({"threadId":"t","turnId":t,"item":{"type":"commandExecution","id":format!("c{i}"),"command":format!("cmd{i}"),"aggregatedOutput":"x","exitCode":0}}));
            note(&mut rec, method::TURN_COMPLETED, json!({"threadId":"t","turn":{"id":t,"items":[],"status":"completed"}}));
        }
        let ev = events(&db, "t").unwrap();
        let s = seed_summary(&ev, "u1", 10_000);
        assert!(s.contains("## Turn 1") && s.contains("PROMPT: prompt 0") && s.contains("- $ cmd0 → exit 0"));
        assert!(!s.contains("prompt 1") && !s.contains("Turn 2"));
        let all = seed_summary(&ev, "u2", 10_000);
        assert!(all.contains("PROMPT: prompt 1"));
        let cut = seed_summary(&ev, "u2", 30);
        assert!(cut.starts_with("…(earlier history omitted)") && cut.ends_with("- $ cmd1 → exit 0"));
    }

    #[tokio::test]
    async fn fork_request_matches_official_schema() {
        use crate::codex::agent::{AgentSpec, McpBinding};
        use crate::codex::protocol::AskForApproval;
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/codex-schema-0.177.0/ClientRequest.json");
        let schema: Value = serde_json::from_str(&std::fs::read_to_string(dir).unwrap()).unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let spec = AgentSpec {
            role: Role::UnitySystems,
            idea: Some("idea-0007-fork".into()),
            task: Some("quick-edit".into()),
            cwd: tmp.path().join("unity-systems-idea-0007-fork"),
            sandbox: SandboxMode::WorkspaceWrite,
            approval: AskForApproval::OnRequest,
            model: Some("gpt-b".into()),
            effort: Some("high".into()),
            developer_instructions: "rules".into(),
            mcp: Some(McpBinding { exe: PathBuf::from("/opt/studio/gamedev-studio-mcp"), project_root: tmp.path().to_path_buf(), persona: None }),
            extra_mcp: vec![],
            local: None,
        };
        let p = spec.fork_params("thread-src", "turn-3");
        assert_eq!(p.last_turn_id.as_deref(), Some("turn-3"));
        assert!(p.exclude_turns);
        let (client, mut fake) = crate::codex::client::fake::pair();
        let h = tokio::spawn(async move { AgentSession::fork(client, spec, "thread-src", "turn-3").await.map(|s| s.thread_id.clone()) });
        let req = fake.recv().await;
        fake.reply(&req, json!({"thread": {"id": "thread-fork"}, "model": "gpt-b", "modelProvider": "openai", "cwd": "/x", "approvalPolicy": "on-request",
            "approvalsReviewer": "user", "sandbox": {"type": "workspaceWrite"}})).await;
        assert_eq!(h.await.unwrap().unwrap(), "thread-fork");
        let errs: Vec<String> = validator.iter_errors(&req).map(|e| format!("{e} at {}", e.instance_path())).collect();
        assert!(errs.is_empty(), "thread/fork does not match the official schema:\n{}\n{req:#}", errs.join("\n"));
        assert_eq!(req["method"], "thread/fork");
        let params = &req["params"];
        assert_eq!((params["threadId"].as_str(), params["lastTurnId"].as_str()), (Some("thread-src"), Some("turn-3")));
        assert!(params["cwd"].as_str().unwrap().ends_with("unity-systems-idea-0007-fork"));
        let args = params["config"]["mcp_servers.gamedev-studio.args"].as_array().unwrap();
        assert!(args.iter().any(|a| a.as_str().is_some_and(|a| a.ends_with("unity-systems-idea-0007-fork"))), "the forked thread gets its own MCP binding for the new worktree");
        assert_eq!(params["model"], "gpt-b");
    }

    async fn wait_for<T>(rx: &crate::events::EventRx, secs: u64, mut f: impl FnMut(crate::events::StudioEvent) -> Option<T>) -> T {
        tokio::time::timeout(std::time::Duration::from_secs(secs), async {
            loop {
                if let Some(t) = f(rx.recv().await.expect("event channel closed")) {
                    return t;
                }
            }
        })
        .await
        .expect("timed out waiting for a studio event")
    }

    /// Quick Edit turn → per-turn snapshot → "Fork from here" → `thread/fork` + a turn on the
    /// forked thread in a new worktree that starts from the snapshot → reviewable diff, never auto-merged.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn fork_from_turn_end_to_end() {
        use crate::events::StudioEvent;
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path().to_path_buf();
        std::fs::write(root.join(".gitignore"), "/worktrees/\n/Library/\n/_Staging/\n/.gamedev-studio/\n").unwrap();
        std::fs::create_dir_all(root.join(".gamedev-agent")).unwrap();
        std::fs::write(root.join(".gamedev-agent/GLOBAL_RULES.md"), "rules").unwrap();
        std::fs::create_dir_all(root.join("Packages/com.studio.agentbridge")).unwrap();
        std::fs::write(root.join("Packages/com.studio.agentbridge/package.json"), "{}").unwrap();
        crate::worktree::commit_all(&root, "bundle").unwrap();
        let mut cfg = crate::config::StudioConfig::default();
        cfg.harness.notifications = false;
        cfg.autopilot.auto_merge_to_main = true; // forks must still never auto-merge
        let (tx, rx) = crate::events::channel();
        let studio = crate::engine::Studio::open(&root, cfg, tx).await.unwrap();
        let (client, mut fake) = crate::codex::client::fake::pair();
        studio.inject_server(client).await;

        // 1. a Quick Edit runs one turn
        let first = studio.clone().quick_edit("increase Dash speed to 7".into()).await.unwrap();
        let ts = fake.recv().await;
        assert_eq!(ts["method"], "thread/start");
        fake.reply(&ts, json!({"thread":{"id":"th1"},"model":"m"})).await;
        let turn = fake.recv().await;
        fake.reply(&turn, json!({"turn":{"id":"u1","items":[],"status":"inProgress"}})).await;
        let wt1 = PathBuf::from(ts["params"]["cwd"].as_str().unwrap());
        std::fs::write(wt1.join("Assets/_Project/Scripts/A.cs"), "class A { float speed = 7f; }\n").unwrap();
        fake.send(json!({"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"u1","items":[],"status":"completed"}}})).await;
        wait_for(&rx, 30, |e| matches!(e, StudioEvent::DiffReady { ref idea, .. } if *idea == first).then_some(())).await;

        // the turn was pinned (the global tap is not attached to an injected server: feed the recorder by hand)
        let (snap, _) = turn_commit(&studio.db, "u1").unwrap().expect("turn snapshot recorded at turn/completed");
        assert!(crate::worktree::git(&root, &["show", &format!("{snap}:Assets/_Project/Scripts/A.cs")]).unwrap().contains("7f"));
        let mut rec = Recorder::new(studio.db.clone());
        rec.on_notification(method::TURN_STARTED, &json!({"threadId":"th1","turn":{"id":"u1","items":[],"status":"inProgress"}}));
        assert!(studio.clone().fork_from_turn("th1".into(), "u1".into(), "make it 9".into()).await.is_err(), "turn not finished in the timeline yet");
        rec.on_notification(method::TURN_COMPLETED, &json!({"threadId":"th1","turn":{"id":"u1","items":[],"status":"completed"}}));

        // 2. fork from that turn
        let s2 = studio.clone();
        let h = tokio::spawn(async move { s2.fork_from_turn("th1".into(), "u1".into(), "make it 9 instead".into()).await });
        let fork = fake.recv().await;
        assert_eq!(fork["method"], "thread/fork");
        assert_eq!((fork["params"]["threadId"].as_str(), fork["params"]["lastTurnId"].as_str()), (Some("th1"), Some("u1")));
        let wt2 = PathBuf::from(fork["params"]["cwd"].as_str().unwrap());
        assert_ne!(wt2, wt1);
        assert!(std::fs::read_to_string(wt2.join("Assets/_Project/Scripts/A.cs")).unwrap().contains("7f"), "the fork starts from the turn's files");
        fake.reply(&fork, json!({"thread":{"id":"th2"},"model":"m"})).await;
        let idea = h.await.unwrap().unwrap();
        assert!(studio.is_quick_edit(&idea));
        assert!(crate::models::auto_merge_blocked(&studio.db, &idea));
        let fi = fork_info(&studio.db, &idea).unwrap();
        assert!(fi.exact_files && fi.thread_forked && fi.turn_number == 1 && fi.commit == snap && fi.source_idea == first);

        // 3. the forked thread runs the task (no new thread/start)
        let t2 = fake.recv().await;
        assert_eq!((t2["method"].as_str(), t2["params"]["threadId"].as_str()), (Some("turn/start"), Some("th2")));
        assert!(t2["params"]["input"][0]["text"].as_str().unwrap().contains("FORK FROM HERE"));
        fake.reply(&t2, json!({"turn":{"id":"u2","items":[],"status":"inProgress"}})).await;
        std::fs::write(wt2.join("Assets/_Project/Scripts/A.cs"), "class A { float speed = 9f; }\n").unwrap();
        fake.send(json!({"method":"turn/completed","params":{"threadId":"th2","turn":{"id":"u2","items":[],"status":"completed"}}})).await;
        let diff = wait_for(&rx, 30, |e| match e {
            StudioEvent::DiffReady { idea: i, diff, .. } if i == idea => Some(diff),
            _ => None,
        })
        .await;
        assert!(diff.files.iter().any(|f| f.path == "Assets/_Project/Scripts/A.cs"), "{diff:?}");
        assert!(studio.main_merge_commit(&idea).is_none(), "never auto-merged");
        assert_eq!(std::fs::read_to_string(root.join("Assets/_Project/Scripts/A.cs")).unwrap(), "class A {}\n");
        let th = thread_info(&studio.db, "th2").unwrap().unwrap();
        assert_eq!((th.handoff_from.as_deref(), th.idea.as_deref()), (Some("th1"), Some(idea.as_str())));
        assert!(turn_commit(&studio.db, "u2").unwrap().is_some());
        studio.shutdown().await;
    }
}
