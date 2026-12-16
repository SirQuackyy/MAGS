//! Read-only planning can run ahead. Approval, task launch and projection into
//! the main project are distinct decisions with different prerequisites.
use super::*;
use crate::config::AutopilotConfig;
use crate::db::IdeaRow;
use anyhow::ensure;
use graph::{Dependencies, Graph};
mod graph;
mod inputs;
mod review;

pub(super) fn digest(v: &impl serde::Serialize) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(Sha256::digest(serde_json::to_vec(v)?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
fn stamp(bp: &FeatureBlueprint, d: &Dependencies) -> Result<String> {
    digest(&("specialist-review-v1", bp, &d.inputs, &d.messages))
}
impl Studio {
    pub fn enqueue_proposals(&self, picked: &[BacklogProposal]) -> Result<Vec<i64>> {
        let ids = self.db.enqueue_group(picked)?;
        self.emit(StudioEvent::BacklogChanged);
        self.wake.notify_waiters();
        Ok(ids)
    }
    pub(super) fn ensure_open_workflow(&self, id: &str) -> Result<()> {
        for k in [
            "mags-pause",
            "mags-deleted",
            "mags-cancelled",
            "discarded",
            "main-merge-undone",
            "merge-blocked",
        ] {
            ensure!(
                self.db.meta_get(&format!("{k}:{id}"))?.is_none(),
                "Workflow held ({k})"
            );
        }
        Ok(())
    }
    pub(super) fn can_automate(&self) -> Result<AutopilotConfig> {
        let p = self.team_autopilot_policy(self.cfg.read().autopilot.clone());
        ensure!(
            p.enabled
                && !self
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire),
            "Autopilot off"
        );
        ensure!(
            self.autopilot.lock().stopped.is_none(),
            "Stopped after failure"
        );
        if let Some(why) = self.budget.autopilot_block() {
            bail!("{why}")
        }
        ensure!(
            !matches!(
                self.gate.status(),
                crate::resilience::GateStatus::Paused { .. }
            ),
            "Waiting for rate limit"
        );
        Ok(p)
    }
    pub(super) fn active_features(&self) -> Result<usize> {
        self.db.with(|c|c.query_row("SELECT count(*) FROM ideas i WHERE gate='approved'
            AND EXISTS(SELECT 1 FROM tasks t WHERE t.idea_id=i.id AND t.status IN ('pending','ready','running','paused','awaiting-review'))
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||i.id,'mags-cancelled:'||i.id,'discarded:'||i.id,'merge-done:'||i.id))",[],|r|r.get::<_,i64>(0).map(|n|n as usize)))
    }
    pub(super) fn checked_inputs(&self, id: &str, auto: bool, bp: &FeatureBlueprint) -> Result<()> {
        self.ensure_open_workflow(id)?;
        let g = Graph::load(self, &self.db.backlog_items()?)?;
        let d = g.inspect(self, &g.key(id))?;
        d.require_ready()?;
        if auto {
            let p = self.can_automate()?;
            ensure!(
                !self.budget.blocks_idea(id)
                    && self.active_features()? < p.max_parallel_features.max(1),
                "Waiting for a workflow slot or budget"
            );
            let blocks = autopilot::auto_approve_blockers(bp, &p);
            ensure!(blocks.is_empty(), "{}", blocks.join(" · "));
            ensure!(
                self.db
                    .meta_get(&format!("blueprint-attempt:{id}"))?
                    .as_deref()
                    == Some(&stamp(bp, &d)?),
                "Inputs changed. Reviewing the blueprint again."
            );
            ensure!(
                self.db
                    .meta_get(&format!("mags-plan-error:{id}"))?
                    .is_none(),
                "Planning failed"
            );
        }
        self.seed_inputs(id, &d)
    }

    fn note(&self, item: Option<i64>, text: &str) -> Result<()> {
        if let Some(n) = item {
            if self
                .db
                .queue_note(n, &text.chars().take(560).collect::<String>())?
            {
                self.emit(StudioEvent::BacklogChanged);
            }
        }
        Ok(())
    }
    fn planning_only(&self, it: &BacklogItem) -> bool {
        let t = &it.prompt;
        !t.trim_start().starts_with("remember:")
            && !crate::agent_jobs::is_job(t)
            && crate::deps_update::backlog_marker(t).is_none()
            && crate::coverage::tasks::backlog_marker(t).is_none()
            && matches!(
                router::classify_opts(t, &it.labels, self.cfg.read().autopilot.quick_edit_auto)
                    .kind,
                TaskKind::FullFeature | TaskKind::CodeOnly | TaskKind::AssetOnly
            )
    }

    async fn try_card(
        self: &Arc<Self>,
        g: &Graph,
        row: &IdeaRow,
        queue: Option<i64>,
        can_review: bool,
    ) -> Result<String> {
        let id = &row.id;
        self.ensure_open_workflow(id)?;
        let d = g.inspect(self, &g.key(id))?;
        d.require_ready()?;
        let p = self.can_automate()?;
        ensure!(p.auto_approve_blueprints, "Manual approval required");
        ensure!(!self.budget.blocks_idea(id), "Waiting for budget");
        ensure!(
            self.db
                .meta_get(&format!("mags-plan-error:{id}"))?
                .is_none(),
            "Review interrupted. Retry the blueprint."
        );
        let bp = row.blueprint.as_ref().context("No blueprint available")?;
        let signature = stamp(bp, &d)?;
        let previous = self.db.meta_get(&format!("blueprint-attempt:{id}"))?;
        // All old cards lack fresh critic receipts. Reassess them once, never
        // turn an absent / malformed critic response into an implicit pass.
        if previous.as_deref() != Some(&signature) {
            ensure!(can_review, "Waiting for a planning slot");
            if self.db.claim_revision(id, bp, &signature)? {
                self.emit(StudioEvent::Gate {
                    idea: id.clone(),
                    state: GateState::Revising,
                });
                self.schedule_reassessment(row, queue);
            }
            return Ok("Rechecking blueprint against available inputs".into());
        }
        let blockers = autopilot::auto_approve_blockers(bp, &p);
        ensure!(blockers.is_empty(), "{}", blockers.join(" · "));
        ensure!(
            self.active_features()? + self.autopilot.lock().immediate.len()
                < p.max_parallel_features.max(1),
            "Ready · waiting for an execution slot"
        );
        let revision = digest(bp)?;
        let ticket = format!("autopilot-approved:{id}:{revision}");
        self.clone()
            .decide_gate_checked(
                id.clone(),
                GateDecision::Approve,
                Some((&ticket, &revision)),
            )
            .await?;
        self.log(
            Level::Info,
            "autopilot",
            format!("Approved {id} after dependency and review checks"),
        );
        Ok("Approved · starting tasks".into())
    }

    // Rebuild from durable state on wake, after approvals / merges and on the
    // fallback tick. Waiting cards do not consume an execution slot.
    pub(super) async fn advance_plans(
        self: &Arc<Self>,
        p: &AutopilotConfig,
        items: &[BacklogItem],
    ) -> Result<Vec<String>> {
        let g = Graph::load(self, items)?;
        let limit = if p.plan_ahead {
            self.cfg.read().harness.max_parallel_agents.clamp(1, 4)
        } else {
            1
        };
        let free = || {
            let a = self.autopilot.lock();
            a.submitting.len() + a.revising.len() < limit
        };
        let mut waits = vec![];
        let mut cards = Vec::new();
        for it in items
            .iter()
            .filter(|it| it.status == BacklogStatus::Running)
        {
            let Some(id) = &it.idea_id else { continue };
            let Some(row) = self.db.idea(id)? else {
                continue;
            };
            if row.gate == GateState::AwaitingApproval {
                cards.push((row, Some(it.id)));
            } else if row.gate == GateState::Approved {
                let waiting=self.db.with(|c|c.query_row("SELECT group_concat(w.task_id||' · '||w.resource, ', ') FROM resource_wait w JOIN tasks t USING(idea_id,task_id) WHERE w.idea_id=? AND t.status='pending'",[id],|r|r.get::<_,Option<String>>(0)))?;
                let note = if self.db.manually_paused(id, None)? {
                    "Paused"
                } else if self.db.meta_get(&format!("merge-blocked:{id}"))?.is_some() {
                    "Waiting for merge review"
                } else if let Some(why)=waiting {
                    self.note(Some(it.id),&format!("Waiting to retry automatically · {why}"))?;
                    continue;
                } else {
                    "Running tasks"
                };
                self.note(Some(it.id), note)?;
            }
        }
        for (k, _) in self.db.meta_prefixed("auto-plan:")? {
            let id = &k["auto-plan:".len()..];
            if let Some(row) = self.db.idea(id)? {
                if row.gate == GateState::AwaitingApproval
                    && !items.iter().any(|it| it.idea_id.as_deref() == Some(id))
                {
                    cards.push((row, None))
                }
            }
        }
        for (row, queue) in cards {
            let result = self.try_card(&g, &row, queue, free()).await;
            let msg = result.unwrap_or_else(|e| e.to_string());
            self.note(queue, &msg)?;
            if !msg.starts_with("Approved") {
                waits.push(format!(
                    "{} · {msg}",
                    queue.map(|n| format!("#{n}")).unwrap_or(row.title)
                ))
            }
        }
        let mut ready = vec![];
        for it in items.iter().filter(|it| it.status == BacklogStatus::Queued) {
            let key = format!("#{}", it.id);
            let d = match g.inspect(self, &key) {
                Ok(d) => d,
                Err(e) => {
                    self.note(Some(it.id), &format!("Check dependencies · {e}"))?;
                    waits.push(e.to_string());
                    continue;
                }
            };
            let can_plan = self.planning_only(it);
            if !d.waits.is_empty() && (!can_plan || !p.plan_ahead) {
                self.note(Some(it.id), &format!("Waiting for {}", d.waits.join(", ")))?;
                continue;
            }
            ready.push((!d.waits.is_empty(), it, can_plan));
        }
        ready.sort_by_key(|(waiting, _, _)| *waiting);
        for (_, it, can_plan) in ready {
            if self.can_automate().is_err() {
                break;
            }
            let full = self.active_features()? + self.autopilot.lock().immediate.len()
                >= p.max_parallel_features.max(1);
            if can_plan && p.plan_ahead {
                if !free() {
                    continue;
                }
            } else if full || (!p.plan_ahead && !free()) {
                continue;
            }
            if !p.plan_ahead
                && can_plan
                && self.active_features()? >= p.max_parallel_features.max(1)
            {
                continue;
            }
            self.launch_backlog_item(it.clone(), can_plan)?;
            if !p.plan_ahead {
                break;
            }
        }
        Ok(waits)
    }
}
#[cfg(test)]
mod tests;

impl Studio {
    pub(super) fn check_declared_dependencies(&self, id: &str) -> Result<()> {
        let g = Graph::load(self, &self.db.backlog_items()?)?;
        g.inspect(self, &g.key(id))?.require_ready()
    }
}
