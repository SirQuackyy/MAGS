//! Live tweak panel and game-feel support (com.studio.agentbridge 0.7.0).
//!
//! * Fields marked `[Tweakable(min, max, step, group)]` in the Unity project are listed with
//!   `tweak_list` and changed with `tweak_set` — live in Play Mode, with Undo in Edit Mode.
//! * Changes made while playing are captured by the bridge when Play Mode ends; the studio then
//!   asks which to keep ([`persist_request`] → `tweak_persist`). Nothing is written back silently.
//! * Named presets (`Design/tweaks/<name>.json`) snapshot values; the panel toggles A/B between two.
//! * [`coerce`](TweakField::coerce) mirrors the bridge's clamping so the UI shows what Unity will store.
//! * Game feel: the `feel` starter kit + [`feel_apply_args`] (MCP `feel_apply`) and the
//!   "Polish pass" quick task ([`polish_pass_blueprint`]).

use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, QUICK_EDIT_TASK};
use crate::engine::Studio;
use crate::unity::{CallOptions, UnityBridge};
use crate::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Presets live here (committed with the project, so the team shares them).
pub const PRESET_DIR: &str = "Design/tweaks";
/// Most changes one `tweak_set` / `tweak_persist` call accepts (the bridge enforces the same cap).
pub const MAX_CHANGES: usize = 200;

// ------------------------------------------------------------------ targets & fields

fn scene_kind() -> String {
    "scene".into()
}

/// Where a tweakable field lives — same shape (and [`key`](Self::key)) as the bridge's TweakTarget.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TweakTarget {
    /// `scene` | `prefab` | `asset`.
    #[serde(default = "scene_kind")]
    pub kind: String,
    /// Scene path (or name for unsaved scenes / `DontDestroyOnLoad`) or asset path.
    pub path: String,
    /// Hierarchy path (scene: from the root object; prefab: below the prefab root).
    #[serde(default)]
    pub object: String,
    /// Component / ScriptableObject type (full name).
    #[serde(default)]
    pub component: String,
    #[serde(default)]
    pub index: u32,
    /// nth object with the same hierarchy path.
    #[serde(default)]
    pub occurrence: u32,
}

impl TweakTarget {
    /// `kind|path|object|component|index|occurrence`.
    pub fn key(&self) -> String {
        format!("{}|{}|{}|{}|{}|{}", self.kind, self.path, self.object, self.component, self.index, self.occurrence)
    }

    /// Parse a [`key`](Self::key) (object paths may contain `|`; the last three parts are fixed).
    pub fn from_key(key: &str) -> Result<Self> {
        let parts: Vec<&str> = key.split('|').collect();
        if parts.len() < 6 {
            bail!("bad tweak target key `{key}` (expected kind|path|object|component|index|occurrence)");
        }
        let n = parts.len();
        let t = Self {
            kind: parts[0].to_owned(),
            path: parts[1].to_owned(),
            object: parts[2..n - 3].join("|"),
            component: parts[n - 3].to_owned(),
            index: parts[n - 2].parse().with_context(|| format!("bad index in `{key}`"))?,
            occurrence: parts[n - 1].parse().with_context(|| format!("bad occurrence in `{key}`"))?,
        };
        if !matches!(t.kind.as_str(), "scene" | "prefab" | "asset") {
            bail!("tweak target kind must be scene, prefab or asset (got `{}`)", t.kind);
        }
        Ok(t)
    }

