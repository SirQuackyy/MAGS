//! Review only the executable checks returned by Studio::checked_merge_target.
//! A successful queue check on its own says nothing about compilation.
use super::*;
use studio_core::engine::{CheckedMerge, CheckedRun};

fn label(run: &CheckedRun) -> String {
    if run.stage == "Compile" && run.result == "Passed" {
        "Compile passed".into()
    } else {
        format!("{} · {}", run.stage, run.result)
    }
}

fn details(head: &str, run: &CheckedRun) -> String {
    let mut text = format!(
        "{}\nCandidate {}\nEditor SHA-256  {}\nLog SHA-256  {}",
        label(run),
        head,
        run.editor_sha256,
        run.log_sha256,
    );
    if let Some(sha) = &run.results_sha256 {
        text.push_str(&format!("\nResults SHA-256  {sha}"));
    }
    text
}

pub(super) fn badges(target: &CheckedMerge) -> gpui::Div {
    let mut strip = div().min_w_0().flex().flex_wrap().items_center().gap_1();
    if target.checks.is_empty() {
        return strip.child(
            chip("No compile check", MUTED)
                .id("review-no-compile")
                .tooltip(crate::app::perf::tip(
                    "The queue checked the changes. This review did not require a compile run.",
                )),
        );
    }
    for (index, run) in target.checks.iter().enumerate() {
        strip = strip.child(
            chip(label(run), OK)
                .id(("review-receipt", index))
                .tooltip(crate::app::perf::tip(details(&target.head, run))),
        );
    }
    strip
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_distinguish_compile_and_test_results_and_identify_their_logs() {
        let mut run = CheckedRun {
            stage: "Compile".into(),
            result: "Passed".into(),
            editor_sha256: "a".repeat(64),
            log_sha256: "b".repeat(64),
            results_sha256: None,
        };
        let head = "c".repeat(40);
        assert_eq!(label(&run), "Compile passed");
        let text = details(&head, &run);
        assert!(text.contains(&head));
        assert!(text.contains(&run.editor_sha256));
        assert!(text.contains(&run.log_sha256));
        assert!(!text.contains("Results"));
        for stage in ["EditMode", "PlayMode"] {
            run.stage = stage.into();
            run.result = "12 passed".into();
            run.results_sha256 = Some("d".repeat(64));
            assert_eq!(label(&run), format!("{stage} · 12 passed"));
            assert!(details(&head, &run).contains(&"d".repeat(64)));
        }
    }
}
