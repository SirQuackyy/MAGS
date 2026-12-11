//! Tutorial funnel: per-step reach / completion / time / retries from the TutorialRunner's step
//! events, for one session (an AI "new player" test or a human playtest) and across sessions.
//!
//! The runtime logs `[StudioTutorial] {json}` lines in the Editor and development builds; the
//! bridge recorder (`input_record`, ≥ 0.7.0) keeps them in `log.json` → `tutorial: [{t, …}]`
//! with `t` = seconds since the recording started (the same clock as screenshots and the AI
//! playtester's `atSec`). Steps that exceed the thresholds become backlog items.

use super::plan::{format_trigger, TutorialPlan};
use crate::db::{BacklogItem, BacklogStatus};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Prefix of the runtime's Debug.Log lines (TutorialRunner.cs `LogPrefix`).
pub const LOG_PREFIX: &str = "[StudioTutorial] ";

/// One TutorialRunner event.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepEvent {
    /// Seconds since the recording started.
    pub t: f64,
    /// run_start | step_start | step_progress | step_retry | step_complete | step_skip | run_complete | run_abort
    pub e: String,
    pub id: String,
    /// Step index (-1 for run events).
    pub i: i64,
    pub n: u32,
    pub need: u32,
    pub reason: String,
    /// Seconds the runner measured for the step (game time, pauses excluded).
    pub sec: f64,
    pub seq: String,
}

/// Events from a `log.json` (`tutorial` array; also accepts raw `message` lines with the prefix).
pub fn events_from_log(log: &Value) -> Vec<StepEvent> {
    let mut out: Vec<StepEvent> = vec![];
    for item in log["tutorial"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let mut v = item.clone();
        if let Some(msg) = item["message"].as_str() {
            match parse_line(msg) {
                Some(mut e) => {
                    e.t = item["t"].as_f64().unwrap_or(e.t);
                    out.push(e);
                    continue;
                }
                None => continue,
            }
        }
        if v["i"].is_null() {
            v["i"] = Value::from(-1);
        }
        if let Ok(e) = serde_json::from_value::<StepEvent>(v) {
            if !e.e.is_empty() {
                out.push(e);
            }
        }
    }
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    out
}

/// `[StudioTutorial] {"e":"step_start",…}` → event (time from the payload's `t`, if any).
pub fn parse_line(line: &str) -> Option<StepEvent> {
    let json = line.trim().strip_prefix(LOG_PREFIX.trim_end())?.trim();
    let mut v: Value = serde_json::from_str(json).ok()?;
    if v["i"].is_null() {
        v["i"] = Value::from(-1);
    }
    serde_json::from_value(v).ok().filter(|e: &StepEvent| !e.e.is_empty())
}

/// `[tutorial]` thresholds in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FunnelThresholds {
    /// A step is slow when it takes longer than `expected × slow_factor` …
    pub slow_factor: f64,
    /// … and at least this many seconds.
    pub min_flag_seconds: f64,
    /// More retries than this flags the step.
    pub max_retries: u32,
}

impl Default for FunnelThresholds {
    fn default() -> Self {
        Self { slow_factor: 2.0, min_flag_seconds: 20.0, max_retries: 3 }
    }
}

impl FunnelThresholds {
    pub fn limit(&self, expected: u32) -> f64 {
        let f = if self.slow_factor.is_finite() && self.slow_factor >= 1.0 { self.slow_factor } else { 2.0 };
        (f64::from(expected.max(1)) * f).max(self.min_flag_seconds.max(0.0))
    }
}

