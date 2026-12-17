//! Session-scoped evidence for the explicit Sync once action. A child exit,
//! a watch report, or a checkpoint number alone is never an acknowledgement.
#[cfg(debug_assertions)]
#[path = "manual_sync/check.rs"]
pub(super) mod check;
#[cfg(debug_assertions)]
#[path = "manual_sync/inspect_check.rs"]
mod inspect_check;
#[cfg(debug_assertions)]
#[path = "manual_sync/impact_check.rs"]
mod impact_check;
#[path = "manual_sync/checkpoint.rs"]
mod checkpoint;
#[path = "manual_sync/impact.rs"]
pub(super) mod impact;
use studio_core::gitops::inspection::{SyncBlock, SyncImpact};
#[path = "manual_sync/receipt.rs"]
mod receipt;
#[path = "manual_sync/inspector.rs"]
mod inspector;
#[path = "manual_sync/scenes.rs"]
mod scenes;
pub(super) use scenes::Gate;
type SceneCheck = Result<scenes::Evidence, scenes::Block>;
use super::*;
use std::{sync::Arc, time::Instant};

#[derive(Clone, Default)]
pub(super) struct Ledger {
    running: Option<Arc<()>>,
    version: Arc<()>,
    last: Option<(Outcome, Instant)>,
    reported_head: Option<u64>,
    receipt: Option<receipt::Receipt>,
    detail_open: bool,
    scenes: Option<SceneCheck>,
    local_issue: Option<SyncBlock>,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Outcome {
    NotStarted,
    Confirmed,
    Conflict,
    Restricted,
    Unconfirmed,
    SourceChanged,
}

impl Outcome {
    fn description(self) -> &'static str {
        match self {
            Self::NotStarted => "Adapter did not start. Recheck this folder and its binding.",
            Self::Confirmed => "Adapter confirmed the checkpoint. Device delivery is separate.",
            Self::Conflict => "Conflicting edits. Review both copies before syncing again.",
            Self::Restricted => "Only workflow status synced. Review file privacy before syncing.",
            Self::SourceChanged => "Sync unconfirmed. The workspace or checkpoint report changed. Verify the destination before syncing again.",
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
    pub(super) review: Option<Arc<SyncImpact>>,
}

impl Scope {
    pub(super) fn new(view: &Connection) -> Self {
        Self {
            version: view.manual.version.clone(),
            route: view.route.clone(),
            head: view.head.clone(),
            review: None,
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
    retired: bool,
    acknowledged: bool,
    conflict: bool,
    restricted: bool,
    incomplete: bool,
    checkpoint: Option<checkpoint::Checkpoint>,
    scenes: Option<SceneCheck>,
    local_issue: Option<SyncBlock>,
}

impl Attempt {
    pub(super) async fn check_scenes(&mut self, gate: Gate, root: &std::path::Path) -> bool {
        self.scenes = Some(gate.verify(root).await);
        self.scenes_fresh()
    }

    pub(super) fn scenes_fresh(&mut self) -> bool {
        self.scenes.as_mut().is_none_or(scenes::fresh)
    }

    pub(super) fn ready(&self, view: &Connection) -> bool {
        !self.retired && self.scope.matches(view) && self.owns(view)
    }

    // The adapter may update the checkpoint or conflict flag itself. Once it
    // starts, validate ownership and generation without freezing those values.
    // A missed owner check must remain fatal if the old Studio is reactivated.
    pub(super) fn current<T>(
        &mut self,
        view: &Connection,
        report: &workspace_status::Ticket,
        owner: &Arc<T>,
        active: Option<&Arc<T>>,
    ) -> bool {
        self.retired |= !(active.is_some_and(|s| Arc::ptr_eq(s, owner))
            && view.reports.current(report)
            && Arc::ptr_eq(&self.scope.version, &view.manual.version)
            && self.owns(view));
        !self.retired
    }

    fn owns(&self, view: &Connection) -> bool {
        view.manual
            .running
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, &self.ticket))
    }

