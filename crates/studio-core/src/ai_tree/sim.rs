//! Reference implementation of the tick semantics of `Game.Starter.AI` (BTNodes.cs), with
//! scripted leaves. Used by tests (the C# runtime follows the same rules) and by
//! `ai_tree_check {simulate}` so agents can dry-run a tree without Unity.
//!
//! Rules (one tick always starts at the root):
//! * **selector** — reactive by default: children are tried in order every tick; the first that
//!   returns Success/Running wins, and a different child that was running is aborted. With
//!   `reactive = false` it resumes at its running child. All fail → Failure.
//! * **sequence** — resumes at its running child, but first re-checks the *conditions* before it
//!   (guards: a lost target stops a running Chase). `reactive = true` re-runs every earlier
//!   child each tick. Failure stops it (aborting the running child); all succeed → Success.
//! * **parallel** — ticks every unfinished child; `all`: Failure on the first failure (others
//!   aborted), Success when all succeeded; `one`: Success on the first success, Failure when all
//!   failed. Results are kept until the parallel finishes.
//! * **utility** — scores each child (product of its considerations × weight); the highest score
//!   runs; a running child is replaced only by one scoring more than `current × (1 + hysteresis)`.
//!   Nothing above zero → Failure.
//! * **inverter** swaps Success/Failure; **succeeder** turns Failure into Success; Running passes.
//! * **repeater** — when the child finishes: `until` matched → Success; else count completions
//!   (`count` reached → Success); otherwise Running (the child restarts next tick). Forever when
//!   neither is set.
//! * **cooldown** — Failure while cooling down; otherwise ticks the child and, when it finishes,
//!   starts the cooldown (`seconds`).
//! * Aborting a node aborts its running descendants (actions stop moving).

use super::{NodeType, Status, TreeDef};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Scripted leaf results per tick (index = tick number; the last entry repeats).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Script {
    /// node id (or leaf name) → condition results.
    #[serde(default)]
    pub conditions: BTreeMap<String, Vec<bool>>,
    /// node id (or leaf name) → action results ("running", "success", "failure").
    #[serde(default)]
    pub actions: BTreeMap<String, Vec<Status>>,
    /// float/bool keys for utility considerations (bools as 0/1).
    #[serde(default)]
    pub values: BTreeMap<String, Vec<f64>>,
    /// Seconds per tick (default 1 / tick_rate).
    #[serde(default)]
    pub dt: Option<f64>,
    #[serde(default = "d_ticks")]
    pub ticks: usize,
}

fn d_ticks() -> usize {
    10
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TickTrace {
    pub tick: usize,
    pub root: Status,
    /// Nodes ticked this tick, in order, with their result.
    pub ticked: Vec<(String, Status)>,
    /// Nodes aborted this tick (preempted while running).
    pub aborted: Vec<String>,
    /// Deepest running path (root → leaf), empty when the root finished.
    pub running_path: Vec<String>,
}

#[derive(Default, Clone)]
struct NodeState {
    running: bool,
    /// selector / sequence / utility: index of the running child.
    current: Option<usize>,
    /// parallel: per-child results of the current run.
    results: Vec<Option<Status>>,
    /// repeater: completions so far.
    done: u32,
    /// cooldown: time when it is ready again.
    ready_at: f64,
    /// utility: score of the running child.
    score: f64,
}

pub struct Sim<'a> {
    t: &'a TreeDef,
    kids: Vec<Vec<usize>>,
    types: Vec<NodeType>,
    state: Vec<NodeState>,
    root: usize,
    time: f64,
    tick: usize,
    script: Script,
    ticked: Vec<(String, Status)>,
    aborted: Vec<String>,
}

impl<'a> Sim<'a> {
    pub fn new(t: &'a TreeDef, script: Script) -> Result<Self> {
        let index = t.index();
        let mut types = vec![];
        for n in &t.nodes {
            match n.node_type() {
                Some(ty) => types.push(ty),
                None => bail!("node `{}` has unknown type `{}`", n.id, n.kind),
            }
        }
        let kids: Vec<Vec<usize>> = t.nodes.iter().map(|n| n.children.iter().filter_map(|c| index.get(c.as_str()).copied()).collect()).collect();
        let Some(&root) = index.get(t.root.as_str()) else { bail!("root `{}` not found", t.root) };
        let report = super::validate::validate(t);
        if report.findings.iter().any(|f| f.kind == "cycle") {
            bail!("the tree has a cycle");
        }
        Ok(Self { t, kids, types, state: vec![NodeState::default(); t.nodes.len()], root, time: 0.0, tick: 0, script, ticked: vec![], aborted: vec![] })
    }

