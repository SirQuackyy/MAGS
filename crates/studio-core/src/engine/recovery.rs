//! Recovery at a quiescent scheduler boundary. Never invent an accepted asset.
use super::*;

/// Only the final status block is authoritative. A summary may quote an earlier blocker.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WorkerStop {
    Blocked(String),
    NeedsRepair(String),
}

impl WorkerStop {
    pub(super) fn reason(&self) -> &str {
        match self {
            Self::Blocked(reason) | Self::NeedsRepair(reason) => reason,
        }
    }
}

pub(super) fn blocked_reason(message: &str) -> Option<WorkerStop> {
    let mut lines = message.lines().rev();
    let mut notes = None;
    for line in &mut lines {
        let line = line.trim().trim_start_matches(['-', '*', '#', ' ', '`']).replace("**", "");
        let Some((key, value)) = line.split_once(':') else { continue };
        if key.trim().eq_ignore_ascii_case("notes") {
            notes = Some(value.trim().to_owned());
        }
        if !key.trim().eq_ignore_ascii_case("status") { continue; }
        let value = value.trim().trim_matches('`');
        let state = value.split(|c: char| !c.is_ascii_alphabetic() && c != '_').next().unwrap_or("");
        if state.eq_ignore_ascii_case("done") || state.eq_ignore_ascii_case("needs_review") {
            return None;
        }
        if state.eq_ignore_ascii_case("blocked") || state.eq_ignore_ascii_case("needs_repair") {
            let detail = value[state.len()..].trim_start_matches([' ', '-', '—', ':', '`']);
            let reason = if detail.is_empty() { notes.unwrap_or_default() } else { detail.to_owned() };
            let reason = if reason.is_empty() {
                "Agent reported a blocker without a reason".into()
            } else {
                reason
            };
            return Some(if state.eq_ignore_ascii_case("blocked") {
                WorkerStop::Blocked(reason)
            } else {
                WorkerStop::NeedsRepair(reason)
            });
        }
    }
    None
}

pub(super) fn requests_producer_repair(message: &str, producer: &str) -> bool {
    // Older workers were required to use BLOCKED even for a producer defect.
    // Require an explicit marker and finding in the final block. Ordinary
    // tool, permission and owner holds must never issue a repair request.
    let mut finding = false;
    let mut seen_notes = false;
    for line in message.lines().rev() {
        let line = line.trim().trim_start_matches(['-', '*', '#', ' ', '`']).replace("**", "");
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim().trim_matches('`');
        if key.trim().eq_ignore_ascii_case("notes") {
            if seen_notes { return false; }
            seen_notes = true;
            finding = value.strip_prefix("NEEDS_REPAIR").is_some_and(|rest| {
                // Some older reviewers explicitly named the producer. An
                // unrelated task or a shared prefix is not an instruction.
                let rest = if let Some(named) = rest.strip_prefix(" for ") {
                    let Some(suffix) = named.strip_prefix(producer) else { return false };
                    if !suffix.starts_with([' ', ':', '—', '–']) { return false; }
                    suffix
                } else {
                    rest
                };
                rest.trim_start().strip_prefix(['—', '–', '-', ':'])
                    .is_some_and(|reason| !reason.trim().is_empty())
            });
        }
        if key.trim().eq_ignore_ascii_case("status") {
            return value.eq_ignore_ascii_case("needs_repair")
                || (value.eq_ignore_ascii_case("blocked") && finding);
        }
    }
    false
}

/// Carry the reviewer's reproduction details across the handoff. Only the
/// short final NOTES field belongs in a repair, never the whole transcript.
pub(super) fn repair_finding(message: &str, reason: &str) -> String {
    let mut lines = message.lines().rev();
    let mut continuation = Vec::new();
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.is_empty() { continue; }
        let field = trimmed.trim_start_matches(['-', '*', '#', ' ', '`']).replace("**", "");
        if let Some((key, value)) = field.split_once(':') {
            if key.trim().eq_ignore_ascii_case("status") { break; }
            if key.trim().eq_ignore_ascii_case("notes") {
                if value.trim() != reason { break; }
                return std::iter::once(reason).chain(continuation.into_iter().rev())
                    .collect::<Vec<_>>().join("\n");
            }
        }
        if continuation.len() == 2 { break; }
        continuation.push(trimmed);
    }
    reason.to_owned()
}

