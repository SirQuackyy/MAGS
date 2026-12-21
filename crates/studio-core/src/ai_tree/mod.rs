//! Enemy AI behaviour trees for the `ai-behaviour` starter kit (Game.Starter.AI).
//!
//! Trees are authored in `Design/ai/<enemy>.toml` (or `.json`) and turned into a
//! `BehaviourTreeAsset` ScriptableObject by the bridge's `ai_tree_build`. Two source shapes:
//!
//! * **flat** (TOML-friendly): `[[node]]` tables with `id`, `type`, `children = [ids]`, optional
//!   `root = "<id>"` (default: the first node);
//! * **nested** (JSON-friendly): `root = { type = "selector", children = [ { … }, … ] }` — ids are
//!   generated when missing.
//!
//! Node types: composites `selector` (reactive by default: re-checks higher-priority children
//! every tick and aborts a running lower one), `sequence` (resumes at its running child after
//! re-checking the conditions before it),
//! `parallel` (`policy = "all" | "one"`), `utility` (children scored by `considerations`);
//! decorators `inverter`, `succeeder`, `repeater` (`count`, `until = "success" | "failure"`),
//! `cooldown` (`seconds`); leaves `condition` / `action` with a built-in `name` (see
//! [`catalog`]) and `args`. Tick semantics are mirrored in [`sim`] and documented in
//! `docs/enemy-ai.md`; [`validate`] reports unknown leaves, missing/mistyped blackboard keys,
//! unreachable children and branches that can never finish.

pub mod bridge;
pub mod catalog;
pub mod sim;
pub mod validate;

use crate::narrative::graph::{Finding, Graph, Severity};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Folder of tree sources, relative to the project root.
pub const TREE_DIR: &str = "Design/ai";
/// Where `ai_tree_build` writes the ScriptableObjects by default.
pub const ASSET_DIR: &str = "Assets/_Project/AI";
pub const MAX_NODES: usize = 500;
pub const MAX_SOURCE_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyType {
    Float,
    Bool,
    Vector3,
    Object,
}

impl KeyType {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "float" | "number" | "int" => KeyType::Float,
            "bool" | "boolean" => KeyType::Bool,
            "vector3" | "vec3" | "position" => KeyType::Vector3,
            "object" | "transform" | "gameobject" => KeyType::Object,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            KeyType::Float => "float",
            KeyType::Bool => "bool",
            KeyType::Vector3 => "vector3",
            KeyType::Object => "object",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeType {
    Selector,
    Sequence,
    Parallel,
    Utility,
    Inverter,
    Succeeder,
    Repeater,
    Cooldown,
    Condition,
    Action,
}

impl NodeType {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "selector" | "fallback" | "priority" => NodeType::Selector,
            "sequence" => NodeType::Sequence,
            "parallel" => NodeType::Parallel,
            "utility" | "utility_selector" => NodeType::Utility,
            "inverter" | "not" => NodeType::Inverter,
            "succeeder" | "always_succeed" => NodeType::Succeeder,
            "repeater" | "repeat" => NodeType::Repeater,
            "cooldown" => NodeType::Cooldown,
            "condition" => NodeType::Condition,
            "action" => NodeType::Action,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            NodeType::Selector => "selector",
            NodeType::Sequence => "sequence",
            NodeType::Parallel => "parallel",
            NodeType::Utility => "utility",
            NodeType::Inverter => "inverter",
            NodeType::Succeeder => "succeeder",
            NodeType::Repeater => "repeater",
            NodeType::Cooldown => "cooldown",
            NodeType::Condition => "condition",
            NodeType::Action => "action",
        }
    }

    pub fn is_composite(self) -> bool {
        matches!(self, NodeType::Selector | NodeType::Sequence | NodeType::Parallel | NodeType::Utility)
    }

    pub fn is_decorator(self) -> bool {
        matches!(self, NodeType::Inverter | NodeType::Succeeder | NodeType::Repeater | NodeType::Cooldown)
    }

    pub fn is_leaf(self) -> bool {
        matches!(self, NodeType::Condition | NodeType::Action)
    }
}

/// How a utility child's score reacts to one blackboard value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Consideration {
    pub key: String,
    /// `linear` (min→0, max→1), `inverse` (min→1, max→0), `step` (≥ threshold → 1) or `bool`.
    #[serde(default = "default_curve")]
    pub curve: String,
    #[serde(default)]
    pub min: f64,
    #[serde(default = "one")]
    pub max: f64,
    #[serde(default = "half")]
    pub threshold: f64,
    #[serde(default = "one")]
    pub weight: f64,
}

