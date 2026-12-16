//! Token usage accounting for the Usage dashboard.
//!
//! Every `thread/tokenUsage/updated` notification carries the thread's cumulative totals, so the
//! `token_usage` table keeps one row per Codex thread (upserted, never summed twice) linked to
//! the idea / task / role that owns the thread. Aggregations (per feature, per role, top-N
//! tasks) are pure functions over those rows. The latest `account/rateLimits/updated` snapshot
//! is kept in `meta` so the dashboard shows it after a restart too.

use crate::codex::protocol::{RateLimitSnapshot, RateLimitWindow, ThreadTokenUsage};
use crate::db::{now_ms, Db};
use crate::roles::Role;
use anyhow::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// `meta` key holding the latest rate-limit snapshot (`RateLimitRecord` JSON).
pub const RATE_LIMITS_KEY: &str = "usage:rate-limits";

/// Token counts (input includes cached input, as reported by the model API).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub input: i64,
    pub cached_input: i64,
    pub output: i64,
    pub reasoning: i64,
    pub total: i64,
}

impl Tokens {
    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.cached_input += o.cached_input;
        self.output += o.output;
        self.reasoning += o.reasoning;
        self.total += o.total;
    }

    /// Input that was not served from the prompt cache.
    pub fn uncached_input(&self) -> i64 {
        (self.input - self.cached_input).max(0)
    }
}

/// One Codex thread's latest cumulative usage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUsage {
    pub thread_id: String,
    pub idea_id: Option<String>,
    pub task_id: Option<String>,
    pub role: String,
    pub updated_ms: i64,
    pub tokens: Tokens,
    /// Idea title / task title when known (joined from `ideas` / `tasks`).
    pub idea_title: Option<String>,
    pub task_title: Option<String>,
}

/// One aggregated line of the dashboard.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRow {
    pub key: String,
    pub label: String,
    pub threads: usize,
    pub tokens: Tokens,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub overall: Tokens,
    pub threads: usize,
    /// Per feature (idea), most expensive first. Threads without an idea are "Ideation & chat".
    pub by_feature: Vec<UsageRow>,
    /// Per agent role, most expensive first.
    pub by_role: Vec<UsageRow>,
    /// The `top_n` most expensive tasks (idea + task), most expensive first.
    pub top_tasks: Vec<UsageRow>,
}

/// Persisted rate-limit snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitRecord {
    pub ts_ms: i64,
    pub snapshot: RateLimitSnapshot,
}

/// Upsert a thread's cumulative usage. Totals never go backwards (late/out-of-order
/// notifications cannot shrink a thread's count).
pub fn record(db: &Db, thread_id: &str, idea: Option<&str>, task: Option<&str>, role: Role, usage: &ThreadTokenUsage) -> Result<()> {
    if thread_id.is_empty() {
        return Ok(());
    }
    let t = &usage.total;
    db.with(|c| {
        c.execute(
            "INSERT INTO token_usage(thread_id,idea_id,task_id,role,updated_ms,input,cached_input,output,reasoning,total)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(thread_id) DO UPDATE SET
               idea_id=COALESCE(excluded.idea_id,idea_id), task_id=COALESCE(excluded.task_id,task_id),
               updated_ms=excluded.updated_ms,
               input=MAX(input,excluded.input), cached_input=MAX(cached_input,excluded.cached_input),
               output=MAX(output,excluded.output), reasoning=MAX(reasoning,excluded.reasoning),
               total=MAX(total,excluded.total)",
            params![thread_id, idea, task, role.dir(), now_ms(), t.input_tokens, t.cached_input_tokens, t.output_tokens, t.reasoning_output_tokens, t.total_tokens],
        )
        .map(|_| ())
    })
}

/// Total cumulative tokens across the threads attributed to an idea.
pub fn idea_total(db: &Db, idea: &str) -> Result<i64> {
    db.with(|c| {
        c.execute(crate::local_models::LOCAL_USAGE_SCHEMA, [])?;
        c.query_row(
            "SELECT COALESCE(SUM(thread_total),0) FROM (
               SELECT MAX(total) AS thread_total FROM (
                 SELECT thread_id,total FROM token_usage WHERE idea_id=?1
                 UNION ALL
                 SELECT thread_id,total FROM local_usage WHERE idea_id=?1
               ) GROUP BY thread_id
             )",
            [idea],
            |r| r.get(0),
        )
    })
}

