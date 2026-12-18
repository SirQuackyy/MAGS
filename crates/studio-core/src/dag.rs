//! Dependency DAG of agent tasks for one idea.

use crate::roles::Role;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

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
        matches!(
            self,
            TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
        )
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

/// Immutable for the lifetime of a validated task graph. Indices always mean
/// insertion order. A topological rank may be very different on imported plans.
#[derive(Debug, Default)]
struct Topology {
    index: HashMap<String, usize>,
    children: Vec<Vec<usize>>,
    topo: Vec<usize>,
    rank: Vec<usize>,
    // The public drawing and reporting API returns &[String]. Allocate these
    // labels on demand, never while computing admission or readiness.
    labels: Vec<OnceLock<Vec<String>>>,
}

#[derive(Debug, Clone, Default)]
pub struct Dag {
    // An in-flight view can retain the old generation. Replaying a status
    // copies only the modified tasks, never every prompt and dependency list.
    nodes: Vec<Arc<TaskNode>>,
    graph: Arc<Topology>,
    remaining: Vec<usize>,
    frontier: BTreeSet<usize>,
}

// Preserve the original sorted node map and insertion-order array verbatim.
// Derived indices, traversal caches and mutable counters are never persisted.
impl Serialize for Dag {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let nodes: BTreeMap<_, _> = self.nodes().map(|n| (&n.id, n)).collect();
        let order: Vec<_> = self.nodes().map(|n| &n.id).collect();
        let mut dag = s.serialize_struct("Dag", 2)?;
        dag.serialize_field("nodes", &nodes)?;
        dag.serialize_field("order", &order)?;
        dag.end()
    }
}

// Older stored DAGs do not have derived indexes. Rebuild these from
// canonical task data, even if an input supplies inconsistent child lists.
impl<'de> Deserialize<'de> for Dag {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        struct Snapshot {
            nodes: BTreeMap<String, TaskNode>,
            order: Vec<String>,
        }
        let Snapshot { mut nodes, order } = Snapshot::deserialize(d)?;
        let mut ordered = Vec::with_capacity(nodes.len());
        for id in order {
            let n = nodes
                .remove(&id)
                .ok_or_else(|| D::Error::custom("unknown or duplicate node in task order"))?;
            if n.id != id {
                return Err(D::Error::custom("task identity mismatch"));
            }
            ordered.push(n);
        }
        if !nodes.is_empty() {
            return Err(D::Error::custom("missing task in task order"));
        }
        Self::from_nodes(ordered).map_err(D::Error::custom)
    }
}
impl Dag {
    pub fn from_nodes(mut nodes: Vec<TaskNode>) -> Result<Self, DagError> {
        let size = nodes.len();
        let mut index = HashMap::with_capacity(size);
        for (i, node) in nodes.iter().enumerate() {
            if index.insert(node.id.clone(), i).is_some() {
                return Err(DagError::Duplicate(node.id.clone()));
            }
        }
        let mut children = vec![Vec::new(); size];
        let mut remaining = vec![0; size];
        let done: Vec<_> = nodes.iter().map(|n| n.status == TaskStatus::Done).collect();
        let mut seen = vec![usize::MAX; size];
        let mut missing: Option<(String, String)> = None;
        let mut frontier = BTreeSet::new();
        let mut topo = Vec::with_capacity(size);
        let mut rank = vec![0; size];
        let mut indegree = Vec::with_capacity(size);
        for (i, node) in nodes.iter_mut().enumerate() {
            // One lookup per named edge. Use the child index as an epoch to
            // deduplicate each parent's repeated mentions in stable order.
            node.deps.retain(|dep| {
                let Some(&parent) = index.get(dep) else {
                    // Keep the historical error order (sorted owner, first bad edge).
                    if missing.as_ref().is_none_or(|(id, _)| node.id < *id) {
                        missing = Some((node.id.clone(), dep.clone()));
                    }
                    return false;
                };
                if seen[parent] == i {
                    return false;
                }
                seen[parent] = i;
                children[parent].push(i);
                remaining[i] += usize::from(!done[parent]);
                true
            });
            indegree.push(node.deps.len());
            if node.deps.is_empty() {
                topo.push(i);
            }
            if remaining[i] == 0 && matches!(node.status, TaskStatus::Pending | TaskStatus::Ready) {
                frontier.insert(i);
            }
        }
        if let Some((node, dep)) = missing {
            return Err(DagError::UnknownDep(node, dep));
        }

        // Kahn's FIFO is also the output. Both roots and children enter in
        // insertion order, independently of the randomized ID lookup table.
        let mut head = 0;
        while head < topo.len() {
            let i = topo[head];
            rank[i] = head;
            head += 1;
            for &child in &children[i] {
                indegree[child] -= 1;
                if indegree[child] == 0 {
                    topo.push(child);
                }
            }
        }
        if topo.len() != size {
            return Err(Self::cycle(nodes.iter()));
        }
        Ok(Self {
            nodes: nodes.into_iter().map(Arc::new).collect(),
            graph: Arc::new(Topology {
                index,
                children,
                topo,
                rank,
                labels: vec![OnceLock::new(); size],
            }),
            remaining,
            frontier,
        })
    }

