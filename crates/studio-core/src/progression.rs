//! Quest & progression graph (`Design/progression.toml`) and its analyzer
//! (`progression_check`, the Progression panel).
//!
//! The model is declarative: areas and the connections / gates between them (keyed by items,
//! abilities, flags or finished quests), items (consumable, missable, collectible), abilities,
//! flags and quests (`requires`, `consumes`, `rewards`, `unlocks`, `main`). The analyzer runs a
//! monotonic "what can a player get, in which wave" fixpoint from the start area and reports:
//!
//! * `unknown-ref` / `duplicate-id` — broken references,
//! * `unreachable` — areas, quests, items, abilities nobody can get to (with what blocks them),
//! * `cycle` — circular requirements (A needs B needs A),
//! * `softlock` — a consumable used up by more gates/quests than there are copies, a missable
//!   item the main path needs, or a one-way connection into a region whose exits need things
//!   only obtainable outside it,
//! * `unused-reward` — rewards nothing requires (mark cosmetic ones `collectible = true`),
//!
//! plus a deterministic **critical path** to the goal and the **ability-gate order**
//! ("metroidvania" order: which ability opens which gates, wave by wave).

use crate::narrative::graph::{sort_findings, Finding, Graph, Severity};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

pub const MODEL_FILE: &str = "Design/progression.toml";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Model {
    /// Starting area id (default: the first area).
    pub start: Option<String>,
    /// What "finishing the game" means (`quest:final_boss`); default: the last `main` quest.
    pub goal: Option<String>,
    pub areas: Vec<Area>,
    pub connections: Vec<Connection>,
    /// Named connections (doors, ledges, locked bridges) — same fields as `connections`.
    pub gates: Vec<Connection>,
    pub items: Vec<Thing>,
    pub abilities: Vec<Thing>,
    pub flags: Vec<Thing>,
    pub quests: Vec<Quest>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Area {
    pub id: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Connection {
    pub id: Option<String>,
    pub from: String,
    pub to: String,
    pub requires: Vec<String>,
    /// Items used up when passing (a key that stays in the door).
    pub consumes: Vec<String>,
    /// Only `from → to` (a drop, a collapsing bridge).
    pub one_way: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Thing {
    pub id: String,
    pub name: Option<String>,
    /// Area where it can be picked up / learned (else only from quest rewards).
    pub found_in: Option<String>,
    pub consumable: bool,
    /// Can be permanently missed (time-limited, destroyed with an area…).
    pub missable: bool,
    /// Cosmetic / completion item — never reported as an unused reward.
    pub collectible: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Quest {
    pub id: String,
    pub name: Option<String>,
    /// Where the quest is given / completed (must be reachable).
    pub area: Option<String>,
    pub requires: Vec<String>,
    pub consumes: Vec<String>,
    pub rewards: Vec<String>,
    /// Sugar: the listed quests require this one.
    pub unlocks: Vec<String>,
    /// On the main path (unreachable main quests are errors).
    pub main: bool,
    pub missable: bool,
}

/// A typed reference: `item:lantern`, `ability:dash`, `flag:met_elder`, `quest:intro`, `area:cave`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Ref {
    pub kind: &'static str,
    pub id: String,
}

impl Ref {
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }
}

impl std::fmt::Display for Ref {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.kind, self.id)
    }
}

const KINDS: &[&str] = &["area", "item", "ability", "flag", "quest"];

/// Ordering inside a wave: reach the area, do the quest, then what it gives.
fn kind_rank(k: &str) -> usize {
    ["area", "quest", "item", "ability", "flag"].iter().position(|x| *x == k).unwrap_or(9)
}