    /// Type name without namespace.
    pub fn short_type(&self) -> &str {
        self.component.rsplit('.').next().unwrap_or(&self.component)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TweakKind {
    Float,
    Int,
    Bool,
    Enum,
    Color,
    Vector2,
    Vector3,
    Vector4,
    String,
}

impl TweakKind {
    pub fn components(self) -> usize {
        match self {
            TweakKind::Vector2 => 2,
            TweakKind::Vector3 => 3,
            TweakKind::Vector4 | TweakKind::Color => 4,
            _ => 1,
        }
    }
}

/// One `[Tweakable]` field as `tweak_list` reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TweakField {
    pub field: String,
    pub label: String,
    #[serde(default)]
    pub group: String,
    pub kind: TweakKind,
    #[serde(default)]
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enum_names: Vec<String>,
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn finite(v: &Value, what: &str) -> Result<f64> {
    let d = match v {
        Value::Number(n) => n.as_f64().context("number out of range")?,
        Value::String(s) => s.trim().parse::<f64>().with_context(|| format!("{what} expects a number, got \"{s}\""))?,
        Value::Bool(b) => f64::from(u8::from(*b)),
        other => bail!("{what} expects a number, got {other}"),
    };
    if !d.is_finite() {
        bail!("{what} must be a finite number");
    }
    Ok(d)
}

impl TweakField {
    /// `(min, max)` when the attribute declares a usable range.
    pub fn range(&self) -> Option<(f64, f64)> {
        match (self.min, self.max) {
            (Some(a), Some(b)) if b > a => Some((a, b)),
            _ => None,
        }
    }

    /// Increment for nudges: the declared step, else 1 for ints, else 1/100 of the range (or 0.1).
    pub fn nudge_step(&self) -> f64 {
        match self.step.filter(|s| *s > 0.0) {
            Some(s) => s,
            None if self.kind == TweakKind::Int => 1.0,
            None => self.range().map(|(a, b)| (b - a) / 100.0).unwrap_or(0.1),
        }
    }

    fn number(&self, d: f64, integer: bool) -> f64 {
        let mut d = d;
        if let Some(step) = self.step.filter(|s| *s > 0.0) {
            let origin = self.range().map(|(a, _)| a).unwrap_or(0.0);
            d = origin + ((d - origin) / step).round() * step;
        }
        if let Some((a, b)) = self.range() {
            d = d.clamp(a, b);
        }
        if integer {
            d = d.round();
        }
        round6(d)
    }

    /// Coerce and clamp a value the way the bridge will store it: numbers snap to `step` and
    /// clamp to `[min, max]`; ints round; vectors clamp per component (`[x,y,…]` or `{x,y,…}`);
    /// colours accept `[r,g,b(,a)]` or `#RRGGBB(AA)` and stay ≥ 0; bools accept true/false/0/1;
    /// enums accept a name (case-insensitive) or an index.
    pub fn coerce(&self, v: &Value) -> Result<Value> {
        let what = format!("`{}`", self.field);
        if v.is_null() {
            bail!("{what}: value is null");
        }
        Ok(match self.kind {
            TweakKind::Float => json!(self.number(finite(v, &what)?, false)),
            TweakKind::Int => json!(self.number(finite(v, &what)?, true) as i64),
            TweakKind::Bool => match v {
                Value::Bool(b) => json!(b),
                Value::Number(n) => json!(n.as_f64().unwrap_or(0.0) != 0.0),
                Value::String(s) if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("false") => json!(s.eq_ignore_ascii_case("true")),
                other => bail!("{what} expects true/false, got {other}"),
            },
            TweakKind::Enum => {
                if let Some(i) = v.as_u64() {
                    let name = self.enum_names.get(i as usize).with_context(|| format!("{what}: enum index {i} out of range 0..{}", self.enum_names.len().saturating_sub(1)))?;
                    json!(name)
                } else {
                    let s = v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
                    let name = self
                        .enum_names
                        .iter()
                        .find(|n| n.eq_ignore_ascii_case(s.trim()))
                        .with_context(|| format!("{what} expects one of: {}", self.enum_names.join(", ")))?;
                    json!(name)
                }
            }
            TweakKind::Color => {
                let parts: Vec<f64> = match v {
                    Value::String(s) => hex_color(s).with_context(|| format!("{what}: bad colour \"{s}\" (use #RRGGBB or #RRGGBBAA)"))?,
                    Value::Array(a) if (3..=4).contains(&a.len()) => a.iter().map(|c| finite(c, &what)).collect::<Result<_>>()?,
                    Value::Object(o) => ["r", "g", "b", "a"]
                        .iter()
                        .filter_map(|k| o.get(*k))
                        .map(|c| finite(c, &what))
                        .collect::<Result<_>>()?,
                    other => bail!("{what} expects [r, g, b, a] (0..1) or \"#RRGGBB\", got {other}"),
                };
                if parts.len() < 3 {
                    bail!("{what} expects at least r, g and b");
                }
                let a = parts.get(3).copied().unwrap_or(1.0);
                json!([round6(parts[0].max(0.0)), round6(parts[1].max(0.0)), round6(parts[2].max(0.0)), round6(a.max(0.0))])
            }
            TweakKind::Vector2 | TweakKind::Vector3 | TweakKind::Vector4 => {
                let n = self.kind.components();
                let keys = ["x", "y", "z", "w"];
                let comps: Vec<f64> = match v {
                    Value::Array(a) if a.len() >= n => a.iter().take(n).map(|c| finite(c, &what)).collect::<Result<_>>()?,
                    Value::Object(o) => keys[..n]
                        .iter()
                        .map(|k| o.get(*k).with_context(|| format!("{what} is missing `{k}`")).and_then(|c| finite(c, &what)))
                        .collect::<Result<_>>()?,
                    other => bail!("{what} expects {n} numbers [{}], got {other}", keys[..n].join(", ")),
                };
                Value::Array(comps.into_iter().map(|c| json!(self.number(c, false))).collect())
            }
            TweakKind::String => match v {
                Value::String(s) => json!(s),
                other => json!(other.to_string()),
            },
        })
    }

    /// Numeric value (floats/ints) when the current value is a number.
    pub fn as_number(&self) -> Option<f64> {
        matches!(self.kind, TweakKind::Float | TweakKind::Int).then(|| self.value.as_f64()).flatten()
    }

    /// Position of a number in its range (0..=1).
    pub fn fraction(&self) -> Option<f64> {
        let (a, b) = self.range()?;
        Some(((self.as_number()? - a) / (b - a)).clamp(0.0, 1.0))
    }

    /// The value at a fraction of the range (slider click); `None` without a range.
    pub fn at_fraction(&self, f: f64) -> Option<Value> {
        let (a, b) = self.range()?;
        self.coerce(&json!(a + (b - a) * f.clamp(0.0, 1.0))).ok()
    }

    /// Current number moved by `steps` × [`nudge_step`](Self::nudge_step).
    pub fn nudged(&self, steps: f64) -> Option<Value> {
        let v = self.as_number()?;
        self.coerce(&json!(v + steps * self.nudge_step())).ok()
    }

    /// Short human-readable value.
    pub fn display(&self) -> String {
        display_value(&self.value)
    }
}

/// Values equal for tweaking purposes: numbers compare numerically (`1` == `1.0`), arrays element-wise.
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
            _ => x == y,
        },
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same_value(a, b)),
        _ => a == b,
    }
}

fn display_value(v: &Value) -> String {
    match v {
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(f)) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{f:.0}"),
            (None, Some(f)) => {
                let s = format!("{f:.3}");
                let s = s.trim_end_matches('0').trim_end_matches('.');
                if s == "-0" || s.is_empty() { "0".to_owned() } else { s.to_owned() }
            }
            _ => n.to_string(),
        },
        Value::Array(a) => format!("({})", a.iter().map(display_value).collect::<Vec<_>>().join(", ")),
        Value::String(s) => s.clone(),
        Value::Null => "—".into(),
        other => other.to_string(),
    }
}

fn hex_color(s: &str) -> Option<Vec<f64>> {
    let h = s.trim().trim_start_matches('#');
    if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out: Vec<f64> = (0..h.len()).step_by(2).map(|i| round6(f64::from(u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0)) / 255.0)).collect();
    if out.len() == 3 {
        out.push(1.0);
    }
    Some(out)
}

/// One object/asset with its tweakable fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TweakTargetEntry {
    pub target: TweakTarget,
    pub key: String,
    pub label: String,
    #[serde(rename = "type", default)]
    pub type_name: String,
    pub fields: Vec<TweakField>,
}

impl TweakTargetEntry {
    /// Fields grouped by their `group` (first-seen order; ungrouped first).
    pub fn groups(&self) -> Vec<(String, Vec<&TweakField>)> {
        let mut out: Vec<(String, Vec<&TweakField>)> = Vec::new();
        for f in &self.fields {
            match out.iter_mut().find(|(g, _)| *g == f.group) {
                Some((_, v)) => v.push(f),
                None => out.push((f.group.clone(), vec![f])),
            }
        }
        out.sort_by_key(|(g, _)| !g.is_empty());
        out
    }

    pub fn is_feel(&self) -> bool {
        self.target.component.starts_with("Game.Starter.Feel.")
    }
}

/// `tweak_list` result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TweakList {
    pub playing: bool,
    #[serde(default)]
    pub edit_scope: Option<String>,
    #[serde(default)]
    pub targets: Vec<TweakTargetEntry>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub skipped: Vec<String>,
    #[serde(default)]
    pub pending: usize,
    #[serde(default)]
    pub touched: usize,
    #[serde(default)]
    pub prefabs_scanned: usize,
}