fn default_curve() -> String {
    "linear".into()
}
fn one() -> f64 {
    1.0
}
fn half() -> f64 {
    0.5
}

pub const CURVES: &[&str] = &["linear", "inverse", "step", "bool"];

impl Consideration {
    /// Score in 0..1 for a key value (bools as 0/1) — same as `BTConsideration.Evaluate` in C#.
    pub fn evaluate(&self, v: f64) -> f64 {
        let s = match self.curve.as_str() {
            "inverse" => 1.0 - lerp01(self.min, self.max, v),
            "step" => (v >= self.threshold) as u8 as f64,
            "bool" => (v > 0.5) as u8 as f64,
            _ => lerp01(self.min, self.max, v),
        };
        (s * self.weight.max(0.0)).clamp(0.0, f64::MAX)
    }
}

fn lerp01(a: f64, b: f64, v: f64) -> f64 {
    if (b - a).abs() < 1e-12 {
        return (v >= b) as u8 as f64;
    }
    ((v - a) / (b - a)).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct NodeDef {
    #[serde(default)]
    pub id: String,
    /// Raw type (validated: unknown types are findings, not parse errors).
    #[serde(rename = "type")]
    pub kind: String,
    /// Leaf name (action/condition) or a label for composites.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub args: Map<String, Value>,
    /// parallel: `all` (default) | `one`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// repeater: completions before Success; 0/absent = forever (unless `until`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// repeater: stop when the child returns this (`success` | `failure`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// cooldown: seconds after the child finishes before it may run again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    /// selector default true, sequence default false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reactive: Option<bool>,
    /// utility: a running child is only replaced by one scoring this much higher (default 0.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hysteresis: Option<f64>,
    /// On children of a `utility` node: score = product of these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub considerations: Vec<Consideration>,
}

impl NodeDef {
    pub fn node_type(&self) -> Option<NodeType> {
        NodeType::parse(&self.kind)
    }

    /// Text shown in the graph.
    pub fn label(&self) -> String {
        match self.node_type() {
            Some(t) if t.is_leaf() => if self.name.is_empty() { t.label().to_owned() } else { self.name.clone() },
            Some(NodeType::Repeater) => match (&self.until, self.count.unwrap_or(0)) {
                (Some(u), _) => format!("repeat until {u}"),
                (None, 0) => "repeat forever".into(),
                (None, n) => format!("repeat ×{n}"),
            },
            Some(NodeType::Cooldown) => format!("cooldown {}s", fmt_num(self.seconds.unwrap_or(0.0))),
            Some(NodeType::Parallel) => format!("parallel ({})", self.policy.as_deref().unwrap_or("all")),
            Some(t) => if self.name.is_empty() { t.label().to_owned() } else { format!("{} · {}", t.label(), self.name) },
            None => format!("? {}", self.kind),
        }
    }

    pub fn reactive(&self) -> bool {
        self.reactive.unwrap_or(self.node_type() == Some(NodeType::Selector))
    }
}

fn fmt_num(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Perception {
    #[serde(default = "d_sight")]
    pub sight_range: f64,
    /// Full cone angle in degrees.
    #[serde(default = "d_angle")]
    pub sight_angle: f64,
    #[serde(default = "d_hear")]
    pub hearing_radius: f64,
    /// Seconds without perceiving the target before `target` is cleared.
    #[serde(default = "d_lose")]
    pub lose_target_after: f64,
    #[serde(default = "d_eye")]
    pub eye_height: f64,
}

fn d_sight() -> f64 {
    12.0
}
fn d_angle() -> f64 {
    110.0
}
fn d_hear() -> f64 {
    5.0
}
fn d_lose() -> f64 {
    4.0
}
fn d_eye() -> f64 {
    1.6
}

impl Default for Perception {
    fn default() -> Self {
        Self { sight_range: d_sight(), sight_angle: d_angle(), hearing_radius: d_hear(), lose_target_after: d_lose(), eye_height: d_eye() }
    }
}

/// A tree in its flat form (what the studio validates, edits and compiles).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeDef {
    pub name: String,
    /// Ticks per second (1..60).
    #[serde(default = "d_tick")]
    pub tick_rate: f64,
    pub root: String,
    /// Declared keys: name → type (`float`, `bool`, `vector3`, `object`). Reserved keys
    /// (`target`, `can_see`, …) need no declaration.
    #[serde(default)]
    pub blackboard: BTreeMap<String, String>,
    #[serde(default)]
    pub perception: Perception,
    /// Project-specific leaf names registered in C# with `BTRegistry` (arguments not checked).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom: Vec<String>,
    #[serde(rename = "node")]
    pub nodes: Vec<NodeDef>,
}

fn d_tick() -> f64 {
    10.0
}

impl TreeDef {
    pub fn index(&self) -> BTreeMap<&str, usize> {
        self.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect()
    }

    pub fn node(&self, id: &str) -> Option<&NodeDef> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// Declared + reserved keys with their types (declared wins when both parse).
    pub fn keys(&self) -> BTreeMap<String, KeyType> {
        let mut out: BTreeMap<String, KeyType> = catalog::RESERVED_KEYS.iter().map(|(n, t, _)| ((*n).to_owned(), *t)).collect();
        for (k, t) in &self.blackboard {
            if let Some(t) = KeyType::parse(t) {
                out.insert(k.clone(), t);
            }
        }
        out
    }

    /// Serialize as the flat TOML form (comments in the original are not kept).
    pub fn to_toml(&self) -> Result<String> {
        let body = toml::to_string_pretty(self).context("serializing the tree")?;
        Ok(format!("# Behaviour tree for the ai-behaviour starter kit — see docs/enemy-ai.md.\n# Edited in MAGS (Enemy AI tab); comments are not preserved.\n\n{body}"))
    }
}

// ---------------------------------------------------------------- editing (Enemy AI tab)

impl TreeDef {
    fn unique_id(&self, base: &str) -> String {
        let base = slug(base);
        let mut id = base.clone();
        let mut n = 2;
        while self.nodes.iter().any(|x| x.id == id) {
            id = format!("{base}_{n}");
            n += 1;
        }
        id
    }

    /// Set (or with an empty value remove) a leaf argument; numbers and true/false are typed.
    pub fn set_arg(&mut self, node: &str, key: &str, value: &str) -> Result<()> {
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            bail!("argument names are letters, digits and _ (e.g. range)");
        }
        let n = self.nodes.iter_mut().find(|n| n.id == node).with_context(|| format!("no node `{node}`"))?;
        let v = value.trim();
        if v.is_empty() {
            n.args.remove(key);
            return Ok(());
        }
        let typed = if let Ok(x) = v.parse::<f64>() {
            serde_json::Number::from_f64(x).map(Value::Number).unwrap_or_else(|| Value::String(v.into()))
        } else if v == "true" || v == "false" {
            Value::Bool(v == "true")
        } else {
            Value::String(v.trim_matches('"').to_owned())
        };
        n.args.insert(key.to_owned(), typed);
        Ok(())
    }

    /// Append a new child under `parent` (a composite, or a decorator without a child).
    pub fn add_child(&mut self, parent: &str, kind: NodeType, name: &str) -> Result<String> {
        let p = self.node(parent).with_context(|| format!("no node `{parent}`"))?;
        match p.node_type() {
            Some(t) if t.is_composite() => {}
            Some(t) if t.is_decorator() && p.children.is_empty() => {}
            Some(t) if t.is_decorator() => bail!("{} `{parent}` already has its one child", t.label()),
            _ => bail!("`{parent}` is a leaf — select a selector, sequence, parallel, utility or decorator"),
        }
        if self.nodes.len() >= MAX_NODES {
            bail!("the tree already has {MAX_NODES} nodes");
        }
        let id = self.unique_id(if name.trim().is_empty() { kind.label() } else { name });
        let mut n = NodeDef { id: id.clone(), kind: kind.label().into(), name: name.trim().to_owned(), ..NodeDef::default() };
        match kind {
            NodeType::Cooldown => n.seconds = Some(1.0),
            NodeType::Repeater => n.count = Some(1),
            _ => {}
        }
        if kind.is_leaf() {
            if let Some(spec) = catalog::leaf(&n.name) {
                for a in spec.args.iter().filter(|a| a.default.is_none()) {
                    let v = match a.kind {
                        catalog::ArgKind::Number { min, .. } => json!(min.max(0.0)),
                        catalog::ArgKind::Bool => json!(true),
                        catalog::ArgKind::Text => json!(""),
                        catalog::ArgKind::Key(_) => json!("target"),
                    };
                    n.args.insert(a.name.to_owned(), v);
                }
            }
        }
        self.nodes.push(n);
        self.nodes.iter_mut().find(|x| x.id == parent).expect("checked").children.push(id.clone());
        Ok(id)
    }

    /// Remove a node and the part of its subtree nothing else references. The root can't be removed.
    pub fn remove_node(&mut self, id: &str) -> Result<usize> {
        if id == self.root {
            bail!("the root can't be removed (change `root` instead)");
        }
        if self.node(id).is_none() {
            bail!("no node `{id}`");
        }
        let mut doomed: BTreeSet<String> = BTreeSet::new();
        let mut stack = vec![id.to_owned()];
        while let Some(x) = stack.pop() {
            if !doomed.insert(x.clone()) {
                continue;
            }
            if let Some(n) = self.node(&x) {
                for c in &n.children {
                    // keep children that another (surviving) parent also uses
                    let other_parent = self.nodes.iter().any(|p| p.id != x && !doomed.contains(&p.id) && p.children.contains(c));
                    if !other_parent {
                        stack.push(c.clone());
                    }
                }
            }
        }
        self.nodes.retain(|n| !doomed.contains(&n.id));
        for n in self.nodes.iter_mut() {
            n.children.retain(|c| !doomed.contains(c));
        }
        Ok(doomed.len())
    }

    /// Move a node one place up (-1) or down (+1) among its parent's children.
    pub fn move_node(&mut self, id: &str, delta: i32) -> Result<()> {
        let parent = self.nodes.iter_mut().find(|n| n.children.iter().any(|c| c == id)).with_context(|| format!("`{id}` has no parent"))?;
        let i = parent.children.iter().position(|c| c == id).expect("found");
        let j = i as i64 + delta as i64;
        if j < 0 || j >= parent.children.len() as i64 {
            return Ok(());
        }
        parent.children.swap(i, j as usize);
        Ok(())
    }

    /// Declare (or with an empty type remove) a blackboard key.
    pub fn set_key(&mut self, name: &str, ty: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            bail!("key names are letters, digits and _");
        }
        if ty.trim().is_empty() {
            self.blackboard.remove(name);
            return Ok(());
        }
        let t = KeyType::parse(ty).with_context(|| format!("unknown key type `{ty}` (float, bool, vector3, object)"))?;
        self.blackboard.insert(name.to_owned(), t.label().to_owned());
        Ok(())
    }
}

