//! Session-scoped evidence for the explicit Sync once action. A child exit,
//! a watch report, or a checkpoint number alone is never an acknowledgement.
#[cfg(debug_assertions)]
#[path = "manual_sync/check.rs"]
pub(super) mod check;
use super::*;
use std::{sync::Arc, time::Instant};

#[derive(Clone, Default)]
pub(super) struct Ledger {
    running: Option<Arc<()>>,
    version: Arc<()>,
    last: Option<(Outcome, Instant)>,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Outcome {
    NotStarted,
    Confirmed,
    Conflict,
    Restricted,
    Unconfirmed,
}

impl Outcome {
    fn description(self) -> &'static str {
        match self {
            Self::NotStarted => "Adapter did not start. Recheck this folder and its binding.",
            Self::Confirmed => "Adapter confirmed the checkpoint. Device delivery is separate.",
            Self::Conflict => "Conflicting edits. Review both copies before syncing again.",
            Self::Restricted => "Only workflow status synced. Review file privacy before syncing.",
            Self::Unconfirmed => "File sync unconfirmed. Check the checkpoint before another sync.",
        }
    }
}

#[derive(Clone)]
pub(super) struct Scope {
    version: Arc<()>,
    route: String,
    head: String,
    flags: [bool; 4],
}

impl Scope {
    pub(super) fn new(view: &Connection) -> Self {
        Self {
            version: view.manual.version.clone(),
            route: view.route.clone(),
            head: view.head.clone(),
            flags: [
                view.connected,
                view.watch_open,
                view.disconnected,
                view.conflicting,
            ],
        }
    }
    pub(super) fn matches(&self, view: &Connection) -> bool {
        Arc::ptr_eq(&self.version, &view.manual.version)
            && self.route == view.route
            && self.head == view.head
            && self.flags
                == [
                    view.connected,
                    view.watch_open,
                    view.disconnected,
                    view.conflicting,
                ]
    }
}

pub(super) struct Attempt {
    ticket: Arc<()>,
    scope: Scope,
    acknowledged: bool,
    conflict: bool,
    restricted: bool,
    incomplete: bool,
}

impl Attempt {
    pub(super) fn ready(&self, view: &Connection) -> bool {
        self.scope.matches(view) && self.owns(view)
    }

    fn owns(&self, view: &Connection) -> bool {
        view.manual
            .running
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, &self.ticket))
    }

    pub(super) fn observe(&mut self, line: &str) {
        match line {
            "MAGS_SYNCED" => self.acknowledged = true,
            "MAGS_CONFLICT" => self.conflict = true,
            "MAGS_SYNC_RESTRICTED" => self.restricted = true,
            "MAGS_RETRY"
            | "MAGS_SYNC_LIMIT"
            | "MAGS_SIGNIN_FAILED"
            | "MAGS_STORAGE_UNAVAILABLE"
            | "MAGS_UNPAIRED"
            | "MAGS_MISMATCH"
            | "MAGS_ACTIVE"
            | "MAGS_INVALID_PAIR"
            | "MAGS_LOCKED"
            | "MAGS_FIRST_PAIR"
            | "MAGS_NO_REMOTE" => self.incomplete = true,
            _ => {}
        }
    }

    fn outcome(&self, started: bool, success: bool) -> Outcome {
        if !started {
            Outcome::NotStarted
        } else if self.conflict {
            Outcome::Conflict
        } else if self.restricted {
            Outcome::Restricted
        } else if self.acknowledged && !self.incomplete && success {
            Outcome::Confirmed
        } else {
            Outcome::Unconfirmed
        }
    }

    pub(super) fn finish(
        self,
        view: &mut Connection,
        current: bool,
        started: bool,
        success: bool,
    ) -> Option<(Level, &'static str)> {
        if !self.owns(view) {
            return None;
        }
        view.manual.running = None;
        let same_scope = Arc::ptr_eq(&self.scope.version, &view.manual.version);
        view.manual.version = Arc::new(());
        if !current || !same_scope {
            return None;
        }
        let result = self.outcome(started, success);
        if result == Outcome::Confirmed {
            view.note_sync("sync", "MAGS_SYNCED");
        }
        view.manual.last = Some((result, Instant::now()));
        // Preserve any more specific typed reason from this adapter.
        if result == Outcome::Confirmed
            || result == Outcome::NotStarted
            || view.message.starts_with("Checking connection")
            || (!view.watch_open && view.message.starts_with("Checkpoint incomplete"))
        {
            view.message = result.description().into();
        }
        Some((
            if result == Outcome::Confirmed {
                Level::Info
            } else {
                Level::Warn
            },
            result.description(),
        ))
    }
}

impl Connection {
    pub(super) fn reserve_sync(&mut self) -> Option<Attempt> {
        if self.manual.pending() {
            return None;
        }
        let ticket = Arc::new(());
        self.manual.version = Arc::new(());
        // If the parent watch closes before this child exits, its ticket is
        // retired. Never let an earlier success reappear as this attempt.
        self.manual.last = None;
        self.manual.running = Some(ticket.clone());
        Some(Attempt {
            ticket,
            scope: Scope::new(self),
            acknowledged: false,
            conflict: false,
            restricted: false,
            incomplete: false,
        })
    }
}