impl TweakList {
    pub fn write_scope(&self) -> Option<&str> {
        self.edit_scope.as_deref().filter(|scope| {
            scope.len() == 32 && scope.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    }

    pub fn find(&self, key: &str, field: &str) -> Option<(&TweakTargetEntry, &TweakField)> {
        let t = self.targets.iter().find(|t| t.key == key)?;
        Some((t, t.fields.iter().find(|f| f.field == field)?))
    }

    /// Update a field's value locally (optimistic UI after a slider move).
    pub fn set_local(&mut self, key: &str, field: &str, value: Value) {
        if let Some(f) = self.targets.iter_mut().find(|t| t.key == key).and_then(|t| t.fields.iter_mut().find(|f| f.field == field)) {
            f.value = value;
        }
    }

    /// Per-event and master intensity sliders of FeelPresets / FeelPlayers (the "Feel" section).
    pub fn feel_intensities(&self) -> Vec<(&TweakTargetEntry, &TweakField)> {
        self.targets
            .iter()
            .filter(|t| t.is_feel())
            .flat_map(|t| t.fields.iter().filter(|f| f.group == "Intensity" || (t.target.short_type() == "FeelPlayer" && f.field == "intensity")).map(move |f| (t, f)))
            .collect()
    }

    /// Build a coerced [`Change`] for `field` of the target with `key` (errors list what exists).
    pub fn change(&self, key: &str, field: &str, value: &Value) -> Result<Change> {
        let t = self.targets.iter().find(|t| t.key == key).with_context(|| {
            let known: Vec<&str> = self.targets.iter().take(20).map(|t| t.label.as_str()).collect();
            format!("no tweakable target `{key}` (known: {})", if known.is_empty() { "none — is anything marked [Tweakable]?".into() } else { known.join("; ") })
        })?;
        let f = t.fields.iter().find(|f| f.field == field).with_context(|| {
            format!("{} has no [Tweakable] field `{field}` (fields: {})", t.label, t.fields.iter().map(|f| f.field.as_str()).collect::<Vec<_>>().join(", "))
        })?;
        Ok(Change { target: t.target.clone(), field: field.to_owned(), value: f.coerce(value)? })
    }
}

/// One value to write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub target: TweakTarget,
    pub field: String,
    pub value: Value,
}

impl Change {
    pub fn id(&self) -> String {
        change_id(&self.target, &self.field)
    }
}

/// Id of a field change: `<target key>#<field>` (as the bridge's pending entries use).
pub fn change_id(target: &TweakTarget, field: &str) -> String {
    format!("{}#{field}", target.key())
}

/// `tweak_set` arguments.
pub fn set_request(changes: &[Change]) -> Result<Value> {
    if changes.is_empty() {
        bail!("nothing to set");
    }
    if changes.len() > MAX_CHANGES {
        bail!("at most {MAX_CHANGES} changes per call");
    }
    Ok(json!({ "changes": changes }))
}

// ----------------------------------------------------------------- keep/discard

fn yes() -> bool {
    true
}

/// A play-mode change captured when Play Mode ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingChange {
    pub id: String,
    pub target: TweakTarget,
    pub field: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub kind: Option<TweakKind>,
    /// Value when Play Mode ended.
    #[serde(default)]
    pub value: Value,
    /// Value before the first change.
    #[serde(default)]
    pub original: Value,
    #[serde(default = "yes")]
    pub persistable: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub reviewable: bool,
    #[serde(default)]
    pub review_original: Option<Value>,
    #[serde(default)]
    pub review_reason: Option<String>,
}

impl PendingChange {
    pub fn summary(&self) -> String {
        format!("{}: {} → {}", self.label, display_value(&self.original), display_value(&self.value))
    }

    pub fn reviewed_summary(&self) -> String {
        let original = self.review_original.as_ref().unwrap_or(&self.original);
        format!("{}: {} → {}", self.label, display_value(original), display_value(&self.value))
    }

    /// Unchanged after all (moved and moved back).
    pub fn is_noop(&self) -> bool {
        same_value(&self.value, &self.original)
    }
}

/// `tweak_persist` arguments deciding every pending change: ids in `keep` that can be persisted
/// are kept, everything else is discarded (assets/prefabs revert to the original value).
pub fn persist_request(pending: &[PendingChange], keep: &BTreeSet<String>) -> Value {
    let (k, d): (Vec<&PendingChange>, Vec<&PendingChange>) = pending.iter().partition(|p| p.persistable && !p.is_noop() && keep.contains(&p.id));
    json!({
        "keep": k.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        "discard": d.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TweakReview {
    pub scope: String,
    pub token: String,
}

impl TweakReview {
    fn read(value: &Value) -> Option<Self> {
        let scope = value["reviewScope"].as_str()?;
        let token = value["reviewToken"].as_str()?;
        (value["playing"] == false
            && scope.len() == 32
            && scope.bytes().all(|byte| byte.is_ascii_hexdigit())
            && token.len() == 44
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')))
        .then(|| Self {
            scope: scope.into(),
            token: token.into(),
        })
    }
}

// ----------------------------------------------------------------------- presets

/// A named snapshot of tweak values (`Design/tweaks/<name>.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TweakPreset {
    #[serde(default = "one")]
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub saved_ms: i64,
    pub values: Vec<PresetValue>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetValue {
    pub target: TweakTarget,
    pub field: String,
    #[serde(default)]
    pub label: String,
    pub value: Value,
}

/// File-name-safe preset name: letters, digits, `-` and `_` (spaces become `-`), 1–64 chars.
pub fn sanitize_preset_name(name: &str) -> Result<String> {
    let s: String = name.trim().chars().map(|c| if c.is_whitespace() { '-' } else { c }).filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    if s.is_empty() {
        bail!("preset name must contain letters or digits");
    }
    Ok(s)
}

pub fn preset_path(root: &Path, name: &str) -> Result<PathBuf> {
    Ok(root.join(PRESET_DIR).join(format!("{}.json", sanitize_preset_name(name)?)))
}

pub fn save_preset(root: &Path, preset: &TweakPreset) -> Result<PathBuf> {
    let path = preset_path(root, &preset.name)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    crate::unity::atomic_write(&path, serde_json::to_string_pretty(preset)?.as_bytes())?;
    Ok(path)
}

pub fn load_preset(root: &Path, name: &str) -> Result<TweakPreset> {
    let path = preset_path(root, name)?;
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

pub fn delete_preset(root: &Path, name: &str) -> Result<()> {
    let path = preset_path(root, name)?;
    std::fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))
}

/// Preset names (sorted).
pub fn list_presets(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join(PRESET_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|x| x.to_str()) == Some("json")).then(|| p.file_stem()?.to_str().map(str::to_owned)).flatten()
        })
        .collect();
    v.sort();
    v
}

/// Snapshot the current values (all targets, or just the one with `only_key`).
pub fn preset_from_list(name: &str, list: &TweakList, only_key: Option<&str>, now_ms: i64) -> Result<TweakPreset> {
    let name = sanitize_preset_name(name)?;
    let values: Vec<PresetValue> = list
        .targets
        .iter()
        .filter(|t| only_key.is_none_or(|k| t.key == k))
        .flat_map(|t| t.fields.iter().map(move |f| PresetValue { target: t.target.clone(), field: f.field.clone(), label: format!("{} · {}", t.label, f.label), value: f.value.clone() }))
        .collect();
    if values.is_empty() {
        bail!("nothing to save — no tweakable fields are listed");
    }
    Ok(TweakPreset { version: 1, name, saved_ms: now_ms, values })
}

