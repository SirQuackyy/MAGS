//! Animator generator: a declarative Animator Controller spec in
//! `Design/animation/<character>.toml` → a validated build plan the Unity bridge executes
//! (`animator_build`), and back again (`animator_inspect` returns the same plan shape, turned
//! into a spec with [`spec_from_plan`]).
//!
//! The spec covers parameters, layers (weight, override/additive, avatar masks by humanoid body
//! part or mask asset), states with clips (`Assets/…/Hero.fbx#Run` picks a model sub-clip),
//! 1D / 2D blend trees, sub-state machines (`machine = "Combat/Combo"`), transitions with
//! readable conditions (`"Speed > 0.1"`, `"Grounded"`, `"!Grounded"`, `"Combo == 2"`), exit
//! time, duration and Any State / Entry / Exit, plus an optional `[rig]` table for Animation
//! Rigging constraints (`rig_setup`: foot/hand IK, look-at, damped chains).
//!
//! Every decision (condition modes, state positions, preset expansion) is made and tested here;
//! the C# side only applies the plan.

use crate::engine::Studio;
use crate::events::Level;
use crate::narrative::graph::{layout, Graph, Severity};
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::time::Duration;

pub const SPECS_DIR: &str = "Design/animation";
pub const ASSETS_ROOT: &str = "Assets/_Project/Animation";
pub const PLAN_VERSION: u32 = 1;
pub const MAX_STATES: usize = 300;
pub const MAX_TRANSITIONS: usize = 1000;
pub const MAX_PARAMETERS: usize = 200;
pub const MAX_LAYERS: usize = 16;
pub const MAX_BLEND_CHILDREN: usize = 64;

// ------------------------------------------------------------------ spec

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ParamType {
    #[default]
    Float,
    Int,
    Bool,
    Trigger,
}

