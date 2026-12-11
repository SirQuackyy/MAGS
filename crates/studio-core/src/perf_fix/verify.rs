//! Verify loop: capture a baseline, then for each fix group apply → capture → keep the group only
//! if its target metric improved beyond the metric's noise threshold *and* frame time p95 did not
//! regress; otherwise revert it. Bridge-agnostic ([`Runner`]) so the decision logic is tested
//! with a fake.

use super::{CaptureDetail, EditorOp, Metric};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Editor fixes of one kind, applied and judged together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixGroup {
    pub op: EditorOp,
    pub targets: Vec<String>,
    /// Finding ids merged into this group.
    pub findings: Vec<String>,
}

/// Does the capturing / applying / reverting.
pub trait Runner: Send {
    fn capture(&mut self) -> BoxFut<'_, Result<CaptureDetail>>;
    /// Apply one group; returns the `applied` items (with previous values) for a revert.
    fn apply(&mut self, g: &FixGroup) -> BoxFut<'_, Result<Vec<Value>>>;
    fn revert(&mut self, items: &[Value]) -> BoxFut<'_, Result<()>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum Verdict {
    /// Improved by `pct` (fraction, 0.12 = 12%).
    Improved { pct: f64 },
    NoChange { pct: f64 },
    Regressed { pct: f64 },
    /// The metric's counter was unavailable in one of the captures.
    Unmeasured,
}

/// Frame-time p95 may get at most this much worse (fraction) for a group to be kept.
pub const P95_TOLERANCE: f64 = 0.05;

