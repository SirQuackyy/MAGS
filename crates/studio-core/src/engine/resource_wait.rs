//! Only known, temporary infrastructure failures can bypass the ordinary
//! task retry budget. A hold, policy denial or test assertion is never a pass.
use super::*;

pub(super) fn file_pressure(why: &str) -> bool {
    let s = why.to_ascii_lowercase();
    (s.contains("thread/start failed")
        || s.contains("failed to initialize session")
        || s.contains("starting codex app-server")
        || s.contains("thread/resume failed"))
        && (s.contains("too many open files") || s.contains("os error 24") || s.contains("emfile"))
        && ![
            "permission denied",
            "permission was revoked",
            "approval required",
            "authentication failed",
            "invalid credentials",
            "payment required",
        ]
        .iter()
        .any(|v| s.contains(v))
}

// A lost planning stream has no task effects. A disconnected worker
// can have a paid operation in flight and must first reconcile it.
pub(super) fn planning_disconnect(note: &str) -> bool {
    note.trim().eq_ignore_ascii_case("thread event channel closed")
        || resource(note) == Some("agent connection")
}
// Only errors from local checkpoint operations qualify. An agent's prose or a
// provider error mentioning the disk cannot authorize replaying task effects.
fn checkpoint_disk_full(why: &str) -> bool {
    let lower = why.to_ascii_lowercase();
    let cause = lower.strip_prefix("harness error: ").unwrap_or(&lower);
    cause.starts_with("local checkpoint storage exhausted: ")
}

pub(super) fn local_disk_full(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        if cause.downcast_ref::<std::io::Error>().is_some_and(|err| {
            err.kind() == std::io::ErrorKind::StorageFull
        }) || cause.downcast_ref::<rusqlite::Error>().is_some_and(|err| {
            err.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull)
        }) {
            return true;
        }
        // Git subprocesses and libgit2 may only return their diagnostic text.
        let diagnostic = cause.to_string().to_ascii_lowercase();
        let git_write = ["git merge ", "git add -a ", "failed to create locked file "]
            .iter().any(|prefix| diagnostic.starts_with(prefix));
        git_write && (diagnostic.contains("no space left on device") || diagnostic.contains("enospc"))
            && !["conflict", "permission denied", "authentication failed"]
                .iter().any(|denial| diagnostic.contains(denial))
    })
}

// Legacy reports lack the typed pre-dispatch marker. Limit startup recovery
// to checkout preparation and still require an unchanged clean checkout.
fn legacy_checkpoint_disk_full(message: &str) -> bool {
    let Some(diagnostic) = message.strip_prefix("harness error: ") else { return false };
    let cause = diagnostic.to_ascii_lowercase();
    (cause.starts_with("git merge ") || cause.starts_with("failed to create locked file "))
        && local_disk_full(&anyhow::anyhow!(diagnostic.to_owned()))
}

pub(super) fn resource(why: &str) -> Option<&'static str> {
    if checkpoint_disk_full(why) {
        return Some("desktop checkpoint storage");
    }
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
    if file_pressure(why) {
        return Some("agent file capacity");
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
        if self.capacity_waiting() {
            return Ok(false);
        }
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
        self.worker_resource_available(&resource, ready)
    }

    // A retry's delay expiring only makes it eligible to probe the resource.
    // It still owns no execution slot while that probe says to keep waiting.
    pub(super) fn worker_resource_available(&self, resource: &str, ready: i64) -> Result<bool> {
        if crate::db::now_ms() < ready
            || matches!(
                self.gate.status(),
                crate::resilience::GateStatus::Paused { .. }
            )
        {
            return Ok(false);
        }
        if resource == "desktop checkpoint storage" && self.storage.blocked() {
            return Ok(false);
        }
        if let Some(needed) = crate::engine::verification::storage::needed_from_report(&resource) {
            if !crate::engine::verification::storage::check_job_storage(&self.paths.root, needed) {
                return Ok(false);
            }
        }
        if (resource.starts_with("Unity") || crate::engine::verification::storage::needed_from_report(&resource).is_some())
            && !crate::unity::batch_available()? {
            return Ok(false);
        }
        Ok(true)
    }
}

