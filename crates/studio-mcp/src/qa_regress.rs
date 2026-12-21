//! Regression tools for QA: golden-image screenshot tests (`golden_capture`, `golden_compare`,
//! `golden_accept`) and soak-test reports (`soak_report`).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; calls for which [`handles`] is true go to
//! [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs`.
//!
//! Captures of the agent's worktree are kept under `Library/AgentBridge/golden-runs/<run>/`.
//! `golden_accept` only *proposes* baselines (writes them into `Tests/Golden/` of the worktree
//! with a note in `Tests/Golden/PROPOSED.md`): the merge gate compares with the baselines on the
//! developer's branch and counts a changed baseline only after the developer approved it.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::golden::{self, GoldenConfig, GoldenRun, ViewStatus};
use studio_core::soak;
use studio_core::Role;

pub struct QaTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[QaTool] = &[
    QaTool {
        name: "golden_capture",
        description: "Golden-image regression: render every view in Tests/Golden/golden.toml (scene cameras or poses × resolutions, deterministic: fixed seed, AA/dithering/motion blur/film grain off) in YOUR worktree's Unity Editor and compare each with its baseline Tests/Golden/<scene>/<view>@WxH.png (CIE76 ΔE + SSIM, 1-px anti-aliasing allowance, ignore masks). Returns per-view status (pass / changed / new / missing) with the diff stats and attaches the worst diff heat-map. Run it after visual changes (scenes, prefabs, materials, shaders, lighting); the merge gate runs the same check.",
        schema: || obj(json!({
            "scenes": {"type":"array","items":{"type":"string"},"description":"only these Assets/….unity scenes (default all in golden.toml)"},
            "keys": {"type":"array","items":{"type":"string"},"description":"only views whose key starts with one of these (e.g. \"Main/hud\")"}
        }), &[]),
    },
    QaTool {
        name: "golden_compare",
        description: "Compare two images with the golden metrics (CIE76 ΔE per pixel, SSIM, 1-px anti-aliasing allowance, optional ignore masks) and get a heat-map — e.g. a fresh unity_screenshot against a baseline. Or pass `run` to list the results of an earlier golden_capture run.",
        schema: || obj(json!({
            "baseline": {"type":"string","description":"worktree path of the expected image"},
            "capture": {"type":"string","description":"worktree path of the new image"},
            "run": {"type":"string","description":"golden_capture run id"},
            "deltaE": {"type":"number"}, "maxChangedPct": {"type":"number"}, "minSsim": {"type":"number"},
            "ignore": {"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":4,"maxItems":4},"description":"[x, y, w, h] fractions (top-left)"}
        }), &[]),
    },
    QaTool {
        name: "golden_accept",
        description: "Propose new golden baselines from a golden_capture run when a visual change is INTENDED (new view, deliberate art/lighting change): copies the captures into Tests/Golden/ of your worktree and logs the reason in Tests/Golden/PROPOSED.md. The developer still has to approve each one on the Golden tests tab before the merge gate accepts it — never use this to hide a regression.",
        schema: || obj(json!({
            "run": {"type":"string"},
            "keys": {"type":"array","items":{"type":"string"},"minItems":1},
            "reason": {"type":"string","description":"why the change is intended (shown to the developer)"}
        }), &["run", "keys", "reason"]),
    },
    QaTool {
        name: "soak_report",
        description: "Results of the project's soak tests (Soak tab: hours-long random-input / idle / replay / AI / player-build sessions): duration, memory start/end/peak, frame time p95 drift, GC count, errors, and findings — memory leaks (regression on post-GC memory floors), creeping object counts, frame-time drift, error bursts, crashes and unexpected Play Mode exits — with the sample timeline around a finding. Default: the latest run; `list` shows all runs.",
        schema: || obj(json!({
            "run": {"type":"string","description":"run id (default latest)"},
            "list": {"type":"boolean"},
            "timeline": {"type":"boolean","description":"include the samples around each finding"}
        }), &[]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[(Role::QaTelemetry, &["golden_capture", "golden_compare", "golden_accept", "soak_report"])];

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

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "golden_capture" => golden_capture(ctx, a).await,
        "golden_compare" => golden_compare(ctx, a).await,
        "golden_accept" => golden_accept(ctx, a).await,
        "soak_report" => soak_report(ctx, a),
        other => bail!("unknown QA regression tool `{other}`"),
    }
}

