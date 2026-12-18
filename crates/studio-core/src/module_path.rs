//! Carry a selected module path through the existing request/backlog pipeline.
//! These hints cannot grant permissions or authorize a manual step.
mod steps;
pub use steps::{parse,tool_manifest,validate_steps,Intent,Step,MANIFEST};
pub const PREFIX: &str = "Studio workflow • ";
pub const STEPS: &str = "\nRequested Studio modules:\n";
pub const MANUAL: &str = "user step: ";

/// Check the actual task dependency graph before review. Several stages can be
/// covered by one task (in particular, MAGS uses a single final QA task).
pub fn review<'a>(
    prompt: &str,
    tasks: impl Iterator<Item = (&'a str, &'a str, &'a str, &'a [String])>,
) -> Vec<String> {
    if !prompt.starts_with(PREFIX) {
        return vec![];
    }
    let Some((_, list)) = prompt.rsplit_once(STEPS) else {
        return vec![];
    };
    let structured=list.contains(MANIFEST);
    let tasks: Vec<_> = tasks.collect();
    let mut warnings = vec![];
    let mut previous: Option<(&str, Vec<&str>)> = None;
    for (i, line) in list.lines().enumerate() {
        let Some(step) = line.strip_prefix(&format!("{}. ", i + 1)) else {
            break;
        };
        let Some((name, hint)) = step.split_once(" — ") else {
            break;
        };
        if let Some(action) = hint.strip_prefix(MANUAL) {
            warnings.push(format!("Manual step • {name}: {action}"));
            continue;
        }
        if structured && !tasks.is_empty() {
            // v1 binds unique IDs to the approved graph in validate_steps.
            continue;
        }
        let tag = format!("[{name}]").to_lowercase();
        let ids: Vec<_> = tasks
            .iter()
            .filter(|(_, title, detail, _)| {
                title.to_lowercase().contains(&tag) || detail.to_lowercase().contains(&tag)
            })
            .map(|t| t.0)
            .collect();
        if ids.is_empty() {
            warnings.push(format!(
                "No task is tagged [{name}]. Check the plan or request a revision."
            ));
            continue;
        }
        if let Some((prior, prior_ids)) = previous {
            let mut pending = ids.clone();
            let mut seen = std::collections::HashSet::new();
            while let Some(id) = pending.pop() {
                if seen.insert(id) {
                    if let Some(task) = tasks.iter().find(|t| t.0 == id) {
                        pending.extend(task.3.iter().map(String::as_str));
                    }
                }
            }
            if !prior_ids.iter().any(|id| seen.contains(id)) {
                warnings.push(format!(
                    "Check the handoff from {prior} to {name}. No task dependency links them."
                ));
            }
        }
        previous = Some((name, ids));
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_missing_steps_manual_work_and_transitive_handoffs() {
        let prompt = format!(
            "{PREFIX}Goal{STEPS}1. Art — draw\n2. QA — test\n3. Review — {MANUAL}approve\n\nReferences"
        );
        let a = vec!["a".to_owned()];
        let b = vec!["b".to_owned()];
        let tasks = [
            ("a", "[Art]", "", &[][..]),
            ("b", "wire", "", &a[..]),
            ("c", "test", "[QA]", &b[..]),
        ];
        assert_eq!(
            review(&prompt, tasks.into_iter()),
            ["Manual step • Review: approve"]
        );
        assert!(review(&prompt, [tasks[0], tasks[2]].into_iter())[0].contains("handoff"));
        assert!(review(&prompt, [tasks[0]].into_iter())[0].contains("[QA]"));
        assert!(review("plain request", tasks.into_iter()).is_empty());
    }
}
