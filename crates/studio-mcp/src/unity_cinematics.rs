//! Tools added with com.studio.agentbridge 0.7.0: the cutscene agent (`cutscene_script`,
//! `cutscene_build`, `cutscene_preview`) and playtest heatmaps (`playtest_heatmap`).
//!
//! Wiring: `unity_extra::{list, dispatch, names}` chain to this module, so `tools.rs` needs no
//! changes. Role allowlists live in `studio-core/src/roles.rs` (checked in `tools::call`).

use crate::unity_extra::ExtraTool;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::cutscene::{self, CutsceneScript};
use studio_core::heatmap::{self, HeatFilter, HeatLayer, MapTransform, Plane};
use studio_core::Role;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ExtraTool] = &[
    ExtraTool {
        name: "cutscene_script",
        description: "Cutscene shot lists in Design/cutscenes/<name>.toml. list: every script with problems; get: one script + its build plan; validate/save: check (and write) a script given as `toml` text or a `script` object {name, title, scene?, letterbox (0..0.25), fade_in, fade_out, default_blend, shot:[{id, duration, camera: wide|medium|close|over-shoulder|dolly-in|orbit|tracking, subject (hierarchy path), look_at?, position?, offset?, fov?, blend?, fade_in?, fade_out?, orbit_degrees?, description, storyboard?, dialogue:[{line, audio?, at, speaker?, text?}], animations:[{target, clip (Assets/….anim or model#Clip), at, duration?}], signals:[{name, at}], triggers:[{target, trigger, at}]}]}. Times inside a shot are seconds from its start. Generate storyboard frames with image_generate (purpose concept) from each shot's description and set `storyboard` to the image path.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","validate","save"]},
            "name": {"type":"string","description":"get: script name"},
            "toml": {"type":"string","description":"validate/save: TOML text"},
            "script": {"type":"object","description":"validate/save: the script as JSON (same keys as the TOML)"}
        }), &["action"]),
    },
    ExtraTool {
        name: "cutscene_build",
        description: "Build a cutscene in the open Unity scene from Design/cutscenes/<name>.toml: a TimelineAsset (Assets/_Project/Cutscenes/<name>/<name>.playable) on a PlayableDirector under Cutscene_<name>, one Cinemachine 3 camera per shot (plain cameras with hard cuts when Cinemachine 3 is not installed) with key-framed moves for dolly/orbit, blends from overlapping shots, Animator/Audio/Signal tracks for animations, voice lines (Line.<id> signals) and triggers, and a letterbox + fade overlay. Rebuilding replaces the previous build. Needs com.unity.timeline. Check the result with cutscene_preview.",
        schema: || obj(json!({
            "name": {"type":"string"},
            "scenePath": {"type":"string","description":"Assets/….unity (default: the script's scene, else the active scene)"},
            "save": {"type":"boolean","description":"save the scene (default true)"}
        }), &["name"]),
    },
    ExtraTool {
        name: "cutscene_preview",
        description: "Scrub a built cutscene in Edit Mode and render frames into a contact sheet PNG (camera framing only — overlay UI such as the letterbox is not in camera renders). count 0 = the middle of every shot. Returns the sheet path and each frame's time/shot/path.",
        schema: || obj(json!({
            "name": {"type":"string"},
            "scenePath": {"type":"string","description":"Scene where the cutscene was built. Leave blank to follow the script."},
            "count": {"type":"integer","minimum":0,"maximum":64,"description":"frames (0 = one per shot, max 64)"},
            "width": {"type":"integer"}, "height": {"type":"integer"}
        }), &["name"]),
    },
    ExtraTool {
        name: "playtest_heatmap",
        description: "Heatmap of playtest recordings (Tests/Replays/*/log.json: player positions, telemetry events such as death/damage from StudioTelemetry.Event) over a top-down capture of the level. layer: positions (time spent), deaths, or an event name. Filters: scene, sinceDays, build (commit prefix / branch / app version), sessions. Returns the PNG path, hot spots in world coordinates (x,z for 3D; x,y for 2D) with relative intensity, and per-session coverage — use it for level-design feedback (dead zones, death clusters, ignored areas).",
        schema: || obj(json!({
            "layer": {"type":"string","description":"positions | deaths | <event name>"},
            "scene": {"type":"string","description":"Assets/….unity (default: the scene with the most data)"},
            "sinceDays": {"type":"number"},
            "build": {"type":"string"},
            "sessions": {"type":"array","items":{"type":"string"}},
            "capture": {"type":"string","enum":["auto","always","never"],"description":"render a fresh top-down map in the Editor (auto: only when none is stored)"},
            "resolution": {"type":"integer"},
            "sigma": {"type":"number","description":"splat radius in pixels (default 12)"},
            "opacity": {"type":"number"},
            "out": {"type":"string","description":"optional project path for the PNG (must be writable for your role)"}
        }), &[]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::AnimationRigging, &["cutscene_script", "cutscene_build", "cutscene_preview"]),
    (Role::IdeationGeneralist, &["cutscene_script", "playtest_heatmap"]),
    (Role::QaTelemetry, &["playtest_heatmap"]),
];

