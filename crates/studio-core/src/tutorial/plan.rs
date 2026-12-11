//! Onboarding plan: the structured output of the generator turn, its validation, a compact
//! trigger syntax for the editor, and rendering into Unity files.
//!
//! The plan (`Design/tutorial/plan.json`) is the source of truth. **Build** installs the
//! `tutorial` starter kit (TutorialRunner, TutorialStep/TutorialSequence ScriptableObjects,
//! bootstrap, markers) and regenerates `Assets/_Project/Tutorial/Generated/`:
//! one `Steps/<id>.asset` per step, `Resources/StudioTutorial.asset` (the sequence the
//! first-time-user-experience bootstrap loads) and `TutorialIds.cs` (step/signal/marker ids for
//! game code). `.meta` GUIDs are deterministic per path (existing metas are kept), so scenes that
//! reference a step keep working across rebuilds.

use crate::unity_meta::deterministic_guid;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

pub const PLAN_FILE: &str = "Design/tutorial/plan.json";
pub const GENERATED_DIR: &str = "Assets/_Project/Tutorial/Generated";
/// `Resources.Load<TutorialSequence>(SEQUENCE_RESOURCE)` in TutorialBootstrap.cs.
pub const SEQUENCE_RESOURCE: &str = "StudioTutorial";
/// String Table Collection the prompts go into when localization is set up.
pub const LOC_COLLECTION: &str = "Tutorial";
pub const KIT_ID: &str = "tutorial";
pub const MAX_STEPS: usize = 20;
pub const MAX_PROMPT_CHARS: usize = 160;

/// How a step completes. Mirrors `TutorialTrigger` in TutorialStep.cs (same order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TriggerKind {
    /// The action named by `target` performed `count` times.
    #[default]
    Action,
    /// The player reaches the `TutorialMarker` with id `target`.
    Marker,
    /// Game code calls `TutorialRunner.Signal(target)` (e.g. a training dummy dies).
    Signal,
    /// `count` seconds pass (an info card).
    Timer,
}

