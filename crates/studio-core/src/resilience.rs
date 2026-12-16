//! Codex subscription rate-limit auto-pause/resume and context compaction /
//! fresh-worker handoff policy.

use crate::codex::protocol::{RateLimitSnapshot, ThreadTokenUsage, TurnError};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum GateStatus {
    Open,
    Paused { until_ms: i64, reason: String },
}

/// Account-wide gate every agent loop awaits before starting a turn.
#[derive(Clone)]
pub struct RateLimitGate {
    tx: Arc<watch::Sender<GateStatus>>,
    latest: Arc<Mutex<Option<RateLimitSnapshot>>>,
    trips: Arc<Mutex<u32>>,
}

impl Default for RateLimitGate {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimitGate {
    pub fn new() -> Self {
        let (tx, _) = watch::channel(GateStatus::Open);
        Self { tx: Arc::new(tx), latest: Default::default(), trips: Default::default() }
    }

    pub fn subscribe(&self) -> watch::Receiver<GateStatus> {
        self.tx.subscribe()
    }

    pub fn status(&self) -> GateStatus {
        self.tx.borrow().clone()
    }

    // A UI or scheduler with no pending turn must still see an expired gate
    // reopen. Compare under the watch lock so a later manual pause always wins.
    pub(crate) fn expire(&self, now_ms: i64) -> bool {
        self.tx.send_if_modified(|status| {
            if matches!(status, GateStatus::Paused { until_ms, .. } if *until_ms != i64::MAX && *until_ms <= now_ms) {
                *status = GateStatus::Open;
                true
            } else {
                false
            }
        })
    }

    pub fn on_snapshot(&self, snap: RateLimitSnapshot) {
        *self.latest.lock() = Some(snap);
    }

    pub fn latest(&self) -> Option<RateLimitSnapshot> {
        self.latest.lock().clone()
    }

    /// Compute when to resume: the reset time of an exhausted window from the
    /// latest `account/rateLimits/updated` snapshot, else exponential backoff
    /// (1, 2, 4 … capped at 15 min).
    pub fn resume_at(&self, now_ms: i64) -> i64 {
        if let Some(reset) = self.exhausted_until(now_ms) {
            return reset;
        }
        let n = *self.trips.lock();
        let backoff = Duration::from_secs(60 * (1u64 << n.min(4))).min(Duration::from_secs(900));
        now_ms.saturating_add(backoff.as_millis() as i64)
    }

    fn exhausted_until(&self, now_ms: i64) -> Option<i64> {
        let snap = self.latest.lock().clone();
        let mut best: Option<i64> = None;
        if let Some(s) = snap {
            for w in [s.primary, s.secondary].into_iter().flatten() {
                if w.used_percent >= 100 {
                    if let Some(r) = w.resets_at {
                        let ms = r.saturating_mul(1000);
                        if ms > now_ms && ms < i64::MAX - 2_000 {
                            best = Some(best.map_or(ms, |b: i64| b.max(ms)));
                        }
                    }
                }
            }
        }
        best.map(|b| b + 2_000)
    }

    /// Pause all loops after a rate-limit error. Returns the resume time.
    pub fn trip(&self, err: &TurnError, now_ms: i64) -> i64 {
        let mut until = self.resume_at(now_ms);
        // Parallel workers can each report the same exhausted window. Count
        // one trip per pause. Never shorten a pause or overwrite a user hold.
        self.tx.send_if_modified(|status| {
            if let GateStatus::Paused { until_ms, .. } = status {
                if *until_ms >= until {
                    until = *until_ms;
                    return false;
                }
                if *until_ms > now_ms {
                    // An unknown reset should not extend the first worker's backoff.
                    if self.exhausted_until(now_ms).is_none() {
                        until = *until_ms;
                        return false;
                    }
                    *until_ms = until;
                    return true;
                }
            }
            let mut trips = self.trips.lock();
            *trips = trips.saturating_add(1);
            *status = GateStatus::Paused { until_ms: until, reason: err.message.clone() };
            true
        });
        until
    }

    pub fn pause_manual(&self, reason: &str) {
        self.tx.send_replace(GateStatus::Paused { until_ms: i64::MAX, reason: reason.into() });
    }

    pub fn resume_now(&self) {
        *self.trips.lock() = 0;
        self.tx.send_replace(GateStatus::Open);
    }