fn strs(a: &Value, k: &str) -> Vec<String> {
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// Agent run folder (inside the worktree's Library/, never committed).
pub fn agent_run_dir(worktree: &Path, id: &str) -> PathBuf {
    worktree.join("Library/AgentBridge/golden-runs").join(id)
}

fn safe_id(id: &str) -> Result<&str> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("bad run id `{id}`");
    }
    Ok(id)
}

/// `golden.toml` narrowed to the requested scenes / key prefixes.
pub fn narrowed(mut cfg: GoldenConfig, scenes: &[String], keys: &[String]) -> GoldenConfig {
    if !scenes.is_empty() {
        cfg.scenes.retain(|s| scenes.contains(&s.path));
    }
    if !keys.is_empty() {
        for s in &mut cfg.scenes {
            let sk = s.scene_key();
            s.views.retain(|v| keys.iter().any(|k| format!("{sk}/{}", v.name).starts_with(k.as_str()) || k.starts_with(&format!("{sk}/{}@", v.name))));
        }
        cfg.scenes.retain(|s| !s.views.is_empty());
    }
    cfg
}

fn run_json(run: &GoldenRun, dir: &Path) -> Value {
    let views: Vec<Value> = run
        .views
        .iter()
        .map(|v| {
            json!({
                "key": v.key,
                "status": v.status.label(),
                "baseline": v.baseline_rel,
                "capture": v.capture.as_ref().map(|c| dir.join(c).to_string_lossy().replace('\\', "/")),
                "heatmap": v.heatmap.as_ref().map(|h| dir.join(h).to_string_lossy().replace('\\', "/")),
                "diff": v.diff.as_ref().map(|d| d.describe()),
                "note": v.note,
            })
        })
        .collect();
    json!({"run": run.id, "summary": run.summary(), "views": views, "warnings": run.warnings, "captureError": run.capture_error})
}

async fn golden_capture(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let wt = ctx.worktree.clone();
    let cfg = GoldenConfig::load(&wt)?.context("this project has no Tests/Golden/golden.toml yet — the developer creates it on the Golden tests tab")?;
    let cfg = narrowed(cfg, &strs(&a, "scenes"), &strs(&a, "keys"));
    let plan = cfg.plan()?;
    if plan.is_empty() {
        bail!("no golden views match the scenes/keys filter");
    }
    let now = studio_core::db::now_ms();
    let id = golden::new_run_id(now, ctx.idea.as_deref());
    let bridge = ctx.bridge();
    let opts = ctx.bridge_opts(cfg.gate.timeout_min.clamp(1, 60) as u64 * 60);
    let requests = cfg.capture_requests(&format!("{}/{id}", golden::CAPTURE_DIR))?;
    let (mut caps, mut warnings, mut err) = (BTreeMap::new(), vec![], None);
    for req in requests {
        match bridge.call("golden_capture", req.args.clone(), &opts).await.and_then(|r| r.into_result()) {
            Ok(v) => {
                for c in v["captures"].as_array().into_iter().flatten() {
                    if let Some(e) = c["error"].as_str() {
                        warnings.push(format!("{}: {e}", req.scene));
                    } else if let Some((k, p)) = golden::capture_key(&req.scene_key, c) {
                        caps.insert(k, p);
                    }
                }
            }
            Err(e) => {
                err = Some(format!("{}: {e:#}", req.scene));
                break;
            }
        }
    }
    let dir = agent_run_dir(&wt, &id);
    let wt2 = wt.clone();
    let views = tokio::task::spawn_blocking({
        let (plan, caps, dir) = (plan.clone(), caps.clone(), dir.clone());
        move || golden::evaluate(&plan, &caps, &|v| std::fs::read(wt2.join(v.baseline_rel())).ok(), &|_| None, &BTreeMap::new(), &dir)
    })
    .await?;
    let run = GoldenRun { id: id.clone(), idea: ctx.idea.clone(), started_ms: now, finished_ms: Some(studio_core::db::now_ms()), base: None, gate_mode: cfg.gate.mode, require_capture: cfg.gate.require_capture, views, warnings, capture_error: err };
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("run.json"), serde_json::to_vec_pretty(&run)?)?;
    let _ = std::fs::remove_dir_all(wt.join(golden::CAPTURE_DIR).join(&id));
    let mut out = run_json(&run, &dir);
    // the worst heat-map as an image the model can look at
    let worst = run.views.iter().filter(|v| v.status == ViewStatus::Fail && v.heatmap.is_some()).max_by(|x, y| {
        let p = |v: &golden::ViewResult| v.diff.as_ref().map(|d| d.changed_pct).unwrap_or(0.0);
        p(x).total_cmp(&p(y))
    });
    if let Some(h) = worst.and_then(|v| v.heatmap.as_ref()) {
        out["__image"] = json!(dir.join(h).to_string_lossy());
    }
    Ok(out)
}