/// All thread rows updated at or after `since_ms` (all when `None`), with idea/task titles.
pub fn threads(db: &Db, since_ms: Option<i64>) -> Result<Vec<ThreadUsage>> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT u.thread_id,u.idea_id,u.task_id,u.role,u.updated_ms,u.input,u.cached_input,u.output,u.reasoning,u.total,i.title,k.title
             FROM token_usage u
             LEFT JOIN ideas i ON i.id=u.idea_id
             LEFT JOIN tasks k ON k.idea_id=u.idea_id AND k.task_id=u.task_id
             WHERE u.updated_ms>=?1 ORDER BY u.updated_ms",
        )?;
        let rows = st.query_map([since_ms.unwrap_or(i64::MIN)], |r| {
            Ok(ThreadUsage {
                thread_id: r.get(0)?,
                idea_id: r.get(1)?,
                task_id: r.get(2)?,
                role: r.get(3)?,
                updated_ms: r.get(4)?,
                tokens: Tokens { input: r.get(5)?, cached_input: r.get(6)?, output: r.get(7)?, reasoning: r.get(8)?, total: r.get(9)? },
                idea_title: r.get(10)?,
                task_title: r.get(11)?,
            })
        })?;
        rows.collect()
    })
}

/// Load + aggregate in one call (what the dashboard uses).
pub fn summary(db: &Db, since_ms: Option<i64>, top_n: usize) -> Result<UsageSummary> {
    Ok(aggregate(&threads(db, since_ms)?, top_n))
}

fn group(rows: &[ThreadUsage], key: impl Fn(&ThreadUsage) -> Option<(String, String)>) -> Vec<UsageRow> {
    let mut map: HashMap<String, UsageRow> = HashMap::new();
    for r in rows {
        let Some((k, label)) = key(r) else { continue };
        let e = map.entry(k.clone()).or_insert_with(|| UsageRow { key: k, label, threads: 0, tokens: Tokens::default() });
        e.threads += 1;
        e.tokens.add(&r.tokens);
    }
    let mut v: Vec<UsageRow> = map.into_values().collect();
    v.sort_by(|a, b| b.tokens.total.cmp(&a.tokens.total).then_with(|| a.key.cmp(&b.key)));
    v
}

fn role_label(dir: &str) -> String {
    dir.parse::<Role>().map(|r| r.display_name().to_owned()).unwrap_or_else(|_| dir.to_owned())
}

/// Totals per feature, per role and the `top_n` most expensive tasks.
pub fn aggregate(rows: &[ThreadUsage], top_n: usize) -> UsageSummary {
    let mut overall = Tokens::default();
    for r in rows {
        overall.add(&r.tokens);
    }
    let by_feature = group(rows, |r| {
        Some(match &r.idea_id {
            Some(i) => (i.clone(), r.idea_title.clone().unwrap_or_else(|| i.clone())),
            None => ("(none)".into(), "Ideation & chat".into()),
        })
    });
    let by_role = group(rows, |r| Some((r.role.clone(), role_label(&r.role))));
    let mut top_tasks = group(rows, |r| {
        let (idea, task) = (r.idea_id.as_ref()?, r.task_id.as_ref()?);
        let feature = r.idea_title.clone().unwrap_or_else(|| idea.clone());
        let task_label = r.task_title.clone().unwrap_or_else(|| task.clone());
        Some((format!("{idea}/{task}"), format!("{feature} › {task_label} ({})", role_label(&r.role))))
    });
    top_tasks.truncate(top_n);
    UsageSummary { overall, threads: rows.len(), by_feature, by_role, top_tasks }
}

pub fn save_rate_limits(db: &Db, snap: &RateLimitSnapshot) -> Result<()> {
    let rec = RateLimitRecord { ts_ms: now_ms(), snapshot: snap.clone() };
    db.meta_set(RATE_LIMITS_KEY, &serde_json::to_string(&rec)?)
}