pub(super) fn review_producer<'a>(bp: &'a FeatureBlueprint, review: &str) -> Option<&'a str> {
    let producer = review.strip_prefix("review-")?;
    let task = bp.tasks.iter().find(|task| task.id == review)?;
    if !task.contract.read_only || task.deps.as_slice() != [producer] {
        return None;
    }
    bp.tasks.iter().find(|task| task.id == producer && !task.contract.read_only)
        .map(|task| task.id.as_str())
}

impl Studio {
    /// Called only with no running workers and no runnable tasks. Recheck state after
    /// the scheduler's separate task and running-set reads to avoid stale decisions.
    pub(super) async fn recover_wait(&self, idea: &str) -> Result<bool> {
        let mut dag = self.load_dag(idea)?;
        let (satisfied, _) = self.satisfied_assets(idea)?;
        if dag.is_finished() || !dag.ready_workers(&satisfied, &HashSet::new()).is_empty() {
            return Ok(true);
        }
        if self.budget.blocks_idea(idea) || dag.nodes().any(|n| n.status == TaskStatus::Running) {
            return Ok(false);
        }

        // A review can be recorded before the producer is settled, including
        // across a restart. An unrelated paused task must keep its hold without
        // blocking reconciliation of this producer's already-recorded decision.
        let waiting: Vec<_> = dag.nodes().filter(|n| n.status == TaskStatus::AwaitingReview).collect();
        for n in &waiting {
            let (wt,_)=self.task_checkout(idea,n)?;
            if self.pending_reviews(idea, n.role,&wt)? == 0 {
                self.settle_asset_task(idea, n.role,&wt).await?;
                return Ok(true);
            }
        }
        if !waiting.is_empty() || dag.nodes().any(|n| n.status == TaskStatus::Paused) {
            return Ok(false);
        }

        // A restart between recording failure and cancelling children used to disable Retry forever.
        let broken: Vec<_> = dag.nodes().filter(|n| matches!(n.status, TaskStatus::Failed | TaskStatus::Cancelled))
            .map(|n| n.id.clone()).collect();
        for id in broken {
            let children = dag.cancel_dependents(&id);
            if !children.is_empty() {
                for child in children {
                    self.db.set_task_status(idea, &child, TaskStatus::Cancelled)?;
                }
                return Ok(true);
            }
        }

        let Some(consumer) = dag.nodes().find(|n| matches!(n.status, TaskStatus::Pending | TaskStatus::Ready)
            && n.deps.iter().all(|dep| dag.get(dep).is_some_and(|p| p.status == TaskStatus::Done))) else {
            return Ok(false);
        };
        let Some(asset) = consumer.consumes_assets.iter().find(|a| !satisfied.contains(*a)) else {
            return Ok(false);
        };
        let bp = self.db.idea(idea)?.and_then(|row| row.blueprint).context("Missing workflow plan")?;
        let owner = bp.assets.iter().find(|a| a.id == *asset).map(|a| a.kind.owner());
        let candidates: Vec<_> = dag.nodes().filter(|n| Some(n.role) == owner && n.status == TaskStatus::Done
            && consumer.deps.contains(&n.id)).collect();
        let producer = candidates.iter().copied().find(|n|bp.tasks.iter().any(|t| t.id==n.id && t.produces_assets.contains(asset)))
            .or_else(||candidates.iter().copied().find(|n| n.id == *asset || n.detail.contains(asset)))
            .or_else(|| candidates.last().copied());
        if let Some(task) = producer {
            // Delivery is durable. A later missing importer or manual review
            // is a hold on the consumer, not a new attempt for the producer.
            if self.pending_reviews(idea,task.role,&self.task_checkout(idea,task)?.0)? > 0 {
                return Ok(false)
            }
            let why=format!("Missing approved asset {asset} from {}. Restore the existing output and submit assetId={asset} for review. The completed task is preserved.",task.id);
            self.db.set_task_summary(idea,&consumer.id,&why)?;
            self.fail_task(idea,&consumer.id,&why);
        } else {
            // Re-running a consumer cannot create its own prerequisite. Give a precise
            // diagnostic and terminate this chain rather than busy-waiting indefinitely.
            let why = format!("Missing asset {asset}. The plan needs a producing task for this asset before {}.", consumer.id);
            self.db.set_task_summary(idea, &consumer.id, &why)?;
            self.fail_task(idea, &consumer.id, &why);
        }
        Ok(true)
    }

