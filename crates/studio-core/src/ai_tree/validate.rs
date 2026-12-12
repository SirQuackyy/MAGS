//! Behaviour-tree checks: structure (ids, children, cycles, orphans), leaves (known names,
//! arguments, blackboard keys and their types) and flow (children that can never be reached,
//! branches that can never finish — e.g. a `repeater` without an exit under a `parallel`).

use super::catalog::{self, ArgKind, LeafKind};
use super::{KeyType, NodeType, TreeDef, CURVES};
use crate::narrative::graph::{sort_findings, Finding, Severity};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeReport {
    pub name: String,
    pub nodes: usize,
    pub findings: Vec<Finding>,
    /// Blackboard keys (declared + reserved) the tree uses, with their types.
    pub keys_used: BTreeMap<String, String>,
}

impl TreeReport {
    pub fn errors(&self) -> usize {
        self.findings.iter().filter(|f| f.severity == Severity::Error).count()
    }

    pub fn warnings(&self) -> usize {
        self.findings.iter().filter(|f| f.severity == Severity::Warning).count()
    }

    pub fn ok(&self) -> bool {
        self.errors() == 0
    }
}

/// What a subtree can return (static over-approximation used for reachability).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Outcomes {
    pub success: bool,
    pub failure: bool,
}

impl Outcomes {
    fn completes(self) -> bool {
        self.success || self.failure
    }
}

