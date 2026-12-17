//! A manual adapter child has its own report stream, even when a watch
//! owns the visible route. Keep provisional facts private until the child's
//! source, acknowledgement, exit and project ticket all agree.
use super::*;
use crate::app::cloud_records::CloudFlow;

#[derive(Default)]
pub(super) struct Checkpoint {
    route: Option<(String, Instant)>,
    head: Option<(u64, Instant)>,
    flows: Option<anyhow::Result<Vec<CloudFlow>>>,
    invalid: bool,
}

impl Checkpoint {
    pub(super) fn accept(&mut self, scope: &Scope, line: &str) -> bool {
        if self.invalid {
            return false;
        }
        match line.split_ascii_whitespace().next() {
            Some("MAGS_ROUTE") => {
                let Some((_, route)) = (line.len() <= 128).then(|| session_message(line)).flatten()
                else {
                    self.invalid = true;
                    return false;
                };
                self.invalid = (!scope.route.is_empty() && scope.route != route)
                    || self
                        .route
                        .as_ref()
                        .is_some_and(|(prior, _)| prior != &route);
                if !self.invalid {
                    self.route = Some((route, Instant::now()));
                }
                // Never let a provisional child rebind the live connection.
                return false;
            }
            Some("MAGS_HEAD") => {
                let Some(number) = line
                    .strip_prefix("MAGS_HEAD ")
                    .filter(|s| s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.parse::<u64>().ok())
                else {
                    self.invalid = true;
                    return false;
                };
                let original = scope
                    .head
                    .strip_prefix("Checkpoint ")
                    .and_then(|n| n.parse::<u64>().ok());
                self.invalid = original.is_some_and(|n| number < n)
                    || self.head.is_some_and(|(prior, _)| number < prior);
                if !self.invalid {
                    self.head = Some((number, Instant::now()));
                    self.flows = None;
                }
            }
            Some("MAGS_SYNCED" | "MAGS_CONFLICT" | "MAGS_SYNC_RESTRICTED")
                if !matches!(
                    line,
                    "MAGS_SYNCED" | "MAGS_CONFLICT" | "MAGS_SYNC_RESTRICTED"
                ) =>
            {
                self.invalid = true
            }
            _ => {}
        }
        !self.invalid
    }

    pub(super) fn matches(&self, scope: &Scope, view: &Connection) -> bool {
        // An initially unknown route may be established by this attempt, or
        // independently by a matching watch. A different watch never inherits it.
        !self.invalid
            && if scope.route.is_empty() && !view.route.is_empty() {
                self.route
                    .as_ref()
                    .is_some_and(|(route, _)| route == &view.route)
            } else {
                scope.route == view.route
            }
    }

    pub(super) fn publish(self, view: &mut Connection) {
        view.manual.reported_head = self.head.map(|(n, _)| n);
        if view.watch_open {
            return;
        }
        if let Some((route, at)) = self.route {
            view.route = route;
            view.route_at = Some(at);
        }
        if let Some((n, at)) = self.head {
            let head = format!("Checkpoint {n}");
            if view.head != head {
                view.job_session = Some(Arc::new(()));
            }
            view.head = head;
            view.checkpoint_at = Some(at);
            view.sync_limited = false;
            if let Some(reports) = self.flows {
                view.flow_error = reports.is_err();
                view.cloud_flows = reports.unwrap_or_default();
            }
        }
    }
}

impl Attempt {
    pub(in crate::app::settings) fn guard_checkpoint(&mut self) {
        self.checkpoint = Some(Checkpoint::default());
    }