impl Model {
    pub fn load(root: &Path) -> Result<Option<Model>> {
        let p = root.join(MODEL_FILE);
        if !p.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&p).with_context(|| format!("reading {MODEL_FILE}"))?;
        Ok(Some(Self::parse(&text)?))
    }

    pub fn parse(text: &str) -> Result<Model> {
        toml::from_str(text).with_context(|| format!("{MODEL_FILE} is not valid (see docs/narrative.md for the format)"))
    }

    fn all_connections(&self) -> impl Iterator<Item = &Connection> {
        self.connections.iter().chain(self.gates.iter())
    }

    fn decl_index(&self) -> BTreeMap<Ref, usize> {
        let mut m = BTreeMap::new();
        let mut n = 0;
        let mut add = |kind: &'static str, id: &str, m: &mut BTreeMap<Ref, usize>| {
            m.entry(Ref { kind, id: id.to_owned() }).or_insert_with(|| {
                n += 1;
                n
            });
        };
        for a in &self.areas {
            add("area", &a.id, &mut m);
        }
        for t in &self.items {
            add("item", &t.id, &mut m);
        }
        for t in &self.abilities {
            add("ability", &t.id, &mut m);
        }
        for t in &self.flags {
            add("flag", &t.id, &mut m);
        }
        for q in &self.quests {
            add("quest", &q.id, &mut m);
        }
        m
    }

    /// Resolve `kind:id` or a bare id (must be unique across kinds).
    pub fn resolve(&self, s: &str) -> std::result::Result<Ref, String> {
        let s = s.trim();
        let idx = self.decl_index();
        if let Some((k, id)) = s.split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            let kind = KINDS.iter().copied().find(|x| *x == k).ok_or_else(|| format!("`{s}`: unknown kind `{k}` (use item:, ability:, flag:, quest: or area:)"))?;
            let r = Ref { kind, id: id.trim().to_owned() };
            return if idx.contains_key(&r) { Ok(r) } else { Err(format!("`{s}` is not declared")) };
        }
        let hits: Vec<Ref> = idx.keys().filter(|r| r.id == s && r.kind != "area").cloned().collect();
        match hits.len() {
            1 => Ok(hits[0].clone()),
            0 => Err(format!("`{s}` is not declared as an item, ability, flag or quest")),
            _ => Err(format!("`{s}` is ambiguous ({}) — write it as kind:id", hits.iter().map(Ref::key).collect::<Vec<_>>().join(", "))),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub wave: usize,
    /// `area:village`, `item:lantern`, …
    pub what: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AbilityGate {
    pub ability: String,
    pub wave: usize,
    pub found_in: Option<String>,
    /// Connections / gates it opens (`from → to`).
    pub opens: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressionReport {
    pub findings: Vec<Finding>,
    pub goal: Option<String>,
    pub goal_reachable: bool,
    pub critical_path: Vec<Step>,
    pub ability_order: Vec<AbilityGate>,
    /// Everything obtainable, with the wave it becomes available in.
    pub waves: BTreeMap<String, usize>,
    pub graph: Graph,
}

/// A connection with its resolved `requires` and `consumes`.
type ConnRefs = (Connection, Vec<Ref>, Vec<Ref>);
/// A quest with its resolved `requires` (incl. `unlocks` sugar), `consumes` and `rewards`.
type QuestRefs = (Quest, Vec<Ref>, Vec<Ref>, Vec<Ref>);

/// Resolved model: every requirement turned into refs (unknown ones reported once).
struct Resolved {
    start: Option<String>,
    conns: Vec<ConnRefs>,
    quests: Vec<QuestRefs>,
    things: Vec<(Ref, Thing)>,
}

fn resolve_all(m: &Model, f: &mut Vec<Finding>) -> Resolved {
    let mut seen: BTreeSet<Ref> = BTreeSet::new();
    let mut dup = |kind: &'static str, id: &str, f: &mut Vec<Finding>| {
        if id.trim().is_empty() {
            f.push(Finding::new(Severity::Error, "unknown-ref", kind, format!("a {kind} has an empty id"), "Give every entry an id."));
        } else if !seen.insert(Ref { kind, id: id.into() }) {
            f.push(Finding::new(Severity::Error, "duplicate-id", format!("{kind}:{id}"), format!("{kind} `{id}` is declared twice"), "Ids must be unique per kind."));
        }
    };
    for a in &m.areas {
        dup("area", &a.id, f);
    }
    for (k, list) in [("item", &m.items), ("ability", &m.abilities), ("flag", &m.flags)] {
        for t in list {
            dup(k, &t.id, f);
        }
    }
    for q in &m.quests {
        dup("quest", &q.id, f);
    }
    let area_ok = |a: &str| m.areas.iter().any(|x| x.id == a);
    let refs = |list: &[String], subject: &str, f: &mut Vec<Finding>| -> Vec<Ref> {
        let mut out = vec![];
        for s in list {
            match m.resolve(s) {
                Ok(r) => out.push(r),
                Err(e) => {
                    f.push(Finding::new(Severity::Error, "unknown-ref", subject.to_owned(), e, "Declare it in Design/progression.toml or fix the spelling."));
                    // An unresolved prerequisite must remain impossible to obtain in the fixpoint.
                    out.push(Ref { kind: "unresolved", id: s.trim().to_owned() });
                }
            }
        }
        out
    };
    let start = m.start.clone().or_else(|| m.areas.first().map(|a| a.id.clone()));
    match &start {
        None => f.push(Finding::new(Severity::Error, "unknown-ref", "start", "no areas declared", "Add at least one [[areas]] entry and set start = \"…\".")),
        Some(s) if !area_ok(s) => f.push(Finding::new(Severity::Error, "unknown-ref", "start", format!("start area `{s}` is not declared"), "Fix `start` or add the area.")),
        _ => {}
    }
    let mut conns = vec![];
    for c in m.all_connections() {
        let subj = c.id.clone().map(|i| format!("gate:{i}")).unwrap_or_else(|| format!("area:{}", c.from));
        let areas_exist = [&c.from, &c.to].into_iter().all(|a| area_ok(a));
        for a in [&c.from, &c.to] {
            if !area_ok(a) {
                f.push(Finding::new(Severity::Error, "unknown-ref", subj.clone(), format!("connection {} → {}: area `{a}` is not declared", c.from, c.to), "Declare the area or fix the connection."));
            }
        }
        let mut req = refs(&c.requires, &subj, f);
        let con = refs(&c.consumes, &subj, f);
        req.extend(con.iter().filter(|r| r.kind == "unresolved").cloned());
        if areas_exist {
            conns.push((c.clone(), req, con));
        }
    }
    let mut quests = vec![];
    for q in &m.quests {
        let subj = format!("quest:{}", q.id);
        if let Some(a) = &q.area {
            if !area_ok(a) {
                f.push(Finding::new(Severity::Error, "unknown-ref", subj.clone(), format!("quest `{}` is in undeclared area `{a}`", q.id), "Declare the area or fix `area`."));
            }
        }
        let mut req = refs(&q.requires, &subj, f);
        // `unlocks` on other quests become requirements here
        for other in &m.quests {
            if other.unlocks.iter().any(|u| m.resolve(u).ok().is_some_and(|r| r.kind == "quest" && r.id == q.id)) {
                let r = Ref { kind: "quest", id: other.id.clone() };
                if !req.contains(&r) {
                    req.push(r);
                }
            }
        }
        let _ = refs(&q.unlocks, &subj, f); // report unknown unlock targets
        let con = refs(&q.consumes, &subj, f);
        req.extend(con.iter().filter(|r| r.kind == "unresolved").cloned());
        let mut rew = refs(&q.rewards, &subj, f);
        rew.retain(|r| r.kind != "unresolved");
        quests.push((q.clone(), req, con, rew));
    }
    let mut things = vec![];
    for (k, list) in [("item", &m.items), ("ability", &m.abilities), ("flag", &m.flags)] {
        for t in list {
            if let Some(a) = &t.found_in {
                if !area_ok(a) {
                    f.push(Finding::new(Severity::Error, "unknown-ref", format!("{k}:{}", t.id), format!("{k} `{}` is found in undeclared area `{a}`", t.id), "Declare the area or fix `found_in`."));
                }
            }
            things.push((Ref { kind: k, id: t.id.clone() }, t.clone()));
        }
    }
    Resolved { start, conns, quests, things }
}

/// Monotonic fixpoint: what a player can obtain from `start` holding `inventory`, and in which
/// wave. Also the connection that first reached each area (parent pointer).
struct Run {
    wave: BTreeMap<Ref, usize>,
    via: BTreeMap<String, usize>, // area → index into conns
}

fn run(r: &Resolved, start: &str, inventory: &BTreeSet<Ref>) -> Run {
    let mut wave: BTreeMap<Ref, usize> = BTreeMap::new();
    for i in inventory {
        wave.insert(i.clone(), 0);
    }
    wave.insert(Ref { kind: "area", id: start.to_owned() }, 0);
    let mut via = BTreeMap::new();
    let has = |w: &BTreeMap<Ref, usize>, x: &Ref| w.contains_key(x);
    for w in 1..10_000 {
        let mut new: Vec<(Ref, Option<usize>)> = vec![];
        for (ci, (c, req, _)) in r.conns.iter().enumerate() {
            let ok = req.iter().all(|x| has(&wave, x));
            if !ok {
                continue;
            }
            let from = Ref { kind: "area", id: c.from.clone() };
            let to = Ref { kind: "area", id: c.to.clone() };
            if has(&wave, &from) && !has(&wave, &to) {
                new.push((to.clone(), Some(ci)));
            }
            if !c.one_way && has(&wave, &to) && !has(&wave, &from) {
                new.push((from, Some(ci)));
            }
        }
        for (t, th) in &r.things {
            if let Some(a) = &th.found_in {
                if !has(&wave, t) && has(&wave, &Ref { kind: "area", id: a.clone() }) {
                    new.push((t.clone(), None));
                }
            }
        }
        for (q, req, _, rew) in &r.quests {
            let qr = Ref { kind: "quest", id: q.id.clone() };
            if has(&wave, &qr) {
                continue;
            }
            let area_ok = q.area.as_ref().map(|a| has(&wave, &Ref { kind: "area", id: a.clone() })).unwrap_or(true);
            if area_ok && req.iter().all(|x| has(&wave, x)) {
                new.push((qr, None));
                for x in rew {
                    if !has(&wave, x) {
                        new.push((x.clone(), None));
                    }
                }
            }
        }
        if new.is_empty() {
            break;
        }
        for (x, c) in new {
            if let std::collections::btree_map::Entry::Vacant(e) = wave.entry(x) {
                if let (Some(ci), "area") = (c, e.key().kind) {
                    via.insert(e.key().id.clone(), ci);
                }
                e.insert(w);
            }
        }
    }
    Run { wave, via }
}

fn label(m: &Model, r: &Ref) -> String {
    let name = match r.kind {
        "area" => m.areas.iter().find(|a| a.id == r.id).and_then(|a| a.name.clone()),
        "item" => m.items.iter().find(|a| a.id == r.id).and_then(|a| a.name.clone()),
        "ability" => m.abilities.iter().find(|a| a.id == r.id).and_then(|a| a.name.clone()),
        "flag" => m.flags.iter().find(|a| a.id == r.id).and_then(|a| a.name.clone()),
        "quest" => m.quests.iter().find(|a| a.id == r.id).and_then(|a| a.name.clone()),
        _ => None,
    };
    name.unwrap_or_else(|| r.id.clone())
}

/// What stands between the player and `x` in a run (missing direct requirements).
fn blockers(r: &Resolved, run: &Run, x: &Ref) -> Vec<String> {
    let has = |y: &Ref| run.wave.contains_key(y);
    let mut out: BTreeSet<String> = BTreeSet::new();
    match x.kind {
        "area" => {
            for (c, req, _) in &r.conns {
                let into = c.to == x.id || (!c.one_way && c.from == x.id);
                if !into {
                    continue;
                }
                let other = if c.to == x.id { &c.from } else { &c.to };
                if !has(&Ref { kind: "area", id: other.clone() }) {
                    out.insert(format!("area:{other}"));
                }
                out.extend(req.iter().filter(|q| !has(q)).map(Ref::key));
            }
            if out.is_empty() {
                out.insert("no connection leads here".into());
            }
        }
        "quest" => {
            if let Some((q, req, _, _)) = r.quests.iter().find(|q| q.0.id == x.id) {
                if let Some(a) = &q.area {
                    if !has(&Ref { kind: "area", id: a.clone() }) {
                        out.insert(format!("area:{a}"));
                    }
                }
                out.extend(req.iter().filter(|q| !has(q)).map(Ref::key));
            }
        }
        _ => {
            if let Some((_, t)) = r.things.iter().find(|(t, _)| t == x) {
                if let Some(a) = &t.found_in {
                    out.insert(format!("area:{a}"));
                }
            }
            for (q, _, _, rew) in &r.quests {
                if rew.contains(x) {
                    out.insert(format!("quest:{}", q.id));
                }
            }
            if out.is_empty() {
                out.insert("nothing provides it (no found_in, no quest reward)".into());
            }
        }
    }
    out.into_iter().collect()
}

/// Prerequisite edges among refs (for cycle search): x → what x needs.
fn prereqs(r: &Resolved, x: &Ref) -> Vec<Ref> {
    let mut out = vec![];
    match x.kind {
        "area" => {
            for (c, req, _) in &r.conns {
                if c.to == x.id {
                    out.push(Ref { kind: "area", id: c.from.clone() });
                    out.extend(req.iter().cloned());
                } else if !c.one_way && c.from == x.id {
                    out.push(Ref { kind: "area", id: c.to.clone() });
                    out.extend(req.iter().cloned());
                }
            }
        }
        "quest" => {
            if let Some((q, req, _, _)) = r.quests.iter().find(|q| q.0.id == x.id) {
                if let Some(a) = &q.area {
                    out.push(Ref { kind: "area", id: a.clone() });
                }
                out.extend(req.iter().cloned());
            }
        }
        _ => {
            if let Some((_, t)) = r.things.iter().find(|(t, _)| t == x) {
                if let Some(a) = &t.found_in {
                    out.push(Ref { kind: "area", id: a.clone() });
                }
            }
            for (q, _, _, rew) in &r.quests {
                if rew.contains(x) {
                    out.push(Ref { kind: "quest", id: q.id.clone() });
                }
            }
        }
    }
    out
}

/// Simple cycles among the unobtainable refs (one representative cycle per strongly connected
/// component), each as a path `a → b → … → a`.
fn cycles(r: &Resolved, blocked: &BTreeSet<Ref>) -> Vec<Vec<Ref>> {
    // Tarjan SCC
    struct T<'a> {
        idx: BTreeMap<&'a Ref, usize>,
        low: BTreeMap<&'a Ref, usize>,
        on: BTreeSet<&'a Ref>,
        stack: Vec<&'a Ref>,
        n: usize,
        out: Vec<Vec<&'a Ref>>,
    }
    let edges: BTreeMap<&Ref, Vec<&Ref>> = blocked.iter().map(|x| (x, prereqs(r, x).into_iter().filter_map(|p| blocked.get(&p)).collect())).collect();
    fn visit<'a>(v: &'a Ref, e: &BTreeMap<&'a Ref, Vec<&'a Ref>>, t: &mut T<'a>) {
        t.idx.insert(v, t.n);
        t.low.insert(v, t.n);
        t.n += 1;
        t.stack.push(v);
        t.on.insert(v);
        for w in e.get(v).cloned().unwrap_or_default() {
            if !t.idx.contains_key(w) {
                visit(w, e, t);
                let lw = t.low[w];
                let lv = t.low.get_mut(v).unwrap();
                *lv = (*lv).min(lw);
            } else if t.on.contains(w) {
                let iw = t.idx[w];
                let lv = t.low.get_mut(v).unwrap();
                *lv = (*lv).min(iw);
            }
        }
        if t.low[v] == t.idx[v] {
            let mut comp = vec![];
            while let Some(w) = t.stack.pop() {
                t.on.remove(w);
                comp.push(w);
                if w == v {
                    break;
                }
            }
            t.out.push(comp);
        }
    }
    let mut t = T { idx: BTreeMap::new(), low: BTreeMap::new(), on: BTreeSet::new(), stack: vec![], n: 0, out: vec![] };
    for v in blocked {
        if !t.idx.contains_key(v) {
            visit(v, &edges, &mut t);
        }
    }
    let mut out = vec![];
    for comp in t.out {
        let set: BTreeSet<&Ref> = comp.iter().copied().collect();
        let self_loop = comp.len() == 1 && edges.get(comp[0]).is_some_and(|e| e.contains(&comp[0]));
        if comp.len() < 2 && !self_loop {
            continue;
        }
        // a concrete cycle: BFS back to the smallest node, staying inside the component
        let start = *set.iter().next().unwrap();
        let mut prev: BTreeMap<&Ref, &Ref> = BTreeMap::new();
        let mut q = VecDeque::from([start]);
        let mut found = None;
        'bfs: while let Some(v) = q.pop_front() {
            for w in edges.get(v).cloned().unwrap_or_default() {
                if !set.contains(w) {
                    continue;
                }
                if w == start {
                    found = Some(v);
                    break 'bfs;
                }
                if !prev.contains_key(w) {
                    prev.insert(w, v);
                    q.push_back(w);
                }
            }
        }
        if let Some(mut v) = found {
            let mut path = vec![start.clone()];
            let mut back = vec![];
            while v != start {
                back.push(v.clone());
                v = prev[v];
            }
            back.reverse();
            path.extend(back);
            path.push(start.clone());
            out.push(path);
        }
    }
    out
}

