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
        if let Some(why) = self.storage.state().reason() { bail!("{why}"); }
        self.can_continue_automation()
    }
    // Used for policy enrollment and work already claimed before a storage
    // hold. Existing ownership, manual controls, budget and capacity still apply.
    pub(super) fn can_continue_automation(&self) -> Result<AutopilotConfig> {
        ensure!(self.session_ready(), "Waiting for desktop reconnection");
        let p = self.team_autopilot_policy(self.cfg.read().autopilot.clone());
        ensure!(
            p.enabled && !self.draining()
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
        // A task that is parked on review, a predecessor, a resource backoff,
        // or a manual hold owns no execution capacity. A worker winding down
        // still owns its agent permit, even after the last result is saved.
        let rows = self.db.with(|c| {
            let mut st = c.prepare("SELECT t.idea_id,t.status,t.consumes,t.task_id,t.deps
                FROM tasks t JOIN ideas i ON i.id=t.idea_id
                WHERE i.gate='approved' AND (t.status='running' OR (
                    t.status IN ('pending','ready')
                    AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||i.id,'mags-pause:'||i.id||'/'||t.task_id))
                    AND NOT EXISTS(SELECT 1 FROM resource_wait w WHERE w.idea_id=t.idea_id AND w.task_id=t.task_id AND w.ready_ms>?1)
                    AND NOT EXISTS(SELECT 1 FROM json_each(t.deps) d LEFT JOIN tasks p ON p.idea_id=t.idea_id AND p.task_id=d.value WHERE p.status IS NOT 'done')))
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||i.id,'mags-cancelled:'||i.id,'discarded:'||i.id))")?;
            let rows = st.query_map([crate::db::now_ms()], |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        let mut active = HashSet::new();
        let mut accepted = HashMap::new();
        let mut registration = HashMap::new();
        for (id,status,assets,task,deps) in rows {
            if active.contains(&id) {continue;}
            if status != "running" {
                if *registration.entry(id.clone()).or_insert_with(|| !matches!(self.db.registration_required(&id), Ok(false))) {continue;}
                let deps: Vec<String> = serde_json::from_str(&deps)?;
                if self.budget.blocks_idea(&id) || self.input_wait(&id, &task).is_some()
                    || self.require_local_deliveries(&id, &deps).is_err()
                {
                    continue;
                }
                if let Some((resource, ready)) = self.db.worker_resource(&id, &task)? {
                    if !self.worker_resource_available(&resource, ready)? {
                        continue;
                    }
                }
                let needs:Vec<String>=serde_json::from_str(&assets)?;
                if !needs.is_empty() {
                    if !accepted.contains_key(&id) {accepted.insert(id.clone(),self.satisfied_assets(&id)?.0);}
                    if !needs.iter().all(|a|accepted[&id].contains(a)) {continue;}
                }
            }
            active.insert(id);
        }
        Ok(active.len())
    }
    pub(super) fn checked_inputs(&self, id: &str, auto: bool, bp: &FeatureBlueprint, saved_head: Option<&str>) -> Result<()> {
        self.ensure_open_workflow(id)?;
        let g = Graph::load(self, &self.db.backlog_items()?)?;
        let d = g.inspect(self, &g.key(id))?;
        d.require_ready()?;
        let linked_repair = self.db.meta_get(&format!("repair-draft-link:{id}"))?.is_some();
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
                linked_repair || self.db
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
        if linked_repair {
            ensure!(d.partial.is_empty(), "A linked repair cannot acquire additional unreviewed inputs");
            ensure!(self.seed_review_repair(id, auto, bp)?, "The saved repair link disappeared");
            return Ok(());
        }
        if let Some(pin) = bp.execution_base() {
            ensure!(d.partial.is_empty(), "An exact starting revision cannot import partial inputs");
            ensure!(self.db.meta_get(&format!("prepared-input:{id}"))?.is_none(),
                "An exact starting revision conflicts with a prepared input");
            let row = self.db.idea(id)?.context("Missing workflow")?;
            return self.seed_exact_base(id, &row.prompt, pin);
        }
        self.seed_inputs(id, &d, saved_head)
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

    pub(super) fn record_plan_failure(&self, id:&str, failure:&str) -> Result<()> {
        self.note_capacity(failure);
        let reason = if resource_wait::file_pressure(failure) {
            "The agent server reached its open-file limit before planning could start. MAGS can retry the original blueprint when capacity returns."
        } else if resource_wait::planning_disconnect(failure) || resource_wait::resource(failure).is_some() {
            "The planning service was temporarily unavailable. Check its connection before retrying this blueprint."
        } else {
            "The planner stopped before it could publish a verified blueprint. Inspect the desktop backlog for the failed step before retrying."
        };
        self.db.with(|c|c.execute("INSERT OR REPLACE INTO meta(key,value) SELECT 'mags-plan-error:'||?1,?2
            WHERE EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate IN ('drafting','revising','critiquing'))
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)",rusqlite::params![id,reason]))?;
        Ok(())
    }

    // Resume the original idea, preserving its queue key, references and
    // dependency edges. Never submit another copy of the user's request.
    fn retry_planner(self:&Arc<Self>,item:&BacklogItem, id:&str)->Result<()> {
        let Some(_claim) = self.draining.enter() else { return Ok(()) };
        if self.can_automate().is_err() || self.capacity_waiting() || self.budget.blocks_idea(id)
            || self.ensure_open_workflow(id).is_err() || self.autopilot.lock().submitting.contains(&item.id)
            || !self.db.claim_plan_retry(item,id)? {return Ok(());}
        self.autopilot.lock().submitting.insert(item.id);
        self.emit(StudioEvent::BacklogChanged);
        self.emit(StudioEvent::Gate { idea:id.to_owned(),state:GateState::Drafting });
        let (studio,idea,key)=(self.clone(),id.to_owned(),item.id);
        let class=router::classify_opts(&item.prompt,&item.labels,self.cfg.read().autopilot.quick_edit_auto);
        let planning_slot=self.planning_reservation(key);
        tokio::spawn(async move {
            let _slot=planning_slot;
            let result=async {
                studio.can_continue_automation()?;
                studio.clone().plan_checked(&idea,&class,false).await
            }.await;
            if let Err(e)=result {
                let why=format!("{e:#}");
                let _=studio.record_plan_failure(&idea,&why);
                let _=studio.db.with(|c|c.execute("UPDATE backlog SET status='failed',finished_ms=?3,note=?4
                    WHERE id=?1 AND idea_id=?2 AND status='running'
                    AND EXISTS(SELECT 1 FROM ideas WHERE id=?2 AND blueprint IS NULL AND gate IN ('drafting','critiquing','revising'))
                    AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?2,'mags-deleted:'||?2))",
                    rusqlite::params![key,idea,crate::db::now_ms(),why]));
            }
            drop(_slot);
        });
        Ok(())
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
        if self.db.meta_get(&format!("repair-draft-link:{id}"))?.is_some() {
            // The approved producer scope and immutable reviewer finding bind
            // this card. A general replan could change its authorized targets.
            ensure!(self.auto_review_repairs_enabled(&p), "Manual repair approval required");
        } else {
            let signature = stamp(bp, &d)?;
            let previous = self.db.meta_get(&format!("blueprint-attempt:{id}"))?;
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
        if let Err(e)=g.record_holds(self){self.log(Level::Warn,"planning",format!("Could not update dependency counts: {e}"));}
        if let Err(e)=g.project_links(self).and_then(|links|self.db.plan_links(&links)){
            self.log(Level::Warn,"planning",format!("Cannot persist project dependency index: {e}"));
        }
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
                } else if let Some(note)=self.review_repair_wait(id)? {
                    note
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
        if self.auto_review_repairs_enabled(p) {
            let repair_ids = self.db.with(|db| {
                let mut stmt = db.prepare(
                    "SELECT id FROM ideas WHERE gate='awaiting-approval' AND source='producer-repair' ORDER BY seq",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_,String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            for id in repair_ids {
                if !cards.iter().any(|(row, _)| row.id == id) {
                    if let Some(row) = self.db.idea(&id)? {
                        cards.push((row, None));
                    }
                }
            }
        }
        // Within the same user priority give upstream contracts the first
        // open planning slot. Recheck actual dependency evidence in try_card.
        let priority=items.iter().map(|i|(i.id,i.priority)).collect::<HashMap<_,_>>();
        cards.sort_by_cached_key(|(row,q)|{
            let impact=self.db.project_impact(&row.id).unwrap_or_default();
            (q.and_then(|k|priority.get(&k).copied()).unwrap_or(3),std::cmp::Reverse(impact.workflows.len()))
        });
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
        if self.capacity_waiting(){return Ok(waits);}
        if !p.stop_on_failure {
            for it in items.iter().filter(|i|i.status==BacklogStatus::Failed) {
                if !free() || self.capacity_waiting(){break;}
                let Some(id)=it.idea_id.as_deref() else {continue};
                let note=it.note.as_deref().unwrap_or_default();
                let interrupted=note=="Planning interrupted. Re-queue the blueprint.";
                if !(interrupted || resource_wait::file_pressure(note) ||
                    resource_wait::planning_disconnect(note)) || !self.planning_only(it) {continue;}
                let count=self.db.meta_get(&format!("planner-backoff:{id}"))?
                    .and_then(|n|n.parse::<u32>().ok()).unwrap_or(0).min(5);
                if it.finished_ms.is_some_and(|t|crate::db::now_ms().saturating_sub(t)<30_000_i64 << count){continue;}
                let Ok(d)=g.inspect(self,&g.key(id)) else{continue;};
                if !p.plan_ahead && (!d.waits.is_empty() || self.active_features()?>=p.max_parallel_features.max(1)) {continue;}
                self.retry_planner(it,id)?;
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

impl Studio {
    pub(super) fn declared_workflow_edges(&self)->Result<HashMap<String,Vec<(String,Option<String>)>>>{
        Graph::load(self,&self.db.backlog_items()?).map(|g|g.workflow_edges())
    }
}