/// A note (AI playtester finding, console error) at a recording time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub at_sec: f64,
    /// confusing | soft-lock | bug | error
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepFunnel {
    pub id: String,
    pub title: String,
    pub index: usize,
    pub expected_seconds: u32,
    pub reached: bool,
    pub completed: bool,
    pub skipped: bool,
    /// Recording time the step started / ended (end = completion, skip, the next step or the end of the recording).
    pub start_t: Option<f64>,
    pub end_t: Option<f64>,
    /// Time to complete (runner's game-time measure when present), or time spent before the session ended.
    pub seconds: Option<f64>,
    pub retries: u32,
    /// Best progress `n / need` for action triggers.
    pub progress: (u32, u32),
    pub notes: Vec<Note>,
    /// Why the step is flagged (empty = fine).
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFunnel {
    /// Recording name (`Tests/Replays/<name>`).
    pub session: String,
    pub rel_dir: String,
    pub started: bool,
    pub completed: bool,
    pub skipped_all: bool,
    pub duration_s: f64,
    pub steps: Vec<StepFunnel>,
}

impl SessionFunnel {
    pub fn flagged(&self) -> impl Iterator<Item = &StepFunnel> {
        self.steps.iter().filter(|s| !s.flags.is_empty())
    }
}

/// Funnel of one session. `duration_s`: recording length (a step still open at the end ran
/// until then). `notes`: findings with times, attached to the step active at that time.
pub fn session_funnel(plan: &TutorialPlan, events: &[StepEvent], session: &str, rel_dir: &str, duration_s: f64, notes: &[Note], th: &FunnelThresholds) -> SessionFunnel {
    let mut f = SessionFunnel { session: session.to_owned(), rel_dir: rel_dir.to_owned(), duration_s, ..Default::default() };
    f.steps = plan
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| StepFunnel { id: s.id.clone(), title: s.title.clone(), index: i, expected_seconds: s.expected_seconds, ..Default::default() })
        .collect();
    let find = |steps: &[StepFunnel], ev: &StepEvent| -> Option<usize> {
        steps.iter().position(|s| s.id == ev.id).or_else(|| usize::try_from(ev.i).ok().filter(|i| *i < steps.len()))
    };
    // only the last run in the recording counts (replays restart the tutorial)
    let start_ix = events.iter().rposition(|e| e.e == "run_start").unwrap_or(0);
    let mut current: Option<usize> = None;
    for ev in &events[start_ix.min(events.len())..] {
        match ev.e.as_str() {
            "run_start" => f.started = true,
            "step_start" => {
                f.started = true;
                if let Some(c) = current.take() {
                    let s = &mut f.steps[c];
                    if s.end_t.is_none() {
                        s.end_t = Some(ev.t);
                    }
                }
                if let Some(ix) = find(&f.steps, ev) {
                    let s = &mut f.steps[ix];
                    if s.reached {
                        s.retries += 1; // started again (replay / restart)
                    } else {
                        s.reached = true;
                        s.start_t = Some(ev.t);
                    }
                    s.end_t = None;
                    current = Some(ix);
                }
            }
            "step_progress" => {
                if let Some(ix) = find(&f.steps, ev) {
                    let s = &mut f.steps[ix];
                    if ev.n >= s.progress.0 {
                        s.progress = (ev.n, ev.need.max(ev.n));
                    }
                }
            }
            "step_retry" => {
                if let Some(ix) = find(&f.steps, ev) {
                    f.steps[ix].retries += 1;
                    if !ev.reason.is_empty() {
                        f.steps[ix].notes.push(Note { at_sec: ev.t, kind: "retry".into(), text: ev.reason.clone() });
                    }
                }
            }
            "step_complete" | "step_skip" => {
                if let Some(ix) = find(&f.steps, ev) {
                    let s = &mut f.steps[ix];
                    if !s.reached {
                        s.reached = true;
                        s.start_t = Some(ev.t - ev.sec.max(0.0));
                    }
                    if ev.e == "step_complete" {
                        s.completed = true;
                    } else {
                        s.skipped = true;
                    }
                    s.end_t = Some(ev.t);
                    s.seconds = Some(if ev.sec > 0.0 { ev.sec } else { (ev.t - s.start_t.unwrap_or(ev.t)).max(0.0) });
                    if current == Some(ix) {
                        current = None;
                    }
                }
            }
            "run_complete" => {
                f.completed = true;
                f.skipped_all = ev.reason == "skipped";
            }
            _ => {}
        }
    }
    // a step still open when the recording ended
    if let Some(c) = current {
        let s = &mut f.steps[c];
        if !s.completed && !s.skipped {
            s.end_t = Some(duration_s.max(s.start_t.unwrap_or(0.0)));
            s.seconds = Some((duration_s - s.start_t.unwrap_or(duration_s)).max(0.0));
        }
    }
    for n in notes {
        if let Some(s) = f.steps.iter_mut().find(|s| s.start_t.is_some_and(|a| n.at_sec >= a - 0.5) && s.end_t.is_none_or(|b| n.at_sec <= b + 0.5)) {
            s.notes.push(n.clone());
        }
    }
    for s in &mut f.steps {
        flag_step(s, th);
    }
    f
}