impl TriggerKind {
    pub fn index(self) -> u32 {
        match self {
            TriggerKind::Action => 0,
            TriggerKind::Marker => 1,
            TriggerKind::Signal => 2,
            TriggerKind::Timer => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Trigger {
    pub kind: TriggerKind,
    /// Action name, marker id or signal id (empty for timers).
    pub target: String,
    /// Action presses, or seconds for a timer.
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StepPlan {
    /// snake_case, unique.
    pub id: String,
    pub title: String,
    /// The action this step teaches.
    pub mechanic: String,
    /// On-screen text; `{Action}` placeholders become the player's current binding.
    pub prompt: String,
    pub trigger: Trigger,
    /// Seconds a new player should need (the funnel flags steps that take much longer).
    pub expected_seconds: u32,
    /// Design note for a safe place to practise (level designers / the AI tester read it).
    pub practice_area: String,
    /// Optional `TutorialMarker` id the player is moved to when the step starts.
    pub practice_marker: String,
    /// Extra line shown when the step takes longer than `expected_seconds`.
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TutorialPlan {
    pub version: u32,
    pub title: String,
    /// The first-time user experience starts the tutorial automatically until it is completed.
    pub auto_start: bool,
    /// Scene (name or path) to auto-start in; empty = the first scene that loads.
    pub start_scene: String,
    pub allow_skip: bool,
    pub notes: String,
    pub steps: Vec<StepPlan>,
}

impl Default for TutorialPlan {
    fn default() -> Self {
        Self { version: 1, title: "Tutorial".into(), auto_start: true, start_scene: String::new(), allow_skip: true, notes: String::new(), steps: vec![] }
    }
}

impl TutorialPlan {
    pub fn load(root: &Path) -> Option<Self> {
        let t = std::fs::read_to_string(root.join(PLAN_FILE)).ok()?;
        serde_json::from_str(&t).ok()
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let p = root.join(PLAN_FILE);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        crate::unity::atomic_write(&p, format!("{}\n", serde_json::to_string_pretty(self)?).as_bytes())
    }

    pub fn step(&self, id: &str) -> Option<&StepPlan> {
        self.steps.iter().find(|s| s.id == id)
    }

    /// Stable id of the generated sequence (completion is stored under it).
    pub fn sequence_id(&self) -> String {
        let s = snake(&self.title);
        if s.is_empty() {
            "tutorial".into()
        } else {
            s
        }
    }
}

// ------------------------------------------------------------------ trigger syntax

/// `action:Jump x2`, `marker:exit_door`, `signal:dummy_defeated`, `timer:5s`.
pub fn format_trigger(t: &Trigger) -> String {
    match t.kind {
        TriggerKind::Action if t.count > 1 => format!("action:{} x{}", t.target, t.count),
        TriggerKind::Action => format!("action:{}", t.target),
        TriggerKind::Marker => format!("marker:{}", t.target),
        TriggerKind::Signal => format!("signal:{}", t.target),
        TriggerKind::Timer => format!("timer:{}s", t.count.max(1)),
    }
}

/// Inverse of [`format_trigger`] (also accepts `jump` → `action:jump`, `×2`, `*2`).
pub fn parse_trigger(s: &str) -> Result<Trigger> {
    let s = s.trim();
    if s.is_empty() {
        bail!("empty trigger (examples: action:Jump x2, marker:exit_door, signal:dummy_defeated, timer:5s)");
    }
    let (kind, rest) = match s.split_once(':') {
        Some((k, r)) => (k.trim().to_ascii_lowercase(), r.trim()),
        None => ("action".to_owned(), s),
    };
    match kind.as_str() {
        "action" | "press" => {
            let (name, count) = match rest.rsplit_once(|c: char| c.is_whitespace()) {
                Some((n, c)) if c.trim_start_matches(['x', 'X', '×', '*']).parse::<u32>().is_ok() && c.len() > 1 => (n.trim(), c.trim_start_matches(['x', 'X', '×', '*']).parse::<u32>()?),
                _ => (rest, 1),
            };
            if name.is_empty() {
                bail!("`{s}`: name the action (action:Jump)");
            }
            Ok(Trigger { kind: TriggerKind::Action, target: name.to_owned(), count })
        }
        "marker" | "reach" => Ok(Trigger { kind: TriggerKind::Marker, target: nonempty(rest, s)?, count: 1 }),
        "signal" | "event" => Ok(Trigger { kind: TriggerKind::Signal, target: nonempty(rest, s)?, count: 1 }),
        "timer" | "wait" => {
            let n: u32 = rest.trim_end_matches(['s', 'S']).trim().parse().with_context(|| format!("`{s}`: timer needs seconds (timer:5s)"))?;
            Ok(Trigger { kind: TriggerKind::Timer, target: String::new(), count: n })
        }
        other => bail!("unknown trigger kind `{other}` (action, marker, signal, timer)"),
    }
}

fn nonempty(v: &str, whole: &str) -> Result<String> {
    if v.trim().is_empty() {
        bail!("`{whole}` needs an id");
    }
    Ok(v.trim().to_owned())
}

// ------------------------------------------------------------------ generator turn

/// Strict output schema of the plan generator (every property required).
pub fn plan_schema() -> Value {
    let step = json!({
        "type": "object", "additionalProperties": false,
        "required": ["id", "title", "mechanic", "prompt", "trigger", "expectedSeconds", "practiceArea", "practiceMarker", "hint"],
        "properties": {
            "id": {"type": "string", "description": "snake_case, unique"},
            "title": {"type": "string"},
            "mechanic": {"type": "string", "description": "the action this step teaches (exact action name)"},
            "prompt": {"type": "string", "description": "on-screen text, ≤ 120 chars, controls as {ActionName} placeholders"},
            "trigger": {
                "type": "object", "additionalProperties": false, "required": ["kind", "target", "count"],
                "properties": {
                    "kind": {"type": "string", "enum": ["action", "marker", "signal", "timer"]},
                    "target": {"type": "string", "description": "action name / marker id / signal id; empty for timer"},
                    "count": {"type": "integer", "description": "presses for action, seconds for timer, else 1"}
                }
            },
            "expectedSeconds": {"type": "integer"},
            "practiceArea": {"type": "string"},
            "practiceMarker": {"type": "string", "description": "TutorialMarker id to move the player to, or empty"},
            "hint": {"type": "string", "description": "shown if the step takes too long; may use {ActionName}"}
        }
    });
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["title", "notes", "steps"],
        "properties": {
            "title": {"type": "string"},
            "notes": {"type": "string", "description": "level-design notes: markers, dummies and practice areas the scene needs"},
            "steps": {"type": "array", "items": step}
        }
    })
}

/// The generator's prompt: mechanics in teaching order, GDD excerpt, the current plan.
pub fn generator_prompt(mechanics: &super::mechanics::MechanicsReport, gdd: Option<&str>, current: Option<&TutorialPlan>, instructions: &str) -> String {
    let mut list = String::new();
    for m in mechanics.teachable().take(16) {
        let binds: Vec<String> = m.bindings.iter().map(|(d, l)| format!("{d}: {}", l.join(", "))).collect();
        let used: Vec<String> = m.handlers.iter().take(3).map(|h| {
            let fx = if h.effects.is_empty() { String::new() } else { format!(" → {}", h.effects.join(", ")) };
            format!("{}.{} ({}){fx}", h.class, h.method, h.how)
        }).collect();
        list += &format!(
            "- `{}` [{}; {}{}] bindings: {}; read in: {}\n",
            m.action,
            m.verb,
            m.importance,
            if m.gdd_mentions > 0 { format!("; GDD ×{}", m.gdd_mentions) } else { String::new() },
            if binds.is_empty() { "none found".into() } else { binds.join(" | ") },
            if used.is_empty() { "no gameplay code found".into() } else { used.join("; ") }
        );
    }
    let meta: Vec<&str> = mechanics.mechanics.iter().filter(|m| m.importance == "meta").map(|m| m.action.as_str()).collect();
    let gdd = gdd.filter(|g| !g.trim().is_empty()).map(|g| format!("\n## Game (excerpt of Docs/GDD.md)\n{}\n", g.trim())).unwrap_or_default();
    let cur = current
        .filter(|p| !p.steps.is_empty())
        .map(|p| format!("\n## Current plan (improve it; keep step ids that still fit)\n```json\n{}\n```\n", serde_json::to_string_pretty(&p.steps).unwrap_or_default()))
        .unwrap_or_default();
    let extra = if instructions.trim().is_empty() { String::new() } else { format!("\n## Designer instructions\n{}\n", instructions.trim()) };
    format!(
        "# Design the onboarding tutorial\n\nWrite a first-time tutorial for this Unity game: one step per mechanic, in a sensible order (movement before jumping before combat; \
dependencies first), short and friendly.\n\n## Mechanics found in the project (teaching order)\n{list}{meta_line}\n{gdd}{cur}{extra}\n## Rules\n\
- Teach ONE mechanic per step; skip mechanics a new player does not need in the first minutes. 3–8 steps is typical (max {MAX_STEPS}).\n\
- `prompt`: ≤ 120 characters, imperative, names controls ONLY as placeholders with the exact action name in braces, e.g. \"Press {{Jump}} to leap the gap\" — \
the game replaces them with the player's real binding (keyboard or gamepad). Never write key names yourself.\n\
- `trigger`: `action` (target = exact action name, count = presses, 1–5), `marker` (target = a marker id the level must contain, e.g. `jump_ledge` — list it in `notes`), \
`signal` (target = an event game code must raise, e.g. `dummy_defeated` — list it in `notes`), or `timer` (count = seconds, only for info cards).\n\
- `expectedSeconds`: how long a new player should need (5–120).\n\
- `practiceArea`: one sentence describing a safe place to practise (\"a low ledge right after spawn\"), empty if none; `practiceMarker`: a marker id to move the player to, usually empty.\n\
- `hint`: a second, more explicit line shown when the player struggles (may use placeholders), or empty.\n\
- `notes`: what the level designer must add (markers, a training dummy that raises a signal, …).",
        meta_line = if meta.is_empty() { String::new() } else { format!("(not taught — menus/UI: {})\n", meta.join(", ")) },
    )
}

/// Parse the generator's answer; user settings (auto start, scene, skip) come from `current`.
pub fn plan_from_answer(v: &Value, current: Option<&TutorialPlan>) -> Result<TutorialPlan> {
    let steps: Vec<StepPlan> = serde_json::from_value(v["steps"].clone()).context("the plan answer has no valid `steps`")?;
    let base = current.cloned().unwrap_or_default();
    Ok(TutorialPlan {
        title: v["title"].as_str().filter(|t| !t.trim().is_empty()).map(|t| t.trim().to_owned()).unwrap_or(base.title.clone()),
        notes: v["notes"].as_str().unwrap_or("").trim().to_owned(),
        steps,
        ..base
    })
}

// ------------------------------------------------------------------ validation

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// error (blocks Build) | warn
    pub level: String,
    pub step: Option<String>,
    pub message: String,
}

fn issue(level: &str, step: Option<&str>, message: String) -> Issue {
    Issue { level: level.into(), step: step.map(str::to_owned), message }
}

/// `Double Jump!` → `double_jump`.
pub fn snake(s: &str) -> String {
    super::mechanics::split_words(s).join("_").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
}

/// `{Name}` placeholders in a prompt.
pub fn placeholders(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) => {
                let name = after[..j].trim();
                if !name.is_empty() && !name.contains('{') {
                    out.push(name.to_owned());
                }
                rest = &after[j + 1..];
            }
            None => break,
        }
    }
    out
}

