//! Unity → Studio request channel and Studio → Unity status file
//! (see `docs/agentbridge-protocol.md`, "Studio requests").
//!
//! The **Agent Studio** window, the `Assets/Studio/…` / `GameObject/Studio/…`
//! context menus and the *Bug report* shortcut (Ctrl+Alt+B) in the Unity
//! Editor write one JSON file per request into
//! `Library/AgentBridge/requests/<id>.json` (atomically: `<id>.json.tmp` then
//! rename). The app calls [`poll`] on the **main project** root, which claims
//! each request by renaming it to `<id>.json.taken`, and turns it into a prompt
//! with [`to_prompt`]. In the other direction [`write_status`] keeps
//! `Library/AgentBridge/studio-status.json` up to date so the Unity window can
//! show what the studio is doing.
//!
//! Like the rest of the bridge this is a plain file mailbox: no sockets.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Requests older than this are claimed but dropped (stale clicks from a previous session).
pub const MAX_REQUEST_AGE_MS: i64 = 24 * 60 * 60 * 1000;
/// Largest request file we read (a console tail can be long, but not this long).
pub const MAX_REQUEST_BYTES: u64 = 512 * 1024;
const MAX_TEXT_CHARS: usize = 8_000;
const MAX_CONSOLE_ENTRIES: usize = 40;

pub fn requests_dir(project_root: &Path) -> PathBuf {
    project_root.join("Library").join("AgentBridge").join("requests")
}

