//! Scheduling indexes are derived. Execution gates and repository evidence are authoritative.
use crate::dag::{Dag, TaskNode, TaskStatus};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
pub mod admission;
pub mod artifacts;
pub mod knowledge;
pub mod project;
mod similarity;
pub(crate) mod load;
pub mod store;
#[cfg(test)]
mod tests;
pub type Edges = BTreeMap<String, Vec<String>>;

/// Iterative Kosaraju. Report only cycle members, never downstream consumers.
pub fn cycles(edges: &Edges) -> Vec<Vec<String>> {
    let mut reverse = Edges::new();
    for (k, ds) in edges {
        for d in ds {
            reverse.entry(d.clone()).or_default().push(k.clone());
        }
    }
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    for k in edges.keys() {
        let mut stack = vec![(k, false)];
        while let Some((id, exit)) = stack.pop() {
            if exit {
                order.push(id);
                continue;
            }
            if !seen.insert(id) {
                continue;
            }
            stack.push((id, true));
            if let Some(ds) = edges.get(id) {
                stack.extend(ds.iter().map(|d| (d, false)));
            }
        }
    }
    let mut found = vec![];
    let mut visited = HashSet::new();
    for id in order.into_iter().rev() {
        let mut part = vec![];
        let mut stack = vec![id];
        while let Some(k) = stack.pop() {
            if !visited.insert(k) {
                continue;
            }
            part.push(k.clone());
            if let Some(ds) = reverse.get(k) {
                stack.extend(ds);
            }
        }
        if part.len() > 1 || edges.get(id).is_some_and(|ds| ds.contains(id)) {
            part.sort();
            found.push(part);
        }
    }
    found.sort();
    found
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Requirement {
    Task,
    Contract,
    Artifact,
    Integration,
    Approval,
    Validation,
    Resource,
    Optional,
    Conditional,
    Soft,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub consumer: String,
    pub producer: String,
    pub kind: Requirement,
}
#[derive(Default, Debug, Serialize, Deserialize, Clone)]
pub struct Estimate {
    pub steps: usize,
    pub edges: usize,
    pub visible: usize,
    pub peak: usize,
    pub path: Vec<String>,
    pub ready: usize,
    pub impacted: BTreeMap<String, usize>,
    pub remaining: BTreeMap<String, u64>,
    pub forecast_minutes: Option<[u64; 3]>,
    pub longest: usize,
    pub conflicts: Vec<(String, String)>,
    pub duplicate_pairs: Vec<(String, String)>,
    pub groups: Vec<Vec<String>>,
    pub gaps: Vec<String>,
}
/// Bootstrap execution times from successful runs. No invented estimates for missing samples.
pub fn estimate(dag: &Dag, history: &BTreeMap<String, Vec<u64>>) -> Estimate {
    let mut result = Estimate::default();
    let order = dag.topo_order();
    let depths = dag.layers();
    let mut desc: HashMap<String, HashSet<String>> = HashMap::new();
    let mut next = HashMap::new();
    let mut previous = HashMap::new();
    let mut related=similarity::Similar::default();
    let mut seed = 0x4547767828u64;
    let mut draws = [0u64; 128];
    let mut sampled = true;
    let mut samples: BTreeMap<String, [u64; 128]> = BTreeMap::new();
    let mut groups: BTreeMap<usize, Vec<Vec<String>>> = BTreeMap::new();
    let mut files: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for id in &order {
        let n = dag.get(id).unwrap();
        let depth = depths[id];
        let claims = admission::claims(n);
        let peers = groups.entry(depth).or_default();
        for other in peers.iter().flatten() {
            if !claims.is_disjoint(&files[other]) {
                result.conflicts.push((other.clone(), id.clone()));
            }
        }
        if let Some(batch) = peers
            .iter_mut()
            .find(|group| group.iter().all(|p| claims.is_disjoint(&files[p])))
        {
            batch.push(id.clone());
        } else {
            peers.push(vec![id.clone()]);
        }
        files.insert(id.clone(), claims);
        let key = (
            n.role.dir(),
            n.title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase(),
            n.detail.trim(),
        );
        if !n.detail.trim().is_empty() {
            if let Some(prior) = previous.insert(key, id.clone()) {
                result.duplicate_pairs.push((prior, id.clone()));
            }
        }
        for peer in related.add(id,&format!("{} {}",n.title,n.detail)) {
            let pair=(peer,id.clone());
            if !result.duplicate_pairs.contains(&pair){result.duplicate_pairs.push(pair)}
        }
        result.edges += n.deps.len();
        let mut values = [0u64; 128];
        for d in &n.deps {
            for (t, v) in values.iter_mut().zip(samples[d]) {
                *t = (*t).max(v);
            }
        }
        if n.status != TaskStatus::Done {
            if let Some(times) = history.get(n.role.dir()).filter(|v| v.len() >= 3) {
                for t in &mut values {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    *t = t.saturating_add(times[seed as usize % times.len()]);
                }
            } else {
                sampled = false;
            }
        }
        for (a, v) in draws.iter_mut().zip(values) {
            *a = (*a).max(v);
        }
        samples.insert(id.clone(), values);
        if admission::needs_doc_checkout(n) {
            result
                .gaps
                .push(format!("{} needs a scoped Docs checkout", n.id));
        }
    }
    if sampled && draws.iter().any(|x| *x > 0) {
        draws.sort();
        result.forecast_minutes =
            Some([draws[12], draws[64], draws[115]].map(|v| v.div_ceil(60000)));
    }
    result.longest = depths.values().max().map_or(0, |n| n + 1);
    result.peak = groups
        .values()
        .map(|g| g.iter().map(Vec::len).sum())
        .max()
        .unwrap_or(0);
    result.groups = groups.into_values().flatten().collect();
    result.steps = order.len();
    result.visible = dag.display_edges().values().map(Vec::len).sum();
    result.ready = dag.ready(&BTreeSet::new()).len();
    for id in order.iter().rev() {
        let n = dag.get(id).unwrap();
        let mut downstream = HashSet::new();
        for child in dag.dependents(id) {
            downstream.insert(child.clone());
            downstream.extend(desc[child].iter().cloned());
        }
        result.impacted.insert(id.clone(), downstream.len());
        desc.insert(id.clone(), downstream);
        let mut obs = history.get(n.role.dir()).cloned().unwrap_or_default();
        obs.sort();
        let cost = if n.status == TaskStatus::Done {
            0
        } else {
            obs.get(obs.len() / 2)
                .copied()
                .unwrap_or(60000)
                .clamp(1000, 86400000)
        };
        let child = dag
            .dependents(id)
            .iter()
            .max_by_key(|d| result.remaining[*d]);
        let weight = cost + child.map(|d| result.remaining[d]).unwrap_or(0);
        result.remaining.insert(id.clone(), weight);
        if let Some(c) = child {
            next.insert(id, c);
        }
    }
    let mut cur = order
        .iter()
        .filter(|id| dag.get(id).unwrap().status != TaskStatus::Done)
        .max_by_key(|id| result.remaining[*id]);
    while let Some(id) = cur {
        result.path.push(id.clone());
        cur = next.get(id).copied();
    }
    result
}
