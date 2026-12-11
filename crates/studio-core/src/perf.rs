//! Performance history: every `unity_profiler_gate` capture (`perf_runs`) and every player
//! build (`builds`), plus the regression rule behind the alerts.
//!
//! Regression rule: a new run regresses when its value (p95 frame time for a scene, output
//! size for a build target) is more than 10 % above the median of the previous
//! [`BASELINE_RUNS`] comparable runs with the same key — and at least [`MIN_BASELINE`]
//! such runs exist, so one noisy capture can't raise alarms. Alerts are stored on the row;
//! the app's poller turns new ones into a toast + log line (the MCP server has no UI).

use crate::db::{now_ms, Db};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

/// How many previous runs form the baseline.
pub const BASELINE_RUNS: usize = 5;
/// Fewer comparable runs than this → no verdict.
pub const MIN_BASELINE: usize = 3;
/// Relative increase that counts as a regression (strictly greater).
pub const THRESHOLD: f64 = 0.10;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Regression {
    pub baseline: f64,
    pub current: f64,
    /// Increase over the baseline in percent.
    pub percent: f64,
    pub samples: usize,
}

/// Median of a non-empty slice (mean of the middle two for even lengths).
pub fn median(values: &[f64]) -> Option<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// `previous` is newest first; only the first [`BASELINE_RUNS`] are used.
pub fn regression(previous: &[f64], current: f64) -> Option<Regression> {
    let base: Vec<f64> = previous.iter().copied().filter(|v| v.is_finite() && *v > 0.0).take(BASELINE_RUNS).collect();
    if base.len() < MIN_BASELINE || !current.is_finite() {
        return None;
    }
    let m = median(&base)?;
    (current > m * (1.0 + THRESHOLD)).then(|| Regression { baseline: m, current, percent: (current / m - 1.0) * 100.0, samples: base.len() })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfRun {
    pub id: i64,
    pub ts_ms: i64,
    pub idea_id: Option<String>,
    pub scene: String,
    pub frames: i64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub gc_alloc_bytes: Option<f64>,
    pub draw_calls: Option<f64>,
    pub pass: bool,
    pub alert: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildRun {
    pub id: i64,
    pub ts_ms: i64,
    pub idea_id: Option<String>,
    pub target: String,
    pub output: Option<String>,
    pub size_bytes: Option<i64>,
    pub duration_s: f64,
    pub ok: bool,
    pub alert: Option<String>,
}

/// Scene key for a capture: the scene it ran (`scenePath`), else the scene open in the Editor.
pub const OPEN_SCENE: &str = "(open scene)";

fn num(v: &Value, ptr: &str) -> Option<f64> {
    v.pointer(ptr).and_then(Value::as_f64)
}

/// A capture's counter when the bridge measured it (`available: false` → none).
fn counter(v: &Value, key: &str) -> Option<f64> {
    let c = v.get(key)?;
    if c.get("available") == Some(&Value::Bool(false)) {
        return None;
    }
    c.get("avg").and_then(Value::as_f64)
}

/// Persist one `profiler_capture` result + gate verdict. Returns the regression (if any),
/// which is also stored as the row's alert.
pub fn record_profiler_run(db: &Db, idea: Option<&str>, capture: &Value, gate: &Value) -> Result<Option<Regression>> {
    let scene = capture.get("scenePath").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(OPEN_SCENE).to_owned();
    let frames = capture.get("frames").and_then(Value::as_i64).unwrap_or(0);
    let measured = frames > 0 && capture.pointer("/frameTimeMs/available") != Some(&Value::Bool(false));
    let (p50, p95, p99) = if measured {
        (num(capture, "/frameTimeMs/p50"), num(capture, "/frameTimeMs/p95"), num(capture, "/frameTimeMs/p99"))
    } else {
        (None, None, None)
    };
    let pass = gate.get("pass").and_then(Value::as_bool).unwrap_or(false);
    let reg = match p95 {
        Some(cur) => {
            let prev: Vec<f64> = db.with(|c| {
                let mut st = c.prepare("SELECT p95_ms FROM perf_runs WHERE scene=?1 AND p95_ms IS NOT NULL AND frames>0 ORDER BY id DESC LIMIT ?2")?;
                let r = st.query_map(params![scene, BASELINE_RUNS as i64], |r| r.get::<_, f64>(0))?;
                r.collect()
            })?;
            regression(&prev, cur)
        }
        None => None,
    };
    let alert = reg.as_ref().map(|r| {
        format!("{scene}: frame time p95 {:.2} ms is {:.0}% above the median of the last {} runs ({:.2} ms)", r.current, r.percent, r.samples, r.baseline)
    });
    db.with(|c| {
        c.execute(
            "INSERT INTO perf_runs(ts_ms,idea_id,scene,frames,p50_ms,p95_ms,p99_ms,gc_alloc_bytes,draw_calls,pass,alert)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![now_ms(), idea, scene, frames, p50, p95, p99, counter(capture, "gcAllocBytesPerFrame"), counter(capture, "drawCalls"), pass, alert],
        )
        .map(|_| ())
    })?;
    Ok(reg)
}

/// Bytes on disk of a build: a folder (macOS `.app`, WebGL) is walked; for a file output
/// (`Game.exe`) the folder holding it is walked (the player's `_Data`, DLLs …).
pub fn output_size(output: &Path) -> Option<u64> {
    let root = if output.is_dir() { output } else { output.parent()? };
    if !root.is_dir() {
        return None;
    }
    let mut total = 0u64;
    for e in walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_map(|e| e.ok()) {
        if e.file_type().is_file() {
            total += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    Some(total)
}

/// Persist one player build. Size regressions are checked against previous successful
/// builds of the same target.
pub fn record_build(db: &Db, idea: Option<&str>, target: &str, output: Option<&Path>, duration_s: f64, ok: bool) -> Result<Option<Regression>> {
    let size = if ok { output.and_then(output_size).map(|s| s as i64) } else { None };
    let reg = match size {
        Some(cur) => {
            let prev: Vec<f64> = db.with(|c| {
                let mut st = c.prepare("SELECT size_bytes FROM builds WHERE target=?1 AND ok=1 AND size_bytes>0 ORDER BY id DESC LIMIT ?2")?;
                let r = st.query_map(params![target, BASELINE_RUNS as i64], |r| r.get::<_, i64>(0).map(|v| v as f64))?;
                r.collect()
            })?;
            regression(&prev, cur as f64)
        }
        None => None,
    };
    let alert = reg.as_ref().map(|r| {
        format!("{target} build is {} — {:.0}% larger than the median of the last {} builds ({})", fmt_bytes(r.current), r.percent, r.samples, fmt_bytes(r.baseline))
    });
    db.with(|c| {
        c.execute(
            "INSERT INTO builds(ts_ms,idea_id,target,output,size_bytes,duration_s,ok,alert) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![now_ms(), idea, target, output.map(|p| p.to_string_lossy().into_owned()), size, duration_s, ok, alert],
        )
        .map(|_| ())
    })?;
    Ok(reg)
}

pub fn fmt_bytes(b: f64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{v:.0} {}", U[i]) } else { format!("{v:.1} {}", U[i]) }
}

/// Last `limit` runs per scene, oldest first within each scene; scenes ordered by latest run.
pub fn perf_history(db: &Db, limit: usize) -> Result<Vec<(String, Vec<PerfRun>)>> {
    let all: Vec<PerfRun> = db.with(|c| {
        let mut st = c.prepare("SELECT id,ts_ms,idea_id,scene,frames,p50_ms,p95_ms,p99_ms,gc_alloc_bytes,draw_calls,pass,alert FROM perf_runs ORDER BY id DESC LIMIT 5000")?;
        let r = st.query_map([], |r| {
            Ok(PerfRun {
                id: r.get(0)?,
                ts_ms: r.get(1)?,
                idea_id: r.get(2)?,
                scene: r.get(3)?,
                frames: r.get(4)?,
                p50_ms: r.get(5)?,
                p95_ms: r.get(6)?,
                p99_ms: r.get(7)?,
                gc_alloc_bytes: r.get(8)?,
                draw_calls: r.get(9)?,
                pass: r.get(10)?,
                alert: r.get(11)?,
            })
        })?;
        r.collect()
    })?;
    Ok(group_newest_first(all, |r| r.scene.clone(), limit))
}

/// Last `limit` builds per target, oldest first within each target.
pub fn build_history(db: &Db, limit: usize) -> Result<Vec<(String, Vec<BuildRun>)>> {
    let all: Vec<BuildRun> = db.with(|c| {
        let mut st = c.prepare("SELECT id,ts_ms,idea_id,target,output,size_bytes,duration_s,ok,alert FROM builds ORDER BY id DESC LIMIT 5000")?;
        let r = st.query_map([], |r| {
            Ok(BuildRun {
                id: r.get(0)?,
                ts_ms: r.get(1)?,
                idea_id: r.get(2)?,
                target: r.get(3)?,
                output: r.get(4)?,
                size_bytes: r.get(5)?,
                duration_s: r.get(6)?,
                ok: r.get(7)?,
                alert: r.get(8)?,
            })
        })?;
        r.collect()
    })?;
    Ok(group_newest_first(all, |r| r.target.clone(), limit))
}

fn group_newest_first<T>(newest_first: Vec<T>, key: impl Fn(&T) -> String, limit: usize) -> Vec<(String, Vec<T>)> {
    let mut groups: Vec<(String, Vec<T>)> = vec![];
    for r in newest_first {
        let k = key(&r);
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, v)) => {
                if v.len() < limit {
                    v.push(r);
                }
            }
            None => groups.push((k, vec![r])),
        }
    }
    for (_, v) in &mut groups {
        v.reverse();
    }
    groups
}

/// Where the alert poller has read up to (row ids of `perf_runs` / `builds`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AlertCursor {
    pub perf: i64,
    pub build: i64,
}