// ---------------------------------------------------------------- parsing

/// Parse a tree source (`.toml` or `.json`, flat or nested) into the flat form.
pub fn parse(text: &str, is_json: bool) -> Result<TreeDef> {
    let v: Value = if is_json { serde_json::from_str(text).context("invalid JSON")? } else { toml::from_str(text).context("invalid TOML")? };
    parse_value(v)
}

pub fn parse_value(mut v: Value) -> Result<TreeDef> {
    let obj = v.as_object_mut().context("a tree must be a table/object")?;
    let name = obj.get("name").and_then(Value::as_str).unwrap_or("Enemy").to_owned();
    let mut nodes: Vec<NodeDef> = vec![];
    let root = match (obj.remove("node").or_else(|| obj.remove("nodes")), obj.remove("root")) {
        (Some(list), root) => {
            let list = list.as_array().context("`node` must be an array of tables ([[node]])")?;
            for (i, n) in list.iter().enumerate() {
                let mut d: NodeDef = serde_json::from_value(n.clone()).with_context(|| format!("node #{} is malformed", i + 1))?;
                if d.id.trim().is_empty() {
                    d.id = format!("n{}", i + 1);
                }
                nodes.push(d);
            }
            match root {
                Some(Value::String(r)) => r,
                Some(_) => bail!("with [[node]] tables, `root` must be a node id"),
                None => nodes.first().map(|n| n.id.clone()).unwrap_or_default(),
            }
        }
        (None, Some(Value::Object(r))) => {
            let mut used = BTreeSet::new();
            flatten(Value::Object(r), &mut nodes, &mut used, 0)?
        }
        (None, Some(Value::String(_))) => bail!("`root` names a node id but there are no [[node]] tables"),
        _ => bail!("no nodes: add [[node]] tables (flat) or a nested `root = {{ type = \"selector\", children = [...] }}`"),
    };
    if nodes.len() > MAX_NODES {
        bail!("{} nodes — the limit is {MAX_NODES}", nodes.len());
    }
    let rest = Value::Object(std::mem::take(obj));
    let tick_rate = rest.get("tick_rate").and_then(Value::as_f64).unwrap_or_else(d_tick);
    let blackboard: BTreeMap<String, String> = match rest.get("blackboard") {
        Some(b) => serde_json::from_value(b.clone()).context("`blackboard` must map key names to types")?,
        None => BTreeMap::new(),
    };
    let perception: Perception = match rest.get("perception") {
        Some(p) => serde_json::from_value(p.clone()).context("`perception` is malformed")?,
        None => Perception::default(),
    };
    let custom: Vec<String> = match rest.get("custom") {
        Some(c) => serde_json::from_value(c.clone()).context("`custom` must be a list of leaf names")?,
        None => vec![],
    };
    Ok(TreeDef { name, tick_rate, root, blackboard, perception, custom, nodes })
}