pub fn load_rate_limits(db: &Db) -> Option<RateLimitRecord> {
    serde_json::from_str(&db.meta_get(RATE_LIMITS_KEY).ok()??).ok()
}

/// Human label for a rate-limit window length ("5 h window", "weekly", "30 min window").
pub fn window_label(mins: Option<i64>) -> String {
    match mins {
        Some(10080) => "weekly".into(),
        Some(1440) => "daily".into(),
        Some(m) if m >= 60 && m % 60 == 0 => format!("{} h window", m / 60),
        Some(m) if m > 0 => format!("{m} min window"),
        _ => "window".into(),
    }
}

/// "resets in 2 h 13 min" / "reset" relative to `now_s` (unix seconds).
pub fn reset_label(resets_at: Option<i64>, now_s: i64) -> String {
    let Some(r) = resets_at else { return "reset time unknown".into() };
    let secs = r - now_s;
    if secs <= 0 {
        return "window has reset".into();
    }
    let mins = (secs + 59) / 60;
    let (d, h, m) = (mins / 1440, mins % 1440 / 60, mins % 60);
    if d > 0 {
        format!("resets in {d} d {h} h")
    } else if h > 0 {
        format!("resets in {h} h {m} min")
    } else {
        format!("resets in {m} min")
    }
}

/// (label, used %, reset text) for each present window of a snapshot.
pub fn windows(snap: &RateLimitSnapshot, now_s: i64) -> Vec<(String, i32, String)> {
    [("primary", &snap.primary), ("secondary", &snap.secondary)]
        .into_iter()
        .filter_map(|(_, w): (&str, &Option<RateLimitWindow>)| w.as_ref())
        .map(|w| (window_label(w.window_duration_mins), w.used_percent.clamp(0, 100), reset_label(w.resets_at, now_s)))
        .collect()
}