/// Changes that apply a preset to the current list (re-coerced against today's ranges), plus the
/// labels of values whose target/field no longer exists.
pub fn preset_changes(preset: &TweakPreset, list: &TweakList) -> (Vec<Change>, Vec<String>) {
    let mut changes = Vec::new();
    let mut missing = Vec::new();
    for v in &preset.values {
        match list.change(&v.target.key(), &v.field, &v.value) {
            Ok(c) => {
                // skip values that are already there
                if list.find(&v.target.key(), &v.field).map(|(_, f)| !same_value(&f.value, &c.value)).unwrap_or(true) {
                    changes.push(c);
                }
            }
            Err(_) => missing.push(if v.label.is_empty() { format!("{}#{}", v.target.key(), v.field) } else { v.label.clone() }),
        }
    }
    (changes, missing)
}

// ---------------------------------------------------------------------- debounce

/// Coalesces rapid slider moves: the latest value per field is sent once the field has been
/// quiet for `quiet_ms` (or at least every `max_wait_ms` while it keeps moving).
#[derive(Debug, Clone)]
pub struct Debouncer {
    quiet_ms: i64,
    max_wait_ms: i64,
    pending: BTreeMap<String, (Change, i64, i64)>,
}

impl Debouncer {
    pub fn new(quiet_ms: i64, max_wait_ms: i64) -> Self {
        Self { quiet_ms, max_wait_ms, pending: BTreeMap::new() }
    }

    pub fn push(&mut self, change: Change, now_ms: i64) {
        let id = change.id();
        let first = self.pending.get(&id).map(|(_, _, first)| *first).unwrap_or(now_ms);
        self.pending.insert(id, (change, now_ms, first));
    }

    /// Changes whose field went quiet (or waited too long), removed from the queue.
    pub fn take_due(&mut self, now_ms: i64) -> Vec<Change> {
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, (_, last, first))| now_ms - last >= self.quiet_ms || now_ms - first >= self.max_wait_ms)
            .map(|(k, _)| k.clone())
            .collect();
        due.into_iter().filter_map(|k| self.pending.remove(&k).map(|(c, _, _)| c)).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// A change for this [`change_id`] is waiting to be sent.
    pub fn contains(&self, id: &str) -> bool {
        self.pending.contains_key(id)
    }
}

impl Default for Debouncer {
    fn default() -> Self {
        Self::new(120, 400)
    }
}

// -------------------------------------------------------------------------- feel

pub const FEEL_EVENTS: [&str; 5] = ["hit", "jump", "land", "pickup", "death"];

/// `Assets/…/X.prefab`, `Assets/…/X.prefab:Child/Path` or `Assets/…/Level.unity:Root/Object`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeelTarget {
    pub prefab_path: Option<String>,
    pub scene_path: Option<String>,
    pub object_path: String,
}

impl FeelTarget {
    /// The asset file the bridge edits.
    pub fn asset_path(&self) -> &str {
        self.prefab_path.as_deref().or(self.scene_path.as_deref()).unwrap_or_default()
    }
}

fn asset_rel(p: &str, what: &str) -> Result<String> {
    let p = p.trim().replace('\\', "/");
    if !p.starts_with("Assets/") || p.split('/').any(|s| s == ".." || s.is_empty()) {
        bail!("{what} must be a path under Assets/ (got `{p}`)");
    }
    Ok(p)
}

pub fn parse_feel_target(s: &str) -> Result<FeelTarget> {
    let s = s.trim();
    let (asset, object) = match s.find(".prefab").or_else(|| s.find(".unity")) {
        Some(i) => {
            let ext_end = i + if s[i..].starts_with(".prefab") { ".prefab".len() } else { ".unity".len() };
            let rest = &s[ext_end..];
            let object = match rest.strip_prefix(':') {
                Some(o) => o.trim().trim_matches('/').to_owned(),
                None if rest.is_empty() => String::new(),
                None => bail!("target `{s}`: put the object path after a ':' (e.g. Assets/Scenes/Level.unity:Player)"),
            };
            (&s[..ext_end], object)
        }
        None => bail!("target must be a .prefab (optionally `:Child/Path`) or a .unity scene with `:Root/Object` (got `{s}`)"),
    };
    let asset = asset_rel(asset, "target")?;
    if asset.ends_with(".prefab") {
        Ok(FeelTarget { prefab_path: Some(asset), scene_path: None, object_path: object })
    } else {
        if object.is_empty() {
            bail!("scene targets need the object: `{asset}:Root/Object`");
        }
        Ok(FeelTarget { prefab_path: None, scene_path: Some(asset), object_path: object })
    }
}

/// Validate MCP `feel_apply` arguments and build the bridge's: `{target, events?, intensity?,
/// presetPath?, writeHooks?}` → `{prefabPath|scenePath, objectPath, events, intensity, presetPath?, writeHooks}`.
pub fn feel_apply_args(a: &Value) -> Result<(FeelTarget, Value)> {
    let target = parse_feel_target(a.get("target").and_then(Value::as_str).context("target is required (e.g. Assets/_Project/Prefabs/Player.prefab)")?)?;
    let mut events: Vec<String> = Vec::new();
    match a.get("events") {
        None | Some(Value::Null) => events.extend(FEEL_EVENTS.iter().map(|e| e.to_string())),
        Some(Value::Array(list)) => {
            for e in list {
                let e = e.as_str().context("events must be strings")?.trim().to_ascii_lowercase();
                if !FEEL_EVENTS.contains(&e.as_str()) {
                    bail!("unknown event `{e}` (expected: {})", FEEL_EVENTS.join(", "));
                }
                if !events.contains(&e) {
                    events.push(e);
                }
            }
        }
        Some(_) => bail!("events must be an array, e.g. [\"hit\", \"land\"]"),
    }
    if events.is_empty() {
        bail!("events is empty — pick from {}", FEEL_EVENTS.join(", "));
    }
    let intensity = match a.get("intensity") {
        None | Some(Value::Null) => 1.0,
        Some(v) => v.as_f64().filter(|x| x.is_finite()).context("intensity must be a number")?,
    };
    if !(0.0..=3.0).contains(&intensity) {
        bail!("intensity must be between 0 and 3 (1 = default, 0.5 = subtle, 2 = arcade)");
    }
    let mut args = json!({
        "objectPath": target.object_path,
        "events": events,
        "intensity": round6(intensity),
        "writeHooks": a.get("writeHooks").and_then(Value::as_bool).unwrap_or(true),
    });
    match (&target.prefab_path, &target.scene_path) {
        (Some(p), _) => args["prefabPath"] = json!(p),
        (_, Some(s)) => args["scenePath"] = json!(s),
        _ => unreachable!(),
    }
    if let Some(p) = a.get("presetPath").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) {
        let p = asset_rel(p, "presetPath")?;
        if !p.ends_with(".asset") {
            bail!("presetPath must end with .asset");
        }
        args["presetPath"] = json!(p);
    }
    Ok((target, args))
}

