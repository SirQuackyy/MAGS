//! Display state for one verified adapter invocation. It cannot grant execution
//! rights. Only the account probe may reopen the scheduler's session gate.
use std::time::{Duration, SystemTime};

// Normal refresh is 12 s. A desktop pulse stops being authoritative at 60 s.
const MAX_ACTIVITY_AGE: Duration = Duration::from_secs(60);

#[derive(Default, Clone, Copy, PartialEq)]
enum Checkpoint {
    #[default]
    Waiting,
    Current,
    Retrying,
    Limited,
    Conflict,
    Restricted,
}

#[derive(Default, Clone, Copy)]
enum Activity {
    #[default]
    Waiting,
    Current(SystemTime),
    Preview(SystemTime),
    Delayed,
    Limited,
}

#[derive(Default, Clone)]
pub(super) struct SyncHealth {
    started: bool,
    checkpoint: Checkpoint,
    activity: Activity,
    linked_paused: bool,
}

impl SyncHealth {
    // The initial HEAD can arrive before CONNECTED. Neither of those
    // acknowledges the workflow snapshot. Only the fast publisher does.
    pub(super) fn observe(&mut self, line: &str, now: SystemTime) {
        match line {
            "MAGS_CONNECTED" => self.started = true,
            "MAGS_RETRY" if self.checkpoint != Checkpoint::Conflict => {
                self.checkpoint = Checkpoint::Retrying;
                self.activity = Activity::Waiting;
            }
            "MAGS_SYNC_LIMIT" => self.checkpoint = Checkpoint::Limited,
            "MAGS_CONFLICT" => {
                self.checkpoint = Checkpoint::Conflict;
                self.activity = Activity::Waiting;
            }
            "MAGS_SYNC_RESTRICTED" => self.checkpoint = Checkpoint::Restricted,
            "MAGS_ACTIVITY_LIMIT" => self.activity = Activity::Limited,
            "MAGS_ACTIVITY_DELAYED" => self.activity = Activity::Delayed,
            "MAGS_ACTIVITY_CURRENT" => self.activity = Activity::Current(now),
            "MAGS_ACTIVITY_PREVIEW" => self.activity = Activity::Preview(now),
            "MAGS_LINKED_PAUSED" => self.linked_paused = true,
            "MAGS_LINKED_CURRENT" => self.linked_paused = false,
            _ if line
                .strip_prefix("MAGS_HEAD ")
                .is_some_and(|n| n.parse::<u64>().is_ok()) =>
            {
                self.checkpoint = Checkpoint::Current;
            }
            _ => {}
        }
    }

    // The fast publisher repeats successes as a heartbeat. Refresh the
    // freshness window on every success but announce only the transition.
    pub(super) fn refresh(&mut self, line: &str, now: SystemTime) -> bool {
        let repeated = match (line, self.activity) {
            ("MAGS_ACTIVITY_CURRENT", Activity::Current(stamp))
            | ("MAGS_ACTIVITY_PREVIEW", Activity::Preview(stamp)) => fresh(stamp, now),
            _ => false,
        };
        self.observe(line, now);
        !repeated
    }

    pub(super) fn label(&self, now: SystemTime) -> &'static str {
        match self.checkpoint {
            Checkpoint::Conflict => return "Sync conflict",
            Checkpoint::Restricted => return "File review needed",
            Checkpoint::Limited => return "Sync rate limited",
            Checkpoint::Retrying => return "Sync retrying…",
            _ => {}
        }
        if self.linked_paused {
            return "Linked sync paused";
        }
        match self.activity {
            Activity::Limited => "Activity rate limited",
            Activity::Delayed => "Activity delayed",
            _ if !self.started || self.checkpoint == Checkpoint::Waiting => "Connecting…",
            Activity::Waiting => "Waiting for activity",
            Activity::Current(then) if fresh(then, now) => "Activity synced",
            Activity::Preview(then) if fresh(then, now) => "Activity preview",
            Activity::Current(_) | Activity::Preview(_) => "Activity delayed",
        }
    }
}

