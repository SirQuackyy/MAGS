//! Worktree paths locate drafts. A live engine instance owns a submission.
//! A reopen at the same path must still retire the previous UI.
use std::sync::{Arc, Weak};

pub(in crate::app) struct Owner<T>(Option<Weak<T>>);

impl<T> Default for Owner<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Owner<T> {
    pub(in crate::app) fn owns(&self, active: Option<&Arc<T>>) -> bool {
        match (&self.0, active) {
            (None, None) => true,
            (Some(known), Some(now)) => known.ptr_eq(&Arc::downgrade(now)),
            _ => false,
        }
    }

    pub(in crate::app) fn bind(&mut self, active: Option<&Arc<T>>) {
        self.0 = active.map(Arc::downgrade);
    }
}

/// Captures the project and selection epoch seen by a project-writing control.
#[derive(Clone)]
pub(in crate::app) struct ProjectAction {
    studio: Weak<studio_core::engine::Studio>,
    generation: u64,
}

impl ProjectAction {
    pub(in crate::app) fn capture(
        app: &crate::app::StudioApp,
        studio: &Arc<studio_core::engine::Studio>,
    ) -> Self {
        Self {
            studio: Arc::downgrade(studio),
            generation: app.backend.project_generation(),
        }
    }

    pub(in crate::app) fn resolve(
        &self,
        app: &crate::app::StudioApp,
    ) -> Option<Arc<studio_core::engine::Studio>> {
        let active = app.backend.studio()?;
        (self.owns(&active) && self.generation == app.backend.project_generation())
            .then_some(active)
    }

    pub(in crate::app) fn owns(&self, studio: &Arc<studio_core::engine::Studio>) -> bool {
        self.studio.ptr_eq(&Arc::downgrade(studio))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_path_is_not_the_same_engine_and_a_closed_session_owns_nothing() {
        let mut field = Owner::default();
        let first = Arc::new("North Pier");
        let reopened = Arc::new("North Pier");
        assert!(!field.owns(Some(&first)));
        field.bind(Some(&first));
        assert!(field.owns(Some(&Arc::clone(&first))));
        assert!(!field.owns(Some(&reopened)));
        assert!(!field.owns(None));
        drop(first);
        assert!(!field.owns(Some(&reopened)));
        field.bind(Some(&reopened));
        assert!(field.owns(Some(&reopened)));
        field.bind(None);
        assert!(field.owns(None));
        assert!(!field.owns(Some(&reopened)));
    }

    #[test]
    fn active_switch_before_and_after_click_do_not_retarget_a_submission() {
        let (a, b) = (Arc::new("Pier"), Arc::new("Island"));
        let mut owner = Owner::default();
        owner.bind(Some(&a));
        let click =
            |target: &Arc<&'static str>| owner.owns(Some(target)).then(|| Arc::clone(target));
        assert!(click(&b).is_none());
        let accepted = click(&a).unwrap();
        owner.bind(Some(&b));
        assert!(!owner.owns(Some(&accepted)));
        assert!(Arc::ptr_eq(&a, &accepted));
    }
}
