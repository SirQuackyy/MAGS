//! Local read-only result inspection. No file lookups, argument playback,
//! schema changes, approval actions or external links are exposed here.
use super::tool_inspector::contracts::unique_value;
use serde_json::{Map, Value};
use std::sync::{Arc, Weak};

#[cfg(test)]
mod tests;
mod backlog;
mod jam_schedule;
mod mesh_audit;
mod readiness;
mod shader;
mod system_kits;
mod usage;
mod view;

const BYTES: usize = 64 * 1024;
const MAX_NODES: usize = 4096;
const MAX_DEPTH: usize = 24;
const ROWS: usize = 6;
const CHARS: usize = 480;
const LIMIT: &str =
    "JSON exceeds 4,096 values or 24 levels. Open the source in its authoring tool.";
const INVALID: &str = "Invalid or ambiguous JSON. Check UTF-8, duplicate fields and nesting.";
const HIDDEN: &str = "••• hidden";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Local,
    History,
}

/// History is stored as a single text envelope that may contain private
/// arguments, rejected calls, text blocks or a truncated JSON tail. Accept
/// only one unambiguous, complete result from the managed server.
pub(in crate::app) fn recorded_result<'a>(
    title: &str,
    body: &'a str,
    truncated: bool,
    complete: bool,
    role: studio_core::Role,
) -> Result<&'a str, &'static str> {
    if recorded_tool(title, role).is_none() {
        return Err("Only recognized Studio tool results for this role can be inspected.");
    }
    if !complete {
        return Err("This call did not complete. Arguments and error details stay private.");
    }
    if truncated || body.len() > studio_core::timeline::BODY_CAP {
        return Err("Only a partial record was saved. No complete result is available.");
    }
    let body = if studio_core::tool_preview::Reference::in_event(body).is_some()
        || studio_core::review::submission::SubmissionLink::in_event(body).is_some()
    {
        body.split_once('\n').map_or(body, |(_, rest)| rest)
    } else {
        body
    };
    let (args, result) = body
        .strip_prefix("arguments:\n")
        .and_then(|b| b.split_once("\n\nresult:\n"))
        .ok_or("No separate result was recorded.")?;
    if !args.trim().starts_with('{')
        || !unique_value(args).is_some_and(|v| v.is_object())
        || result.contains("\n\nresult:\n")
    {
        return Err("The recorded result cannot be separated safely from its inputs.");
    }
    let result = result.trim();
    if result.is_empty() {
        return Err("The recorded result was empty.");
    }
    Ok(result)
}

pub(in crate::app) fn recorded_tool(title: &str, role: studio_core::Role) -> Option<&str> {
    title
        .strip_prefix("⚙ ")?
        .strip_prefix(studio_core::codex::agent::STUDIO_MCP_SERVER)?
        .strip_prefix('.')
        .filter(|id| studio_core::capability_catalog::tools().any(|known| known == *id) && role.may_call(id))
}

pub(in crate::app) fn soak_run(result: &str) -> Option<String> {
    let value = unique_value(result)?;
    let id = value.get("run")?.as_str()?;
    if !value.get("stats").is_some_and(|stats| stats.is_null() || stats.is_object())
        || !value.get("findings").is_some_and(serde_json::Value::is_array)
    {
        return None;
    }
    (!id.is_empty() && id.len() <= 128 && id.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| id.to_owned())
}

