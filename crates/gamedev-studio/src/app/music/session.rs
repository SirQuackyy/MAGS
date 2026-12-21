//! A path alone cannot identify a reopened engine or an in-flight document edit.
use super::{MusicUi, StudioApp};
use gpui::Context;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;

pub(super) type Receipt = Weak<()>;

// An edit/import operates on one document revision. Even Edit -> Undo must
// retire optimistic results that were computed from a different snapshot.
#[derive(Default)]
pub(super) struct Revision(Arc<()>);

impl Revision {
    pub(super) fn receipt(&self) -> Receipt {
        Arc::downgrade(&self.0)
    }

    pub(super) fn accepts(&self, receipt: &Receipt) -> bool {
        receipt.ptr_eq(&self.receipt())
    }
}

#[derive(Default)]
pub(super) struct Pending(Option<Arc<()>>);

impl Pending {
    pub(super) fn start(&mut self) -> Receipt {
        let owner = Arc::new(());
        let receipt = Arc::downgrade(&owner);
        self.0 = Some(owner);
        receipt
    }

    pub(super) fn active(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn cancel(&mut self) {
        self.0 = None;
    }

    pub(super) fn finish(&mut self, receipt: &Receipt) -> bool {
        if self
            .0
            .as_ref()
            .is_some_and(|r| receipt.ptr_eq(&Arc::downgrade(r)))
        {
            self.cancel();
            true
        } else {
            false
        }
    }
}

fn same_owner<T>(owner: &Option<Weak<T>>, active: Option<&Arc<T>>) -> bool {
    match (owner, active) {
        (Some(loaded), Some(active)) => loaded.ptr_eq(&Arc::downgrade(active)),
        (None, None) => true, // disconnected GPUI fixtures
        _ => false,
    }
}

impl StudioApp {
    pub(super) fn music_sync_session(&mut self, cx: &mut Context<Self>) {
        let active = self.backend.studio();
        if same_owner(&self.music_ui.owner, active.as_ref()) {
            return;
        }
        self.music_stop();
        let ticking = self.music_ui.ticking;
        self.music_ui = MusicUi::new(cx);
        self.music_ui.ticking = ticking;
        self.music_ui.owner = active.as_ref().map(Arc::downgrade);
        cx.notify();
    }

    pub(super) fn music_session(&self) -> Option<Arc<Studio>> {
        let active = self.backend.studio()?;
        let ui = &self.music_ui;
        (same_owner(&ui.owner, Some(&active))
            && (ui.project.is_none() || ui.loaded_root.as_ref() == Some(&active.paths.root)))
        .then_some(active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_path_reopen_and_disconnect_retire_the_old_engine() {
        let first = Arc::new("Project");
        let owner = Some(Arc::downgrade(&first));
        assert!(same_owner(&owner, Some(&first)));
        assert!(!same_owner(&owner, None));
        let reopened = Arc::new("Project");
        assert!(!same_owner(&owner, Some(&reopened)));
        drop(first);
        assert!(owner.as_ref().unwrap().upgrade().is_none());
        assert!(!same_owner(&owner, Some(&reopened)));
    }

    #[test]
    fn edit_or_reopen_rejects_a_late_import_of_the_pre_edit_document() {
        let mut edit = Revision::default();
        let import = edit.receipt();
        assert!(edit.accepts(&import));
        edit = Revision::default();
        assert!(!edit.accepts(&import));
        let fresh = edit.receipt();
        assert!(edit.accepts(&fresh));
        assert!(!Revision::default().accepts(&fresh));
    }

    #[test]
    fn cancelled_play_and_old_job_cannot_retire_their_replacements() {
        let mut pending = Pending::default();
        let first = pending.start();
        pending.cancel();
        assert_eq!(first.strong_count(), 0);
        let second = pending.start();
        assert!(!pending.finish(&first));
        assert!(pending.active());
        assert!(pending.finish(&second));
        assert!(!pending.finish(&second));
    }
}
