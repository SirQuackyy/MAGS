//! AI playtester tools (com.studio.agentbridge 0.6.0): `unity_play_session` and
//! `unity_play_step` for the QA & Telemetry role. See `studio_core::ai_playtest`.
//!
//! * The studio writes a [`SessionPolicy`] before starting a playtester session; these tools
//!   clamp to it (step cap, wall-clock deadline, scene, default frames) and, while it is active
//!   in the project root, [`guard`] limits the agent to play/observe tools.
//! * `unity_play_step` screenshots come back as MCP image content (downscaled JPEG ≤ 768 px).
//!   Codex 0.177 only forwards image blocks when `structuredContent` is absent — `tools::call`
//!   drops it whenever an image is attached.
//! * The soft-lock [`StuckDetector`] lives in this (per-thread) MCP process, so its signals
//!   follow one agent's session.
//!
//! Wiring: `unity_extra::{list, dispatch, names}` chain to this module.

use crate::unity_extra::ExtraTool;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use studio_core::ai_playtest::{self, Observation, SessionPolicy, StuckDetector};
use studio_core::Role;

/// Longest edge of screenshots returned to the model.
pub const IMAGE_MAX_PX: u32 = 768;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ExtraTool] = &[
    ExtraTool {
        name: "unity_play_session",
        description: "AI playtest session in the open Editor. start: enters Play Mode (optionally in `scene`) and records the whole session (input, console errors, screenshots) into Tests/Replays/<name>/ so it can be replayed; it has a step cap and a wall-clock cap. stop: saves the recording and exits Play Mode — always stop before you answer. status: steps/time left.",
        schema: || obj(json!({
            "action": {"type": "string", "enum": ["start", "stop", "status"]},
            "scene": {"type": "string", "description": "start: Assets/... .unity to start in (default: the studio's setting, else the open scene)"},
            "name": {"type": "string", "description": "start: recording folder name (default: the studio's session name)"},
            "goal": {"type": "string"}
        }), &["action"]),
    },
    ExtraTool {
        name: "unity_play_step",
        description: "Play one step: hold inputs for `frames` player frames (default 30 ≈ 0.5 s), then get a Game-view screenshot (image), `state` values you asked for, new console `errors`, `fps`, the Player-tagged object's position and `signals` (stuck = moving input but no movement → possible soft-lock; timeFrozen = timeScale 0). actions: [{device: keyboard|mouse|gamepad, control: w|a|s|d|space|leftShift|escape|e|enter|upArrow… / leftButton|rightButton|position|delta|scroll / buttonSouth|buttonEast|leftStick|rightStick|dpad/up|leftTrigger|startButton, value: 1 (default) | 0 | [x, y], holdFrames}]. An empty actions list just waits. state: [\"Path/To/Object\" → position/active, \"Path/To/Object:Component.member\" → value]. Counts against the session's step cap.",
        schema: || obj(json!({
            "actions": {"type": "array", "items": {"type": "object", "properties": {
                "device": {"type": "string", "enum": ["keyboard", "mouse", "gamepad"]},
                "control": {"type": "string"},
                "value": {"description": "1 / 0, a number, true/false, or [x, y] for sticks, mouse position/delta"},
                "holdFrames": {"type": "integer", "description": "release after this many frames (default: the whole step)"}
            }, "required": ["device", "control"]}},
            "frames": {"type": "integer", "description": "1–600 player frames (default 30)"},
            "screenshot": {"type": "boolean", "description": "default true"},
            "state": {"type": "array", "items": {"type": "string"}},
            "playerPath": {"type": "string", "description": "object to track when nothing is tagged Player"}
        }), &[]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[(Role::QaTelemetry, &["unity_play_session", "unity_play_step"])];

pub fn contains(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

/// While the studio's AI playtest runs in the project root, only play/observe tools are allowed.
pub fn guard(ctx: &Ctx, tool: &str) -> Option<String> {
    if ctx.role != Role::QaTelemetry || !same_dir(&ctx.worktree, &ctx.project) || ai_playtest::allowed_during_session(tool) {
        return None;
    }
    SessionPolicy::load(&ctx.project, studio_core::db::now_ms()).map(|p| {
        format!("`{tool}` is disabled during the AI playtest `{}` — play with unity_play_step and observe with unity_screenshot / unity_console / unity_scene_graph", p.name)
    })
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

static DETECTOR: Mutex<Option<(String, StuckDetector)>> = Mutex::new(None);

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Bridge `play_session start` args from the tool args and the studio's policy.
pub fn session_start_args(a: &Value, policy: Option<&SessionPolicy>, now_ms: i64, screenshot_every_sec: f64) -> Result<Value> {
    let name = s(a, "name").map(str::to_owned).or_else(|| policy.map(|p| p.name.clone()));
    if let Some(n) = &name {
        if n.contains(['/', '\\']) || n.contains("..") {
            bail!("name is a folder name under Tests/Replays/, not a path");
        }
    }
    let scene = s(a, "scene").map(str::to_owned).or_else(|| policy.and_then(|p| p.scene.clone()));
    if let Some(sc) = &scene {
        if !(sc.starts_with("Assets/") && sc.ends_with(".unity")) || sc.contains("..") {
            bail!("scene must be an Assets/... .unity path");
        }
    }
    let mut out = json!({
        "action": "start",
        "maxSteps": policy.map(|p| p.max_steps).unwrap_or(120),
        "maxMinutes": policy.map(|p| p.minutes_left(now_ms)).unwrap_or(15),
        "screenshotEverySec": policy.map(|p| p.screenshot_every_sec).unwrap_or(screenshot_every_sec).clamp(0.0, 600.0),
    });
    if let Some(n) = name {
        out["name"] = json!(n);
    }
    if let Some(sc) = scene {
        out["scene"] = json!(sc);
    }
    if let Some(g) = s(a, "goal").map(str::to_owned).or_else(|| policy.map(|p| p.goal.clone()).filter(|g| !g.is_empty())) {
        out["goal"] = json!(g);
    }
    Ok(out)
}

/// A screenshot as MCP image content: downscaled so the longest edge is ≤ `max_px`, JPEG.
pub fn image_content(path: &Path, max_px: u32) -> Result<Value> {
    use base64::Engine;
    let img = image::open(path).with_context(|| format!("reading screenshot {}", path.display()))?;
    let img = if img.width().max(img.height()) > max_px { img.resize(max_px, max_px, image::imageops::FilterType::Triangle) } else { img };
    let rgb = img.to_rgb8();
    let mut buf = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 80).encode_image(&rgb).context("encoding the screenshot")?;
    Ok(json!({ "data": base64::engine::general_purpose::STANDARD.encode(buf.into_inner()), "mimeType": "image/jpeg" }))
}

pub async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    let policy = SessionPolicy::load(&ctx.project, studio_core::db::now_ms());
    match name {
        "unity_play_session" => {
            let action = s(&a, "action").context("action is required")?;
            let mut opts = ctx.bridge_opts(60);
            opts.allow_batch = false; // needs the live Editor's Play Mode
            match action {
                "start" => {
                    // the session's recording lands in Tests/Replays/<name>/
                    ctx.write_path("Tests/Replays/recording/replay.json")?;
                    let every = studio_core::playtest::PlaytestSettings::load(&ctx.project).screenshot_every_sec;
                    let args = session_start_args(&a, policy.as_ref(), studio_core::db::now_ms(), every)?;
                    let r = ctx.bridge().call("play_session", args, &opts).await?.into_result()?;
                    let (after, eps) = policy.as_ref().map(|p| (p.stuck_after_sec, p.move_epsilon)).unwrap_or((6.0, 0.25));
                    let session = r["session"]["name"].as_str().unwrap_or("session").to_owned();
                    *DETECTOR.lock().unwrap_or_else(|e| e.into_inner()) = Some((session, StuckDetector::new(after, eps)));
                    Ok(r)
                }
                "stop" | "status" => {
                    let r = ctx.bridge().call("play_session", json!({ "action": action }), &opts).await?.into_result()?;
                    if action == "stop" {
                        *DETECTOR.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    }
                    Ok(r)
                }
                other => bail!("unknown action `{other}` (start|stop|status)"),
            }
        }
        "unity_play_step" => {
            let args = ai_playtest::build_step_args(&a, policy.as_ref())?;
            let moving = ai_playtest::has_movement_input(&args);
            let frames = args["frames"].as_u64().unwrap_or(30);
            let mut opts = ctx.bridge_opts(60 + frames / 10);
            opts.allow_batch = false;
            let mut r = ctx.bridge().call("play_step", args, &opts).await?.into_result()?;
            let signals = {
                let mut g = DETECTOR.lock().unwrap_or_else(|e| e.into_inner());
                let key = r["session"]["name"].as_str().unwrap_or("adhoc").to_owned();
                let (after, eps) = policy.as_ref().map(|p| (p.stuck_after_sec, p.move_epsilon)).unwrap_or((6.0, 0.25));
                if g.as_ref().is_none_or(|(k, _)| k != &key) {
                    *g = Some((key, StuckDetector::new(after, eps)));
                }
                g.as_mut().map(|(_, d)| d.observe(Observation::from_step(&r, moving)))
            };
            r["signals"] = json!(signals);
            if let Some(p) = r["screenshot"]["path"].as_str().map(std::path::PathBuf::from) {
                match tokio::task::spawn_blocking(move || image_content(&p, IMAGE_MAX_PX)).await? {
                    Ok(img) => r["__image_inline"] = img,
                    Err(e) => r["screenshotError"] = json!(format!("{e:#}")),
                }
            }
            if let Some(errs) = r["errors"].as_array().filter(|e| !e.is_empty()) {
                r["note"] = json!(format!("{} new console error(s) during this step — report them as bugs with what you did", errs.len()));
            }
            Ok(r)
        }
        other => bail!("unknown tool `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!Role::UnitySystems.may_call("unity_play_step"));
    }

    #[test]
    fn session_start_args_follow_the_policy() {
        let settings = studio_core::ai_playtest::AiPlaytestSettings { scene: "Assets/_Project/Scenes/Level1.unity".into(), max_steps: 50, max_minutes: 10, ..Default::default() };
        let p = SessionPolicy::new("ai-1", "find the key", &settings, 0);
        let r = session_start_args(&json!({"action": "start"}), Some(&p), 4 * 60_000, 5.0).unwrap();
        assert_eq!(r, json!({"action": "start", "name": "ai-1", "scene": "Assets/_Project/Scenes/Level1.unity", "goal": "find the key", "maxSteps": 50, "maxMinutes": 6, "screenshotEverySec": 5.0}));
        let r = session_start_args(&json!({"scene": "Assets/Other.unity", "name": "mine"}), None, 0, 2.0).unwrap();
        assert_eq!((r["name"].as_str(), r["scene"].as_str(), r["maxSteps"].as_u64(), r["maxMinutes"].as_u64()), (Some("mine"), Some("Assets/Other.unity"), Some(120), Some(15)));
        assert_eq!(r["screenshotEverySec"], 2.0);
        assert!(r.get("goal").is_none());
        for bad in [json!({"name": "../x"}), json!({"scene": "C:/x.unity"}), json!({"scene": "Assets/x.prefab"}), json!({"scene": "Assets/../../x.unity"})] {
            assert!(session_start_args(&bad, None, 0, 5.0).is_err(), "{bad}");
        }
    }

    #[test]
    fn screenshots_become_downscaled_jpeg_image_content() {
        use base64::Engine;
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("shot.png");
        image::RgbaImage::from_pixel(1920, 1080, image::Rgba([200, 30, 30, 255])).save(&p).unwrap();
        let v = image_content(&p, IMAGE_MAX_PX).unwrap();
        assert_eq!(v["mimeType"], "image/jpeg");
        let bytes = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap()).unwrap();
        let back = image::load_from_memory(&bytes).unwrap();
        assert_eq!((back.width(), back.height()), (768, 432), "longest edge 768, aspect kept");
        let small = tmp.path().join("small.png");
        image::RgbaImage::from_pixel(320, 200, image::Rgba([0, 0, 0, 255])).save(&small).unwrap();
        let v = image_content(&small, IMAGE_MAX_PX).unwrap();
        let back = image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!((back.width(), back.height()), (320, 200), "small shots are not upscaled");
        assert!(image_content(&tmp.path().join("missing.png"), 768).is_err());
    }
}