#[test]
fn saved_soak_link_requires_one_local_run_identity_and_a_report() {
    assert_eq!(soak_run(r#"{"run":"1797688800000-idle","stats":null,"findings":[]}"#).as_deref(), Some("1797688800000-idle"));
    for rejected in [
        r#"{"runs":[{"id":"1797688800000-idle"}]}"#,
        r#"{"run":"../previous","stats":{},"findings":[]}"#,
        r#"{"run":"a","run":"b","stats":{},"findings":[]}"#,
        r#"{"run":"a","status":"failed"}"#,
    ] {
        assert!(soak_run(rejected).is_none());
    }
}

fn bounded(s: &str, limit: usize) -> String {
    let mut chars = s.chars();
    let mut clipped: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        clipped.push('…');
    }
    clipped
}

fn private_key(key: &str) -> bool {
    let key = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect::<String>();
    [
        "secret",
        "password",
        "passphrase",
        "authentication",
        "authcode",
        "bearer",
        "nonce",
        "accesscode",
        "passwd",
        "token",
        "authorization",
        "authheader",
        "credential",
        "cookie",
        "privatekey",
        "apikey",
        "accesskey",
        "sessionid",
        "signature",
        "signedurl",
        "arguments",
        "prompt",
        "headers",
        "environmentvariables",
        "connectionstring",
        "requestbody",
        "clientkey",
        "privatepath",
    ]
    .iter()
    .any(|k| key.contains(k))
        || matches!(
            key.as_str(),
            "key"
                | "env"
                | "auth"
                | "args"
                | "params"
                | "request"
                | "input"
                | "inputs"
                | "credentials"
                | "query"
                | "pwd"
        )
}

fn risky_text(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "bearer ",
        "://",
        "-----begin",
        "ghp_",
        "github_pat_",
        "sk-",
        "xoxb-",
        "eyj",
        "akia",
        "/users/",
        "/home/",
        ":\\",
        "password",
        "token=",
        "api_key",
        "apikey",
        "secret=",
        "authorization:",
    ]
    .iter()
    .any(|v| lower.contains(v))
        || s.chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || s.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '+' | '-' | '='))
            .any(|part| part.len() >= 28)
}

// A history event can echo the prompt, file contents, user-entered paths or
// private machine state. Only report known field labels, counts and enums.
fn known_field(key: &str) -> bool {
    const NAMES: &str = "id name status kind type version ok success passed failed valid message reason result results \
        errors error warnings warning issues findings summary counts count total added removed changed \
        created skipped missing files file bytes size sizeBytes path preview previews assets items \
        rows columns values stats metrics time duration durationMs frames fps samples width height \
        channels sampleRate vertices triangles meshes materials textures animations clips tracks \
        layers objects components children bounds position rotation scale x y z w r g b a min max mean \
        severity score tests checks level dps ttk health damage cost confidence data output";
    NAMES.split_ascii_whitespace().any(|name| name == key)
}

fn field_name(k: &str, mode: Mode) -> bool {
    k.is_empty()
        || k.len() > 64
        || private_key(k)
        || risky_text(k)
        || mode == Mode::History && !known_field(k)
}

fn safe_status(s: &str) -> bool {
    matches!(
        s,
        "ok" | "failed"
            | "warning"
            | "error"
            | "info"
            | "pass"
            | "passed"
            | "success"
            | "complete"
            | "completed"
            | "pending"
            | "skipped"
            | "ready"
            | "blocked"
            | "unknown"
            | "png"
            | "wav"
            | "mesh"
            | "model"
            | "image"
            | "audio"
            | "texture"
    )
}