/// Normalize (ids, clamps, canonical action names) and check a plan. `actions`: action names
/// the project defines (empty = unknown, placeholder checks are skipped).
pub fn validate(plan: &TutorialPlan, actions: &[String], meta: &[String]) -> (TutorialPlan, Vec<Issue>) {
    let mut p = plan.clone();
    let mut issues = vec![];
    let canon = |name: &str| actions.iter().find(|a| a.eq_ignore_ascii_case(name.trim()) || snake(a) == snake(name)).cloned();
    if p.steps.is_empty() {
        issues.push(issue("error", None, "the plan has no steps".into()));
    }
    if p.steps.len() > MAX_STEPS {
        issues.push(issue("warn", None, format!("{} steps — only the first {MAX_STEPS} are kept", p.steps.len())));
        p.steps.truncate(MAX_STEPS);
    }
    if p.title.trim().is_empty() {
        p.title = "Tutorial".into();
    }
    let mut ids = BTreeSet::new();
    for (i, s) in p.steps.iter_mut().enumerate() {
        let mut id = snake(&s.id);
        if id.is_empty() {
            id = snake(&s.title);
        }
        if id.is_empty() {
            id = format!("step_{}", i + 1);
        }
        if id.starts_with(|c: char| c.is_ascii_digit()) {
            id = format!("step_{id}");
        }
        let base = id.clone();
        let mut n = 2;
        while !ids.insert(id.clone()) {
            id = format!("{base}_{n}");
            n += 1;
        }
        if id != s.id {
            s.id = id;
        }
        let sid = s.id.clone();
        let at = Some(sid.as_str());
        s.title = s.title.trim().to_owned();
        if s.title.is_empty() {
            s.title = super::mechanics::split_words(&s.id).iter().map(|w| w.to_string()).collect::<Vec<_>>().join(" ");
        }
        s.prompt = s.prompt.trim().to_owned();
        if s.prompt.is_empty() {
            issues.push(issue("error", at, "empty prompt".into()));
        } else if s.prompt.chars().count() > MAX_PROMPT_CHARS {
            issues.push(issue("warn", at, format!("prompt is {} characters (keep it under {MAX_PROMPT_CHARS})", s.prompt.chars().count())));
        }
        if !actions.is_empty() {
            for text in [&mut s.prompt, &mut s.hint] {
                for ph in placeholders(text) {
                    match canon(&ph) {
                        Some(c) if c != ph => *text = text.replace(&format!("{{{ph}}}"), &format!("{{{c}}}")),
                        Some(_) => {}
                        None => issues.push(issue("warn", at, format!("{{{ph}}} is not an input action in this project — it will show as \"{ph}\""))),
                    }
                }
            }
        }
        if !s.mechanic.trim().is_empty() {
            if let Some(c) = canon(&s.mechanic) {
                s.mechanic = c;
            }
        }
        if meta.iter().any(|m| m.eq_ignore_ascii_case(&s.mechanic)) {
            issues.push(issue("warn", at, format!("`{}` is a menu/UI action — tutorials usually skip it", s.mechanic)));
        }
        match s.trigger.kind {
            TriggerKind::Action => {
                if s.trigger.target.trim().is_empty() {
                    s.trigger.target = s.mechanic.clone();
                }
                if s.trigger.target.trim().is_empty() {
                    issues.push(issue("error", at, "action trigger without an action".into()));
                } else if !actions.is_empty() {
                    match canon(&s.trigger.target) {
                        Some(c) => s.trigger.target = c,
                        None => issues.push(issue("error", at, format!("trigger action `{}` does not exist in this project", s.trigger.target))),
                    }
                }
                s.trigger.count = s.trigger.count.clamp(1, 20);
            }
            TriggerKind::Marker | TriggerKind::Signal => {
                s.trigger.target = snake(&s.trigger.target);
                if s.trigger.target.is_empty() {
                    issues.push(issue("error", at, "marker/signal trigger needs an id".into()));
                }
                s.trigger.count = 1;
            }
            TriggerKind::Timer => {
                s.trigger.target.clear();
                s.trigger.count = s.trigger.count.clamp(1, 120);
            }
        }
        s.expected_seconds = if s.expected_seconds == 0 { 30 } else { s.expected_seconds.clamp(5, 600) };
        s.practice_marker = snake(&s.practice_marker);
        s.practice_area = s.practice_area.trim().to_owned();
        s.hint = s.hint.trim().to_owned();
    }
    (p, issues)
}

