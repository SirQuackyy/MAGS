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

const WAIT_KEY: &str = "codex-wait-until-v1";
const MAX_WAIT: i64 = 32 * 24 * 60 * 60 * 1000;

/// Some subscription windows have no numeric snapshot. Recognize only the
/// local reset line of a provider error, never a worker or user message.
fn provider_reset(message: &str, now: i64) -> Option<i64> {
    use std::sync::LazyLock;
    static RESET: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)usage limit[^\n]*?try again at ([a-z]{3}) (\d{1,2})(?:st|nd|rd|th)?, (\d{4}) (\d{1,2}):(\d{2}) (AM|PM)\.?\s*$").unwrap()
    });
    let c = RESET.captures(message)?;
    let h: u8 = c[4].parse().ok()?;
    if !(1..=12).contains(&h) {
        return None;
    }
    let hour = h % 12
        + if c[6].eq_ignore_ascii_case("pm") {
            12
        } else {
            0
        };
    let day: u8 = c[2].parse().ok()?;
    let value = format!("{} {day:02} {} {hour:02}:{}", &c[1], &c[3], &c[5]);
    let dt = jiff::civil::DateTime::strptime("%b %d %Y %H:%M", value).ok()?;
    let ms = dt
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .ok()?
        .timestamp()
        .as_millisecond();
    (ms > now && ms - now < MAX_WAIT).then_some(ms + 2000)
}

/// Account-wide gate every agent loop awaits before starting a turn.
#[derive(Clone)]
pub struct RateLimitGate {
    tx: Arc<watch::Sender<GateStatus>>,
    latest: Arc<Mutex<Option<RateLimitSnapshot>>>,
    trips: Arc<Mutex<u32>>,
    storage: Option<crate::db::Db>,
    blocked: Arc<Mutex<Option<RateLimitSnapshot>>>,
}

impl Default for RateLimitGate {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimitGate {
    pub fn new() -> Self {
        let (tx, _) = watch::channel(GateStatus::Open);
        Self {
            tx: Arc::new(tx),
            latest: Default::default(),
            trips: Default::default(),
            storage: None,
            blocked: Default::default(),
        }
    }