/// Relative improvement of `metric` from `before` to `after` (lower is better), judged against
/// the metric's noise; a group that improves its metric but makes frame p95 worse by more than
/// [`P95_TOLERANCE`] counts as a regression.
pub fn judge(before: &CaptureDetail, after: &CaptureDetail, metric: Metric) -> Verdict {
    let (Some(b), Some(a)) = (metric.value(before), metric.value(after)) else { return Verdict::Unmeasured };
    if b <= 0.0 {
        return if a <= 0.0 { Verdict::NoChange { pct: 0.0 } } else { Verdict::Regressed { pct: 1.0 } };
    }
    let pct = (b - a) / b;
    let p95_before = before.frame_time_ms.p95;
    let p95_after = after.frame_time_ms.p95;
    let p95_worse = p95_before > 0.0 && after.frames > 0 && (p95_after - p95_before) / p95_before > P95_TOLERANCE;
    if p95_worse && metric != Metric::FrameMs {
        return Verdict::Regressed { pct };
    }
    let noise = metric.noise();
    if pct >= noise {
        Verdict::Improved { pct }
    } else if pct <= -noise {
        Verdict::Regressed { pct }
    } else {
        Verdict::NoChange { pct }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupOutcome {
    pub op: EditorOp,
    pub metric: Metric,
    pub targets: usize,
    pub findings: Vec<String>,
    pub before: Option<f64>,
    pub after: Option<f64>,
    pub verdict: Verdict,
    pub kept: bool,
    /// Applied items (previous values) of kept groups — journaled for undo.
    pub items: Vec<Value>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReport {
    pub baseline: Option<CaptureDetail>,
    pub last: Option<CaptureDetail>,
    pub groups: Vec<GroupOutcome>,
}

impl VerifyReport {
    pub fn kept(&self) -> impl Iterator<Item = &GroupOutcome> {
        self.groups.iter().filter(|g| g.kept)
    }

    pub fn summary(&self) -> String {
        let kept = self.kept().count();
        let mut parts = vec![];
        for g in &self.groups {
            let v = match g.verdict {
                Verdict::Improved { pct } => format!("{:+.1}%", -pct * 100.0),
                Verdict::NoChange { pct } => format!("no change ({:+.1}%)", -pct * 100.0),
                Verdict::Regressed { pct } => format!("worse ({:+.1}%)", -pct * 100.0),
                Verdict::Unmeasured => "not measurable".into(),
            };
            parts.push(format!("{} → {} {}{}", g.op.as_str(), g.metric.label(), v, if g.kept { " ✓ kept" } else { " ✗ reverted" }));
        }
        format!("perf verify: kept {kept}/{} fix group(s) — {}", self.groups.len(), parts.join("; "))
    }
}

/// Capture baseline → for each group: apply, capture, keep or revert. A kept group's capture
/// becomes the next baseline so the next group is judged on its own effect.
pub async fn verify_loop<R: Runner>(runner: &mut R, groups: &[FixGroup]) -> Result<VerifyReport> {
    let mut baseline = runner.capture().await?;
    let mut report = VerifyReport { baseline: Some(baseline.clone()), ..Default::default() };
    for g in groups {
        let metric = g.op.metric();
        let mut out = GroupOutcome { op: g.op, metric, targets: g.targets.len(), findings: g.findings.clone(), before: metric.value(&baseline), after: None, verdict: Verdict::Unmeasured, kept: false, items: vec![], error: None };
        let items = match runner.apply(g).await {
            Ok(i) => i,
            Err(e) => {
                out.error = Some(format!("{e:#}"));
                report.groups.push(out);
                continue;
            }
        };
        let after = match runner.capture().await {
            Ok(c) => c,
            Err(e) => {
                // can't measure → don't keep an unverified change
                out.error = Some(format!("capture after the fix failed: {e:#}"));
                runner.revert(&items).await?;
                report.groups.push(out);
                continue;
            }
        };
        out.after = metric.value(&after);
        out.verdict = judge(&baseline, &after, metric);
        if matches!(out.verdict, Verdict::Improved { .. }) {
            out.kept = true;
            out.items = items;
            baseline = after.clone();
        } else {
            runner.revert(&items).await?;
        }
        report.last = Some(after);
        report.groups.push(out);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf_fix::{AvgMax, Dist};
    use serde_json::json;

    fn cap(frame_p50: f64, p95: f64, batches: f64) -> CaptureDetail {
        CaptureDetail { frames: 300, frame_time_ms: Dist { avg: frame_p50, p50: frame_p50, p95, p99: p95, max: p95 }, batches: Some(AvgMax { avg: batches, max: batches }), ..Default::default() }
    }

    #[test]
    fn judge_uses_noise_and_p95_guard() {
        let b = cap(10.0, 14.0, 400.0);
        assert!(matches!(judge(&b, &cap(10.0, 14.0, 300.0), Metric::Batches), Verdict::Improved { pct } if (pct - 0.25).abs() < 1e-9));
        assert!(matches!(judge(&b, &cap(10.0, 14.0, 398.0), Metric::Batches), Verdict::NoChange { .. }), "0.5% is noise for counters");
        assert!(matches!(judge(&b, &cap(10.0, 14.0, 420.0), Metric::Batches), Verdict::Regressed { .. }));
        assert!(matches!(judge(&b, &cap(10.0, 16.0, 300.0), Metric::Batches), Verdict::Regressed { .. }), "fewer batches but p95 got 14% worse");
        assert!(matches!(judge(&b, &cap(9.8, 14.0, 400.0), Metric::FrameMs), Verdict::NoChange { .. }), "2% is noise for timings");
        assert!(matches!(judge(&b, &cap(9.0, 14.0, 400.0), Metric::FrameMs), Verdict::Improved { .. }));
        assert_eq!(judge(&b, &cap(9.0, 14.0, 400.0), Metric::RenderMs), Verdict::Unmeasured);
    }

    /// Fake: each applied group changes batches/frame by a fixed amount; captures read state.
    struct Fake {
        batches: f64,
        frame: f64,
        effects: Vec<(EditorOp, f64, f64)>,
        applied: Vec<EditorOp>,
        reverted: Vec<EditorOp>,
        fail_apply: Option<EditorOp>,
        captures: usize,
    }

    impl Runner for Fake {
        fn capture(&mut self) -> BoxFut<'_, Result<CaptureDetail>> {
            self.captures += 1;
            let c = cap(self.frame, self.frame * 1.4, self.batches);
            Box::pin(async move { Ok(c) })
        }
        fn apply(&mut self, g: &FixGroup) -> BoxFut<'_, Result<Vec<Value>>> {
            let op = g.op;
            if self.fail_apply == Some(op) {
                return Box::pin(async move { anyhow::bail!("bridge said no") });
            }
            let (_, db, df) = self.effects.iter().copied().find(|e| e.0 == op).unwrap_or((op, 0.0, 0.0));
            self.batches += db;
            self.frame += df;
            self.applied.push(op);
            Box::pin(async move { Ok(vec![json!({"op": op.as_str(), "previous": db})]) })
        }
        fn revert(&mut self, items: &[Value]) -> BoxFut<'_, Result<()>> {
            for i in items {
                let op = EditorOp::parse(i["op"].as_str().unwrap()).unwrap();
                let (_, db, df) = self.effects.iter().copied().find(|e| e.0 == op).unwrap();
                self.batches -= db;
                self.frame -= df;
                self.reverted.push(op);
            }
            Box::pin(async move { Ok(()) })
        }
    }

    fn g(op: EditorOp) -> FixGroup {
        FixGroup { op, targets: vec!["t".into()], findings: vec![format!("{}:x", op.as_str())] }
    }

    #[tokio::test]
    async fn keeps_improvements_and_reverts_the_rest() {
        let mut f = Fake {
            batches: 500.0,
            frame: 12.0,
            // static batching: −200 batches; instancing: no change; shadows: frame +1 ms (worse)
            effects: vec![(EditorOp::StaticBatching, -200.0, -0.4), (EditorOp::EnableInstancing, 0.0, 0.0), (EditorOp::ShadowsOff, 0.0, 1.0)],
            applied: vec![],
            reverted: vec![],
            fail_apply: None,
            captures: 0,
        };
        let groups = [g(EditorOp::StaticBatching), g(EditorOp::EnableInstancing), g(EditorOp::ShadowsOff)];
        let r = verify_loop(&mut f, &groups).await.unwrap();
        assert_eq!(f.captures, 4, "baseline + one per group");
        assert_eq!(r.groups.iter().map(|g| g.kept).collect::<Vec<_>>(), vec![true, false, false]);
        assert_eq!(f.reverted, vec![EditorOp::EnableInstancing, EditorOp::ShadowsOff]);
        assert_eq!(f.batches, 300.0, "kept change stays");
        assert!((f.frame - 11.6).abs() < 1e-9);
        assert_eq!(r.groups[0].before, Some(500.0));
        assert_eq!(r.groups[0].after, Some(300.0));
        assert_eq!(r.groups[1].before, Some(300.0), "judged against the new baseline");
        assert!(!r.groups[0].items.is_empty() && r.groups[1].items.is_empty());
        let s = r.summary();
        assert!(s.contains("kept 1/3") && s.contains("static_batching") && s.contains("reverted"), "{s}");
    }

    #[tokio::test]
    async fn apply_errors_are_reported_not_fatal() {
        let mut f = Fake { batches: 100.0, frame: 10.0, effects: vec![(EditorOp::ShadowsOff, 0.0, -1.0)], applied: vec![], reverted: vec![], fail_apply: Some(EditorOp::StaticBatching), captures: 0 };
        let r = verify_loop(&mut f, &[g(EditorOp::StaticBatching), g(EditorOp::ShadowsOff)]).await.unwrap();
        assert!(r.groups[0].error.as_deref().unwrap().contains("bridge said no") && !r.groups[0].kept);
        assert!(r.groups[1].kept, "10% faster frame");
    }
}