impl Ledger {
    pub(super) fn control(
        &self,
        blocked: bool,
        enabled: impl FnOnce() -> gpui::Stateful<gpui::Div>,
    ) -> gpui::Stateful<gpui::Div> {
        if self.pending() || blocked {
            div()
                .id("sync-once-disabled")
                .text_sm()
                .text_color(rgb(MUTED))
                .child(if self.pending() {
                    "Syncing…"
                } else {
                    "Sync once paused"
                })
        } else {
            enabled()
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.running.is_some()
    }
    pub(super) fn reset(&mut self) {
        // Rebinding retires evidence and queued work. Do not free a running
        // adapter's slot until its own result arrives.
        self.version = Arc::new(());
        self.last = None;
    }
    pub(super) fn line(&self) -> Option<gpui::Div> {
        if self.pending() {
            return Some(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Manual sync pending · waiting for the adapter"),
            );
        }
        let (result, at) = self.last?;
        Some(
            div()
                .text_xs()
                .text_color(rgb(if result == Outcome::Confirmed {
                    OK
                } else {
                    WARN
                }))
                .child(format!(
                    "Manual sync · {}s ago · {}",
                    at.elapsed().as_secs(),
                    result.description()
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_click_and_reused_button_cannot_supersede_in_flight_sync() {
        let mut v = Connection::default();
        let button = Scope::new(&v);
        assert!(button.matches(&v));
        let first = v.reserve_sync().unwrap();
        assert!(!button.matches(&v));
        assert!(v.reserve_sync().is_none());
        assert!(first.ready(&v));
        let _ = first.finish(&mut v, true, false, false);
        assert!(!button.matches(&v));
        assert_eq!(v.manual.last.unwrap().0, Outcome::NotStarted);
        assert!(v.reserve_sync().is_some());
    }

    #[test]
    fn rebind_retires_receipt_but_reserves_old_process_until_exit() {
        let mut v = Connection::default();
        let mut first = v.reserve_sync().unwrap();
        first.observe("MAGS_SYNCED");
        v.reset_reports();
        assert!(v.reserve_sync().is_none());
        assert!(!first.ready(&v));
        let _ = first.finish(&mut v, true, true, true);
        assert!(v.manual.last.is_none());
        let old = v.reserve_sync().unwrap();
        let _ = old.finish(&mut v, false, true, true);
        assert!(v.manual.last.is_none() && !v.manual.pending());
    }

    #[test]
    fn interrupted_watch_cannot_expose_the_previous_receipt_as_the_latest_attempt() {
        let mut v = Connection::default();
        let mut old = v.reserve_sync().unwrap();
        old.observe("MAGS_SYNCED");
        let _ = old.finish(&mut v, true, true, true);
        assert_eq!(v.manual.last.unwrap().0, Outcome::Confirmed);
        let next = v.reserve_sync().unwrap();
        // A stopped watch retires its report generation without changing
        // either the local project path or the Studio handle.
        v.reports = Default::default();
        assert!(next.finish(&mut v, false, true, true).is_none());
        assert!(v.manual.last.is_none() && !v.manual.pending());
    }

    #[test]
    fn route_head_watch_and_conflict_changes_invalidate_queued_delivery() {
        for i in 0..6 {
            let mut v = Connection::default();
            let sync = v.reserve_sync().unwrap();
            match i {
                0 => v.route = "Local first · Another".into(),
                1 => v.head = "Checkpoint 3".into(),
                2 => v.connected = true,
                3 => v.watch_open = true,
                4 => v.disconnected = true,
                _ => v.conflicting = true,
            }
            assert!(!sync.ready(&v));
        }
    }

    #[test]
    fn process_exit_other_reports_and_partial_sync_are_not_confirmation() {
        for (lines, exit, expected) in [
            ("", true, Outcome::Unconfirmed),
            (
                "MAGS_HEAD 12\nMAGS_PHONE_OK\nMAGS_VERIFIED\nMAGS_CONNECTED",
                true,
                Outcome::Unconfirmed,
            ),
            ("MAGS_SYNCED extra", true, Outcome::Unconfirmed),
            ("MAGS_SYNCED", false, Outcome::Unconfirmed),
            ("MAGS_SYNCED\nMAGS_CONFLICT", true, Outcome::Conflict),
            (
                "MAGS_SYNC_RESTRICTED\nMAGS_SYNCED",
                true,
                Outcome::Restricted,
            ),
            ("MAGS_RETRY\nMAGS_SYNCED", true, Outcome::Unconfirmed),
            ("MAGS_SYNCED\nMAGS_SYNC_LIMIT", true, Outcome::Unconfirmed),
            ("MAGS_SYNCED", true, Outcome::Confirmed),
        ] {
            let mut v = Connection::default();
            v.watch_open = true;
            v.conflicting = true;
            let mut sync = v.reserve_sync().unwrap();
            for line in lines.lines() {
                sync.observe(line);
            }
            let _ = sync.finish(&mut v, true, true, exit);
            assert_eq!(v.manual.last.unwrap().0, expected, "{lines}");
            assert!(v.conflicting);
            v.note_sync("watch", "MAGS_SYNCED");
            assert_eq!(v.manual.last.unwrap().0, expected);
            assert!(!v.conflicting);
        }
    }
}