pub fn polish_pass_prompt(feature: &str, notes: &str) -> String {
    let notes = notes.trim();
    format!(
        "POLISH PASS — add game feel (\"juice\") to: {feature}\n\n\
         {}\
         1. Install the feel starter kit if Assets/_Project/Scripts/Starter/Feel/ is missing (unity_starter_kit_install kit=feel), then unity_compile.\n\
         2. Find the objects involved (gdd_and_symbol_indexer, unity_scene_graph) and run feel_apply on each prefab or scene object with the events that fit (hit, jump, land, pickup, death). Prefer intensity 1; use 0.5 for subtle UI-ish feedback and 1.5–2 for arcade games.\n\
         3. Where an event only exists in code, call FeelPlayer.PlayHit()/PlayJump()/PlayLand()/PlayPickup()/PlayDeath() from it (or add the generated hook component after compiling).\n\
         4. Mark the new numbers you introduce in gameplay code [Tweakable(min, max, step, \"Group\")] so the developer can tune them live in the Tweak panel.\n\
         5. Do not change gameplay rules, controls or balance — feel only. unity_compile must report 0 errors.\n\n\
         Finish with a list of what you changed per object (components added, events wired, presets created) and how to see it in Play Mode.",
        if notes.is_empty() { String::new() } else { format!("Developer notes: {notes}\n\n") }
    )
}

/// One-task Unity Systems blueprint for a polish pass (Quick-Edit path: no Tier-1 gate, diff to review).
pub fn polish_pass_blueprint(feature: &str, notes: &str) -> FeatureBlueprint {
    let feature = feature.trim();
    let title: String = format!("Polish pass: {feature}").chars().take(70).collect();
    let detail = polish_pass_prompt(feature, notes);
    FeatureBlueprint {
        title: title.clone(),
        summary: detail.clone(),
        activated_agents: vec![Role::UnitySystems],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(), id: QUICK_EDIT_TASK.into(), role: Role::UnitySystems, title, detail, deps: vec![], produces_assets: vec![], consumes_assets: vec![], persona: None }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 1, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Polish pass: feel only (feel kit, feel_apply, [Tweakable]); no gameplay-rule changes; compile-clean".into()],
        alternatives: vec![], gdd_sections: vec![],
    }
}

// ---------------------------------------------------------------------- studio

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

impl Studio {
    fn tweak_bridge(&self) -> UnityBridge {
        let cfg = self.config();
        let mut b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        b
    }

    fn tweak_online(&self) -> Result<UnityBridge> {
        let b = self.tweak_bridge();
        if !b.is_online() {
            bail!("open the project in Unity — the Tweak panel talks to the running Editor");
        }
        Ok(b)
    }

    /// `[Tweakable]` fields of the open Editor (live objects while playing).
    pub async fn tweak_list(&self, include_prefabs: bool, filter: Option<String>) -> Result<TweakList> {
        let b = self.tweak_online()?;
        let mut args = json!({ "includePrefabs": include_prefabs });
        if let Some(f) = filter.filter(|f| !f.trim().is_empty()) {
            args["filter"] = json!(f.trim());
        }
        let v = b.call("tweak_list", args, &opts(15)).await?.into_result()?;
        serde_json::from_value(v).context("unexpected tweak_list result")
    }

    /// Send coerced changes (live in Play Mode; Undo + dirty in Edit Mode).
    pub async fn tweak_set(&self, changes: Vec<Change>, scope: &str) -> Result<Value> {
        let mut args = set_request(&changes)?;
        args["expectedScope"] = json!(scope);
        self.tweak_online()?.call("tweak_set", args, &opts(15)).await?.into_result()
    }

    /// Play-mode changes waiting for keep/discard.
    pub async fn tweak_pending(&self) -> Result<(Vec<PendingChange>, Option<TweakReview>)> {
        let v = self
            .tweak_online()?
            .call("tweak_pending", json!({}), &opts(10))
            .await?
            .into_result()?;
        let review = TweakReview::read(&v);
        let pending = serde_json::from_value(v["pending"].clone())
            .context("unexpected tweak_pending result")?;
        Ok((pending, review))
    }

    pub async fn tweak_apply_review(
        &self,
        review: TweakReview,
        keep: BTreeSet<String>,
        expected_head: Option<String>,
    ) -> Result<Value> {
        if keep.is_empty() || keep.len() > MAX_CHANGES {
            bail!("Select between 1 and {MAX_CHANGES} captured changes.");
        }
        if let Some(head) = expected_head {
            use crate::gitops::inspection::{playtest_revision, PlaytestRevision};
            let root = self.paths.root.clone();
            let check = tokio::task::spawn_blocking(move || playtest_revision(&root));
            let pin = tokio::time::timeout(std::time::Duration::from_millis(350), check)
                .await
                .ok();
            if !matches!(pin, Some(Ok(PlaytestRevision::Clean(current))) if current == head) {
                bail!("The working tree no longer matches the reviewed Play candidate.");
            }
        }
        let args = json!({"reviewScope": review.scope, "reviewToken": review.token, "keep": keep});
        self.tweak_online()?
            .call("tweak_persist", args, &opts(120))
            .await?
            .into_result()
    }

    /// Keep the chosen pending changes (written into scenes/prefabs/assets) and discard the rest.
    pub async fn tweak_keep(
        &self,
        pending: &[PendingChange],
        keep: &BTreeSet<String>,
        discard_review: Option<TweakReview>,
    ) -> Result<Value> {
        let req = match discard_review {
            Some(review) => json!({
                "reviewScope": review.scope, "reviewToken": review.token,
                "discard": pending.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            }),
            None => persist_request(pending, keep),
        };
        let r = self
            .tweak_online()?
            .call("tweak_persist", req, &opts(120))
            .await?
            .into_result()?;
        let kept = r["kept"].as_array().map(Vec::len).unwrap_or(0);
        let discarded = r["discarded"].as_array().map(Vec::len).unwrap_or(0);
        self.log(
            crate::events::Level::Info,
            "tweak",
            format!("kept {kept} play-mode change(s), discarded {discarded}"),
        );
        Ok(r)
    }

    /// Apply a saved preset to the live values; returns the result and values that no longer exist.
    pub async fn tweak_apply_preset(&self, name: &str, scope: &str) -> Result<(Value, Vec<String>)> {
        self.tweak_apply_preset_checked(name, scope, None).await
    }