pub fn analyze(m: &Model) -> ProgressionReport {
    let mut f: Vec<Finding> = vec![];
    let r = resolve_all(m, &mut f);
    let mut rep = ProgressionReport::default();
    let Some(start) = r.start.clone().filter(|s| m.areas.iter().any(|a| a.id == *s)) else {
        sort_findings(&mut f);
        rep.findings = f;
        return rep;
    };
    let main = run(&r, &start, &BTreeSet::new());
    let decl = m.decl_index();
    rep.waves = main.wave.iter().map(|(k, v)| (k.key(), *v)).collect();
    let goal = match m.goal.as_deref() {
        Some(g) => m.resolve(g).ok().or_else(|| m.resolve(&format!("quest:{g}")).ok()),
        None => m.quests.iter().rev().find(|q| q.main).map(|q| Ref { kind: "quest", id: q.id.clone() }),
    };
    if let Some(g) = &m.goal {
        if goal.is_none() {
            f.push(Finding::new(Severity::Error, "unknown-ref", "goal", format!("goal `{g}` is not declared"), "Point `goal` at a quest (quest:id)."));
        }
    }
    rep.goal = goal.as_ref().map(Ref::key);
    rep.goal_reachable = goal.as_ref().is_some_and(|g| main.wave.contains_key(g));

    // unreachable
    let mut blocked: BTreeSet<Ref> = BTreeSet::new();
    for x in decl.keys() {
        if main.wave.contains_key(x) {
            continue;
        }
        if x.kind == "flag" && !r.quests.iter().any(|q| q.3.contains(x)) && !r.things.iter().any(|(t, th)| t == x && th.found_in.is_some()) {
            // flags set by game code only (no provider in the model) are not "unreachable"
            continue;
        }
        blocked.insert(x.clone());
        let is_main = (x.kind == "quest" && m.quests.iter().any(|q| q.id == x.id && q.main)) || goal.as_ref() == Some(x);
        let b = blockers(&r, &main, x);
        f.push(Finding::new(
            if is_main { Severity::Error } else { Severity::Warning },
            "unreachable",
            x.key(),
            format!("{} `{}` can never be reached — blocked by: {}", x.kind, label(m, x), b.join(", ")),
            "Add a connection, a found_in area or a quest reward that provides what's missing (or remove the requirement).",
        ));
    }
    for cyc in cycles(&r, &blocked) {
        let path = cyc.iter().map(Ref::key).collect::<Vec<_>>().join(" → ");
        f.push(Finding::new(Severity::Error, "cycle", cyc[0].key(), format!("circular requirement: {path}"), "Break the loop: make one of them obtainable without the others (another source, or drop a requirement)."));
    }

    // critical path (backward closure from the goal along the earliest providers)
    if let (Some(g), true) = (&goal, rep.goal_reachable) {
        let w = |x: &Ref| main.wave.get(x).copied().unwrap_or(usize::MAX);
        let mut need: BTreeSet<Ref> = BTreeSet::new();
        let mut work = vec![g.clone()];
        while let Some(x) = work.pop() {
            if !need.insert(x.clone()) {
                continue;
            }
            let add = |y: Ref, work: &mut Vec<Ref>| {
                if main.wave.contains_key(&y) {
                    work.push(y);
                }
            };
            match x.kind {
                "area" => {
                    if let Some(&ci) = main.via.get(&x.id) {
                        let (c, req, _) = &r.conns[ci];
                        let other = if c.to == x.id { &c.from } else { &c.to };
                        add(Ref { kind: "area", id: other.clone() }, &mut work);
                        for q in req {
                            add(q.clone(), &mut work);
                        }
                    }
                }
                "quest" => {
                    if let Some((q, req, _, _)) = r.quests.iter().find(|q| q.0.id == x.id) {
                        if let Some(a) = &q.area {
                            add(Ref { kind: "area", id: a.clone() }, &mut work);
                        }
                        for y in req {
                            add(y.clone(), &mut work);
                        }
                    }
                }
                _ => {
                    // earliest provider
                    let mut providers: Vec<Ref> = vec![];
                    if let Some((_, t)) = r.things.iter().find(|(t, _)| *t == x) {
                        if let Some(a) = &t.found_in {
                            providers.push(Ref { kind: "area", id: a.clone() });
                        }
                    }
                    for (q, _, _, rew) in &r.quests {
                        if rew.contains(&x) {
                            providers.push(Ref { kind: "quest", id: q.id.clone() });
                        }
                    }
                    if let Some(p) = providers.into_iter().filter(|p| main.wave.contains_key(p)).min_by_key(|p| (w(p), kind_rank(p.kind), decl.get(p).copied().unwrap_or(0))) {
                        add(p, &mut work);
                    }
                }
            }
        }
        let mut steps: Vec<&Ref> = need.iter().collect();
        steps.sort_by_key(|x| (w(x), kind_rank(x.kind), decl.get(*x).copied().unwrap_or(0)));
        rep.critical_path = steps
            .into_iter()
            .map(|x| {
                let verb = match x.kind {
                    "area" => "Reach",
                    "item" => "Get",
                    "ability" => "Learn",
                    "flag" => "Set",
                    _ => "Complete",
                };
                let mut text = format!("{verb} {} `{}`", x.kind, label(m, x));
                if let Some((_, t)) = r.things.iter().find(|(t, _)| t == x) {
                    if let Some(a) = &t.found_in {
                        text.push_str(&format!(" (in {a})"));
                    }
                }
                Step { wave: w(x), what: x.key(), text }
            })
            .collect();
    }

    // ability-gate order
    let mut abil: Vec<&(Ref, Thing)> = r.things.iter().filter(|(t, _)| t.kind == "ability").collect();
    abil.sort_by_key(|(t, _)| (main.wave.get(t).copied().unwrap_or(usize::MAX), decl.get(t).copied().unwrap_or(0)));
    for (t, th) in abil {
        let opens: Vec<String> = r.conns.iter().filter(|(_, req, _)| req.contains(t)).map(|(c, _, _)| format!("{} → {}{}", c.from, c.to, c.id.as_ref().map(|i| format!(" ({i})")).unwrap_or_default())).collect();
        rep.ability_order.push(AbilityGate { ability: t.id.clone(), wave: main.wave.get(t).copied().unwrap_or(usize::MAX), found_in: th.found_in.clone(), opens });
    }

    // soft-locks: consumables
    let consumable = |x: &Ref| r.things.iter().any(|(t, th)| t == x && th.consumable) || r.conns.iter().any(|c| c.2.contains(x)) || r.quests.iter().any(|q| q.2.contains(x));
    for (t, th) in &r.things {
        if t.kind != "item" || !consumable(t) {
            continue;
        }
        let sources = usize::from(th.found_in.is_some()) + r.quests.iter().filter(|q| q.3.contains(t)).count();
        let mut consumers: Vec<String> = r.conns.iter().filter(|c| c.2.contains(t)).map(|(c, _, _)| format!("{} → {}", c.from, c.to)).collect();
        consumers.extend(r.quests.iter().filter(|q| q.2.contains(t)).map(|q| format!("quest:{}", q.0.id)));
        let requirers: Vec<String> = r.conns.iter().filter(|c| c.1.contains(t) && !c.2.contains(t)).map(|(c, _, _)| format!("{} → {}", c.from, c.to)).chain(r.quests.iter().filter(|q| q.1.contains(t) && !q.2.contains(t)).map(|q| format!("quest:{}", q.0.id))).collect();
        if consumers.len() > sources {
            f.push(Finding::new(
                Severity::Error,
                "softlock",
                t.key(),
                format!("`{}` is used up by {} ({}) but only {sources} can be obtained — spending it on one blocks the others", label(m, t), consumers.len(), consumers.join(", ")),
                "Add more copies (found_in / quest rewards), make one use non-consuming, or mark the item reusable.",
            ));
        } else if !consumers.is_empty() && !requirers.is_empty() && sources <= consumers.len() {
            f.push(Finding::new(
                Severity::Warning,
                "softlock",
                t.key(),
                format!("`{}` is used up by {} but still required by {} — doing them in that order soft-locks", label(m, t), consumers.join(", "), requirers.join(", ")),
                "Require it before it can be consumed, or give a second copy.",
            ));
        }
    }
    // soft-locks: missable things the main path needs
    let crit: BTreeSet<&str> = rep.critical_path.iter().map(|s| s.what.as_str()).collect();
    for (t, th) in &r.things {
        let from_missable_quest = r.quests.iter().any(|q| q.0.missable && q.3.contains(t));
        if (th.missable || from_missable_quest) && crit.contains(t.key().as_str()) {
            f.push(Finding::new(Severity::Error, "softlock", t.key(), format!("`{}` can be missed but the main path needs it", label(m, t)), "Make it unmissable, add a second source, or take it off the critical path."));
        }
    }
    // soft-locks: one-way connections into regions with no way out
    for (ci, (c, req, _)) in r.conns.iter().enumerate() {
        if !c.one_way || !main.wave.contains_key(&Ref { kind: "area", id: c.from.clone() }) {
            continue;
        }
        // minimal inventory: this connection's requirements + those along the path that first reached `from`
        let mut inv: BTreeSet<Ref> = req.iter().cloned().collect();
        let mut a = c.from.clone();
        let mut guard = 0;
        while let Some(&pi) = main.via.get(&a) {
            let (pc, preq, _) = &r.conns[pi];
            inv.extend(preq.iter().cloned());
            a = if pc.to == a { pc.from.clone() } else { pc.to.clone() };
            guard += 1;
            if guard > r.conns.len() {
                break;
            }
        }
        let sub = run(&Resolved { start: None, conns: r.conns.iter().enumerate().filter(|(i, _)| *i != ci).map(|(_, x)| x.clone()).collect(), quests: r.quests.clone(), things: r.things.clone() }, &c.to, &inv);
        let ok = match &goal {
            Some(g) if rep.goal_reachable => sub.wave.contains_key(g),
            _ => sub.wave.contains_key(&Ref { kind: "area", id: c.from.clone() }),
        };
        if !ok {
            let region: Vec<String> = sub.wave.keys().filter(|x| x.kind == "area").map(|x| x.id.clone()).collect();
            let mut need: BTreeSet<String> = BTreeSet::new();
            for (oc, oreq, _) in &r.conns {
                let leaves = (region.contains(&oc.from) && !region.contains(&oc.to)) || (!oc.one_way && region.contains(&oc.to) && !region.contains(&oc.from));
                if leaves {
                    need.extend(oreq.iter().filter(|q| !sub.wave.contains_key(q)).map(Ref::key));
                }
            }
            let what = if need.is_empty() { "no connection leads back out".to_string() } else { format!("the ways out need {}", need.into_iter().collect::<Vec<_>>().join(", ")) };
            let subj = c.id.clone().map(|i| format!("gate:{i}")).unwrap_or_else(|| format!("area:{}", c.to));
            f.push(Finding::new(
                Severity::Error,
                "softlock",
                subj,
                format!("one-way {} → {}: a player arriving with only the minimum can get stuck in {{{}}} — {what}", c.from, c.to, region.join(", ")),
                "Put what the exit needs inside that region, add a way back, or gate the one-way connection behind it.",
            ));
        }
    }
    // unused rewards
    let required: BTreeSet<&Ref> = r.conns.iter().flat_map(|c| c.1.iter().chain(c.2.iter())).chain(r.quests.iter().flat_map(|q| q.1.iter().chain(q.2.iter()))).collect();
    for (t, th) in &r.things {
        if th.collectible || required.contains(t) || !main.wave.contains_key(t) {
            continue;
        }
        if goal.as_ref() == Some(t) {
            continue;
        }
        f.push(Finding::new(Severity::Info, "unused-reward", t.key(), format!("{} `{}` is obtainable but nothing requires it", t.kind, label(m, t)), "Use it in a gate or quest, or mark it `collectible = true` if it's cosmetic."));
    }
    if m.goal.is_none() && goal.is_none() && !m.quests.is_empty() {
        f.push(Finding::new(Severity::Info, "no-goal", "goal", "no goal: set `goal = \"quest:…\"` or mark main quests with `main = true`", "The critical path and soft-lock checks use the goal."));
    }

    // graph
    let mut g = Graph::default();
    for a in &m.areas {
        g.add_node(format!("area:{}", a.id), a.name.clone().unwrap_or_else(|| a.id.clone()), "area");
    }
    for (t, th) in &r.things {
        g.add_node(t.key(), th.name.clone().unwrap_or_else(|| t.id.clone()), t.kind);
        if let Some(a) = &th.found_in {
            g.add_edge(format!("area:{a}"), t.key(), "found", true);
        }
    }
    for (q, req, _, rew) in &r.quests {
        let qk = format!("quest:{}", q.id);
        g.add_node(qk.clone(), q.name.clone().unwrap_or_else(|| q.id.clone()), "quest");
        if let Some(a) = &q.area {
            g.add_edge(format!("area:{a}"), qk.clone(), "", true);
        }
        for x in req {
            g.add_edge(x.key(), qk.clone(), "needs", false);
        }
        for x in rew {
            g.add_edge(qk.clone(), x.key(), "gives", false);
        }
    }
    for (c, req, _) in &r.conns {
        let lbl = req.iter().map(Ref::key).collect::<Vec<_>>().join(" + ");
        g.add_edge(format!("area:{}", c.from), format!("area:{}", c.to), lbl, c.one_way);
    }
    sort_findings(&mut f);
    g.mark(&f);
    rep.graph = g;
    rep.findings = f;
    rep
}