/// Compact token count: 950, 12.3k, 4.56M.
pub fn fmt_tokens(n: i64) -> String {
    let a = n.unsigned_abs() as f64;
    if a >= 1e9 {
        format!("{:.2}B", n as f64 / 1e9)
    } else if a >= 1e6 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if a >= 1e3 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::protocol::TokenUsageBreakdown;

    fn usage(input: i64, cached: i64, output: i64) -> ThreadTokenUsage {
        let b = TokenUsageBreakdown { total_tokens: input + output, input_tokens: input, cached_input_tokens: cached, output_tokens: output, reasoning_output_tokens: output / 2 };
        ThreadTokenUsage { total: b.clone(), last: b, model_context_window: Some(200_000) }
    }

    fn row(thread: &str, idea: Option<&str>, task: Option<&str>, role: &str, total: i64) -> ThreadUsage {
        ThreadUsage {
            thread_id: thread.into(),
            idea_id: idea.map(Into::into),
            task_id: task.map(Into::into),
            role: role.into(),
            updated_ms: 0,
            tokens: Tokens { input: total - 10, cached_input: 5, output: 10, reasoning: 2, total },
            idea_title: idea.map(|i| format!("Title {i}")),
            task_title: None,
        }
    }

    #[test]
    fn aggregates_per_feature_role_and_top_tasks() {
        let rows = vec![
            row("t1", Some("idea-1"), Some("sys"), "unity-systems", 1000),
            row("t2", Some("idea-1"), Some("sys"), "unity-systems", 500), // handoff thread, same task
            row("t3", Some("idea-1"), Some("ui"), "2d-ui-design", 300),
            row("t4", Some("idea-2"), Some("qa"), "qa-telemetry", 2000),
            row("t5", None, None, "ideation-generalist", 50),
        ];
        let s = aggregate(&rows, 2);
        assert_eq!(s.threads, 5);
        assert_eq!(s.overall.total, 3850);
        assert_eq!(s.overall.cached_input, 25);
        let f: Vec<(&str, i64, usize)> = s.by_feature.iter().map(|r| (r.key.as_str(), r.tokens.total, r.threads)).collect();
        assert_eq!(f, vec![("idea-2", 2000, 1), ("idea-1", 1800, 3), ("(none)", 50, 1)]);
        assert_eq!(s.by_feature[1].label, "Title idea-1");
        assert_eq!(s.by_feature[2].label, "Ideation & chat");
        let roles: Vec<(&str, i64)> = s.by_role.iter().map(|r| (r.key.as_str(), r.tokens.total)).collect();
        assert_eq!(roles, vec![("qa-telemetry", 2000), ("unity-systems", 1500), ("2d-ui-design", 300), ("ideation-generalist", 50)]);
        assert_eq!(s.by_role[1].label, Role::UnitySystems.display_name());
        // tasks: the two threads of idea-1/sys are one task; threads without a task are excluded
        let t: Vec<(&str, i64)> = s.top_tasks.iter().map(|r| (r.key.as_str(), r.tokens.total)).collect();
        assert_eq!(t, vec![("idea-2/qa", 2000), ("idea-1/sys", 1500)]);
        assert!(s.top_tasks[1].label.starts_with("Title idea-1 › sys"));
    }

    #[test]
    fn empty_aggregate() {
        let s = aggregate(&[], 10);
        assert_eq!(s, UsageSummary::default());
    }

    #[test]
    fn record_upserts_per_thread_and_never_shrinks() {
        let db = Db::open_in_memory().unwrap();
        record(&db, "th-1", Some("idea-1"), Some("sys"), Role::UnitySystems, &usage(100, 40, 20)).unwrap();
        record(&db, "th-1", Some("idea-1"), Some("sys"), Role::UnitySystems, &usage(300, 200, 60)).unwrap();
        // out-of-order older notification
        record(&db, "th-1", Some("idea-1"), Some("sys"), Role::UnitySystems, &usage(150, 50, 30)).unwrap();
        record(&db, "th-2", None, None, Role::IdeationGeneralist, &usage(10, 0, 5)).unwrap();
        record(&db, "", None, None, Role::IdeationGeneralist, &usage(10, 0, 5)).unwrap(); // ignored
        let rows = threads(&db, None).unwrap();
        assert_eq!(rows.len(), 2);
        let t1 = rows.iter().find(|r| r.thread_id == "th-1").unwrap();
        assert_eq!(t1.tokens, Tokens { input: 300, cached_input: 200, output: 60, reasoning: 30, total: 360 });
        assert_eq!(t1.tokens.uncached_input(), 100);
        let s = summary(&db, None, 5).unwrap();
        assert_eq!(s.overall.total, 375);
        assert_eq!(s.top_tasks.len(), 1);
        assert!(summary(&db, Some(i64::MAX), 5).unwrap().by_feature.is_empty());
    }

    #[test]
    fn rate_limit_snapshot_roundtrip_and_labels() {
        let db = Db::open_in_memory().unwrap();
        assert!(load_rate_limits(&db).is_none());
        let snap = RateLimitSnapshot {
            limit_id: Some("codex".into()),
            limit_name: None,
            primary: Some(RateLimitWindow { used_percent: 42, window_duration_mins: Some(300), resets_at: Some(1_000 + 2 * 3600 + 13 * 60) }),
            secondary: Some(RateLimitWindow { used_percent: 130, window_duration_mins: Some(10080), resets_at: Some(1_000 + 3 * 86_400 + 3600) }),
        };
        save_rate_limits(&db, &snap).unwrap();
        let rec = load_rate_limits(&db).unwrap();
        let w = windows(&rec.snapshot, 1_000);
        assert_eq!(w[0], ("5 h window".to_string(), 42, "resets in 2 h 13 min".to_string()));
        assert_eq!(w[1], ("weekly".to_string(), 100, "resets in 3 d 1 h".to_string()));
        assert_eq!(reset_label(Some(10), 20), "window has reset");
        assert_eq!(reset_label(Some(20 + 59), 20), "resets in 1 min");
        assert_eq!(window_label(Some(45)), "45 min window");
        assert_eq!(fmt_tokens(950), "950");
        assert_eq!(fmt_tokens(12_345), "12.3k");
        assert_eq!(fmt_tokens(4_560_000), "4.56M");
    }
}