fn flatten(v: Value, out: &mut Vec<NodeDef>, used: &mut BTreeSet<String>, depth: usize) -> Result<String> {
    if depth > 64 {
        bail!("tree is nested deeper than 64 levels");
    }
    if out.len() > MAX_NODES {
        bail!("more than {MAX_NODES} nodes");
    }
    let mut obj = match v {
        Value::Object(o) => o,
        _ => bail!("every nested node must be a table/object"),
    };
    let children: Vec<Value> = match obj.remove("children") {
        Some(Value::Array(a)) => a,
        Some(_) => bail!("`children` must be an array"),
        None => vec![],
    };
    let mut d: NodeDef = serde_json::from_value(Value::Object(obj)).context("malformed node")?;
    let base = if !d.id.trim().is_empty() {
        d.id.clone()
    } else if !d.name.trim().is_empty() {
        slug(&d.name)
    } else {
        slug(&d.kind)
    };
    let mut id = base.clone();
    let mut n = 2;
    while used.contains(&id) {
        id = format!("{base}_{n}");
        n += 1;
    }
    used.insert(id.clone());
    d.id = id.clone();
    let at = out.len();
    out.push(d);
    let mut ids = vec![];
    for c in children {
        ids.push(flatten(c, out, used, depth + 1)?);
    }
    out[at].children = ids;
    Ok(id)
}

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_').to_owned();
    if out.is_empty() { "node".into() } else { out }
}

