//! Admission barrier. This never sends an interrupt, pauses a user task,
//! consumes a retry or treats queued prerequisites as running work.
use super::*;
use std::sync::atomic::Ordering;
impl Studio {
    pub fn draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }
    pub fn start_drain(&self) -> Result<()> {
        anyhow::ensure!(
            !self.draining.swap(true, Ordering::AcqRel),
            "A transfer is already pending"
        );
        if let Err(e) = self.db.meta_set("service-drain-v2", &crate::db::now_ms().to_string()) {
            self.draining.store(false, Ordering::Release);
            return Err(e);
        }
        self.wake.notify_waiters();
        Ok(())
    }
    pub fn abort_drain(self: &Arc<Self>) {
        self.draining.store(false, Ordering::Release);
        let _ = self.db.meta_delete("service-drain-v2");
        // Schedulers that exited on the admission barrier can reattach to
        // pending work. Never reinterpret a still-live turn as a crash.
        for idea in self.db.ideas().unwrap_or_default() {
            if idea.gate != GateState::Approved
                || self.executing.lock().contains(&idea.id)
                || self.running.lock().iter().any(|(i, _)| i == &idea.id)
            {
                continue;
            }
            let Ok(tasks) = self.db.tasks(&idea.id) else { continue };
            if !tasks.iter().any(|(t, _, _)| t.status == TaskStatus::Running)
                && tasks.iter().any(|(t, _, _)| !t.status.is_terminal())
            {
                tokio::spawn(self.clone().execute(idea.id));
            }
        }
        self.wake.notify_waiters();
    }
    pub fn drained(&self) -> bool {
        if !self.draining()
            || self.running_count() != 0
            || !self.executing.lock().is_empty()
            || !self.runners.active().is_empty()
            || self.parallel.available_permits() < self.cfg.read().harness.max_parallel_agents.max(1) as usize
        {
            return false;
        }
        {
            let ap = self.autopilot.lock();
            if !ap.submitting.is_empty() || !ap.revising.is_empty() {
                return false;
            }
        }
        self.db
            .with(|c| {
                c.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM tasks WHERE status='running')
          AND NOT EXISTS(SELECT 1 FROM meta WHERE key GLOB 'merge-recheck:*' OR key GLOB 'blueprint-flight:*'
           OR key GLOB 'mags-drain:*' OR (key GLOB 'merge-repair:*' AND CASE WHEN json_valid(value)
           THEN json_extract(value,'$.stage') IN ('working','queued','checking','validating') ELSE 1 END))",
                    [],
                    |r| r.get::<_, bool>(0),
                )
            })
            .unwrap_or(false)
    }
}

impl Studio {
    pub(super) fn validation_version(&self) -> Result<String> {
        let policy = self.paths.root.join(".gamedev-agent/architecture.toml");
        let text = match std::fs::read_to_string(policy) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        planning::digest(&(
            "rules-v2",
            include_str!("../code_health/guardrails/check.rs"),
            include_str!("../code_health/guardrails/gate.rs"),
            include_str!("../../../../tools/semantic/Program.cs"),
            text,
        ))
    }
    // One eligible stale architecture result per idle cycle. Full normal
    // validation is still required; this never dispatches tasks or merges main.
    pub(super) async fn recheck_changed_rules(self: &Arc<Self>) -> Result<()> {
        if self.draining() || self.can_automate().is_err() {
            return Ok(());
        }
        let ids=self.db.with(|c| {
            let mut q=c.prepare("SELECT w.idea FROM workflow_state_v2 w WHERE w.phase='architecture'
              AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||w.idea,'discarded:'||w.idea,'main-merge-undone:'||w.idea,'merge-repair:'||w.idea))
              ORDER BY w.releases DESC,w.downstream DESC,w.affected DESC,w.idea")?;
            let rows=q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?;
        if ids.is_empty() {
            return Ok(());
        }
        let version = self.validation_version()?;
        for id in ids {
            if self.db.manually_paused(&id, None)? {
                continue;
            }
            let Ok(pin) = self.phone_pin(&id) else { continue };
            let key = format!("arch-check-v2:{id}");
            let fingerprint = planning::digest(&(&version, pin, self.reviewed_heads(&id)?))?;
            if self.db.meta_get(&key)?.as_deref() == Some(&fingerprint) {
                continue;
            }
            self.can_automate()?;
            self.log(
                Level::Info,
                "revalidation",
                format!("{id} · Rechecking changed architecture evidence. Completed tasks are preserved."),
            );
            let result = self.clone().check_finished_merge(&id).await;
            if result
                .as_ref()
                .err()
                .is_none_or(|e| !e.to_string().contains("already executing"))
            {
                self.db.meta_set(&key, &fingerprint)?;
            }
            if let Err(e) = result {
                self.log(Level::Warn, "revalidation", format!("{id} · {e:#}"));
            }
            self.wake.notify_waiters();
            break;
        }
        Ok(())
    }
}
