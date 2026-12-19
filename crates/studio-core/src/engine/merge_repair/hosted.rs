//! An independently reproduced failure can open one scoped repair attempt.
use super::*;
use crate::engine::evidence::Inputs;
use std::{fs, io::Read};

fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[derive(Serialize, Deserialize)]
struct StagedRepair {
    inputs: Inputs,
    original: String,
    repaired: String,
    tasks: Vec<String>,
}

fn staged_key(id: &str) -> String {
    format!("hosted-repair-staged:{id}")
}

impl Studio {
    fn staged_hosted_repair(&self, id: &str) -> Result<Option<StagedRepair>> {
        self.db
            .meta_get(&staged_key(id))?
            .map(|raw| serde_json::from_str(&raw).map_err(Into::into))
            .transpose()
    }

    pub(in crate::engine) fn pending_hosted_repair(&self, id: &str) -> Result<bool> {
        Ok(self.staged_hosted_repair(id)?.is_some())
    }

    pub(in crate::engine) fn is_staged_hosted_head(&self, id: &str, head: &str) -> Result<bool> {
        Ok(self
            .staged_hosted_repair(id)?
            .is_some_and(|repair| repair.repaired == head))
    }

    pub(in crate::engine) fn finish_hosted_repair(&self, id: &str) -> Result<()> {
        self.db.with(|conn| {
            conn.execute(
                "DELETE FROM meta
                 WHERE EXISTS (SELECT 1 FROM meta WHERE key=?3)
                   AND (key=?1 OR (key=?2 AND CASE WHEN json_valid(value)
                       THEN json_extract(value,'$.reason')='hosted-checks' ELSE 0 END))",
                [&staged_key(id), &format!("merge-repair:{id}"), &format!("merge-done:{id}")],
            )?;
            Ok(())
        })
    }

