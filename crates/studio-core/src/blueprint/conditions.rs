//! Conditions refer exclusively to immutable facts on the proposed card.
//! They add prerequisites. No condition can remove a declared dependency.
use super::*;
use std::collections::BTreeSet;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Dependency {
    pub task: String,
    pub kind: Kind,
    pub all: Vec<String>,
    pub none: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Conditional,
    Optional,
    Advisory,
}

impl FeatureBlueprint {
    pub(super) fn resolve_rules(&self, nodes: &mut [TaskNode]) -> Result<(), DagError> {
        let facts: BTreeSet<_> = self
            .tasks
            .iter()
            .flat_map(|t| [format!("task/{}", t.id), format!("role/{}", t.role.dir())])
            .chain(self.assets.iter().map(|a| format!("asset/{}", a.id)))
            .collect();
        for (t, node) in self.tasks.iter().zip(nodes) {
            if t.contract.rules.len() > 64 || t.contract.handoff_review {
                return Err(DagError::Asset(format!(
                    "Expand or revise the draft before approving {}",
                    t.id
                )));
            }
            for rule in &t.contract.rules {
                let valid = |s: &String| {
                    s.split_once('/').is_some_and(|(k, v)| {
                        matches!(k, "role" | "asset" | "task")
                            && !v.is_empty()
                            && v.len() <= 128
                            && v.bytes().all(|c| {
                                c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')
                            })
                    })
                };
                if rule.task.is_empty()
                    || rule.task == t.id
                    || rule.all.len() + rule.none.len() > 32
                    || !rule.all.iter().chain(&rule.none).all(valid)
                    || rule.all.iter().any(|s| rule.none.contains(s))
                {
                    return Err(DagError::Asset(format!("Invalid dependency on {}", t.id)));
                }
                if rule.all.iter().any(|s| !facts.contains(s))
                    || rule.none.iter().any(|s| facts.contains(s))
                {
                    continue;
                }
                match rule.kind {
                    Kind::Conditional => {
                        if !node.deps.contains(&rule.task) {
                            node.deps.push(rule.task.clone())
                        }
                    }
                    Kind::Optional | Kind::Advisory => {
                        if facts.contains(&format!("task/{}", rule.task)) {
                            node.detail.push_str(&format!("\nNon-blocking {:?} input from {}. Only use independently verified work if available.",rule.kind,rule.task))
                        }
                    }
                }
            }
        }
        Ok(())
    }
    // Consume each explicit expansion once, before specialist critique.
    pub(super) fn expand_reviews(&mut self) -> Result<(), DagError> {
        let requested: Vec<_> = self
            .tasks
            .iter()
            .filter(|t| t.contract.handoff_review)
            .cloned()
            .collect();
        if requested.len() > 32 {
            return Err(DagError::Asset("Split the large handoff plan".into()));
        }
        for t in requested {
            let id = format!("review-{}", t.id);
            if t.role == Role::QaTelemetry
                || t.contract.read_only
                || self.tasks.iter().any(|s| s.id == id)
            {
                return Err(DagError::Asset(format!("Ambiguous review for {}", t.id)));
            }
            for other in &mut self.tasks {
                if other.id == t.id {
                    other.contract.handoff_review = false;
                    continue;
                }
                if other.deps.contains(&t.id)
                    || other.contract.inputs.iter().any(|v|!v.optional && v.producer==t.id)
                    || other
                        .consumes_assets
                        .iter()
                        .any(|a| t.produces_assets.contains(a))
                {
                    if !other.deps.contains(&id) {
                        other.deps.push(id.clone())
                    }
                }
                for mut r in other.contract.rules.clone() {
                    if r.task == t.id && r.kind == Kind::Conditional {
                        r.task = id.clone();
                        other.contract.rules.push(r)
                    }
                }
            }
            let pos = self.tasks.iter().position(|s| s.id == t.id).unwrap() + 1;
            self.tasks.insert(pos, BlueprintTask{
                id,title:format!("Review {}",t.title),detail:format!("Read-only handoff review. Verify the sealed output of {} against its acceptance criteria and report evidence. Do not edit, submit, regenerate or purchase anything. Report STATUS: NEEDS_REPAIR with a concrete finding if the producer must fix a failed check. Report STATUS: BLOCKED for missing access, tooling or owner decisions.",t.id),
                role:t.role,deps:vec![t.id],consumes_assets:vec![],produces_assets:vec![],persona:None,
                contract:TaskContract{read_only:true,..Default::default()}
            });
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_and_expansion_are_stable_and_cannot_erase_gates() {
        let mut b = quick_edit_blueprint("fix");
        b.tasks[0].id = "a".into();
        b.tasks[0].contract.handoff_review = true;
        let mut c = b.tasks[0].clone();
        c.id = "b".into();
        c.contract.handoff_review = false;
        c.contract.rules = vec![
            Dependency {
                task: "a".into(),
                kind: Kind::Conditional,
                all: vec!["task/a".into()],
                none: vec!["asset/missing".into()],
            },
            Dependency {
                task: "missing".into(),
                kind: Kind::Optional,
                all: vec![],
                none: vec![],
            },
        ];
        b.tasks.push(c);
        assert!(b.to_dag().is_err());
        b.expand_reviews().unwrap();
        let saved = b.clone();
        b.expand_reviews().unwrap();
        assert_eq!(b, saved);
        assert!(b.tasks[1].contract.read_only);
        assert_eq!(
            b.to_dag().unwrap().get("b").unwrap().deps,
            ["a", "review-a"]
        );
        b.tasks[0].deps.push("b".into());
        assert!(b.to_dag().is_err());
        b.tasks[2].contract.rules[0].all = vec!["exec/script".into()];
        assert!(b.to_dag().is_err());
    }
}