pub fn has_errors(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.level == "error")
}

// ------------------------------------------------------------------ rendering

/// One generated file (project-relative path, contents, `.meta` GUID).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedFile {
    pub rel: String,
    pub contents: String,
    pub guid: String,
}

/// GUIDs the generated assets need: the kit's ScriptableObject scripts and each file's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guids {
    pub step_script: String,
    pub sequence_script: String,
}

/// Double-quoted YAML scalar (Unity's serializer reads the escapes).
pub fn yaml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn so_header(script_guid: &str, name: &str) -> String {
    format!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_GameObject: {{fileID: 0}}\n  m_Enabled: 1\n  m_EditorHideFlags: 0\n  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}\n  m_Name: {name}\n  m_EditorClassIdentifier: \n"
    )
}

pub fn step_rel(id: &str) -> String {
    format!("{GENERATED_DIR}/Steps/{id}.asset")
}

pub fn sequence_rel() -> String {
    format!("{GENERATED_DIR}/Resources/{SEQUENCE_RESOURCE}.asset")
}

pub fn ids_rel() -> String {
    format!("{GENERATED_DIR}/TutorialIds.cs")
}

pub fn prompt_key(id: &str) -> String {
    format!("tutorial.{id}.prompt")
}

pub fn hint_key(id: &str) -> String {
    format!("tutorial.{id}.hint")
}

/// A `TutorialStep` asset.
pub fn render_step(s: &StepPlan, script_guid: &str) -> String {
    let mut y = so_header(script_guid, &s.id);
    y += &format!("  id: {}\n", yaml_str(&s.id));
    y += &format!("  title: {}\n", yaml_str(&s.title));
    y += &format!("  mechanic: {}\n", yaml_str(&s.mechanic));
    y += &format!("  prompt: {}\n", yaml_str(&s.prompt));
    y += &format!("  promptKey: {}\n", yaml_str(&prompt_key(&s.id)));
    y += &format!("  hint: {}\n", yaml_str(&s.hint));
    y += &format!("  hintKey: {}\n", yaml_str(&if s.hint.is_empty() { String::new() } else { hint_key(&s.id) }));
    y += &format!("  trigger: {}\n", s.trigger.kind.index());
    y += &format!("  target: {}\n", yaml_str(&s.trigger.target));
    y += &format!("  count: {}\n", s.trigger.count);
    y += &format!("  expectedSeconds: {}\n", s.expected_seconds);
    y += &format!("  practiceMarker: {}\n", yaml_str(&s.practice_marker));
    y
}

