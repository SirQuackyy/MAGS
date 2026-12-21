//! Keep only reversible view choices. A restored thread must still be listed
//! under this idea in the active project's history. Forks require a fresh click.
use std::collections::BTreeMap;
use studio_core::timeline::ThreadInfo;

#[derive(Default)]
pub(in crate::app) struct Bookmark {
    pub(super) open: bool,
    pub(super) idea: String,
    pub(super) thread: Option<String>,
    pub(super) sel: Option<i64>,
    pub(super) drafts: ForkDrafts,
}

impl Bookmark {
    pub(in crate::app) fn has_draft(&self) -> bool {
        !self.drafts.0.is_empty()
    }
}

#[derive(Default)]
pub(super) struct ForkDrafts(BTreeMap<(String, String, String), String>);

impl ForkDrafts {
    pub(super) fn remember(&mut self, idea: &str, thread: &str, turn: String, text: String) {
        if !text.is_empty() {
            self.0
                .insert((idea.to_owned(), thread.to_owned(), turn), text);
        }
    }
    pub(super) fn take(&mut self, idea: &str, thread: &str, turn: &str) -> String {
        self.0
            .remove(&(idea.to_owned(), thread.to_owned(), turn.to_owned()))
            .unwrap_or_default()
    }
}

/// Unlike reopening the general timeline, a task link can only show its
/// current, unambiguous thread. It must never fall through to another task.
pub(super) fn task_thread(
    threads: &[ThreadInfo],
    idea: &str,
    task: &str,
    id: &str,
    current: Option<&str>,
) -> Option<String> {
    if id.is_empty() || current != Some(id) {
        return None;
    }
    let mut candidates = threads.iter().filter(|t| t.thread_id == id);
    let target = candidates.next()?;
    (candidates.next().is_none()
        && target.idea.as_deref() == Some(idea)
        && target.task.as_deref() == Some(task))
    .then(|| id.to_owned())
}

pub(super) fn thread_for(threads: &[ThreadInfo], selected: Option<&str>) -> Option<String> {
    let restored = selected.and_then(|id| threads.iter().find(|t| t.thread_id == id));
    restored
        .or_else(|| threads.iter().rev().find(|t| !t.retired))
        .or_else(|| threads.last())
        .map(|t| t.thread_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(name: &str, retired: bool) -> ThreadInfo {
        ThreadInfo {
            thread_id: name.to_owned(),
            idea: Some("pier".into()),
            task: None,
            role: studio_core::roles::Role::Orchestrator,
            cwd: Default::default(),
            started_ms: 1,
            retired,
            handoff_from: None,
        }
    }

    #[test]
    fn opening_a_task_never_falls_back_to_a_newer_or_reassigned_thread() {
        let mut chosen = thread("selected", false);
        chosen.task = Some("lamps".into());
        let other = thread("newer", false);
        let pair = vec![chosen.clone(), other];
        let open =
            |rows: &[ThreadInfo], current| task_thread(rows, "pier", "lamps", "selected", current);
        assert_eq!(open(&pair, Some("selected")).as_deref(), Some("selected"));
        assert_eq!(open(&pair, Some("newer")), None);
        assert_eq!(open(&pair[1..], Some("selected")), None);
        assert_eq!(
            open(&[chosen.clone(), chosen.clone()], Some("selected")),
            None
        );
        chosen.idea = Some("another".into());
        assert_eq!(open(&[chosen], Some("selected")), None);
        assert_eq!(
            task_thread(&pair, "pier", "other", "selected", Some("selected")),
            None
        );
    }

    #[test]
    fn a_restored_thread_must_still_be_in_the_active_idea_history() {
        let threads = [thread("A", true), thread("B", false), thread("C", true)];
        assert_eq!(thread_for(&threads, Some("A")).as_deref(), Some("A"));
        assert_eq!(thread_for(&threads, Some("missing")).as_deref(), Some("B"));
        assert_eq!(thread_for(&threads, None).as_deref(), Some("B"));
        assert_eq!(thread_for(&[], Some("A")), None);
    }

    #[test]
    fn fork_text_is_offered_once_on_the_same_idea_thread_and_turn_only() {
        let mut saved = Bookmark::default();
        saved
            .drafts
            .remember("pier", "worker", "turn-2".into(), "adjust the beam".into());
        for (id, thread, turn) in [
            ("new", "worker", "turn-2"),
            ("pier", "other", "turn-2"),
            ("pier", "worker", "turn-1"),
        ] {
            assert!(saved.drafts.take(id, thread, turn).is_empty());
            assert!(saved.has_draft());
        }
        assert_eq!(
            saved.drafts.take("pier", "worker", "turn-2"),
            "adjust the beam"
        );
        assert!(!saved.has_draft());
        assert!(saved.drafts.take("pier", "worker", "turn-2").is_empty());
    }
}