    /// Apply only the snapshot reviewed in the UI when supplied.
    pub async fn tweak_apply_preset_checked(
        &self,
        name: &str,
        scope: &str,
        reviewed: Option<&TweakPreset>,
    ) -> Result<(Value, Vec<String>)> {
        let preset = load_preset(&self.paths.root, name)?;
        if reviewed.is_some_and(|expected| expected != &preset) {
            bail!("The saved preset changed. Reload the comparison before applying.");
        }
        let list = self.tweak_list(false, None).await?;
        if list.write_scope() != Some(scope) {
            bail!("The Tweak session changed. Refresh the fields before editing.");
        }
        let (changes, missing) = preset_changes(&preset, &list);
        if changes.is_empty() {
            return Ok((json!({ "applied": [], "note": "all values already match" }), missing));
        }
        let mut out = Value::Null;
        for chunk in changes.chunks(MAX_CHANGES) {
            out = self.tweak_set(chunk.to_vec(), scope).await?;
        }
        Ok((out, missing))
    }

    /// Start a polish-pass quick task (Unity Systems adds feel to `feature`; review the diff after).
    pub fn polish_pass(self: &Arc<Self>, feature: &str, notes: &str) -> Result<String> {
        if feature.trim().is_empty() {
            bail!("name the feature or object to polish (e.g. \"player jump and landing\")");
        }
        let bp = polish_pass_blueprint(feature, notes);
        let prompt = polish_pass_prompt(feature.trim(), notes);
        self.start_quick_task(bp, &prompt, Some(format!("polish:{}", feature.trim())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(kind: TweakKind, min: Option<f64>, max: Option<f64>, step: Option<f64>) -> TweakField {
        TweakField { field: "f".into(), label: "F".into(), group: String::new(), kind, value: json!(0), min, max, step, enum_names: vec![] }
    }

    #[test]
    fn write_scope_requires_a_current_bridge_token() {
        let mut list = sample_list();
        assert_eq!(list.write_scope(), None);
        list.edit_scope = Some("invalid".to_owned());
        assert_eq!(list.write_scope(), None);
        let scope = "0fedcba9876543210fedcba987654321";
        list.edit_scope = Some(scope.to_owned());
        assert_eq!(list.write_scope(), Some(scope));
    }

    /// A trimmed `tweak_list` answer in the bridge's exact shape.
    fn sample_list() -> TweakList {
        serde_json::from_value(json!({
            "playing": true,
            "targets": [
                {
                    "target": {"kind": "scene", "path": "Assets/_Project/Scenes/Level1.unity", "object": "Player", "component": "Game.PlayerController", "index": 0, "occurrence": 0},
                    "key": "scene|Assets/_Project/Scenes/Level1.unity|Player|Game.PlayerController|0|0",
                    "label": "Player (PlayerController)", "type": "PlayerController",
                    "fields": [
                        {"field": "jumpHeight", "label": "Jump Height", "group": "Jump", "kind": "float", "value": 3.2, "min": 0.0, "max": 20.0, "step": 0.1},
                        {"field": "airJumps", "label": "Air Jumps", "group": "Jump", "kind": "int", "value": 1, "min": 0.0, "max": 3.0},
                        {"field": "tint", "label": "Tint", "group": "", "kind": "color", "value": [1, 1, 1, 1]},
                        {"field": "mode", "label": "Mode", "group": "", "kind": "enum", "value": "Walk", "enumNames": ["Walk", "Run"]}
                    ]
                },
                {
                    "target": {"kind": "asset", "path": "Assets/_Project/Settings/Feel/PlayerFeel.asset", "object": "", "component": "Game.Starter.Feel.FeelPreset", "index": 0, "occurrence": 0},
                    "key": "asset|Assets/_Project/Settings/Feel/PlayerFeel.asset||Game.Starter.Feel.FeelPreset|0|0",
                    "label": "PlayerFeel (FeelPreset)", "type": "FeelPreset",
                    "fields": [
                        {"field": "intensity", "label": "Master", "group": "Intensity", "kind": "float", "value": 1.0, "min": 0.0, "max": 3.0, "step": 0.05},
                        {"field": "hitIntensity", "label": "Hit", "group": "Intensity", "kind": "float", "value": 1.0, "min": 0.0, "max": 3.0, "step": 0.05},
                        {"field": "hitShake", "label": "Shake", "group": "Hit", "kind": "float", "value": 0.35, "min": 0.0, "max": 1.0, "step": 0.01}
                    ]
                }
            ],
            "truncated": false, "skipped": [], "pending": 0, "touched": 2
        }))
        .unwrap()
    }

    #[test]
    fn keys_round_trip_and_match_the_bridge_format() {
        let list = sample_list();
        for t in &list.targets {
            assert_eq!(t.target.key(), t.key, "Rust key == bridge key");
            assert_eq!(TweakTarget::from_key(&t.key).unwrap(), t.target);
        }
        let weird = TweakTarget { kind: "scene".into(), path: "S".into(), object: "A|B/C".into(), component: "X".into(), index: 2, occurrence: 1 };
        assert_eq!(TweakTarget::from_key(&weird.key()).unwrap(), weird, "object paths may contain |");
        assert!(TweakTarget::from_key("scene|a|b").is_err());
        assert!(TweakTarget::from_key("thing|a|b|c|0|0").is_err());
        assert!(TweakTarget::from_key("scene|a|b|c|x|0").is_err());
        assert_eq!(list.targets[1].target.short_type(), "FeelPreset");
    }

    #[test]
    fn numbers_clamp_snap_and_round() {
        let f = field(TweakKind::Float, Some(0.0), Some(20.0), Some(0.1));
        assert_eq!(f.coerce(&json!(3.24)).unwrap(), json!(3.2));
        assert_eq!(f.coerce(&json!(3.26)).unwrap(), json!(3.3));
        assert_eq!(f.coerce(&json!(-5)).unwrap(), json!(0.0));
        assert_eq!(f.coerce(&json!(99.0)).unwrap(), json!(20.0));
        assert_eq!(f.coerce(&json!("7.5")).unwrap(), json!(7.5), "numeric strings are accepted");
        assert!(f.coerce(&json!("lots")).is_err());
        assert!(f.coerce(&json!(null)).is_err());
        assert!(f.coerce(&json!([1])).is_err());
        // no range: no clamp; step still snaps around 0
        let free = field(TweakKind::Float, None, None, Some(0.25));
        assert_eq!(free.coerce(&json!(1234.3)).unwrap(), json!(1234.25));
        // max <= min is "no range" (like the attribute's HasRange)
        let bad = field(TweakKind::Float, Some(5.0), Some(5.0), None);
        assert_eq!(bad.coerce(&json!(-1.0)).unwrap(), json!(-1.0));
        // ints round after clamping
        let i = field(TweakKind::Int, Some(0.0), Some(3.0), None);
        assert_eq!(i.coerce(&json!(2.6)).unwrap(), json!(3));
        assert_eq!(i.coerce(&json!(7)).unwrap(), json!(3));
        assert_eq!(i.coerce(&json!(true)).unwrap(), json!(1));
        // a step not anchored at 0 snaps relative to min
        let off = field(TweakKind::Float, Some(0.05), Some(1.0), Some(0.1));
        assert_eq!(off.coerce(&json!(0.27)).unwrap(), json!(0.25));
    }

    #[test]
    fn other_kinds_coerce() {
        let b = field(TweakKind::Bool, None, None, None);
        assert_eq!(b.coerce(&json!(1)).unwrap(), json!(true));
        assert_eq!(b.coerce(&json!("FALSE")).unwrap(), json!(false));
        assert!(b.coerce(&json!("maybe")).is_err());

        let mut e = field(TweakKind::Enum, None, None, None);
        e.enum_names = vec!["Walk".into(), "Run".into()];
        assert_eq!(e.coerce(&json!("run")).unwrap(), json!("Run"));
        assert_eq!(e.coerce(&json!(0)).unwrap(), json!("Walk"));
        assert!(e.coerce(&json!(5)).is_err());
        assert!(e.coerce(&json!("Fly")).is_err());

        let c = field(TweakKind::Color, None, None, None);
        assert_eq!(c.coerce(&json!("#FF8000")).unwrap(), json!([1.0, 0.501961, 0.0, 1.0]));
        assert_eq!(c.coerce(&json!("00000080")).unwrap(), json!([0.0, 0.0, 0.0, 0.501961]));
        assert_eq!(c.coerce(&json!([2.0, -1.0, 0.5])).unwrap(), json!([2.0, 0.0, 0.5, 1.0]), "HDR kept, negatives clamped, alpha defaults to 1");
        assert_eq!(c.coerce(&json!({"r": 0.1, "g": 0.2, "b": 0.3, "a": 0.4})).unwrap(), json!([0.1, 0.2, 0.3, 0.4]));
        assert!(c.coerce(&json!("#12")).is_err());
        assert!(c.coerce(&json!([1, 2])).is_err());

        let v = field(TweakKind::Vector3, Some(-1.0), Some(1.0), None);
        assert_eq!(v.coerce(&json!([0.5, 9, -9])).unwrap(), json!([0.5, 1.0, -1.0]), "vectors clamp per component");
        assert_eq!(v.coerce(&json!({"x": 0.1, "y": 0.2, "z": 0.3})).unwrap(), json!([0.1, 0.2, 0.3]));
        assert!(v.coerce(&json!({"x": 0.1, "y": 0.2})).is_err());
        assert!(v.coerce(&json!([1, 2])).is_err());
        assert_eq!(field(TweakKind::Vector2, None, None, None).coerce(&json!([1, 2, 3])).unwrap(), json!([1.0, 2.0]));

        let s = field(TweakKind::String, None, None, None);
        assert_eq!(s.coerce(&json!(5)).unwrap(), json!("5"));
    }

    #[test]
    fn slider_helpers() {
        let mut f = field(TweakKind::Float, Some(0.0), Some(10.0), Some(0.5));
        f.value = json!(2.5);
        assert_eq!(f.fraction(), Some(0.25));
        assert_eq!(f.at_fraction(0.33), Some(json!(3.5)));
        assert_eq!(f.at_fraction(2.0), Some(json!(10.0)));
        assert_eq!(f.nudged(1.0), Some(json!(3.0)));
        assert_eq!(f.nudged(-10.0), Some(json!(0.0)));
        assert_eq!(field(TweakKind::Int, None, None, None).nudge_step(), 1.0);
        assert_eq!(field(TweakKind::Float, Some(0.0), Some(2.0), None).nudge_step(), 0.02);
        assert_eq!(field(TweakKind::Float, None, None, None).at_fraction(0.5), None);
        f.value = json!(0.125);
        assert_eq!(f.display(), "0.125");
        f.value = json!([1.0, 0.5]);
        assert_eq!(f.display(), "(1, 0.5)");
    }

    #[test]
    fn list_lookup_groups_and_feel_section() {
        let mut list = sample_list();
        let c = list.change(&list.targets[0].key.clone(), "jumpHeight", &json!(25)).unwrap();
        assert_eq!(c.value, json!(20.0));
        assert_eq!(c.id(), format!("{}#jumpHeight", list.targets[0].key));
        let err = list.change(&list.targets[0].key.clone(), "speed", &json!(1)).unwrap_err().to_string();
        assert!(err.contains("jumpHeight"), "{err}");
        assert!(list.change("scene|nope|x|y|0|0", "f", &json!(1)).is_err());

        let groups = list.targets[0].groups();
        assert_eq!(groups.iter().map(|(g, v)| (g.as_str(), v.len())).collect::<Vec<_>>(), vec![("", 2), ("Jump", 2)]);

        let feel = list.feel_intensities();
        assert_eq!(feel.iter().map(|(_, f)| f.field.as_str()).collect::<Vec<_>>(), vec!["intensity", "hitIntensity"]);

        let key = list.targets[0].key.clone();
        list.set_local(&key, "jumpHeight", json!(4.0));
        assert_eq!(list.find(&key, "jumpHeight").unwrap().1.value, json!(4.0));
        assert!(set_request(&[]).is_err());
        assert_eq!(set_request(std::slice::from_ref(&c)).unwrap()["changes"][0]["target"]["kind"], "scene");
        assert!(set_request(&vec![c; MAX_CHANGES + 1]).is_err());
    }

    #[test]
    fn preset_round_trip_and_apply() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let list = sample_list();
        let p = preset_from_list("Floaty jump!", &list, None, 42).unwrap();
        assert_eq!(p.name, "Floaty-jump");
        assert_eq!(p.values.len(), 7);
        let path = save_preset(root, &p).unwrap();
        assert!(path.ends_with("Design/tweaks/Floaty-jump.json"));
        assert_eq!(load_preset(root, "Floaty jump!").unwrap(), p);
        let only = preset_from_list("player", &list, Some(&list.targets[0].key), 1).unwrap();
        assert_eq!(only.values.len(), 4);
        save_preset(root, &only).unwrap();
        assert_eq!(list_presets(root), vec!["Floaty-jump", "player"]);

        // applying an identical preset changes nothing; edited values become clamped changes
        let (changes, missing) = preset_changes(&p, &list);
        assert!(changes.is_empty() && missing.is_empty());
        let mut edited = p.clone();
        edited.values[0].value = json!(50); // jumpHeight → clamped to 20
        edited.values.push(PresetValue { target: list.targets[0].target.clone(), field: "gone".into(), label: "Player · Gone".into(), value: json!(1) });
        let (changes, missing) = preset_changes(&edited, &list);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].value, json!(20.0));
        assert_eq!(missing, vec!["Player · Gone"]);

        delete_preset(root, "player").unwrap();
        assert_eq!(list_presets(root), vec!["Floaty-jump"]);
        assert!(sanitize_preset_name("../../etc").unwrap() == "etc", "no traversal");
        assert!(sanitize_preset_name("  ").is_err());
        assert!(sanitize_preset_name("..").is_err());
        assert!(preset_from_list("x", &TweakList::default(), None, 0).is_err());
    }

