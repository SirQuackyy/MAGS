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
        self.resolve_staged_reviews()?;
        self.expand_reviews()?;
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

    // Newly drafted cards only, before critique and approval. Never mutate a
    // persisted card or infer approval from the existence of a staged file.
    pub(crate) fn resolve_staged_reviews(&mut self) -> Result<(), DagError> {
        let by_id: BTreeMap<_, _> = self
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.clone(), i))
            .collect();
        for a in &self.assets {
            let owners: Vec<_> = self
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.produces_assets.contains(&a.id))
                .map(|(i, _)| i)
                .collect();
            let [owner] = owners.as_slice() else { continue };
            let submitters: Vec<_> = self
                .tasks
                .iter()
                .enumerate()
                .filter(|(i, t)| {
                    *i != *owner
                        && t.role == a.kind.owner()
                        && t.consumes_assets.contains(&a.id)
                        && t.detail.contains("submit_for_review")
                        && t.title.to_ascii_lowercase().contains("submit")
                })
                .map(|(i, _)| i)
                .collect();
            if submitters.is_empty() {
                continue;
            }
            let invalid = || {
                DagError::Asset(format!("Unclear staged review for {}. Use a single specialist submit task as producesAssets owner. Draft and specialist reviewers must depend on task IDs and the pinned candidate hash, never on approval of their own input.",a.id))
            };
            let [submit] = submitters.as_slice() else {
                return Err(invalid());
            };
            if self.tasks[*owner].role != a.kind.owner()
                || self.tasks[*owner].detail.contains("submit_for_review")
            {
                return Err(invalid());
            }
            let mut staging = BTreeSet::new();
            let mut stack = vec![*submit];
            while let Some(i) = stack.pop() {
                if !staging.insert(i) {
                    continue;
                }
                for dep in &self.tasks[i].deps {
                    stack.push(*by_id.get(dep).ok_or_else(invalid)?);
                }
            }
            if !staging.contains(owner) {
                return Err(invalid());
            }
            let self_owner_id = self.tasks[*owner].id.clone();
            for i in staging {
                let t = &mut self.tasks[i];
                if !t.consumes_assets.contains(&a.id) {
                    continue;
                }
                let detail = t.detail.to_ascii_lowercase();
                let review = t.title.to_ascii_lowercase().contains("review")
                    || detail.contains("review only");
                if i == *owner
                    || t.role == Role::QaTelemetry
                    || (i != *submit && !review)
                    || !t.deps.contains(&self_owner_id)
                {
                    return Err(invalid());
                }
                t.consumes_assets.retain(|v| v != &a.id);
                t.detail.push_str(&format!(" Inspect the existing staged {} by path and SHA-256. Reject stale or missing evidence. Repeat affected reviews if bytes change. Do not regenerate paid output.",a.id));
            }
            self.tasks[*owner].produces_assets.retain(|v| v != &a.id);
            self.tasks[*submit].produces_assets.push(a.id.clone());
        }
        Ok(())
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
    fn draft_review_and_submission_do_not_wait_on_their_own_approval() {
        let mut b = two_artists();
        let mut reviewer = b.tasks[2].clone();
        reviewer.title = "Review staged candidate".into();
        reviewer.deps = vec!["hook".into()];
        reviewer.id = "review".into();
        reviewer.consumes_assets = vec!["hook-model".into()];
        let mut submit = b.tasks[1].clone();
        submit.id = "submit".into();
        submit.title = "Reconcile and submit".into();
        submit.detail = "Use submit_for_review for hook-model".into();
        submit.deps = vec!["hook".into(), "review".into()];
        submit.produces_assets.clear();
        submit.consumes_assets = reviewer.consumes_assets.clone();
        b.tasks[2].consumes_assets = reviewer.consumes_assets.clone();
        b.tasks.extend([reviewer, submit]);
        b.prepare_assignments().unwrap();
        assert!(b.tasks[1].produces_assets.is_empty());
        assert!(b.tasks[5].consumes_assets.is_empty() && b.tasks[6].consumes_assets.is_empty());
        assert_eq!(b.tasks[6].produces_assets, ["hook-model"]);
        assert!(b.tasks[2].deps.contains(&"submit".into()));
        assert_eq!(b.tasks[2].consumes_assets, ["hook-model"]);
    }
    #[test]
    fn replay_staged_handoff_from_a_private_card() {
        let Ok(file) = std::env::var("MAGS_TEST_STAGED_CARD") else {
            return;
        };
        let mut b: FeatureBlueprint =
            serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let original = b.clone();
        b.prepare_assignments().unwrap();
        let task = |id: &str| b.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(task("submit-sheet").produces_assets, ["CS01"]);
        for name in ["check-form", "check-poses", "submit-sheet"] {
            assert!(task(name).consumes_assets.is_empty());
        }
        assert!(task("draw-crew").produces_assets.is_empty());
        assert_eq!(task("verify-sheet").consumes_assets, ["CS01"]);
        assert_eq!(b.assets, original.assets);
        let mut dag = b.to_dag().unwrap();
        for id in ["pin-scale", "check-reuse", "draw-crew"] {
            dag.set_status(id, TaskStatus::Done);
        }
        assert_eq!(dag.ready(&BTreeSet::new()), ["check-form", "check-poses"]);
        for id in ["check-form", "check-poses"] {
            dag.set_status(id, TaskStatus::Done);
        }
        assert_eq!(dag.ready(&BTreeSet::new()), ["submit-sheet"]);
        dag.set_status("submit-sheet", TaskStatus::Done);
        assert!(dag.ready(&BTreeSet::new()).is_empty());
        assert_eq!(
            dag.ready(&BTreeSet::from(["CS01".into()])),
            ["verify-sheet"]
        );
    }
    #[test]
    fn specialist_review_includes_preproduction_and_vfx() {
        let mut b = two_artists();
        b.tasks[0].role = Role::AudioSound;
        b.assets[0].kind = AssetKind::Vfx;
        assert_eq!(b.review_roles().len(), 5);
    }
}
