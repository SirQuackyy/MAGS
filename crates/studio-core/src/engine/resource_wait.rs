//! Only known, temporary infrastructure failures can bypass the ordinary
//! task retry budget. A hold, policy denial or test assertion is never a pass.
use super::*;

pub(super) fn resource(why: &str) -> Option<&'static str> {
    let s = why.to_ascii_lowercase();
    if [
        "permission denied",
        "approval required",
        "unauthorized",
        "invalid credentials",
        "missing license",
        "test failed",
        "assertion failed",
        "compilation failed",
        "compile error",
        "merge conflict",
        "payment",
        "budget exceeded",
    ]
    .iter()
    .any(|v| s.contains(v))
    {
        return None;
    }
    if [
        "unity batch queue busy",
        "unity became busy while waiting for a batch slot",
        "unity editor is busy or the worktree is locked",
        "unity verification slot busy",
        "unity batch slot is busy",
    ]
    .iter()
    .any(|v| s.contains(v))
        || ((s.contains("unity queue")
            || s.contains("unity batch slot")
            || s.contains("unity batch queue")
            || s.contains("unity verification queue"))
            && [
                "occupied",
                "another verification",
                "stalled",
                "locked",
                "held by",
                "in use",
            ]
            .iter()
            .any(|v| s.contains(v)))
    {
        Some("Unity verification slot")
    } else if s.contains("mags stalled unity reload")
        || (s.contains("mags stopped unity")
            && (s.contains("run_tests") || s.contains("compile"))
            && s.contains("timeout"))
    {
        Some("Unity verification recovery")
    } else if (s.contains("thread/start failed") || s.contains("failed to initialize session"))
        && (s.contains("timed out")
            || s.contains("connection reset")
            || s.contains("temporarily unavailable")
            || s.contains("transport closed"))
    {
        Some("agent connection")
    } else {
        None
    }
}
impl Studio {
    pub(super) fn resource_ready(&self, idea: &str, id: &str) -> Result<bool> {
        let Some((resource, ready)) = self.db.worker_resource(idea, id)? else {
            return Ok(true);
        };
        let policy = self.team_autopilot_policy(self.cfg.read().autopilot.clone());
        if !policy.enabled || policy.stop_on_failure {
            let why = format!("Automatic retry for {resource} was turned off. Review the saved proposal and approve Retry failed tasks to continue.");
            let _ = self.db.with(|c| {
                c.execute(
                    "DELETE FROM resource_wait WHERE idea_id=? AND task_id=?",
                    [idea, id],
                )
            })?;
            let report = self
                .db
                .tasks(idea)?
                .into_iter()
                .find(|(n, _, _)| n.id == id)
                .and_then(|(_, _, s)| s)
                .unwrap_or_default();
            let report = report.lines().skip(1).collect::<Vec<_>>().join("\n");
            self.db.set_task_summary(
                idea,
                id,
                &format!(
                    "{why}\n{}",
                    report.replace(
                        "Waiting for the resource. MAGS will retry automatically when available.",
                        &why
                    )
                ),
            )?;
            self.fail_task(idea, id, &why);
            return Ok(false);
        }
        if crate::db::now_ms() < ready
            || matches!(
                self.gate.status(),
                crate::resilience::GateStatus::Paused { .. }
            )
        {
            return Ok(false);
        }
        if resource.starts_with("Unity") && !crate::unity::batch_available()? {
            return Ok(false);
        }
        Ok(true)
    }
}

// Migrate only a linked, approved failure for which this version actually
// has a remedy. New intentional cancellations and old superseded workflows
// must not be resurrected when the desktop opens.
impl Studio {
    pub(super) fn try_recover_backlog(self: &Arc<Self>, items: &[BacklogItem]) -> Result<()> {
        let Ok(policy) = self.can_automate() else {
            return Ok(());
        };
        if policy.stop_on_failure || self.active_features()? >= policy.max_parallel_features.max(1)
        {
            return Ok(());
        }
        for item in items.iter().filter(|i| i.status == BacklogStatus::Failed) {
            let Some(idea) = item.idea_id.as_deref() else {
                continue;
            };
            if self.budget.blocks_idea(idea)
                || self.executing.lock().contains(idea)
                || self
                    .db
                    .meta_get(&format!("resource-recovered:{idea}"))?
                    .is_some()
            {
                continue;
            }
            let tasks = self.db.tasks(idea)?;
            let failed = tasks
                .iter()
                .filter(|(t, _, _)| t.status == TaskStatus::Failed)
                .collect::<Vec<_>>();
            if failed.len() != 1 || tasks.iter().any(|(t, _, _)| !t.status.is_terminal()) {
                continue;
            }
            let (t, _, why) = failed[0];
            let message = why
                .as_deref()
                .unwrap_or_default()
                .lines()
                .last()
                .unwrap_or_default();
            let queue = message.starts_with("Agent blocked")
                && resource(message) == Some("Unity verification slot");
            let notes=policy.auto_resolve_conflicts && t.deps.iter().any(|dep|
               message==format!("harness error: merge conflict pulling {dep} into {}: .gamedev-agent/{}/MEMORY.md. Both branches preserved.",t.id,t.role.dir()));
            if (!queue && !notes) || (queue && !crate::unity::batch_available()?) {
                continue;
            }
            if self.check_declared_dependencies(idea).is_err()
                || self.ensure_open_workflow(idea).is_err()
            {
                continue;
            }
            let id = idea.to_owned();
            if !self
                .db
                .claim_recovered(&id, &t.id, why.as_deref().unwrap_or_default(), item.id)?
            {
                continue;
            }
            self.emit(StudioEvent::BacklogChanged);
            self.toast(
                "Resuming unfinished tasks",
                &format!("Recovered {}. Completed tasks are preserved.", t.title),
            );
            tokio::spawn(self.clone().execute(id));
            break;
        }
        Ok(())
    }
}