    /// The publisher writes this private file only after checking the trusted
    /// queue proofs. Reconcile it with the native handoff and sealed files.
    pub(super) fn hosted_repair_view(&self, id: &str) -> Result<Option<RepairView>> {
        if self.pending_hosted_repair(id)? {
            return Ok(None);
        }
        let repo = Repository::open(&self.paths.root)?;
        let path = repo
            .commondir()
            .join("mags-isolation")
            .join(format!("{id}.json"));
        match path.symlink_metadata() {
            Ok(meta) => ensure!(meta.is_file(), "Invalid isolation result file"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let mut raw = Vec::new();
        fs::File::open(path)?.take(262_145).read_to_end(&mut raw)?;
        ensure!(raw.len() <= 262_144, "Oversized isolation result");
        let wire: Value = serde_json::from_slice(&raw)?;
        let result = &wire["result"];
        if result["state"] != "reproducing-group" {
            return Ok(None);
        }
        let Ok(plan) = self.current_handoff(id) else {
            return Ok(None);
        };
        if plan["isolation"].is_null() {
            return Ok(None);
        }
        let mut view = self.repair_seed(id)?;
        let source = wire["sourceReceipt"]
            .as_str()
            .filter(|value| hash(value))
            .context("Invalid failed receipt")?;
        let token = result["isolation"]
            .as_str()
            .filter(|value| hash(value))
            .context("Invalid isolation ID")?;
        let diagnostic = result["diagnostic"]
            .as_str()
            .filter(|value| hash(value))
            .context("Invalid failure diagnostic")?;
        let check = result["failedCheck"]
            .as_str()
            .context("Missing failed Unity check")?;
        let head = wire["commit"]
            .as_str()
            .context("Missing failed candidate")?;
        let tasks: Vec<String> = serde_json::from_value(result["tasks"].clone())?;
        let paths: Vec<String> = serde_json::from_value(result["paths"].clone())?;
        let probes = result["evidence"]
            .as_array()
            .context("Missing isolation probes")?;
        let first = probes.first().context("Missing baseline probe")?;
        let last = probes.last().context("Missing confirmation probe")?;
        ensure!(
            wire["workflow"] == id
                && wire["commit"] == plan["commit"]
                && wire["inputDigest"] == plan["inputDigest"]
                && result["job"].as_str().and_then(verification::workflow_job) == Some(id)
                && wire["generation"].as_u64().is_some_and(|g| g > 0)
                && result["generation"] == wire["generation"]
                && plan["stages"]
                    .as_array()
                    .is_some_and(|stages| stages.contains(&json!(check)))
                && first["tasks"] == json!([])
                && first["failedChecks"] == json!([])
                && first["commit"] == plan["destination"]["commit"]
                && last["confirmation"] == true
                && last["tasks"] == result["tasks"]
                && last["failedChecks"] == json!([check])
                && last["diagnostic"] == diagnostic
                && probes
                    .iter()
                    .all(|probe| probe["receipt"].as_str().is_some_and(hash))
                && !tasks.is_empty()
                && tasks.len() <= 32
                && !paths.is_empty()
                && paths.len() <= 32,
            "Isolation proof changed"
        );
        ensure!(
            self.isolation_handoff(id)?.as_ref() == Some(&plan["isolation"]),
            "The sealed task plan changed"
        );
        let inputs = self.checked_inputs_at_head(id)?;
        self.check_hosted_handoff_inputs(id, &plan, &inputs, head)?;
        let candidate = self.worktrees.candidate(id)?;
        ensure!(
            self.inspect_candidate(id, &candidate, &inputs)? == head,
            "Failed candidate moved"
        );
        let tree = repo.find_commit(head.parse()?)?.tree()?;
        let dag = self.load_dag(id)?;
        let deliveries = plan["isolation"]["deliveries"]
            .as_array()
            .context("Invalid task plan")?;
        let mut files = std::collections::BTreeMap::new();
        for task in &tasks {
            let node = dag.get(task).context("Unknown repair owner")?;
            ensure!(
                node.status == TaskStatus::Done && !self.db.manually_paused(id, Some(task))?,
                "Repair owner is paused or incomplete"
            );
            ensure!(
                deliveries.iter().any(|delivery| delivery["task"] == *task),
                "Unapproved repair task"
            );
        }
        for path in &paths {
            let owner = deliveries
                .iter()
                .find(|delivery| {
                    delivery["task"]
                        .as_str()
                        .is_some_and(|task| tasks.iter().any(|t| t == task))
                        && delivery["paths"]
                            .as_array()
                            .is_some_and(|owned| owned.contains(&json!(path)))
                })
                .context("Isolation path was not sealed by an affected task")?;
            let role = dag
                .get(owner["task"].as_str().context("Missing owner")?)
                .context("Missing owner")?
                .role;
            if role == Role::QaTelemetry
                || !path.ends_with(".cs")
                || !draft::eligible(path, role, id)
                || path
                    .split('/')
                    .any(|part| part.eq_ignore_ascii_case("tests"))
            {
                continue;
            }
            let entry = tree.get_path(Path::new(path))?;
            if entry.filemode() != 0o100644 {
                continue;
            }
            let blob = repo.find_blob(entry.id())?;
            let Ok(text) = std::str::from_utf8(blob.content()) else {
                continue;
            };
            if text.contains("NUnit") || text.contains("[UnityTest") || text.contains("[Test") {
                continue;
            }
            let oid = entry.id().to_string();
            files.insert(
                path.clone(),
                RepairFile {
                    path: path.clone(),
                    change: "modified".into(),
                    local: Some(oid.clone()),
                    committed: Some(oid),
                },
            );
        }
        if files.is_empty() {
            return Ok(None);
        }
        view.reason = "hosted-checks".into();
        view.role = "integration".into();
        view.task = head.into();
        view.choices = tasks;
        view.files = files.into_values().collect();
        view.validation = vec![format!(
            "Unity {check} reproduced in task(s) {}. Diagnostic digest {diagnostic}.",
            view.choices.join(", ")
        )];
        view.snapshot =
            planning::digest(&(source, token, &inputs, head, &view.files, &view.choices))?;
        view.mark("inspected");
        Ok(Some(view))
    }

    pub(in crate::engine) fn apply_pending_hosted_repair(
        &self,
        id: &str,
        candidate: &worktree::WorktreeInfo,
        inputs: &Inputs,
    ) -> Result<bool> {
        let Some(staged) = self.staged_hosted_repair(id)? else {
            return Ok(false);
        };
        ensure!(
            &staged.inputs == inputs,
            "Project or task inputs changed after the Unity repair"
        );
        for task in &staged.tasks {
            ensure!(
                !self.db.manually_paused(id, Some(task))?,
                "Repair owner is paused"
            );
        }
        let head = self.inspect_candidate(id, candidate, inputs)?;
        if head == staged.repaired {
            return Ok(true);
        }
        ensure!(
            head == staged.original,
            "Failed candidate changed before repair"
        );
        super::super::evidence::advance(
            &candidate.path,
            &candidate.branch,
            &head,
            &staged.repaired,
        )?;
        Ok(true)
    }

    pub(super) fn stage_hosted_repair(&self, plan: &RepairView) -> Result<()> {
        let _guard = self.write_guard(&format!("queue-{}", plan.id))?;
        let scan = self
            .hosted_repair_view(&plan.id)?
            .context("The isolated failure changed")?;
        ensure!(
            scan.snapshot == plan.snapshot && !scan.qa && self.qa_allows_automatic_merge(&plan.id),
            "Repair proof changed or QA requires review"
        );
        let inputs = self.checked_inputs_at_head(&plan.id)?;
        let repaired = self.build_hosted_repair(plan)?;
        ensure!(
            self.hosted_repair_view(&plan.id)?
                .is_some_and(|now| now.snapshot == scan.snapshot),
            "The isolated failure changed"
        );
        let staged = StagedRepair {
            inputs,
            original: scan.task,
            repaired,
            tasks: scan.choices,
        };
        self.db
            .meta_set(&staged_key(&plan.id), &serde_json::to_string(&staged)?)
    }

    fn save_hosted_proposal(&self, attempt: &str, view: &RepairView) -> Result<()> {
        let key = format!("merge-repair:{}", view.id);
        let value = serde_json::to_string(view)?;
        let receipt = view.digest();
        // The review and its automatic provenance must survive together.
        let saved = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            if tx.execute(
                "UPDATE meta SET value=?1 WHERE key=?2 AND value='started'",
                [&receipt, attempt],
            )? != 1
                || tx.execute("UPDATE meta SET value=?1 WHERE key=?2", [&value, &key])? != 1
            {
                return Ok(false);
            }
            tx.commit()?;
            Ok(true)
        })?;
        ensure!(saved, "Unity repair attempt or review changed");
        self.log(Level::Info, "merge", format!("{} · repair {}", view.id, view.stage));
        Ok(())
    }