    pub(in crate::app::settings) fn hold_checkpoint_flows(
        &mut self,
        reports: &mut Option<anyhow::Result<Vec<CloudFlow>>>,
    ) -> bool {
        let Some(check) = &mut self.checkpoint else {
            return false;
        };
        check.flows = reports.take();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(watch: bool) -> (Connection, Attempt) {
        let mut view = Connection {
            route: "Local first · harbor".into(),
            head: "Checkpoint 7".into(),
            watch_open: watch,
            conflicting: watch,
            flow_error: true,
            ..Default::default()
        };
        let mut child = view.reserve_sync().unwrap();
        child.guard_checkpoint();
        (view, child)
    }

    #[test]
    fn mismatched_source_or_invalid_checkpoint_taints_the_whole_attempt() {
        for watch in [false, true] {
            for lines in [
                "MAGS_SYNCED\nMAGS_ROUTE cloud harbor",
                "MAGS_ROUTE local elsewhere\nMAGS_SYNCED\nMAGS_ROUTE local harbor",
                "MAGS_ROUTE local harbor\nMAGS_ROUTE local other\nMAGS_SYNCED",
                "MAGS_ROUTE local bad/name\nMAGS_SYNCED",
                "MAGS_HEAD 6\nMAGS_SYNCED",
                "MAGS_HEAD 9\nMAGS_SYNCED\nMAGS_HEAD 8",
                "MAGS_HEAD 8 private\nMAGS_SYNCED",
                "MAGS_HEAD 18446744073709551616\nMAGS_SYNCED",
                "MAGS_HEAD +42\nMAGS_SYNCED",
                "MAGS_SYNCED extra\nMAGS_SYNCED",
                "MAGS_SYNCED\nMAGS_CONFLICT extra",
            ] {
                let (mut view, mut child) = fixture(watch);
                for line in lines.lines() {
                    child.observe(line);
                }
                let (_, message) = child.finish(&mut view, true, true, true).unwrap();
                assert_eq!(
                    view.manual.last.unwrap().0,
                    Outcome::SourceChanged,
                    "{lines}"
                );
                assert!(!view.manual.pending() && view.manual.reported_head.is_none());
                assert_eq!(message, Outcome::SourceChanged.description());
                assert_eq!(view.head, "Checkpoint 7");
                assert_eq!(view.route, "Local first · harbor");
                assert_eq!(view.conflicting, watch);
                assert!(view.checkpoint_at.is_none() && view.route_at.is_none());
            }
        }
    }

    #[test]
    fn only_clean_acknowledgement_publishes_the_latest_staged_facts() {
        for (ending, exit, expected) in [
            ("", true, Outcome::Unconfirmed),
            ("MAGS_SYNCED", false, Outcome::Unconfirmed),
            ("MAGS_SYNCED\nMAGS_RETRY", true, Outcome::Unconfirmed),
            ("MAGS_SYNCED\nMAGS_CONFLICT", true, Outcome::Conflict),
            (
                "MAGS_SYNC_RESTRICTED\nMAGS_SYNCED",
                true,
                Outcome::Restricted,
            ),
            ("MAGS_SYNCED", true, Outcome::Confirmed),
        ] {
            let (mut view, mut child) = fixture(false);
            assert!(!child.observe("MAGS_ROUTE local harbor"));
            assert!(child.observe("MAGS_HEAD 7"));
            assert!(child.observe("MAGS_HEAD 8"));
            let mut flows = Some(Ok(vec![]));
            assert!(child.hold_checkpoint_flows(&mut flows) && flows.is_none());
            for line in ending.lines() {
                child.observe(line);
            }
            assert!(view.flow_error && view.checkpoint_at.is_none());
            assert_eq!(view.head, "Checkpoint 7");
            child.finish(&mut view, true, true, exit).unwrap();
            let confirmed = expected == Outcome::Confirmed;
            assert_eq!(view.manual.last.unwrap().0, expected);
            assert_eq!(view.manual.reported_head, confirmed.then_some(8));
            assert_eq!(
                view.head,
                if confirmed {
                    "Checkpoint 8"
                } else {
                    "Checkpoint 7"
                }
            );
            assert_eq!(view.route_at.is_some(), confirmed);
            assert_eq!(view.checkpoint_at.is_some(), confirmed);
            assert_eq!(view.job_session.is_some(), confirmed);
            assert_ne!(view.flow_error, confirmed);
            assert!(view.reserve_sync().is_some());
            assert!(view.manual.reported_head.is_none());
        }
    }

    #[test]
    fn watch_progress_and_conflict_do_not_belong_to_the_manual_attempt() {
        let (mut view, mut child) = fixture(true);
        assert!(!child.observe("MAGS_ROUTE local harbor"));
        assert!(child.observe("MAGS_HEAD 8"));
        view.head = "Checkpoint 11".into();
        assert!(child.observe("MAGS_SYNCED"));
        child.finish(&mut view, true, true, true).unwrap();
        assert_eq!(view.manual.last.unwrap().0, Outcome::Confirmed);
        assert_eq!(view.manual.reported_head, Some(8));
        assert_eq!(view.head, "Checkpoint 11");
        assert!(view.conflicting && view.flow_error);
        assert!(view.checkpoint_at.is_none() && view.route_at.is_none());
        assert!(view.job_session.is_none());
    }

    #[test]
    fn initially_unknown_workspace_needs_consistent_evidence_if_a_watch_binds() {
        for (route, expected) in [
            ("MAGS_ROUTE local harbor", Outcome::Confirmed),
            ("MAGS_ROUTE local other", Outcome::SourceChanged),
            ("", Outcome::SourceChanged),
        ] {
            let mut view = Connection {
                watch_open: true,
                ..Default::default()
            };
            let mut child = view.reserve_sync().unwrap();
            child.guard_checkpoint();
            child.observe(route);
            child.observe("MAGS_SYNCED");
            view.route = "Local first · harbor".into();
            child.finish(&mut view, true, true, true).unwrap();
            assert_eq!(view.manual.last.unwrap().0, expected);
            assert_eq!(view.route, "Local first · harbor");
        }
    }

    #[test]
    fn retired_owner_cannot_publish_buffered_progress_and_legacy_remains_passthrough() {
        let (mut view, mut child) = fixture(false);
        child.observe("MAGS_HEAD 8");
        child.observe("MAGS_SYNCED");
        view.manual.leave_project();
        assert!(child.finish(&mut view, true, true, true).is_none());
        assert_eq!(view.head, "Checkpoint 7");
        assert!(view.manual.last.is_none() && view.manual.reported_head.is_none());
        let mut legacy = view.reserve_sync().unwrap();
        assert!(legacy.observe("MAGS_ROUTE local elsewhere"));
        let mut flows = Some(Ok(vec![]));
        assert!(!legacy.hold_checkpoint_flows(&mut flows) && flows.is_some());
    }
}