    pub(crate) fn for_project(db: &crate::db::Db) -> anyhow::Result<Self> {
        let mut gate = Self::new();
        gate.storage = Some(db.clone());
        let now = crate::db::now_ms();
        if let Some(end) = db
            .meta_get(WAIT_KEY)?
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|t| *t > now && *t - now <= MAX_WAIT)
        {
            if let Some((saved, snap)) = db
                .meta_get("codex-wait-scope-v1")?
                .and_then(|s| serde_json::from_str::<(i64, Option<RateLimitSnapshot>)>(&s).ok())
            {
                if saved == end {
                    *gate.blocked.lock() = snap;
                }
            }
            gate.tx.send_replace(GateStatus::Paused {
                until_ms: end,
                reason: "Waiting for Codex usage to reset".into(),
            });
        }
        Ok(gate)
    }
    fn persist(&self, until: i64) {
        if let Some(db) = &self.storage {
            let scope = serde_json::json!([until, self.blocked.lock().clone()]).to_string();
            if let Err(e) = db.with(|c| {
                c.execute(
                    "INSERT INTO meta(key,value) VALUES (?1,?2),('codex-wait-scope-v1',?3)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    rusqlite::params![WAIT_KEY, until.to_string(), scope],
                )
            }) {
                tracing::warn!("Could not save provider wait: {e:#}");
            }
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<GateStatus> {
        self.tx.subscribe()
    }

    pub fn status(&self) -> GateStatus {
        let state = self.tx.borrow().clone();
        if let GateStatus::Paused { until_ms, .. } = state {
            if until_ms != i64::MAX && until_ms <= crate::db::now_ms() {
                self.tx.send_if_modified(|s| {
                    if *s == state {
                        *s = GateStatus::Open;
                        true
                    } else {
                        false
                    }
                });
                return self.tx.borrow().clone();
            }
        }
        state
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
        *self.latest.lock() = Some(snap.clone());
        if let GateStatus::Paused { until_ms, .. } = self.status() {
            self.reset_observed(until_ms, &snap, false);
        }
    }

    /// An authenticated read may establish an early reset. Ignore stale
    /// responses, other pools, unknown windows and manual or budget pauses.
    pub(crate) fn account_read(&self, expected: i64, body: &serde_json::Value) {
        let id = self
            .blocked
            .lock()
            .as_ref()
            .and_then(|s| s.limit_id.clone());
        let Some(id) = id else { return };
        let raw = body
            .get("rateLimitsByLimitId")
            .and_then(|v| v.get(&id))
            .or_else(|| body.get("rateLimits"));
        if let Some(snap) =
            raw.and_then(|v| serde_json::from_value::<RateLimitSnapshot>(v.clone()).ok())
        {
            self.reset_observed(expected, &snap, true);
        }
    }
    fn reset_observed(&self, expected: i64, next: &RateLimitSnapshot, read: bool) {
        let mut trips = self.trips.lock();
        if expected == i64::MAX
            || !matches!(self.status(),GateStatus::Paused{until_ms,..} if until_ms==expected)
        {
            return;
        }
        let Some(old) = self.blocked.lock().clone() else {
            return;
        };
        if old.limit_id.is_none() || next.limit_id != old.limit_id {
            return;
        }
        let mut present = false;
        let mut known_exhaustion = false;
        for (previous, current) in [
            (old.primary, &next.primary),
            (old.secondary, &next.secondary),
        ] {
            let exhausted = previous.as_ref().is_some_and(|w| w.used_percent >= 100);
            known_exhaustion |= exhausted;
            if exhausted && current.is_none() {
                return;
            }
            if let Some(w) = current {
                if !(0..100).contains(&w.used_percent) {
                    return;
                }
                if exhausted
                    && previous.and_then(|p| p.window_duration_mins) != w.window_duration_mins
                {
                    return;
                }
                present = true;
            }
        }
        if !present || (!known_exhaustion && !read) {
            return;
        }
        if self.tx.send_if_modified(|s| {
            if !matches!(s,GateStatus::Paused{until_ms,..} if *until_ms==expected) {
                return false;
            }
            *s = GateStatus::Open;
            true
        }) {
            *trips = 0;
            *self.blocked.lock() = None;
            *self.latest.lock() = Some(next.clone());
            self.persist(0);
        }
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
                        if ms > now_ms
                            && ms < i64::MAX - 2_000
                            && ms.saturating_sub(now_ms) < MAX_WAIT
                        {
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
        // Text may name a reset days away even after capacity returns. Prefer
        // the measured window and use text only to shorten a retry interval.
        let measured = self.resume_at(now_ms);
        let candidate =
            provider_reset(&err.message, now_ms).map_or(measured, |at| at.min(measured));
        let mut trips = self.trips.lock();
        let current = self.tx.borrow().clone();
        let until = match current {
            GateStatus::Paused { until_ms, .. } if until_ms == i64::MAX => return until_ms,
            // A burst of simultaneous denials is one incident. Never shorten
            // an active wait or exponentiate backoff once per sibling.
            GateStatus::Paused { until_ms, .. } if until_ms > now_ms => {
                match self.exhausted_until(now_ms) {
                    Some(reset) if reset > until_ms => reset,
                    _ => return until_ms,
                }
            }
            _ => {
                *trips = trips.saturating_add(1);
                candidate
            }
        };
        *self.blocked.lock() = self.latest();
        self.persist(until);
        self.tx.send_replace(GateStatus::Paused {
            until_ms: until,
            reason: err.message.clone(),
        });
        until
    }

    pub fn pause_manual(&self, reason: &str) {
        let _lock = self.trips.lock();
        self.tx.send_replace(GateStatus::Paused {
            until_ms: i64::MAX,
            reason: reason.into(),
        });
    }

    pub fn resume_now(&self) {
        let mut trips = self.trips.lock();
        *trips = 0;
        *self.blocked.lock() = None;
        self.persist(0);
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
                    let wait = if until_ms == i64::MAX {
                        Duration::from_secs(3600)
                    } else {
                        Duration::from_millis((until_ms - now) as u64)
                    };
                    tokio::select! {
                        _ = rx.changed() => {}
                        _ = tokio::time::sleep(wait.min(Duration::from_secs(10))) => {}
                    }
                }
            }
        }
    }
}