impl AlertCursor {
    /// Start after everything already recorded (old alerts are not re-announced).
    pub fn current(db: &Db) -> Self {
        let max = |t: &str| db.with(|c| c.query_row(&format!("SELECT COALESCE(MAX(id),0) FROM {t}"), [], |r| r.get::<_, i64>(0)).optional()).ok().flatten().unwrap_or(0);
        Self { perf: max("perf_runs"), build: max("builds") }
    }
}

/// Alerts recorded since `cursor` (advanced past them), oldest first.
pub fn new_alerts(db: &Db, cursor: &mut AlertCursor) -> Vec<String> {
    let mut out = vec![];
    for (table, at) in [("perf_runs", &mut cursor.perf), ("builds", &mut cursor.build)] {
        let rows: Vec<(i64, Option<String>)> = db
            .with(|c| {
                let mut st = c.prepare(&format!("SELECT id,alert FROM {table} WHERE id>?1 ORDER BY id"))?;
                let r = st.query_map([*at], |r| Ok((r.get(0)?, r.get(1)?)))?;
                r.collect()
            })
            .unwrap_or_default();
        for (id, alert) in rows {
            *at = id;
            out.extend(alert);
        }
    }
    out
}

/// The newest `n` stored alerts from both tables: (ts_ms, text), newest first.
pub fn recent_alerts(db: &Db, n: usize) -> Result<Vec<(i64, String)>> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT ts_ms,alert FROM (SELECT ts_ms,alert FROM perf_runs WHERE alert IS NOT NULL UNION ALL SELECT ts_ms,alert FROM builds WHERE alert IS NOT NULL) ORDER BY ts_ms DESC LIMIT ?1",
        )?;
        let r = st.query_map([n as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
        r.collect()
    })
}