    pub(super) fn fail_task(&self, idea: &str, task: &str, why: &str) {
        let _ = self.db.set_task_status(idea, task, TaskStatus::Failed);
        self.emit(StudioEvent::Task { idea: idea.into(), task: task.into(), status: TaskStatus::Failed });
        if let Ok(mut dag) = self.load_dag(idea) {
            for d in dag.cancel_dependents(task) {
                let _ = self.db.set_task_status(idea, &d, TaskStatus::Cancelled);
            }
        }
        self.log(Level::Error, "task", format!("{idea}/{task}: {}", tail(why, 600)));
        self.toast("Task failed — intervention needed", &format!("{idea}/{task}: {}", tail(why, 120)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_status_is_distinct_from_quoted_history() {
        assert_eq!(blocked_reason("Previously STATUS: BLOCKED. Works now."), None);
        assert_eq!(blocked_reason("STATUS: BLOCKED\nSTATUS: DONE"), None);
        assert_eq!(blocked_reason("**Status:** blocked — missing bridge"), Some(WorkerStop::Blocked("missing bridge".into())));
        assert_eq!(blocked_reason("STATUS: BLOCKED\nCHANGED: none\nNOTES: sign in"), Some(WorkerStop::Blocked("sign in".into())));
        assert!(requests_producer_repair("STATUS: BLOCKED\nSTATUS: NEEDS_REPAIR\nNOTES: hatch overlaps charge", "map-cues"));
        assert!(!requests_producer_repair("STATUS: NEEDS_REPAIR\nSTATUS: BLOCKED", "map-cues"));
        assert_eq!(blocked_reason("STATUS: NEEDS_REPAIR\nNOTES: hatch overlaps charge"), Some(WorkerStop::NeedsRepair("hatch overlaps charge".into())));
    }

    #[test]
    fn blocked_handoff_needs_an_explicit_finding_in_the_final_block() {
        let report = "STATUS: BLOCKED\nCHANGED: none\nSUBMITTED: none\nNOTES: NEEDS_REPAIR — unsafe at both braces.\nContacts at steps 17 and 18.";
        assert!(requests_producer_repair(report, "map-cues"));
        let named = "STATUS: BLOCKED\nNOTES: NEEDS_REPAIR for map-cues — overlap requires 36 ticks";
        assert!(requests_producer_repair(named, "map-cues"));
        assert!(!requests_producer_repair(named, "map"));
        assert!(!requests_producer_repair(named, "other"));
        let why = blocked_reason(report).unwrap();
        assert_eq!(repair_finding(report, why.reason()), format!("{}\nContacts at steps 17 and 18.", why.reason()));
        assert_eq!(repair_finding("STATUS: NEEDS_REPAIR", "reason"), "reason");
        assert!(requests_producer_repair("**Status:** blocked\n**Notes:** NEEDS_REPAIR: contacts", "map-cues"));
        for message in [
            "NOTES: NEEDS_REPAIR — old\nSTATUS: BLOCKED",
            "STATUS: BLOCKED\nNOTES: NEEDS_REPAIR",
            "STATUS: BLOCKED\nNOTES: NEEDS_REPAIR is not appropriate",
            "STATUS: BLOCKED\nNOTES: NEEDS_REPAIR — ",
            "STATUS: BLOCKED\nNOTES: tool missing\nNOTES: NEEDS_REPAIR — old",
            "STATUS: BLOCKED — waiting on owner\nNOTES: NEEDS_REPAIR — old",
            "STATUS: NEEDS_REVIEW\nNOTES: NEEDS_REPAIR — old",
        ] { assert!(!requests_producer_repair(message, "map-cues"), "{message}"); }
        assert!(!requests_producer_repair(&format!("{report}\nSTATUS: DONE"), "map-cues"));
        assert!(!requests_producer_repair(&format!("{report}\nSTATUS: BLOCKED\nNOTES: owner approval"), "map-cues"));
    }

    #[test]
    fn independent_tasks_with_the_same_role_use_separate_workers() {
        let mut bp = crate::blueprint::tests::sample();
        bp.tasks[2].deps.clear();
        bp.tasks[2].consumes_assets.clear();
        let dag = bp.to_dag().unwrap();
        assert_eq!(dag.ready_workers(&BTreeSet::new(), &HashSet::new()), ["core", "hook", "wire"]);
        assert!(dag.parallel_role(Role::UnitySystems));
        assert!(!dag.parallel_role(Role::QaTelemetry));
        assert_eq!(dag.ready_workers(&BTreeSet::new(), &HashSet::from(["core".into()])), ["hook","wire"]);
        assert!(!crate::blueprint::tests::sample().to_dag().unwrap().parallel_role(Role::UnitySystems));
    }

    async fn workflow() -> (tempfile::TempDir, Arc<Studio>, String) {
        let repo = crate::worktree::tests::init_repo();
        let (tx, _rx) = crate::events::channel();
        let mut config = StudioConfig::default();
        config.harness.max_task_retries = 1;
        config.harness.notifications = false;
        let s = Studio::open(repo.path(), config, tx).await.unwrap();
        let bp = crate::blueprint::tests::sample();
        let id = s.db.create_idea("game", "new feature", "Feature", None).unwrap();
        s.db.set_blueprint(&id, &bp).unwrap();
        s.db.set_gate(&id, GateState::Approved).unwrap();
        let mut dag = bp.to_dag().unwrap();
        dag.set_status("core", TaskStatus::Done);
        dag.set_status("hook", TaskStatus::Done);
        s.db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>()).unwrap();
        (repo, s, id)
    }

    #[tokio::test]
    async fn diagnostics_require_consent_and_preserve_the_proposal_on_retry() {
        let (_repo, s, id) = workflow().await;
        s.cfg.write().autopilot.enabled = false;
        s.db.set_task_status(&id, "wire", TaskStatus::Running).unwrap();
        s.handle_failure(&id, "wire", "Unity batch queue busy", "compile pending").await.unwrap();
        let tasks = s.db.tasks(&id).unwrap();
        let (task, _, report) = tasks.iter().find(|(t,_,_)| t.id == "wire").unwrap();
        assert_eq!(task.status, TaskStatus::Failed);
        assert!(s.db.worker_resource(&id, "wire").unwrap().is_none());
        let report = report.as_ref().unwrap();
        for label in ["Proposed fix", "Verification", "Retry failed tasks", "compile pending"] {
            assert!(report.contains(label), "{report}");
        }
        assert_eq!(s.db.retry_failed_tasks(&id).unwrap(), 2);
        assert!(s.db.tasks(&id).unwrap().iter().any(|(t,_,v)| t.id == "wire" && v.as_ref() == Some(report)));
        s.shutdown().await;
    }

    #[tokio::test]
    async fn permission_blocks_override_autopilot_and_each_asset_needs_its_own_review() {
        let (repo, s, id) = workflow().await;
        s.cfg.write().autopilot.enabled = true;
        s.cfg.write().autopilot.stop_on_failure = false;
        s.db.set_task_status(&id,"wire",TaskStatus::Running).unwrap();
        s.handle_failure(&id,"wire","Payment required for the requested file","").await.unwrap();
        assert_eq!(s.load_dag(&id).unwrap().get("wire").unwrap().status, TaskStatus::Failed);
        let role=Role::Modeling3d;
        s.db.insert_review_item(&id, Some("hook-model"), crate::blueprint::AssetKind::Model,
            role, repo.path(), "_Staging/game/hook.glb", &json!({}), true, "", &[], "h").unwrap();
        let ids=["hook-model".into(), "extra".into()];
        assert_eq!(s.missing_submissions(&id,role,repo.path(),&ids).unwrap(),vec!["extra"]);
        assert_eq!(s.missing_submissions(&id,role,&repo.path().join("peer"),&ids).unwrap(),ids);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn explicit_worker_block_is_saved_without_automatic_retry() {
        let (_repo, s, id) = workflow().await;
        s.cfg.write().autopilot.enabled = true;
        s.cfg.write().autopilot.stop_on_failure = false;
        s.db.set_task_status(&id, "wire", TaskStatus::Running).unwrap();
        let primary = "Saved the measurements. Fresh execution stopped before compile.";
        let reason = format!("Agent blocked — {primary}");
        let prerequisite = "The pinned checkout is missing the signed encounter dimensions.";
        let report = format!(
            "Earlier attempt mentioned a missing tool.\nSTATUS: BLOCKED\nCHANGED: none\nNOTES: {primary}\n{prerequisite}\n```\n{reason}"
        );
        s.handle_failure(&id, "wire", &reason, &report).await.unwrap();

        let tasks = s.db.tasks(&id).unwrap();
        let (task, _, report) = tasks.iter().find(|(task, _, _)| task.id == "wire").unwrap();
        assert_eq!(task.status, TaskStatus::Failed);
        let report = report.as_deref().unwrap();
        assert!(report.starts_with("Worker reported a blocker"));
        let error = report.split_once("Reported error\n").unwrap().1
            .split_once("\n\nProposed fix").unwrap().0;
        assert_eq!(error, format!("{reason}\n{prerequisite}"));
        s.shutdown().await;
    }

    #[tokio::test]
    async fn a_busy_editor_survives_repeated_waits_without_cancelling_children(){
        let (_repo,s,id)=workflow().await;
        let reason="Agent blocked — Shared Unity queue remains occupied by the stalled claim-flow batch.";
        for _ in 0..6 {
            s.db.set_task_status(&id,"wire",TaskStatus::Running).unwrap();
            s.fail_or_retry(&id,"wire",reason);
            let dag=s.load_dag(&id).unwrap();
            assert_eq!(dag.get("wire").unwrap().status,TaskStatus::Pending);
            assert_eq!(dag.get("wire").unwrap().attempts,0);
            assert_eq!(dag.get("qa").unwrap().status,TaskStatus::Pending);
            assert!(!s.db.reserve_task(&id,"wire").unwrap());
        }
        s.db.set_task_status(&id,"wire",TaskStatus::Done).unwrap();
        assert!(s.db.worker_resource(&id,"wire").unwrap().is_none());
        assert!(resource_wait::resource("Unity batch queue busy, assertion failed").is_none());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn missing_asset_holds_consumer_and_never_restarts_completed_producer() {
        let (_repo,s,id)=workflow().await;
        s.cfg.write().autopilot.enabled=true;
        s.cfg.write().autopilot.stop_on_failure=false;
        let before=s.db.tasks(&id).unwrap()[1].clone();
        assert!(s.recover_wait(&id).await.unwrap());
        let tasks=s.db.tasks(&id).unwrap();
        assert_eq!(tasks[1].0.status,TaskStatus::Done);
        assert_eq!(tasks[1].0.attempts,before.0.attempts);
        assert_eq!(tasks[1].2,before.2);
        assert_eq!(tasks.iter().find(|t|t.0.id=="wire").unwrap().0.status,TaskStatus::Failed);
        assert_eq!(s.db.retry_failed_tasks(&id).unwrap(),2);
        assert_eq!(s.load_dag(&id).unwrap().get("hook").unwrap().status,TaskStatus::Done);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn waiting_for_real_review_never_spends_a_retry_or_bypasses_the_gate() {
        let (repo, s, id) = workflow().await;
        let review = s.db.insert_review_item(&id, Some("hook-model"), crate::blueprint::AssetKind::Model,
            Role::Modeling3d, repo.path(), "_Staging/game/hook.glb", &json!({}), true, "", &[], "h").unwrap();
        assert!(!s.recover_wait(&id).await.unwrap());
        let dag = s.load_dag(&id).unwrap();
        assert_eq!(dag.get("hook").unwrap().status, TaskStatus::Done);
        assert_eq!(dag.get("hook").unwrap().attempts, 0);
        s.db.decide_review(review, ReviewStatus::Imported, None, Some("Assets/Hook.glb")).unwrap();
        assert!(s.recover_wait(&id).await.unwrap());
        assert_eq!(s.load_dag(&id).unwrap().ready(&s.satisfied_assets(&id).unwrap().0), ["wire"]);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn interrupted_cancellation_and_orphaned_inputs_settle_instead_of_spinning() {
        let (_repo, s, id) = workflow().await;
        s.db.set_task_status(&id, "core", TaskStatus::Failed).unwrap();
        assert!(s.recover_wait(&id).await.unwrap());
        assert!(s.load_dag(&id).unwrap().is_finished());
        let mut bp = crate::blueprint::tests::sample();
        bp.tasks.remove(1);
        bp.tasks[1].deps = vec!["core".into()];
        assert!(bp.to_dag().is_err(),"new cards reject the orphan before launch");
        // Legacy persisted nodes can still have orphaned inputs.
        let mut nodes:Vec<_>=s.load_dag(&id).unwrap().nodes().filter(|t| t.id!="hook").cloned().collect();
        for node in &mut nodes {
            if node.id=="wire" {node.deps=vec!["core".into()];}
            node.status=if node.id=="core" {TaskStatus::Done}else{TaskStatus::Pending};
        }
        let dag=Dag::from_nodes(nodes).unwrap();
        s.db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>()).unwrap();
        assert!(s.recover_wait(&id).await.unwrap());
        let dag = s.load_dag(&id).unwrap();
        assert_eq!(dag.get("wire").unwrap().status, TaskStatus::Failed);
        assert!(dag.is_finished());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn team_relay_never_provisions_an_unassigned_or_single_worker_checkout() {
        let (_repo, s, id) = workflow().await;
        let dag = s.load_dag(&id).unwrap();
        let node = dag.get("core").unwrap().clone();
        let role = s.worktrees.ensure(node.role, &id).unwrap();
        let running = HashSet::from([node.id.clone()]);
        let single = Dag::from_nodes(vec![node.clone()]).unwrap();
        let dir = role.path.join("Library/MAGS-Team");
        s.relay_team_notes(&id, &single, &running);
        assert!(!dir.exists(), "Quick Edit has no team mailbox");

        // The scheduler can see Running before the private task path is recorded.
        s.relay_team_notes(&id, &dag, &running);
        assert!(!dir.exists(), "the relay must not create a role mailbox");
        std::fs::create_dir_all(&dir).unwrap();
        let personal = dir.join("inbox.json");
        let notes = dir.join("outbox.txt");
        std::fs::write(&personal, b"user-owned").unwrap();
        std::fs::write(&notes, b"preserve this").unwrap();
        s.relay_team_notes(&id, &dag, &running);

        let private = s.worktrees.ensure_task(node.role, &id, &node.id).unwrap();
        s.db.meta_set(&format!("task-tree:{id}:{}", node.id), &private.name).unwrap();
        assert!(s.team_instructions(&id, &node.id, &role.path).is_err());
        s.team_instructions(&id, &node.id, &private.path).unwrap();
        let inbox = private.path.join("Library/MAGS-Team/inbox.json");
        assert_eq!(std::fs::read(&inbox).unwrap(), b"[]");
        s.db.set_task_status(&id, "hook", TaskStatus::Running).unwrap();
        s.db.publish_note(&id, "hook", "message for the verified checkout").unwrap();
        let repo = git2::Repository::open(&private.path).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap().id();
        repo.set_head_detached(head).unwrap();
        s.relay_team_notes(&id, &dag, &running);
        assert_eq!(std::fs::read(&inbox).unwrap(), b"[]", "do not update a switched checkout");
        repo.set_head(&format!("refs/heads/{}", private.branch)).unwrap();
        std::fs::write(&inbox, b"external edit").unwrap();
        s.relay_team_notes(&id, &dag, &running);
        assert_eq!(std::fs::read(&inbox).unwrap(), b"external edit");
        assert_eq!(std::fs::read(&personal).unwrap(), b"user-owned");
        assert_eq!(std::fs::read(&notes).unwrap(), b"preserve this");
        s.shutdown().await;
    }

    #[tokio::test]
    async fn same_role_workers_share_notes_and_merge_only_permitted_results() {
        let (_repo,s,id) = workflow().await;
        let role=Role::UnitySystems;
        let mut bp=crate::blueprint::tests::sample();
        bp.tasks[2].deps.clear();
        bp.tasks[2].consumes_assets.clear();
        let mut dag=bp.to_dag().unwrap();
        let tasks=["core","wire"];
        let mut trees=Vec::new();
        for task in tasks {
            dag.set_status(task,TaskStatus::Done);
            let tree=s.worktrees.ensure_task(role,&id,task).unwrap();
            s.db.meta_set(&format!("task-tree:{id}:{task}"),&tree.name).unwrap();
            s.team_instructions(&id,task,&tree.path).unwrap();
            let guard = crate::guard::WriteGuard::new(role, Some(&id));
            assert!(guard.check(&tree.path, crate::guard::TEAM_OUTBOX).is_allowed());
            assert!(!guard.check(&tree.path, "Library/MAGS-Team/inbox.json").is_allowed());
            std::fs::write(tree.path.join(crate::guard::TEAM_OUTBOX),task).unwrap();
            std::fs::write(tree.path.join(format!("Assets/_Project/Scripts/{task}.cs")),task).unwrap();
            worktree::commit_all(&tree.path,task).unwrap();
            trees.push(tree);
        }
        assert_ne!(trees[0].path,trees[1].path);
        assert_ne!(trees[0].branch,trees[1].branch);
        s.db.upsert_tasks(&id,&dag.nodes().cloned().collect::<Vec<_>>()).unwrap();
        s.relay_team_notes(&id,&dag,&HashSet::from(["core".into(),"wire".into()]));
        for (index,tree) in trees.iter().enumerate() {
            let bytes=std::fs::read(tree.path.join("Library/MAGS-Team/inbox.json")).unwrap();
            assert_eq!(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()[0]["message"],tasks[1-index]);
        }
        s.collect_task_branches(&id,"main",&Default::default()).unwrap();
        let role_tree=s.worktrees.ensure(role,&id).unwrap();
        for task in tasks {assert!(role_tree.path.join(format!("Assets/_Project/Scripts/{task}.cs")).exists());}
        std::fs::write(trees[1].path.join("unapproved.txt"),"no").unwrap();
        worktree::commit_all(&trees[1].path,"invalid").unwrap();
        assert!(s.collect_task_branches(&id,"main",&Default::default()).is_err());
        assert!(!role_tree.path.join("unapproved.txt").exists());
        s.shutdown().await;
    }
}
