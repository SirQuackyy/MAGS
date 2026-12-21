//! An adapter head is an observation, not a receipt for an archive, device
//! delivery or job. Revisions are monotonic only within the same binding.
use super::*;
use std::{sync::Arc, time::Instant};

pub(super) fn parse(value: &str) -> Option<u64> {
    if value.len() > 20 || !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

#[derive(Clone, Copy, Default)]
pub(super) struct Evidence {
    floor: Option<u64>,
    automatic: bool,
    pub(super) rejected: Option<u64>,
}

impl Connection {
    pub(super) fn observe_checkpoint(
        &mut self,
        revision: u64,
        at: Instant,
        automatic: bool,
    ) -> bool {
        let old = self
            .checkpoint
            .floor
            .or_else(|| self.head.strip_prefix("Checkpoint ")?.parse::<u64>().ok());
        if old.is_some_and(|floor| revision < floor) {
            self.checkpoint.floor = old;
            self.checkpoint.rejected = Some(revision);
            // Invalidate open reviews, but never retire a running job claim or
            // clear the single-flight slot of an outstanding manual sync.
            self.job_session = Some(Arc::new(()));
            self.manual.reset();
            self.flow_error = true;
            self.cloud_flows.clear();
            return false;
        }
        if self.checkpoint.rejected.is_some() || old != Some(revision) {
            self.job_session = Some(Arc::new(()));
        }
        self.checkpoint = Evidence {
            floor: Some(revision),
            automatic,
            rejected: None,
        };
        self.head = format!("Checkpoint {revision}");
        self.checkpoint_at = Some(at);
        self.sync_limited = false;
        true
    }

    /// Opening a watch does not make a previously displayed manual checkpoint
    /// a watch report. Only compare explicitly observed automatic revisions.
    pub(super) fn last_watch_checkpoint(&self) -> Option<u64> {
        if self.checkpoint.automatic && self.checkpoint.rejected.is_none() && self.checkpoint_at.is_some() {
            self.checkpoint.floor
        } else {
            None
        }
    }

    pub(super) fn checkpoint_line(&self, live: bool) -> (String, u32) {
        let Some(revision) = self.checkpoint.floor else {
            return ("Adapter checkpoint   ·   Unknown".into(), MUTED);
        };
        let Some(at) = self.checkpoint_at else {
            return ("Adapter checkpoint   ·   Unknown".into(), MUTED);
        };
        let age = at.elapsed().as_secs();
        if let Some(older) = self.checkpoint.rejected {
            return (format!("Checkpoint {older} ignored   ·   Last report {revision} from {age}s ago. Reconnect to check the workspace."), WARN);
        }
        let source = match (self.checkpoint.automatic, live) {
            (true, true) => "Connected adapter",
            (true, false) => "Previous adapter session",
            (false, _) => "Manual sync",
        };
        (
            format!("Checkpoint {revision}   ·   {source}   ·   Reported {age}s ago"),
            MUTED,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn identical_wire_rules_for_manual_and_automatic_reports() {
        for value in [
            "+4",
            "9 ",
            " 9",
            "-0",
            "",
            "1.5",
            "18446744073709551616",
            "000000000000000000001",
        ] {
            assert!(session_message(&format!("MAGS_HEAD {value}")).is_none());
        }
        assert_eq!(
            session_message("MAGS_HEAD 18446744073709551615").unwrap().1,
            "Checkpoint 18446744073709551615"
        );
        assert_eq!(session_message("MAGS_HEAD 0002").unwrap().1, "Checkpoint 2");
    }

    #[test]
    fn watch_rejects_regression_without_refreshing_or_rebinding_prior_facts() {
        let mut v = Connection::default();
        let first = Instant::now() - Duration::from_secs(90);
        assert!(v.observe_checkpoint(15, first, true));
        let session = v.job_session.clone().unwrap();
        v.jobs = "Independent jobs".into();
        v.phone = "Independent phone".into();
        assert!(!v.observe_checkpoint(12, Instant::now(), true));
        assert_eq!(v.checkpoint_at, Some(first));
        assert_eq!(v.head, "Checkpoint 15");
        assert!(v.checkpoint_line(true).0.contains("12 ignored"));
        assert_ne!(v.status(true).1, OK);
        assert!(v.flow_error && v.reserve_sync().is_none());
        assert_eq!(v.jobs, "Independent jobs");
        assert_eq!(v.phone, "Independent phone");
        assert!(!Arc::ptr_eq(&session, v.job_session.as_ref().unwrap()));
        let blocked = v.job_session.clone().unwrap();
        assert!(!v.observe_checkpoint(14, Instant::now(), true));
        assert!(v.observe_checkpoint(15, Instant::now(), true));
        assert!(!Arc::ptr_eq(&blocked, v.job_session.as_ref().unwrap()));
        assert!(v.checkpoint.rejected.is_none());
        assert!(v.reserve_sync().is_some());
    }

    #[test]
    fn in_flight_manual_attempt_cannot_cross_a_regression_and_recovery() {
        let mut v = Connection::default();
        assert!(v.observe_checkpoint(7, Instant::now(), false));
        let attempt = v.reserve_sync().unwrap();
        assert!(attempt.ready(&v));
        assert!(!v.observe_checkpoint(6, Instant::now(), true));
        assert!(v.manual.pending());
        assert!(v.observe_checkpoint(7, Instant::now(), true));
        assert!(v.manual.pending() && v.reserve_sync().is_none());
        assert!(!attempt.ready(&v));
    }

    #[test]
    fn equal_reports_keep_the_job_ticket_but_rebinding_resets_the_floor() {
        let mut v = Connection::default();
        assert!(v.observe_checkpoint(8, Instant::now(), false));
        assert!(v.checkpoint_line(false).0.contains("Manual sync"));
        let epoch = v.job_session.clone().unwrap();
        assert!(v.observe_checkpoint(8, Instant::now(), true));
        assert!(Arc::ptr_eq(&epoch, v.job_session.as_ref().unwrap()));
        assert!(v.checkpoint_line(true).0.contains("Connected adapter"));
        assert!(v
            .checkpoint_line(false)
            .0
            .contains("Previous adapter session"));
        assert!(!v.observe_checkpoint(0, Instant::now(), true));
        v.reset_reports();
        assert!(v.checkpoint_line(false).0.contains("Unknown"));
        assert!(v.observe_checkpoint(0, Instant::now(), true));
        assert_eq!(v.head, "Checkpoint 0");
    }
}