    /// Wait until the gate is open, auto-opening when a timed pause elapses.
    pub async fn wait_open(&self) {
        let mut rx = self.subscribe();
        loop {
            let st = rx.borrow_and_update().clone();
            match st {
                GateStatus::Open => return,
                GateStatus::Paused { until_ms, .. } => {
                    let now = crate::db::now_ms();
                    if until_ms != i64::MAX && now >= until_ms {
                        self.expire(now);
                        continue;
                    }
                    let wait = if until_ms == i64::MAX { Duration::from_secs(3600) } else { Duration::from_millis((until_ms - now) as u64) };
                    tokio::select! {
                        _ = rx.changed() => {}
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
            }
        }
    }
}

pub const CONTINUE_AFTER_PAUSE: &str = "The harness paused this turn because the Codex usage limit was reached; \
the limit has reset. Continue exactly where you left off. Do not redo completed steps.";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CompactionPolicy {
    /// Fraction of the context window at which `thread/compact/start` is issued.
    pub compact_at: f32,
    /// Fraction at which (or after `max_compactions`) a fresh worker takes over.
    pub handoff_at: f32,
    pub max_compactions: u32,
}

impl Default for CompactionPolicy {
    fn default() -> Self {
        Self { compact_at: 0.75, handoff_at: 0.90, max_compactions: 2 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextAction {
    None,
    Compact,
    Handoff,
}

/// Fraction of the context window used by the last request.
pub fn context_fraction(u: &ThreadTokenUsage) -> Option<f32> {
    let window = u.model_context_window.filter(|w| *w > 0)? as f32;
    Some(u.last.input_tokens.max(0) as f32 / window)
}

pub fn decide(u: &ThreadTokenUsage, compactions: u32, p: &CompactionPolicy) -> ContextAction {
    let Some(f) = context_fraction(u) else { return ContextAction::None };
    if f >= p.handoff_at || (f >= p.compact_at && compactions >= p.max_compactions) {
        ContextAction::Handoff
    } else if f >= p.compact_at {
        ContextAction::Compact
    } else {
        ContextAction::None
    }
}

/// Final turn asked of a worker before it is retired.
pub const HANDOFF_REQUEST: &str = "HARNESS: your context window is nearly full and a fresh worker will take over. \
First append any reusable conventions, pitfalls or decisions to your MEMORY.md with memory_append. Then reply with \
a HANDOFF NOTE (max 400 words): goal, what is done (files touched), what remains (ordered next steps), open \
problems, and exact commands/tool calls the next worker should run first.";

pub fn handoff_preamble(note: &str) -> String {
    format!(
        "You are a fresh worker continuing a task started by a previous worker whose context filled up. \
         Your MEMORY.md (in the developer instructions) is up to date. The previous worker's handoff note:\n\n{note}\n\n\
         Verify the current state of the files before continuing; do not redo finished work."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::protocol::{RateLimitWindow, TokenUsageBreakdown};

    fn usage(last_in: i64, window: i64) -> ThreadTokenUsage {
        ThreadTokenUsage {
            total: TokenUsageBreakdown::default(),
            last: TokenUsageBreakdown { input_tokens: last_in, ..Default::default() },
            model_context_window: Some(window),
        }
    }

    #[test]
    fn compaction_thresholds() {
        let p = CompactionPolicy::default();
        assert_eq!(decide(&usage(10_000, 200_000), 0, &p), ContextAction::None);
        assert_eq!(decide(&usage(160_000, 200_000), 0, &p), ContextAction::Compact);
        assert_eq!(decide(&usage(160_000, 200_000), 2, &p), ContextAction::Handoff);
        assert_eq!(decide(&usage(190_000, 200_000), 0, &p), ContextAction::Handoff);
    }

    #[test]
    fn resume_uses_window_reset() {
        let g = RateLimitGate::new();
        let now = 1_000_000_000i64;
        g.on_snapshot(RateLimitSnapshot {
            primary: Some(RateLimitWindow { used_percent: 100, window_duration_mins: Some(300), resets_at: Some(now / 1000 + 120) }),
            secondary: Some(RateLimitWindow { used_percent: 40, window_duration_mins: Some(10080), resets_at: Some(now / 1000 + 9999) }),
            ..Default::default()
        });
        assert_eq!(g.resume_at(now), now + 120_000 + 2_000);
        let g2 = RateLimitGate::new();
        assert_eq!(g2.resume_at(now), now + 60_000);
    }

    #[test]
    fn parallel_limits_do_not_erase_a_manual_pause_or_inflate_backoff() {
        let g = RateLimitGate::new();
        let err = TurnError { message: "usage limit".into(), codex_error_info: None, additional_details: None };
        assert_eq!(g.trip(&err, 1_000), 61_000);
        for n in 1..12 { assert_eq!(g.trip(&err, 1_000+n), 61_000); }
        assert!(!g.expire(60_999));
        assert!(g.expire(61_000));
        assert_eq!(g.status(), GateStatus::Open);
        assert_eq!(g.trip(&err, 62_000), 182_000);
        g.on_snapshot(RateLimitSnapshot {
            primary: Some(RateLimitWindow { used_percent: 100, window_duration_mins: Some(300), resets_at: Some(700) }),
            ..Default::default()
        });
        assert_eq!(g.trip(&err, 62_001), 702_000);
        g.pause_manual("Owner hold");
        assert_eq!(g.trip(&err, 62_002), i64::MAX);
        assert!(!g.expire(i64::MAX));
        assert!(matches!(g.status(), GateStatus::Paused {reason, ..} if reason == "Owner hold"));
    }

    #[tokio::test]
    async fn gate_auto_resumes() {
        let g = RateLimitGate::new();
        let err = TurnError { message: "usage limit".into(), codex_error_info: None, additional_details: None };
        g.on_snapshot(RateLimitSnapshot {
            primary: Some(RateLimitWindow { used_percent: 100, window_duration_mins: None, resets_at: Some(0) }),
            ..Default::default()
        });
        // force a short pause
        let _ = g.trip(&err, crate::db::now_ms());
        g.tx.send_replace(GateStatus::Paused { until_ms: crate::db::now_ms() + 50, reason: "t".into() });
        tokio::time::timeout(Duration::from_secs(2), g.wait_open()).await.unwrap();
        assert_eq!(g.status(), GateStatus::Open);
    }
}