pub const CONTINUE_AFTER_PAUSE: &str =
    "The harness paused this turn because the Codex usage limit was reached; \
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
        Self {
            compact_at: 0.75,
            handoff_at: 0.90,
            max_compactions: 2,
        }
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
    let Some(f) = context_fraction(u) else {
        return ContextAction::None;
    };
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
            last: TokenUsageBreakdown {
                input_tokens: last_in,
                ..Default::default()
            },
            model_context_window: Some(window),
        }
    }

    #[test]
    fn compaction_thresholds() {
        let p = CompactionPolicy::default();
        assert_eq!(decide(&usage(10_000, 200_000), 0, &p), ContextAction::None);
        assert_eq!(
            decide(&usage(160_000, 200_000), 0, &p),
            ContextAction::Compact
        );
        assert_eq!(
            decide(&usage(160_000, 200_000), 2, &p),
            ContextAction::Handoff
        );
        assert_eq!(
            decide(&usage(190_000, 200_000), 0, &p),
            ContextAction::Handoff
        );
    }

    #[test]
    fn resume_uses_window_reset() {
        let g = RateLimitGate::new();
        let now = 1_000_000_000i64;
        g.on_snapshot(RateLimitSnapshot {
            primary: Some(RateLimitWindow {
                used_percent: 100,
                window_duration_mins: Some(300),
                resets_at: Some(now / 1000 + 120),
            }),
            secondary: Some(RateLimitWindow {
                used_percent: 40,
                window_duration_mins: Some(10080),
                resets_at: Some(now / 1000 + 9999),
            }),
            ..Default::default()
        });
        assert_eq!(g.resume_at(now), now + 120_000 + 2_000);
        let g2 = RateLimitGate::new();
        assert_eq!(g2.resume_at(now), now + 60_000);
    }

    #[test]
    fn quota_survives_reopen_and_simultaneous_denials_are_one_wait() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let g = RateLimitGate::for_project(&db).unwrap();
        let now = crate::db::now_ms();
        let err = TurnError {
            message: "usage limit".into(),
            codex_error_info: None,
            additional_details: None,
        };
        for _ in 0..8 {
            assert_eq!(g.trip(&err, now), now + 60000);
        }
        assert_eq!(*g.trips.lock(), 1);
        let reopened = RateLimitGate::for_project(&db).unwrap();
        assert!(matches!(reopened.status(),GateStatus::Paused{until_ms,..} if until_ms==now+60000));
        reopened.resume_now();
        assert_eq!(
            RateLimitGate::for_project(&db).unwrap().status(),
            GateStatus::Open
        );
        let local = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M", "2026-12-22 13:41")
            .unwrap()
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond();
        let msg="You’ve hit your usage limit. Visit the settings page or try again at Dec 22nd, 2026 1:41 PM.";
        assert_eq!(provider_reset(msg, local - 100000), Some(local + 2000));
        assert_eq!(provider_reset(msg, local + 1000), None);
        assert_eq!(
            provider_reset("try again at Dec 22nd, 2026 1:41 PM.", local - 100000),
            None
        );
    }
    #[tokio::test]
    async fn matching_reset_after_restart_wakes_waiters_without_a_manual_resume() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let g = RateLimitGate::for_project(&db).unwrap();
        let now = crate::db::now_ms();
        let snapshot = |id: &str, used| RateLimitSnapshot {
            limit_id: Some(id.into()),
            primary: Some(RateLimitWindow {
                used_percent: used,
                window_duration_mins: Some(300),
                resets_at: Some(now / 1000 + 500),
            }),
            ..Default::default()
        };
        let err = TurnError {
            message: "usage limit".into(),
            codex_error_info: None,
            additional_details: None,
        };
        g.on_snapshot(snapshot("codex", 100));
        let deadline = g.trip(&err, now);
        let g = RateLimitGate::for_project(&db).unwrap();
        let task = tokio::spawn({
            let gate = g.clone();
            async move { gate.wait_open().await }
        });
        let body = serde_json::json!({"rateLimitsByLimitId":{"codex":snapshot("codex",4)}});
        g.account_read(deadline - 1, &body);
        g.on_snapshot(snapshot("premium", 2));
        g.on_snapshot(RateLimitSnapshot {
            limit_id: Some("codex".into()),
            ..Default::default()
        });
        assert!(matches!(g.status(), GateStatus::Paused { .. }));
        g.account_read(deadline, &body);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            RateLimitGate::for_project(&db).unwrap().status(),
            GateStatus::Open
        );
        g.on_snapshot(snapshot("codex", 100));
        g.trip(&err, now);
        g.pause_manual("Owner hold");
        g.on_snapshot(snapshot("codex", 0));
        assert!(matches!(
            g.status(),
            GateStatus::Paused {
                until_ms: i64::MAX,
                ..
            }
        ));
    }
    #[test]
    fn parallel_limits_do_not_erase_a_manual_pause_or_inflate_backoff() {
        let g = RateLimitGate::new();
        let err = TurnError {
            message: "usage limit".into(),
            codex_error_info: None,
            additional_details: None,
        };
        assert_eq!(g.trip(&err, 1_000), 61_000);
        for n in 1..12 {
            assert_eq!(g.trip(&err, 1_000 + n), 61_000);
        }
        assert!(!g.expire(60_999));
        assert!(g.expire(61_000));
        assert_eq!(g.status(), GateStatus::Open);
        assert_eq!(g.trip(&err, 62_000), 182_000);
        g.on_snapshot(RateLimitSnapshot {
            primary: Some(RateLimitWindow {
                used_percent: 100,
                window_duration_mins: Some(300),
                resets_at: Some(700),
            }),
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
        let err = TurnError {
            message: "usage limit".into(),
            codex_error_info: None,
            additional_details: None,
        };
        g.on_snapshot(RateLimitSnapshot {
            primary: Some(RateLimitWindow {
                used_percent: 100,
                window_duration_mins: None,
                resets_at: Some(0),
            }),
            ..Default::default()
        });
        // force a short pause
        let _ = g.trip(&err, crate::db::now_ms());
        g.tx.send_replace(GateStatus::Paused {
            until_ms: crate::db::now_ms() + 50,
            reason: "t".into(),
        });
        tokio::time::timeout(Duration::from_secs(2), g.wait_open())
            .await
            .unwrap();
        assert_eq!(g.status(), GateStatus::Open);
    }
}