fn sanitize(
    v: &mut Value,
    mode: Mode,
    status_field: bool,
    depth: usize,
    remaining: &mut usize,
    hidden: &mut usize,
) -> Result<(), &'static str> {
    if depth > MAX_DEPTH || *remaining == 0 {
        return Err(LIMIT);
    }
    *remaining -= 1;
    match v {
        Value::Object(obj) => {
            if obj.len() > *remaining {
                return Err(LIMIT);
            }
            let old = std::mem::take(obj);
            let mut clean = Map::new();
            for (index, (k, mut item)) in old.into_iter().enumerate() {
                if *remaining == 0 {
                    return Err(LIMIT);
                }
                if field_name(&k, mode) {
                    // Skip the entire private subtree, including its field name.
                    *hidden += 1;
                    *remaining -= 1;
                    let name = format!("⟪hidden field {}⟫", index + 1);
                    if clean.insert(name, Value::from(HIDDEN)).is_some() {
                        return Err(INVALID);
                    }
                } else {
                    let status_field = matches!(
                        k.as_str(),
                        "status" | "severity" | "type" | "kind" | "level"
                    );
                    sanitize(&mut item, mode, status_field, depth + 1, remaining, hidden)?;
                    if clean.insert(k, item).is_some() {
                        return Err(INVALID);
                    }
                }
            }
            *obj = clean;
        }
        Value::Array(items) => {
            if items.len() > *remaining {
                return Err(LIMIT);
            }
            for item in items {
                sanitize(item, mode, false, depth + 1, remaining, hidden)?;
            }
        }
        Value::String(s)
            if risky_text(s) || mode == Mode::History && (!status_field || !safe_status(s)) =>
        {
            *hidden += 1;
            *s = HIDDEN.into();
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open(usize),
    Up,
    Root,
    Prev,
    Next,
    First,
    Last,
    Json,
}

pub(in crate::app) struct Request {
    stamp: Weak<()>,
    action: Action,
}

// A document can stay cached while another panel is open. Retire only the
// painted click when the page changes, leaving the user's place intact.
struct Painted {
    page: Weak<()>,
    request: Request,
}

impl Painted {
    fn current(&self, page: &Arc<()>) -> Option<&Request> {
        self.page
            .ptr_eq(&Arc::downgrade(page))
            .then_some(&self.request)
    }
}

pub(in crate::app) struct Document {
    tree: Value,
    shader: Option<shader::ShaderCheck>,
    mesh_audit: Option<mesh_audit::MeshAudit>,
    readiness: Option<readiness::Readiness>,
    system_kits: Option<system_kits::KitList>,
    usage: Option<usage::SavedUsage>,
    jam_schedule: Option<jam_schedule::SavedSchedule>,
    backlog: Option<backlog::SavedBacklog>,
    path: Vec<usize>,
    page: usize,
    json: Option<Vec<String>>,
    field_page: usize,
    stamp: Arc<()>,
    hidden: usize,
    mode: Mode,
}

fn length(v: &Value) -> usize {
    match v {
        Value::Array(items) => items.len(),
        Value::Object(obj) => obj.len(),
        _ => 0,
    }
}

fn entry(v: &Value, i: usize) -> Option<(String, &Value)> {
    match v {
        Value::Array(items) => Some((format!("[{i}]"), items.get(i)?)),
        Value::Object(obj) => obj.iter().nth(i).map(|(k, v)| (k.clone(), v)),
        _ => None,
    }
}

fn summary(v: &Value) -> String {
    match v {
        Value::Object(obj) => format!("{} fields", obj.len()),
        Value::Array(items) => format!("{} items", items.len()),
        Value::String(s) => bounded(s, 95),
        _ => v.to_string(),
    }
}

impl Document {
    pub(in crate::app) fn local(input: &[u8], bytes: u64) -> Result<Self, &'static str> {
        if bytes != input.len() as u64 || input.len() > BYTES {
            return Err("Over 64 KiB. A partial file cannot be inspected as JSON.");
        }
        Self::parse(
            std::str::from_utf8(input).map_err(|_| INVALID)?,
            Mode::Local,
            None,
        )
    }

    pub(in crate::app) fn history(text: &str, tool: Option<&str>) -> Result<Self, &'static str> {
        Self::parse(text, Mode::History, tool)
    }

    fn parse(text: &str, mode: Mode, tool: Option<&str>) -> Result<Self, &'static str> {
        if text.len() > BYTES {
            return Err(LIMIT);
        }
        let mut tree =
            unique_value(text.strip_prefix('\u{feff}').unwrap_or(text)).ok_or(INVALID)?;
        if !matches!(tree, Value::Array(_) | Value::Object(_)) {
            return Err("Expected a JSON object or list.");
        }
        let shader = (tool == Some("shader_check"))
            .then(|| shader::ShaderCheck::read(&tree))
            .flatten();
        let mesh_audit = (tool == Some("mesh_budget_and_rig_auditor"))
            .then(|| mesh_audit::MeshAudit::read(&tree))
            .flatten();
        let readiness = (tool == Some("doctor_quick"))
            .then(|| readiness::Readiness::read(&tree))
            .flatten();
        let system_kits = (tool == Some("system_kits_list"))
            .then(|| system_kits::KitList::read(&tree))
            .flatten();
        let usage = (tool == Some("usage_report"))
            .then(|| usage::SavedUsage::read(&tree))
            .flatten();
        let jam_schedule = (tool == Some("jam_status"))
            .then(|| jam_schedule::SavedSchedule::read(&tree))
            .flatten();
        let backlog = (tool == Some("backlog"))
            .then(|| backlog::SavedBacklog::read(&tree))
            .flatten();
        let mut hidden = 0;
        let mut remaining = MAX_NODES;
        sanitize(&mut tree, mode, false, 0, &mut remaining, &mut hidden)?;
        Ok(Self {
            tree,
            shader,
            mesh_audit,
            readiness,
            system_kits,
            usage,
            jam_schedule,
            backlog,
            path: vec![],
            page: 0,
            json: None,
            field_page: 0,
            stamp: Arc::new(()),
            hidden,
            mode,
        })
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_shows_shader_check(&self) -> bool {
        self.path.is_empty() && self.json.is_none()
            && self.shader.as_ref().is_some_and(shader::ShaderCheck::matches_lab_fixture)
    }

    fn current(&self) -> (&Value, String) {
        let mut v = &self.tree;
        let mut label = String::from("Root");
        for &i in &self.path {
            let (key, item) = entry(v, i).expect("only existing entries can be opened");
            label.push_str(" › ");
            label.push_str(&key);
            v = item;
        }
        (v, label)
    }

    fn pages(&self) -> usize {
        self.json
            .as_ref()
            .map_or_else(|| length(self.current().0).div_ceil(ROWS).max(1), Vec::len)
    }

    fn request(&self, action: Action) -> Request {
        Request {
            stamp: Arc::downgrade(&self.stamp),
            action,
        }
    }

    fn painted(&self, action: Action, page: &Arc<()>) -> Painted {
        Painted {
            page: Arc::downgrade(page),
            request: self.request(action),
        }
    }

    fn json_pages(&self) -> Vec<String> {
        let mut parts = Vec::new();
        let mut page = String::new();
        for (i, c) in self.current().0.to_string().chars().enumerate() {
            if i > 0 && i % CHARS == 0 {
                parts.push(std::mem::take(&mut page));
            }
            page.push(c);
        }
        parts.push(page);
        parts
    }

    pub(in crate::app) fn apply(&mut self, request: &Request) -> bool {
        if !request.stamp.ptr_eq(&Arc::downgrade(&self.stamp)) {
            return false;
        }
        match request.action {
            Action::Open(i)
                if self.json.is_none() && i / ROWS == self.page && i < length(self.current().0) =>
            {
                self.path.push(i);
                self.page = 0;
                if !self.current().0.is_array() && !self.current().0.is_object() {
                    self.json = Some(self.json_pages());
                }
            }
            Action::Up if !self.path.is_empty() => {
                self.page = self.path.pop().unwrap() / ROWS;
                self.json = None;
            }
            Action::Root if !self.path.is_empty() || self.page > 0 || self.json.is_some() => {
                self.path.clear();
                self.page = 0;
                self.json = None;
            }
            Action::Prev if self.page > 0 => self.page -= 1,
            Action::Next if self.page + 1 < self.pages() => self.page += 1,
            Action::First if self.page > 0 => self.page = 0,
            Action::Last if self.page + 1 < self.pages() => self.page = self.pages() - 1,
            Action::Json if matches!(self.current().0, Value::Array(_) | Value::Object(_)) => {
                if self.json.take().is_some() {
                    self.page = self.field_page;
                } else {
                    self.field_page = self.page;
                    self.json = Some(self.json_pages());
                    self.page = 0;
                }
            }
            _ => return false,
        }
        self.stamp = Arc::new(());
        true
    }
}

pub(in crate::app) fn retained(
    before: &[studio_core::timeline::TimelineEvent],
    after: &[studio_core::timeline::TimelineEvent],
    id: i64,
    thread: &str,
) -> bool {
    let selected =
        |item: &&studio_core::timeline::TimelineEvent| item.id == id && item.thread_id == thread;
    let Some(prior) = before.iter().find(selected) else {
        return false;
    };
    after.iter().find(selected) == Some(prior)
}