    // False means the general connection handler must not consume this line.
    pub(super) fn observe(&mut self, line: &str) -> bool {
        if self
            .checkpoint
            .as_mut()
            .is_some_and(|report| !report.accept(&self.scope, line))
        {
            return false;
        }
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
        true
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
        if self.retired || !current || !same_scope {
            return None;
        }
        let result = if started
            && self
                .checkpoint
                .as_ref()
                .is_some_and(|report| !report.matches(&self.scope, view))
        {
            Outcome::SourceChanged
        } else {
            self.outcome(started, success)
        };
        if result == Outcome::Confirmed {
            if let Some(report) = self.checkpoint {
                report.publish(view);
            }
            view.note_sync("sync", "MAGS_SYNCED");
        }
        view.manual.receipt = Some(receipt::Receipt {
            before: receipt::number(&self.scope.head),
            started,
            succeeded: success,
            acknowledged: self.acknowledged,
        });
        view.manual.last = Some((result, Instant::now()));
        view.manual.scenes = self.scenes;
        view.manual.local_issue = self.local_issue;
        let description = view.manual.description(result);
        // Preserve any more specific typed reason from this adapter.
        if result == Outcome::Confirmed
            || result == Outcome::NotStarted
            || result == Outcome::SourceChanged
            || view.message.starts_with("Checking connection")
            || (!view.watch_open && view.message.starts_with("Checkpoint incomplete"))
        {
            view.message = description.into();
        }
        Some((
            if result == Outcome::Confirmed {
                Level::Info
            } else {
                Level::Warn
            },
            description,
        ))
    }
}

impl Connection {
    pub(super) fn reserve_sync(&mut self) -> Option<Attempt> {
        if self.manual.pending() || self.checkpoint.rejected.is_some() {
            return None;
        }
        let ticket = Arc::new(());
        self.manual.version = Arc::new(());
        // If the parent watch closes before this child exits, its ticket is
        // retired. Never let an earlier success reappear as this attempt.
        self.manual.last = None;
        self.manual.detail_open = false;
        self.manual.receipt = None;
        self.manual.reported_head = None;
        self.manual.scenes = None;
        self.manual.local_issue = None;
        self.manual.running = Some(ticket.clone());
        Some(Attempt {
            ticket,
            scope: Scope::new(self),
            retired: false,
            acknowledged: false,
            conflict: false,
            restricted: false,
            incomplete: false,
            checkpoint: None,
            scenes: None,
            local_issue: None,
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
    pub(super) fn leave_project(&mut self) {
        // Invalidate even a queued click that has not yet claimed the slot.
        // Keep completed evidence on the originating project.
        self.detail_open = false;
        self.version = Arc::new(());
    }
    pub(super) fn reset(&mut self) {
        // Rebinding retires evidence and queued work. Do not free a running
        // adapter's slot until its own result arrives.
        self.version = Arc::new(());
        self.last = None;
        self.detail_open = false;
        self.receipt = None;
        self.reported_head = None;
        self.scenes = None;
        self.local_issue = None;
    }

    fn description(&self, result: Outcome) -> &'static str {
        if let Some(issue) = self.local_issue { return impact::explanation(issue); }
        match self.scenes {
            Some(Err(issue)) => issue.message(),
            _ => result.description(),
        }
    }
    pub(super) fn line(&self) -> Option<gpui::Div> {
        self.presented_line().map(|(row, _, _)| row)
    }

    // The replay observes the text and color passed to the painted row.
    fn presented_line(&self) -> Option<(gpui::Div, SharedString, u32)> {
        let (label, color): (SharedString, u32) = if self.pending() {
            (
                "Manual sync pending · waiting for confirmation".into(),
                MUTED,
            )
        } else {
            let (result, at) = self.last?;
            (
                format!(
                    "Manual sync · {}s ago · {}",
                    at.elapsed().as_secs(),
                    self.description(result)
                )
                .into(),
                if result == Outcome::Confirmed {
                    OK
                } else {
                    WARN
                },
            )
        };
        Some((
            div()
                .text_xs()
                .text_color(rgb(color))
                .child(label.clone())
                .when_some(self.reported_head, |d, n| {
                    d.child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("Manual adapter report · Checkpoint {n}")),
                    )
                })
                .when_some(self.scenes.and_then(Result::ok), |d, evidence| {
                    d.child(div().text_color(rgb(MUTED)).child(evidence.label()))
                }),
            label,
            color,
        ))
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
    fn prior_owner_cannot_dispatch_or_publish_when_replaced_even_at_the_same_root() {
        for started in [false, true] {
            for replacement in [None, Some(Arc::new("Other")), Some(Arc::new("Pier"))] {
                let owner = Arc::new("Pier");
                let mut v = Connection::default();
                let mut sync = v.reserve_sync().unwrap();
                let report = v.reports.issue("sync");
                assert!(sync.current(&v, &report, &owner, Some(&owner)));
                if started {
                    sync.observe("MAGS_SYNCED");
                }
                assert!(!sync.current(&v, &report, &owner, replacement.as_ref()));
                assert!(!sync.ready(&v));
                assert!(!sync.current(&v, &report, &owner, Some(&owner)));
                assert!(v.reserve_sync().is_none());
                assert!(sync.finish(&mut v, true, started, true).is_none());
                assert!(!v.manual.pending() && v.manual.last.is_none());
                assert!(v.reserve_sync().is_some());
            }
        }
    }

    #[test]
    fn switching_away_and_back_retires_rendered_and_queued_work_without_closing_watch() {
        let mut v = Connection::default();
        let button = Scope::new(&v);
        v.manual.leave_project();
        assert!(!button.matches(&v));
        let owner = Arc::new(());
        let watch = v.reports.issue("watch");
        let mut sync = v.reserve_sync().unwrap();
        let report = v.reports.issue("sync");
        v.manual.leave_project();
        assert!(v.reports.current(&watch));
        assert!(!sync.ready(&v) && !sync.current(&v, &report, &owner, Some(&owner)));
        assert!(sync.finish(&mut v, true, true, true).is_none());
        assert!(v.manual.last.is_none());
    }

    #[test]
    fn checkpoint_progress_is_valid_only_on_the_original_report() {
        for superseded in [false, true] {
            let owner = Arc::new(());
            let mut v = Connection::default();
            let mut sync = v.reserve_sync().unwrap();
            let report = v.reports.issue("sync");
            assert!(sync.current(&v, &report, &owner, Some(&owner)));
            v.head = "Checkpoint 12".into();
            sync.observe("MAGS_SYNCED");
            if superseded {
                v.reports.issue("sync");
            }
            assert_eq!(sync.current(&v, &report, &owner, Some(&owner)), !superseded);
            assert_eq!(sync.finish(&mut v, true, true, true).is_some(), !superseded);
            assert_eq!(
                v.manual.last.map(|r| r.0),
                (!superseded).then_some(Outcome::Confirmed)
            );
        }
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
