//! Presentation only. Keep the check result, pins and retry policy intact.
//! The queue record also serves older repair clients. Never take a path or
//! action from its text. Only name a file already present in the visible diff.
use super::{Load, ReviewDiff};
use std::sync::Arc;

pub(super) struct Notice<'a> {
    pub label: &'static str,
    pub text: std::borrow::Cow<'a, str>,
}

pub(super) fn describe<'a>(reason: &'a str, diff: &Load<Arc<ReviewDiff>>) -> Notice<'a> {
    let files = match diff {
        Load::Ready(diff) => diff.files.as_slice(),
        _ => &[],
    };
    summarize(reason, files.iter().map(|file| file.path.as_str()))
}

fn summarize<'a, 'p>(reason: &'a str, files: impl Iterator<Item = &'p str>) -> Notice<'a> {
    if reason == "The target or integration revision is unchecked. Run the workflow checks again." {
        return Notice {
            label: "Review out of date",
            text:
                "The project or candidate changed. Recheck the merge and review the updated diff."
                    .into(),
        };
    }
    if reason.starts_with("Save changes in the candidate checkout") {
        return Notice {
            label: "Unsaved changes",
            text: "Keep a copy of your edits outside the candidate checkout. Restore a clean checkout, then recheck.".into(),
        };
    }
    // Historical records use Rust debug tuples. Match the complete single-path
    // payload, including the closing delimiters. Do not guess from a substring
    // or misrepresent a multi-file or multi-gate failure as one file.
    if let Some((queue, tail)) = reason.split_once("; conflicts: ") {
        if queue.starts_with("merged ") && tail.starts_with("[(\"project-base\", [") {
            let path = tail
                .strip_prefix("[(\"project-base\", [")
                .and_then(|body| body.strip_suffix("])]"))
                .filter(|quoted| quoted.len() <= 512)
                .and_then(|quoted| {
                    files.take(512).find(|path| {
                        !path.is_empty() && path.len() <= 160
                            && !path.contains(['\\', ':'])
                            && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
                            && path.chars().all(|ch| !ch.is_control()
                                && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
                            && format!("{path:?}") == quoted
                    })
                });
            let text = if let Some(path) = path {
                format!("The project and workflow both changed {path}. Resolve the overlap, then recheck.")
            } else {
                "The project and workflow have overlapping changes. Review the affected files and resolve conflicts before rechecking.".to_owned()
            };
            return Notice {
                label: "Merge conflict",
                text: text.into(),
            };
        }
    }
    Notice {
        label: "Merge unavailable",
        text: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn conflict(paths: &[&str]) -> String {
        format!(
            "merged 2 branch(es) into studio/private/candidate; conflicts: {:?}",
            [("project-base", paths)]
        )
    }

    #[test]
    fn exact_visible_file_only_and_no_private_branch() {
        for path in [
            "Assets/Script A.cs",
            "Assets/灯/Script A.cs",
            "Assets/Notes \"v2\".txt",
        ] {
            let msg = conflict(&[path]);
            let note = summarize(&msg, ["Other", path].into_iter());
            assert_eq!(note.label, "Merge conflict");
            assert!(note.text.contains(path) && note.text.contains("recheck"));
            assert!(!note.text.contains("private"));
        }
    }

    #[test]
    fn ambiguous_unsafe_or_missing_names_cannot_suggest_a_single_file() {
        for msg in [
            conflict(&["a.cs", "b.cs"]),
            conflict(&["aa.cs"]),
            conflict(&["/private/a.cs"]),
            conflict(&["../a.cs"]),
            conflict(&["Assets/\u{202e}a.cs"]),
            conflict(&["a.cs"]) + "; merge-gate violations: rule",
        ] {
            let note = summarize(
                &msg,
                ["a.cs", "/private/a.cs", "../a.cs", "Assets/\u{202e}a.cs"].into_iter(),
            );
            assert_eq!(note.label, "Merge conflict");
            assert!(!note.text.contains("a.cs"));
        }
    }

    #[test]
    fn preserve_unknown_diagnostics_and_separate_recovery_steps() {
        let moved =
            "The target or integration revision is unchecked. Run the workflow checks again.";
        assert_eq!(
            summarize(moved, std::iter::empty()).label,
            "Review out of date"
        );
        assert_eq!(
            summarize(
                "Save changes in the candidate checkout first",
                std::iter::empty()
            )
            .label,
            "Unsaved changes"
        );
        let plugin = "A required plugin failed. Review its error.";
        assert_eq!(summarize(plugin, std::iter::empty()).text, plugin);
    }
}