async fn golden_compare(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    if let Some(run) = a.get("run").and_then(Value::as_str) {
        let dir = agent_run_dir(&ctx.worktree, safe_id(run)?);
        let r: GoldenRun = serde_json::from_slice(&std::fs::read(dir.join("run.json")).context("no such golden_capture run in this worktree")?)?;
        return Ok(run_json(&r, &dir));
    }
    let (base, _) = ctx.read_path(a.get("baseline").and_then(Value::as_str).context("baseline is required (or run)")?)?;
    let (cap, _) = ctx.read_path(a.get("capture").and_then(Value::as_str).context("capture is required")?)?;
    let mut opts = studio_media::golden::CompareOptions::default();
    if let Some(x) = a.get("deltaE").and_then(Value::as_f64) {
        opts.delta_e = x as f32;
    }
    if let Some(x) = a.get("maxChangedPct").and_then(Value::as_f64) {
        opts.max_changed_pct = x as f32;
    }
    if let Some(x) = a.get("minSsim").and_then(Value::as_f64) {
        opts.min_ssim = x as f32;
    }
    for r in a.get("ignore").and_then(Value::as_array).into_iter().flatten() {
        let v: Vec<f32> = r.as_array().into_iter().flatten().filter_map(Value::as_f64).map(|x| x as f32).collect();
        if v.len() == 4 {
            opts.masks.push([v[0], v[1], v[2], v[3]]);
        }
    }
    tokio::task::spawn_blocking(move || {
        let expected = image::open(&base).context("Reading the Golden baseline")?.to_rgba8();
        let actual = image::open(&cap).context("Reading the Golden capture")?.to_rgba8();
        let comparison = studio_media::golden::compare(&expected, &actual, &opts);
        let directory = ctx.previews_dir("golden");
        std::fs::create_dir_all(&directory)?;
        let heat = tempfile::Builder::new()
            .prefix("compare-")
            .suffix(".png")
            .tempfile_in(directory)?;
        comparison.heatmap.save(heat.path())?;
        let (_, heat) = heat.keep()?;
        let diff = comparison.diff;
        let mut result = json!({
            "pass": diff.pass, "summary": diff.describe(), "reasons": diff.reasons,
            "diff": diff, "heatmap": heat.to_string_lossy(), "__image": heat.to_string_lossy(),
        });
        if let Some(idea) = ctx.idea.as_deref() {
            match studio_core::tool_preview::write_golden_comparison(
                &ctx.project, &ctx.worktree, idea, ctx.role, [&expected, &actual, &comparison.heatmap],
            ) {
                Ok(receipt) => result["previewReceipt"] = json!(receipt),
                Err(error) => {
                    tracing::warn!(%error, "Could not save Golden comparison preview");
                    result["previewStatus"] = json!("The comparison completed, but its three-image preview could not be saved.");
                }
            }
        }
        Ok(result)
    }).await?
}