impl ParamType {
    pub fn name(self) -> &'static str {
        match self {
            ParamType::Float => "float",
            ParamType::Int => "int",
            ParamType::Bool => "bool",
            ParamType::Trigger => "trigger",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamSpec {
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: ParamType,
    /// Number for float/int, `true`/`false` for bool (ignored for triggers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<toml::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BlendType {
    #[default]
    #[serde(rename = "1d")]
    OneD,
    #[serde(rename = "2d-simple")]
    Simple2d,
    #[serde(rename = "2d-freeform")]
    Freeform2d,
    #[serde(rename = "2d-cartesian")]
    Cartesian2d,
    Direct,
}

impl BlendType {
    pub fn name(self) -> &'static str {
        match self {
            BlendType::OneD => "1d",
            BlendType::Simple2d => "2d-simple",
            BlendType::Freeform2d => "2d-freeform",
            BlendType::Cartesian2d => "2d-cartesian",
            BlendType::Direct => "direct",
        }
    }
    pub fn is_2d(self) -> bool {
        matches!(self, BlendType::Simple2d | BlendType::Freeform2d | BlendType::Cartesian2d)
    }
    /// Unity `BlendTreeType` enum name.
    fn unity(self) -> &'static str {
        match self {
            BlendType::OneD => "Simple1D",
            BlendType::Simple2d => "SimpleDirectional2D",
            BlendType::Freeform2d => "FreeformDirectional2D",
            BlendType::Cartesian2d => "FreeformCartesian2D",
            BlendType::Direct => "Direct",
        }
    }
    fn from_unity(s: &str) -> Option<Self> {
        Some(match s {
            "Simple1D" => BlendType::OneD,
            "SimpleDirectional2D" => BlendType::Simple2d,
            "FreeformDirectional2D" => BlendType::Freeform2d,
            "FreeformCartesian2D" => BlendType::Cartesian2d,
            "Direct" => BlendType::Direct,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlendChildSpec {
    /// `Assets/…/Clip.anim` or `Assets/…/Model.fbx#ClipName`.
    pub clip: String,
    /// 1D threshold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    /// 2D position `[x, y]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f64; 2]>,
    /// Direct blend trees: the float parameter driving this child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlendSpec {
    #[serde(rename = "type", default)]
    pub kind: BlendType,
    #[serde(default)]
    pub param: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param_y: Option<String>,
    #[serde(default)]
    pub children: Vec<BlendChildSpec>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateSpec {
    pub name: String,
    /// Sub-state machine path inside the layer ("" = the layer's root, "Combat/Combo" nests).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// Float parameter multiplying the state speed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_param: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitionSpec {
    /// A state name, `Any` or `Entry`.
    pub from: String,
    /// A state name or `Exit`.
    pub to: String,
    /// Conditions, all must hold: `"Speed > 0.1"`, `"Speed < 0.1"`, `"Grounded"`, `"!Grounded"`,
    /// `"Combo == 2"`, `"Combo != 2"`, `"Jump"` (trigger).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<String>,
    /// Normalized exit time (0..1+); set → the transition has exit time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_time: Option<f64>,
    /// Seconds (`fixed_duration`, default) or normalized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_duration: Option<bool>,
    /// Any State transitions only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_transition_to_self: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Blending {
    #[default]
    Override,
    Additive,
}

/// Humanoid body parts for generated avatar masks (Unity `AvatarMaskBodyPart` names).
pub const BODY_PARTS: &[&str] = &[
    "Root", "Body", "Head", "LeftLeg", "RightLeg", "LeftArm", "RightArm", "LeftFingers", "RightFingers", "LeftFootIK", "RightFootIK", "LeftHandIK", "RightHandIK",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blending: Option<Blending>,
    /// An existing `.mask` asset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
    /// Or a generated humanoid mask enabling only these body parts (e.g. upper body:
    /// `["Body", "Head", "LeftArm", "RightArm", "LeftFingers", "RightFingers"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ik_pass: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_state: Option<String>,
    #[serde(rename = "state", default)]
    pub states: Vec<StateSpec>,
    #[serde(rename = "transition", default)]
    pub transitions: Vec<TransitionSpec>,
}

/// Animation Rigging constraint (see [`RigSpec`]). Bone references are hierarchy paths
/// relative to the rig target, or `@<HumanBodyBones>` (e.g. `@LeftFoot`) on humanoids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConstraintSpec {
    TwoBoneIk {
        name: String,
        root: String,
        mid: String,
        tip: String,
        #[serde(default = "one")]
        weight: f64,
        /// Hint direction away from the chord: `forward` (knees), `backward` (elbows).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
    },
    MultiAim {
        name: String,
        constrained: String,
        #[serde(default = "aim_z")]
        aim_axis: String,
        #[serde(default = "up_y")]
        up_axis: String,
        #[serde(default = "one")]
        weight: f64,
        #[serde(default = "min_limit")]
        min_limit: f64,
        #[serde(default = "max_limit")]
        max_limit: f64,
        /// Distance (m) of the generated aim target in front of the bone.
        #[serde(default = "two")]
        distance: f64,
    },
    Damped {
        name: String,
        /// Each bone is damped against its parent.
        bones: Vec<String>,
        #[serde(default = "half")]
        damp_position: f64,
        #[serde(default = "half")]
        damp_rotation: f64,
        #[serde(default = "one")]
        weight: f64,
    },
}

fn one() -> f64 {
    1.0
}
fn two() -> f64 {
    2.0
}
fn half() -> f64 {
    0.5
}
fn aim_z() -> String {
    "z".into()
}
fn up_y() -> String {
    "y".into()
}
fn min_limit() -> f64 {
    -60.0
}
fn max_limit() -> f64 {
    60.0
}

impl ConstraintSpec {
    pub fn name(&self) -> &str {
        match self {
            ConstraintSpec::TwoBoneIk { name, .. } | ConstraintSpec::MultiAim { name, .. } | ConstraintSpec::Damped { name, .. } => name,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            ConstraintSpec::TwoBoneIk { .. } => "two_bone_ik",
            ConstraintSpec::MultiAim { .. } => "multi_aim",
            ConstraintSpec::Damped { .. } => "damped",
        }
    }
}

/// Rig presets for humanoids.
pub const RIG_PRESETS: &[(&str, &str)] = &[
    ("feet_ik", "Two-bone IK on both legs (targets at the feet, knee hints forward)"),
    ("hands_ik", "Two-bone IK on both arms (targets at the hands, elbow hints backward)"),
    ("look_at", "Multi-aim on the head (and 40 % on the neck) towards a LookAt target"),
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigSpec {
    /// Hierarchy path of the character in the open scene, or an `Assets/….prefab`.
    #[serde(default)]
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<String>,
    #[serde(rename = "constraint", default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<ConstraintSpec>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimatorSpec {
    pub name: String,
    /// `Assets/….controller` (default `Assets/_Project/Animation/<name>/<name>.controller`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(rename = "parameter", default)]
    pub parameters: Vec<ParamSpec>,
    #[serde(rename = "layer", default)]
    pub layers: Vec<LayerSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<RigSpec>,
}

pub fn parse(text: &str) -> Result<AnimatorSpec> {
    toml::from_str(text).map_err(|e| anyhow::anyhow!("animator spec: {e}"))
}

pub fn to_toml(s: &AnimatorSpec) -> Result<String> {
    Ok(toml::to_string_pretty(s)?)
}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn valid_ident(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ' || c == '-' || c == '.') && !s.starts_with(' ') && !s.ends_with(' ')
}

pub fn default_controller(name: &str) -> String {
    format!("{ASSETS_ROOT}/{name}/{name}.controller")
}

// ------------------------------------------------------------------ conditions

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConditionPlan {
    pub parameter: String,
    /// `if` | `ifNot` | `greater` | `less` | `equals` | `notEqual` (Unity `AnimatorConditionMode`).
    pub mode: String,
    pub threshold: f64,
}

/// Parse a readable condition against the parameter table.
pub fn parse_condition(text: &str, params: &BTreeMap<String, ParamType>) -> Result<ConditionPlan> {
    let t = text.trim();
    if t.is_empty() {
        bail!("empty condition");
    }
    for (op, mode) in [("!=", "notEqual"), ("==", "equals"), (">=", ""), ("<=", ""), (">", "greater"), ("<", "less")] {
        if let Some((l, r)) = t.split_once(op) {
            if mode.is_empty() {
                bail!("`{t}`: use > or < (Unity conditions have no >= / <=)");
            }
            let p = l.trim();
            let v: f64 = r.trim().parse().map_err(|_| anyhow::anyhow!("`{t}`: `{}` is not a number", r.trim()))?;
            let kind = *params.get(p).with_context(|| format!("`{t}`: unknown parameter `{p}`"))?;
            match (kind, mode) {
                (ParamType::Float, "greater" | "less") => {}
                (ParamType::Float, _) => bail!("`{t}`: float parameters only support > and <"),
                (ParamType::Int, _) => {
                    if v.fract() != 0.0 {
                        bail!("`{t}`: `{p}` is an int");
                    }
                }
                (ParamType::Bool | ParamType::Trigger, _) => bail!("`{t}`: `{p}` is a {} — write `{p}` or `!{p}`", kind.name()),
            }
            return Ok(ConditionPlan { parameter: p.into(), mode: mode.into(), threshold: v });
        }
    }
    let (neg, p) = match t.strip_prefix('!') {
        Some(rest) => (true, rest.trim()),
        None => (false, t),
    };
    let kind = *params.get(p).with_context(|| format!("`{t}`: unknown parameter `{p}`"))?;
    match (kind, neg) {
        (ParamType::Bool, _) => Ok(ConditionPlan { parameter: p.into(), mode: if neg { "ifNot" } else { "if" }.into(), threshold: 0.0 }),
        (ParamType::Trigger, false) => Ok(ConditionPlan { parameter: p.into(), mode: "if".into(), threshold: 0.0 }),
        (ParamType::Trigger, true) => bail!("`{t}`: triggers can only be tested as set (`{p}`)"),
        (ParamType::Float | ParamType::Int, _) => bail!("`{t}`: `{p}` is a {} — compare it, e.g. `{p} > 0.1`", kind.name()),
    }
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// The readable form of a condition (inverse of [`parse_condition`]).
pub fn condition_text(c: &ConditionPlan) -> String {
    match c.mode.as_str() {
        "if" => c.parameter.clone(),
        "ifNot" => format!("!{}", c.parameter),
        "greater" => format!("{} > {}", c.parameter, fmt_num(c.threshold)),
        "less" => format!("{} < {}", c.parameter, fmt_num(c.threshold)),
        "equals" => format!("{} == {}", c.parameter, fmt_num(c.threshold)),
        "notEqual" => format!("{} != {}", c.parameter, fmt_num(c.threshold)),
        other => format!("{} ?{other}? {}", c.parameter, fmt_num(c.threshold)),
    }
}

// ------------------------------------------------------------------ findings

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub severity: Severity,
    /// Layer index (None: spec-wide).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<usize>,
    /// State name or `from → to` the finding is about.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subject: String,
    pub message: String,
}

impl Finding {
    fn new(severity: Severity, layer: Option<usize>, subject: impl Into<String>, message: impl Into<String>) -> Self {
        Finding { severity, layer, subject: subject.into(), message: message.into() }
    }
    pub fn text(&self) -> String {
        let at = match (self.layer, self.subject.is_empty()) {
            (Some(l), false) => format!("layer {l} · {}: ", self.subject),
            (Some(l), true) => format!("layer {l}: "),
            (None, false) => format!("{}: ", self.subject),
            (None, true) => String::new(),
        };
        format!("{}{at}{}", self.severity.label(), self.message)
    }
}

pub fn errors(f: &[Finding]) -> Vec<String> {
    f.iter().filter(|x| x.severity == Severity::Error).map(Finding::text).collect()
}

const CLIP_EXTS: &[&str] = &[".anim", ".fbx", ".glb", ".gltf", ".blend", ".dae", ".obj"];

fn check_clip(c: &str) -> Option<String> {
    let (path, _) = split_clip(c);
    if !path.starts_with("Assets/") && !path.starts_with("Packages/") {
        return Some(format!("clip `{c}` must be an Assets/… path"));
    }
    if path.contains("..") || path.contains('\\') {
        return Some(format!("clip `{c}`: use forward slashes and no `..`"));
    }
    let lower = path.to_ascii_lowercase();
    if !CLIP_EXTS.iter().any(|e| lower.ends_with(e)) {
        return Some(format!("clip `{c}`: expected .anim or a model file (.fbx, .glb …) with `#ClipName`"));
    }
    None
}

/// `"Assets/x.fbx#Run"` → (`Assets/x.fbx`, `Run`).
pub fn split_clip(c: &str) -> (&str, &str) {
    match c.split_once('#') {
        Some((p, n)) => (p.trim(), n.trim()),
        None => (c.trim(), ""),
    }
}

fn param_table(s: &AnimatorSpec) -> BTreeMap<String, ParamType> {
    s.parameters.iter().map(|p| (p.name.clone(), p.kind)).collect()
}

/// Validate a spec. Errors block the build; warnings (unreachable states, dead ends …) do not.
pub fn validate(s: &AnimatorSpec) -> Vec<Finding> {
    let mut out = vec![];
    let e = |l: Option<usize>, subj: &str, m: String| Finding::new(Severity::Error, l, subj, m);
    let w = |l: Option<usize>, subj: &str, m: String| Finding::new(Severity::Warning, l, subj, m);
    if !valid_name(&s.name) {
        out.push(e(None, "", format!("name `{}` must be 1–64 letters, digits, _ or - (it names Design/animation/<name>.toml)", s.name)));
    }
    if let Some(c) = &s.controller {
        if !c.starts_with("Assets/") || !c.ends_with(".controller") || c.contains("..") || c.contains('\\') {
            out.push(e(None, "", format!("controller `{c}` must be an Assets/….controller path")));
        }
    }
    if s.parameters.len() > MAX_PARAMETERS {
        out.push(e(None, "", format!("{} parameters (max {MAX_PARAMETERS})", s.parameters.len())));
    }
    let mut seen = BTreeSet::new();
    for p in &s.parameters {
        if !valid_ident(&p.name) {
            out.push(e(None, &p.name, "parameter names are 1–64 letters, digits, spaces, _ - .".into()));
        }
        if !seen.insert(p.name.clone()) {
            out.push(e(None, &p.name, "duplicate parameter".into()));
        }
        if let Some(d) = &p.default {
            let ok = match p.kind {
                ParamType::Float => d.as_float().is_some() || d.as_integer().is_some(),
                ParamType::Int => d.as_integer().is_some(),
                ParamType::Bool => d.as_bool().is_some(),
                ParamType::Trigger => false,
            };
            if !ok {
                out.push(e(None, &p.name, format!("default {d} does not fit a {} parameter", p.kind.name())));
            }
        }
    }
    if s.layers.is_empty() {
        out.push(e(None, "", "add at least one [[layer]] (the base layer)".into()));
    }
    if s.layers.len() > MAX_LAYERS {
        out.push(e(None, "", format!("{} layers (max {MAX_LAYERS})", s.layers.len())));
    }
    let params = param_table(s);
    let mut layer_names = BTreeSet::new();
    let mut used_params = BTreeSet::new();
    for (li, l) in s.layers.iter().enumerate() {
        let lo = Some(li);
        if !valid_ident(&l.name) {
            out.push(e(lo, "", format!("layer name `{}` is not valid", l.name)));
        }
        if !layer_names.insert(l.name.clone()) {
            out.push(e(lo, "", format!("duplicate layer `{}`", l.name)));
        }
        if let Some(wt) = l.weight {
            if !(0.0..=1.0).contains(&wt) {
                out.push(e(lo, "", format!("weight {wt} must be 0..1")));
            }
        }
        if li == 0 {
            if l.blending == Some(Blending::Additive) {
                out.push(w(lo, "", "the base layer cannot be additive in Unity (it is always override)".into()));
            }
            if l.mask.is_some() || !l.mask_parts.is_empty() {
                out.push(w(lo, "", "an avatar mask on the base layer limits every animation — usually a mistake".into()));
            }
        }
        if l.mask.is_some() && !l.mask_parts.is_empty() {
            out.push(e(lo, "", "use either mask (an asset) or mask_parts (a generated mask), not both".into()));
        }
        if let Some(m) = &l.mask {
            if !m.starts_with("Assets/") || !m.ends_with(".mask") {
                out.push(e(lo, "", format!("mask `{m}` must be an Assets/….mask asset")));
            }
        }
        for p in &l.mask_parts {
            if !BODY_PARTS.contains(&p.as_str()) {
                out.push(e(lo, "", format!("unknown body part `{p}` (one of {})", BODY_PARTS.join(", "))));
            }
        }
        if l.states.is_empty() {
            out.push(e(lo, "", "a layer needs at least one state".into()));
        }
        if l.states.len() > MAX_STATES {
            out.push(e(lo, "", format!("{} states (max {MAX_STATES})", l.states.len())));
        }
        let mut names = BTreeSet::new();
        for st in &l.states {
            let subj = st.name.as_str();
            if !valid_ident(&st.name) || matches!(st.name.as_str(), "Any" | "Entry" | "Exit") {
                out.push(e(lo, subj, "state names are letters, digits, spaces, _ - . (Any, Entry and Exit are reserved)".into()));
            }
            if !names.insert(st.name.clone()) {
                out.push(e(lo, subj, "duplicate state name in this layer".into()));
            }
            if !st.machine.is_empty() && (st.machine.split('/').any(|p| !valid_ident(p)) || st.machine.starts_with('/') || st.machine.ends_with('/')) {
                out.push(e(lo, subj, format!("machine `{}`: sub-state machine path like `Combat/Combo`", st.machine)));
            }
            if let Some(sp) = st.speed {
                if !(-10.0..=10.0).contains(&sp) {
                    out.push(e(lo, subj, format!("speed {sp} must be -10..10")));
                }
            }
            if let Some(p) = &st.speed_param {
                used_params.insert(p.clone());
                if params.get(p) != Some(&ParamType::Float) {
                    out.push(e(lo, subj, format!("speed_param `{p}` must be a float parameter")));
                }
            }
            match (&st.clip, &st.blend) {
                (Some(_), Some(_)) => out.push(e(lo, subj, "a state has either clip or blend, not both".into())),
                // an empty state is the usual "idle" of an override/additive layer
                (None, None) if li == 0 => out.push(w(lo, subj, "no clip or blend tree — the state plays nothing".into())),
                (None, None) => out.push(Finding::new(Severity::Info, lo, subj, "empty state (plays nothing — fine as an upper layer's idle)")),
                (Some(c), None) => {
                    if let Some(m) = check_clip(c) {
                        out.push(e(lo, subj, m));
                    }
                }
                (None, Some(b)) => validate_blend(b, &params, lo, subj, &mut out, &mut used_params),
            }
        }
        if let Some(d) = &l.default_state {
            if !names.contains(d) {
                out.push(e(lo, "", format!("default_state `{d}` is not a state of this layer")));
            }
        }
        if l.transitions.len() > MAX_TRANSITIONS {
            out.push(e(lo, "", format!("{} transitions (max {MAX_TRANSITIONS})", l.transitions.len())));
        }
        for t in &l.transitions {
            let subj = format!("{} → {}", t.from, t.to);
            if t.from == "Exit" {
                out.push(e(lo, &subj, "transitions cannot start at Exit".into()));
            } else if !matches!(t.from.as_str(), "Any" | "Entry") && !names.contains(&t.from) {
                out.push(e(lo, &subj, format!("from: unknown state `{}`", t.from)));
            }
            if t.to == "Exit" {
                if matches!(t.from.as_str(), "Any" | "Entry") {
                    out.push(e(lo, &subj, format!("{} cannot go straight to Exit", t.from)));
                }
            } else if matches!(t.to.as_str(), "Any" | "Entry") || !names.contains(&t.to) {
                out.push(e(lo, &subj, format!("to: unknown state `{}`", t.to)));
            }
            for c in &t.when {
                match parse_condition(c, &params) {
                    Ok(cp) => {
                        used_params.insert(cp.parameter);
                    }
                    Err(err) => out.push(e(lo, &subj, format!("{err:#}"))),
                }
            }
            if t.from == "Entry" && (t.exit_time.is_some() || t.duration.is_some()) {
                out.push(w(lo, &subj, "Entry transitions are instant — exit_time/duration are ignored".into()));
            }
            if t.from != "Entry" && t.when.is_empty() && t.exit_time.is_none() {
                out.push(e(lo, &subj, "needs a condition (when = [...]) or an exit_time, otherwise Unity never takes it".into()));
            }
            if t.from == "Any" && t.when.is_empty() {
                out.push(w(lo, &subj, "an Any State transition without conditions fires every frame".into()));
            }
            if let Some(x) = t.exit_time {
                if !(0.0..=100.0).contains(&x) {
                    out.push(e(lo, &subj, format!("exit_time {x} must be ≥ 0 (normalized time)")));
                }
            }
            if let Some(d) = t.duration {
                if !(0.0..=30.0).contains(&d) {
                    out.push(e(lo, &subj, format!("duration {d} must be 0..30")));
                }
            }
            if t.can_transition_to_self.is_some() && t.from != "Any" {
                out.push(w(lo, &subj, "can_transition_to_self only applies to Any State transitions".into()));
            }
        }
        // reachability from the default state, Entry and Any State
        if !l.states.is_empty() {
            let reach = reachable(l);
            for st in &l.states {
                if !reach.contains(&st.name) {
                    out.push(w(lo, &st.name, "unreachable — no transition leads here from the default state, Entry or Any State".into()));
                }
            }
        }
    }
    for p in &s.parameters {
        if !used_params.contains(&p.name) {
            out.push(Finding::new(Severity::Info, None, &p.name, "parameter is not used by any condition or blend tree".to_string()));
        }
    }
    if let Some(r) = &s.rig {
        out.extend(validate_rig(r).into_iter().map(|m| e(None, "rig", m)));
    }
    out
}

fn validate_blend(b: &BlendSpec, params: &BTreeMap<String, ParamType>, lo: Option<usize>, subj: &str, out: &mut Vec<Finding>, used: &mut BTreeSet<String>) {
    let e = |m: String| Finding::new(Severity::Error, lo, subj, m);
    let float_param = |p: &str, out: &mut Vec<Finding>, used: &mut BTreeSet<String>| {
        used.insert(p.to_owned());
        if params.get(p) != Some(&ParamType::Float) {
            out.push(e(format!("blend parameter `{p}` must be a float parameter")));
        }
    };
    if b.children.is_empty() {
        out.push(e("a blend tree needs children".into()));
    }
    if b.children.len() > MAX_BLEND_CHILDREN {
        out.push(e(format!("{} blend children (max {MAX_BLEND_CHILDREN})", b.children.len())));
    }
    for c in &b.children {
        if let Some(m) = check_clip(&c.clip) {
            out.push(e(m));
        }
        if let Some(sp) = c.speed {
            if !(-10.0..=10.0).contains(&sp) {
                out.push(e(format!("child speed {sp} must be -10..10")));
            }
        }
    }
    match b.kind {
        BlendType::OneD => {
            float_param(&b.param, out, used);
            if b.param_y.is_some() {
                out.push(Finding::new(Severity::Warning, lo, subj, "param_y is ignored by 1d blend trees".to_string()));
            }
            let th: Vec<Option<f64>> = b.children.iter().map(|c| c.threshold).collect();
            if th.iter().any(Option::is_none) {
                out.push(e("every 1d child needs a threshold".into()));
            } else {
                let v: Vec<f64> = th.into_iter().flatten().collect();
                if v.windows(2).any(|w| w[1] <= w[0]) {
                    out.push(e(format!("1d thresholds must be strictly increasing, got {}", v.iter().map(|x| fmt_num(*x)).collect::<Vec<_>>().join(", "))));
                }
            }
        }
        BlendType::Simple2d | BlendType::Freeform2d | BlendType::Cartesian2d => {
            float_param(&b.param, out, used);
            match &b.param_y {
                Some(py) => float_param(py, out, used),
                None => out.push(e("2d blend trees need param_y".into())),
            }
            let mut seen: Vec<[f64; 2]> = vec![];
            for c in &b.children {
                match c.position {
                    None => out.push(e(format!("2d child `{}` needs a position [x, y]", c.clip))),
                    Some(p) => {
                        if seen.iter().any(|q| (q[0] - p[0]).abs() < 1e-6 && (q[1] - p[1]).abs() < 1e-6) {
                            out.push(e(format!("two children at the same position [{}, {}]", fmt_num(p[0]), fmt_num(p[1]))));
                        }
                        seen.push(p);
                    }
                }
            }
            if b.kind == BlendType::Simple2d && seen.len() >= 2 {
                // simple directional: at most one motion per direction
                let mut dirs: Vec<f64> = vec![];
                for p in &seen {
                    if p[0].abs() < 1e-9 && p[1].abs() < 1e-9 {
                        continue;
                    }
                    let a = p[1].atan2(p[0]);
                    if dirs.iter().any(|d| (d - a).abs() < 1e-3) {
                        out.push(Finding::new(Severity::Warning, lo, subj, "2d-simple has two children in the same direction — use 2d-freeform for several speeds per direction".to_string()));
                        break;
                    }
                    dirs.push(a);
                }
            }
        }
        BlendType::Direct => {
            for c in &b.children {
                match &c.param {
                    Some(p) => float_param(p, out, used),
                    None => out.push(e(format!("direct child `{}` needs a param", c.clip))),
                }
            }
        }
    }
}

/// States reachable from the default state, Entry transitions and Any State transitions.
pub fn reachable(l: &LayerSpec) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut q = VecDeque::new();
    if let Some(d) = l.default_state.clone().or_else(|| l.states.first().map(|s| s.name.clone())) {
        q.push_back(d);
    }
    for t in &l.transitions {
        if t.from == "Entry" || t.from == "Any" {
            q.push_back(t.to.clone());
        }
    }
    while let Some(s) = q.pop_front() {
        if s == "Exit" || !seen.insert(s.clone()) {
            continue;
        }
        for t in l.transitions.iter().filter(|t| t.from == s) {
            q.push_back(t.to.clone());
        }
    }
    seen
}

// ------------------------------------------------------------------ rig

/// Unity `HumanBodyBones` names accepted after `@`.
pub const HUMAN_BONES: &[&str] = &[
    "Hips", "Spine", "Chest", "UpperChest", "Neck", "Head", "Jaw", "LeftEye", "RightEye", "LeftShoulder", "LeftUpperArm", "LeftLowerArm", "LeftHand", "RightShoulder", "RightUpperArm",
    "RightLowerArm", "RightHand", "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "LeftToes", "RightUpperLeg", "RightLowerLeg", "RightFoot", "RightToes",
];

const AXES: &[&str] = &["x", "-x", "y", "-y", "z", "-z"];

fn check_bone(what: &str, b: &str) -> Option<String> {
    if let Some(h) = b.strip_prefix('@') {
        if !HUMAN_BONES.contains(&h) {
            return Some(format!("{what}: `@{h}` is not a humanoid bone (one of {})", HUMAN_BONES.join(", ")));
        }
        return None;
    }
    if b.is_empty() || b.starts_with('/') || b.contains("..") || b.contains('\\') {
        return Some(format!("{what}: `{b}` must be a hierarchy path under the target (e.g. Armature/Hips/Tail1) or @HumanBone"));
    }
    None
}

pub fn validate_rig(r: &RigSpec) -> Vec<String> {
    let mut out = vec![];
    if r.target.trim().is_empty() {
        out.push("rig.target is required (hierarchy path of the character, or an Assets/….prefab)".into());
    }
    if let Some(w) = r.weight {
        if !(0.0..=1.0).contains(&w) {
            out.push(format!("rig.weight {w} must be 0..1"));
        }
    }
    if let Some(n) = &r.rig_name {
        if !valid_ident(n) {
            out.push(format!("rig_name `{n}` is not a valid object name"));
        }
    }
    for p in &r.presets {
        if !RIG_PRESETS.iter().any(|(k, _)| k == p) {
            out.push(format!("unknown rig preset `{p}` (one of {})", RIG_PRESETS.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")));
        }
    }
    let mut names = BTreeSet::new();
    for c in expand_rig(r) {
        if !valid_ident(c.name()) {
            out.push(format!("constraint name `{}` is not valid", c.name()));
        }
        if !names.insert(c.name().to_owned()) {
            out.push(format!("duplicate constraint `{}` (presets name theirs LeftFootIK, RightFootIK, LeftHandIK, RightHandIK, HeadAim, NeckAim)", c.name()));
        }
        let unit = |what: &str, v: f64, out: &mut Vec<String>| {
            if !(0.0..=1.0).contains(&v) {
                out.push(format!("{}: {what} {v} must be 0..1", c.name()));
            }
        };
        match &c {
            ConstraintSpec::TwoBoneIk { root, mid, tip, weight, hint, .. } => {
                for (w, b) in [("root", root), ("mid", mid), ("tip", tip)] {
                    out.extend(check_bone(&format!("{}.{w}", c.name()), b));
                }
                unit("weight", *weight, &mut out);
                if let Some(h) = hint {
                    if h != "forward" && h != "backward" {
                        out.push(format!("{}: hint must be forward or backward", c.name()));
                    }
                }
            }
            ConstraintSpec::MultiAim { constrained, aim_axis, up_axis, weight, min_limit, max_limit, distance, .. } => {
                out.extend(check_bone(&format!("{}.constrained", c.name()), constrained));
                for a in [aim_axis, up_axis] {
                    if !AXES.contains(&a.as_str()) {
                        out.push(format!("{}: axis `{a}` must be one of {}", c.name(), AXES.join(", ")));
                    }
                }
                if aim_axis.trim_start_matches('-') == up_axis.trim_start_matches('-') {
                    out.push(format!("{}: aim_axis and up_axis must differ", c.name()));
                }
                unit("weight", *weight, &mut out);
                if !(-180.0..=180.0).contains(min_limit) || !(-180.0..=180.0).contains(max_limit) || min_limit >= max_limit {
                    out.push(format!("{}: limits must satisfy -180 ≤ min < max ≤ 180", c.name()));
                }
                if !(0.05..=100.0).contains(distance) {
                    out.push(format!("{}: distance {distance} must be 0.05..100", c.name()));
                }
            }
            ConstraintSpec::Damped { bones, damp_position, damp_rotation, weight, .. } => {
                if bones.is_empty() {
                    out.push(format!("{}: list the bones to damp", c.name()));
                }
                for b in bones {
                    out.extend(check_bone(&format!("{}.bones", c.name()), b));
                }
                unit("damp_position", *damp_position, &mut out);
                unit("damp_rotation", *damp_rotation, &mut out);
                unit("weight", *weight, &mut out);
            }
        }
    }
    if r.presets.is_empty() && r.constraints.is_empty() {
        out.push("rig: add presets (feet_ik, hands_ik, look_at) or [[rig.constraint]] entries".into());
    }
    out
}

/// Presets expanded into explicit constraints (presets first, then the spec's own).
pub fn expand_rig(r: &RigSpec) -> Vec<ConstraintSpec> {
    let mut v = vec![];
    for p in &r.presets {
        match p.as_str() {
            "feet_ik" => {
                for side in ["Left", "Right"] {
                    v.push(ConstraintSpec::TwoBoneIk {
                        name: format!("{side}FootIK"),
                        root: format!("@{side}UpperLeg"),
                        mid: format!("@{side}LowerLeg"),
                        tip: format!("@{side}Foot"),
                        weight: 1.0,
                        hint: Some("forward".into()),
                    });
                }
            }
            "hands_ik" => {
                for side in ["Left", "Right"] {
                    v.push(ConstraintSpec::TwoBoneIk {
                        name: format!("{side}HandIK"),
                        root: format!("@{side}UpperArm"),
                        mid: format!("@{side}LowerArm"),
                        tip: format!("@{side}Hand"),
                        weight: 1.0,
                        hint: Some("backward".into()),
                    });
                }
            }
            "look_at" => {
                v.push(ConstraintSpec::MultiAim { name: "HeadAim".into(), constrained: "@Head".into(), aim_axis: "z".into(), up_axis: "y".into(), weight: 1.0, min_limit: -70.0, max_limit: 70.0, distance: 2.0 });
                v.push(ConstraintSpec::MultiAim { name: "NeckAim".into(), constrained: "@Neck".into(), aim_axis: "z".into(), up_axis: "y".into(), weight: 0.4, min_limit: -40.0, max_limit: 40.0, distance: 2.0 });
            }
            _ => {}
        }
    }
    v.extend(r.constraints.iter().cloned());
    v
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RigPlan {
    pub version: u32,
    pub target: String,
    pub rig_name: String,
    pub weight: f64,
    /// Expanded constraints (same JSON shape as the spec's `[[rig.constraint]]`).
    pub constraints: Vec<ConstraintSpec>,
}

pub fn rig_plan(r: &RigSpec) -> Result<RigPlan> {
    let problems = validate_rig(r);
    if !problems.is_empty() {
        bail!("rig spec has {} problem(s):\n- {}", problems.len(), problems.join("\n- "));
    }
    Ok(RigPlan { version: PLAN_VERSION, target: r.target.trim().to_owned(), rig_name: r.rig_name.clone().unwrap_or_else(|| "Rig".into()), weight: r.weight.unwrap_or(1.0), constraints: expand_rig(r) })
}

// ------------------------------------------------------------------ plan

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamPlan {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ParamType,
    pub default: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipRef {
    pub path: String,
    /// Sub-clip name inside a model ("" = the first / only clip).
    #[serde(default)]
    pub clip: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlendChildPlan {
    pub motion: ClipRef,
    #[serde(default)]
    pub threshold: f64,
    #[serde(default)]
    pub position: [f64; 2],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direct_param: String,
    #[serde(default = "one")]
    pub time_scale: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MotionPlan {
    None,
    Clip(ClipRef),
    #[serde(rename_all = "camelCase")]
    Blend {
        /// Unity `BlendTreeType` name (`Simple1D`, `SimpleDirectional2D`, …).
        blend_type: String,
        param: String,
        #[serde(default)]
        param_y: String,
        children: Vec<BlendChildPlan>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatePlan {
    pub name: String,
    #[serde(default)]
    pub machine: String,
    /// Position in the Animator window (computed from the transition graph).
    #[serde(default)]
    pub position: [f64; 2],
    #[serde(default = "one")]
    pub speed: f64,
    #[serde(default)]
    pub speed_param: String,
    #[serde(default)]
    pub tag: String,
    pub motion: MotionPlan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionPlan {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub conditions: Vec<ConditionPlan>,
    #[serde(default)]
    pub has_exit_time: bool,
    #[serde(default)]
    pub exit_time: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default = "yes")]
    pub fixed_duration: bool,
    #[serde(default)]
    pub can_transition_to_self: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskPlan {
    /// An existing mask asset, or where the generated one is written.
    pub path: String,
    /// Generated humanoid mask: the active body parts (empty with `path` = use the asset as is).
    #[serde(default)]
    pub parts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerPlan {
    pub name: String,
    pub weight: f64,
    /// `override` | `additive`.
    pub blending: String,
    #[serde(default)]
    pub mask: Option<MaskPlan>,
    #[serde(default)]
    pub ik_pass: bool,
    pub default_state: String,
    /// Sub-state machine paths (parents before children).
    #[serde(default)]
    pub machines: Vec<String>,
    pub states: Vec<StatePlan>,
    #[serde(default)]
    pub transitions: Vec<TransitionPlan>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimatorPlan {
    pub version: u32,
    pub name: String,
    pub controller_path: String,
    pub parameters: Vec<ParamPlan>,
    pub layers: Vec<LayerPlan>,
    /// Every clip asset path the plan references (for missing-clip reports and tests).
    #[serde(default)]
    pub clips: Vec<String>,
}

fn clip_ref(c: &str) -> ClipRef {
    let (p, n) = split_clip(c);
    ClipRef { path: p.into(), clip: n.into() }
}

fn param_default(p: &ParamSpec) -> Value {
    match (p.kind, &p.default) {
        (ParamType::Float, Some(v)) => json!(v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).unwrap_or(0.0)),
        (ParamType::Float, None) => json!(0.0),
        (ParamType::Int, Some(v)) => json!(v.as_integer().unwrap_or(0)),
        (ParamType::Int, None) => json!(0),
        (ParamType::Bool, Some(v)) => json!(v.as_bool().unwrap_or(false)),
        (ParamType::Bool, None) => json!(false),
        (ParamType::Trigger, _) => Value::Null,
    }
}

/// Sub-machine paths with all their parents, parents first.
fn machine_paths(l: &LayerSpec) -> Vec<String> {
    let mut set = BTreeSet::new();
    for s in &l.states {
        if s.machine.is_empty() {
            continue;
        }
        let parts: Vec<&str> = s.machine.split('/').collect();
        for i in 1..=parts.len() {
            set.insert(parts[..i].join("/"));
        }
    }
    let mut v: Vec<String> = set.into_iter().collect();
    v.sort_by_key(|p| (p.matches('/').count(), p.clone()));
    v
}

/// Build the plan the bridge executes. Fails on validation errors.
pub fn plan(s: &AnimatorSpec) -> Result<AnimatorPlan> {
    let findings = validate(s);
    let errs = errors(&findings);
    if !errs.is_empty() {
        bail!("animator spec `{}` has {} error(s):\n- {}", s.name, errs.len(), errs.join("\n- "));
    }
    let params = param_table(s);
    let controller = s.controller.clone().unwrap_or_else(|| default_controller(&s.name));
    let dir = controller.rsplit_once('/').map(|x| x.0.to_owned()).unwrap_or_else(|| ASSETS_ROOT.into());
    let mut clips = BTreeSet::new();
    let mut layers = vec![];
    for (li, l) in s.layers.iter().enumerate() {
        let g = layer_graph(s, li, &[]);
        let pos = layout(&g);
        let mut states = vec![];
        for st in &l.states {
            let p = pos.get(&state_node(&st.name)).map(|p| [250.0 + p.layer as f64 * 260.0, p.row as f64 * 70.0]).unwrap_or([250.0, 0.0]);
            let motion = match (&st.clip, &st.blend) {
                (Some(c), _) => {
                    let r = clip_ref(c);
                    clips.insert(r.path.clone());
                    MotionPlan::Clip(r)
                }
                (None, Some(b)) => MotionPlan::Blend {
                    blend_type: b.kind.unity().into(),
                    param: b.param.clone(),
                    param_y: if b.kind.is_2d() { b.param_y.clone().unwrap_or_default() } else { String::new() },
                    children: b
                        .children
                        .iter()
                        .map(|c| {
                            let r = clip_ref(&c.clip);
                            clips.insert(r.path.clone());
                            BlendChildPlan {
                                motion: r,
                                threshold: if b.kind == BlendType::OneD { c.threshold.unwrap_or(0.0) } else { 0.0 },
                                position: if b.kind.is_2d() { c.position.unwrap_or([0.0, 0.0]) } else { [0.0, 0.0] },
                                direct_param: if b.kind == BlendType::Direct { c.param.clone().unwrap_or_default() } else { String::new() },
                                time_scale: c.speed.unwrap_or(1.0),
                            }
                        })
                        .collect(),
                },
                (None, None) => MotionPlan::None,
            };
            states.push(StatePlan {
                name: st.name.clone(),
                machine: st.machine.clone(),
                position: p,
                speed: st.speed.unwrap_or(1.0),
                speed_param: st.speed_param.clone().unwrap_or_default(),
                tag: st.tag.clone(),
                motion,
            });
        }
        let transitions = l
            .transitions
            .iter()
            .map(|t| {
                let entry = t.from == "Entry";
                TransitionPlan {
                    from: t.from.clone(),
                    to: t.to.clone(),
                    conditions: t.when.iter().map(|c| parse_condition(c, &params)).collect::<Result<Vec<_>>>().expect("validated"),
                    has_exit_time: !entry && t.exit_time.is_some(),
                    exit_time: if entry { 0.0 } else { t.exit_time.unwrap_or(0.0) },
                    duration: if entry { 0.0 } else { t.duration.unwrap_or(0.1) },
                    fixed_duration: t.fixed_duration.unwrap_or(true),
                    can_transition_to_self: t.from == "Any" && t.can_transition_to_self.unwrap_or(false),
                }
            })
            .collect();
        let mask = if let Some(m) = &l.mask {
            Some(MaskPlan { path: m.clone(), parts: vec![] })
        } else if !l.mask_parts.is_empty() {
            let mut parts = l.mask_parts.clone();
            parts.sort_by_key(|p| BODY_PARTS.iter().position(|b| b == p).unwrap_or(usize::MAX));
            parts.dedup();
            Some(MaskPlan { path: format!("{dir}/{}_{}.mask", s.name, l.name.replace([' ', '.'], "_")), parts })
        } else {
            None
        };
        layers.push(LayerPlan {
            name: l.name.clone(),
            weight: if li == 0 { 1.0 } else { l.weight.unwrap_or(1.0) },
            blending: if li > 0 && l.blending == Some(Blending::Additive) { "additive" } else { "override" }.into(),
            mask,
            ik_pass: l.ik_pass.unwrap_or(false),
            default_state: l.default_state.clone().unwrap_or_else(|| l.states[0].name.clone()),
            machines: machine_paths(l),
            states,
            transitions,
        });
    }
    Ok(AnimatorPlan {
        version: PLAN_VERSION,
        name: s.name.clone(),
        controller_path: controller,
        parameters: s.parameters.iter().map(|p| ParamPlan { name: p.name.clone(), kind: p.kind, default: param_default(p) }).collect(),
        layers,
        clips: clips.into_iter().collect(),
    })
}

fn clip_text(c: &ClipRef) -> String {
    if c.clip.is_empty() {
        c.path.clone()
    } else {
        format!("{}#{}", c.path, c.clip)
    }
}

fn toml_default(p: &ParamPlan) -> Option<toml::Value> {
    match p.kind {
        ParamType::Float => p.default.as_f64().filter(|v| *v != 0.0).map(toml::Value::Float),
        ParamType::Int => p.default.as_i64().filter(|v| *v != 0).map(toml::Value::Integer),
        ParamType::Bool => p.default.as_bool().filter(|b| *b).map(toml::Value::Boolean),
        ParamType::Trigger => None,
    }
}

/// Turn a plan (or `animator_inspect`'s export of an existing controller) back into a spec.
/// State positions are dropped (they are recomputed from the transitions).
pub fn spec_from_plan(p: &AnimatorPlan) -> AnimatorSpec {
    let layers = p
        .layers
        .iter()
        .enumerate()
        .map(|(li, l)| LayerSpec {
            name: l.name.clone(),
            weight: (li > 0 && l.weight != 1.0).then_some(l.weight),
            blending: (l.blending == "additive").then_some(Blending::Additive),
            mask: l.mask.as_ref().filter(|m| m.parts.is_empty()).map(|m| m.path.clone()),
            mask_parts: l.mask.as_ref().map(|m| m.parts.clone()).unwrap_or_default(),
            ik_pass: l.ik_pass.then_some(true),
            default_state: Some(l.default_state.clone()).filter(|d| !d.is_empty() && l.states.first().map(|s| &s.name) != Some(d)),
            states: l
                .states
                .iter()
                .map(|s| {
                    let (clip, blend) = match &s.motion {
                        MotionPlan::None => (None, None),
                        MotionPlan::Clip(c) => (Some(clip_text(c)), None),
                        MotionPlan::Blend { blend_type, param, param_y, children } => {
                            let kind = BlendType::from_unity(blend_type).unwrap_or_default();
                            (
                                None,
                                Some(BlendSpec {
                                    kind,
                                    param: param.clone(),
                                    param_y: kind.is_2d().then(|| param_y.clone()),
                                    children: children
                                        .iter()
                                        .map(|c| BlendChildSpec {
                                            clip: clip_text(&c.motion),
                                            threshold: (kind == BlendType::OneD).then_some(c.threshold),
                                            position: kind.is_2d().then_some(c.position),
                                            param: (kind == BlendType::Direct).then(|| c.direct_param.clone()),
                                            speed: (c.time_scale != 1.0).then_some(c.time_scale),
                                        })
                                        .collect(),
                                }),
                            )
                        }
                    };
                    StateSpec {
                        name: s.name.clone(),
                        machine: s.machine.clone(),
                        clip,
                        blend,
                        speed: (s.speed != 1.0).then_some(s.speed),
                        speed_param: Some(s.speed_param.clone()).filter(|x| !x.is_empty()),
                        tag: s.tag.clone(),
                    }
                })
                .collect(),
            transitions: l
                .transitions
                .iter()
                .map(|t| {
                    let entry = t.from == "Entry";
                    TransitionSpec {
                        from: t.from.clone(),
                        to: t.to.clone(),
                        when: t.conditions.iter().map(condition_text).collect(),
                        exit_time: (!entry && t.has_exit_time).then_some(t.exit_time),
                        duration: (!entry && (t.duration - 0.1).abs() > 1e-9).then_some(t.duration),
                        fixed_duration: (!entry && !t.fixed_duration).then_some(false),
                        can_transition_to_self: (t.from == "Any" && t.can_transition_to_self).then_some(true),
                    }
                })
                .collect(),
        })
        .collect();
    let controller = (p.controller_path != default_controller(&p.name)).then(|| p.controller_path.clone());
    AnimatorSpec {
        name: p.name.clone(),
        controller,
        description: String::new(),
        parameters: p.parameters.iter().map(|x| ParamSpec { name: x.name.clone(), kind: x.kind, default: toml_default(x) }).collect(),
        layers,
        rig: None,
    }
}

// ------------------------------------------------------------------ graph

pub const ENTRY: &str = "@entry";
pub const ANY: &str = "@any";
pub const EXIT: &str = "@exit";

pub fn state_node(name: &str) -> String {
    format!("s:{name}")
}

fn node_for(name: &str) -> String {
    match name {
        "Entry" => ENTRY.into(),
        "Any" => ANY.into(),
        "Exit" => EXIT.into(),
        other => state_node(other),
    }
}

/// The state graph of one layer: Entry → default state, Any State, states (blend trees and
/// sub-machine members labelled), Exit; transitions labelled with their conditions
/// (exit-time-only transitions are weak edges). Node severity comes from `findings`.
pub fn layer_graph(s: &AnimatorSpec, layer: usize, findings: &[Finding]) -> Graph {
    let mut g = Graph::default();
    let Some(l) = s.layers.get(layer) else { return g };
    g.add_node(ENTRY, "Entry", "entry");
    if l.transitions.iter().any(|t| t.from == "Any") {
        g.add_node(ANY, "Any State", "any");
    }
    for st in &l.states {
        let label = if st.machine.is_empty() { st.name.clone() } else { format!("{}/{}", st.machine, st.name) };
        let kind = match (&st.clip, &st.blend) {
            (_, Some(b)) => format!("blend {}", b.kind.name()),
            (Some(_), _) => "state".into(),
            _ => "empty".into(),
        };
        g.add_node(state_node(&st.name), label, &kind);
    }
    if l.transitions.iter().any(|t| t.to == "Exit") {
        g.add_node(EXIT, "Exit", "exit");
    }
    if let Some(d) = l.default_state.clone().or_else(|| l.states.first().map(|s| s.name.clone())) {
        g.edges.push(crate::narrative::graph::Edge { from: ENTRY.into(), to: state_node(&d), label: "default".into(), weak: false });
    }
    for t in &l.transitions {
        let label = if t.when.is_empty() { t.exit_time.map(|x| format!("exit {}", fmt_num(x))).unwrap_or_default() } else { t.when.join(" && ") };
        g.edges.push(crate::narrative::graph::Edge { from: node_for(&t.from), to: node_for(&t.to), label, weak: t.when.is_empty() });
    }
    for f in findings.iter().filter(|f| f.layer == Some(layer)) {
        let id = state_node(&f.subject);
        if let Some(n) = g.nodes.iter_mut().find(|n| n.id == id) {
            let worse = match (n.severity, f.severity) {
                (None, x) => Some(x),
                (Some(Severity::Error), _) => Some(Severity::Error),
                (_, Severity::Error) => Some(Severity::Error),
                (Some(Severity::Warning), _) | (_, Severity::Warning) => Some(Severity::Warning),
                (Some(x), _) => Some(x),
            };
            n.severity = worse;
        }
    }
    g
}

// ------------------------------------------------------------------ files

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecEntry {
    pub name: String,
    pub path: String,
    pub spec: Option<AnimatorSpec>,
    /// Parse errors and validation findings as text (errors first).
    pub problems: Vec<String>,
    pub errors: usize,
    pub warnings: usize,
}

pub fn spec_rel(name: &str) -> String {
    format!("{SPECS_DIR}/{name}.toml")
}

pub fn list(root: &Path) -> Vec<SpecEntry> {
    let Ok(rd) = std::fs::read_dir(root.join(SPECS_DIR)) else { return vec![] };
    let mut v: Vec<SpecEntry> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().into_owned()))
        .map(|stem| load_entry(root, &stem))
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn load_entry(root: &Path, stem: &str) -> SpecEntry {
    let rel = spec_rel(stem);
    match std::fs::read_to_string(root.join(&rel)).map_err(anyhow::Error::from).and_then(|t| parse(&t)) {
        Ok(spec) => {
            let mut f = validate(&spec);
            if spec.name != stem {
                f.push(Finding::new(Severity::Warning, None, "", format!("name `{}` differs from the file name `{stem}`", spec.name)));
            }
            f.sort_by_key(|x| x.severity);
            SpecEntry {
                name: stem.into(),
                path: rel,
                errors: f.iter().filter(|x| x.severity == Severity::Error).count(),
                warnings: f.iter().filter(|x| x.severity == Severity::Warning).count(),
                problems: f.iter().filter(|x| x.severity != Severity::Info).map(Finding::text).collect(),
                spec: Some(spec),
            }
        }
        Err(e) => SpecEntry { name: stem.into(), path: rel, spec: None, problems: vec![format!("{e:#}")], errors: 1, warnings: 0 },
    }
}

pub fn find(root: &Path, name: &str) -> Result<SpecEntry> {
    if !valid_name(name) {
        bail!("`{name}` is not a valid spec name");
    }
    if !root.join(spec_rel(name)).is_file() {
        bail!("no {} — list them with animator_spec {{action: list}}", spec_rel(name));
    }
    Ok(load_entry(root, name))
}

/// Write a spec (validated, errors refuse) to `Design/animation/<name>.toml`.
pub fn save(root: &Path, s: &AnimatorSpec) -> Result<String> {
    let errs = errors(&validate(s));
    if !errs.is_empty() {
        bail!("not saved — {} error(s):\n- {}", errs.len(), errs.join("\n- "));
    }
    let rel = spec_rel(&s.name);
    let path = root.join(&rel);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&path, to_toml(s)?)?;
    Ok(rel)
}

/// Asset paths a build writes (controller + generated masks), for the post-turn sweep.
pub fn written_paths(p: &AnimatorPlan) -> Vec<String> {
    let mut v = vec![p.controller_path.clone()];
    for l in &p.layers {
        if let Some(m) = l.mask.as_ref().filter(|m| !m.parts.is_empty()) {
            v.push(m.path.clone());
        }
    }
    v
}

/// A starter spec for a humanoid locomotion set.
pub fn template(name: &str) -> AnimatorSpec {
    let txt = TEMPLATE.replace("NAME", name);
    parse(&txt).expect("template parses")
}

pub const TEMPLATE: &str = r#"# Animator spec — conditions: "Speed > 0.1", "Grounded", "!Grounded", "Combo == 2", "Jump" (trigger)
name = "NAME"
description = "Locomotion, jump and an upper-body attack layer"

[[parameter]]
name = "Speed"
type = "float"

[[parameter]]
name = "Grounded"
type = "bool"
default = true

[[parameter]]
name = "Jump"
type = "trigger"

[[parameter]]
name = "Attack"
type = "trigger"

[[layer]]
name = "Base Layer"
default_state = "Locomotion"

[[layer.state]]
name = "Locomotion"
[layer.state.blend]
type = "1d"
param = "Speed"
children = [
  { clip = "Assets/_Project/Animation/NAME/Idle.anim", threshold = 0.0 },
  { clip = "Assets/_Project/Animation/NAME/Walk.anim", threshold = 2.0 },
  { clip = "Assets/_Project/Animation/NAME/Run.anim", threshold = 6.0 },
]

[[layer.state]]
name = "Jump"
clip = "Assets/_Project/Animation/NAME/Jump.anim"

[[layer.state]]
name = "Fall"
clip = "Assets/_Project/Animation/NAME/Fall.anim"

[[layer.state]]
name = "Land"
clip = "Assets/_Project/Animation/NAME/Land.anim"

[[layer.transition]]
from = "Locomotion"
to = "Jump"
when = ["Jump"]
duration = 0.05

[[layer.transition]]
from = "Jump"
to = "Fall"
exit_time = 0.9

[[layer.transition]]
from = "Fall"
to = "Land"
when = ["Grounded"]
duration = 0.05

[[layer.transition]]
from = "Land"
to = "Locomotion"
exit_time = 0.7
duration = 0.15

[[layer]]
name = "Upper Body"
weight = 1.0
mask_parts = ["Body", "Head", "LeftArm", "RightArm", "LeftFingers", "RightFingers"]
default_state = "Empty"

[[layer.state]]
name = "Empty"

[[layer.state]]
name = "Attack"
clip = "Assets/_Project/Animation/NAME/Attack.anim"

[[layer.transition]]
from = "Empty"
to = "Attack"
when = ["Attack"]
duration = 0.05

[[layer.transition]]
from = "Attack"
to = "Empty"
exit_time = 0.9
duration = 0.2

[rig]
target = "NAME"
presets = ["feet_ik", "look_at"]
"#;

// ------------------------------------------------------------------ studio

fn bridge_for(s: &Studio) -> UnityBridge {
    let cfg = s.config();
    let mut b = UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

fn studio_opts() -> CallOptions {
    CallOptions { timeout: Duration::from_secs(180), role: "studio".into(), allow_batch: false }
}

impl Studio {
    pub fn animator_specs(&self) -> Vec<SpecEntry> {
        list(&self.paths.root)
    }

    /// Build (or update in place, keeping its GUID) the spec's Animator Controller in your
    /// project's open Editor.
    pub async fn animator_build(&self, name: &str) -> Result<Value> {
        let e = find(&self.paths.root, name)?;
        let spec = e.spec.with_context(|| e.problems.join("; "))?;
        let plan = plan(&spec)?;
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — the controller is built in the Editor");
        }
        let r = bridge.call("animator_build", json!({ "plan": plan }), &studio_opts()).await?.into_result()?;
        let missing = r["missingClips"].as_array().map(|a| a.len()).unwrap_or(0);
        self.log(
            if missing > 0 { Level::Warn } else { Level::Info },
            "animator",
            format!("built {} — {} layer(s), {} state(s){}", plan.controller_path, plan.layers.len(), plan.layers.iter().map(|l| l.states.len()).sum::<usize>(), if missing > 0 { format!(", {missing} missing clip(s)") } else { String::new() }),
        );
        Ok(r)
    }

    /// Export an existing controller as a spec (not saved).
    pub async fn animator_inspect(&self, controller_path: &str, name: &str) -> Result<AnimatorSpec> {
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — controllers are read in the Editor");
        }
        let r = bridge.call("animator_inspect", json!({ "path": controller_path, "name": name }), &studio_opts()).await?.into_result()?;
        let p: AnimatorPlan = serde_json::from_value(r["plan"].clone()).context("animator_inspect returned an unexpected plan")?;
        Ok(spec_from_plan(&p))
    }

    /// Add the spec's `[rig]` (Animation Rigging) to its target.
    pub async fn animator_rig(&self, name: &str) -> Result<Value> {
        let e = find(&self.paths.root, name)?;
        let spec = e.spec.with_context(|| e.problems.join("; "))?;
        let rig = spec.rig.context("this spec has no [rig] table")?;
        let p = rig_plan(&rig)?;
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — the rig is added in the Editor");
        }
        let r = bridge.call("rig_setup", json!({ "plan": p }), &studio_opts()).await?.into_result()?;
        self.log(Level::Info, "animator", format!("rig on {}: {} constraint(s)", p.target, p.constraints.len()));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> AnimatorSpec {
        template("Hero")
    }

    #[test]
    fn template_is_clean_and_plans() {
        let s = spec();
        let f = validate(&s);
        assert!(errors(&f).is_empty(), "{f:?}");
        assert!(!f.iter().any(|x| x.severity == Severity::Warning), "{f:?}");
        let p = plan(&s).unwrap();
        assert_eq!(p.controller_path, "Assets/_Project/Animation/Hero/Hero.controller");
        assert_eq!(p.layers.len(), 2);
        assert_eq!(p.layers[0].default_state, "Locomotion");
        let upper = &p.layers[1];
        assert_eq!(upper.mask.as_ref().unwrap().path, "Assets/_Project/Animation/Hero/Hero_Upper_Body.mask");
        assert_eq!(upper.mask.as_ref().unwrap().parts, vec!["Body", "Head", "LeftArm", "RightArm", "LeftFingers", "RightFingers"]);
        let jump = p.layers[0].transitions.iter().find(|t| t.to == "Jump").unwrap();
        assert_eq!(jump.conditions, vec![ConditionPlan { parameter: "Jump".into(), mode: "if".into(), threshold: 0.0 }]);
        assert!(!jump.has_exit_time && jump.fixed_duration);
        let fall = p.layers[0].transitions.iter().find(|t| t.from == "Jump").unwrap();
        assert!(fall.has_exit_time && (fall.exit_time - 0.9).abs() < 1e-9 && (fall.duration - 0.1).abs() < 1e-9);
        match &p.layers[0].states[0].motion {
            MotionPlan::Blend { blend_type, children, .. } => {
                assert_eq!(blend_type, "Simple1D");
                assert_eq!(children.iter().map(|c| c.threshold).collect::<Vec<_>>(), vec![0.0, 2.0, 6.0]);
            }
            m => panic!("{m:?}"),
        }
        assert!(p.clips.contains(&"Assets/_Project/Animation/Hero/Run.anim".to_string()));
        assert_eq!(written_paths(&p).len(), 2);
    }

    #[test]
    fn conditions_parse_by_parameter_type() {
        let params: BTreeMap<String, ParamType> =
            [("Speed", ParamType::Float), ("Combo", ParamType::Int), ("Grounded", ParamType::Bool), ("Jump", ParamType::Trigger)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let c = |t: &str| parse_condition(t, &params);
        assert_eq!(c("Speed > 0.1").unwrap(), ConditionPlan { parameter: "Speed".into(), mode: "greater".into(), threshold: 0.1 });
        assert_eq!(c(" Speed<2 ").unwrap().mode, "less");
        assert_eq!(c("Combo == 2").unwrap().mode, "equals");
        assert_eq!(c("Combo != 2").unwrap().mode, "notEqual");
        assert_eq!(c("Grounded").unwrap().mode, "if");
        assert_eq!(c("!Grounded").unwrap().mode, "ifNot");
        assert_eq!(c("Jump").unwrap().mode, "if");
        for bad in ["Speed == 1", "Speed", "Combo == 1.5", "Grounded > 1", "!Jump", "Nope > 1", "Speed >= 1", "Speed > x", ""] {
            assert!(c(bad).is_err(), "{bad}");
        }
        for t in ["Speed > 0.1", "Speed < 2", "Combo == 2", "Combo != 3", "Grounded", "!Grounded", "Jump"] {
            assert_eq!(condition_text(&c(t).unwrap()).replace(' ', ""), t.replace(' ', ""), "{t}");
        }
    }

    #[test]
    fn validation_catches_unreachable_unknown_params_and_bad_thresholds() {
        let mut s = spec();
        // unknown parameter in a condition
        s.layers[0].transitions[0].when = vec!["Velocity > 1".into()];
        // thresholds not increasing
        if let Some(b) = s.layers[0].states[0].blend.as_mut() {
            b.children[2].threshold = Some(1.0);
        }
        // unreachable state
        s.layers[0].states.push(StateSpec { name: "Orphan".into(), clip: Some("Assets/x/Orphan.anim".into()), ..Default::default() });
        // no condition and no exit time
        s.layers[0].transitions.push(TransitionSpec { from: "Land".into(), to: "Fall".into(), ..Default::default() });
        // unknown target
        s.layers[0].transitions.push(TransitionSpec { from: "Locomotion".into(), to: "Swim".into(), when: vec!["Grounded".into()], ..Default::default() });
        let f = validate(&s);
        let txt: Vec<String> = f.iter().map(Finding::text).collect();
        let has = |sev: Severity, needle: &str| f.iter().any(|x| x.severity == sev && x.text().contains(needle));
        assert!(has(Severity::Error, "unknown parameter `Velocity`"), "{txt:#?}");
        assert!(has(Severity::Error, "strictly increasing"), "{txt:#?}");
        assert!(has(Severity::Warning, "Orphan: unreachable"), "{txt:#?}");
        assert!(has(Severity::Error, "needs a condition"), "{txt:#?}");
        assert!(has(Severity::Error, "to: unknown state `Swim`"), "{txt:#?}");
        assert!(plan(&s).is_err());
        // 2d trees need param_y and distinct positions
        let mut t = spec();
        t.parameters.push(ParamSpec { name: "Dir".into(), kind: ParamType::Float, default: None });
        t.layers[0].states[0].blend = Some(BlendSpec {
            kind: BlendType::Freeform2d,
            param: "Speed".into(),
            param_y: None,
            children: vec![
                BlendChildSpec { clip: "Assets/a.fbx#Fwd".into(), position: Some([0.0, 1.0]), ..Default::default() },
                BlendChildSpec { clip: "Assets/a.fbx#Back".into(), position: Some([0.0, 1.0]), ..Default::default() },
            ],
        });
        let f = validate(&t);
        assert!(f.iter().any(|x| x.message.contains("need param_y")), "{f:?}");
        assert!(f.iter().any(|x| x.message.contains("same position")), "{f:?}");
        // bad clip path and bool used as a blend param
        let mut u = spec();
        u.layers[0].states[1].clip = Some("Jump.anim".into());
        u.layers[0].states[0].blend.as_mut().unwrap().param = "Grounded".into();
        let f = validate(&u);
        assert!(f.iter().any(|x| x.message.contains("must be an Assets/")), "{f:?}");
        assert!(f.iter().any(|x| x.message.contains("must be a float parameter")), "{f:?}");
    }

    #[test]
    fn spec_plan_spec_round_trip() {
        let s = spec();
        let p = plan(&s).unwrap();
        let back = spec_from_plan(&p);
        let p2 = plan(&back).unwrap();
        assert_eq!(p, p2, "plan(spec_from_plan(plan(s))) == plan(s)");
        // TOML survives too
        let text = to_toml(&back).unwrap();
        assert_eq!(plan(&parse(&text).unwrap()).unwrap(), p);
        // a plan in the bridge's JSON shape (what animator_inspect returns) deserializes
        let j = serde_json::to_value(&p).unwrap();
        assert_eq!(j["layers"][0]["states"][0]["motion"]["kind"], "blend");
        assert_eq!(j["layers"][0]["transitions"][0]["conditions"][0]["mode"], "if");
        let from_json: AnimatorPlan = serde_json::from_value(j).unwrap();
        assert_eq!(from_json, p);
        // sub-machines and 2d trees round-trip
        let mut s2 = spec();
        s2.parameters.push(ParamSpec { name: "Dir".into(), kind: ParamType::Float, default: Some(toml::Value::Float(0.5)) });
        s2.layers[0].states[1].machine = "Air/Up".into();
        s2.layers[0].states[2].machine = "Air".into();
        s2.layers[0].states[0].blend = Some(BlendSpec {
            kind: BlendType::Freeform2d,
            param: "Speed".into(),
            param_y: Some("Dir".into()),
            children: vec![
                BlendChildSpec { clip: "Assets/a.fbx#Idle".into(), position: Some([0.0, 0.0]), ..Default::default() },
                BlendChildSpec { clip: "Assets/a.fbx#Fwd".into(), position: Some([0.0, 1.0]), speed: Some(1.2), ..Default::default() },
            ],
        });
        let p3 = plan(&s2).unwrap();
        assert_eq!(p3.layers[0].machines, vec!["Air", "Air/Up"]);
        assert_eq!(plan(&spec_from_plan(&p3)).unwrap(), p3);
        assert_eq!(p3.parameters.iter().find(|x| x.name == "Dir").unwrap().default, json!(0.5));
    }

    #[test]
    fn graph_layout_puts_entry_first_and_colours_findings() {
        let mut s = spec();
        s.layers[0].states.push(StateSpec { name: "Orphan".into(), clip: Some("Assets/x/Orphan.anim".into()), ..Default::default() });
        s.layers[0].transitions.push(TransitionSpec { from: "Any".into(), to: "Fall".into(), when: vec!["!Grounded".into()], ..Default::default() });
        let f = validate(&s);
        let g = layer_graph(&s, 0, &f);
        assert!(g.nodes.iter().any(|n| n.id == ANY));
        assert!(!g.nodes.iter().any(|n| n.id == EXIT));
        let orphan = g.nodes.iter().find(|n| n.id == state_node("Orphan")).unwrap();
        assert_eq!(orphan.severity, Some(Severity::Warning));
        assert_eq!(g.nodes.iter().find(|n| n.id == state_node("Locomotion")).unwrap().kind, "blend 1d");
        let pos = layout(&g);
        assert_eq!(pos[ENTRY].layer, 0);
        assert!(pos[&state_node("Locomotion")].layer >= 1);
        assert!(pos[&state_node("Jump")].layer > pos[&state_node("Locomotion")].layer);
        let e = g.edges.iter().find(|e| e.from == state_node("Jump") && e.to == state_node("Fall")).unwrap();
        assert!(e.weak && e.label == "exit 0.9");
        // positions in the plan follow the layout (deterministic)
        let p1 = plan(&spec()).unwrap();
        let p2 = plan(&spec()).unwrap();
        assert_eq!(p1.layers[0].states.iter().map(|s| s.position).collect::<Vec<_>>(), p2.layers[0].states.iter().map(|s| s.position).collect::<Vec<_>>());
        assert!(p1.layers[0].states[0].position[0] < p1.layers[0].states[1].position[0]);
    }

    #[test]
    fn rig_presets_expand_and_validate() {
        let s = spec();
        let p = rig_plan(s.rig.as_ref().unwrap()).unwrap();
        assert_eq!(p.rig_name, "Rig");
        let names: Vec<&str> = p.constraints.iter().map(|c| c.name()).collect();
        assert_eq!(names, vec!["LeftFootIK", "RightFootIK", "HeadAim", "NeckAim"]);
        match &p.constraints[0] {
            ConstraintSpec::TwoBoneIk { root, tip, hint, .. } => {
                assert_eq!(root, "@LeftUpperLeg");
                assert_eq!(tip, "@LeftFoot");
                assert_eq!(hint.as_deref(), Some("forward"));
            }
            c => panic!("{c:?}"),
        }
        let j = serde_json::to_value(&p).unwrap();
        assert_eq!(j["constraints"][0]["type"], "two_bone_ik");
        assert_eq!(j["constraints"][2]["aim_axis"], "z");
        // explicit constraints from TOML
        let r: RigSpec = toml::from_str("target = \"Fox\"\n[[constraint]]\ntype = \"damped\"\nname = \"Tail\"\nbones = [\"Armature/Hips/Tail1\", \"Armature/Hips/Tail1/Tail2\"]\ndamp_rotation = 0.7\n").unwrap();
        let rp = rig_plan(&r).unwrap();
        assert!(matches!(&rp.constraints[0], ConstraintSpec::Damped { damp_rotation, damp_position, .. } if (*damp_rotation - 0.7).abs() < 1e-9 && (*damp_position - 0.5).abs() < 1e-9));
        // problems
        let bad: RigSpec = toml::from_str("target = \"\"\npresets = [\"feet_ik\", \"tail\"]\n[[constraint]]\ntype = \"multi_aim\"\nname = \"LeftFootIK\"\nconstrained = \"@Tail\"\naim_axis = \"y\"\nup_axis = \"-y\"\n").unwrap();
        let v = validate_rig(&bad);
        for needle in ["target is required", "unknown rig preset `tail`", "duplicate constraint `LeftFootIK`", "not a humanoid bone", "must differ"] {
            assert!(v.iter().any(|m| m.contains(needle)), "{needle}: {v:?}");
        }
        assert!(toml::from_str::<RigSpec>("target = \"x\"\n[[constraint]]\ntype = \"spline\"\nname = \"a\"\n").is_err());
    }

    #[test]
    fn files_list_save_and_find() {
        let t = tempfile::tempdir().unwrap();
        assert!(list(t.path()).is_empty());
        let s = spec();
        let rel = save(t.path(), &s).unwrap();
        assert_eq!(rel, "Design/animation/Hero.toml");
        let l = list(t.path());
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].errors, 0);
        assert_eq!(find(t.path(), "Hero").unwrap().spec.unwrap(), s);
        assert!(find(t.path(), "../x").is_err());
        let mut bad = s.clone();
        bad.layers[0].default_state = Some("Nope".into());
        assert!(save(t.path(), &bad).is_err());
        std::fs::write(t.path().join("Design/animation/Broken.toml"), "name = \"Broken\"\n[[layer]]\nname = \"Base\"\nstatez = 1\n").unwrap();
        let l = list(t.path());
        let broken = l.iter().find(|e| e.name == "Broken").unwrap();
        assert!(broken.spec.is_none() && broken.errors == 1, "{broken:?}");
    }
}
