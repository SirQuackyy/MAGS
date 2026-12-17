//! Dependency DAG of agent tasks for one idea.

use crate::roles::Role;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Pending,
    Ready,
    Running,
    /// Produced assets that are waiting in the Tier-2 review queue.
    AwaitingReview,
    /// Paused by the harness (rate limit, stall intervention, user).
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskNode {
    pub id: String,
    pub role: Role,
    pub title: String,
    pub detail: String,
    pub deps: Vec<String>,
    /// Asset manifest ids that must be *accepted* in the Tier-2 gate before this task may start.
    #[serde(default)]
    pub consumes_assets: Vec<String>,
    pub status: TaskStatus,
    #[serde(default)]
    pub attempts: u32,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum DagError {
    #[error("asset assignment: {0}")]
    Asset(String),
    #[error("duplicate task id `{0}`")]
    Duplicate(String),
    #[error("task `{0}` depends on unknown task `{1}`")]
    UnknownDep(String, String),
    #[error("dependency cycle through: {0:?}")]
    Cycle(Vec<String>),
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Dag {
    nodes: BTreeMap<String, TaskNode>,
    order: Vec<String>,
    #[serde(skip)]
    children: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    indices: BTreeMap<String, usize>,
    #[serde(skip)]
    remaining: Vec<usize>,
    #[serde(skip)]
    frontier: BTreeSet<usize>,
}

// Older stored DAGs do not have derived indexes. Rebuild these from
// canonical task data, even if an input supplies inconsistent child lists.
impl<'de> Deserialize<'de> for Dag {
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{
        use serde::de::Error;
        #[derive(Deserialize)]
        struct Snapshot{nodes:BTreeMap<String,TaskNode>,order:Vec<String>}
        let Snapshot{mut nodes,order}=Snapshot::deserialize(d)?;
        let mut ordered=Vec::with_capacity(nodes.len());
        for id in order{
            let n=nodes.remove(&id).ok_or_else(||D::Error::custom("unknown or duplicate node in task order"))?;
            if n.id!=id{return Err(D::Error::custom("task identity mismatch"))}
            ordered.push(n);
        }
        if !nodes.is_empty(){return Err(D::Error::custom("missing task in task order"))}
        Self::from_nodes(ordered).map_err(D::Error::custom)
    }
}
impl Dag {
    pub fn from_nodes(nodes: Vec<TaskNode>) -> Result<Self, DagError> {
        Self::from_nodes_with_order(nodes).map(|(dag, _)| dag)
    }

    /// Keep the validated ordering for schedulers that also need critical paths.
    pub(crate) fn from_nodes_with_order(nodes: Vec<TaskNode>) -> Result<(Self, Vec<String>), DagError> {
        let mut dag = Dag::default();
        for mut n in nodes {
            let mut seen = BTreeSet::new();
            n.deps.retain(|id| seen.insert(id.clone()));
            for parent in &n.deps {
                dag.children.entry(parent.clone()).or_default().push(n.id.clone());
            }
            if dag.nodes.contains_key(&n.id) {
                return Err(DagError::Duplicate(n.id));
            }
            dag.indices.insert(n.id.clone(), dag.order.len());
            dag.order.push(n.id.clone());
            dag.nodes.insert(n.id.clone(), n);
        }
        let order = dag.validated_order()?;
        for (index,id) in dag.order.iter().enumerate() {
            let node = &dag.nodes[id];
            let pending = node.deps.iter().filter(|d| dag.nodes[*d].status != TaskStatus::Done).count();
            dag.remaining.push(pending);
            if pending == 0 && matches!(node.status, TaskStatus::Pending | TaskStatus::Ready) {
                dag.frontier.insert(index);
            }
        }
        Ok((dag, order))
    }

    pub fn validate(&self) -> Result<(), DagError> {
        self.validated_order().map(drop)
    }

    fn validated_order(&self) -> Result<Vec<String>, DagError> {
        for n in self.nodes.values() {
            for d in &n.deps {
                if !self.nodes.contains_key(d) {
                    return Err(DagError::UnknownDep(n.id.clone(), d.clone()));
                }
            }
        }
        let topo = self.topo_order();
        if topo.len() != self.nodes.len() {
            let cyc = crate::coordination::cycles(&self.nodes.iter().map(|(k,n)|(k.clone(),n.deps.clone())).collect()).into_iter().flatten().collect();
            return Err(DagError::Cycle(cyc));
        }
        Ok(topo)
    }

    /// Compare the entire unfiltered frontier and its counters. Checking
    /// ready(empty_assets) alone hides errors until the final asset is approved.
    pub(crate) fn same_scheduler_state(&self, other: &Self) -> bool {
        self.order == other.order
            && self.nodes == other.nodes
            && self.remaining == other.remaining
            && self.frontier == other.frontier
            && self.indices == other.indices
            && self.children == other.children
    }

    /// Kahn's algorithm, stable w.r.t. insertion order.
    pub fn topo_order(&self) -> Vec<String> {
        let mut indeg: BTreeMap<&str, usize> =
            self.nodes.values().map(|n| (n.id.as_str(), n.deps.len())).collect();
        let mut q: VecDeque<&str> =
            self.order.iter().map(String::as_str).filter(|id| indeg[id] == 0).collect();
        let mut out=Vec::with_capacity(self.order.len());
        while let Some(id)=q.pop_front(){
            out.push(id.to_owned());
            for other in self.dependents(id) {
                let e = indeg.get_mut(other.as_str()).unwrap();
                *e -= 1;
                if *e == 0 { q.push_back(other); }
            }
        }
        out
    }

    /// Longest-path layer per node (for left-to-right DAG drawing).
    pub fn layers(&self) -> BTreeMap<String, usize> {
        let mut layer = BTreeMap::new();
        for id in self.topo_order() {
            let n = &self.nodes[&id];
            let l = n.deps.iter().map(|d| layer.get(d).copied().unwrap_or(0) + 1).max().unwrap_or(0);
            layer.insert(id, l);
        }
        layer
    }

    pub fn dependents(&self, id: &str) -> &[String] {
        self.children.get(id).map(Vec::as_slice).unwrap_or_default()
    }
    /// Only for drawing. Never use reduced edges for merge, input validation or QA.
    pub fn display_edges(&self) -> BTreeMap<String,Vec<String>> {
        let mut all: BTreeMap<String,BTreeSet<String>>=BTreeMap::new();
        let mut display=BTreeMap::new();
        for id in self.topo_order(){
            let parents=&self.nodes[&id].deps;
            let mut indirect=BTreeSet::new();
            for p in parents {indirect.extend(all[p].iter().cloned());}
            display.insert(id.clone(),parents.iter().filter(|d|!indirect.contains(*d)).cloned().collect());
            indirect.extend(parents.iter().cloned());
            all.insert(id,indirect);
        }
        display
    }

    pub fn get(&self, id: &str) -> Option<&TaskNode> {
        self.nodes.get(id)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &TaskNode> {
        self.order.iter().map(|id| &self.nodes[id])
    }

    /// Apply a committed transition without rebuilding unrelated edges.
    pub(crate) fn replay(&mut self, id: &str, status: TaskStatus, attempts: u32) -> bool {
        let Some(node) = self.nodes.get_mut(id) else { return false };
        node.attempts = attempts;
        self.set_status(id, status);
        true
    }

    pub fn set_status(&mut self, id: &str, s: TaskStatus) {
        let Some(n) = self.nodes.get_mut(id) else { return };
        let old = std::mem::replace(&mut n.status, s);
        if old == s { return; }
        let i = self.indices[id];
        if self.remaining[i] == 0 && matches!(s, TaskStatus::Pending | TaskStatus::Ready) {
            self.frontier.insert(i);
        } else {
            self.frontier.remove(&i);
        }
        // A reopened task must immediately retract any newly blocked children.
        if (old == TaskStatus::Done) != (s == TaskStatus::Done) {
            for child in self.children.get(id).into_iter().flatten() {
                let j = self.indices[child];
                if s == TaskStatus::Done {
                    self.remaining[j] -= 1;
                    if self.remaining[j] == 0 && matches!(self.nodes[child].status, TaskStatus::Pending | TaskStatus::Ready) {
                        self.frontier.insert(j);
                    }
                } else {
                    self.remaining[j] += 1;
                    self.frontier.remove(&j);
                }
            }
        }
    }

    /// Tasks whose deps are all done and whose consumed assets are all accepted.
    pub fn ready(&self, accepted_assets: &BTreeSet<String>) -> Vec<String> {
        self.frontier.iter()
            .map(|&i| &self.nodes[&self.order[i]])
            .filter(|n| n.consumes_assets.iter().all(|a| accepted_assets.contains(a)))
            .map(|n| n.id.clone())
            .collect()
    }

    /// A task's reservation extends through its final checkpoint, even when its
    /// database status has already changed. Roles can have independent workers.
    pub(crate) fn ready_workers(&self, accepted: &BTreeSet<String>, running: &std::collections::HashSet<String>) -> Vec<String> {
        self.ready(accepted).into_iter().filter(|id| !running.contains(id) &&
            self.nodes[id].deps.iter().all(|dep| !running.contains(dep))).collect()
    }

    /// Revalidate one permit without allocating a second full ready list.
    pub(crate) fn ready_worker(&self, id: &str, accepted: &BTreeSet<String>, running: &std::collections::HashSet<String>) -> bool {
        self.indices.get(id).is_some_and(|i| self.frontier.contains(i))
            && !running.contains(id)
            && self.nodes[id].consumes_assets.iter().all(|asset| accepted.contains(asset))
            && self.nodes[id].deps.iter().all(|dep| !running.contains(dep))
    }

    /// Isolate only roles with incomparable tasks. Sequential graphs keep
    /// their existing branch layout and do not duplicate a Unity Library.
    pub(crate) fn parallel_role(&self, role: Role) -> bool {
        let mut prior = None;
        for id in self.topo_order() {
            if self.nodes[&id].role != role { continue; }
            if let Some(ref previous) = prior {
                let mut stack: Vec<_> = self.nodes[&id].deps.iter().collect();
                let mut seen = BTreeSet::new();
                while let Some(dep) = stack.pop() {
                    if seen.insert(dep) { stack.extend(self.nodes[dep].deps.iter()); }
                }
                if !seen.contains(previous) { return true; }
            }
            prior = Some(id);
        }
        false
    }

    /// Mark every transitive dependent of a failed task as cancelled.
    pub fn cancel_dependents(&mut self, failed: &str) -> Vec<String> {
        let mut cancelled = vec![];
        let mut frontier = vec![failed.to_owned()];
        while let Some(f) = frontier.pop() {
            let deps: Vec<_> = self.dependents(&f).iter()
                .filter(|d| !self.nodes[*d].status.is_terminal()).cloned().collect();
            for d in deps {
                self.set_status(&d, TaskStatus::Cancelled);
                cancelled.push(d.clone());
                frontier.push(d);
            }
        }
        cancelled
    }

    pub fn is_finished(&self) -> bool {
        self.nodes.values().all(|n| n.status.is_terminal())
    }

    pub fn progress(&self) -> (usize, usize) {
        (self.nodes.values().filter(|n| n.status == TaskStatus::Done).count(), self.nodes.len())
    }

    pub fn roles(&self) -> BTreeSet<Role> {
        self.nodes.values().map(|n| n.role).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: &str, role: Role, deps: &[&str]) -> TaskNode {
        TaskNode {
            id: id.into(),
            role,
            title: id.into(),
            detail: String::new(),
            deps: deps.iter().map(|s| s.to_string()).collect(),
            consumes_assets: vec![],
            status: TaskStatus::Pending,
            attempts: 0,
        }
    }

    #[test]
    fn scheduler_shadow_detects_asset_hidden_frontier_and_counter_drift() {
        let mut consumer = n("wire", Role::UnitySystems, &[]);
        consumer.consumes_assets.push("model".into());
        let clean = Dag::from_nodes(vec![consumer]).unwrap();
        let mut damaged = clean.clone();
        damaged.frontier.clear();
        let none = BTreeSet::new();
        assert_eq!(clean.ready(&none), damaged.ready(&none));
        assert!(!clean.same_scheduler_state(&damaged));
        let mut damaged = clean.clone();
        damaged.remaining[0] = 1;
        assert!(!clean.same_scheduler_state(&damaged));
    }

    #[test]
    fn schedules_parallel_then_qa() {
        let mut dag = Dag::from_nodes(vec![
            n("sys", Role::UnitySystems, &[]),
            n("model", Role::Modeling3d, &[]),
            n("wire", Role::UnitySystems, &["sys"]),
            n("qa", Role::QaTelemetry, &["wire", "model"]),
        ])
        .unwrap();
        dag.nodes.get_mut("wire").unwrap().consumes_assets = vec!["hook-model".into()];
        let none = BTreeSet::new();
        assert_eq!(dag.ready(&none), vec!["sys", "model"]);
        dag.set_status("sys", TaskStatus::Done);
        assert_eq!(dag.ready(&none), vec!["model"], "wire waits for asset acceptance");
        let accepted: BTreeSet<String> = ["hook-model".to_string()].into();
        assert_eq!(dag.ready(&accepted), vec!["model", "wire"]);
        assert_eq!(dag.layers()["qa"], 2);
    }

    #[test]
    fn rejects_cycles_and_unknown_deps() {
        assert!(matches!(
            Dag::from_nodes(vec![n("a", Role::UnitySystems, &["b"]), n("b", Role::UnitySystems, &["a"])]),
            Err(DagError::Cycle(_))
        ));
        assert!(matches!(
            Dag::from_nodes(vec![n("a", Role::UnitySystems, &["zzz"])]),
            Err(DagError::UnknownDep(..))
        ));
    }

    #[test]
    fn failure_cancels_dependents() {
        let mut dag = Dag::from_nodes(vec![
            n("a", Role::UnitySystems, &[]),
            n("b", Role::UnitySystems, &["a"]),
            n("c", Role::QaTelemetry, &["b"]),
        ])
        .unwrap();
        dag.set_status("a", TaskStatus::Failed);
        assert_eq!(dag.cancel_dependents("a"), vec!["b", "c"]);
        assert!(dag.is_finished());
    }
}
