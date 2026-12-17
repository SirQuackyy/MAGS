//! Read-only task input inspection. This is historical evidence, never permission
//! to execute a task, accept its assets, or merge a workflow into the project.
use super::*;

mod ancestry;

impl Studio {
    /// Called on the blocking pool at the user's request. In particular,
    /// delivery() validates file and importer hashes and can be expensive.
    pub fn inspect_task_inputs(&self, idea: &str, task: &str) -> Result<Vec<String>> {
        let row = self
            .db
            .idea(idea)?
            .context("Workflow is no longer available.")?;
        ensure!(
            row.gate == GateState::Approved,
            "This workflow has no approved execution plan."
        );
        let bp = row
            .blueprint
            .context("The approved blueprint is unavailable.")?;
        let plan = self
            .execution_plan(idea)?
            .context("No recorded execution plan for this workflow.")?;
        ensure!(
            planning::digest(&bp)? == plan.revision,
            "The saved blueprint changed. Review it again."
        );
        let approved = bp.to_dag()?;
        let live = self.load_dag(idea)?;
        let selected = approved
            .get(task)
            .context("Task is absent from the approved plan.")?;
        let current = live.get(task).context("Task is no longer available.")?;
        let agrees = |a: &TaskNode, b: &TaskNode| {
            a.role == b.role && a.deps == b.deps && a.consumes_assets == b.consumes_assets
        };
        ensure!(
            agrees(selected, current),
            "Task dependencies or owner changed after approval."
        );
        let key = format!("inputs-v1:{idea}:{task}");
        let raw = self
            .db
            .meta_get(&key)?
            .context("No input snapshot yet. Check the prerequisites below.")?;
        let input: Input = serde_json::from_str(&raw).context("Unreadable input receipt.")?;
        ensure!(
            input.task == task
                && input.role == selected.role
                && input.plan == plan
                && input.predecessors.len() == current.deps.len()
                && current
                    .deps
                    .iter()
                    .all(|id| input.predecessors.contains_key(id)),
            "Input receipt does not match this task and plan."
        );
        let mut parents = Vec::new();
        let mut pinned = Vec::new();
        let mut observations = BTreeMap::new();
        let mut remember = |key: String| -> Result<Option<String>> {
            let value = self.db.meta_get(&key)?;
            if let Some(prior) = observations.insert(key, value.clone()) {
                ensure!(prior == value, "A dependency changed during inspection.");
            }
            Ok(value)
        };
        for id in &current.deps {
            let producer = live.get(id).context("A dependency disappeared.")?;
            ensure!(
                approved.get(id).is_some_and(|spec| agrees(spec, producer))
                    && producer.status == TaskStatus::Done
                    && !self.db.manually_paused(idea, Some(id))?,
                "Dependency {id} is incomplete, on hold or no longer matches the plan."
            );
            remember(format!("output-v1:{idea}:{id}"))?;
            let receipt = self
                .delivery(idea, id)
                .with_context(|| {
                    format!("Cannot verify {id}. Check its output and asset receipts.")
                })?
                .with_context(|| format!("No pinned output for {id}."))?;
            ensure!(
                receipt.input.role == producer.role
                    && receipt.input.plan == plan
                    && input.predecessors[id] == receipt.commit,
                "Task used an older or mismatched output from {id}."
            );
            parents.push((id.as_str(), input.predecessors[id].as_str()));
            pinned.push(id.as_str());
        }
        let repo = Repository::open(&self.paths.root).context("Project repository unavailable.")?;
        let mut lines = vec![
            format!("Plan base · {}", plan.base),
            format!("Input snapshot · {}", input.snapshot),
        ];
        lines.extend(ancestry::composition(
            &repo,
            &plan.base,
            &input.snapshot,
            &parents,
        )?);
        if current.status == TaskStatus::Done {
            remember(format!("output-v1:{idea}:{task}"))?;
            let delivery = self
                .delivery(idea, task)
                .context("Cannot verify the selected output.")?
                .context("No pinned output for the completed task.")?;
            ensure!(
                delivery.input == input,
                "Task output was recorded against different inputs."
            );
            lines.push(format!("Task output · {}", delivery.commit));
        }
        let upstream_key = format!("blueprint-inputs:{idea}");
        let upstream = self.db.meta_get(&upstream_key)?;
        if let Some(raw) = &upstream {
            let entries: Vec<(String, String, String)> =
                serde_json::from_str(raw).context("Cannot read upstream workflow inputs.")?;
            let head = repo.head()?.peel_to_commit()?.id();
            // A task can consume an approved producer before its *workflow*
            // reaches the project. Keep this gate distinct from composition.
            for (producer, source, sha) in entries {
                let expected = ancestry::exact(&sha)?;
                let label = format!("Project input · {producer}/{source} · {expected}");
                if remember(format!("main-merge-undone:{producer}"))?.is_some() {
                    lines.push(format!("{label} · merge undone"));
                    continue;
                }
                let Some(merge) = remember(main_merge_key(&producer))? else {
                    lines.push(format!("{label} · no project merge receipt"));
                    continue;
                };
                let saved: Value =
                    serde_json::from_str(&merge).context("Unreadable project merge receipt.")?;
                let merged = ancestry::exact(
                    saved["commit"]
                        .as_str()
                        .context("Missing project merge identity.")?,
                )?;
                let included = ancestry::includes(&repo, head, merged)?
                    && ancestry::includes(&repo, merged, expected)?;
                lines.push(if included {
                    format!("{label} · project merge {merged} in {head}")
                } else {
                    format!("{label} · merge {merged} does not connect this input to {head}")
                });
            }
            ensure!(
                repo.head()?.peel_to_commit()?.id() == head,
                "Project moved during inspection."
            );
        }
        // Never combine an old consumed revision with a new output or plan.
        let end = self.load_dag(idea)?;
        ensure!(
            end.get(task) == Some(current)
                && self.execution_plan(idea)?.as_ref() == Some(&plan)
                && self.db.meta_get(&key)?.as_ref() == Some(&raw)
                && self.db.meta_get(&upstream_key)? == upstream
                && self
                    .db
                    .idea(idea)?
                    .is_some_and(|end| end.gate == GateState::Approved
                        && end.blueprint.as_ref() == Some(&bp)),
            "Workflow changed during inspection. Check again."
        );
        for id in pinned {
            ensure!(
                end.get(id) == live.get(id) && !self.db.manually_paused(idea, Some(id))?,
                "Dependency {id} changed during inspection."
            );
        }
        for (key, previous) in observations {
            ensure!(
                self.db.meta_get(&key)? == previous,
                "A receipt changed during inspection."
            );
        }
        Ok(lines)
    }
}