    fn dt(&self) -> f64 {
        self.script.dt.unwrap_or(1.0 / self.t.tick_rate.clamp(1.0, 60.0))
    }

    /// Run `script.ticks` ticks.
    pub fn run(mut self) -> Vec<TickTrace> {
        let n = self.script.ticks.min(10_000);
        (0..n).map(|_| self.step()).collect()
    }

    pub fn step(&mut self) -> TickTrace {
        self.ticked.clear();
        self.aborted.clear();
        let root = self.tick_node(self.root);
        let mut path = vec![];
        let mut at = self.root;
        while self.state[at].running {
            path.push(self.t.nodes[at].id.clone());
            let next = match self.types[at] {
                NodeType::Parallel => self.kids[at].iter().copied().find(|&c| self.state[c].running),
                NodeType::Selector | NodeType::Sequence | NodeType::Utility => self.state[at].current.and_then(|p| self.kids[at].get(p).copied()),
                _ => self.kids[at].first().copied(),
            };
            match next {
                Some(c) if self.state[c].running => at = c,
                _ => break,
            }
        }
        let tr = TickTrace { tick: self.tick, root, ticked: self.ticked.clone(), aborted: self.aborted.clone(), running_path: path };
        self.tick += 1;
        self.time += self.dt();
        tr
    }

    fn scripted<T: Clone>(map: &BTreeMap<String, Vec<T>>, id: &str, name: &str, tick: usize) -> Option<T> {
        let v = map.get(id).or_else(|| map.get(name))?;
        v.get(tick).or_else(|| v.last()).cloned()
    }

    fn value(&self, key: &str) -> f64 {
        self.script.values.get(key).and_then(|v| v.get(self.tick).or_else(|| v.last()).copied()).unwrap_or(0.0)
    }

    fn tick_node(&mut self, i: usize) -> Status {
        let s = self.tick_inner(i);
        self.state[i].running = s == Status::Running;
        self.ticked.push((self.t.nodes[i].id.clone(), s));
        s
    }

    fn abort(&mut self, i: usize) {
        if !self.state[i].running {
            return;
        }
        for c in self.kids[i].clone() {
            self.abort(c);
        }
        let keep_cooldown = self.state[i].ready_at;
        self.state[i] = NodeState { ready_at: keep_cooldown, ..NodeState::default() };
        self.aborted.push(self.t.nodes[i].id.clone());
    }