pub fn validate(t: &TreeDef) -> TreeReport {
    let mut f: Vec<Finding> = vec![];
    let index = t.index();
    let keys = t.keys();
    let mut used: BTreeMap<String, String> = BTreeMap::new();

    // ------------------------------------------------------------ tree level
    if !(1.0..=60.0).contains(&t.tick_rate) {
        f.push(Finding::new(Severity::Warning, "tick-rate", "tree", format!("tick_rate {} is outside 1..60", t.tick_rate), "10 ticks/s is plenty for most enemies; the runner clamps to 1..60"));
    }
    let p = &t.perception;
    if p.sight_range < 0.0 || p.hearing_radius < 0.0 || p.lose_target_after < 0.0 || !(0.0..=360.0).contains(&p.sight_angle) {
        f.push(Finding::new(Severity::Error, "perception", "tree", "perception values must be ≥ 0 and sight_angle within 0..360", "e.g. sight_range = 12, sight_angle = 110, hearing_radius = 5"));
    }
    for (k, ty) in &t.blackboard {
        match KeyType::parse(ty) {
            None => f.push(Finding::new(Severity::Error, "key-type", format!("key:{k}"), format!("blackboard key `{k}` has unknown type `{ty}`"), "use float, bool, vector3 or object")),
            Some(ty) => {
                if let Some(r) = catalog::reserved(k) {
                    if r != ty {
                        f.push(Finding::new(Severity::Error, "reserved-key", format!("key:{k}"), format!("`{k}` is a reserved {} key written by the runner — it can't be declared as {}", r.label(), ty.label()), "rename your key or drop the declaration"));
                    }
                }
            }
        }
    }
    if t.nodes.is_empty() {
        f.push(Finding::new(Severity::Error, "empty", "tree", "the tree has no nodes", "add a root selector"));
        return finish(t, f, used);
    }
    if !index.contains_key(t.root.as_str()) {
        f.push(Finding::new(Severity::Error, "missing-root", "tree", format!("root `{}` is not a node id", t.root), "set root to the id of the top node"));
    }

    // ------------------------------------------------------------ nodes
    let mut seen = BTreeSet::new();
    for n in &t.nodes {
        if !seen.insert(n.id.as_str()) {
            f.push(Finding::new(Severity::Error, "duplicate-id", n.id.clone(), format!("node id `{}` is used twice", n.id), "ids must be unique"));
        }
        let Some(ty) = n.node_type() else {
            f.push(Finding::new(Severity::Error, "unknown-type", n.id.clone(), format!("unknown node type `{}`", n.kind), "selector, sequence, parallel, utility, inverter, succeeder, repeater, cooldown, condition or action"));
            continue;
        };
        for c in &n.children {
            if !index.contains_key(c.as_str()) {
                f.push(Finding::new(Severity::Error, "missing-child", n.id.clone(), format!("child `{c}` does not exist"), "fix the id or add the node"));
            }
        }
        if ty.is_composite() && n.children.is_empty() {
            f.push(Finding::new(Severity::Error, "empty-composite", n.id.clone(), format!("{} `{}` has no children", ty.label(), n.id), "add children or remove the node"));
        }
        if ty.is_decorator() && n.children.len() != 1 {
            f.push(Finding::new(Severity::Error, "decorator-children", n.id.clone(), format!("{} `{}` needs exactly one child (has {})", ty.label(), n.id, n.children.len()), "wrap a single child; use a sequence to group several"));
        }
        if ty.is_leaf() && !n.children.is_empty() {
            f.push(Finding::new(Severity::Error, "leaf-children", n.id.clone(), format!("{} `{}` can't have children", ty.label(), n.id), "move them under a composite"));
        }
        match ty {
            NodeType::Parallel => {
                if let Some(pol) = &n.policy {
                    if pol != "all" && pol != "one" {
                        f.push(Finding::new(Severity::Error, "policy", n.id.clone(), format!("parallel policy `{pol}` is unknown"), "all (every child must succeed) or one (first success wins)"));
                    }
                }
            }
            NodeType::Repeater => {
                if let Some(u) = &n.until {
                    if u != "success" && u != "failure" {
                        f.push(Finding::new(Severity::Error, "until", n.id.clone(), format!("repeater until `{u}` is unknown"), "success or failure"));
                    }
                }
            }
            NodeType::Cooldown => match n.seconds {
                Some(s) if s >= 0.0 => {}
                _ => f.push(Finding::new(Severity::Error, "cooldown", n.id.clone(), "cooldown needs `seconds` ≥ 0", "e.g. seconds = 1.5")),
            },
            NodeType::Utility => {
                for c in &n.children {
                    if let Some(cn) = t.node(c) {
                        if cn.considerations.is_empty() {
                            f.push(Finding::new(Severity::Warning, "no-considerations", cn.id.clone(), format!("utility child `{}` has no considerations — it always scores 1", cn.id), "add considerations = [{ key = \"health\", curve = \"inverse\" }]"));
                        }
                    }
                }
            }
            _ => {}
        }
        for c in &n.considerations {
            if !CURVES.contains(&c.curve.as_str()) {
                f.push(Finding::new(Severity::Error, "curve", n.id.clone(), format!("unknown consideration curve `{}`", c.curve), "linear, inverse, step or bool"));
            }
            match keys.get(&c.key) {
                None => f.push(Finding::new(Severity::Error, "missing-key", n.id.clone(), format!("consideration reads undeclared key `{}`", c.key), format!("declare it under [blackboard] ({} = \"float\")", c.key))),
                Some(KeyType::Float | KeyType::Bool) => {
                    used.insert(c.key.clone(), keys[&c.key].label().into());
                }
                Some(other) => f.push(Finding::new(Severity::Error, "key-type", n.id.clone(), format!("consideration key `{}` is {} — only float/bool keys can be scored", c.key, other.label()), "score a float or bool key")),
            }
        }
        if !n.considerations.is_empty() && !t.nodes.iter().any(|p| p.node_type() == Some(NodeType::Utility) && p.children.contains(&n.id)) {
            f.push(Finding::new(Severity::Info, "considerations-ignored", n.id.clone(), "considerations only count on children of a utility node", "remove them or move the node under a utility"));
        }
        if ty.is_leaf() && !t.custom.iter().any(|c| c == &n.name) {
            check_leaf(n, ty, &keys, &mut used, &mut f);
        } else if ty.is_leaf() && n.name.trim().is_empty() {
            f.push(Finding::new(Severity::Error, "missing-name", n.id.clone(), format!("{} `{}` has no name", ty.label(), n.id), "set name = \"Chase\" (or a custom leaf)"));
        }
    }

    // ------------------------------------------------------------ structure: cycles, orphans
    let mut reach = BTreeSet::new();
    if let Some(&r) = index.get(t.root.as_str()) {
        let mut stack = vec![(r, vec![r])];
        while let Some((i, path)) = stack.pop() {
            if !reach.insert(i) {
                continue;
            }
            for c in &t.nodes[i].children {
                if let Some(&ci) = index.get(c.as_str()) {
                    if path.contains(&ci) {
                        f.push(Finding::new(Severity::Error, "cycle", t.nodes[i].id.clone(), format!("`{}` → `{c}` loops back to an ancestor", t.nodes[i].id), "trees can't contain cycles; use a repeater instead"));
                        continue;
                    }
                    let mut p2 = path.clone();
                    p2.push(ci);
                    stack.push((ci, p2));
                }
            }
        }
    }
    let mut parents: BTreeMap<&str, usize> = BTreeMap::new();
    for n in &t.nodes {
        for c in &n.children {
            *parents.entry(c.as_str()).or_default() += 1;
        }
    }
    for (i, n) in t.nodes.iter().enumerate() {
        if !reach.contains(&i) && index.contains_key(t.root.as_str()) {
            f.push(Finding::new(Severity::Warning, "orphan", n.id.clone(), format!("`{}` is not reachable from the root", n.id), "attach it under a composite or delete it"));
        }
        if parents.get(n.id.as_str()).copied().unwrap_or(0) > 1 {
            f.push(Finding::new(Severity::Warning, "shared-node", n.id.clone(), format!("`{}` has several parents — they share one running state", n.id), "duplicate the node with its own id per parent"));
        }
    }
    let has_cycle = f.iter().any(|x| x.kind == "cycle");

    // ------------------------------------------------------------ flow
    if !has_cycle && f.iter().all(|x| x.kind != "unknown-type" && x.kind != "missing-child") {
        let mut memo: BTreeMap<usize, Outcomes> = BTreeMap::new();
        for i in 0..t.nodes.len() {
            outcomes(t, i, &mut memo);
        }
        for (i, n) in t.nodes.iter().enumerate() {
            if !reach.contains(&i) {
                continue;
            }
            let kids: Vec<usize> = n.children.iter().filter_map(|c| index.get(c.as_str()).copied()).collect();
            match n.node_type() {
                Some(NodeType::Selector) => {
                    if let Some(pos) = kids.iter().position(|k| !memo[k].failure) {
                        for k in &kids[pos + 1..] {
                            f.push(Finding::new(Severity::Warning, "unreachable-child", t.nodes[*k].id.clone(), format!("never runs: `{}` before it in selector `{}` can't fail", t.nodes[kids[pos]].id, n.id), "a selector stops at the first child that doesn't fail — reorder (highest priority first, fallbacks like Patrol last)"));
                        }
                    }
                }
                Some(NodeType::Sequence) => {
                    if let Some(pos) = kids.iter().position(|k| !memo[k].success) {
                        for k in &kids[pos + 1..] {
                            f.push(Finding::new(Severity::Warning, "unreachable-child", t.nodes[*k].id.clone(), format!("never runs: `{}` before it in sequence `{}` can't succeed", t.nodes[kids[pos]].id, n.id), "a sequence only continues after a success — actions that never finish (Patrol, repeat forever) must be last"));
                        }
                    }
                }
                Some(NodeType::Parallel) => {
                    let all = n.policy.as_deref().unwrap_or("all") == "all";
                    for k in &kids {
                        let kn = &t.nodes[*k];
                        if kn.node_type() == Some(NodeType::Repeater) && kn.until.is_none() && kn.count.unwrap_or(0) == 0 {
                            f.push(Finding::new(
                                if all { Severity::Warning } else { Severity::Info },
                                "parallel-forever",
                                kn.id.clone(),
                                format!("repeater `{}` without an exit under parallel `{}` never finishes", kn.id, n.id),
                                if all { "with policy all the parallel can only end when a sibling fails — give the repeater count/until or use policy one" } else { "the parallel ends only through another child — fine for background loops, but make sure one can succeed" },
                            ));
                        }
                    }
                    let any_fail = kids.iter().any(|k| memo[k].failure);
                    let all_complete = kids.iter().all(|k| memo[k].success);
                    if all && !any_fail && !all_complete {
                        f.push(Finding::new(Severity::Warning, "never-completes", n.id.clone(), format!("parallel `{}` (policy all) can never finish", n.id), "no child can fail and not every child can succeed"));
                    }
                }
                Some(NodeType::Repeater) if n.until.is_none() && n.count.unwrap_or(0) == 0 => {
                    if i != index.get(t.root.as_str()).copied().unwrap_or(usize::MAX) {
                        f.push(Finding::new(Severity::Info, "repeat-forever", n.id.clone(), format!("repeater `{}` repeats forever", n.id), "intended for background loops; anything after it in a sequence never runs"));
                    }
                }
                Some(NodeType::Repeater) => {
                    if let Some(&k) = kids.first() {
                        let child = memo[&k];
                        let stuck = match n.until.as_deref() {
                            Some("success") => !child.success,
                            Some("failure") => !child.failure,
                            _ => !child.completes(),
                        };
                        if stuck {
                            f.push(Finding::new(Severity::Warning, "never-completes", n.id.clone(), format!("repeater `{}` can never finish: its child can't produce the result it waits for", n.id), "change until/count or the child"));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    finish(t, f, used)
}

fn finish(t: &TreeDef, mut f: Vec<Finding>, used: BTreeMap<String, String>) -> TreeReport {
    sort_findings(&mut f);
    f.dedup_by(|a, b| a.kind == b.kind && a.subject == b.subject && a.message == b.message);
    TreeReport { name: t.name.clone(), nodes: t.nodes.len(), findings: f, keys_used: used }
}

fn check_leaf(n: &super::NodeDef, ty: NodeType, keys: &BTreeMap<String, KeyType>, used: &mut BTreeMap<String, String>, f: &mut Vec<Finding>) {
    let want = if ty == NodeType::Action { LeafKind::Action } else { LeafKind::Condition };
    let Some(spec) = catalog::leaf(&n.name) else {
        let names: Vec<&str> = catalog::LEAVES.iter().filter(|l| l.kind == want).map(|l| l.name).collect();
        f.push(Finding::new(
            Severity::Error,
            if want == LeafKind::Action { "unknown-action" } else { "unknown-condition" },
            n.id.clone(),
            format!("unknown {} `{}`", ty.label(), n.name),
            format!("built-in: {} — or register a custom one with BTRegistry in C# and declare it as a custom node", names.join(", ")),
        ));
        return;
    };
    if spec.kind != want {
        f.push(Finding::new(Severity::Error, "leaf-kind", n.id.clone(), format!("`{}` is a{} {}, not a{} {}", spec.name, an(spec.kind), kind_label(spec.kind), an(want), kind_label(want)), format!("use type = \"{}\"", kind_label(spec.kind))));
    }
    for (k, _) in &n.args {
        if !spec.args.iter().any(|a| a.name == k) {
            f.push(Finding::new(Severity::Warning, "unknown-arg", n.id.clone(), format!("{} has no argument `{k}`", spec.name), format!("known: {}", spec.args.iter().map(|a| a.name).collect::<Vec<_>>().join(", "))));
        }
    }
    for a in spec.args {
        let v = n.args.get(a.name);
        let Some(v) = v else {
            if a.default.is_none() {
                f.push(Finding::new(Severity::Error, "missing-arg", n.id.clone(), format!("{} needs `{}`", spec.name, a.name), format!("add args = {{ {} = … }}", a.name)));
            } else if let ArgKind::Key(types) = a.kind {
                // default key names (target, last_seen) must exist with a usable type
                let key = a.default.unwrap_or_default();
                check_key(n, spec.name, a.name, key, types, keys, used, f);
            }
            continue;
        };
        match a.kind {
            ArgKind::Number { min, max } => match v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())) {
                Some(x) if x >= min && x <= max => {}
                Some(x) => f.push(Finding::new(Severity::Warning, "arg-range", n.id.clone(), format!("{}.{} = {x} is outside {min}..{max}", spec.name, a.name), "the runtime clamps it")),
                None => f.push(Finding::new(Severity::Error, "bad-arg", n.id.clone(), format!("{}.{} must be a number", spec.name, a.name), "e.g. 2.5")),
            },
            ArgKind::Bool => {
                if !v.is_boolean() && !matches!(v.as_str(), Some("true" | "false")) {
                    f.push(Finding::new(Severity::Error, "bad-arg", n.id.clone(), format!("{}.{} must be true or false", spec.name, a.name), ""));
                }
            }
            ArgKind::Text => {
                if !v.is_string() {
                    f.push(Finding::new(Severity::Error, "bad-arg", n.id.clone(), format!("{}.{} must be text", spec.name, a.name), ""));
                } else if spec.name == "CompareFloat" && a.name == "op" && !catalog::COMPARE_OPS.contains(&v.as_str().unwrap_or("")) {
                    f.push(Finding::new(Severity::Error, "bad-arg", n.id.clone(), format!("CompareFloat.op `{}` is unknown", v.as_str().unwrap_or("")), catalog::COMPARE_OPS.join(" ")));
                }
            }
            ArgKind::Key(types) => match v.as_str() {
                Some(key) => check_key(n, spec.name, a.name, key, types, keys, used, f),
                None => f.push(Finding::new(Severity::Error, "bad-arg", n.id.clone(), format!("{}.{} must be a blackboard key name", spec.name, a.name), "e.g. \"target\"")),
            },
        }
    }
    // keys a leaf reads implicitly
    let implicit: &[&str] = match spec.name {
        "CanSeeTarget" => &["can_see"],
        "CanHearTarget" => &["can_hear"],
        "HealthBelow" => &["health"],
        "Search" => &["has_last_seen"],
        _ => &[],
    };
    for k in implicit {
        if let Some(t) = keys.get(*k) {
            used.insert((*k).to_owned(), t.label().into());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_key(n: &super::NodeDef, leaf: &str, arg: &str, key: &str, types: &[KeyType], keys: &BTreeMap<String, KeyType>, used: &mut BTreeMap<String, String>, f: &mut Vec<Finding>) {
    match keys.get(key) {
        None => f.push(Finding::new(Severity::Error, "missing-key", n.id.clone(), format!("{leaf}.{arg} reads undeclared key `{key}`"), format!("declare it under [blackboard] ({key} = \"{}\")", types[0].label()))),
        Some(t) if !types.contains(t) => f.push(Finding::new(
            Severity::Error,
            "key-type",
            n.id.clone(),
            format!("{leaf}.{arg}: `{key}` is {} but needs {}", t.label(), types.iter().map(|t| t.label()).collect::<Vec<_>>().join(" or ")),
            "use a key of the right type",
        )),
        Some(t) => {
            used.insert(key.to_owned(), t.label().into());
        }
    }
}

fn an(k: LeafKind) -> &'static str {
    match k {
        LeafKind::Action => "n",
        LeafKind::Condition => "",
    }
}

fn kind_label(k: LeafKind) -> &'static str {
    match k {
        LeafKind::Action => "action",
        LeafKind::Condition => "condition",
    }
}

/// Possible results of node `i` (assumes no cycles).
pub fn outcomes(t: &TreeDef, i: usize, memo: &mut BTreeMap<usize, Outcomes>) -> Outcomes {
    if let Some(o) = memo.get(&i) {
        return *o;
    }
    memo.insert(i, Outcomes { success: true, failure: true }); // cycle guard
    let n = &t.nodes[i];
    let index = t.index();
    let kids: Vec<usize> = n.children.iter().filter_map(|c| index.get(c.as_str()).copied()).collect();
    let k: Vec<Outcomes> = kids.iter().map(|&c| outcomes(t, c, memo)).collect();
    let o = match n.node_type() {
        None => Outcomes { success: true, failure: true },
        Some(NodeType::Condition) => Outcomes { success: true, failure: true },
        Some(NodeType::Action) => match catalog::leaf(&n.name) {
            Some(s) => Outcomes { success: s.can_succeed, failure: s.can_fail },
            None => Outcomes { success: true, failure: true },
        },
        Some(NodeType::Selector) => Outcomes { success: k.iter().any(|c| c.success), failure: k.iter().all(|c| c.failure) },
        Some(NodeType::Sequence) => Outcomes { success: k.iter().all(|c| c.success), failure: k.iter().any(|c| c.failure) },
        Some(NodeType::Parallel) => {
            if n.policy.as_deref() == Some("one") {
                Outcomes { success: k.iter().any(|c| c.success), failure: k.iter().all(|c| c.failure) }
            } else {
                Outcomes { success: k.iter().all(|c| c.success), failure: k.iter().any(|c| c.failure) }
            }
        }
        // utility: the best child runs; fails when nothing scores above zero
        Some(NodeType::Utility) => Outcomes { success: k.iter().any(|c| c.success), failure: true },
        Some(NodeType::Inverter) => {
            let c = k.first().copied().unwrap_or_default();
            Outcomes { success: c.failure, failure: c.success }
        }
        Some(NodeType::Succeeder) => Outcomes { success: k.first().is_some_and(|c| c.completes()), failure: false },
        Some(NodeType::Repeater) => {
            let c = k.first().copied().unwrap_or_default();
            let done = match n.until.as_deref() {
                Some("success") => c.success,
                Some("failure") => c.failure,
                _ => n.count.unwrap_or(0) > 0 && c.completes(),
            };
            Outcomes { success: done, failure: false }
        }
        Some(NodeType::Cooldown) => {
            let c = k.first().copied().unwrap_or_default();
            Outcomes { success: c.success, failure: true }
        }
    };
    memo.insert(i, o);
    o
}

/// Leaf args as compact `k=v` text (for UIs).
pub fn args_text(args: &serde_json::Map<String, Value>) -> String {
    args.iter()
        .map(|(k, v)| match v {
            Value::String(s) => format!("{k}={s}"),
            other => format!("{k}={other}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}
