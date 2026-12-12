//! Perf fixer tools: `perf_audit` (ranked findings from the scene audit, an optional Play Mode
//! capture and the project's C#), `perf_fix` (apply Editor fixes by finding id — journaled for
//! undo — or get the plan for code/tool fixes) and `perf_verify` (capture → apply each fix group →
//! capture → keep only what measurably helped, revert the rest).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::perf_fix::{self, AuditRequest, EditorOp, FixGroup, FixPlan, PerfAudit, PerfFinding};
use studio_core::Role;

pub struct PerfTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[PerfTool] = &[
    PerfTool {
        name: "perf_audit",
        description: "Performance audit of the open scene (or scenePath) in the Unity Editor: renderers that could be Batching Static, many copies of a mesh without GPU instancing, duplicate materials, project shaders that break the SRP Batcher, dense meshes without LODs, tiny shadow casters, realtime shadow lights, bad colliders; with captureSeconds also a Play Mode capture (frame/render-thread time, batches, SetPass, GC alloc, physics, Update() counts); with code, Instantiate/Destroy churn (→ pooling) and per-frame lookups in C#. Returns findings ranked by estimated ms saved, each with a fix plan (editor | code | tool | manual) and an id for perf_fix / perf_verify. Estimates rank work; perf_verify measures.",
        schema: || obj(json!({
            "scenePath": {"type":"string","description":"Assets/…unity (default: the open scene(s))"},
            "captureSeconds": {"type":"number","minimum":0,"maximum":60,"description":"also run a Play Mode capture of this length (0 = static audit only; default 0)"},
            "code": {"type":"boolean","description":"scan C# for pooling / per-frame lookup fixes (default true)"},
            "mobile": {"type":"boolean","description":"mobile thresholds (denser-mesh and light budgets, higher per-batch cost)"},
            "top": {"type":"integer","minimum":1,"maximum":100,"description":"findings to return (default 20)"}
        }), &[]),
    },
    PerfTool {
        name: "perf_fix",
        description: "Apply Perf fixer findings by id (from the latest perf_audit): editor fixes (Batching Static flags, GPU instancing on materials, shadows off on tiny renderers, convex mesh colliders) are applied in the Editor with Undo, the scene/materials saved and the previous values journaled (`revert: \"last\"` undoes the newest batch). Code findings return the exact locations + instructions (Unity Systems: make those edits yourself, then unity_compile); tool findings name the tool to run (lod_group_create, blender_batch decimate_lods, shader_check). Prefer perf_verify for editor fixes so only measurable wins stay.",
        schema: || obj(json!({
            "findings": {"type":"array","items":{"type":"string"},"description":"finding ids from perf_audit"},
            "ops": {"type":"array","items":{"type":"object","properties":{"op":{"type":"string","enum":["static_batching","enable_instancing","shadows_off","convex_colliders"]},"targets":{"type":"array","items":{"type":"string"}}},"required":["op","targets"]},"description":"explicit editor ops (targets = GlobalObjectId strings from perf_audit, or material paths for enable_instancing)"},
            "dryRun": {"type":"boolean","description":"validate targets without changing anything"},
            "revert": {"type":"string","enum":["last"],"description":"undo the newest journaled fix batch"}
        }), &[]),
    },
    PerfTool {
        name: "perf_verify",
        description: "Measure editor fixes before keeping them: one Play Mode capture as baseline, then for each fix kind among the chosen findings apply → capture → keep it only if its metric improved beyond noise (batches for static batching / instancing, frame time for shadows, physics time for colliders) and frame-time p95 didn't get worse; otherwise revert it. Kept fixes are journaled (perf_fix revert:last undoes them). Takes (groups + 1) × (captureSeconds + Play Mode entry).",
        schema: || obj(json!({
            "findings": {"type":"array","items":{"type":"string"},"minItems":1},
            "scenePath": {"type":"string"},
            "captureSeconds": {"type":"number","minimum":1,"maximum":30,"description":"per capture (default 5)"}
        }), &["findings"]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["perf_audit", "perf_fix", "perf_verify"]),
    (Role::Modeling3d, &["perf_audit", "perf_fix", "perf_verify"]),
    (Role::QaTelemetry, &["perf_audit"]),
    (Role::Orchestrator, &["perf_audit"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

fn strs(a: &Value, k: &str) -> Vec<String> {
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "perf_audit" => audit(ctx, a).await,
        "perf_fix" => fix(ctx, a).await,
        "perf_verify" => verify(ctx, a).await,
        other => bail!("unknown perf tool `{other}`"),
    }
}

fn scene_arg(ctx: &Ctx, a: &Value) -> Result<Option<String>> {
    match a.get("scenePath").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        Some(s) => {
            let (_, rel) = ctx.read_path(s)?;
            if !rel.starts_with("Assets/") || !rel.ends_with(".unity") {
                bail!("scenePath must be an Assets/…/*.unity scene");
            }
            Ok(Some(rel))
        }
        None => Ok(None),
    }
}

/// Compact view of a finding for agents.
pub fn finding_json(f: &PerfFinding) -> Value {
    let fix = match &f.fix {
        FixPlan::Editor { op, targets } => json!({"kind": "editor", "op": op.as_str(), "targets": targets.len()}),
        FixPlan::Code { locations, instructions } => json!({"kind": "code", "instructions": instructions, "locations": locations.iter().take(30).collect::<Vec<_>>(), "moreLocations": locations.len().saturating_sub(30)}),
        FixPlan::Tool { tool, args, note } => json!({"kind": "tool", "tool": tool, "args": args, "note": note}),
        FixPlan::Manual { steps } => json!({"kind": "manual", "steps": steps}),
    };
    json!({
        "id": f.id, "rule": f.rule, "impact": f.impact.label(), "title": f.title, "detail": f.detail,
        "estimatedGain": {"metric": f.gain.metric.label(), "amount": f.gain.amount, "ms": f.gain.ms, "text": f.gain.text},
        "safe": f.safe, "fix": fix, "targetCount": f.target_count,
        "targets": f.targets.iter().take(10).map(|t| &t.path).collect::<Vec<_>>(),
    })
}

async fn audit(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let req = AuditRequest {
        scene: scene_arg(&ctx, &a)?,
        capture_seconds: a.get("captureSeconds").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 60.0),
        code: a.get("code").and_then(Value::as_bool).unwrap_or(true),
        mobile: a.get("mobile").and_then(Value::as_bool).unwrap_or(false),
    };
    let top = a.get("top").and_then(Value::as_u64).unwrap_or(20).clamp(1, 100) as usize;
    let secs = 120 + req.capture_seconds as u64 * 2;
    let report = perf_fix::run_audit(&ctx.bridge(), &ctx.bridge_opts(secs), &ctx.worktree, &req).await?;
    perf_fix::save_last(&ctx.worktree, &report)?;
    Ok(audit_json(&report, top))
}

pub fn audit_json(r: &PerfAudit, top: usize) -> Value {
    let total_ms: f64 = r.findings.iter().map(|f| f.gain.ms).sum();
    json!({
        "scenes": r.scenes, "pipeline": r.pipeline, "renderers": r.renderers, "materials": r.materials,
        "capture": r.capture,
        "estimatedTotalMs": (total_ms * 100.0).round() / 100.0,
        "findings": r.findings.iter().take(top).map(finding_json).collect::<Vec<_>>(),
        "moreFindings": r.findings.len().saturating_sub(top),
        "safeEditorFixes": r.safe_findings().map(|f| f.id.clone()).collect::<Vec<_>>(),
        "notes": r.notes,
        "rules": perf_fix::RULES.iter().map(|(id, d)| json!({"id": id, "looksFor": d})).collect::<Vec<_>>(),
        "next": "perf_verify {findings:[safeEditorFixes…]} keeps only measurable wins; code findings: edit the listed files (Unity Systems) then unity_compile; tool findings: run the named tool.",
    })
}

fn last_audit(ctx: &Ctx) -> Result<PerfAudit> {
    perf_fix::load_last(&ctx.worktree).context("no perf_audit yet in this worktree — run perf_audit first")
}

fn record_saved(ctx: &Ctx, saved: &[String]) -> Result<()> {
    if let Some(idea) = ctx.idea.as_deref() {
        let rels: Vec<String> = saved.iter().filter(|p| p.starts_with("Assets/")).cloned().collect();
        if !rels.is_empty() {
            studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &rels)?;
        }
    }
    Ok(())
}