// ---------------------------------------------------------------- compile

/// JSON for `JsonUtility.FromJsonOverwrite` onto a `BehaviourTreeAsset` (field names match
/// `BehaviourTreeAsset.cs`). Children are node indices; defaults are resolved here so the C#
/// runtime never guesses. Fails on trees with validation errors.
pub fn compile(t: &TreeDef, source_path: &str, source_hash: &str) -> Result<Value> {
    let report = validate::validate(t);
    if report.errors() > 0 {
        let first = report.findings.iter().find(|f| f.severity == Severity::Error).map(|f| format!("{} ({})", f.message, f.subject)).unwrap_or_default();
        bail!("the tree has {} error(s) — fix them first: {first}", report.errors());
    }
    let index = t.index();
    let keys = t.keys();
    let nodes: Vec<Value> = t
        .nodes
        .iter()
        .map(|n| {
            let ty = n.node_type().expect("validated");
            let children: Vec<usize> = n.children.iter().filter_map(|c| index.get(c.as_str()).copied()).collect();
            let mut args: Vec<Value> = vec![];
            if ty.is_leaf() && catalog::leaf(&n.name).is_none() {
                // custom leaf: every argument as text
                for (k, v) in &n.args {
                    args.push(json!({ "key": k, "value": arg_string(v) }));
                }
            }
            if ty.is_leaf() {
                if let Some(spec) = catalog::leaf(&n.name) {
                    for a in spec.args {
                        let raw = n.args.get(a.name).map(arg_string).or_else(|| match (a.kind, a.default) {
                            // key args with a default name (e.g. target) are passed explicitly
                            (catalog::ArgKind::Key(_), Some(d)) => Some(d.to_owned()),
                            _ => None,
                        });
                        if let Some(raw) = raw {
                            args.push(json!({ "key": a.name, "value": raw }));
                        }
                    }
                }
            }
            json!({
                "id": n.id,
                "type": ty.label(),
                "name": n.name,
                "children": children,
                "args": args,
                "policy": n.policy.clone().unwrap_or_else(|| "all".into()),
                "count": n.count.unwrap_or(0),
                "until": n.until.clone().unwrap_or_default(),
                "seconds": n.seconds.unwrap_or(0.0),
                "reactive": n.reactive(),
                "hysteresis": n.hysteresis.unwrap_or(0.1),
                "considerations": n.considerations.iter().map(|c| json!({
                    "key": c.key, "curve": c.curve, "min": c.min, "max": c.max, "threshold": c.threshold, "weight": c.weight,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({
        "treeName": t.name,
        "tickRate": t.tick_rate,
        "rootIndex": index.get(t.root.as_str()).copied().unwrap_or(0),
        "perception": {
            "sightRange": t.perception.sight_range,
            "sightAngle": t.perception.sight_angle,
            "hearingRadius": t.perception.hearing_radius,
            "loseTargetAfter": t.perception.lose_target_after,
            "eyeHeight": t.perception.eye_height,
        },
        "keys": keys.iter().map(|(k, ty)| json!({ "name": k, "type": ty.label() })).collect::<Vec<_>>(),
        "nodes": nodes,
        "sourcePath": source_path,
        "sourceHash": source_hash,
    }))
}

fn arg_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------- graph

/// Live status of a node from the debugger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Success,
    Failure,
    Running,
}

impl Status {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "success" | "s" => Status::Success,
            "failure" | "f" => Status::Failure,
            "running" | "r" => Status::Running,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Success => "success",
            Status::Failure => "failure",
            Status::Running => "running",
        }
    }
}

/// Graph for the shared graph view: node kind = type (with ` · <status>` while debugging),
/// border = worst finding.
pub fn to_graph(t: &TreeDef, findings: &[Finding], live: Option<&BTreeMap<String, Status>>) -> Graph {
    let mut g = Graph::default();
    let index = t.index();
    // root first so the layered layout starts there; then everything else in file order
    let mut order: Vec<usize> = vec![];
    if let Some(&r) = index.get(t.root.as_str()) {
        order.push(r);
    }
    order.extend((0..t.nodes.len()).filter(|i| Some(i) != index.get(t.root.as_str())));
    for i in order {
        let n = &t.nodes[i];
        let ty = n.node_type().map(|t| t.label()).unwrap_or("unknown");
        let kind = match live.and_then(|l| l.get(&n.id)) {
            Some(s) => format!("{ty} · {}", s.label()),
            None => ty.to_owned(),
        };
        g.add_node(n.id.clone(), n.label(), &kind);
    }
    for n in &t.nodes {
        for c in &n.children {
            if index.contains_key(c.as_str()) {
                g.edges.push(crate::narrative::graph::Edge { from: n.id.clone(), to: c.clone(), label: String::new(), weak: false });
            }
        }
    }
    for node in g.nodes.iter_mut() {
        node.severity = findings.iter().filter(|f| f.subject == node.id).map(|f| f.severity).min();
    }
    g
}

// ---------------------------------------------------------------- files

#[derive(Debug, Clone, Serialize)]
pub struct TreeFile {
    /// Relative to the project root.
    pub path: String,
    pub name: String,
}

/// Tree sources under `Design/ai/` (sorted).
pub fn list(root: &Path) -> Vec<TreeFile> {
    let dir = root.join(TREE_DIR);
    let mut out: Vec<TreeFile> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_ascii_lowercase();
            if ext != "toml" && ext != "json" {
                return None;
            }
            let stem = p.file_stem()?.to_string_lossy().into_owned();
            Some(TreeFile { path: format!("{TREE_DIR}/{}", p.file_name()?.to_string_lossy()), name: stem })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Resolve and read a tree source inside `Design/ai/` (or anywhere under the project when
/// `rel` is a project-relative path the caller already vetted).
pub fn load(root: &Path, rel: &str) -> Result<(TreeDef, String)> {
    let abs = safe_join(root, rel)?;
    let len = std::fs::metadata(&abs).with_context(|| format!("`{rel}` not found"))?.len();
    if len > MAX_SOURCE_BYTES {
        bail!("`{rel}` is larger than 512 KB");
    }
    let text = std::fs::read_to_string(&abs).with_context(|| format!("reading {rel}"))?;
    let tree = parse(&text, rel.to_ascii_lowercase().ends_with(".json")).with_context(|| format!("parsing {rel}"))?;
    Ok((tree, text))
}

/// Write a tree as flat TOML (`.json` sources are written back as JSON).
pub fn save(root: &Path, rel: &str, t: &TreeDef) -> Result<()> {
    let abs = safe_join(root, rel)?;
    if let Some(d) = abs.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&abs, source_text(rel, t)?).with_context(|| format!("writing {rel}"))
}

/// Save only the selected design tree, preserving external edits and file permissions.
pub fn save_selected(root: &Path, relative: &str, expected: &str, tree: &TreeDef) -> Result<String> {
    use std::io::Write;
    let path = selected_source(root, relative)?;
    let body = source_text(relative, tree)?;
    if body.len() as u64 > MAX_SOURCE_BYTES {
        bail!("Tree source exceeds 512 KB.");
    }
    let mut pending = tempfile::NamedTempFile::new_in(path.parent().context("Missing tree folder")?)?;
    pending.as_file().set_permissions(std::fs::metadata(&path)?.permissions())?;
    pending.write_all(body.as_bytes())?;
    require_selected(root, relative, expected)?;
    pending.persist(&path)?;
    Ok(body)
}

fn selected_source(root: &Path, relative: &str) -> Result<PathBuf> {
    let file = Path::new(relative);
    if file.parent() != Some(Path::new(TREE_DIR))
        || !file.extension().and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "toml" | "json"))
    {
        bail!("Select a tree file in {TREE_DIR}.");
    }
    let source = root.join(file);
    let canonical = source.canonicalize()?;
    if !canonical.starts_with(root.canonicalize()?)
        || !std::fs::symlink_metadata(&source)?.file_type().is_file()
    {
        bail!("Select a regular tree file inside the project.");
    }
    Ok(canonical)
}

pub(super) fn require_selected(root: &Path, relative: &str, expected: &str) -> Result<()> {
    let path = selected_source(root, relative)?;
    if std::fs::metadata(&path)?.len() > MAX_SOURCE_BYTES || std::fs::read_to_string(path)? != expected {
        bail!("The tree changed on disk. Reload it before saving or building.");
    }
    Ok(())
}

fn source_text(rel: &str, t: &TreeDef) -> Result<String> {
    Ok(if rel.to_ascii_lowercase().ends_with(".json") {
        let mut v = serde_json::to_value(t)?;
        if let Some(o) = v.as_object_mut() {
            if let Some(n) = o.remove("node") {
                o.insert("nodes".into(), n);
            }
        }
        serde_json::to_string_pretty(&v)? + "\n"
    } else {
        t.to_toml()?
    })
}

fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = rel.replace('\\', "/");
    if rel.starts_with('/') || rel.split('/').any(|p| p == ".." || p.contains(':')) {
        bail!("`{rel}` must be a project-relative path");
    }
    Ok(root.join(rel))
}

pub fn source_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(text.as_bytes());
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Default asset path for a tree source (`Design/ai/grunt.toml` → `Assets/_Project/AI/Grunt.asset`).
pub fn default_asset_path(t: &TreeDef) -> String {
    let mut name: String = t.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    if name.is_empty() {
        name = "EnemyTree".into();
    }
    format!("{ASSET_DIR}/{name}.asset")
}

// ---------------------------------------------------------------- templates

pub const TEMPLATES: &[(&str, &str, &str)] = &[
    ("melee", "Melee grunt", MELEE),
    ("ranged", "Ranged / keeps distance", RANGED),
    ("coward", "Coward (utility AI: flee, heal, wander)", COWARD),
];

/// Write a template to `Design/ai/<file>.toml` (never overwrites).
pub fn create_from_template(root: &Path, template: &str, file: &str) -> Result<String> {
    let (_, _, body) = TEMPLATES.iter().find(|(id, _, _)| *id == template).with_context(|| format!("unknown template `{template}`"))?;
    let stem = slug(file);
    let rel = format!("{TREE_DIR}/{stem}.toml");
    let abs = root.join(&rel);
    if abs.exists() {
        bail!("{rel} already exists");
    }
    std::fs::create_dir_all(abs.parent().expect("has parent"))?;
    std::fs::write(&abs, body.replace("{{NAME}}", &title_case(&stem)))?;
    Ok(rel)
}

fn title_case(s: &str) -> String {
    s.split('_').filter(|p| !p.is_empty()).map(|p| {
        let mut c = p.chars();
        c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
    }).collect()
}

const MELEE: &str = r#"# Melee enemy: flee when nearly dead, fight what it sees, search where it lost you, patrol.
name = "{{NAME}}"
tick_rate = 10
root = "root"

[perception]
sight_range = 14.0
sight_angle = 110.0
hearing_radius = 5.0
lose_target_after = 4.0

[[node]]
id = "root"
type = "selector"
children = ["flee", "fight", "search", "patrol"]

[[node]]
id = "flee"
type = "sequence"
children = ["low_health", "run_away"]

[[node]]
id = "low_health"
type = "condition"
name = "HealthBelow"
args = { value = 0.2 }

[[node]]
id = "run_away"
type = "action"
name = "Flee"
args = { distance = 15.0 }

[[node]]
id = "fight"
type = "sequence"
children = ["sees_target", "chase", "attack"]

[[node]]
id = "sees_target"
type = "condition"
name = "CanSeeTarget"

[[node]]
id = "chase"
type = "action"
name = "Chase"
args = { stop_distance = 1.6 }

[[node]]
id = "attack"
type = "action"
name = "Attack"
args = { range = 2.0, damage = 10.0, cooldown = 0.8 }

[[node]]
id = "search"
type = "sequence"
children = ["remembers", "go_look"]

[[node]]
id = "remembers"
type = "condition"
name = "HasKey"
args = { key = "has_last_seen" }

[[node]]
id = "go_look"
type = "action"
name = "Search"
args = { duration = 4.0 }

[[node]]
id = "patrol"
type = "action"
name = "Patrol"
args = { wait = 1.5 }
"#;

const RANGED: &str = r#"# Ranged enemy: back off when the player gets close, shoot from range, otherwise patrol.
name = "{{NAME}}"
tick_rate = 10
root = "root"

[blackboard]
alerted = "bool"

[perception]
sight_range = 22.0
sight_angle = 90.0
hearing_radius = 6.0
lose_target_after = 5.0

[[node]]
id = "root"
type = "selector"
children = ["too_close", "shoot", "investigate", "patrol"]

[[node]]
id = "too_close"
type = "sequence"
children = ["sees", "near", "back_off"]

[[node]]
id = "sees"
type = "condition"
name = "CanSeeTarget"

[[node]]
id = "near"
type = "condition"
name = "InRange"
args = { range = 5.0 }

[[node]]
id = "back_off"
type = "action"
name = "Flee"
args = { distance = 9.0 }

[[node]]
id = "shoot"
type = "sequence"
children = ["sees_2", "alert", "aim", "fire_rate"]

[[node]]
id = "sees_2"
type = "condition"
name = "CanSeeTarget"

[[node]]
id = "alert"
type = "action"
name = "SetBool"
args = { key = "alerted", value = true }

[[node]]
id = "aim"
type = "action"
name = "LookAt"
args = { key = "target" }

[[node]]
id = "fire_rate"
type = "cooldown"
seconds = 1.2
children = ["fire"]

[[node]]
id = "fire"
type = "action"
name = "Attack"
args = { range = 20.0, damage = 6.0, cooldown = 0.0 }

[[node]]
id = "investigate"
type = "sequence"
children = ["heard", "go_look"]

[[node]]
id = "heard"
type = "condition"
name = "CanHearTarget"

[[node]]
id = "go_look"
type = "action"
name = "Search"
args = { duration = 3.0 }

[[node]]
id = "patrol"
type = "action"
name = "Patrol"
"#;

const COWARD: &str = r#"# Utility AI: each branch is scored from the blackboard every tick; the best one runs.
name = "{{NAME}}"
tick_rate = 8
root = "root"

[[node]]
id = "root"
type = "utility"
hysteresis = 0.15
children = ["flee", "rest", "wander"]

[[node]]
id = "flee"
type = "action"
name = "Flee"
args = { distance = 18.0 }
considerations = [
  { key = "can_see", curve = "bool" },
  { key = "health", curve = "inverse", min = 0.2, max = 1.0 },
]

[[node]]
id = "rest"
type = "action"
name = "Wait"
args = { seconds = 2.0 }
considerations = [{ key = "health", curve = "inverse", min = 0.0, max = 0.6, weight = 0.6 }]

[[node]]
id = "wander"
type = "action"
name = "Patrol"
considerations = [{ key = "health", curve = "step", threshold = 0.0, weight = 0.3 }]
"#;

#[cfg(test)]
mod tests;