    pub(in crate::engine) async fn resume_staged_hosted_repair(
        self: &Arc<Self>,
        id: &str,
    ) -> Result<bool> {
        let Some(staged) = self.staged_hosted_repair(id)? else {
            return Ok(false);
        };
        if self.current_handoff(id).is_ok_and(|plan| plan["commit"] == staged.repaired)
            || !self.session_ready() || self.db.manually_paused(id, None)?
            || !self.qa_allows_automatic_merge(id) || !self.reserve_execution(id)
        {
            return Ok(false);
        }
        let _slot = self.executing_reservation(id);
        self.repair_seed(id)?;
        if self.checked_inputs_at_head(id)? != staged.inputs {
            return Ok(false);
        }
        for task in &staged.tasks {
            if self.db.manually_paused(id, Some(task))? {
                return Ok(false);
            }
        }
        self.clone().merge_queue(id, false).await;
        Ok(true)
    }

    pub(in crate::engine) async fn service_hosted_repair(
        self: &Arc<Self>,
        id: &str,
    ) -> Result<bool> {
        if self.executing.lock().contains(id) {
            return Ok(false);
        }
        let Some(mut view) = self.hosted_repair_view(id)? else {
            return Ok(false);
        };
        if view.qa || !self.qa_allows_automatic_merge(id) || self.manual_apply_only(id) {
            return Ok(false);
        }
        if !self.reserve_execution(id) {
            return Ok(false);
        }
        let _slot = self.executing_reservation(id);
        let policy = self.can_automate()?;
        if !policy.auto_resolve_conflicts || policy.stop_on_failure {
            return Ok(false);
        }
        self.auto_allowed(id)?;
        let key = format!("hosted-repair-attempt:{id}:{}", view.snapshot);
        let saved = self.db.meta_get(&format!("merge-repair:{id}"))?
            .map(|raw| serde_json::from_str::<RepairView>(&raw))
            .transpose()?
            .filter(|prior| prior.binding == view.binding && prior.snapshot == view.snapshot);
        match self.db.meta_get(&key)? {
            Some(receipt) => {
                let Some(prior) = saved.filter(|prior| {
                    prior.reason == "hosted-checks" && prior.stage == "review"
                        && prior.agent == "patch" && receipt == prior.digest()
                }) else {
                    return Ok(false);
                };
                view = prior;
            }
            None => {
                // A user proposal or decision always takes precedence.
                if saved.is_some_and(|prior| prior.stage != "inspected") {
                    return Ok(false);
                }
                let prior = view.clone();
                view.mark("working");
                self.begin_ticketed_repair(&view, Some(&key))?;
                self.propose(&mut view, &prior, "", true).await?;
                self.save_hosted_proposal(&key, &view)?;
                if view.agent != "patch" {
                    return Ok(true);
                }
            }
        }
        let policy = self.can_automate()?;
        ensure!(
            policy.auto_resolve_conflicts && !policy.stop_on_failure,
            "Automatic repair stopped"
        );
        self.auto_allowed(id)?;
        self.stage_hosted_repair(&view)?;
        self.clone().merge_queue(id, false).await;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};