fn explicit_groups(a: &Value) -> Result<Vec<FixGroup>> {
    let mut groups = vec![];
    for o in a.get("ops").and_then(Value::as_array).cloned().unwrap_or_default() {
        let op = o.get("op").and_then(Value::as_str).and_then(EditorOp::parse).context("ops[].op must be static_batching | enable_instancing | shadows_off | convex_colliders")?;
        let targets = strs(&o, "targets");
        if targets.is_empty() {
            bail!("ops[].targets is empty");
        }
        groups.push(FixGroup { op, targets, findings: vec![] });
    }
    Ok(groups)
}

async fn fix(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let bridge = ctx.bridge();
    let opts = ctx.bridge_opts(600);
    if a.get("revert").and_then(Value::as_str) == Some("last") {
        return match perf_fix::undo_last(&bridge, &opts, &ctx.worktree).await? {
            Some((label, r)) => {
                record_saved(&ctx, &r.saved)?;
                Ok(json!({"reverted": label, "items": r.applied.len(), "errors": r.errors, "saved": r.saved}))
            }
            None => Ok(json!({"reverted": null, "note": "nothing to undo"})),
        };
    }
    let dry = a.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
    let ids = strs(&a, "findings");
    let mut groups = explicit_groups(&a)?;
    let mut plans = vec![];
    if !ids.is_empty() {
        let audit = last_audit(&ctx)?;
        let chosen = perf_fix::select(&audit, &ids)?;
        groups.extend(perf_fix::group_fixes(chosen.iter().copied()));
        for f in chosen.iter().filter(|f| !matches!(f.fix, FixPlan::Editor { .. })) {
            let mut v = finding_json(f);
            v["youDo"] = json!(match (&f.fix, ctx.role) {
                (FixPlan::Code { .. }, Role::UnitySystems) => "edit the listed locations yourself (keep behaviour), then unity_compile",
                (FixPlan::Code { .. }, _) => "a Unity Systems task makes code changes — include this plan in your report",
                (FixPlan::Tool { .. }, _) => "run the named tool with these args",
                _ => "needs a human decision — include it in your report",
            });
            plans.push(v);
        }
    }
    if groups.is_empty() && plans.is_empty() {
        bail!("pass findings (ids from perf_audit), ops, or revert:\"last\"");
    }
    let label = if ids.is_empty() { "perf_fix ops".to_string() } else { format!("perf_fix {}", ids.join(", ")) };
    let r = perf_fix::apply_fixes(&bridge, &opts, &ctx.worktree, &groups, &label, dry).await?;
    if !dry {
        record_saved(&ctx, &r.saved)?;
    }
    Ok(json!({
        "applied": r.applied.len(),
        "appliedItems": r.applied.iter().take(50).collect::<Vec<_>>(),
        "errors": r.errors,
        "saved": r.saved,
        "dryRun": dry,
        "plans": plans,
        "undo": "perf_fix {revert:\"last\"} restores the previous values",
    }))
}