/// Bar heights in 0..=1 for a sparkline (relative to the series max; missing values → 0).
pub fn sparkline(values: &[Option<f64>]) -> Vec<f64> {
    let max = values.iter().flatten().copied().fold(0.0_f64, f64::max);
    values.iter().map(|v| match v { Some(x) if max > 0.0 => (x / max).clamp(0.0, 1.0), _ => 0.0 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn median_odd_even_and_empty() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[f64::NAN, 5.0]), Some(5.0));
    }

    #[test]
    fn regression_rule() {
        // baseline median of [10, 11, 9, 10, 12] = 10
        let prev = [10.0, 11.0, 9.0, 10.0, 12.0];
        assert_eq!(regression(&prev, 11.0), None, "exactly +10% is not a regression");
        assert_eq!(regression(&prev, 10.9), None);
        let r = regression(&prev, 11.5).expect("+15% regresses");
        assert_eq!(r.baseline, 10.0);
        assert!((r.percent - 15.0).abs() < 1e-9);
        assert_eq!(r.samples, 5);
        // only the 5 newest previous runs count: an old slow run is ignored
        assert_eq!(regression(&[10.0, 10.0, 10.0, 10.0, 10.0, 100.0, 100.0], 10.5), None);
        assert!(regression(&[10.0, 10.0, 10.0, 10.0, 10.0, 1.0, 1.0], 11.5).is_some());
        // too little history → no verdict
        assert_eq!(regression(&[10.0, 10.0], 50.0), None);
        assert!(regression(&[10.0, 10.0, 10.0], 50.0).is_some());
        // zero/invalid samples don't count towards the baseline
        assert_eq!(regression(&[0.0, f64::NAN, 10.0, 10.0], 50.0), None);
        // improvements never alert
        assert_eq!(regression(&prev, 5.0), None);
    }

    fn capture(p95: f64, frames: i64, scene: Option<&str>) -> Value {
        json!({
            "frames": frames,
            "scenePath": scene,
            "frameTimeMs": {"avg": p95 * 0.8, "p50": p95 * 0.7, "p95": p95, "p99": p95 * 1.2, "max": p95 * 2.0},
            "drawCalls": {"avg": 120.0, "max": 150.0},
            "gcAllocBytesPerFrame": {"avg": 0, "max": 0, "available": false},
        })
    }

    #[test]
    fn profiler_runs_persist_and_alert_per_scene() {
        let db = Db::open_in_memory().unwrap();
        let pass = json!({"pass": true});
        for p95 in [10.0, 10.2, 9.8, 10.1] {
            assert_eq!(record_profiler_run(&db, Some("idea-1"), &capture(p95, 300, Some("Assets/Main.unity")), &pass).unwrap(), None);
        }
        // a different scene has its own baseline (none yet)
        assert_eq!(record_profiler_run(&db, None, &capture(30.0, 300, None), &json!({"pass": false})).unwrap(), None);
        // 0-frame captures are stored but neither compared nor used as baseline
        assert_eq!(record_profiler_run(&db, None, &capture(99.0, 0, Some("Assets/Main.unity")), &pass).unwrap(), None);
        let mut cursor = AlertCursor::default();
        assert!(new_alerts(&db, &mut cursor).is_empty());
        let r = record_profiler_run(&db, Some("idea-2"), &capture(12.0, 300, Some("Assets/Main.unity")), &json!({"pass": true})).unwrap().unwrap();
        assert!((r.baseline - 10.05).abs() < 1e-9, "{r:?}");
        let alerts = new_alerts(&db, &mut cursor);
        assert_eq!(alerts.len(), 1);
        assert!(alerts[0].starts_with("Assets/Main.unity: frame time p95 12.00 ms is 19% above"), "{}", alerts[0]);
        assert!(new_alerts(&db, &mut cursor).is_empty(), "cursor advanced");
        assert_eq!(AlertCursor::current(&db), cursor);
        let recent = recent_alerts(&db, 5).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].1, alerts[0]);

        let hist = perf_history(&db, 3).unwrap();
        assert_eq!(hist[0].0, "Assets/Main.unity", "most recently run scene first");
        let p95s: Vec<Option<f64>> = hist[0].1.iter().map(|r| r.p95_ms).collect();
        assert_eq!(p95s, vec![Some(10.1), None, Some(12.0)], "last 3, oldest first");
        assert_eq!(hist[1].0, OPEN_SCENE);
        assert!(!hist[1].1[0].pass);
        let last = hist[0].1.last().unwrap();
        assert_eq!(last.draw_calls, Some(120.0));
        assert_eq!(last.gc_alloc_bytes, None, "unavailable counter is not stored as 0");
        assert_eq!(last.idea_id.as_deref(), Some("idea-2"));
    }

    #[test]
    fn builds_record_size_and_alert_on_growth() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("Builds");
        std::fs::create_dir_all(out.join("Game_Data")).unwrap();
        std::fs::write(out.join("Game.exe"), vec![0u8; 1000]).unwrap();
        std::fs::write(out.join("Game_Data/level0"), vec![0u8; 9000]).unwrap();
        assert_eq!(output_size(&out.join("Game.exe")), Some(10_000), "file output → its folder");
        assert_eq!(output_size(&out), Some(10_000));
        assert_eq!(output_size(&dir.path().join("missing/Game.exe")), None);

        let db = Db::open_in_memory().unwrap();
        for _ in 0..3 {
            assert_eq!(record_build(&db, None, "windows64", Some(&out.join("Game.exe")), 42.0, true).unwrap(), None);
        }
        // failed builds record no size and never alert
        assert_eq!(record_build(&db, None, "windows64", None, 3.0, false).unwrap(), None);
        // another target has its own history
        assert_eq!(record_build(&db, None, "macos", Some(&out), 40.0, true).unwrap(), None);
        std::fs::write(out.join("Game_Data/level1"), vec![0u8; 1500]).unwrap(); // +15%
        let r = record_build(&db, Some("idea-3"), "windows64", Some(&out.join("Game.exe")), 50.0, true).unwrap().unwrap();
        assert_eq!((r.baseline, r.current), (10_000.0, 11_500.0));
        let hist = build_history(&db, 10).unwrap();
        let win = &hist.iter().find(|(t, _)| t == "windows64").unwrap().1;
        assert_eq!(win.len(), 5);
        assert!(!win[3].ok && win[3].size_bytes.is_none());
        assert!(win[4].alert.as_deref().unwrap().contains("15% larger"), "{:?}", win[4].alert);
        assert_eq!(hist[0].0, "windows64", "most recent target first");
    }

    #[test]
    fn sparkline_and_bytes() {
        assert_eq!(sparkline(&[Some(5.0), None, Some(10.0)]), vec![0.5, 0.0, 1.0]);
        assert_eq!(sparkline(&[None, Some(0.0)]), vec![0.0, 0.0]);
        assert_eq!(fmt_bytes(512.0), "512 B");
        assert_eq!(fmt_bytes(1536.0), "1.5 KB");
        assert_eq!(fmt_bytes(3.0 * 1024.0 * 1024.0 * 1024.0), "3.0 GB");
    }
}