pub fn contains(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Script from `toml` text or a `script` object.
fn script_arg(a: &Value) -> Result<CutsceneScript> {
    if let Some(t) = s(a, "toml") {
        return cutscene::parse(t);
    }
    let v = a.get("script").filter(|v| v.is_object()).context("pass `toml` (text) or `script` (object)")?;
    serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("script: {e}"))
}

fn plan_summary(p: &cutscene::CutscenePlan) -> Value {
    json!({
        "durationS": p.duration,
        "timeline": p.timeline_path,
        "root": p.root_name,
        "shots": p.shots.iter().map(|s| json!({"id": s.id, "start": s.start, "end": s.end, "blendIn": s.blend_in, "camera": s.camera.preset.name(), "fov": s.camera.fov, "subject": s.camera.subject})).collect::<Vec<_>>(),
        "audioClips": p.audio.len(),
        "animations": p.animations.len(),
        "signals": p.signals.iter().map(|g| json!({"t": g.time, "name": g.name, "kind": g.kind})).collect::<Vec<_>>(),
        "fade": !p.fade_keys.is_empty(),
        "letterbox": p.letterbox,
        "warnings": p.warnings,
    })
}

fn stem_of(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn reviewed(ctx: &Ctx, args: &Value) -> Result<(cutscene::ReviewedCutscene, Option<String>)> {
    let name = s(args, "name").context("name is required")?;
    let source = cutscene::ReviewedCutscene::named(&ctx.worktree, name)?;
    let scene = if let Some(path) = s(args, "scenePath") {
        let (_, rel) = ctx.read_path(path)?;
        if !rel.starts_with("Assets/") || !rel.ends_with(".unity") {
            bail!("scenePath must be an Assets/….unity scene");
        }
        Some(rel)
    } else {
        source.plan().scene.clone()
    };
    Ok((source, scene))
}

pub async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "cutscene_script" => {
            let action = s(&a, "action").context("action is required")?;
            match action {
                "list" => {
                    let root = ctx.worktree.clone();
                    let list = tokio::task::spawn_blocking(move || cutscene::list(&root)).await?;
                    Ok(json!({ "cutscenes": list.iter().map(|e| json!({"name": e.name, "path": e.path, "durationS": e.duration_s, "shots": e.script.as_ref().map(|s| s.shots.len()), "problems": e.problems})).collect::<Vec<_>>(), "dir": cutscene::SCRIPTS_DIR }))
                }
                "get" => {
                    let n = s(&a, "name").context("name is required")?;
                    let e = cutscene::find(&ctx.worktree, n)?;
                    let plan = e.script.as_ref().map(|sc| cutscene::plan(sc, &stem_of(&e.path)));
                    Ok(json!({
                        "path": e.path, "script": e.script, "problems": e.problems,
                        "plan": match plan { Some(Ok(p)) => plan_summary(&p), Some(Err(err)) => json!({"error": format!("{err:#}")}), None => Value::Null },
                    }))
                }
                "validate" | "save" => {
                    let mut sc = script_arg(&a)?;
                    let problems = cutscene::validate(&sc, if sc.name.is_empty() { "cutscene" } else { &sc.name });
                    if action == "validate" || !problems.is_empty() {
                        let plan = if problems.is_empty() { cutscene::plan(&sc, &sc.name).ok().map(|p| plan_summary(&p)) } else { None };
                        if action == "save" {
                            bail!("not saved — {} problem(s):\n- {}", problems.len(), problems.join("\n- "));
                        }
                        return Ok(json!({ "ok": problems.is_empty(), "problems": problems, "plan": plan }));
                    }
                    sc.name = sc.name.trim().to_owned();
                    ctx.write_path(&cutscene::script_rel(&sc.name))?;
                    let root = ctx.worktree.clone();
                    let saved = sc.clone();
                    let rel = tokio::task::spawn_blocking(move || cutscene::save(&root, &saved)).await??;
                    let plan = cutscene::plan(&sc, &sc.name)?;
                    Ok(json!({ "saved": rel, "plan": plan_summary(&plan), "next": "Build it with cutscene_build (animation-rigging), then check framing with cutscene_preview." }))
                }
                other => bail!("unknown action `{other}` (list|get|validate|save)"),
            }
        }
        "cutscene_build" => {
            let (source, scene) = reviewed(&ctx, &a)?;
            let save = a.get("save").and_then(Value::as_bool).unwrap_or(true);
            let r = source.build_attached(&ctx.bridge(), ctx.bridge_opts(240), scene.as_deref(), save).await?;
            if let Some(idea) = ctx.idea.as_deref() {
                // Use only the reviewed output tree and the exact saved scene.
                // A reported path cannot add an unrelated directory to a role.
                let saved_scene = if save && r["saved"] == true { r["scene"].as_str() } else { None };
                studio_core::forge::record_cutscene_build(&ctx.db, idea, ctx.role, source.plan(), saved_scene)?;
            }
            Ok(r)
        }
        "cutscene_preview" => {
            let (source, scene) = reviewed(&ctx, &a)?;
            let count = a.get("count").and_then(Value::as_u64).unwrap_or(0).min(64) as usize;
            let w = a.get("width").and_then(Value::as_u64).unwrap_or(480).clamp(64, 1920) as u32;
            let h = a.get("height").and_then(Value::as_u64).unwrap_or(270).clamp(36, 1080) as u32;
            let reply = source.preview_attached(&ctx.bridge(), ctx.bridge_opts(240), scene.as_deref(), count, w, h).await?;
            let name = source.plan().name.clone();
            tokio::task::spawn_blocking(move || {
                use studio_core::tool_preview::{self, Kind};
                use studio_media::frame_capture::Capture;

                let dir = ctx.previews_dir("cutscenes").join(&name);
                let capture = Capture::compose_cutscene(
                    &ctx.worktree, &ctx.project, dir.strip_prefix(&ctx.project)?, w, h, reply,
                )?;
                let layout = serde_json::to_value(capture.layout)?;
                let receipt = tool_preview::write(
                    &capture, Kind::Cutscene, &name, ctx.idea.as_deref().unwrap_or("adhoc"),
                    ctx.role, &ctx.worktree,
                )?;
                let mut result = capture.publish()?;
                result["sheetLayout"] = layout;
                result["previewReceipt"] = serde_json::to_value(receipt)?;
                Ok::<_, anyhow::Error>(result)
            }).await?
        }
        "playtest_heatmap" => heatmap_tool(ctx, a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

/// Sessions from your project (where playtests are recorded) and this worktree (committed
/// recordings), deduplicated by name.
fn all_sessions(project: &Path, worktree: &Path) -> Vec<heatmap::HeatSession> {
    let mut v = heatmap::sessions(project);
    if worktree != project {
        for s in heatmap::sessions(worktree) {
            if !v.iter().any(|x| x.name == s.name) {
                v.push(s);
            }
        }
    }
    v
}

async fn heatmap_tool(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let layer = HeatLayer::parse(s(&a, "layer").unwrap_or("positions"))?;
    let (project, worktree) = (ctx.project.clone(), ctx.worktree.clone());
    let all = tokio::task::spawn_blocking(move || all_sessions(&project, &worktree)).await?;
    if all.is_empty() {
        bail!("no playtest recordings with log.json under Tests/Replays/ — record one (unity_input_record / Record playtest) first");
    }
    let scene = s(&a, "scene").map(String::from).or_else(|| heatmap::busiest_scene(&all)).context("no recording names its scene; pass scene")?;
    let filter = HeatFilter {
        scene: Some(scene.clone()),
        since_ms: a.get("sinceDays").and_then(Value::as_f64).filter(|d| *d > 0.0).map(|d| studio_core::db::now_ms() - (d * 86_400_000.0) as i64),
        until_ms: None,
        build: s(&a, "build").map(String::from),
        sessions: a.get("sessions").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
    };
    let collected = heatmap::collect(&all, &filter, &layer);
    let markers_src = if layer == HeatLayer::Positions { heatmap::collect(&all, &filter, &HeatLayer::Deaths).points } else { vec![] };
    // level map: stored capture, a fresh one from the Editor, or a frame around the data
    let capture = s(&a, "capture").unwrap_or("auto");
    let mut map = if capture == "always" { None } else { heatmap::load_map(&ctx.project, &scene) };
    let mut capture_note = None;
    if map.is_none() && capture != "never" {
        let bridge = ctx.bridge();
        if bridge.is_online() {
            let res = a.get("resolution").and_then(Value::as_u64).unwrap_or(1024) as u32;
            match bridge.call("level_topdown_capture", heatmap::capture_args(&scene, res, None), &ctx.bridge_opts(120)).await.and_then(|r| r.into_result()) {
                Ok(r) => {
                    let t = MapTransform::from_capture(&r)?;
                    let png = PathBuf::from(r["path"].as_str().context("capture has no path")?);
                    map = Some(heatmap::save_map(&ctx.project, &scene, &png, t)?);
                }
                Err(e) => capture_note = Some(format!("level capture failed ({e:#}); drawn on a plain grid")),
            }
        } else {
            capture_note = Some("Unity is not open: drawn on a plain grid framing the data (open the Editor for a level map)".into());
        }
    }
    let plane = map.as_ref().map(|m| m.transform.plane).unwrap_or_else(|| heatmap::guess_plane(&collected.points));
    let transform = match &map {
        Some(m) => m.transform,
        None => MapTransform::fit(&collected.points, plane, a.get("resolution").and_then(Value::as_u64).unwrap_or(1024) as u32, 0.08).context("no data points for this layer and filter")?,
    };
    let (pixels, off_map) = heatmap::to_pixels(&collected.points, &transform);
    let (marker_px, _) = heatmap::to_pixels(&markers_src, &transform);
    let markers: Vec<(f64, f64)> = marker_px.iter().map(|p| (p.0, p.1)).collect();
    let out = match s(&a, "out") {
        Some(p) => {
            let (abs, rel) = ctx.write_path(p)?;
            if !rel.to_ascii_lowercase().ends_with(".png") {
                bail!("out must be a .png path");
            }
            abs
        }
        None => ctx.previews_dir("heatmaps").join(format!("{}-{}.png", heatmap::map_key(&scene), layer.slug())),
    };
    let mut opts = studio_media::heatmap::RenderOptions::default();
    if let Some(v) = a.get("sigma").and_then(Value::as_f64) {
        opts.sigma_px = (v as f32).clamp(1.0, 128.0);
    }
    if let Some(v) = a.get("opacity").and_then(Value::as_f64) {
        opts.opacity = (v as f32).clamp(0.05, 1.0);
    }
    let img = map.as_ref().map(|m| m.image.clone());
    let o = out.clone();
    let report = tokio::task::spawn_blocking(move || studio_media::heatmap::render(img.as_deref(), transform.width, transform.height, &pixels, &markers, opts, &o)).await??;
    let hotspots: Vec<Value> = report
        .peaks
        .iter()
        .map(|p| {
            let w = transform.pixel_to_world(p.x as f64 + 0.5, p.y as f64 + 0.5);
            json!({ "world": [round2(w[0]), round2(w[1])], "axes": if transform.plane == Plane::Xz { "xz" } else { "xy" }, "intensity": round2(p.value as f64) })
        })
        .collect();
    Ok(json!({
        "image": out.to_string_lossy().replace('\\', "/"),
        "scene": scene,
        "layer": layer.label(),
        "sessions": collected.sessions,
        "sessionsWithoutData": collected.empty_sessions,
        "points": collected.points.len(),
        "offMap": off_map,
        "total": round2(collected.total),
        "totalUnit": if layer == HeatLayer::Positions { "seconds" } else { "events" },
        "hotspots": hotspots,
        "deathMarkers": report.markers,
        "map": map.as_ref().map(|m| json!({"captured": true, "capturedMs": m.captured_ms, "unitsPerPixel": transform.units_per_pixel()})).unwrap_or(json!({"captured": false, "unitsPerPixel": transform.units_per_pixel()})),
        "note": capture_note,
        "eventNames": heatmap::event_names(&all, &filter),
    }))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role_fixture(root: &Path) -> Arc<Ctx> {
        let mut cfg = studio_core::config::StudioConfig::default();
        cfg.unity.allow_batch = true;
        cfg.unity.editor_path = Some(root.join("absent-editor"));
        Arc::new(Ctx {
            project: root.into(), worktree: root.into(), role: Role::AnimationRigging,
            idea: None, db: studio_core::db::Db::open_in_memory().unwrap(), cfg,
            blender: crate::blender::BlenderProxy::new(vec![]), plugins: vec![], persona: None,
        })
    }

    const TAKE: &str = "name = \"Shared\"\n[[shot]]\nid = \"intro\"\nduration = 2.0\nsubject = \"Beacon\"\n";

    #[tokio::test]
    async fn reviewed_mcp_tools_reject_output_aliases_and_never_fall_back_to_batch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let scripts = root.join(cutscene::SCRIPTS_DIR);
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("one.toml"), TAKE).unwrap();
        let ctx = role_fixture(root);
        let mut denied = role_fixture(root);
        Arc::get_mut(&mut denied).unwrap().role = Role::IdeationGeneralist;
        for tool in ["cutscene_build", "cutscene_preview"] {
            let blocked = crate::tools::call(denied.clone(), tool, json!({"name":"one"})).await;
            assert_eq!(blocked["isError"], true);
            assert!(blocked["content"][0]["text"].as_str().unwrap().contains("not available"));
            let args = json!({"name":"one"});
            let err = run(ctx.clone(), tool, args.clone()).await.unwrap_err();
            assert!(err.to_string().contains("Open this worktree in Unity"));
            std::fs::write(scripts.join("two.toml"), TAKE).unwrap();
            let err = run(ctx.clone(), tool, args).await.unwrap_err();
            assert!(err.to_string().contains("Ambiguous"));
            std::fs::remove_file(scripts.join("two.toml")).unwrap();
        }
        assert!(!root.join(".gamedev-studio/batch").exists());
        assert!(!ctx.bridge().mailbox().exists());
    }

    #[tokio::test]
    async fn attached_mcp_build_and_contact_preserve_the_role_and_validate_matching_receipts() {
        use std::{fs, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let mut ctx = role_fixture(&root);
        let idea = "idea-0002-test";
        Arc::get_mut(&mut ctx).unwrap().project = project.clone();
        Arc::get_mut(&mut ctx).unwrap().idea = Some(idea.into());
        let scripts = root.join(cutscene::SCRIPTS_DIR);
        fs::create_dir_all(&scripts).unwrap();
        fs::write(scripts.join("one.toml"), TAKE).unwrap();
        fs::create_dir_all(root.join("Assets")).unwrap();
        let mb = ctx.bridge().mailbox();
        for sub in ["inbox", "outbox", "shots"] {
            fs::create_dir_all(mb.join(sub)).unwrap();
        }
        let plan = cutscene::plan(&cutscene::parse(TAKE).unwrap(), "one").unwrap();
        let hash = cutscene::plan_digest(&plan).unwrap();
        let scene = "Assets/Scenes/Alternate.unity";
        let mut sheets = Vec::new();
        for (tool, save, problem) in [
            ("cutscene_build", true, "save-failed"),
            ("cutscene_build", true, "wrong-scene"),
            ("cutscene_build", true, "wrong-id"),
            ("cutscene_build", false, ""),
            ("cutscene_build", true, ""),
            ("cutscene_preview", false, "wrong-scene"),
            ("cutscene_preview", false, ""),
            ("cutscene_preview", false, ""),
        ] {
            let args = if tool == "cutscene_build" {
                json!({"name":"one", "scenePath":scene, "save":save})
            } else {
                json!({"name":"one", "scenePath":scene, "width":64,"height":36})
            };
            let hb = json!({"projectPath":root,"utcMs":studio_core::db::now_ms(),"pid":77,
                "protocol":1,"cutsceneProvenance":1});
            fs::write(mb.join("heartbeat.json"), hb.to_string()).unwrap();
            let editor = async {
                let request = loop {
                    if let Some(entry) = fs::read_dir(mb.join("inbox")).unwrap().flatten()
                        .find(|e| e.path().extension().is_some_and(|ext| ext == "json")) {
                        break entry;
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                };
                let wire: Value = serde_json::from_slice(&fs::read(request.path()).unwrap()).unwrap();
                let id = wire["id"].as_str().unwrap();
                assert_eq!(wire["role"], "animation-rigging");
                assert_eq!(wire["command"], format!("{tool}_verified"));
                assert_eq!(wire["args"]["planSha256"], hash);
                assert_eq!(wire["args"]["scenePath"], scene);
                let mut result = json!({"planSha256":hash,"planVerified":true,
                    "timeline":plan.timeline_path,"root":plan.root_name,"scene":scene});
                if problem == "wrong-scene" {
                    result["scene"] = json!("Assets/Scenes/Unrelated.unity");
                }
                if tool == "cutscene_build" {
                    result["saved"] = json!(save && problem != "save-failed");
                    result["assets"] = json!([plan.timeline_path]);
                    assert_eq!(wire["args"]["save"], save);
                    assert_eq!(wire["args"]["plan"]["name"], "Shared");
                } else {
                    assert_eq!(wire["args"]["timelinePath"], plan.timeline_path);
                    assert_eq!(wire["args"]["times"], json!([{"t":1.0,"shot":"intro"}]));
                    let frame = mb.join("shots").join(format!("{id}_00.png"));
                    image::RgbaImage::new(64, 36).save(&frame).unwrap();
                    result["frames"] = json!([{"t":1.0,"shot":"intro","path":frame}]);
                    result["width"] = json!(64);
                    result["height"] = json!(36);
                }
                let reply_id = if problem == "wrong-id" { "different-id" } else { id };
                let response = json!({"id":reply_id,"protocol":1,"ok":true,"result":result,
                    "error":null,"logs":[],"durationMs":1});
                fs::remove_file(request.path()).unwrap();
                fs::write(mb.join("outbox").join(request.file_name()), response.to_string()).unwrap();
            };
            let before = studio_core::forge::bridge_paths(&ctx.db, idea, ctx.role);
            let (envelope, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(crate::tools::call(ctx.clone(), tool, args), editor)
            }).await.unwrap();
            let paths = studio_core::forge::bridge_paths(&ctx.db, idea, ctx.role);
            assert_eq!(envelope["isError"], !problem.is_empty(), "{tool}: {problem} {envelope}");
            if !problem.is_empty() {
                assert_eq!(paths, before);
                assert!(!ctx.previews_dir("cutscenes").exists());
                continue;
            }
            let reply = &envelope["structuredContent"];
            assert_eq!(reply["planSha256"], hash);
            assert_eq!(reply["scene"], scene);
            assert!(paths.contains(&plan.asset_dir));
            assert!(!paths.iter().any(|path| path == "Assets/Scenes"));
            if tool == "cutscene_preview" {
                let path = PathBuf::from(reply["sheet"].as_str().unwrap());
                assert!(path.starts_with(ctx.previews_dir("cutscenes")) && path.is_file());
                let saved = studio_core::tool_preview::Reference::parse(reply["previewReceipt"].clone()).unwrap();
                assert_eq!(saved.kind(), studio_core::tool_preview::Kind::Cutscene);
                let assets = saved.resolve(&project, &root, idea, ctx.role).unwrap();
                assert_eq!(assets.len(), 2);
                assert_eq!(project.join(&assets[0].relative), path);
                assert_eq!(project.join(&assets[1].relative), PathBuf::from(reply["frames"][0]["path"].as_str().unwrap()));
                assert!(assets[1].relative.ends_with("frame_000-intro-1.000s.png"));
                assert_eq!(assets[0].sha256, studio_core::review::sha256_file(&path).unwrap());
                assert!(saved.resolve(&project, &root, idea, Role::Modeling3d).is_err());
                assert_eq!(paths, before);
                sheets.push(path);
            } else {
                assert_eq!(paths.iter().any(|path| path == scene), save);
            }
        }
        assert_eq!(sheets.len(), 2);
        assert_ne!(sheets[0], sheets[1]);
        assert!(sheets.iter().all(|p| p.is_file()));
        assert!(!project.join("Library/AgentBridge").exists());
    }

    #[test]
    fn tools_are_registered_for_their_roles() {
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
            assert!(crate::unity_extra::names().any(|n| n == t.name), "{} chained into unity_extra", t.name);
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(contains(t), "{t}");
                assert!(role.may_call(t), "{role} should be allowed {t}");
                assert!(crate::unity_extra::list(*role).iter().any(|v| v["name"] == *t), "{t} listed for {role}");
            }
        }
        assert!(!Role::UnitySystems.may_call("cutscene_build"));
        assert!(!Role::AudioSound.may_call("playtest_heatmap"));
        // agents may write their scripts
        let g = studio_core::guard::WriteGuard::new(Role::AnimationRigging, Some("i1"));
        assert!(g.check_rel("Design/cutscenes/intro.toml").is_allowed());
        assert!(studio_core::guard::WriteGuard::new(Role::IdeationGeneralist, None).check_rel("Design/cutscenes/intro.toml").is_allowed());
    }

    #[test]
    fn script_args_accept_toml_or_json() {
        let t = json!({"toml": "name = \"a\"\n[[shot]]\nid = \"s1\"\nduration = 2\ncamera = \"wide\"\nsubject = \"Hero\"\n"});
        let sc = script_arg(&t).unwrap();
        assert_eq!(sc.shots[0].camera, cutscene::CameraPreset::Wide);
        let j = json!({"script": {"name": "a", "shot": [{"id": "s1", "duration": 2.0, "camera": "dolly-in", "subject": "Hero"}]}});
        let sj = script_arg(&j).unwrap();
        assert_eq!(sj.shots[0].camera, cutscene::CameraPreset::DollyIn);
        assert!(script_arg(&json!({})).is_err());
        assert!(script_arg(&json!({"script": {"name": "a", "shots": []}})).is_err(), "unknown keys are rejected");
        let p = cutscene::plan(&sj, "a").unwrap();
        let v = plan_summary(&p);
        assert_eq!(v["shots"][0]["camera"], "dolly-in");
        assert_eq!(v["durationS"], 2.0);
    }
}