fn flag_step(s: &mut StepFunnel, th: &FunnelThresholds) {
    s.flags.clear();
    if !s.reached || s.skipped {
        return;
    }
    let limit = th.limit(s.expected_seconds);
    let secs = s.seconds.unwrap_or(0.0);
    if !s.completed {
        s.flags.push(format!("never completed (stuck for {secs:.0} s)"));
    } else if secs > limit {
        s.flags.push(format!("took {secs:.0} s (expected ≤ {} s)", s.expected_seconds));
    }
    if s.retries > th.max_retries {
        s.flags.push(format!("{} retries", s.retries));
    }
    if s.notes.iter().any(|n| n.kind == "confusing" || n.kind == "soft-lock") && s.flags.is_empty() {
        s.flags.push("the tester was confused here".into());
    }
}

/// Per-step aggregate across sessions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepAggregate {
    pub id: String,
    pub title: String,
    pub expected_seconds: u32,
    pub sessions: usize,
    pub reached: usize,
    pub completed: usize,
    pub skipped: usize,
    pub median_seconds: Option<f64>,
    pub max_seconds: Option<f64>,
    pub retries: u32,
    pub flagged: usize,
}

impl StepAggregate {
    pub fn completion_rate(&self) -> f64 {
        if self.reached == 0 {
            0.0
        } else {
            self.completed as f64 / self.reached as f64
        }
    }
}

pub fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    Some(if v.len().is_multiple_of(2) { (v[m - 1] + v[m]) / 2.0 } else { v[m] })
}

/// Aggregate sessions (only those where the tutorial started count).
pub fn aggregate(plan: &TutorialPlan, sessions: &[SessionFunnel]) -> Vec<StepAggregate> {
    let started: Vec<&SessionFunnel> = sessions.iter().filter(|s| s.started).collect();
    plan.steps
        .iter()
        .map(|p| {
            let mut a = StepAggregate { id: p.id.clone(), title: p.title.clone(), expected_seconds: p.expected_seconds, sessions: started.len(), ..Default::default() };
            let mut times = vec![];
            for s in &started {
                let Some(st) = s.steps.iter().find(|x| x.id == p.id) else { continue };
                a.reached += usize::from(st.reached);
                a.completed += usize::from(st.completed);
                a.skipped += usize::from(st.skipped);
                a.retries += st.retries;
                a.flagged += usize::from(!st.flags.is_empty());
                if st.completed {
                    if let Some(t) = st.seconds {
                        times.push(t);
                    }
                }
            }
            a.max_seconds = times.iter().copied().fold(None, |m: Option<f64>, t| Some(m.map_or(t, |x| x.max(t))));
            a.median_seconds = median(&mut times);
            a
        })
        .collect()
}

