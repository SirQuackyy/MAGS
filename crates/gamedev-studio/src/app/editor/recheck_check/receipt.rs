//! The disposable queue target is real. The optional presentation-only row
//! is deliberately synthetic. It never enters the engine proof or DB.
use super::*;
use studio_core::engine::CheckedMerge;

pub(super) const STEPS: &[&str] = &[
    "rv-receipt",
    "rv-receipt-hide",
    "rv-receipt",
    "rv-reload",
    "rv-close",
    "finish",
];

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("receipt")
}

fn pin(studio: &Studio, id: &str, shown: &CheckedMerge) -> Result<()> {
    let root = &studio.paths.root;
    let meta = |key: &str| studio.db.meta_get(&format!("{key}:{id}"));
    let proof: Value = serde_json::from_str(
        &meta("verified-v1")?.ok_or_else(|| anyhow::anyhow!("missing proof"))?,
    )?;
    ensure!(
        root.canonicalize()? == *root
            && root.join(".mags-disposable").is_file()
            && !root.join("ProjectSettings").exists()
            && shown.checks.is_empty()
            && shown.branch == "main"
            && git(root, &["remote"])?.is_empty()
            && git(root, &["symbolic-ref", "--short", "HEAD"])?.trim() == "main"
            && git(root, &["rev-parse", "HEAD"])?.trim() == shown.base
            && git(root, &["status", "--porcelain", "--untracked-files=no"])?.is_empty()
            && proof["runs"] == json!([])
            && proof["head"] == shown.head
            && proof["inputs"]["base"] == shown.base
            && proof["checked"] == shown.checked_ms
            && studio.main_merge_commit(id).is_none()
            && meta("discarded")?.is_none()
            && meta("review-revert")?.is_none()
            && meta("merge-recheck")?.is_none(),
        "wrong fixture, decision or executable proof"
    );
    Ok(())
}

pub(super) fn before(
    i: usize,
    studio: &Studio,
    id: &str,
    shown: &CheckedMerge,
    trace: &Value,
    next: &mut String,
) -> Result<()> {
    pin(studio, id, shown)?;
    let wt = studio.worktrees.path_for(&format!("integration-{id}"));
    let tip = git(&wt, &["rev-parse", "HEAD"])?;
    ensure!(
        wt.canonicalize()? == wt
            && wt.starts_with(&studio.paths.root)
            && git(&wt, &["status", "--porcelain", "--untracked-files=all"])?.is_empty()
            && git(&wt, &["symbolic-ref", "--short", "HEAD"])?.trim()
                == studio_core::worktree::integration_branch(id)
            && git(
                &studio.worktrees.path_for(&format!("candidate-{id}")),
                &["rev-parse", "HEAD"]
            )?
            .trim()
                == shown.head
    );
    let live = i < 4;
    let expanded = matches!(i, 1 | 3);
    ensure!(
        trace["files"] == json!([LIMIT, TALLY])
            && trace["base"] == shown.base
            && trace["head"] == tip.trim()
            && trace["available"] == live
            && trace["receiptSample"]["synthetic"] == true
            && trace["receiptSample"]["armed"] == live
            && (trace["generation"] == trace["receiptSample"]["generation"]) == live
            && trace["inspectedRun"] == if expanded { json!(0) } else { Value::Null }
            && trace["confirm"].is_null()
            && trace["discard"] == false,
        "wrong displayed receipt at {i}"
    );
    let mut painted = json!({});
    if live {
        ensure!(
            trace["runChecks"] == json!([])
                && tip.trim() == shown.head
                && studio.checked_merge_target(id)? == *shown
                && next.is_empty()
        );
        painted["rv-receipt"] = json!("Compile · Simulated");
        if expanded {
            let sha = studio_core::golden::sha256_hex;
            painted["receipt-project"] = json!(shown.base);
            painted["receipt-head"] = json!(shown.head);
            painted["receipt-editor"] = json!(sha(b"MAGS sample only. No Unity Editor.\n"));
            painted["receipt-log"] = json!(sha(format!(
                "Offline sample\n{}\n{}\n",
                shown.base, shown.head
            )
            .as_bytes()));
        }
    } else {
        ensure!(
            tip.trim() == next.as_str()
                && !next.is_empty()
                && trace["runChecks"].is_null()
                && trace["failure"] == "moved"
                && studio.checked_merge_target(id).is_err()
        );
    }
    ensure!(
        trace["receiptSample"]["painted"] == painted,
        "wrong painted rows at {i}"
    );
    if i == 3 {
        // Simulate a second writer only on this private replay's disposable
        // integration worktree. Refresh must retire the previous selection.
        let file = wt.join(LIMIT);
        ensure!(
            file.canonicalize()? == file
                && fs::read_to_string(&file)? == "class Limit { public const int Goal = 10; }\n"
        );
        fs::write(file, "class Limit { public const int Goal = 14; }\n")?;
        *next = commit_all(&wt, "Replace sample integration after receipt review")?
            .ok_or_else(|| anyhow::anyhow!("sample replacement missing"))?;
        ensure!(
            *next != shown.head
                && git(&wt, &["rev-parse", "HEAD^"])?.trim() == shown.head
                && studio.checked_merge_target(id).is_err()
        );
    }
    Ok(())
}

pub(super) fn finish(studio: &Studio, id: &str, shown: &CheckedMerge, next: &str) -> Result<()> {
    pin(studio, id, shown)?;
    ensure!(!next.is_empty() && studio.checked_merge_target(id).is_err());
    println!(
        "MAGS_CHECK_RESULT {}",
        json!({"base":shown.base,"candidate":shown.head,
        "replacement":next,"synthetic":true,"executions":0,"decisions":0})
    );
    Ok(())
}