pub fn status_path(project_root: &Path) -> PathBuf {
    project_root.join("Library").join("AgentBridge").join("studio-status.json")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestKind {
    /// Free-form request from the Agent Studio window.
    Prompt,
    /// Small tweak; the app routes it through the Quick Edit fast path.
    QuickEdit,
    /// "Fix console errors": the console tail is the payload.
    FixConsole,
    /// "Explain / ask about this" for the selection.
    Explain,
    /// Ctrl+Alt+B bug report with screenshot + console + note.
    BugReport,
    /// "Make variant…" of the selected asset(s).
    Variant,
}

impl RequestKind {
    pub fn label(self) -> &'static str {
        match self {
            RequestKind::Prompt => "prompt",
            RequestKind::QuickEdit => "quick-edit",
            RequestKind::FixConsole => "fix-console",
            RequestKind::Explain => "explain",
            RequestKind::BugReport => "bug-report",
            RequestKind::Variant => "variant",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionItem {
    /// Project-relative asset path (`Assets/...`) for assets in the Project window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_path: Option<String>,
    /// `Root/Child/Grandchild` for scene objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hierarchy_path: Option<String>,
    /// Unity type name (`GameObject`, `Texture2D`, `MonoScript`, …).
    #[serde(default, rename = "type")]
    pub type_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleLine {
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub stack: String,
    #[serde(default)]
    pub utc_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnityRequest {
    pub id: String,
    pub kind: RequestKind,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub selection: Vec<SelectionItem>,
    /// Active scene path (`Assets/_Project/Scenes/Main.unity`), empty for an untitled scene.
    #[serde(default)]
    pub scene: String,
    #[serde(default)]
    pub play_mode: bool,
    #[serde(default)]
    pub console_tail: Vec<ConsoleLine>,
    /// Project-relative PNG path (normally `Library/AgentBridge/shots/req-<id>.png`).
    #[serde(default)]
    pub screenshot: Option<String>,
    /// Unix ms.
    #[serde(default)]
    pub created_at: i64,
    /// Unity version that wrote the request (informational).
    #[serde(default)]
    pub unity_version: String,
}

impl UnityRequest {
    /// True when the app should use the Quick Edit fast path instead of a Tier-1 blueprint.
    pub fn wants_quick_edit(&self) -> bool {
        self.kind == RequestKind::QuickEdit
    }

    /// Absolute screenshot path if it is a project-relative path that exists inside the project.
    pub fn screenshot_path(&self, project_root: &Path) -> Option<PathBuf> {
        let rel = self.screenshot.as_deref()?.trim();
        let p = safe_relative(project_root, rel)?;
        p.is_file().then_some(p)
    }
}

/// A project-relative path with only normal components, joined onto `root`.
fn safe_relative(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    let p = Path::new(&rel);
    if rel.is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(root.join(p))
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && id != "." && id != ".."
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Claim every pending request in `Library/AgentBridge/requests/`.
///
/// Each `<id>.json` is renamed to `<id>.json.taken` *before* it is parsed, so
/// two pollers never both act on one request. `*.tmp` files (writes in
/// progress) are ignored. Unparseable, oversized or stale files are claimed
/// and skipped (renamed to `.bad`) rather than retried forever. Results are
/// sorted oldest first.
pub fn poll(project_root: &Path) -> Vec<UnityRequest> {
    let dir = requests_dir(project_root);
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
            continue; // claimed by someone else, or still being moved into place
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

fn read_request(path: &Path, fallback_id: &str) -> Option<UnityRequest> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_REQUEST_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let mut r: UnityRequest = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if !is_safe_id(&r.id) {
        r.id = fallback_id.to_owned();
    }
    r.text = truncate(&r.text, MAX_TEXT_CHARS);
    if r.console_tail.len() > MAX_CONSOLE_ENTRIES {
        let drop = r.console_tail.len() - MAX_CONSOLE_ENTRIES;
        r.console_tail.drain(..drop);
    }
    Some(r)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

/// Delete claimed request files older than `max_age_ms` (housekeeping).
pub fn purge_taken(project_root: &Path, max_age_ms: u64) -> usize {
    let dir = requests_dir(project_root);
    let Ok(rd) = std::fs::read_dir(&dir) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !(name.ends_with(".taken") || name.ends_with(".bad")) {
            continue;
        }
        // Inclusive, and a modification time "in the future" (coarse/clock-skewed filesystem
        // timestamps) counts as age 0 — so max_age 0 purges everything already claimed.
        let old = match e.metadata().and_then(|m| m.modified()) {
            Ok(t) => t.elapsed().unwrap_or_default().as_millis() as u64 >= max_age_ms,
            Err(_) => false,
        };
        if old && std::fs::remove_file(&p).is_ok() {
            n += 1;
        }
    }
    n
}

/// What the app should do with a request.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestPrompt {
    pub prompt: String,
    /// Router labels (`quick-edit`, `bug`, `from-unity`, …).
    pub labels: Vec<String>,
    /// Absolute reference files (screenshot) to attach via `submit_with_refs`.
    pub refs: Vec<PathBuf>,
    /// `unity:<kind>:<id>` — the `source` column of the idea row.
    pub source: String,
}

/// Turn a request into a prompt for the router / Quick Edit.
pub fn to_prompt(project_root: &Path, r: &UnityRequest) -> RequestPrompt {
    let mut labels = vec!["from-unity".to_owned(), r.kind.label().to_owned()];
    let text = r.text.trim();
    let mut p = match r.kind {
        RequestKind::Prompt => text.to_owned(),
        RequestKind::QuickEdit => {
            labels.push("quick-edit".into());
            format!("quick: {text}")
        }
        RequestKind::FixConsole => {
            labels.push("bug".into());
            labels.push("code".into());
            let mut s = String::from(
                "Fix the errors currently shown in the Unity Console. Find the root cause of each, fix it in C#, \
                 then run unity_compile and unity_console until both are clean.",
            );
            if !text.is_empty() {
                s += &format!("\n\nNotes from the developer: {text}");
            }
            s
        }
        RequestKind::Explain => {
            labels.push("question".into());
            if text.is_empty() {
                "Explain what the selected items are, how they are used in this project, and anything wrong with them.".to_owned()
            } else {
                format!("Question about the selected items: {text}")
            }
        }
        RequestKind::BugReport => {
            labels.push("bug".into());
            format!(
                "Bug report from a playtest{}.\n\nWhat happened: {}\n\nReproduce it, find the root cause, fix it, and add a regression test \
                 (Play Mode or input replay) where practical. The attached screenshot shows the moment it was reported.",
                if r.play_mode { " (reported in Play Mode)" } else { "" },
                if text.is_empty() { "(no description given — infer from the console and screenshot)" } else { text }
            )
        }
        RequestKind::Variant => {
            labels.push("asset".into());
            format!(
                "Make a variant of the selected asset(s): {}. Keep the same budget, style bible and import settings; submit the variant for review.",
                if text.is_empty() { "a visually distinct variation that fits the style bible" } else { text }
            )
        }
    };
    if !r.selection.is_empty() {
        p += "\n\nSelection in the Unity Editor:";
        for s in r.selection.iter().take(25) {
            match (&s.asset_path, &s.hierarchy_path) {
                (Some(a), _) => p += &format!("\n- asset `{a}` ({})", s.type_name),
                (None, Some(h)) => p += &format!("\n- scene object `{h}` ({})", s.type_name),
                _ => {}
            }
        }
        if r.selection.len() > 25 {
            p += &format!("\n- … and {} more", r.selection.len() - 25);
        }
    }
    if !r.scene.is_empty() {
        p += &format!("\n\nActive scene: `{}`{}", r.scene, if r.play_mode { " (Play Mode)" } else { "" });
    }
    if !r.console_tail.is_empty() {
        p += "\n\nUnity Console (most recent last):";
        for c in &r.console_tail {
            let first_stack = c.stack.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            p += &format!("\n[{}] {}", c.level, truncate(c.message.trim(), 600));
            if !first_stack.is_empty() {
                p += &format!("\n    at {}", truncate(first_stack.trim(), 300));
            }
        }
    }
    let refs: Vec<PathBuf> = r.screenshot_path(project_root).into_iter().collect();
    RequestPrompt { prompt: p, labels, refs, source: format!("unity:{}:{}", r.kind.label(), r.id) }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    /// Role directory name (`unity-systems`, …).
    pub role: String,
    #[serde(default)]
    pub idea: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    /// Short state: `running`, `waiting`, `paused`, `stalled`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateStatus {
    pub idea: String,
    #[serde(default)]
    pub title: String,
    /// `drafting`, `awaiting-approval`, `approved`, … (kebab-case GateState).
    pub state: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEvent {
    pub utc_ms: i64,
    /// `info`, `warn`, `error`.
    #[serde(default)]
    pub level: String,
    pub text: String,
}

/// Snapshot the Unity "Agent Studio" window renders.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioStatus {
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub agents: Vec<AgentStatus>,
    #[serde(default)]
    pub awaiting_review: u32,
    #[serde(default)]
    pub gates: Vec<GateStatus>,
    /// At most [`StudioStatus::MAX_EVENTS`], newest last.
    #[serde(default)]
    pub events: Vec<StatusEvent>,
    #[serde(default)]
    pub autopilot: bool,
    /// Rate-limit pause end (unix ms), when paused.
    #[serde(default)]
    pub paused_until: Option<i64>,
    /// Request ids the app has accepted, so the Unity window can show "picked up".
    #[serde(default)]
    pub accepted_requests: Vec<String>,
    pub updated_at: i64,
}

impl StudioStatus {
    pub const MAX_EVENTS: usize = 20;
    pub const MAX_ACCEPTED: usize = 50;
}

/// Atomically write `Library/AgentBridge/studio-status.json` (trims events to 20).
/// Does nothing when the project has no `Library/` yet (Unity never opened it).
pub fn write_status(project_root: &Path, status: &StudioStatus) -> Result<()> {
    let lib = project_root.join("Library");
    if !lib.is_dir() {
        return Ok(());
    }
    let mut s = status.clone();
    if s.events.len() > StudioStatus::MAX_EVENTS {
        let drop = s.events.len() - StudioStatus::MAX_EVENTS;
        s.events.drain(..drop);
    }
    if s.accepted_requests.len() > StudioStatus::MAX_ACCEPTED {
        let drop = s.accepted_requests.len() - StudioStatus::MAX_ACCEPTED;
        s.accepted_requests.drain(..drop);
    }
    if s.updated_at == 0 {
        s.updated_at = now_ms();
    }
    let path = status_path(project_root);
    let dir = path.parent().context("status path has no parent")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let tmp = dir.join(format!("studio-status.json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&s)?).with_context(|| format!("writing {}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replacing {}", path.display()));
    }
    Ok(())
}

/// Starter kits are bundled in `studio-templates`; re-exported here so crates that only
/// depend on `studio-core` (the MCP server, the app) can install them.
pub use studio_templates::{install_starter_kit, starter_kit, starter_kits, StarterInstallReport, StarterKit};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(dir: &Path, name: &str, v: &serde_json::Value) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), serde_json::to_vec(v).unwrap()).unwrap();
    }

    fn sample(id: &str, kind: &str, created: i64) -> serde_json::Value {
        json!({
            "id": id, "kind": kind, "text": "the jump feels floaty",
            "selection": [{"assetPath": "Assets/_Project/Scripts/Player.cs", "type": "MonoScript"},
                          {"hierarchyPath": "Level/Player", "type": "GameObject"}],
            "scene": "Assets/_Project/Scenes/Main.unity", "playMode": true,
            "consoleTail": [{"level": "error", "message": "NullReferenceException: Object reference not set",
                             "stack": "Game.Player.Update () (at Assets/_Project/Scripts/Player.cs:42)\n", "utcMs": 5}],
            "screenshot": "Library/AgentBridge/shots/req-a.png", "createdAt": created, "unityVersion": "6000.7.0f1"
        })
    }

    #[test]
    fn poll_claims_parses_and_skips_garbage() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let dir = requests_dir(root);
        let now = now_ms();
        write(&dir, "b.json", &sample("b", "bug-report", now - 10));
        write(&dir, "a.json", &sample("a", "quick-edit", now - 20));
        std::fs::write(dir.join("c.json.tmp"), b"{partial").unwrap();
        std::fs::write(dir.join("garbage.json"), b"not json").unwrap();
        write(&dir, "old.json", &sample("old", "prompt", now - MAX_REQUEST_AGE_MS - 1000));
        write(&dir, "weird.json", &json!({"id": "../../x", "kind": "explain", "createdAt": now}));

        let got = poll(root);
        let ids: Vec<&str> = got.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "weird"], "sorted oldest first; unsafe id replaced by file stem");
        assert!(got[0].wants_quick_edit());
        assert_eq!(got[1].kind, RequestKind::BugReport);
        assert_eq!(got[1].selection.len(), 2);
        assert!(dir.join("a.json.taken").exists() && !dir.join("a.json").exists());
        assert!(dir.join("garbage.json.bad").exists());
        assert!(dir.join("old.json.bad").exists(), "stale requests are dropped");
        assert!(dir.join("c.json.tmp").exists(), "in-progress writes are left alone");
        assert!(poll(root).is_empty(), "claimed requests are not returned twice");
        assert_eq!(purge_taken(root, 0), 5);
    }

    #[test]
    fn poll_without_mailbox_is_empty() {
        let t = tempfile::tempdir().unwrap();
        assert!(poll(t.path()).is_empty());
    }

    #[test]
    fn prompts_per_kind() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let shot = root.join("Library/AgentBridge/shots/req-a.png");
        std::fs::create_dir_all(shot.parent().unwrap()).unwrap();
        std::fs::write(&shot, b"png").unwrap();

        let r: UnityRequest = serde_json::from_value(sample("a", "bug-report", 1)).unwrap();
        let p = to_prompt(root, &r);
        assert!(p.prompt.contains("Bug report") && p.prompt.contains("floaty"));
        assert!(p.prompt.contains("NullReferenceException") && p.prompt.contains("Player.cs:42"));
        assert!(p.prompt.contains("`Level/Player`") && p.prompt.contains("Main.unity"));
        assert!(p.labels.contains(&"bug".to_string()));
        assert_eq!(p.refs, vec![shot.clone()]);
        assert_eq!(p.source, "unity:bug-report:a");

        let q: UnityRequest = serde_json::from_value(sample("q", "quick-edit", 1)).unwrap();
        let qp = to_prompt(root, &q);
        assert!(qp.prompt.starts_with("quick: the jump"));
        assert!(qp.labels.contains(&"quick-edit".to_string()));

        let f: UnityRequest = serde_json::from_value(json!({"id":"f","kind":"fix-console","consoleTail":[{"level":"error","message":"CS0103"}]})).unwrap();
        let fp = to_prompt(root, &f);
        assert!(fp.prompt.contains("unity_compile") && fp.prompt.contains("CS0103"));
        assert!(fp.refs.is_empty());

        // Screenshots must stay inside the project.
        let mut evil = r.clone();
        evil.screenshot = Some("../outside.png".into());
        assert!(evil.screenshot_path(root).is_none());
        evil.screenshot = Some("/etc/passwd".into());
        assert!(evil.screenshot_path(root).is_none());
    }

    #[test]
    fn status_is_written_atomically_and_trimmed() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let mut s = StudioStatus { autopilot: true, awaiting_review: 3, ..Default::default() };
        // No Library/ yet: nothing written.
        write_status(root, &s).unwrap();
        assert!(!status_path(root).exists());
        std::fs::create_dir_all(root.join("Library")).unwrap();
        for i in 0..30 {
            s.events.push(StatusEvent { utc_ms: i, level: "info".into(), text: format!("e{i}") });
        }
        s.agents.push(AgentStatus { role: "unity-systems".into(), state: "running".into(), ..Default::default() });
        write_status(root, &s).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(status_path(root)).unwrap()).unwrap();
        assert_eq!(v["events"].as_array().unwrap().len(), StudioStatus::MAX_EVENTS);
        assert_eq!(v["events"][0]["text"], "e10");
        assert_eq!(v["awaitingReview"], 3);
        assert_eq!(v["agents"][0]["role"], "unity-systems");
        assert!(v["updatedAt"].as_i64().unwrap() > 0);
        let leftovers: Vec<_> = std::fs::read_dir(root.join("Library/AgentBridge")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
        assert!(leftovers.is_empty());
    }
}