fn fresh(stamp: SystemTime, now: SystemTime) -> bool {
    now.duration_since(stamp).is_ok_and(|age| age < MAX_ACTIVITY_AGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn healthy(now: SystemTime) -> SyncHealth {
        let mut h = SyncHealth::default();
        for line in ["MAGS_HEAD 7", "MAGS_CONNECTED", "MAGS_ACTIVITY_CURRENT"] {
            h.observe(line, now);
        }
        h
    }

    #[test]
    fn neither_a_checkpoint_nor_an_open_connection_acknowledges_a_publish() {
        let mut h = SyncHealth::default();
        let now = UNIX_EPOCH;
        h.observe("MAGS_CONNECTED", now);
        assert_eq!(h.label(now), "Connecting…");
        h.observe("MAGS_HEAD stale", now);
        assert_eq!(h.label(now), "Connecting…");
        h.observe("MAGS_HEAD 0", now);
        assert_eq!(h.label(now), "Waiting for activity");
        h.observe("MAGS_ACTIVITY_CURRENT", now);
        assert_eq!(h.label(now), "Activity synced");
        h.observe("MAGS_ACTIVITY_DELAYED", now);
        h.observe("MAGS_HEAD 1", now);
        assert_eq!(h.label(now), "Activity delayed");
        h.observe("MAGS_ACTIVITY_CURRENT", now);
        assert_eq!(h.label(now), "Activity synced");
    }

    #[test]
    fn stale_or_future_acknowledgements_cannot_mask_an_interruption() {
        let now = UNIX_EPOCH + Duration::from_secs(1);
        let h = healthy(now);
        assert_eq!(h.label(now + Duration::from_secs(59)), "Activity synced");
        assert_eq!(h.label(now + MAX_ACTIVITY_AGE), "Activity delayed");
        assert_eq!(h.label(UNIX_EPOCH), "Activity delayed");
        assert_eq!(SyncHealth::default().label(now), "Connecting…");
    }

    #[test]
    fn quiet_heartbeats_still_extend_freshness_but_recovery_is_announced() {
        let mut h = healthy(UNIX_EPOCH);
        let later = UNIX_EPOCH + Duration::from_secs(50);
        assert!(!h.refresh("MAGS_ACTIVITY_CURRENT", later));
        assert_eq!(h.label(later + Duration::from_secs(50)), "Activity synced");
        assert!(h.refresh("MAGS_ACTIVITY_CURRENT", later + MAX_ACTIVITY_AGE));
        assert!(h.refresh("MAGS_ACTIVITY_DELAYED", later + MAX_ACTIVITY_AGE));
        assert!(h.refresh("MAGS_ACTIVITY_CURRENT", later + MAX_ACTIVITY_AGE));
    }

    #[test]
    fn legacy_preview_expires_and_full_inventory_announces_recovery() {
        let now = UNIX_EPOCH;
        let mut h = healthy(now);
        assert!(h.refresh("MAGS_ACTIVITY_PREVIEW", now));
        assert_eq!(h.label(now), "Activity preview");
        let later = now + Duration::from_secs(50);
        assert!(!h.refresh("MAGS_ACTIVITY_PREVIEW", later));
        assert_eq!(h.label(later + Duration::from_secs(59)), "Activity preview");
        assert_eq!(h.label(later + MAX_ACTIVITY_AGE), "Activity delayed");
        assert!(h.refresh("MAGS_ACTIVITY_CURRENT", later));
        assert_eq!(h.label(later), "Activity synced");
    }

    #[test]
    fn each_lane_requires_its_own_recovery_signal() {
        let now = UNIX_EPOCH;
        let mut h = healthy(now);
        h.observe("MAGS_CONFLICT", now);
        h.observe("MAGS_RETRY", now);
        assert_eq!(h.label(now), "Sync conflict");
        h.observe("MAGS_HEAD 7", now);
        assert_eq!(h.label(now), "Waiting for activity");
        h.observe("MAGS_ACTIVITY_LIMIT", now);
        h.observe("MAGS_SYNC_LIMIT", now);
        h.observe("MAGS_HEAD 7", now);
        assert_eq!(h.label(now), "Activity rate limited");
        h.observe("MAGS_LINKED_PAUSED", now);
        h.observe("MAGS_ACTIVITY_CURRENT", now);
        assert_eq!(h.label(now), "Linked sync paused");
        h.observe("MAGS_LINKED_CURRENT", now);
        assert_eq!(h.label(now), "Activity synced");
        h.observe("MAGS_RETRY", now);
        h.observe("MAGS_ACTIVITY_CURRENT", now);
        assert_eq!(h.label(now), "Sync retrying…");
        h.observe("MAGS_HEAD 8", now);
        assert_eq!(h.label(now), "Activity synced");
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux", windows)))]
mod integration {
    use super::super::Connection;
    use super::*;

    #[test]
    fn account_readiness_is_separate_from_delivery_and_wake_freshness() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let mut state = Connection {
            last_tick: Some(now),
            verification: Some(now),
            connected: true,
            ..Default::default()
        };
        assert_eq!(state.delivery_label(now), "Connecting…");
        state.companion_retry = Some(std::time::Instant::now());
        assert_eq!(state.delivery_label(now), "Sync retrying…");
        state.companion_open = true;
        for line in ["MAGS_CONNECTED", "MAGS_HEAD 7", "MAGS_ACTIVITY_CURRENT"] {
            state.health.observe(line, now);
        }
        assert_eq!(state.delivery_label(now), "Activity synced");
        assert_eq!(
            state.delivery_label(now + Duration::from_secs(21)),
            "Checking account…"
        );
        assert_eq!(
            state.delivery_label(now - Duration::from_secs(1)),
            "Checking account…"
        );
        state.adapter_unavailable = true;
        assert_eq!(
            state.delivery_label(now),
            "Status only · adapter unavailable"
        );
        assert!(state.connected);
    }

    #[test]
    fn previous_attempt_and_other_account_cannot_publish_after_reconnect() {
        let owner = ("first".into(), "project".into());
        let old = uuid::Uuid::new_v4();
        let new = uuid::Uuid::new_v4();
        let mut state = Connection {
            connected: true,
            companion_open: true,
            owner: Some(owner.clone()),
            owner_epoch: 7,
            adapter_id: Some(new),
            ..Default::default()
        };
        assert!(state.owns_adapter(new, 7, &owner));
        assert!(!state.owns_adapter(old, 7, &owner));
        assert!(!state.owns_adapter(new, 6, &owner));
        assert!(!state.owns_adapter(new, 7, &("next".into(), "project".into())));
        state.disconnected = true;
        assert!(!state.owns_adapter(new, 7, &owner));
        state.disconnected = false;
        state.connected = false;
        assert!(!state.owns_adapter(new, 7, &owner));
    }
}