/// The `TutorialSequence` asset referencing every step asset (by GUID).
pub fn render_sequence(plan: &TutorialPlan, script_guid: &str, step_guids: &[String]) -> String {
    let mut y = so_header(script_guid, SEQUENCE_RESOURCE);
    y += &format!("  sequenceId: {}\n", yaml_str(&plan.sequence_id()));
    y += &format!("  title: {}\n", yaml_str(&plan.title));
    y += &format!("  autoStart: {}\n", u8::from(plan.auto_start));
    y += &format!("  startScene: {}\n", yaml_str(&plan.start_scene));
    y += &format!("  allowSkip: {}\n", u8::from(plan.allow_skip));
    if step_guids.is_empty() {
        y += "  steps: []\n";
    } else {
        y += "  steps:\n";
        for g in step_guids {
            y += &format!("  - {{fileID: 11400000, guid: {g}, type: 2}}\n");
        }
    }
    y
}

/// `double_jump` → `DoubleJump`; never starts with a digit.
pub fn pascal(id: &str) -> String {
    let s: String = super::mechanics::split_words(id)
        .iter()
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{s}")
    } else {
        s
    }
}

fn cs_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `TutorialIds.cs`: constants for step, signal and marker ids (C# 9, no file-scoped namespace).
pub fn render_ids(plan: &TutorialPlan) -> String {
    fn class(name: &str, items: &[String]) -> String {
        let mut seen = BTreeSet::new();
        let mut body = String::new();
        for id in items {
            let mut ident = pascal(id);
            while !seen.insert(ident.clone()) {
                ident.push('_');
            }
            body += &format!("            public const string {ident} = {};\n", cs_string(id));
        }
        format!("        public static class {name}\n        {{\n{body}        }}\n")
    }
    let steps: Vec<String> = plan.steps.iter().map(|s| s.id.clone()).collect();
    let mut signals = BTreeSet::new();
    let mut markers = BTreeSet::new();
    for s in &plan.steps {
        match s.trigger.kind {
            TriggerKind::Signal => {
                signals.insert(s.trigger.target.clone());
            }
            TriggerKind::Marker => {
                markers.insert(s.trigger.target.clone());
            }
            _ => {}
        }
        if !s.practice_marker.is_empty() {
            markers.insert(s.practice_marker.clone());
        }
    }
    let signals: Vec<String> = signals.into_iter().collect();
    let markers: Vec<String> = markers.into_iter().collect();
    format!(
        "// <auto-generated>\n// Generated by GameDev Agent Studio from {PLAN_FILE} — edit the plan (Tutorial tab) and Build again.\n// </auto-generated>\n\
namespace Game.Tutorial\n{{\n    /// <summary>Ids of the studio-generated tutorial: <c>TutorialRunner.Signal(TutorialIds.Signals.X)</c>, marker ids for <c>TutorialMarker</c>.</summary>\n    public static class TutorialIds\n    {{\n        public const string Sequence = {seq};\n\n{steps}\n{signals}\n{markers}    }}\n}}\n",
        seq = cs_string(&plan.sequence_id()),
        steps = class("Steps", &steps),
        signals = class("Signals", &signals),
        markers = class("Markers", &markers),
    )
}

/// Every generated file for `plan`. `existing_guid(rel)` returns the GUID of an existing `.meta`
/// (kept so references survive rebuilds); otherwise the deterministic GUID is used.
pub fn render_all(plan: &TutorialPlan, guids: &Guids, existing_guid: &dyn Fn(&str) -> Option<String>) -> Vec<GeneratedFile> {
    let guid_for = |rel: &str| existing_guid(rel).unwrap_or_else(|| deterministic_guid(rel));
    let mut out = vec![];
    let mut step_guids = vec![];
    for s in &plan.steps {
        let rel = step_rel(&s.id);
        let g = guid_for(&rel);
        step_guids.push(g.clone());
        out.push(GeneratedFile { contents: render_step(s, &guids.step_script), rel, guid: g });
    }
    let rel = sequence_rel();
    out.push(GeneratedFile { contents: render_sequence(plan, &guids.sequence_script, &step_guids), guid: guid_for(&rel), rel });
    let rel = ids_rel();
    out.push(GeneratedFile { contents: render_ids(plan), guid: guid_for(&rel), rel });
    out
}

/// `guid:` of a `.meta` file's text.
pub fn meta_guid(meta: &str) -> Option<String> {
    meta.lines().find_map(|l| l.trim().strip_prefix("guid:")).map(|g| g.trim().to_owned()).filter(|g| g.len() == 32 && g.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Localization rows (`localization_tables import` payload) for the source locale.
pub fn localization_payload(plan: &TutorialPlan, source_locale: &str) -> Value {
    let mut entries = vec![];
    for s in &plan.steps {
        entries.push(json!({ "key": prompt_key(&s.id), "values": { source_locale: s.prompt } }));
        if !s.hint.is_empty() {
            entries.push(json!({ "key": hint_key(&s.id), "values": { source_locale: s.hint } }));
        }
    }
    json!({ "collections": [{ "name": LOC_COLLECTION, "entries": entries }] })
}

// ------------------------------------------------------------------ build

/// What [`build`] wrote. Paths are project-relative.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    /// Starter kit files written (first build) / already present / left alone because edited.
    pub kit_written: Vec<String>,
    pub kit_skipped_modified: Vec<String>,
    pub written: Vec<String>,
    pub unchanged: Vec<String>,
    /// Stale step assets of removed steps.
    pub removed: Vec<String>,
    pub issues: Vec<Issue>,
    /// Filled by the studio after the optional localization import.
    pub localization: Option<String>,
}

fn write_if_changed(path: &Path, contents: &[u8]) -> Result<bool> {
    if std::fs::read(path).ok().as_deref() == Some(contents) {
        return Ok(false);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::unity::atomic_write(path, contents)?;
    Ok(true)
}

fn read_meta_guid(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(format!("{rel}.meta"))).ok().as_deref().and_then(meta_guid)
}

/// GUID of a kit script: its existing `.meta` (Unity's or ours), else a deterministic one
/// written now so the generated assets can reference the script before Unity imports it.
fn script_guid(root: &Path, rel: &str) -> Result<String> {
    if let Some(g) = read_meta_guid(root, rel) {
        return Ok(g);
    }
    let g = deterministic_guid(rel);
    write_if_changed(&root.join(format!("{rel}.meta")), format!("fileFormatVersion: 2\nguid: {g}\n").as_bytes())?;
    Ok(g)
}

/// Install the kit and (re)generate `Assets/_Project/Tutorial/Generated/` for `plan`
/// (validated first; errors abort). Also saves the plan.
pub fn build(root: &Path, plan: &TutorialPlan, actions: &[String], meta: &[String]) -> Result<(TutorialPlan, BuildReport)> {
    let (plan, issues) = validate(plan, actions, meta);
    if has_errors(&issues) {
        let errs: Vec<String> = issues.iter().filter(|i| i.level == "error").map(|i| format!("{}{}", i.step.as_deref().map(|s| format!("{s}: ")).unwrap_or_default(), i.message)).collect();
        bail!("fix the plan first: {}", errs.join("; "));
    }
    let kit = studio_templates::install_starter_kit(root, KIT_ID)?;
    let kit_dir = studio_templates::starter_kit(KIT_ID).context("tutorial starter kit missing")?.install_dir();
    let guids = Guids { step_script: script_guid(root, &format!("{kit_dir}/TutorialStep.cs"))?, sequence_script: script_guid(root, &format!("{kit_dir}/TutorialSequence.cs"))? };
    let files = render_all(&plan, &guids, &|rel| read_meta_guid(root, rel));
    let mut report = BuildReport { kit_written: kit.written, kit_skipped_modified: kit.skipped_modified, issues, ..Default::default() };
    let keep: BTreeSet<String> = files.iter().map(|f| f.rel.clone()).collect();
    for f in &files {
        let changed = write_if_changed(&root.join(&f.rel), f.contents.as_bytes())?;
        let meta = root.join(format!("{}.meta", f.rel));
        if !meta.exists() {
            write_if_changed(&meta, format!("fileFormatVersion: 2\nguid: {}\n", f.guid).as_bytes())?;
        }
        if changed {
            report.written.push(f.rel.clone());
        } else {
            report.unchanged.push(f.rel.clone());
        }
    }
    let steps_dir = root.join(GENERATED_DIR).join("Steps");
    if let Ok(rd) = std::fs::read_dir(&steps_dir) {
        let mut stale: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| n.ends_with(".asset"))
            .map(|n| format!("{GENERATED_DIR}/Steps/{n}"))
            .filter(|rel| !keep.contains(rel))
            .collect();
        stale.sort();
        for rel in stale {
            std::fs::remove_file(root.join(&rel))?;
            let _ = std::fs::remove_file(root.join(format!("{rel}.meta")));
            report.removed.push(rel);
        }
    }
    plan.save(root)?;
    Ok((plan, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: &str, prompt: &str, trigger: &str) -> StepPlan {
        StepPlan { id: id.into(), title: String::new(), mechanic: String::new(), prompt: prompt.into(), trigger: parse_trigger(trigger).unwrap(), expected_seconds: 20, ..Default::default() }
    }

    pub(crate) fn sample() -> TutorialPlan {
        TutorialPlan {
            title: "First Steps".into(),
            steps: vec![
                StepPlan { mechanic: "move".into(), ..step("move", "Use {move} to walk", "action:Move") },
                StepPlan { mechanic: "Jump".into(), hint: "Hold {Jump} longer to jump higher".into(), practice_marker: "Jump Ledge".into(), ..step("Jump", "Press {Jump} to leap the \"gap\"", "action:jump x2") },
                step("reach exit", "Head to the door", "marker:Exit Door"),
                step("dummy", "Defeat the training dummy with {Fire}", "signal:dummy_defeated"),
                step("info", "Tip: {Pause} opens the menu", "timer:4s"),
            ],
            ..Default::default()
        }
    }

    fn actions() -> Vec<String> {
        ["Move", "Jump", "Fire", "Pause"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn trigger_syntax_round_trips() {
        for (src, kind, target, count) in [
            ("action:Jump x2", TriggerKind::Action, "Jump", 2),
            ("Jump", TriggerKind::Action, "Jump", 1),
            ("action: Double Jump ×3", TriggerKind::Action, "Double Jump", 3),
            ("marker:exit_door", TriggerKind::Marker, "exit_door", 1),
            ("signal:dummy_defeated", TriggerKind::Signal, "dummy_defeated", 1),
            ("timer:5s", TriggerKind::Timer, "", 5),
            ("wait: 12", TriggerKind::Timer, "", 12),
        ] {
            let t = parse_trigger(src).unwrap();
            assert_eq!((t.kind, t.target.as_str(), t.count), (kind, target, count), "{src}");
            assert_eq!(parse_trigger(&format_trigger(&t)).unwrap(), t, "{src}");
        }
        assert_eq!(format_trigger(&parse_trigger("action:Jump x2").unwrap()), "action:Jump x2");
        assert_eq!(format_trigger(&parse_trigger("action:Jump").unwrap()), "action:Jump");
        for bad in ["", "marker:", "timer:soon", "teleport:x", "action:"] {
            assert!(parse_trigger(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn validation_normalizes_and_flags() {
        let (p, issues) = validate(&sample(), &actions(), &["Pause".to_string()]);
        let ids: Vec<_> = p.steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["move", "jump", "reach_exit", "dummy", "info"]);
        assert_eq!(p.steps[0].prompt, "Use {Move} to walk", "placeholder canonicalized");
        assert_eq!(p.steps[0].mechanic, "Move");
        assert_eq!(p.steps[0].title, "move");
        assert_eq!(p.steps[1].trigger.target, "Jump");
        assert_eq!(p.steps[1].practice_marker, "jump_ledge");
        assert_eq!(p.steps[2].trigger.target, "exit_door");
        assert!(issues.iter().all(|i| i.level == "warn"), "{issues:?}");
        assert!(issues.is_empty(), "{issues:?}");

        let mut bad = sample();
        bad.steps[0].prompt = String::new();
        bad.steps[1].trigger = parse_trigger("action:Teleport").unwrap();
        bad.steps[2].prompt = format!("{} {{Grapple}}", "x".repeat(170));
        bad.steps.push(StepPlan { id: "move".into(), mechanic: "Pause".into(), ..step("move", "Press {Pause}", "action:Pause") });
        let (p, issues) = validate(&bad, &actions(), &["Pause".to_string()]);
        assert!(has_errors(&issues));
        let msgs: Vec<String> = issues.iter().map(|i| format!("{}:{}:{}", i.level, i.step.clone().unwrap_or_default(), i.message)).collect();
        assert!(msgs.iter().any(|m| m.starts_with("error:move:empty prompt")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.starts_with("error:jump:trigger action `Teleport`")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("{Grapple} is not an input action")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("characters")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("menu/UI action")), "{msgs:?}");
        assert_eq!(p.steps[5].id, "move_2", "duplicate ids get a suffix");
        // without known actions placeholders are not checked
        let (_, issues) = validate(&sample(), &[], &[]);
        assert!(issues.is_empty(), "{issues:?}");
        let (_, issues) = validate(&TutorialPlan::default(), &actions(), &[]);
        assert!(has_errors(&issues));
    }

    #[test]
    fn rendering_produces_unity_yaml_and_ids() {
        let (p, _) = validate(&sample(), &actions(), &[]);
        let guids = Guids { step_script: "a".repeat(32), sequence_script: "b".repeat(32) };
        let files = render_all(&p, &guids, &|rel| (rel == step_rel("jump")).then(|| "c".repeat(32)));
        let rels: Vec<_> = files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(
            rels,
            vec![
                "Assets/_Project/Tutorial/Generated/Steps/move.asset",
                "Assets/_Project/Tutorial/Generated/Steps/jump.asset",
                "Assets/_Project/Tutorial/Generated/Steps/reach_exit.asset",
                "Assets/_Project/Tutorial/Generated/Steps/dummy.asset",
                "Assets/_Project/Tutorial/Generated/Steps/info.asset",
                "Assets/_Project/Tutorial/Generated/Resources/StudioTutorial.asset",
                "Assets/_Project/Tutorial/Generated/TutorialIds.cs",
            ]
        );
        assert_eq!(files[1].guid, "c".repeat(32), "existing meta GUID kept");
        assert_eq!(files[0].guid, deterministic_guid(&step_rel("move")));
        let jump = &files[1].contents;
        assert!(jump.starts_with("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n"));
        assert!(jump.contains(&format!("  m_Script: {{fileID: 11500000, guid: {}, type: 3}}\n", "a".repeat(32))));
        assert!(jump.contains("  prompt: \"Press {Jump} to leap the \\\"gap\\\"\"\n"), "{jump}");
        assert!(jump.contains("  hintKey: \"tutorial.jump.hint\"\n"));
        assert!(jump.contains("  trigger: 0\n  target: \"Jump\"\n  count: 2\n"));
        assert!(files[0].contents.contains("  hintKey: \"\"\n"), "no hint → no hint key");
        assert!(files[2].contents.contains("  trigger: 1\n  target: \"exit_door\"\n"));
        assert!(files[4].contents.contains("  trigger: 3\n  target: \"\"\n  count: 4\n"));
        let seq = &files[5].contents;
        assert!(seq.contains(&format!("  m_Script: {{fileID: 11500000, guid: {}, type: 3}}\n", "b".repeat(32))));
        assert!(seq.contains("  sequenceId: \"first_steps\"\n  title: \"First Steps\"\n  autoStart: 1\n"));
        assert!(seq.contains(&format!("  - {{fileID: 11400000, guid: {}, type: 2}}\n", "c".repeat(32))));
        assert_eq!(seq.matches("type: 2}").count(), 5);
        let ids = &files[6].contents;
        assert!(ids.contains("public const string Jump = \"jump\";"));
        assert!(ids.contains("public const string DummyDefeated = \"dummy_defeated\";"));
        assert!(ids.contains("public const string ExitDoor = \"exit_door\";") && ids.contains("public const string JumpLedge = \"jump_ledge\";"));
        assert!(ids.contains("public const string Sequence = \"first_steps\";"));

        // the generated C# parses (C# 9: block namespace)
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        let tree = parser.parse(ids, None).unwrap();
        assert!(!tree.root_node().has_error(), "{ids}");
        let empty = render_ids(&TutorialPlan { steps: vec![step("1st", "x", "timer:3s")], ..Default::default() });
        assert!(!parser.parse(&empty, None).unwrap().root_node().has_error(), "{empty}");
        assert!(empty.contains("public const string _1St = \"1st\";"), "{empty}");
        assert_eq!(yaml_str("a\nb\t\"c\"\\"), "\"a\\nb\\t\\\"c\\\"\\\\\"");
        assert_eq!(meta_guid("fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nMonoImporter:\n"), Some("0123456789abcdef0123456789abcdef".into()));
        assert_eq!(meta_guid("guid: nope"), None);
        let loc = localization_payload(&p, "en");
        assert_eq!(loc["collections"][0]["name"], "Tutorial");
        assert_eq!(loc["collections"][0]["entries"][1]["key"], "tutorial.jump.prompt");
        assert_eq!(loc["collections"][0]["entries"][2]["values"]["en"], "Hold {Jump} longer to jump higher");
    }

    #[test]
    fn build_writes_kit_assets_and_removes_stale_steps() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("Assets")).unwrap();
        let (p, r) = build(root, &sample(), &actions(), &[]).unwrap();
        assert!(r.kit_written.iter().any(|f| f.ends_with("Tutorial/TutorialRunner.cs")), "{:?}", r.kit_written);
        assert!(r.kit_written.iter().any(|f| f.ends_with("Core/Save/SaveSystem.cs")), "requires core");
        assert_eq!(r.written.len(), 7);
        let kit = studio_templates::starter_kit(KIT_ID).unwrap().install_dir();
        let step_meta = std::fs::read_to_string(root.join(format!("{kit}/TutorialStep.cs.meta"))).unwrap();
        let g = meta_guid(&step_meta).unwrap();
        assert_eq!(g, deterministic_guid(&format!("{kit}/TutorialStep.cs")));
        assert!(std::fs::read_to_string(root.join(step_rel("move"))).unwrap().contains(&g));
        assert!(root.join(format!("{}.meta", sequence_rel())).is_file());
        assert_eq!(TutorialPlan::load(root).unwrap(), p, "plan saved normalized");

        // rebuild unchanged → nothing written; drop a step → its asset is removed
        let (_, r) = build(root, &p, &actions(), &[]).unwrap();
        assert!(r.written.is_empty(), "{:?}", r.written);
        let mut fewer = p.clone();
        fewer.steps.retain(|s| s.id != "dummy");
        let (_, r) = build(root, &fewer, &actions(), &[]).unwrap();
        assert_eq!(r.removed, vec![step_rel("dummy")]);
        assert!(!root.join(format!("{}.meta", step_rel("dummy"))).exists());
        // a Unity-written meta (different GUID) is respected
        std::fs::write(root.join(format!("{}.meta", step_rel("move"))), "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\n").unwrap();
        build(root, &fewer, &actions(), &[]).unwrap();
        assert!(std::fs::read_to_string(root.join(sequence_rel())).unwrap().contains("guid: 11111111111111111111111111111111, type: 2"));
        // invalid plans never touch the project
        let mut bad = fewer.clone();
        bad.steps[0].prompt.clear();
        assert!(build(root, &bad, &actions(), &[]).unwrap_err().to_string().contains("empty prompt"));
    }
}
