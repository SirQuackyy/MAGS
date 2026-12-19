//! The merge log may contain absolute paths, plugin stderr, project contents,
//! account names and tokens. Only fixed, actionable messages cross devices.
use super::*;

pub(super) const GENERIC_EXECUTABLE: &str = "An executable Unity check stopped. Inspect the test results and restore any required fixtures before checking the candidate again.";

pub(super) fn explain(raw: &str) -> Option<&'static str> {
    let msg = raw.to_ascii_lowercase();
    let any = |terms: &[&str]| terms.iter().any(|t| msg.contains(t));
    Some(
        // The failed stage is authoritative. The rest may contain assertion
        // text or paths that happen to include words like "compile failed".
        if msg.contains("required executable checks: editmode failed (") {
            "EditMode failed. Review the failing cases in the candidate’s EditMode results, correct them, and recheck."
        } else if msg.contains("required executable checks: playmode failed (") {
            "PlayMode failed. Review the failing cases in the candidate’s PlayMode results, correct them, and recheck."
        } else if msg.contains("cannot verify the approved execution plan") {
            // The fixture name in a structured hold is untrusted text. A path
            // like "Tests/candidate moved.txt" is not a branch movement.
            if msg.contains("missing required test fixture") {
                "A required test fixture is missing from the current candidate. Restore the approved plan and test input on the owning desktop, then recheck. Completed tasks are saved."
            } else if msg.contains("empty required test fixture") {
                "A required test fixture is empty. Restore the approved plan and expected test contents on the owning desktop, then recheck. Completed tasks are saved."
            } else {
                "The approved task plan is missing or inconsistent. Restore its matching project journal and blueprint on the owning desktop, then recheck. Completed tasks are saved."
            }
        } else if msg.contains("missing required test fixture") {
            "A required test fixture is missing from the checked candidate. Restore the declared test input on the owning desktop and recheck QA. Completed tasks are saved."
        } else if msg.contains("empty required test fixture") {
            "A required test fixture is empty. Restore its expected contents on the owning desktop and recheck QA."
        } else if any(&[
            "destination changed",
            "branch changed",
            "changed branches",
            "changed at publication",
            "candidate moved",
            "candidate changed",
            "stale base",
            "could not verify revisions",
            "missing its project base",
        ]) {
            "The target or one of the task branches moved. Rebuild the combined candidate and review its new checks."
        } else if any(&["lfs", "large file storage"]) {
            "The repository is missing verified Git LFS bytes. Restore the pinned object on the owning desktop before checking again."
        } else if any(&[
            "missing declared output",
            "required output",
            "missing verified delivery",
            "output receipt",
            "changed since",
            "output pin",
            "output reference",
            "unchanged from the input",
            "missing predecessor",
        ]) {
            "An output or its receipt is missing or changed. Verify the producer’s saved files and pinned revision before retrying integration."
        } else if any(&[
            "configure a trusted qa runner",
            "no trusted runner",
            "qa trust directory",
        ]) {
            "The owning desktop needs a trusted QA runner for this check. Configure its public key outside the project. Completed work is saved."
        } else if any(&[
            "signer is not trusted",
            "invalid qa signature",
            "signed qa evidence changed",
        ]) {
            "A QA signature changed or lost trust. Verify the runner identity and obtain a fresh signature for this candidate before approving."
        } else if any(&[
            "linked or invalid qa",
            "qa receipt changed",
            "qa challenge changed",
            "changed suite evidence",
            "archived compile.log",
        ]) {
            "The saved QA evidence changed or is no longer a regular file. Restore the original results or recheck this candidate before approving."
        } else if any(&["invalid console evidence", "invalid rendering evidence"]) {
            "Waiting for signed QA results from the console or rendering runner. With automatic recovery enabled, MAGS rechecks this candidate when the results arrive."
        } else if any(&[
            "independent-peers",
            "invalid host evidence",
            "invalid guest evidence",
        ]) {
            "Independent multiplayer evidence is missing. Supply both signed observations for this exact candidate and session, then recheck."
        } else if any(&[
            "required test",
            "no unity test executed",
            "required qa evidence",
            "skipped",
            "inconclusive",
            "missing editmode",
            "missing playmode",
            "qa held integration",
        ]) {
            "QA is missing a required pass or has an active hold. Review the named checks and restore the missing test or evidence."
        } else if any(&[
            "compiler failure",
            "compile failed",
            "compiler errors",
            "error cs",
        ]) {
            "Compilation failed. Open the compiler diagnostics on the owning desktop and fix the failing assembly before rechecking."
        } else if any(&[
            "unity rewrote",
            "unity generated",
            "unity removed",
            "import failed",
            "deserialization",
            "asset import",
            "project integrity",
        ]) {
            "Unity import or reference validation failed. Restore the affected asset and its original metadata through the editor."
        } else if any(&[
            "playmode failed",
            "editmode failed",
            "verification incomplete",
            "required executable checks",
        ]) {
            GENERIC_EXECUTABLE
        } else if any(&["provider", "rate limit", "quota", "billing"]) {
            "A provider did not confirm the operation. Check the saved receipt and account status before submitting any paid work again."
        } else if any(&[
            "approval",
            "review authority",
            "asset review",
            "permission denied",
            "owner review",
            "access denied",
        ]) {
            "Review authority or a required approval is missing. Ask the authorized reviewer to decide on the current version."
        } else if any(&[
            "semantic",
            "assembly boundary",
            "architecture:",
            "architectural",
        ]) {
            "An architecture or symbol check blocked integration. Inspect the assembly dependencies and target configuration on the desktop."
        } else {
            return None;
        },
    )
}