async fn verify(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let ids = strs(&a, "findings");
    let audit = last_audit(&ctx)?;
    let chosen = perf_fix::select(&audit, &ids)?;
    let secs = a.get("captureSeconds").and_then(Value::as_f64).unwrap_or(5.0).clamp(1.0, 30.0);
    let scene = scene_arg(&ctx, &a)?.or_else(|| audit.capture.as_ref().map(|c| c.scene_path.clone()).filter(|s| !s.is_empty()));
    let r = perf_fix::verify_with_bridge(&ctx.bridge(), &ctx.bridge_opts(900), &ctx.worktree, &chosen, scene, secs).await?;
    // kept fixes saved scenes/materials: let the merge gate keep them
    let saved: Vec<String> = r.kept().flat_map(|g| g.items.iter().filter_map(|i| i["path"].as_str().map(str::to_owned))).filter(|p| p.starts_with("Assets/")).collect();
    record_saved(&ctx, &saved)?;
    Ok(json!({
        "summary": r.summary(),
        "groups": r.groups.iter().map(|g| json!({"op": g.op.as_str(), "metric": g.metric.label(), "targets": g.targets, "before": g.before, "after": g.after, "verdict": g.verdict, "kept": g.kept, "error": g.error})).collect::<Vec<_>>(),
        "baselineFrameMs": r.baseline.as_ref().map(|c| c.frame_time_ms),
        "finalFrameMs": r.last.as_ref().map(|c| c.frame_time_ms),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::perf_fix::{Gain, Impact, Location, Metric};

    #[test]
    fn schemas_and_roles() {
        let mut seen = std::collections::HashSet::new();
        for t in TOOLS {
            assert!(seen.insert(t.name));
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        assert!(!Role::QaTelemetry.may_call("perf_fix"), "QA reports, it does not change scenes");
        assert!(!Role::Orchestrator.may_call("perf_verify"));
        assert!(!Role::AudioSound.may_call("perf_audit"));
    }

    #[test]
    fn explicit_ops_and_finding_json() {
        let g = explicit_groups(&json!({"ops": [{"op": "shadows_off", "targets": ["GlobalObjectId_V1-2-x"]}]})).unwrap();
        assert_eq!(g[0].op, EditorOp::ShadowsOff);
        assert!(explicit_groups(&json!({"ops": [{"op": "melt", "targets": ["x"]}]})).is_err());
        assert!(explicit_groups(&json!({"ops": [{"op": "shadows_off", "targets": []}]})).is_err());
        let f = PerfFinding {
            id: "object-pooling:1".into(),
            rule: "object-pooling".into(),
            impact: Impact::High,
            title: "Pool".into(),
            detail: "d".into(),
            targets: vec![],
            target_count: 1,
            fix: FixPlan::Code { locations: vec![Location { file: "Assets/Gun.cs".into(), line: 3, symbol: "Gun.Update".into(), note: "n".into() }], instructions: "pool it".into() },
            gain: Gain { metric: Metric::GcAlloc, amount: 1.0, ms: 0.05, text: "t".into() },
            safe: false,
        };
        let v = finding_json(&f);
        assert_eq!(v["fix"]["kind"], "code");
        assert_eq!(v["fix"]["locations"][0]["file"], "Assets/Gun.cs");
        assert_eq!(v["impact"], "high");
        let audit = PerfAudit { findings: vec![f], ..Default::default() };
        let j = audit_json(&audit, 10);
        assert_eq!(j["findings"].as_array().unwrap().len(), 1);
        assert!(j["safeEditorFixes"].as_array().unwrap().is_empty());
        assert!(j["rules"].as_array().unwrap().len() >= 10);
    }
}