/// Marker in tutorial backlog prompts: one open item per step at a time.
pub fn step_marker(id: &str) -> String {
    format!("[tutorial-step:{id}]")
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepIssueDraft {
    pub prompt: String,
    pub labels: Vec<String>,
    pub refs: Vec<PathBuf>,
    pub priority: i64,
}

/// Flagged steps → backlog items (skips steps that already have an open item).
/// `shot_near(t)`: absolute path of the recording's screenshot nearest `t`, if any.
pub fn backlog_drafts(f: &SessionFunnel, plan: &TutorialPlan, open: &[BacklogItem], shot_near: &dyn Fn(f64) -> Option<PathBuf>) -> Vec<StepIssueDraft> {
    let open_marker = |m: &str| open.iter().any(|i| matches!(i.status, BacklogStatus::Queued | BacklogStatus::Running) && i.prompt.contains(m));
    let mut out = vec![];
    for s in f.flagged() {
        let marker = step_marker(&s.id);
        if open_marker(&marker) {
            continue;
        }
        let Some(p) = plan.step(&s.id) else { continue };
        let observed: Vec<String> = s.notes.iter().filter(|n| n.kind != "retry").take(3).map(|n| format!("\"{}\"", n.text.trim())).collect();
        let mut prompt = format!("Tutorial step {} '{}' {}", s.index + 1, s.title, s.flags.join("; "));
        if !observed.is_empty() {
            prompt += &format!("; the tester noted: {}", observed.join(", "));
        }
        prompt += &format!(" {marker}\n\n");
        prompt += &format!("Prompt: \"{}\" (trigger {}, expected ≈ {} s{})\n", p.prompt, format_trigger(&p.trigger), p.expected_seconds, if p.practice_area.is_empty() { String::new() } else { format!(", practice area: {}", p.practice_area) });
        let at = s.start_t.unwrap_or(0.0);
        prompt += &format!(
            "Session: {} — the step ran from t≈{at:.1} s to t≈{:.1} s; replay `{}/replay.json` with unity_input_replay to watch it.\n\n",
            f.session,
            s.end_t.unwrap_or(f.duration_s),
            f.rel_dir
        );
        prompt += "Make the step easier to understand: clearer prompt text or a visual cue near the goal, a safer practice area, a hint, or a simpler trigger \
(Design/tutorial/plan.json → Tutorial tab › Build). If the cause is in gameplay code (the action does nothing, the marker is unreachable), fix that instead. \
Then run Tutorial › Test with AI again.";
        let shot = shot_near(s.end_t.unwrap_or(at)).into_iter().collect();
        out.push(StepIssueDraft { prompt, labels: vec!["tutorial".into(), "ux".into(), "playtest".into()], refs: shot, priority: if s.completed { 3 } else { 2 } });
    }
    out
}

/// `tutorial.md` next to an AI playtest report (or for a recording).
pub fn report_markdown(plan: &TutorialPlan, f: &SessionFunnel, th: &FunnelThresholds) -> String {
    let mut s = format!("# Tutorial funnel — {}\n\n", f.session);
    s += &format!(
        "- **Tutorial:** {} ({} steps) — {}\n- **Recording:** `{}/replay.json` · {:.1} s\n\n",
        plan.title,
        plan.steps.len(),
        if !f.started {
            "did not start (check auto-start / force start, and that the bridge is ≥ 0.7.0)".to_owned()
        } else if f.completed {
            if f.skipped_all { "skipped".to_owned() } else { "completed".to_owned() }
        } else {
            "not finished".to_owned()
        },
        f.rel_dir,
        f.duration_s
    );
    s += "| # | Step | Reached | Done | Time | Expected | Retries | Flags |\n|---|---|---|---|---|---|---|---|\n";
    for st in &f.steps {
        s += &format!(
            "| {} | {} | {} | {} | {} | ≤ {:.0} s | {} | {} |\n",
            st.index + 1,
            st.title.replace('|', "/"),
            if st.reached { "✓" } else { "—" },
            if st.completed {
                "✓"
            } else if st.skipped {
                "skipped"
            } else {
                "—"
            },
            st.seconds.map(|t| format!("{t:.1} s")).unwrap_or_else(|| "—".into()),
            th.limit(st.expected_seconds),
            st.retries,
            if st.flags.is_empty() { String::new() } else { st.flags.join("; ").replace('|', "/") }
        );
    }
    let noted: Vec<&StepFunnel> = f.steps.iter().filter(|x| !x.notes.is_empty()).collect();
    if !noted.is_empty() {
        s += "\n## Notes per step\n\n";
        for st in noted {
            s += &format!("### {}. {}\n\n", st.index + 1, st.title);
            for n in &st.notes {
                s += &format!("- t≈{:.1} s [{}] {}\n", n.at_sec, n.kind, n.text.trim());
            }
            s += "\n";
        }
    }
    s
}

/// Funnel of a recording folder (`Tests/Replays/<name>`): reads `log.json`. `None` when the
/// recording has no tutorial events.
pub fn recording_funnel(root: &Path, rel_dir: &str, name: &str, duration_s: f64, plan: &TutorialPlan, notes: &[Note], th: &FunnelThresholds) -> Option<SessionFunnel> {
    let log: Value = serde_json::from_str(&std::fs::read_to_string(root.join(rel_dir).join("log.json")).ok()?).ok()?;
    let events = events_from_log(&log);
    if events.is_empty() {
        return None;
    }
    let duration = log["durationS"].as_f64().unwrap_or(duration_s).max(duration_s);
    Some(session_funnel(plan, &events, name, rel_dir, duration, notes, th))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tutorial::plan::{parse_trigger, StepPlan};

    fn plan() -> TutorialPlan {
        let st = |id: &str, title: &str, trig: &str, exp: u32| StepPlan { id: id.into(), title: title.into(), prompt: format!("do {id}"), trigger: parse_trigger(trig).unwrap(), expected_seconds: exp, ..Default::default() };
        TutorialPlan {
            title: "Basics".into(),
            steps: vec![st("move", "Move", "action:Move", 10), st("jump", "Jump", "action:Jump", 10), st("double_jump", "Double jump", "action:Jump x2", 20), st("exit", "Reach the exit", "marker:exit", 30)],
            ..Default::default()
        }
    }

    fn ev(t: f64, e: &str, id: &str, i: i64) -> StepEvent {
        StepEvent { t, e: e.into(), id: id.into(), i, ..Default::default() }
    }

    fn synthetic() -> Vec<StepEvent> {
        vec![
            ev(0.5, "run_start", "", -1),
            ev(0.6, "step_start", "move", 0),
            StepEvent { sec: 4.0, ..ev(4.6, "step_complete", "move", 0) },
            ev(4.7, "step_start", "jump", 1),
            StepEvent { sec: 2.0, ..ev(6.7, "step_complete", "jump", 1) },
            ev(6.8, "step_start", "double_jump", 2),
            StepEvent { n: 1, need: 2, ..ev(20.0, "step_progress", "double_jump", 2) },
            StepEvent { reason: "fell off".into(), ..ev(40.0, "step_retry", "double_jump", 2) },
            StepEvent { sec: 95.0, ..ev(101.8, "step_complete", "double_jump", 2) },
            ev(101.9, "step_start", "exit", 3),
        ]
    }

    #[test]
    fn log_events_parse_both_shapes() {
        let log = serde_json::json!({ "tutorial": [
            {"t": 2.0, "e": "step_start", "id": "move", "i": 0, "seq": "basics"},
            {"t": 3.5, "message": "[StudioTutorial] {\"e\":\"step_complete\",\"id\":\"move\",\"i\":0,\"sec\":1.5}"},
            {"t": 1.0, "e": "run_start"},
            {"t": 4.0, "message": "unrelated line"},
            {"t": 5.0}
        ]});
        let e = events_from_log(&log);
        assert_eq!(e.iter().map(|x| (x.t, x.e.as_str())).collect::<Vec<_>>(), vec![(1.0, "run_start"), (2.0, "step_start"), (3.5, "step_complete")]);
        assert_eq!(e[0].i, -1);
        assert_eq!(e[2].sec, 1.5);
        assert!(events_from_log(&serde_json::json!({"errors": []})).is_empty());
        let l = parse_line("[StudioTutorial] {\"e\":\"run_complete\",\"reason\":\"skipped\"}").unwrap();
        assert_eq!((l.e.as_str(), l.reason.as_str(), l.i), ("run_complete", "skipped", -1));
        assert!(parse_line("[Studio] other").is_none());
    }

    #[test]
    fn funnel_from_synthetic_step_events() {
        let th = FunnelThresholds::default();
        let notes = vec![
            Note { at_sec: 30.0, kind: "confusing".into(), text: "didn't notice the prompt".into() },
            Note { at_sec: 103.0, kind: "soft-lock".into(), text: "the exit door is behind a wall".into() },
            Note { at_sec: 2.0, kind: "bug".into(), text: "footstep sound loops".into() },
        ];
        let f = session_funnel(&plan(), &synthetic(), "ai-20261211", "Tests/Replays/ai-20261211", 180.0, &notes, &th);
        assert!(f.started && !f.completed);
        let s = &f.steps;
        assert!(s[0].completed && s[0].flags.is_empty());
        assert_eq!(s[0].seconds, Some(4.0));
        assert_eq!(s[0].notes.len(), 1, "a note inside the move step's window");
        assert_eq!(s[1].seconds, Some(2.0));
        assert!(s[2].completed);
        assert_eq!(s[2].seconds, Some(95.0));
        assert_eq!(s[2].retries, 1);
        assert_eq!(s[2].progress, (1, 2));
        assert_eq!(s[2].flags, vec!["took 95 s (expected ≤ 20 s)"]);
        assert!(s[2].notes.iter().any(|n| n.text == "didn't notice the prompt"));
        assert!(s[3].reached && !s[3].completed);
        assert_eq!(s[3].end_t, Some(180.0));
        assert_eq!(s[3].seconds.map(|x| x.round()), Some(78.0));
        assert_eq!(s[3].flags, vec!["never completed (stuck for 78 s)"]);
        assert_eq!(f.flagged().count(), 2);

        // limit = max(expected × factor, min)
        assert_eq!(th.limit(5), 20.0);
        assert_eq!(th.limit(20), 40.0);
        let strict = FunnelThresholds { slow_factor: 1.0, min_flag_seconds: 0.0, max_retries: 0 };
        let f2 = session_funnel(&plan(), &synthetic(), "x", "Tests/Replays/x", 180.0, &[], &strict);
        assert_eq!(f2.steps[2].flags, vec!["took 95 s (expected ≤ 20 s)", "1 retries"]);
        // only the last run counts when the tutorial restarted
        let mut again = synthetic();
        again.push(ev(150.0, "run_start", "", -1));
        again.push(ev(150.1, "step_start", "move", 0));
        let f3 = session_funnel(&plan(), &again, "x", "Tests/Replays/x", 160.0, &[], &th);
        assert!(f3.steps[0].reached && !f3.steps[0].completed && !f3.steps[1].reached);
        // events without ids fall back to the index; completion without a start still counts
        let f4 = session_funnel(&plan(), &[StepEvent { sec: 3.0, ..ev(5.0, "step_complete", "", 0) }, ev(6.0, "run_complete", "", -1)], "x", "d", 6.0, &[], &th);
        assert!(f4.completed && f4.steps[0].completed && f4.steps[0].start_t == Some(2.0));
        // no events → nothing reached, nothing flagged
        let f5 = session_funnel(&plan(), &[], "x", "d", 60.0, &notes, &th);
        assert!(!f5.started && f5.flagged().count() == 0 && f5.steps.iter().all(|s| s.notes.is_empty()));
    }

    #[test]
    fn aggregate_across_sessions() {
        let th = FunnelThresholds::default();
        let a = session_funnel(&plan(), &synthetic(), "a", "d", 180.0, &[], &th);
        let mut fast = synthetic();
        fast.retain(|e| e.t < 101.0 || e.e == "step_start");
        fast.push(StepEvent { sec: 9.0, ..ev(102.0, "step_complete", "double_jump", 2) });
        let b = session_funnel(&plan(), &fast, "b", "d", 200.0, &[], &th);
        let none = session_funnel(&plan(), &[], "c", "d", 10.0, &[], &th);
        let agg = aggregate(&plan(), &[a, b, none]);
        assert_eq!(agg[0].sessions, 2, "sessions where the tutorial never started are ignored");
        assert_eq!(agg[0].completed, 2);
        assert_eq!(agg[2].median_seconds, Some(52.0));
        assert_eq!(agg[2].max_seconds, Some(95.0));
        assert_eq!(agg[2].flagged, 1);
        assert_eq!(agg[3].reached, 2);
        assert_eq!(agg[3].completion_rate(), 0.0);
        assert_eq!(agg[0].completion_rate(), 1.0);
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
    }

    #[test]
    fn thresholds_become_backlog_items() {
        let th = FunnelThresholds::default();
        let notes = vec![Note { at_sec: 30.0, kind: "confusing".into(), text: "didn't notice the prompt".into() }];
        let f = session_funnel(&plan(), &synthetic(), "ai-1", "Tests/Replays/ai-1", 180.0, &notes, &th);
        let shot = |t: f64| Some(PathBuf::from(format!("/p/shot_{t:.0}.png")));
        let d = backlog_drafts(&f, &plan(), &[], &shot);
        assert_eq!(d.len(), 2);
        assert!(d[0].prompt.starts_with("Tutorial step 3 'Double jump' took 95 s (expected ≤ 20 s); the tester noted: \"didn't notice the prompt\" [tutorial-step:double_jump]"), "{}", d[0].prompt);
        assert!(d[0].prompt.contains("trigger action:Jump x2"));
        assert!(d[0].prompt.contains("replay `Tests/Replays/ai-1/replay.json`"));
        assert_eq!(d[0].refs, vec![PathBuf::from("/p/shot_102.png")]);
        assert_eq!(d[0].priority, 3);
        assert!(d[1].prompt.starts_with("Tutorial step 4 'Reach the exit' never completed"));
        assert_eq!(d[1].priority, 2);
        assert_eq!(d[0].labels, vec!["tutorial", "ux", "playtest"]);
        // an open item for the step suppresses a duplicate
        let open = vec![BacklogItem {
            id: 1,
            position: 1,
            prompt: format!("x {}", step_marker("exit")),
            labels: vec![],
            refs: vec![],
            priority: 2,
            status: BacklogStatus::Queued,
            idea_id: None,
            note: None,
            created_ms: 0,
            started_ms: None,
            finished_ms: None,
        }];
        let d = backlog_drafts(&f, &plan(), &open, &|_| None);
        assert_eq!(d.len(), 1);
        assert!(d[0].refs.is_empty());
        let md = report_markdown(&plan(), &f, &th);
        assert!(md.contains("| 3 | Double jump | ✓ | ✓ | 95.0 s | ≤ 40 s | 1 | took 95 s (expected ≤ 20 s) |"), "{md}");
        assert!(md.contains("not finished"));
        assert!(md.contains("t≈30.0 s [confusing] didn't notice the prompt"));
    }

    #[test]
    fn recording_funnel_reads_log_json() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("Tests/Replays/rec1");
        std::fs::create_dir_all(&dir).unwrap();
        let tut: Vec<Value> = synthetic().iter().map(|e| serde_json::to_value(e).unwrap()).collect();
        std::fs::write(dir.join("log.json"), serde_json::json!({"durationS": 190.0, "tutorial": tut}).to_string()).unwrap();
        let f = recording_funnel(d.path(), "Tests/Replays/rec1", "rec1", 10.0, &plan(), &[], &FunnelThresholds::default()).unwrap();
        assert_eq!(f.duration_s, 190.0);
        assert_eq!(f.steps[3].end_t, Some(190.0));
        std::fs::write(dir.join("log.json"), "{\"durationS\": 5}").unwrap();
        assert!(recording_funnel(d.path(), "Tests/Replays/rec1", "rec1", 10.0, &plan(), &[], &FunnelThresholds::default()).is_none());
    }
}