async fn golden_accept(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let run_id = safe_id(a.get("run").and_then(Value::as_str).context("run is required")?)?.to_owned();
    let reason = a.get("reason").and_then(Value::as_str).map(str::trim).filter(|r| r.len() >= 8).context("give the reason the change is intended (≥ 8 chars)")?.to_owned();
    let keys = strs(&a, "keys");
    let dir = agent_run_dir(&ctx.worktree, &run_id);
    let run: GoldenRun = serde_json::from_slice(&std::fs::read(dir.join("run.json")).context("no such golden_capture run in this worktree")?)?;
    let mut proposed = vec![];
    for v in run.views.iter().filter(|v| keys.contains(&v.key)) {
        let Some(cap) = &v.capture else { continue };
        let (dst, rel) = ctx.write_path(&v.baseline_rel)?;
        std::fs::create_dir_all(dst.parent().context("path")?)?;
        std::fs::copy(dir.join(cap), &dst)?;
        proposed.push(rel);
    }
    if proposed.is_empty() {
        bail!("none of {keys:?} has a capture in run {run_id}");
    }
    let (log, _) = ctx.write_path("Tests/Golden/PROPOSED.md")?;
    let mut text = std::fs::read_to_string(&log).unwrap_or_else(|_| "# Proposed golden baselines\n\nEach entry needs the developer's approval on the Golden tests tab.\n".into());
    text += &format!("\n## {} ({})\n{}\n{}\n", run_id, ctx.role.dir(), reason, proposed.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n"));
    std::fs::write(&log, text)?;
    Ok(json!({"proposed": proposed, "note": "Proposed only: the developer approves each baseline on the Golden tests tab before the merge gate accepts it."}))
}

fn soak_report(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let runs = soak::list_runs(&ctx.project);
    if a.get("list").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(json!({"runs": runs.iter().map(|r| json!({
            "id": r.id, "mode": r.options.mode.label(), "status": format!("{:?}", r.status), "startedMs": r.started_ms,
            "plannedMin": r.options.duration_min, "findings": r.analysis.as_ref().map(|a| a.findings.len()).unwrap_or(0),
        })).collect::<Vec<_>>()}));
    }
    let run = match a.get("run").and_then(Value::as_str) {
        Some(id) => soak::load_run(&ctx.project, safe_id(id)?).context("no such soak run")?,
        None => runs.into_iter().next().context("no soak tests yet — the developer starts them on the Soak tab")?,
    };
    let samples_result = soak::samples_for_run(&ctx.project, &run);
    let has_samples = samples_result.is_ok();
    let (samples, events) = samples_result.unwrap_or_default();
    let analysis = run.analysis.clone().or_else(|| {
        has_samples.then(|| soak::analyze(&samples, &events, &soak::AnalysisConfig::default()))
    });
    let with_timeline = a.get("timeline").and_then(Value::as_bool).unwrap_or(false);
    let findings: Vec<Value> = analysis
        .iter()
        .flat_map(|analysis| &analysis.findings)
        .map(|f| {
            let mut o = json!({"kind": f.kind, "severity": f.severity, "confidence": f.confidence, "metric": f.metric, "message": f.message, "from": soak::fmt_dur(f.t_start), "to": soak::fmt_dur(f.t_end)});
            if with_timeline && has_samples {
                o["timeline"] = json!(soak::timeline(&samples, f.t_end, 8));
            }
            o
        })
        .collect();
    Ok(json!({
        "run": run.id, "mode": run.options.mode.label(), "status": format!("{:?}", run.status), "detail": run.detail,
        "plannedMin": run.options.duration_min, "seed": run.options.seed, "laps": run.laps,
        "stats": analysis.map(|analysis| analysis.stats), "findings": findings, "backlog": run.backlog_ids,
        "sampleEvidence": if has_samples { "available" } else { "unavailable" },
        "report": soak::saved_report(&ctx.project, &run).map(|path| path.to_string_lossy().into_owned()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn managed_golden_compare_records_read_only_images_for_workflow_review() -> Result<()> {
        use studio_core::{timeline, tool_preview};
        let scratch = tempfile::tempdir()?;
        let project = scratch.path();
        let worktree = project.join("qa");
        std::fs::create_dir(&worktree)?;
        let expected = image::RgbaImage::from_pixel(8, 8, image::Rgba([30, 60, 90, 255]));
        let actual = image::RgbaImage::from_pixel(8, 8, image::Rgba([209, 140, 24, 255]));
        let base = worktree.join("expected.png");
        let capture = worktree.join("actual.png");
        expected.save(&base)?;
        actual.save(&capture)?;
        let role = Role::QaTelemetry;
        let ctx = Arc::new(Ctx::new(&crate::Args {
            project: project.to_owned(), worktree: Some(worktree.clone()), role: role.dir().to_owned(),
            idea: Some("i1".to_owned()), persona: None,
        })?);
        let reply = crate::tools::call(ctx.clone(), "golden_compare", json!({
            "baseline": "expected.png", "capture": "actual.png"
        })).await;
        let result: Value = serde_json::from_str(reply["content"][0]["text"].as_str().unwrap())?;
        assert_eq!(result["pass"], false);
        assert!(reply["content"].as_array().unwrap().iter().any(|part| part["type"] == "image"));
        let reference = tool_preview::Reference::parse(result["previewReceipt"].clone())
            .context("Missing Golden comparison receipt")?;
        assert_eq!(reference.kind(), tool_preview::Kind::GoldenCompare);
        assert_eq!(reference.kind().submission_kind(role), None);
        timeline::Recorder::new(ctx.db.clone()).on_notification(
            studio_core::codex::protocol::method::ITEM_COMPLETED,
            &json!({
                "threadId": "qa-thread", "turnId": "test-turn",
                "item": {"type": "mcpToolCall", "id": "golden", "status": "completed",
                    "server": studio_core::codex::agent::STUDIO_MCP_SERVER, "tool": "golden_compare",
                    "result": reply}
            }),
        );
        let events = timeline::events(&ctx.db, "qa-thread")?;
        assert_eq!(events.len(), 1);
        assert_eq!(tool_preview::Reference::in_event(&events[0].body), Some(reference.clone()));
        let expected_diff = image::open(result["heatmap"].as_str().context("Missing heat-map")?)?.to_rgba8();
        actual.save(&base)?;
        std::fs::remove_file(capture)?;
        let assets = reference.resolve(project, &worktree, "i1", role)?;
        for ((asset, name), pixels) in assets.iter().zip([
            "01-expected.png", "02-actual.png", "03-difference.png",
        ]).zip([expected, actual, expected_diff]) {
            assert_eq!(asset.relative.file_name().and_then(|part| part.to_str()), Some(name));
            assert_eq!(image::open(project.join(&asset.relative))?.to_rgba8(), pixels);
        }
        assert!(reference.resolve(project, &worktree, "i2", role).is_err());
        assert!(reference.resolve(project, &worktree, "i1", Role::AudioSound).is_err());
        assert!(!worktree.join("Tests/Golden").exists());
        let archived = project.join(&assets[0].relative);
        std::fs::write(&archived, b"replacement")?;
        let resolved = reference.resolve(project, &worktree, "i1", role)?;
        assert_eq!(resolved[0].sha256, assets[0].sha256);
        assert_ne!(studio_core::review::sha256_file(&archived)?, resolved[0].sha256);
        Ok(())
    }

    #[test]
    fn narrowing_by_scene_and_key() {
        let cfg = GoldenConfig::parse(
            "[[scene]]\npath = \"Assets/A.unity\"\n[[scene.view]]\nname = \"main\"\ncamera = \"C\"\n[[scene.view]]\nname = \"hud\"\ncamera = \"C\"\n[[scene]]\npath = \"Assets/B.unity\"\n[[scene.view]]\nname = \"main\"\ncamera = \"C\"\n",
        )
        .unwrap();
        let n = narrowed(cfg.clone(), &["Assets/B.unity".into()], &[]);
        assert_eq!(n.scenes.len(), 1);
        let n = narrowed(cfg.clone(), &[], &["A/hud".into()]);
        assert_eq!(n.plan().unwrap().iter().map(|p| p.key.clone()).collect::<Vec<_>>(), ["A/hud@1280x720"]);
        let n = narrowed(cfg.clone(), &[], &["A/main@1280x720".into()]);
        assert_eq!(n.plan().unwrap().len(), 1);
        assert!(narrowed(cfg, &[], &["Z/".into()]).scenes.is_empty());
        assert!(safe_id("../x").is_err() && safe_id("12-x_y").is_ok());
    }

    #[test]
    fn role_tools_match_studio_core() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should call {t}");
            }
        }
        assert!(!Role::UnitySystems.may_call("golden_accept"));
    }
}