    fn cycle<'a>(nodes: impl Iterator<Item = &'a TaskNode>) -> DagError {
        let edges = nodes.map(|n| (n.id.clone(), n.deps.clone())).collect();
        DagError::Cycle(
            crate::coordination::cycles(&edges)
                .into_iter()
                .flatten()
                .collect(),
        )
    }

    pub fn validate(&self) -> Result<(), DagError> {
        // Rank is a certificate for all immutable edges. Status updates cannot
        // change it. A graph edit or deserialization always builds a new topology.
        for (i, node) in self.nodes.iter().enumerate() {
            for dep in &node.deps {
                let Some(&parent) = self.graph.index.get(dep) else {
                    return Err(DagError::UnknownDep(node.id.clone(), dep.clone()));
                };
                if self.graph.rank[parent] >= self.graph.rank[i] {
                    return Err(Self::cycle(self.nodes()));
                }
            }
        }
        Ok(())
    }

    /// Compare the entire unfiltered frontier and its counters. Checking
    /// ready(empty_assets) alone hides errors until the final asset is approved.
    pub(crate) fn same_scheduler_state(&self, other: &Self) -> bool {
        self.nodes == other.nodes
            && self.remaining == other.remaining
            && self.frontier == other.frontier
            && self.graph.index == other.graph.index
            && self.graph.children == other.graph.children
            && self.graph.topo == other.graph.topo
            && self.graph.rank == other.graph.rank
    }

    pub(crate) fn topological_indices(&self) -> &[usize] {
        &self.graph.topo
    }

    pub(crate) fn topological_rank(&self, id: &str) -> usize {
        self.graph.rank[self.graph.index[id]]
    }

    pub(crate) fn children_at(&self, index: usize) -> &[usize] {
        &self.graph.children[index]
    }

    pub(crate) fn node_at(&self, index: usize) -> &TaskNode {
        &self.nodes[index]
    }

    /// Kahn's algorithm, stable w.r.t. insertion order.
    pub fn topo_order(&self) -> Vec<String> {
        self.graph
            .topo
            .iter()
            .map(|&i| self.nodes[i].id.clone())
            .collect()
    }

    /// Longest-path layer per node (for left-to-right DAG drawing).
    pub fn layers(&self) -> BTreeMap<String, usize> {
        let mut depths = vec![0; self.nodes.len()];
        for &i in &self.graph.topo {
            for &child in self.children_at(i) {
                depths[child] = depths[child].max(depths[i] + 1);
            }
        }
        self.nodes()
            .zip(depths)
            .map(|(node, d)| (node.id.clone(), d))
            .collect()
    }

    pub fn dependents(&self, id: &str) -> &[String] {
        let Some(&i) = self.graph.index.get(id) else {
            return &[];
        };
        self.graph.labels[i].get_or_init(|| {
            self.children_at(i)
                .iter()
                .map(|&child| self.nodes[child].id.clone())
                .collect()
        })
    }

    /// Only for drawing. Never use reduced edges for merge, input validation or QA.
    pub fn display_edges(&self) -> BTreeMap<String, Vec<String>> {
        let mut all: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut display = BTreeMap::new();
        for id in self.topo_order() {
            let parents = &self.get(&id).unwrap().deps;
            let mut indirect = BTreeSet::new();
            for p in parents {
                indirect.extend(all[p].iter().cloned());
            }
            display.insert(
                id.clone(),
                parents
                    .iter()
                    .filter(|d| !indirect.contains(*d))
                    .cloned()
                    .collect(),
            );
            indirect.extend(parents.iter().cloned());
            all.insert(id, indirect);
        }
        display
    }

    pub fn get(&self, id: &str) -> Option<&TaskNode> {
        self.graph.index.get(id).map(|&i| self.node_at(i))
    }

    pub fn nodes(&self) -> impl Iterator<Item = &TaskNode> {
        self.nodes.iter().map(Arc::as_ref)
    }

    /// Apply a committed transition without rebuilding unrelated edges.
    pub(crate) fn replay(&mut self, id: &str, status: TaskStatus, attempts: u32) -> bool {
        let Some(&i) = self.graph.index.get(id) else {
            return false;
        };
        if self.nodes[i].attempts != attempts {
            Arc::make_mut(&mut self.nodes[i]).attempts = attempts;
        }
        self.transition(i, status);
        true
    }

    pub fn set_status(&mut self, id: &str, s: TaskStatus) {
        if let Some(&i) = self.graph.index.get(id) {
            self.transition(i, s);
        }
    }

    fn transition(&mut self, i: usize, s: TaskStatus) {
        let old = self.nodes[i].status;
        if old == s {
            return;
        }
        Arc::make_mut(&mut self.nodes[i]).status = s;
        if self.remaining[i] == 0 && matches!(s, TaskStatus::Pending | TaskStatus::Ready) {
            self.frontier.insert(i);
        } else {
            self.frontier.remove(&i);
        }
        // A reopened task must immediately retract any newly blocked children.
        if (old == TaskStatus::Done) != (s == TaskStatus::Done) {
            for &j in &self.graph.children[i] {
                if s == TaskStatus::Done {
                    self.remaining[j] -= 1;
                    if self.remaining[j] == 0
                        && matches!(
                            self.nodes[j].status,
                            TaskStatus::Pending | TaskStatus::Ready
                        )
                    {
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
        self.frontier
            .iter()
            .map(|&i| self.node_at(i))
            .filter(|n| {
                n.consumes_assets
                    .iter()
                    .all(|a| accepted_assets.contains(a))
            })
            .map(|n| n.id.clone())
            .collect()
    }

    /// A task's reservation extends through its final checkpoint, even when its
    /// database status has already changed. Roles can have independent workers.
    fn available(
        node: &TaskNode,
        accepted: &BTreeSet<String>,
        running: &std::collections::HashSet<String>,
    ) -> bool {
        !running.contains(&node.id)
            && node.consumes_assets.iter().all(|a| accepted.contains(a))
            && node.deps.iter().all(|dep| !running.contains(dep))
    }

    pub(crate) fn ready_workers(
        &self,
        accepted: &BTreeSet<String>,
        running: &std::collections::HashSet<String>,
    ) -> Vec<String> {
        self.frontier
            .iter()
            .map(|&i| self.node_at(i))
            .filter(|n| Self::available(n, accepted, running))
            .map(|n| n.id.clone())
            .collect()
    }

    /// Revalidate one permit without allocating a second full ready list.
    pub(crate) fn ready_worker(
        &self,
        id: &str,
        accepted: &BTreeSet<String>,
        running: &std::collections::HashSet<String>,
    ) -> bool {
        self.graph.index.get(id).is_some_and(|&i| {
            self.frontier.contains(&i) && Self::available(self.node_at(i), accepted, running)
        })
    }

    /// Isolate only roles with incomparable tasks. Each node inherits the
    /// latest same-role ancestor's topological rank (plus one, zero for none).
    /// Consecutive tasks of a role form a chain iff every previous task is
    /// visible at its successor. Transitivity then covers all earlier tasks.
    pub(crate) fn parallel_role(&self, role: Role) -> bool {
        let mut latest = vec![0; self.nodes.len()];
        let mut previous = 0;
        for (rank, &i) in self.graph.topo.iter().enumerate() {
            if self.nodes[i].role == role {
                if latest[i] != previous {
                    return true;
                }
                previous = rank + 1;
                latest[i] = previous;
            }
            for &child in self.children_at(i) {
                latest[child] = latest[child].max(latest[i]);
            }
        }
        false
    }

    /// Mark every transitive dependent of a failed task as cancelled.
    pub fn cancel_dependents(&mut self, failed: &str) -> Vec<String> {
        let mut cancelled = vec![];
        let mut frontier = vec![failed.to_owned()];
        while let Some(f) = frontier.pop() {
            let deps: Vec<_> = self
                .dependents(&f)
                .iter()
                .filter(|d| !self.get(d).unwrap().status.is_terminal())
                .cloned()
                .collect();
            for d in deps {
                self.set_status(&d, TaskStatus::Cancelled);
                cancelled.push(d.clone());
                frontier.push(d);
            }
        }
        cancelled
    }

    pub fn is_finished(&self) -> bool {
        self.nodes().all(|n| n.status.is_terminal())
    }

    pub fn progress(&self) -> (usize, usize) {
        (
            self.nodes()
                .filter(|n| n.status == TaskStatus::Done)
                .count(),
            self.nodes.len(),
        )
    }

    pub fn roles(&self) -> BTreeSet<Role> {
        self.nodes().map(|n| n.role).collect()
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
    fn shuffled_dense_graphs_match_independent_scans_and_role_reachability() {
        use crate::roles::ALL_ROLES;
        use std::collections::{HashSet, VecDeque};
        let mut seed = 0x6481_52e9_1a7a_1110u64;
        let mut draw = |bound: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 32) as usize) % bound
        };
        let statuses = [
            TaskStatus::Pending,
            TaskStatus::Ready,
            TaskStatus::Running,
            TaskStatus::Done,
            TaskStatus::AwaitingReview,
            TaskStatus::Paused,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ];
        for case in 0..100 {
            let size = 1 + draw(55);
            let mut nodes = Vec::new();
            let mut ancestors = vec![0_u64; size];
            for i in 0..size {
                let mut node = n(&format!("node-{i}"), ALL_ROLES[draw(8)], &[]);
                node.status = statuses[draw(statuses.len())];
                if draw(4) == 0 {
                    node.consumes_assets.push("mesh".into());
                }
                for _ in 0..if i == 0 { 0 } else { draw(8) } {
                    let parent = draw(i);
                    node.deps.push(format!("node-{parent}"));
                    ancestors[i] |= (1 << parent) | ancestors[parent];
                }
                nodes.push(node);
            }
            // Two tasks can share a role checkout only if every pair is
            // comparable. The independent bit mask uses generation order.
            let parallel: Vec<_> = ALL_ROLES
                .iter()
                .map(|&role| {
                    (0..size).any(|i| {
                        nodes[i].role == role
                            && (0..i).any(|j| nodes[j].role == role && ancestors[i] & (1 << j) == 0)
                    })
                })
                .collect();
            for i in (1..size).rev() {
                nodes.swap(i, draw(i + 1));
            }
            let mut dag = Dag::from_nodes(nodes.clone()).unwrap();
            for (role, expected) in ALL_ROLES.into_iter().zip(parallel) {
                assert_eq!(dag.parallel_role(role), expected, "case {case} {role:?}");
            }
            for node in &mut nodes {
                let mut seen = BTreeSet::new();
                node.deps.retain(|id| seen.insert(id.clone()));
            }
            let mut queue: VecDeque<_> = nodes
                .iter()
                .filter(|n| n.deps.is_empty())
                .map(|n| n.id.clone())
                .collect();
            let mut expected = Vec::new();
            while let Some(id) = queue.pop_front() {
                expected.push(id.clone());
                let dependents: Vec<_> = nodes
                    .iter()
                    .filter(|n| n.deps.contains(&id))
                    .map(|n| {
                        if n.deps.iter().all(|k| expected.contains(k)) {
                            queue.push_back(n.id.clone());
                        }
                        n.id.clone()
                    })
                    .collect();
                assert_eq!(dag.dependents(&id), dependents);
            }
            assert_eq!(dag.topo_order(), expected);
            assert!(dag.validate().is_ok());
            for step in 0..8 {
                let i = draw(size);
                let status = statuses[draw(statuses.len())];
                let prior = dag.clone();
                let old = nodes[i].clone();
                nodes[i].attempts = step;
                nodes[i].status = status;
                assert!(dag.replay(&nodes[i].id, status, step));
                assert_eq!(prior.get(&old.id), Some(&old));
                assert!(Arc::ptr_eq(&prior.graph, &dag.graph));
                if size > 1 {
                    let other = (i + 1) % size;
                    assert!(Arc::ptr_eq(&prior.nodes[other], &dag.nodes[other]));
                }
                let accepted = if step % 2 == 0 {
                    BTreeSet::from(["mesh".to_owned()])
                } else {
                    BTreeSet::new()
                };
                let running = HashSet::from([nodes[draw(size)].id.clone()]);
                let eligible: Vec<_> = nodes
                    .iter()
                    .filter(|n| {
                        matches!(n.status, TaskStatus::Pending | TaskStatus::Ready)
                            && !running.contains(&n.id)
                            && n.deps.iter().all(|dep| {
                                !running.contains(dep)
                                    && nodes
                                        .iter()
                                        .any(|p| p.id == *dep && p.status == TaskStatus::Done)
                            })
                            && n.consumes_assets.iter().all(|a| accepted.contains(a))
                    })
                    .map(|n| n.id.clone())
                    .collect();
                assert_eq!(dag.ready_workers(&accepted, &running), eligible);
                for n in &nodes {
                    assert_eq!(
                        dag.ready_worker(&n.id, &accepted, &running),
                        eligible.contains(&n.id)
                    );
                }
            }
            #[derive(Serialize)]
            struct Legacy<'a> {
                nodes: BTreeMap<&'a String, &'a TaskNode>,
                order: Vec<&'a String>,
            }
            let legacy = Legacy {
                nodes: nodes.iter().map(|n| (&n.id, n)).collect(),
                order: nodes.iter().map(|n| &n.id).collect(),
            };
            let bytes = serde_json::to_vec(&legacy).unwrap();
            assert_eq!(serde_json::to_vec(&dag).unwrap(), bytes);
            assert!(dag.same_scheduler_state(&serde_json::from_slice(&bytes).unwrap()));
        }
    }

    #[test]
    fn validation_diagnostics_remain_deterministic_with_unsorted_imports() {
        let role = Role::UnitySystems;
        let mut invalid = vec![n("z", role, &["b"]), n("a", role, &["d", "c"])];
        assert_eq!(
            Dag::from_nodes(invalid.clone()).unwrap_err(),
            DagError::UnknownDep("a".into(), "d".into())
        );
        invalid.push(n("z", role, &[]));
        assert_eq!(
            Dag::from_nodes(invalid).unwrap_err(),
            DagError::Duplicate("z".into())
        );
        let cycle = Dag::from_nodes(vec![
            n("b", role, &["a", "a"]),
            n("a", role, &["b"]),
            n("child", role, &["a"]),
        ])
        .unwrap_err();
        assert_eq!(cycle, DagError::Cycle(vec!["a".into(), "b".into()]));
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
        Arc::make_mut(&mut dag.nodes[2]).consumes_assets = vec!["hook-model".into()];
        let none = BTreeSet::new();
        assert_eq!(dag.ready(&none), vec!["sys", "model"]);
        dag.set_status("sys", TaskStatus::Done);
        assert_eq!(
            dag.ready(&none),
            vec!["model"],
            "wire waits for asset acceptance"
        );
        let accepted: BTreeSet<String> = ["hook-model".to_string()].into();
        assert_eq!(dag.ready(&accepted), vec!["model", "wire"]);
        assert_eq!(dag.layers()["qa"], 2);
    }

    #[test]
    fn rejects_cycles_and_unknown_deps() {
        assert!(matches!(
            Dag::from_nodes(vec![
                n("a", Role::UnitySystems, &["b"]),
                n("b", Role::UnitySystems, &["a"])
            ]),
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
