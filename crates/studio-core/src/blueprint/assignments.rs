//! Resolve a consumer to the specific checkout that owns its input. Role
//! equality alone must never make unrelated artists wait for each other.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

impl FeatureBlueprint {
    pub(crate) fn review_roles(&self) -> BTreeSet<Role> {
        [Role::UnitySystems, Role::QaTelemetry]
            .into_iter()
            .chain(
                self.tasks
                    .iter()
                    .map(|t| t.role)
                    .filter(|r| r.produces_assets()),
            )
            .chain(self.assets.iter().map(|a| a.kind.owner()))
            .collect()
    }

    /// Normalize newly drafted cards before critique, including the visible DAG.
    /// Legacy cards keep their original JSON and can use unambiguous role edges.
    pub(crate) fn prepare_assignments(&mut self) -> Result<(), DagError> {
        let mut qa = self.tasks.iter().filter(|t| t.role == Role::QaTelemetry);
        if qa.next().is_none() || qa.next().is_some() {
            return Err(DagError::Asset(
                "include one independent final QA task".into(),
            ));
        }
        let mut owners = BTreeSet::new();
        let mut outputs = BTreeSet::new();
        for t in &self.tasks {
            owners.insert(t.role);
            outputs.extend(t.produces_assets.iter());
            for id in &t.consumes_assets {
                if !self.assets.iter().any(|a| &a.id == id) {
                    return Err(DagError::Asset(format!(
                        "{} consumes unknown asset {id}",
                        t.id
                    )));
                }
            }
        }
        for a in &self.assets {
            if !outputs.contains(&a.id) {
                return Err(DagError::Asset(format!(
                    "assign {} to a {} task in producesAssets",
                    a.id,
                    a.kind.owner()
                )));
            }
        }
        let dag = self.to_dag()?;
        let implementation: Vec<_> = self
            .tasks
            .iter()
            .filter(|t| t.role != Role::QaTelemetry)
            .map(|t| t.id.clone())
            .collect();
        for t in &mut self.tasks {
            t.deps = dag.get(&t.id).unwrap().deps.clone();
            if t.role == Role::QaTelemetry {
                t.deps = implementation.clone();
            }
        }
        self.activated_agents = owners.into_iter().collect();
        self.to_dag().map(|_| ())
    }

    pub(super) fn attach_producers(&self, nodes: &mut [TaskNode]) -> Result<(), DagError> {
        let mut manifest = BTreeMap::new();
        for a in &self.assets {
            if a.id.trim().is_empty() || manifest.insert(a.id.as_str(), a.kind.owner()).is_some() {
                return Err(DagError::Asset(format!(
                    "empty or duplicate manifest id {}",
                    a.id
                )));
            }
        }
        let mut assigned = BTreeMap::new();
        for t in &self.tasks {
            for id in &t.produces_assets {
                if manifest.get(id.as_str()) != Some(&t.role) {
                    return Err(DagError::Asset(format!(
                        "{} cannot produce {id}. Check the asset ID and specialist role",
                        t.id
                    )));
                }
                if assigned.insert(id.as_str(), t.id.as_str()).is_some() {
                    return Err(DagError::Asset(format!("multiple producers for {id}")));
                }
            }
        }
        for (id, role) in manifest {
            let candidates: Vec<_> = self
                .tasks
                .iter()
                .filter(|t| t.role == role)
                .map(|t| t.id.as_str())
                .collect();
            let owner = assigned.get(id).copied().or_else(|| {
                if !assigned.is_empty() {
                    return None;
                }
                if candidates.len() == 1 {
                    return Some(candidates[0]);
                }
                candidates.iter().copied().find(|t| *t == id)
            });
            let Some(owner) = owner else {
                return Err(DagError::Asset(format!(
                    "assign {id} to exactly one {role} producer"
                )));
            };
            for n in nodes
                .iter_mut()
                .filter(|n| n.consumes_assets.iter().any(|a| a == id))
            {
                if n.id == owner {
                    return Err(DagError::Asset(format!(
                        "{owner} consumes its own output {id}"
                    )));
                }
                if !n.deps.iter().any(|d| d == owner) {
                    n.deps.push(owner.to_owned())
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn two_artists() -> FeatureBlueprint {
        let mut b = crate::blueprint::tests::sample();
        let mut a = b.assets[0].clone();
        a.id = "island".into();
        b.assets.push(a);
        b.tasks[1].produces_assets = vec!["hook-model".into()];
        let mut t = b.tasks[1].clone();
        t.id = "island-kit".into();
        t.produces_assets = vec!["island".into()];
        b.tasks.push(t);
        b.tasks[2].consumes_assets.pop();
        b.tasks[2].deps.clear();
        b
    }
    #[test]
    fn only_actual_producer_blocks_wiring_and_qa_waits_for_both() {
        let mut b = two_artists();
        b.prepare_assignments().unwrap();
        assert_eq!(b.tasks[2].deps, ["hook"]);
        assert_eq!(b.tasks[3].deps.len(), 4);
        assert!(b.review_roles().contains(&Role::Modeling3d));
        let d = b.to_dag().unwrap();
        assert!(d.ready(&BTreeSet::new()).contains(&"island-kit".into()));
    }
    #[test]
    fn missing_duplicate_wrong_role_and_cycle_rejected() {
        for case in 0..5 {
            let mut b = two_artists();
            match case {
                0 => b.tasks[1].produces_assets.clear(),
                1 => b.tasks[4].produces_assets.push("hook-model".into()),
                2 => b.tasks[1].role = Role::UnitySystems,
                3 => b.tasks[1].deps.push("wire".into()),
                _ => b.tasks[2].consumes_assets.push("undeclared".into()),
            }
            assert!(b.prepare_assignments().is_err());
        }
    }
    #[test]
    fn specialist_review_includes_preproduction_and_vfx() {
        let mut b = two_artists();
        b.tasks[0].role = Role::AudioSound;
        b.assets[0].kind = AssetKind::Vfx;
        assert_eq!(b.review_roles().len(), 5);
    }
}
