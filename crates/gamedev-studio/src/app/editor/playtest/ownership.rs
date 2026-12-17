//! A window can hide its editor and release its link while keeping a history.
//! A path (including an identical path reopened in a new Studio) cannot
//! establish whether the event thumbnails belong to the current project.
use super::super::scene_dispatch;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

pub(super) struct JournalOwner<T> {
    root: PathBuf,
    owner: Option<Weak<T>>,
}

impl<T> JournalOwner<T> {
    pub(super) fn new(root: &Path, owner: Option<&Arc<T>>) -> Self {
        Self {
            root: root.to_owned(),
            owner: owner.map(Arc::downgrade),
        }
    }

    pub(super) fn matches(&self, lab: Option<&Path>, current: Option<(&Path, &Arc<T>)>) -> bool {
        scene_dispatch::same_project(&self.root, lab, self.owner.as_ref(), current)
    }

    pub(super) fn can_paint_monitor(
        &self,
        link: Option<&Path>,
        lab: Option<&Path>,
        published: Option<(&Path, &Arc<T>)>,
        active: Option<&Arc<T>>,
    ) -> bool {
        link == Some(self.root.as_path())
            && self.matches(lab, published)
            && match (published, active) {
                (Some((_, owner)), Some(slot)) => Arc::ptr_eq(owner, slot),
                (None, None) => lab.is_some(),
                _ => false,
            }
    }
}

#[derive(Default, Clone)]
pub(super) struct HistoryToken(Arc<()>);

impl HistoryToken {
    pub(super) fn matches(&self, other: &HistoryToken) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

// A capture timestamp belongs to a specific attached view. Polling a new
// scene or Play state does not guarantee a frame from it has arrived yet.
#[derive(Default)]
pub(super) struct Boundary {
    scene: Option<String>,
    playing: Option<bool>,
    after: u64,
    pub(super) generation: u64,
}

impl Boundary {
    pub(super) fn reset(&mut self, at: u64) {
        self.after = self.after.max(at);
        self.generation += 1;
    }

    pub(super) fn observe(&mut self, scene: Option<&str>, playing: Option<bool>, at: u64) {
        if (self.scene.as_deref(), self.playing) != (scene, playing) {
            self.scene = scene.map(str::to_owned);
            self.playing = playing;
            self.reset(at);
        }
    }

    pub(super) fn accepts(&self, captured: u64) -> bool {
        captured > self.after
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_owner_survives_hidden_editor_and_reconnect_but_not_reopening_the_same_path() {
        let root = Path::new("Project A");
        let other = Path::new("Project B");
        let a = Arc::new(());
        let b = Arc::new(());
        let scope = JournalOwner::new(root, Some(&a));
        assert!(scope.matches(None, Some((root, &a))));
        assert!(!scope.matches(None, Some((other, &a))));
        assert!(!scope.matches(None, Some((root, &b))));
        assert!(!scope.matches(None, None));
        assert!(!scope.matches(Some(root), None));
        drop(a);
        assert!(!scope.matches(None, Some((root, &b))));
        let lab = JournalOwner::<()>::new(root, None);
        assert!(lab.matches(Some(root), None));
        assert!(!lab.matches(Some(other), None));
        assert!(!lab.matches(None, Some((root, &b))));
        assert!(!lab.matches(Some(root), Some((root, &b))));
    }

    #[test]
    fn monitor_waits_for_link_published_studio_and_active_slot_to_agree() {
        let root = Path::new("Pier");
        let other = Path::new("Cove");
        let a = Arc::new(());
        let b = Arc::new(());
        let old = JournalOwner::new(root, Some(&a));
        let same = Some((root, &a));
        let new = Some((root, &b));
        assert!(old.can_paint_monitor(Some(root), None, same, Some(&a)));
        assert!(!old.can_paint_monitor(Some(root), None, same, Some(&b)));
        assert!(!old.can_paint_monitor(Some(root), None, new, Some(&a)));
        assert!(!old.can_paint_monitor(Some(root), None, new, Some(&b)));
        assert!(!old.can_paint_monitor(Some(root), None, same, None));
        assert!(!old.can_paint_monitor(Some(root), None, None, None));
        assert!(!old.can_paint_monitor(None, None, same, Some(&a)));
        assert!(!old.can_paint_monitor(Some(other), None, same, Some(&a)));
        assert!(!old.can_paint_monitor(Some(root), Some(root), None, None));
        assert!(old.can_paint_monitor(Some(root), None, same, Some(&a)));
        let lab = JournalOwner::new(root, None);
        assert!(lab.can_paint_monitor(Some(root), Some(root), None, None));
        assert!(!lab.can_paint_monitor(Some(other), Some(root), None, None));
        assert!(!lab.can_paint_monitor(Some(root), Some(other), None, None));
        assert!(!lab.can_paint_monitor(Some(root), Some(root), same, Some(&a)));
        assert!(!lab.can_paint_monitor(Some(root), Some(root), None, Some(&a)));
    }

    #[test]
    fn stale_click_receipt_cannot_select_another_projects_first_event() {
        let a = HistoryToken::default();
        let painted = a.clone();
        assert!(a.matches(&painted));
        drop(a);
        assert!(!HistoryToken::default().matches(&painted));
    }

    #[test]
    fn old_packets_are_ineligible_after_reconnect_scene_and_play_boundaries() {
        let mut boundary = Boundary::default();
        boundary.reset(100);
        boundary.observe(Some("A"), Some(false), 120);
        assert!(!boundary.accepts(119));
        assert!(!boundary.accepts(120));
        assert!(boundary.accepts(121));
        let revision = boundary.generation;
        boundary.observe(Some("A"), Some(false), 150);
        assert_eq!(revision, boundary.generation);
        assert!(boundary.accepts(121));
        boundary.observe(Some("A"), Some(true), 160);
        assert!(!boundary.accepts(159));
        boundary.observe(Some("B"), Some(true), 170);
        boundary.observe(Some("A"), Some(true), 180);
        assert!(!boundary.accepts(175));
        boundary.reset(200);
        assert!(!boundary.accepts(200));
        assert!(boundary.accepts(201));
        boundary.observe(None, None, 190);
        assert!(!boundary.accepts(195));
    }
}