    #[test]
    fn pending_changes_become_one_persist_request() {
        let pending: Vec<PendingChange> = serde_json::from_value(json!([
            {"id": "a#jumpHeight", "target": {"kind": "scene", "path": "Assets/S.unity", "object": "Player", "component": "P"}, "field": "jumpHeight", "label": "Player · Jump", "kind": "float", "value": 4.0, "original": 3.2, "persistable": true},
            {"id": "b#speed", "target": {"kind": "scene", "path": "Assets/S.unity", "object": "Enemy(Clone)", "component": "E"}, "field": "speed", "label": "Enemy · Speed", "kind": "float", "value": 2.0, "original": 1.0, "persistable": false, "reason": "spawned at runtime"},
            {"id": "c#hitShake", "target": {"kind": "asset", "path": "Assets/F.asset", "component": "FeelPreset"}, "field": "hitShake", "label": "Feel · Shake", "kind": "float", "value": 0.5, "original": 0.35},
            {"id": "d#tint", "target": {"kind": "scene", "path": "Assets/S.unity", "object": "Player", "component": "P"}, "field": "tint", "label": "Player · Tint", "kind": "color", "value": [1, 1, 1, 1], "original": [1, 1, 1, 1]}
        ]))
        .unwrap();
        assert!(pending[2].persistable, "persistable defaults to true");
        assert_eq!(pending[0].summary(), "Player · Jump: 3.2 → 4");
        assert!(pending[3].is_noop());
        let keep: BTreeSet<String> = ["a#jumpHeight", "b#speed", "d#tint"].iter().map(|s| s.to_string()).collect();
        let req = persist_request(&pending, &keep);
        assert_eq!(req["keep"], json!(["a#jumpHeight"]), "non-persistable and unchanged entries are never kept");
        assert_eq!(req["discard"], json!(["b#speed", "c#hitShake", "d#tint"]), "every pending change gets a decision");
        assert_eq!(persist_request(&pending, &BTreeSet::new())["keep"], json!([]));
    }

