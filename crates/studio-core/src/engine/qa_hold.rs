//! A completed QA turn can report that integration must stop. An explicit
//! rejection vetoes publication. No text, including "PASS", grants approval.
use crate::{dag::TaskNode, roles::Role};
use anyhow::{bail, Result};

pub(super) fn rejects_integration(summary: &str) -> bool {
    summary.lines().any(|line| {
        // Recognize the result header and the status footer used by the
        // workers, regardless of Markdown, underscores or dash style.
        let line = line.to_ascii_lowercase();
        let words: Vec<_> = line
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .take(8)
            .collect();
        let heading = match words.as_slice() {
            ["qa" | "integration", "result" | "verdict" | "status", rest @ ..] => rest,
            ["result" | "verdict" | "status" | "qa" | "recommendation", rest @ ..] => rest,
            ["notes", "qa", rest @ ..] => rest,
            // Avoid making ordinary prose, failure counts or historical
            // examples into a new approval requirement.
            ["hold", "integration", ..]
            | ["fail", "for", "integration", ..]
            | ["do", "not", "merge", ..]
            | ["do", "not", "integrate", ..] => return true,
            _ => return false,
        };
        // An explicit non-result for integration is a hold, even if the
        // surrounding summary says PASS. A note about one deferred device
        // test, or a count of skipped tests, is not an integration verdict.
        let verdict = matches!(
            words.as_slice(),
            ["qa" | "integration", "result" | "verdict" | "status", ..]
                | ["verdict", ..]
                | ["result", "inconclusive" | "skipped"]
        );
        if verdict
            && matches!(
                heading,
                ["inconclusive" | "skipped" | "unverified", ..]
                    | ["not", "run" | "verified" | "executed", ..]
            )
        {
            return true;
        }
        matches!(
            heading,
            [
                "fail" | "failed" | "blocked" | "reject" | "rejected" | "hold",
                ..
            ] | ["do", "not", "merge" | "integrate", ..]
                | ["must", "not", "merge" | "integrate", ..]
                | ["no", "go", ..]
        )
    })
}

pub(super) fn require_clear(tasks: &[(TaskNode, Option<String>, Option<String>)]) -> Result<()> {
    for (node, _, summary) in tasks {
        if node.role == Role::QaTelemetry && summary.as_deref().is_some_and(rejects_integration) {
            bail!("QA held integration for task {}. Review its findings and verify the affected checks before merging.", node.id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_qa_results_are_distinct_from_counts_and_history() {
        for report in [
            "# QA VERIFICATION\n\n**Result — FAIL. Hold integration.**\n705 checks passed.",
            "**Integration verdict — FAIL.**",
            "QA result: blocked",
            "STATUS: BLOCKED",
            "Recommendation — Hold integration until peer verification.",
            "NOTES: QA FAIL. 705 tests passed.",
            "Verdict: NO-GO",
            "Integration verdict — REJECTED",
            "QA status — HOLD",
            "Result: PASS\n**QA verdict: INCONCLUSIVE**",
            "Integration result: SKIPPED. No independent peer.",
            "QA status — NOT_RUN",
            "Result: INCONCLUSIVE",
            "Verdict: not verified",
            "**Do not merge.** The runner saw a desync.",
            "Recommendation: must not integrate until the test passes",
        ] {
            assert!(rejects_integration(report), "{report}");
        }
        for report in [
            "Status: DONE",
            "Result: PASS, 0 failed",
            "QA passed. Failure count 0.",
            "QA skipped an optional device check",
            "QA verdict: PASS. 0 failed, 1 skipped optional test.",
            "Result: skipped optional device check",
            "Previously blocked by a test",
            "The last verdict was FAIL. Verification passed.",
            "QA regression test for previously failed attempts",
            "STATUS: NEEDS_REVIEW",
        ] {
            assert!(!rejects_integration(report), "{report}");
        }
    }
}