    fn tick_inner(&mut self, i: usize) -> Status {
        let t: &'a TreeDef = self.t;
        let n = &t.nodes[i];
        let kids = self.kids[i].clone();
        match self.types[i] {
            NodeType::Condition => {
                if Self::scripted(&self.script.conditions, &n.id, &n.name, self.tick).unwrap_or(false) {
                    Status::Success
                } else {
                    Status::Failure
                }
            }
            NodeType::Action => Self::scripted(&self.script.actions, &n.id, &n.name, self.tick).unwrap_or(Status::Success),
            NodeType::Selector => {
                let reactive = n.reactive();
                let start = if reactive { 0 } else { self.state[i].current.unwrap_or(0) };
                let prev = self.state[i].current;
                for (pos, &c) in kids.iter().enumerate().skip(start) {
                    let r = self.tick_node(c);
                    if r != Status::Failure {
                        if let Some(p) = prev {
                            if p != pos {
                                self.abort(kids[p]);
                            }
                        }
                        self.state[i].current = (r == Status::Running).then_some(pos);
                        return r;
                    }
                }
                self.state[i].current = None;
                Status::Failure
            }
            NodeType::Sequence => {
                let reactive = n.reactive();
                let prev = self.state[i].current;
                let start = if reactive { 0 } else { prev.unwrap_or(0) };
                // guards: resuming re-checks the conditions before the running child
                if let (false, Some(p)) = (reactive, prev) {
                    for &c in &kids[..p] {
                        if self.types[c] == NodeType::Condition && self.tick_node(c) == Status::Failure {
                            self.abort(kids[p]);
                            self.state[i].current = None;
                            return Status::Failure;
                        }
                    }
                }
                for (pos, &c) in kids.iter().enumerate().skip(start) {
                    let r = self.tick_node(c);
                    match r {
                        Status::Success => continue,
                        Status::Failure => {
                            if let Some(p) = prev {
                                if p > pos {
                                    self.abort(kids[p]);
                                }
                            }
                            self.state[i].current = None;
                            return Status::Failure;
                        }
                        Status::Running => {
                            if let Some(p) = prev {
                                if p != pos {
                                    self.abort(kids[p]);
                                }
                            }
                            self.state[i].current = Some(pos);
                            return Status::Running;
                        }
                    }
                }
                self.state[i].current = None;
                Status::Success
            }
            NodeType::Parallel => {
                let one = n.policy.as_deref() == Some("one");
                if self.state[i].results.len() != kids.len() {
                    self.state[i].results = vec![None; kids.len()];
                }
                for (pos, &c) in kids.iter().enumerate() {
                    if self.state[i].results[pos].is_some() {
                        continue;
                    }
                    let r = self.tick_node(c);
                    if r != Status::Running {
                        self.state[i].results[pos] = Some(r);
                    }
                }
                let res = self.state[i].results.clone();
                let any = |s: Status| res.iter().any(|r| *r == Some(s));
                let all = |s: Status| res.iter().all(|r| *r == Some(s));
                let out = if one {
                    if any(Status::Success) {
                        Some(Status::Success)
                    } else if all(Status::Failure) {
                        Some(Status::Failure)
                    } else {
                        None
                    }
                } else if any(Status::Failure) {
                    Some(Status::Failure)
                } else if all(Status::Success) {
                    Some(Status::Success)
                } else {
                    None
                };
                match out {
                    Some(s) => {
                        for &c in &kids {
                            self.abort(c);
                        }
                        self.state[i].results.clear();
                        s
                    }
                    None => Status::Running,
                }
            }
            NodeType::Utility => {
                let hyst = n.hysteresis.unwrap_or(0.1).max(0.0);
                let scores: Vec<f64> = kids
                    .iter()
                    .map(|&c| {
                        let cn = &t.nodes[c];
                        cn.considerations.iter().fold(1.0, |acc, k| acc * k.evaluate(self.value(&k.key)))
                    })
                    .collect();
                let (best, best_score) = scores.iter().enumerate().fold((None, 0.0f64), |(bi, bs), (i, &s)| if s > bs { (Some(i), s) } else { (bi, bs) });
                let current = self.state[i].current.filter(|&c| self.state[kids[c]].running);
                let pick = match (current, best) {
                    (Some(c), Some(b)) if b != c && best_score <= scores[c] * (1.0 + hyst) && scores[c] > 0.0 => Some(c),
                    (_, b) => b,
                };
                let Some(p) = pick else {
                    if let Some(c) = current {
                        self.abort(kids[c]);
                    }
                    self.state[i].current = None;
                    return Status::Failure;
                };
                if let Some(c) = current {
                    if c != p {
                        self.abort(kids[c]);
                    }
                }
                let r = self.tick_node(kids[p]);
                self.state[i].current = (r == Status::Running).then_some(p);
                self.state[i].score = scores[p];
                r
            }
            NodeType::Inverter => match kids.first().map(|&c| self.tick_node(c)) {
                Some(Status::Success) => Status::Failure,
                Some(Status::Failure) => Status::Success,
                _ => Status::Running,
            },
            NodeType::Succeeder => match kids.first().map(|&c| self.tick_node(c)) {
                Some(Status::Running) => Status::Running,
                _ => Status::Success,
            },
            NodeType::Repeater => {
                let Some(&c) = kids.first() else { return Status::Success };
                let r = self.tick_node(c);
                if r == Status::Running {
                    return Status::Running;
                }
                match n.until.as_deref() {
                    Some("success") if r == Status::Success => {
                        self.state[i].done = 0;
                        return Status::Success;
                    }
                    Some("failure") if r == Status::Failure => {
                        self.state[i].done = 0;
                        return Status::Success;
                    }
                    _ => {}
                }
                self.state[i].done += 1;
                let count = n.count.unwrap_or(0);
                if n.until.is_none() && count > 0 && self.state[i].done >= count {
                    self.state[i].done = 0;
                    return Status::Success;
                }
                Status::Running
            }
            NodeType::Cooldown => {
                if self.time + 1e-9 < self.state[i].ready_at {
                    return Status::Failure;
                }
                let Some(&c) = kids.first() else { return Status::Failure };
                let r = self.tick_node(c);
                if r != Status::Running {
                    self.state[i].ready_at = self.time + n.seconds.unwrap_or(0.0).max(0.0);
                }
                r
            }
        }
    }
}

/// Convenience: run a script over a tree.
pub fn simulate(t: &TreeDef, script: Script) -> Result<Vec<TickTrace>> {
    Ok(Sim::new(t, script)?.run())
}