    #[tokio::test]
    async fn hosted_repair_requires_a_new_passing_receipt_for_the_exact_candidate() -> Result<()> {
        exercise_repair(None, false, true).await
    }

    #[tokio::test]
    async fn hosted_repair_accepts_a_reviewed_patch_from_the_shared_command() -> Result<()> {
        exercise_repair(None, false, false).await
    }

    #[tokio::test]
    #[ignore = "Uses an explicit live provider binary and a synthetic verification receipt"]
    async fn live_provider_draft_is_staged_behind_a_new_verification_gate() -> Result<()> {
        exercise_repair(Some(provider_executable()?), false, false).await
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "Uses a live provider, assigned Mac Editor and deployed verification broker"]
    async fn real_hosted_receipt_releases_the_live_provider_repair() -> Result<()> {
        ensure!(
            std::env::var_os("MAGS_LIVE_RECEIPT_QA_REPOSITORY").is_some(),
            "Set MAGS_LIVE_RECEIPT_QA_REPOSITORY to the registered Cloud Orchard repository ID"
        );
        exercise_repair(Some(provider_executable()?), true, false).await
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "Uses the real dispatcher, Unity Editor, provider and deployed QA coordinator"]
    async fn native_scheduler_repairs_a_live_isolated_failure() -> Result<()> {
        use crate::engine::manifest::{broker_with_timeout, prepare_hosted_fixture, NAMED_CASE};
        use std::time::Duration;

        let provider = provider_executable()?;
        let temp = init_repo();
        let root = temp.path().canonicalize()?;
        let (_, evidence) = prepare_hosted_fixture(&root, true).await?;
        let path = "Assets/_Project/Scripts/A.cs";
        fs::write(root.join(path), "public static class Reviewed { public static int Value() => 42; }\n")?;
        commit_all(&root, "Pin passing isolation baseline")?;
        let mut cfg = StudioConfig::default();
        cfg.autopilot.enabled = true;
        cfg.autopilot.auto_resolve_conflicts = true;
        cfg.autopilot.stop_on_failure = false;
        cfg.codex.path = Some(provider);
        let label = format!("Live repair {}", uuid::Uuid::new_v4().simple());
        let (studio, id, original) = crate::engine::manifest::parked_hosted_workflow_with_source(
            &root, &label, Some(NAMED_CASE),
            "Fix CS0029 in Reviewed.Value(). Keep the public static int method and make it return 42.",
            "public static class Reviewed { public static int Value() => \"42\"; }\n",
            Some(cfg),
        ).await?;
        ensure!(original["isolation"].is_object(), "The native scheduler did not authorize isolation");
        let worker = uuid::Uuid::new_v4();
        let key = zeroize::Zeroizing::new(format!(
            "{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()
        ));
        let worker_binary = std::env::current_exe()?;
        let broker = |action| broker_with_timeout(action, json!({
            "root": root,
            "workflow": id,
            "worker": worker,
            "workerBinary": worker_binary,
            "key": key.as_str(),
        }), Duration::from_secs(420));

        let result = async {
            let decision = broker("isolate").await?;
            ensure!(
                decision["state"] == "reproducing-group" && decision["paths"] == json!([path]),
                "The hosted isolator did not confirm the checked workflow path"
            );
            studio.service_integrations().await?;
            let file = root.join(".git/mags-verification").join(format!("{id}.json"));
            let repaired: Value = serde_json::from_slice(&fs::read(file)?)?;
            ensure!(
                repaired["commit"] != original["commit"] && repaired["destination"] == original["destination"]
                    && repaired["isolation"].is_null() && !studio.can_resume_hosted_wait(&id)?,
                "The repair did not park the exact replacement candidate for verification"
            );
            let receipt = broker("reverify").await?;
            ensure!(
                receipt["generation"] == 2 && receipt["commit"] == repaired["commit"]
                    && receipt["inputDigest"] == repaired["inputDigest"]
                    && receipt["checks"]["edit-mode"]["passed"] == true,
                "The hosted receipt did not confirm the replacement and its required test"
            );
            ensure!(
                studio.record_hosted_verification(&receipt.to_string())?
                    && studio.resume_recorded_hosted_verification().await?,
                "The native workflow did not resume from the verified repair"
            );
            let proof = studio.verified(&id)?;
            ensure!(
                proof.head == repaired["commit"]
                    && git(&root, &["rev-parse", "HEAD"])?.trim() == original["destination"]["commit"],
                "The workflow proof or project branch moved after repair"
            );
            fs::write(evidence.join("scheduler-proof.json"), serde_json::to_vec_pretty(&json!({
                "original": original["commit"], "repaired": repaired["commit"],
                "job": receipt["job"], "generation": receipt["generation"],
                "isolation": decision["isolation"], "evidence": receipt["evidence"],
                "projectBranchAdvanced": false,
            }))?)?;
            Ok::<(), anyhow::Error>(())
        }.await;
        let cleanup = broker("retire").await;
        studio.shutdown().await;
        let retired = cleanup.context("Could not retire the disposable scheduler fixture")?;
        ensure!(retired["retired"] == true, "Disposable scheduler fixture still active");
        result
    }