pub(super) fn note_assets(view: &mut RepairView) {
    if view.reason != "conflict" {
        return;
    }
    let count = view
        .files
        .iter()
        .filter(|f| draft::whole_only(&f.path))
        .count();
    if count > 0 {
        view.validation.push(format!("{count} whole-file decisions. Compare the local and task revisions by object ID. Binary and Unity assets cannot be combined as text."));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{command, fixture, NEW, SCRIPT};
    use super::*;
    use crate::engine::merge_checks::{Check, Gate};
    use crate::worktree::commit_all;
    use std::fs;

    const CONFLICT: &str =
        "Task integration paused. Conflict integrating move into unity-systems: A.cs";

    #[tokio::test]
    async fn clean_reinspection_preserves_the_reason_and_never_authorizes_an_empty_plan(
    ) -> Result<()> {
        let (_tmp, s, id, role, _task) = fixture().await;
        fs::remove_file(role.join(NEW))?;
        git(&role, &["restore", "--", SCRIPT])?;
        let before = git(&role, &["rev-parse", "HEAD"])?;
        s.db.meta_set(&format!("merge-blocked:{id}"), CONFLICT)?;
        let mut old = s.repair_seed(&id)?;
        old.mark("inspected");
        old.backup = Some(before.trim().into());
        s.save_repair(&old)?;
        s.recover_empty_inspections();
        let inspected = s.repair_view(&id)?;
        assert_eq!(inspected.stage, "manual");
        assert_eq!(inspected.agent, "desktop");
        assert_eq!(inspected.backup, old.backup);
        assert!(inspected.files.is_empty() && !inspected.composer);
        assert_eq!(inspected.validation.len(), 1);
        assert!(inspected.validation[0].contains("no conflicting paths"));
        assert!(!inspected.validation[0].contains("limit"));
        s.recover_empty_inspections();
        assert_eq!(inspected.digest(), s.repair_view(&id)?.digest());
        assert!(command(&s, &id, "repair-apply").await.is_err());
        assert_eq!(before, git(&role, &["rev-parse", "HEAD"])?);
        assert_eq!(s.db.tasks(&id)?[0].0.attempts, 2);
        assert!(s.main_merge_commit(&id).is_none());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn binary_content_beyond_git_probe_is_read_only_and_retains_both_ids() -> Result<()> {
        let (_tmp, s, id, role, _task) = fixture().await;
        fs::remove_file(role.join(NEW))?;
        let mut raw = vec![b'a'; 32_000];
        raw.extend_from_slice(b"\0private-marker");
        fs::write(role.join(SCRIPT), &raw)?;
        commit_all(&role, "embedded binary")?;
        s.db.meta_set(&format!("merge-blocked:{id}"), CONFLICT)?;
        command(&s, &id, "repair-inspect").await?;
        let review = s.repair_view(&id)?;
        assert_eq!(review.stage, "manual");
        assert!(!review.composer && review.draft.is_none());
        assert!(review
            .validation
            .iter()
            .any(|line| line.contains("binary data")));
        let file = &review.files[0];
        assert!(file.local.is_some() && file.committed.is_some() && file.local != file.committed);
        assert!(!s.phone_repairs().to_string().contains("private-marker"));
        assert!(command(&s, &id, "repair-apply").await.is_err());
        assert_eq!(fs::read(role.join(SCRIPT))?, raw);
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn historical_and_fresh_vetoes_are_one_row_per_gate_without_leaking_messages(
    ) -> Result<()> {
        let (_tmp, s, id, _, _) = fixture().await;
        let raw = "Could not publish the checked candidate. Destination changed /Users/private";
        let mut rows = Vec::new();
        for gate in [Gate::Revisions, Gate::Rules, Gate::Tasks, Gate::Integration] {
            rows.push(Check::passed(gate));
            rows.push(Check::blocked(gate));
            rows.push(Check::passed(gate));
        }
        let checked = crate::db::now_ms();
        let evidence = format!("merge-evidence:{id}");
        let block = format!("merge-blocked:{id}");
        s.db.meta_set(&block, raw)?;
        let legacy = json!({"binding":digest(raw),"checked":checked,"pin":null,"rows":rows});
        s.db.meta_set(&evidence, &legacy.to_string())?;
        for stored in [false, true] {
            if stored {
                s.remember_checks(&id, checked, None, Some(raw), rows.clone());
                let saved: Value = serde_json::from_str(&s.db.meta_get(&evidence)?.unwrap())?;
                assert_eq!(saved["rows"].as_array().unwrap().len(), 4);
            }
            let report = &s.companion_merge_checks()[0];
            let checks = report["rows"].as_array().unwrap();
            assert_eq!(checks.len(), 4);
            assert!(checks
                .iter()
                .all(|r| r["state"] == "blocked" && r["count"] == 1));
            assert!(!report.to_string().contains("private"));
        }
        s.db.meta_set(&block, CONFLICT)?;
        for with_evidence in [false, true] {
            if with_evidence {
                s.remember_checks(
                    &id,
                    checked,
                    None,
                    Some(CONFLICT),
                    vec![Check::blocked(Gate::Tasks)],
                );
            }
            assert_eq!(
                s.companion_merge_checks()[0]["rows"][0]["gate"],
                "conflicts"
            );
        }
        assert_eq!(
            reason("plugin gate(s) failed; conflicts: private").0,
            "plugins"
        );
        assert_eq!(
            reason("merged 1 branch; merge-gate violations: output; conflicts: private").0,
            "rules"
        );
        assert_eq!(
            reason("permission denied: Conflict integrating move into roles").0,
            "queue"
        );
        s.db.meta_set(&block, "plugin gate(s) failed; conflicts: private")?;
        let mut mistaken = s.repair_seed(&id)?;
        mistaken.reason = "conflict".into();
        mistaken.backup = Some("a".repeat(40));
        mistaken.mark("inspected");
        s.save_repair(&mistaken)?;
        let current = s.repair_view(&id)?;
        assert_eq!(current.reason, "plugins");
        assert_eq!(current.stage, "blocked");
        assert_eq!(current.backup, mistaken.backup);
        assert_ne!(current.digest(), mistaken.digest());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn missing_broken_or_moved_pins_cannot_hide_the_report_or_keep_a_green_revision(
    ) -> Result<()> {
        let (tmp, s, id, _, _) = fixture().await;
        let checked = crate::db::now_ms();
        let key = format!("phone-merge-pin:{id}");
        s.db.meta_delete(&format!("merge-blocked:{id}"))?;
        s.db.meta_set(&format!("merge-done:{id}"), &checked.to_string())?;
        for broken in [
            None,
            Some("123:stale prefix"),
            Some(&format!("{checked}:broken")),
        ] {
            if let Some(value) = broken {
                s.db.meta_set(&key, value)?;
            }
            let report = &s.companion_merge_checks()[0];
            assert_eq!(report["state"], "blocked");
            assert_eq!(
                report["rows"],
                json!([{"gate":"revisions","state":"blocked","count":1}])
            );
            assert!(report.get("base").is_none() && report.get("head").is_none());
        }
        let pin = s.phone_pin(&id)?;
        let (_, base, head): (String, String, String) = serde_json::from_str(&pin)?;
        s.db.meta_set(&key, &format!("{checked}:{pin}"))?;
        s.remember_checks(
            &id,
            checked,
            Some(pin),
            None,
            vec![Check::passed(Gate::Revisions)],
        );
        fs::write(tmp.path().join("new-base.txt"), "later")?;
        commit_all(tmp.path(), "moved project target")?;
        let report = &s.companion_merge_checks()[0];
        assert_eq!(report["state"], "stale");
        assert_eq!(report["base"], base);
        assert_eq!(report["head"], head);
        assert_eq!(
            report["rows"],
            json!([{"gate":"revisions","state":"blocked","count":1}])
        );
        assert!(s.verified(&id).is_err());
        assert!(s.main_merge_commit(&id).is_none());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_new_gate_replaces_only_the_exact_automatic_check_note() -> Result<()> {
        let (_tmp, s, id, _role, _task) = fixture().await;
        let key = format!("merge-repair:{id}");
        let blocked = format!("merge-blocked:{id}");
        s.db.meta_delete(&format!("merge-done:{id}"))?;
        s.db.meta_set(&blocked, "merged 3 branch(es) into studio/example/candidate; merge-gate violations: Required executable checks: Compile failed (exit status: 1)")?;
        let mut initial = s.repair_seed(&id)?;
        initial.mark("remaining");
        s.save_repair(&initial)?;
        let raw = s.pending_check_note(&id).unwrap();
        s.db.meta_set(&blocked, "merged 3 branch(es) into studio/example/candidate; merge-gate violations: Required executable checks: EditMode failed (exit status: 2). Failed · compile failed in /Users/private")?;
        s.refresh_check_note(&id, &raw)?;
        let updated = s.pending_check_note(&id).unwrap();
        let next = s.repair_view(&id)?;
        assert_eq!(next.stage, "remaining");
        assert!(next.at > initial.at && next.binding != initial.binding);
        assert!(next.validation[0].starts_with("EditMode failed"));
        assert!(!updated.contains("private"));
        let mut legacy: serde_json::Value = serde_json::from_str(&updated)?;
        legacy["validation"][0] = GENERIC_EXECUTABLE.into();
        assert!(s.remaining_check_only(&id, &legacy));
        s.db.meta_set(&key, &legacy.to_string())?;
        assert_eq!(s.repair_view(&id)?.digest(), next.digest());
        let phone = s.phone_repairs().to_string();
        assert!(phone.contains("EditMode failed.") && !phone.contains("private"));
        assert_eq!(s.pending_check_note(&id), Some(legacy.to_string()));
        legacy["extra"] = "preserve".into();
        assert!(!s.remaining_check_only(&id, &legacy));
        s.db.meta_set(&key, &legacy.to_string())?;
        assert_eq!(s.repair_view(&id)?.validation[0], GENERIC_EXECUTABLE);
        s.db.meta_set(&key, &updated)?;
        s.db.meta_set(&blocked, "merged 3 branch(es) into studio/example/candidate; merge-gate violations: Required executable checks: PlayMode failed (exit status: 2)")?;
        let mut play = s.repair_seed(&id)?;
        play.mark("remaining");
        play.validation[0] = GENERIC_EXECUTABLE.into();
        s.save_repair(&play)?;
        let shown = s.repair_view(&id)?;
        assert!(shown.validation[0].starts_with("PlayMode failed."));
        assert!(shown.explanation().contains("Merge approval is unavailable"));
        assert!(s.main_merge_commit(&id).is_none());
        assert_eq!(s.pending_check_note(&id), Some(serde_json::to_string(&play)?));
        let mut reviewed: serde_json::Value = serde_json::from_str(&updated)?;
        reviewed["reviewer"] = "keep".into();
        s.db.meta_set(&key, &reviewed.to_string())?;
        s.refresh_check_note(&id, &updated)?;
        assert_eq!(s.db.meta_get(&key)?, Some(reviewed.to_string()));
        s.db.meta_delete(&blocked)?;
        s.refresh_check_note(&id, &updated)?;
        assert!(s.db.meta_get(&key)?.is_some());
        s.db.meta_set(&format!("merge-done:{id}"), "1")?;
        s.refresh_check_note(&id, &updated)?;
        assert_eq!(s.db.meta_get(&key)?, Some(reviewed.to_string()));
        s.db.meta_set(&key, &updated)?;
        s.refresh_check_note(&id, &updated)?;
        assert!(s.db.meta_get(&key)?.is_none());
        s.shutdown().await;
        Ok(())
    }

    #[test]
    fn plan_and_fixture_holds_outrank_branch_words_in_file_names() {
        for kind in ["Missing", "Empty"] {
            let fixture = format!("{kind} required test fixture Tests/candidate moved.txt");
            let detail = explain(&fixture).unwrap();
            assert!(detail.contains("test fixture") && !detail.contains("branches"));
            let combined = format!("{} {fixture}", crate::engine::manifest::PLAN_HOLD);
            let detail = explain(&combined).unwrap();
            assert!(detail.contains("approved plan") && detail.contains("test fixture"));
            assert!(!detail.contains("candidate moved") && !detail.contains("branches"));
        }
    }

    #[test]
    fn diagnostics_are_stage_specific_and_never_echo_private_details() {
        for (cause, detail) in [
            ("destination changed", "target"),
            ("Missing cached LFS content", "LFS"),
            ("Invalid output receipt", "receipt"),
            ("Unity rewrote", "import"),
            ("error CS1234", "Compilation"),
            ("Required test was Skipped", "QA"),
            ("Required executable checks: Missing required test fixture Tests/Peer.txt for task review", "A required test fixture is missing"),
            ("Empty required test fixture", "A required test fixture is empty"),
            ("independent-peers", "multiplayer"),
            (
                "Required QA evidence missing. Configure a trusted QA runner",
                "public key",
            ),
            (
                "Required QA evidence missing. Invalid QA signature",
                "signature",
            ),
            ("Linked or invalid QA directory", "original results"),
            ("Missing or invalid rendering evidence", "rendering runner"),
            ("provider quota", "provider"),
            ("approval required", "approval"),
            ("architecture:", "assembly"),
        ] {
            let line = explain(&format!("{cause} token=private /Users/project")).unwrap();
            assert!(line.contains(detail), "{line}");
            assert!(!line.contains("private") && !line.contains("/Users"));
        }
        assert!(explain("untrusted plugin noise").is_none());
    }
}
