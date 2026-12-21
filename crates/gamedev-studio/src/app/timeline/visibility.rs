//! Reopening a disclosure, returning to a row, or resetting a filter can
//! restore the same selection. Earlier handlers must stay expired.
use std::collections::HashSet;
use std::sync::{Arc, Weak};
use studio_core::timeline::EventKind;

pub(super) struct Visibility {
    pub(super) open: bool,
    pub(super) hidden: HashSet<EventKind>,
    pub(super) selected: Option<i64>,
    controls: Arc<()>,
}

impl Default for Visibility {
    fn default() -> Self {
        Self {
            open: false,
            hidden: HashSet::from([EventKind::Usage]),
            selected: None,
            controls: Arc::new(()),
        }
    }
}

impl Visibility {
    pub(super) fn ticket(&self) -> Weak<()> {
        Arc::downgrade(&self.controls)
    }

    pub(super) fn current(&self, ticket: &Weak<()>) -> bool {
        ticket.ptr_eq(&self.ticket())
    }

    pub(super) fn retire(&mut self) {
        self.controls = Arc::new(());
    }

    pub(super) fn disclose(&mut self, open: bool) {
        self.retire();
        self.open = open;
    }

    pub(super) fn select(&mut self, selection: Option<i64>) {
        if self.selected != selection {
            self.retire();
            self.selected = selection;
        }
    }

    pub(super) fn toggle(&mut self, kind: EventKind) {
        self.retire();
        if !self.hidden.remove(&kind) {
            self.hidden.insert(kind);
        }
    }

    pub(super) fn shows(&self, id: i64, kind: EventKind) -> bool {
        self.open && self.selected == Some(id) && !self.hidden.contains(&kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopen_keeps_the_bookmark_and_expires_the_old_event_actions() {
        let mut v = Visibility::default();
        let show = v.ticket();
        v.disclose(true);
        assert!(!v.current(&show));
        v.select(Some(81));
        let open = v.ticket();
        assert!(v.shows(81, EventKind::ToolCall));
        v.disclose(false);
        assert!(!v.shows(81, EventKind::ToolCall) && !v.current(&open));
        let hidden = v.ticket();
        v.disclose(true);
        assert!(v.shows(81, EventKind::ToolCall));
        assert!(!v.current(&open) && !v.current(&hidden));
        assert!(v.current(&v.ticket()));
    }

    #[test]
    fn hidden_or_reselected_event_cannot_reuse_an_old_handler() {
        let mut v = Visibility::default();
        v.disclose(true);
        v.select(Some(25));
        let original = v.ticket();
        assert!(!v.shows(25, EventKind::Usage));
        v.toggle(EventKind::ToolCall);
        assert!(!v.shows(25, EventKind::ToolCall));
        v.toggle(EventKind::ToolCall);
        assert!(v.shows(25, EventKind::ToolCall) && !v.current(&original));
        let restored = v.ticket();
        v.select(Some(26));
        assert!(!v.shows(25, EventKind::ToolCall));
        v.select(Some(25));
        assert!(!v.current(&restored));
        let stable = v.ticket();
        v.select(Some(25));
        assert!(v.current(&stable));
        v.retire();
        assert!(!v.current(&stable));
    }
}
