//! Automatic recovery is initiated only for a freshly blocked scheduler run.
//! It never treats an already published manual draft as automation consent.
use super::*;
use std::collections::HashSet;
use std::process::Stdio;

fn negative_qa(summary: &str) -> bool {
    super::super::qa_hold::rejects_integration(summary) || summary.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        static ZERO_COUNTS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let line=ZERO_COUNTS.get_or_init(||regex::Regex::new(
            r"\b(?:0+|no)\s+(?:failures?|failed|blocked|inconclusive)\b"
        ).unwrap()).replace_all(&line,"");
        let line = line.trim_matches(|c: char| !c.is_alphanumeric());
        (line.contains("verdict")
            || line.starts_with("fail")
            || line.starts_with("blocked")
            || line.starts_with("qa ")
            || line.starts_with("status"))
            && [
                "fail",
                "blocked",
                "no-go",
                "not ready",
                "needs review",
                "needs_review",
                "inconclusive",
            ]
            .iter()
            .any(|s| line.contains(s))
    })
}

const AVAILABLE_CHECKS: &str = "Unity checks complete with deferred tests";
fn test_summary(text:&str)->Result<super::super::verification::Assessment> {
    super::super::verification::suite(text,None)
}
impl Studio {
    pub(in crate::engine) fn qa_allows_automatic_merge(&self, idea: &str) -> bool {
        self.needs_owner_review(idea).is_ok_and(|needed| !needed)
            && self.db.tasks(idea).is_ok_and(|tasks| {
            tasks
                .iter()
                .filter(|(t, _, _)| t.role == Role::QaTelemetry)
                .all(|(_, _, summary)| {
                    !summary.as_deref().is_some_and(negative_qa)
                })
        })
    }
    fn auto_allowed(&self, id: &str) -> Result<()> {
        let policy = self.cfg.read().autopilot.clone();
        ensure!(
            policy.auto_resolve_conflicts
                && !self.team_settings().enabled
                && !self
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire)
                && !crate::models::auto_merge_blocked(&self.db, id)
                && self.budget.autopilot_block().is_none()
                && (!policy.enabled || self.autopilot.lock().stopped.is_none())
                && !matches!(
                    self.gate.status(),
                    crate::resilience::GateStatus::Paused { .. }
                ),
            "Automatic recovery is paused or restricted"
        );
        ensure!(
            self.executing.lock().contains(id),
            "Scheduler no longer owns the workflow"
        );
        self.repair_seed(id)?;
        Ok(())
    }
    pub(super) fn authorize_auto(&self, v: &RepairView) -> Result<()> {
        self.auto_allowed(&v.id)?;
        ensure!(
            v.stage == "review"
                && v.agent == "patch"
                && v.draft
                    .as_ref()
                    .is_some_and(|d| d.question.is_empty() && !d.rows.is_empty())
                && !v.qa
                && self.qa_allows_automatic_merge(&v.id),
            "Manual review required"
        );
        ensure!(
            !self.paths.is_unity_project()
                || v.validation
                    .last()
                    .is_some_and(|s| s == "Unity checks passed" || s == AVAILABLE_CHECKS),
            "Unity evidence missing"
        );
        Ok(())
    }
    pub(in crate::engine) async fn resolve_new_block(self: Arc<Self>, idea: &str) {
        if !self
            .db
            .meta_get(&format!("merge-blocked:{idea}"))
            .is_ok_and(|v| v.is_some())
        {
            return;
        }
        if let Err(err) = self.clone().auto_repair_loop(idea).await {
            if let Ok(mut v) = self.repair_view(idea) {
                if matches!(v.stage.as_str(), "working" | "checking") {
                    v.mark("failed");
                    let _ = self.save_repair(&v);
                }
            }
            self.log(
                Level::Warn,
                "merge",
                format!("{idea} · Automatic repair stopped: {err:#}"),
            );
            self.toast(
                "Merge needs review",
                "Open the workflow to check the latest draft or remaining blocker.",
            );
        }
    }
    async fn auto_repair_loop(self: Arc<Self>, idea: &str) -> Result<()> {
        let mut seen = HashSet::new();
        let limit = self
            .db
            .tasks(idea)?
            .len()
            .saturating_mul(2)
            .saturating_add(1);
        for step in 0..limit {
            self.auto_allowed(idea)?;
            let seed = self.repair_view(idea)?;
            ensure!(
                matches!(seed.stage.as_str(), "blocked" | "remaining")
                    && (step > 0 || seed.at == 0 || seed.stage == "remaining")
                    && matches!(seed.reason.as_str(), "conflict" | "edits"),
                "A decision or non-code gate needs attention"
            );
            let mut before = self.scan_repair(idea)?;
            if before.agent == "desktop" {
                before.backup = seed.backup.clone();
                self.save_repair(&before)?;
                bail!("Desktop review required");
            }
            // Bind attempts to immutable Git inputs. A different queue timestamp,
            // restart or a repeated phone tap must not pay for the same decision.
            let key = format!("merge-ai-attempt:{idea}");
            let fingerprint = digest(&serde_json::to_string(&(
                self.phone_pin(idea)?,
                self.reviewed_heads(idea)?,
                &before.files,
                self.repair_policy(idea)?,
            ))?);
            if self.db.meta_get(&key)?.as_deref() == Some(&fingerprint) {
                before.validation.push("These versions were already checked. Review the files or give the agent new context.".into());
                before.backup = seed.backup.clone();
                self.save_repair(&before)?;
                bail!("Same conflict already attempted");
            }
            ensure!(
                !before.files.is_empty() && seen.insert(before.snapshot.clone()),
                "No new resolvable change"
            );
            // Also remember A→B→A, including a restart between attempts.
            let unique=format!("merge-attempt-v2:{idea}:{fingerprint}");
            ensure!(self.db.with(|c|c.execute("INSERT OR IGNORE INTO meta(key,value) VALUES(?1,'started')",[unique]))?==1,
                "These inputs were already attempted. Change the evidence or request a reviewed repair");
            self.db.meta_set(&key, &fingerprint)?;
            self.toast(
                "Resolving merge conflicts",
                "Preparing a repair from the completed task branches.",
            );
            self.clone()
                .perform_repair(&seed, "repair-plan", None, "", true)
                .await?;
            let mut plan = self.repair_view(idea)?;
            ensure!(plan.snapshot == before.snapshot, "The conflict changed");
            // Ask once for a materially different fix when the isolated compile
            // or tests failed. Never retry a skipped suite or consume a question.
            if plan.agent == "patch"
                && plan.stage == "review"
                && plan.validation.iter().any(|v| {
                    v.contains("Compilation failed")
                        || (v.contains(" failed ·") && !v.contains("· 0 failed ·"))
                })
            {
                self.auto_allowed(idea)?;
                let prior = plan.clone();
                let feedback=format!("The previous draft failed isolated validation. Review the test and compiler diagnostics, fix the root cause, preserve every original test, and return a different patch. {}",plan.validation.join(" "));
                self.clone()
                    .perform_repair(&prior, "repair-plan", None, &feedback, true)
                    .await?;
                plan = self.repair_view(idea)?;
                ensure!(
                    plan.snapshot == before.snapshot
                        && plan.draft.as_ref().map(|d| &d.rows)
                            != prior.draft.as_ref().map(|d| &d.rows),
                    "No new repair after failed validation"
                );
            }
            self.authorize_auto(&plan)?;
            self.check_draft(&plan)?;
            self.log(
                Level::Info,
                "merge",
                format!(
                    "{idea} · Automatically accepting verified repair {}",
                    plan.digest()
                ),
            );
            self.clone()
                .perform_repair(&plan, "repair-apply", None, "", true)
                .await?;
            if self.db.meta_get(&format!("merge-done:{idea}"))?.is_some()
                && self
                    .db
                    .meta_get(&format!("merge-blocked:{idea}"))?
                    .is_none()
            {
                self.toast(
                    "Merge repair finished",
                    "Integration checks passed. The workflow can continue.",
                );
                self.wake.notify_waiters();
                return Ok(());
            }
        }
        bail!("Repair sequence needs review")
    }

    pub(super) async fn validate_unity_patch(
        self: &Arc<Self>,
        plan: &mut RepairView,
    ) -> Result<()> {
        let digest_before = plan.snapshot.clone();
        let verdict = self.run_isolated_checks(plan).await;
        ensure!(
            self.scan_repair(&plan.id)?.snapshot == digest_before,
            "Repair changed during QA"
        );
        if let Err(e) = verdict {
            self.log(
                Level::Warn,
                "merge",
                format!("{} · Unity validation needs attention: {e:#}", plan.id),
            );
            plan.validation
                .push("Unity checks incomplete or failed. Review the desktop test logs.".into());
        } else if matches!(verdict, Ok(true)) {
            plan.validation.push(AVAILABLE_CHECKS.into());
        } else {
            plan.validation.push("Unity checks passed".into());
        }
        plan.mark("review");
        Ok(())
    }

    async fn run_isolated_checks(self: &Arc<Self>, v: &mut RepairView) -> Result<bool> {
        let mut deferred = false;
        let cfg = self.cfg.read().unity.clone();
        ensure!(cfg.allow_batch, "Unity batch validation is disabled");
        let exe = UnityBridge::new(&self.paths.root, cfg.editor_path).launch_executable()?;
        let logs = self
            .paths
            .studio_dir()
            .join("repair-checks")
            .join(v.digest());
        std::fs::create_dir_all(&logs)?;
        let (studio, plan) = (self.clone(), v.clone());
        let project =
            tokio::task::spawn_blocking(move || studio.export_draft_project(&plan)).await??;
        let _lease=crate::unity::verification_slot().await?;
        for stage in ["Compile", "EditMode", "PlayMode"] {
            ensure!(
                !self
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire)
                    && self.scan_repair(&v.id)?.snapshot == v.snapshot,
                "Cancelled or stale review"
            );
            let mut progress = v.clone();
            progress
                .validation
                .push(format!("Unity · {stage} in progress"));
            progress.mark("checking");
            self.save_repair(&progress)?;
            self.log(
                Level::Info,
                "merge",
                format!("{} · Checking Unity {stage} in isolation", v.id),
            );
            let mut cmd = tokio::process::Command::new(&exe);
            let result = logs.join(format!("{stage}.xml"));
            cmd.kill_on_drop(true)
                .current_dir(project.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .args(["-batchmode", "-nographics", "-projectPath"])
                .arg(project.path())
                .arg("-logFile")
                .arg(logs.join(format!("{stage}.log")));
            if stage == "Compile" {
                cmd.arg("-quit");
            } else {
                ensure!(!result.exists(), "Previous test result exists");
                cmd.args(["-runTests", "-testPlatform", stage, "-testResults"])
                    .arg(&result);
            }
            let mut child=cmd.spawn()?;
            let status=self.await_unity_stage(&mut child,&logs.join(format!("{stage}.log")),&v.id,stage).await?;
            if stage != "Compile" {
                if let Ok(text) = std::fs::read_to_string(&result) {
                    if test_summary(&text).is_err() {
                        if let Ok(doc) = roxmltree::Document::parse(&text) {
                            let root = doc.root_element();
                            let count = |k: &str| root.attribute(k)?.parse::<usize>().ok();
                            if let (true, Some(p), Some(f), Some(s), Some(i)) = (
                                root.has_tag_name("test-run"),
                                count("passed"),
                                count("failed"),
                                count("skipped"),
                                count("inconclusive"),
                            ) {
                                v.validation.push(format!("{stage} · {p} passed · {f} failed · {s} skipped · {i} inconclusive"));
                            }
                        }
                    }
                }
            }
            if stage == "Compile" && !status.success() {
                v.validation.push("Compilation failed. Check the Unity compiler diagnostics on the owning desktop.".into());
            }
            ensure!(status.success(), "{stage} failed. See {}", logs.display());
            let message = if stage == "Compile" {
                "passed".to_owned()
            } else {
                let report = test_summary(&std::fs::read_to_string(&result)?)?;
                deferred |= !report.deferred.is_empty();
                report.summary
            };
            v.validation.push(format!("{stage} · {message}"));
        }
        Ok(deferred)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_count_empty_inconsistent_or_failed_reports_as_a_pass() {
        let xml = r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed"/></test-run>"#;
        assert!(test_summary(xml).is_ok());
        for bad in [
            xml.replace("total=\"1\"", "total=\"0\""),
            xml.replace("skipped=\"0\"", "skipped=\"1\""),
            xml.replace("Passed", "Failed"),
            "no result".into(),
        ] {
            assert!(test_summary(&bad).is_err())
        }
        assert!(negative_qa(
            "**Integration verdict — FAIL.** Local cases passed."
        ));
        assert!(negative_qa("**FAIL for integration.**"));
        assert!(!negative_qa("Verdict — PASS"));
        assert!(!negative_qa("QA verdict: PASS. 31 passed, 0 failed, 0 blocked, no failures."));
        assert!(negative_qa("QA verdict: 31 passed, 0 failed, 1 blocked."));
        assert!(negative_qa("QA verdict: 31 passed, 10 failed."));
        assert!(negative_qa("Recommendation: do not merge."));
        assert!(!crate::config::AutopilotConfig::default().auto_resolve_conflicts);
    }
    #[tokio::test]
    async fn disabled_automation_and_existing_approvals_are_never_consumed() {
        let (_tmp, s, id, role, _task) = super::super::tests::fixture().await;
        let plan = s.scan_repair(&id).unwrap();
        assert!(s.authorize_auto(&plan).is_err());
        s.save_repair(&plan).unwrap();
        s.executing.lock().insert(id.clone());
        s.cfg.write().autopilot.auto_resolve_conflicts = true;
        assert!(s.clone().auto_repair_loop(&id).await.is_err());
        assert_eq!(s.repair_view(&id).unwrap().digest(), plan.digest());
        assert!(role.join(super::super::tests::NEW).exists());
    }
}