// Migrate only a linked, approved failure for which this version actually
// has a remedy. New intentional cancellations and old superseded workflows
// must not be resurrected when the desktop opens.
impl Studio {
    // A diagnosis is not evidence that an identical merge will succeed.
    // Rehearse the exact, approved predecessor against the current clean
    // consumer without writing either ref or touching the live checkout.
    fn recoverable_notes(&self, idea: &str, node: &crate::dag::TaskNode, dep: &str) -> Result<String> {
        let pin=self.task_input(idea,dep)?;
        let (wt,branch)=self.task_checkout(idea,node)?;
        let repo=git2::Repository::open(&wt)?;
        anyhow::ensure!(repo.state()==git2::RepositoryState::Clean
            && repo.head()?.shorthand()? == branch.as_str()
            && worktree::git(&wt,&["status","--porcelain","--untracked-files=all"])?.is_empty(),
            "Preserve local consumer edits");
        let left=repo.head()?.peel_to_commit()?;
        let right=repo.find_commit(pin.parse()?)?;
        let mut index=repo.merge_commits(&left,&right,None)?;
        let journals = crate::roles::ALL_ROLES
            .iter().map(|role| format!(".gamedev-agent/{}/MEMORY.md", role.dir()))
            .collect::<HashSet<_>>();
        for conflict in index.conflicts()? {
            let c = conflict?;
            let ours = c.our.context("Missing journal input")?;
            let theirs = c.their.context("Missing journal input")?;
            anyhow::ensure!(ours.path == theirs.path
                && journals.contains(std::str::from_utf8(&ours.path)?), "Unexpected conflict");
        }
        worktree::resolve_dependency_index(&wt,&repo,&mut index,&left,&right)?;
        anyhow::ensure!(!index.has_conflicts(),"Journal still needs review");
        planning::digest(&("journal-v3",left.id().to_string(),pin))
    }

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
            if self.capacity_waiting()
                || self.budget.blocks_idea(idea)
                || self.executing.lock().contains(idea)
                || self.running.lock().iter().any(|(id, _)| id == idea)
            {
                continue;
            }
            let tasks = self.db.tasks(idea)?;
            if tasks.iter().any(|(t, _, _)| !t.status.is_terminal()) {
                continue;
            }
            if self.check_declared_dependencies(idea).is_ok() && self.ensure_open_workflow(idea).is_ok()
                && (self.db.release_document(&self.paths.root,idea,item.id)?
                    || self.db.release_document_dependents(&self.paths.root,idea,item.id)?) {
                self.emit(StudioEvent::BacklogChanged);
                tokio::spawn(self.clone().execute(idea.to_owned()));
                return Ok(())
            }
            if policy.auto_approve_blueprints && policy.auto_resolve_conflicts {
                if let Ok(Some(proposal))=self.db.propose_reconciliation(idea) {
                    // Only normalized handoffs with unchanged completed inputs,
                    // a single failed draft, and untouched downstream consumers.
                    let failures=tasks.iter().filter(|(t,_,_)|t.status==TaskStatus::Failed).collect::<Vec<_>>();
                    if failures.len()==1 && proposal.changed.contains(&failures[0].0.id)
                       && failures[0].2.as_deref().is_some_and(|msg|msg.contains("submit") && msg.contains("review"))
                       && self.db.review_items(None)?.iter().all(|r|r.idea_id!=idea) {
                        if self.check_declared_dependencies(idea).is_err() || self.ensure_open_workflow(idea).is_err(){continue}
                        self.can_automate()?;
                        self.db.accept_reconciliation(idea,&proposal.revision)?;
                        self.log(Level::Info,"recovery",format!("{idea} · {}",proposal.explanation));
                        let failed=[(failures[0].0.id.clone(),failures[0].2.clone().unwrap_or_default())];
                        if self.db.claim_recovered(idea,&failed,item.id,&proposal.revision)?{
                            self.emit(StudioEvent::BacklogChanged);
                            tokio::spawn(self.clone().execute(idea.to_owned()));
                        }
                        return Ok(())
                    }
                }
            }
            let mut failed = Vec::new();
            let mut reasons = Vec::new();
            let mut journals = Vec::new();
            let mut safe = true;
            for (t, _, summary) in tasks
                .iter()
                .filter(|(t, _, _)| t.status == TaskStatus::Failed)
            {
                let full = summary.as_deref().unwrap_or_default();
                let msg = full
                    .split_once("\nReported error\n")
                    .map(|(_, v)| v.split("\n\nProposed fix").next().unwrap_or_default())
                    .unwrap_or_else(|| full.lines().last().unwrap_or_default())
                    .trim();
                let queue = msg.starts_with("Agent blocked")
                    && resource(msg) == Some("Unity verification slot");
                let notes=policy.auto_resolve_conflicts && t.deps.iter().any(|dep| {
                    let Some(paths) = msg.strip_prefix(&format!("harness error: merge conflict pulling {dep} into {}: ", t.id))
                        .and_then(|v| v.strip_suffix(". Both branches preserved.")) else { return false };
                    if !paths.split(", ").all(|p| crate::roles::ALL_ROLES.iter().any(
                        |role| p == format!(".gamedev-agent/{}/MEMORY.md", role.dir()))) { return false; }
                    let Ok(proof)=self.recoverable_notes(idea,t,dep) else { return false };
                    journals.push((t.id.clone(),proof));
                    true
                });
                // Older deployments refused even explicitly accepted imports.
                // Admit only a pre-turn handoff error after revalidating every
                // committed predecessor. Fingerprint pins to prevent retry loops.
                let repaired_input = policy.auto_resolve_conflicts
                    && msg == "harness error: Legacy workflow requires a verified predecessor checkpoint: protected input needs final merge"
                    && self.execution_plan(idea)?.is_none()
                    && self.db.review_items(None)?.iter().any(|r| r.idea_id == idea
                        && matches!(r.status, ReviewStatus::Accepted | ReviewStatus::Imported))
                    && !t.deps.is_empty()
                    && t.deps.iter().all(|dep| {
                        let Some((n,_,_)) = tasks.iter().find(|(n,_,_)| &n.id == dep) else {return false};
                        if n.status != TaskStatus::Done { return false; }
                        if !n.role.needs_worktree() && !crate::coordination::admission::needs_doc_checkout(n) {
                            return true;
                        }
                        let Ok(pin) = self.task_input(idea,dep) else { return false };
                        journals.push((format!("{}:{dep}",t.id),pin));
                        true
                    });
                let capacity =
                    msg.starts_with("harness error: thread/start failed") && file_pressure(msg);
                let metadata=policy.auto_resolve_conflicts && t.deps.iter().any(|d|msg.strip_prefix(&format!("harness error: merge conflict pulling {d} into {}: ",t.id))
                    .and_then(|v|v.strip_suffix(". Both branches preserved.")).is_some_and(|v|v.split(", ").all(|p|p.starts_with("Assets/")&&p.ends_with(".cs.meta"))));
                let checkpoint_storage = msg.starts_with("harness error: ")
                    && (checkpoint_disk_full(msg) || legacy_checkpoint_disk_full(msg))
                    && !self.storage.blocked()
                    && self.task_checkout(idea, t).is_ok_and(|(checkout, _)| {
                        !checkout.exists() || worktree::git(&checkout, &[
                            "status", "--porcelain", "--untracked-files=all",
                        ]).is_ok_and(|status| status.is_empty())
                    });
                if !(capacity || notes || metadata || repaired_input || checkpoint_storage || (queue && crate::unity::batch_available()?)) {
                    safe = false;
                    break;
                }
                failed.push((t.id.clone(), full.to_owned()));
                reasons.push((
                    t.id.clone(),
                    if capacity {
                        "capacity"
                    } else if checkpoint_storage { "checkpoint-storage" } else if repaired_input { "reviewed-checkpoint" } else if metadata { "script-import" } else if notes {
                        "notes"
                    } else {
                        "unity"
                    },
                ));
            }
            if !safe || failed.is_empty() {
                continue;
            }
            failed.sort();
            reasons.sort();
            if self.check_declared_dependencies(idea).is_err()
                || self.ensure_open_workflow(idea).is_err()
            {
                continue;
            }
            let id = idea.to_owned();
            journals.sort();
            let incident = if journals.is_empty() { planning::digest(&reasons)? }
                else { planning::digest(&(reasons,journals))? };
            if !self.db.claim_recovered(&id, &failed, item.id, &incident)? {
                continue;
            }
            self.emit(StudioEvent::BacklogChanged);
            self.toast(
                "Resuming unfinished tasks",
                &format!(
                    "{} · completed tasks are preserved",
                    failed
                        .iter()
                        .map(|(t, _)| t.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
            tokio::spawn(self.clone().execute(id));
            break;
        }
        Ok(())
    }

    pub(super) fn capacity_waiting(&self) -> bool {
        self.autopilot.lock().capacity_until > crate::db::now_ms()
    }
    pub(super) fn note_capacity(&self, why: &str) {
        if file_pressure(why) {
            let max=self.cfg.read().harness.max_parallel_agents.max(1);
            self.admission.lock().pressure(crate::db::now_ms(),max);
            self.autopilot.lock().capacity_until = crate::db::now_ms() + 30_000;
            self.log(
                Level::Warn,
                "recovery",
                "Pausing new agents for 30 seconds to release file handles. Active tasks continue."
                    .to_owned(),
            );
        }
    }
}
#[test]
fn distinguish_file_capacity_from_game_failures_and_permission_holds() {
    assert_eq!(resource("harness error: local checkpoint storage exhausted: ENOSPC"), Some("desktop checkpoint storage"));
    assert!(local_disk_full(&std::io::Error::from(std::io::ErrorKind::StorageFull).into()));
    assert!(!local_disk_full(&std::io::Error::from(std::io::ErrorKind::PermissionDenied).into()));
    assert!(local_disk_full(&anyhow::anyhow!("git merge abc failed: No space left on device")));
    assert!(legacy_checkpoint_disk_full("harness error: git merge abc failed: No space left on device"));
    assert!(!legacy_checkpoint_disk_full("harness error: git add -a failed: No space left on device"));
    assert!(!local_disk_full(&anyhow::anyhow!("git merge abc failed: merge conflict; ENOSPC")));
    assert!(!local_disk_full(&anyhow::anyhow!("remote operation ENOSPC; outcome unknown")));
    assert_eq!(resource("Agent blocked: payment outcome unknown, no space left on device"), None);
    assert_eq!(resource("harness error: merge conflict pulling input into QA. No space left on device"), None);
    assert!(planning_disconnect("thread event channel closed"));
    assert!(!planning_disconnect("permission denied: thread event channel closed"));
    assert_eq!(resource("thread event channel closed"),None);
    for msg in [
        "thread/start failed: Too many open files (os error 24)",
        "Failed to initialize session: EMFILE",
        "starting codex app-server: too many open files",
    ] {
        assert_eq!(resource(msg), Some("agent file capacity"));
    }
    for msg in [
        "test failed: too many open files",
        "thread/start failed: permission denied, EMFILE",
        "application network permission was revoked",
    ] {
        assert!(resource(msg).is_none());
    }
}