    fn provider_executable() -> Result<PathBuf> {
        let executable = std::env::var_os("MAGS_LIVE_REPAIR_CODEX")
            .context("Set MAGS_LIVE_REPAIR_CODEX to the signed-in Codex executable")?;
        Ok(PathBuf::from(executable).canonicalize()?)
    }

    async fn exercise_repair(provider: Option<PathBuf>, hosted: bool, automatic: bool) -> Result<()> {
        use crate::engine::manifest::{
            prepare_hosted_fixture, verify_hosted_fixture, NAMED_CASE,
        };

        let temp = init_repo();
        let root = temp.path();
        let hosted_fixture = if hosted {
            Some(prepare_hosted_fixture(root, true).await?)
        } else {
            fs::create_dir(root.join("ProjectSettings"))?;
            fs::write(
                root.join("ProjectSettings/ProjectVersion.txt"),
                "m_EditorVersion: 6000.5.10f1\n",
            )?;
            commit_all(root, "Pin fixture Editor")?;
            None
        };
        let live = provider.is_some();
        let (studio, id, mut plan) = if hosted {
            let label = format!("Live receipt {}", uuid::Uuid::new_v4().simple());
            crate::engine::manifest::parked_hosted_workflow_with_source(
                root, &label, Some(NAMED_CASE),
                "Fix CS0029 in Reviewed.Value(). Keep the public static int method and make it return 42.",
                "public static class Reviewed { public static int Value() => \"42\"; }\n",
                None,
            ).await?
        } else if live {
            crate::engine::manifest::parked_hosted_workflow_with_source(
                root, "Repair a synthetic compilation fixture", None,
                concat!(
                    "Fix CS0029 in Reviewed.Value. It is a public int property and must return 42. ",
                    "Keep the existing API and change only the implementation returning a string."
                ),
                "public sealed class Reviewed { public int Value => \"42\"; }\n",
                None,
            ).await?
        } else if automatic {
            let mut config = StudioConfig::default();
            config.autopilot.enabled = true;
            config.autopilot.auto_resolve_conflicts = true;
            config.autopilot.stop_on_failure = false;
            crate::engine::manifest::parked_hosted_workflow_with_source(
                root, "Hosted repair", None, "Fix the reviewed implementation",
                "class Reviewed {}\n", Some(config),
            ).await?
        } else {
            crate::engine::manifest::parked_hosted_workflow(root, "Hosted repair", None).await?
        };
        let original = plan["commit"]
            .as_str()
            .context("Missing fixture commit")?
            .to_owned();
        let base = plan["destination"]["commit"]
            .as_str()
            .context("Missing fixture base")?
            .to_owned();
        let project_tip = git(root, &["rev-parse", "HEAD"])?;
        let isolation = studio
            .isolation_handoff(&id)?
            .context("Missing fixture plan")?;
        let path = isolation["deliveries"][0]["paths"][0]
            .as_str()
            .context("Missing fixture path")?
            .to_owned();
        plan["isolation"] = isolation;
        let handoff = root
            .join(".git/mags-verification")
            .join(format!("{id}.json"));
        fs::write(&handoff, serde_json::to_vec(&plan)?)?;
        let dir = root.join(".git/mags-isolation");
        fs::create_dir(&dir)?;
        let job = format!("native-{id}");
        let mut proof = json!({
            "workflow": id, "commit": original, "inputDigest": plan["inputDigest"], "sourceReceipt": "a".repeat(64),
            "generation": 1, "result": {
                "state": "reproducing-group", "isolation": "b".repeat(64), "diagnostic": "c".repeat(64),
                "job": job, "generation": 1, "failedCheck": "compile", "tasks": ["core"], "paths":[path],
                "evidence": [
                    {"tasks": [], "failedChecks": [], "commit": base, "receipt": "d".repeat(64)},
                    {"tasks": ["core"], "failedChecks": ["compile"], "confirmation": true,
                     "diagnostic": "c".repeat(64), "receipt": "e".repeat(64)}
                ]
            }
        });
        let result = dir.join(format!("{id}.json"));
        proof["result"]["paths"] = json!(["Assets/Other.cs"]);
        fs::write(&result, serde_json::to_vec(&proof)?)?;
        assert!(studio.hosted_repair_view(&id).is_err());
        proof["result"]["paths"] = json!([path]);
        fs::write(&result, serde_json::to_vec(&proof)?)?;
        let mut view = studio
            .hosted_repair_view(&id)?
            .context("Missing confirmed repair view")?;
        if let Some(executable) = provider {
            let mut config = studio.config();
            config.codex.path = Some(executable);
            studio.set_config(config);
            let prior = studio.repair_view(&id)?;
            studio.clone().repair_command(
                id.clone(), "repair-plan".into(), prior.digest(), String::new(), None,
            ).await?;
            view = studio.repair_view(&id)?;
            assert_eq!(view.agent, "patch", "Live provider did not return an applicable patch");
        } else {
            // The model returns only data. Exercise the real materializer, staging,
            // merge queue and authenticated receipt entry point with a fixed draft.
            studio.materialize(&mut view, serde_json::from_value(json!({
                "summary":"Correct the verified implementation", "question":"",
                "files":[{"index":0,"base":"task","why":"Fix the implementation without modifying tests",
                          "edits":[{"find":"class Reviewed {}", "replace":"class Reviewed { public int Value => 42; }"}]}]
            }))?, vec![])?;
        }
        assert_eq!(studio.repair_view(&id)?.reason, "hosted-checks");
        assert_eq!(studio.repair_view(&id)?.digest(), studio.repair_view(&id)?.digest());
        let before = studio.db.tasks(&id)?[0].0.attempts;
        if !automatic {
            studio.save_repair(&view)?;
            studio.clone().repair_command(
                id.clone(), "repair-apply".into(), studio.repair_view(&id)?.digest(),
                String::new(), None,
            ).await?;
        } else {
            studio.set_session_ready(true);
            let key = format!("hosted-repair-attempt:{id}:{}", view.snapshot);
            let mut started = view.clone();
            started.draft = None;
            started.agent.clear();
            started.mark("working");
            studio.begin_ticketed_repair(&started, Some(&key))?;
            assert_eq!(studio.repair_view(&id)?.stage, "interrupted");
            assert!(!studio.service_hosted_repair(&id).await?);
            studio.save_hosted_proposal(&key, &view)?;
            assert_eq!(studio.repair_view(&id)?.stage, "review");
            assert!(studio.integration_candidates("merge-blocked")?.contains(&id));
            assert_eq!(studio.db.meta_get(&key)?.as_deref(), Some(view.digest().as_str()));
            // Resume from durable state with no active repair execution or provider.
            assert!(studio.service_hosted_repair(&id).await?);
            assert!(!studio.service_hosted_repair(&id).await?);
        }
        let task = &studio.db.tasks(&id)?[0].0;
        assert_eq!(task.status, TaskStatus::Done);
        assert_eq!(task.attempts, before);
        let repaired_plan: Value = serde_json::from_slice(&fs::read(&handoff)?)?;
        let repaired = repaired_plan["commit"]
            .as_str()
            .context("No repaired candidate")?;
        assert_ne!(repaired, original);
        assert_eq!(repaired_plan["destination"]["commit"], base);
        assert!(repaired_plan["isolation"].is_null());
        assert!(studio.db.meta_get(&format!("merge-done:{id}"))?.is_none());
        assert_eq!(git(root, &["rev-parse", "HEAD"])?, project_tip);
        let code = git(root, &["show", &format!("{repaired}:{path}")])?;
        if live {
            assert!(code.contains("Value") && code.contains("42") && !code.contains("\"42\""));
        } else {
            assert!(code.contains("Value => 42"));
        }
        assert_eq!(
            git(root, &["diff", "--name-only", &original, repaired])?.trim(),
            path,
            "A repair may change only the owned implementation file"
        );
        assert!(!studio.can_resume_hosted_wait(&id)?);
        let receipt = if let Some((editor, evidence)) = &hosted_fixture {
            let receipt = verify_hosted_fixture(root, editor, evidence, &repaired_plan).await?;
            assert_eq!(receipt["commit"], repaired);
            assert_eq!(receipt["tree"], repaired_plan["tree"]);
            assert_eq!(receipt["inputDigest"], repaired_plan["inputDigest"]);
            assert_eq!(receipt["source"], "unity-native-attestation-v1");
            assert_eq!(receipt["checks"]["edit-mode"]["passed"], true);
            receipt
        } else {
            let mut receipt = json!({
                "job": job, "generation": 2, "candidate": "a".repeat(64),
                "commit": repaired, "base": base, "tree": repaired_plan["tree"],
                "inputDigest": repaired_plan["inputDigest"], "evidence": "b".repeat(64),
                "attempt": "c".repeat(64), "source": "unity-native-attestation-v1",
                "checks": { "compile": {
                    "kind":"unity-compile", "environment":"d".repeat(64),
                    "candidate":"a".repeat(64), "commit":repaired, "artifact":"e".repeat(64), "passed":false
                } }
            });
            assert!(studio
                .record_hosted_verification(&receipt.to_string())
                .is_err());
            receipt["checks"]["compile"]["passed"] = true.into();
            let mut stale = receipt.clone();
            stale["commit"] = json!(original);
            assert!(studio
                .record_hosted_verification(&stale.to_string())
                .is_err());
            assert!(!studio.can_resume_hosted_wait(&id)?);
            receipt
        };
        assert!(studio.record_hosted_verification(&receipt.to_string())?);
        assert!(studio.resume_recorded_hosted_verification().await?);
        assert_eq!(studio.verified(&id)?.head, repaired);
        assert!(!studio.pending_hosted_repair(&id)?);
        assert!(studio.integration_candidates("merge-done")?.contains(&id));
        assert_eq!(git(root, &["rev-parse", "HEAD"])?, project_tip);
        if let Some((_, evidence)) = hosted_fixture {
            fs::write(
                evidence.join("verified-workflow.json"),
                serde_json::to_vec_pretty(&json!({
                    "workflow": id,
                    "original": original,
                    "candidate": repaired,
                    "tree": repaired_plan["tree"],
                    "base": base,
                    "hostedEvidence": receipt["evidence"],
                    "projectBranchAdvanced": false,
                    "isolationKind": "fixture",
                }))?,
            )?;
        } else if live {
            if let Some(folder) = std::env::var_os("MAGS_LIVE_REPAIR_EVIDENCE") {
                let folder = PathBuf::from(folder);
                fs::create_dir(&folder)?;
                fs::write(folder.join("original.cs"), git(root, &["show", &format!("{original}:{path}")])?)?;
                fs::write(folder.join("repaired.cs"), code)?;
                fs::write(folder.join("proof.json"), serde_json::to_vec_pretty(&json!({
                    "original": original,
                    "repaired": repaired,
                    "changedPath": path,
                    "projectBranchAdvanced": false,
                    "receiptKind": "fixture",
                }))?)?;
            }
        }
        Ok(())
    }
}