    #[test]
    fn debouncer_sends_latest_value_once_quiet() {
        let t = TweakTarget { kind: "scene".into(), path: "S".into(), object: "P".into(), component: "C".into(), index: 0, occurrence: 0 };
        let ch = |field: &str, v: f64| Change { target: t.clone(), field: field.into(), value: json!(v) };
        let mut d = Debouncer::new(100, 300);
        d.push(ch("a", 1.0), 0);
        d.push(ch("a", 2.0), 50);
        d.push(ch("b", 9.0), 60);
        assert!(d.take_due(120).is_empty(), "a moved 70 ms ago, b 60 ms ago");
        let due = d.take_due(160);
        assert_eq!(due.len(), 2);
        assert_eq!(due.iter().find(|c| c.field == "a").unwrap().value, json!(2.0), "latest value wins");
        assert!(d.is_empty());
        // a field that keeps moving is still sent after max_wait
        for (i, now) in (0..400).step_by(50).enumerate() {
            d.push(ch("a", i as f64), now);
        }
        assert_eq!(d.take_due(400).len(), 1);
    }

    #[test]
    fn feel_targets_and_args_validate() {
        let t = parse_feel_target("Assets/_Project/Prefabs/Player.prefab").unwrap();
        assert_eq!((t.prefab_path.as_deref(), t.object_path.as_str()), (Some("Assets/_Project/Prefabs/Player.prefab"), ""));
        let t = parse_feel_target("Assets/_Project/Prefabs/Player.prefab:Model/Body/").unwrap();
        assert_eq!(t.object_path, "Model/Body");
        let t = parse_feel_target(" Assets/_Project/Scenes/Level1.unity:Player ").unwrap();
        assert_eq!((t.scene_path.as_deref(), t.object_path.as_str(), t.asset_path()), (Some("Assets/_Project/Scenes/Level1.unity"), "Player", "Assets/_Project/Scenes/Level1.unity"));
        assert!(parse_feel_target("Assets/_Project/Scenes/Level1.unity").is_err(), "scene needs an object");
        assert!(parse_feel_target("Assets/../secrets.prefab").is_err());
        assert!(parse_feel_target("/abs/Player.prefab").is_err());
        assert!(parse_feel_target("Assets/Player.prefabX").is_err());
        assert!(parse_feel_target("Assets/Player.cs").is_err());

        let (_, args) = feel_apply_args(&json!({"target": "Assets/P.prefab", "events": ["Hit", "land", "hit"], "intensity": 1.5})).unwrap();
        assert_eq!(args["events"], json!(["hit", "land"]), "lower-cased and de-duplicated");
        assert_eq!(args["prefabPath"], "Assets/P.prefab");
        assert_eq!(args["intensity"], json!(1.5));
        assert!(args.get("scenePath").is_none());
        let (_, args) = feel_apply_args(&json!({"target": "Assets/S.unity:Hero", "presetPath": "Assets/_Project/Settings/Feel/Hero.asset"})).unwrap();
        assert_eq!(args["events"].as_array().unwrap().len(), 5, "default: every event");
        assert_eq!((args["scenePath"].as_str(), args["objectPath"].as_str(), args["intensity"].as_f64()), (Some("Assets/S.unity"), Some("Hero"), Some(1.0)));
        assert_eq!(args["writeHooks"], true);
        for bad in [
            json!({}),
            json!({"target": "Assets/P.prefab", "events": ["explode"]}),
            json!({"target": "Assets/P.prefab", "events": []}),
            json!({"target": "Assets/P.prefab", "events": "hit"}),
            json!({"target": "Assets/P.prefab", "intensity": 9}),
            json!({"target": "Assets/P.prefab", "intensity": -0.1}),
            json!({"target": "Assets/P.prefab", "intensity": "loud"}),
            json!({"target": "Assets/P.prefab", "presetPath": "Assets/x.txt"}),
            json!({"target": "Assets/P.prefab", "presetPath": "Settings/x.asset"}),
        ] {
            assert!(feel_apply_args(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn polish_pass_is_a_unity_systems_quick_task() {
        let bp = polish_pass_blueprint("  player jump and landing ", "keep it subtle");
        assert_eq!(bp.title, "Polish pass: player jump and landing");
        assert_eq!(bp.tasks.len(), 1);
        assert_eq!(bp.tasks[0].role, Role::UnitySystems);
        assert_eq!(bp.tasks[0].id, QUICK_EDIT_TASK);
        assert!(bp.tasks[0].detail.contains("feel_apply") && bp.tasks[0].detail.contains("[Tweakable"));
        assert!(bp.tasks[0].detail.contains("Developer notes: keep it subtle"));
        assert!(!polish_pass_prompt("x", " ").contains("Developer notes"));
        assert!(Role::UnitySystems.may_call("feel_apply") && Role::UnitySystems.may_call("tweak_set") && Role::UnitySystems.may_call("tweak_list"));
        assert!(Role::UnitySystems.may_call("unity_starter_kit_install"));
    }
}