/// A starter `Design/progression.toml`.
pub const TEMPLATE: &str = r#"# Quest & progression graph — checked by the studio (Progression tab, `progression_check`).
# Requirements are `item:x`, `ability:x`, `flag:x`, `quest:x` (or a bare id when unique).
start = "village"
goal = "quest:defeat_warden"

[[areas]]
id = "village"
[[areas]]
id = "forest"
[[areas]]
id = "cave"

[[connections]]
from = "village"
to = "forest"

[[gates]]
id = "cave_door"
from = "forest"
to = "cave"
requires = ["item:lantern"]

[[items]]
id = "lantern"
found_in = "forest"

[[abilities]]
id = "double_jump"
found_in = "cave"

[[quests]]
id = "intro"
area = "village"
rewards = ["flag:met_elder"]
main = true

[[quests]]
id = "defeat_warden"
area = "cave"
requires = ["flag:met_elder", "ability:double_jump"]
main = true

[[flags]]
id = "met_elder"
"#;

/// Write the template if no model exists. Returns `true` when written.
pub fn create_template(root: &Path) -> Result<bool> {
    let p = root.join(MODEL_FILE);
    if p.exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, TEMPLATE)?;
    Ok(true)
}

/// Quests from a ScriptableObject `data_table` export (CSV): columns `id` (or `name`),
/// `requires`, `rewards`, `unlocks`, `consumes`, `area`, `main` — lists separated by `;` or `|`.
/// Quests already declared in the model win.
pub fn merge_quest_csv(m: &mut Model, csv: &str) -> Result<usize> {
    let rows = crate::l10n::parse_csv(csv);
    let Some(header) = rows.first() else { return Ok(0) };
    let col = |names: &[&str]| header.iter().position(|h| names.iter().any(|n| h.trim().eq_ignore_ascii_case(n)));
    let id_c = col(&["id", "questId", "quest_id", "name"]).context("the quest table needs an `id` (or `name`) column")?;
    let list = |row: &Vec<String>, c: Option<usize>| -> Vec<String> {
        c.and_then(|c| row.get(c)).map(|v| v.split([';', '|']).map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect()).unwrap_or_default()
    };
    let (req_c, rew_c, unl_c, con_c, area_c, main_c) = (col(&["requires", "prerequisites"]), col(&["rewards", "reward"]), col(&["unlocks"]), col(&["consumes"]), col(&["area", "location"]), col(&["main", "isMain", "critical"]));
    let mut n = 0;
    for row in rows.iter().skip(1) {
        let Some(id) = row.get(id_c).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) else { continue };
        if m.quests.iter().any(|q| q.id == id) {
            continue;
        }
        m.quests.push(Quest {
            id,
            name: None,
            area: area_c.and_then(|c| row.get(c)).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            requires: list(row, req_c),
            consumes: list(row, con_c),
            rewards: list(row, rew_c),
            unlocks: list(row, unl_c),
            main: main_c.and_then(|c| row.get(c)).is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")),
            missable: false,
        });
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(r: &ProgressionReport) -> Vec<(String, String)> {
        r.findings.iter().map(|f| (f.kind.clone(), f.subject.clone())).collect()
    }

    #[test]
    fn template_is_clean_with_a_critical_path() {
        let m = Model::parse(TEMPLATE).unwrap();
        let r = analyze(&m);
        assert!(r.findings.is_empty(), "{:#?}", r.findings);
        assert!(r.goal_reachable);
        let path: Vec<&str> = r.critical_path.iter().map(|s| s.what.as_str()).collect();
        assert_eq!(path, vec!["area:village", "area:forest", "quest:intro", "flag:met_elder", "item:lantern", "area:cave", "ability:double_jump", "quest:defeat_warden"]);
        assert_eq!(r.ability_order[0].ability, "double_jump");
        assert_eq!(r.ability_order[0].opens, Vec::<String>::new());
        // deterministic
        let again = analyze(&m);
        assert_eq!(serde_json::to_string(&again.critical_path).unwrap(), serde_json::to_string(&r.critical_path).unwrap());
        assert!(r.graph.nodes.iter().any(|n| n.id == "quest:defeat_warden"));
    }

    #[test]
    fn invalid_requirements_never_open_a_route_or_replace_an_explicit_goal() {
        for field in ["requires", "consumes"] {
            let text = TEMPLATE.replace("requires = [\"item:lantern\"]", &format!(r#"{field} = ["item:unknown_key"]"#));
            let report = analyze(&Model::parse(&text).unwrap());
            assert!(!report.goal_reachable, "{field}");
            assert!(report.critical_path.is_empty());
            assert!(!report.waves.contains_key("area:cave"));
            assert!(report.findings.iter().any(|f| f.kind == "unknown-ref" && f.subject == "gate:cave_door"));
        }
        let bad_goal = TEMPLATE.replace("goal = \"quest:defeat_warden\"", "goal = \"quest:missing\"");
        let report = analyze(&Model::parse(&bad_goal).unwrap());
        assert!(!report.goal_reachable);
        assert!(report.critical_path.is_empty());
        assert!(report.findings.iter().any(|f| f.kind == "unknown-ref" && f.subject == "goal"));
        assert!(report.waves.contains_key("quest:defeat_warden"));
    }

    #[test]
    fn unreachable_and_unknown_refs() {
        let m = Model::parse(
            r#"
start = "a"
[[areas]]
id = "a"
[[areas]]
id = "b"
[[connections]]
from = "a"
to = "b"
requires = ["item:key"]
[[items]]
id = "key"
found_in = "b"
[[quests]]
id = "q"
area = "b"
requires = ["item:nope"]
main = true
"#,
        )
        .unwrap();
        let r = analyze(&m);
        let k = kinds(&r);
        assert!(k.contains(&("unknown-ref".into(), "quest:q".into())), "{k:?}");
        assert!(k.contains(&("unreachable".into(), "area:b".into())));
        let q = r.findings.iter().find(|f| f.kind == "unreachable" && f.subject == "quest:q").unwrap();
        assert_eq!(q.severity, Severity::Error, "main quests are errors");
        // key is inside the area it unlocks → a cycle area:b → item:key → area:b
        assert!(k.iter().any(|(kind, _)| kind == "cycle"), "{k:?}");
        let c = r.findings.iter().find(|f| f.kind == "cycle").unwrap();
        assert!(c.message.contains("area:b") && c.message.contains("item:key"), "{}", c.message);
    }

    #[test]
    fn consumable_softlocks() {
        let m = Model::parse(
            r#"
start = "hub"
[[areas]]
id = "hub"
[[areas]]
id = "left"
[[areas]]
id = "right"
[[gates]]
id = "left_door"
from = "hub"
to = "left"
requires = ["key"]
consumes = ["key"]
[[gates]]
id = "right_door"
from = "hub"
to = "right"
requires = ["key"]
consumes = ["key"]
[[items]]
id = "key"
found_in = "hub"
consumable = true
"#,
        )
        .unwrap();
        let r = analyze(&m);
        let s = r.findings.iter().find(|f| f.kind == "softlock" && f.subject == "item:key").expect("softlock");
        assert_eq!(s.severity, Severity::Error);
        assert!(s.message.contains("only 1"), "{}", s.message);
    }

    #[test]
    fn missable_on_critical_path() {
        let m = Model::parse(
            r#"
start = "a"
goal = "quest:end"
[[areas]]
id = "a"
[[items]]
id = "seal"
found_in = "a"
missable = true
[[quests]]
id = "end"
area = "a"
requires = ["seal"]
main = true
"#,
        )
        .unwrap();
        let r = analyze(&m);
        assert!(kinds(&r).contains(&("softlock".into(), "item:seal".into())), "{:#?}", r.findings);
    }

    #[test]
    fn one_way_drop_into_a_dead_end_region() {
        // top --(one way)--> pit; the pit's exit needs the grapple, which is only in `tower` (outside the pit)
        let m = Model::parse(
            r#"
start = "top"
goal = "quest:finish"
[[areas]]
id = "top"
[[areas]]
id = "tower"
[[areas]]
id = "pit"
[[connections]]
from = "top"
to = "tower"
[[connections]]
from = "top"
to = "pit"
one_way = true
[[connections]]
from = "pit"
to = "top"
requires = ["ability:grapple"]
[[abilities]]
id = "grapple"
found_in = "tower"
[[quests]]
id = "finish"
area = "tower"
requires = ["ability:grapple"]
main = true
"#,
        )
        .unwrap();
        let r = analyze(&m);
        let s = r.findings.iter().find(|f| f.kind == "softlock").expect("one-way softlock");
        assert!(s.message.contains("top → pit") && s.message.contains("ability:grapple"), "{}", s.message);
        // the same map with the grapple inside the pit is fine
        let m2 = Model::parse(r#"
start = "top"
goal = "quest:finish"
[[areas]]
id = "top"
[[areas]]
id = "tower"
[[areas]]
id = "pit"
[[connections]]
from = "top"
to = "tower"
[[connections]]
from = "top"
to = "pit"
one_way = true
[[connections]]
from = "pit"
to = "top"
requires = ["ability:grapple"]
[[abilities]]
id = "grapple"
found_in = "pit"
[[quests]]
id = "finish"
area = "tower"
requires = ["ability:grapple"]
main = true
"#)
        .unwrap();
        let r2 = analyze(&m2);
        assert!(!r2.findings.iter().any(|f| f.kind == "softlock"), "{:#?}", r2.findings);
        assert_eq!(r2.ability_order[0].opens, vec!["pit → top"]);
    }

    #[test]
    fn unused_rewards_unlocks_and_csv_import() {
        let mut m = Model::parse(
            r#"
start = "a"
[[areas]]
id = "a"
[[items]]
id = "hat"
[[items]]
id = "gem"
collectible = true
[[quests]]
id = "first"
area = "a"
rewards = ["item:hat", "item:gem"]
unlocks = ["quest:second"]
[[quests]]
id = "second"
area = "a"
main = true
"#,
        )
        .unwrap();
        let r = analyze(&m);
        let k = kinds(&r);
        assert!(k.contains(&("unused-reward".into(), "item:hat".into())), "{k:?}");
        assert!(!k.iter().any(|(_, s)| s == "item:gem"), "collectibles are fine");
        // unlocks = second requires first → first comes before second on the path
        let path: Vec<&str> = r.critical_path.iter().map(|s| s.what.as_str()).collect();
        assert_eq!(path, vec!["area:a", "quest:first", "quest:second"]);
        let n = merge_quest_csv(&mut m, "id,requires,rewards,main\nthird,quest:second,item:hat,true\nfirst,,,\n").unwrap();
        assert_eq!(n, 1, "already-declared quests are kept");
        let third = m.quests.iter().find(|q| q.id == "third").unwrap();
        assert!(third.main && third.requires == vec!["quest:second"]);
        assert!(merge_quest_csv(&mut m, "foo\n1\n").is_err());
    }

    #[test]
    fn bad_toml_is_reported() {
        assert!(Model::parse("[[areas]]\nid = 3\n").is_err());
        assert!(Model::parse("[[areas]]\nid = \"a\"\nbogus = 1\n").is_err());
        let m = Model::parse("[[areas]]\nid = \"a\"\n[[areas]]\nid = \"a\"\n").unwrap();
        assert!(kinds(&analyze(&m)).contains(&("duplicate-id".into(), "area:a".into())));
    }
}
