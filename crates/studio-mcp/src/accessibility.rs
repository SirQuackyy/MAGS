//! Accessibility tools (bridge 0.6.0):
//!
//! * `accessibility_audit` (QA Telemetry, 2D/UI Design) — static checks of the worktree
//!   (UXML/USS contrast + font sizes, `.inputactions` coverage, hold interactions, rebinding
//!   screen, voice-clip subtitles) plus, when the Unity Editor is open, `ui_colors_dump` +
//!   a Game view screenshot (measured contrast, colour-vision collisions, CVD preview sheet)
//!   and an optional `capture_frames` flash test. Writes `Docs/ACCESSIBILITY.md` and
//!   `Docs/QA/accessibility.json` when the role may write them.
//! * `input_rebind_ui_create` (Unity Systems) — installs the `accessibility` starter kit
//!   (UI Toolkit rebinding screen using `PerformInteractiveRebinding` and
//!   `SaveBindingOverridesAsJson`), compiles, and optionally adds it to a scene.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` falls through to [`dispatch`].

use crate::Ctx;
use anyhow::{bail, Context, Result};
use base64::Engine as _;
use serde_json::{json, Value};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use studio_core::Role;

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "accessibility_audit",
        description: "Accessibility audit of the game: WCAG contrast + minimum font size for UI Toolkit (UXML/USS) and — with the Unity Editor open — uGUI/TextMeshPro text measured on a screenshot; keyboard/mouse AND gamepad bindings for every Input System action, hold/multi-tap actions, a control-rebinding screen, subtitles for every voice clip, colour-vision-deficiency collisions (protan/deutan/tritan preview sheet returned as an image) and, with flashTest, a WCAG 3-flashes-per-second check on captured Play Mode frames. Writes Docs/ACCESSIBILITY.md (+ Docs/QA/accessibility.json) when your role may.",
        schema: || obj(json!({
            "screenshot": {"type":"string","description":"PNG in the worktree to analyse instead of a fresh Game view capture"},
            "live": {"type":"boolean","description":"use the running Unity Editor (default true when it is online)"},
            "flashTest": {"type":"object","properties":{"seconds":{"type":"number"},"fps":{"type":"integer"},"scenePath":{"type":"string"}},"description":"capture Play Mode frames and check for flashing (enters Play Mode if needed)"},
            "minFontPx": {"type":"number","description":"warning threshold at 1080p (default 18)"},
            "write": {"type":"boolean","description":"write the report files (default true)"}
        }), &[]),
    },
    Tool {
        name: "input_rebind_ui_create",
        description: "Add a player-facing control rebinding screen: installs the deterministic 'accessibility' starter kit (Assets/_Project/Scripts/Starter/Accessibility/RebindingScreen.cs — UI Toolkit, InputActionRebindingExtensions.PerformInteractiveRebinding, Esc cancels, per-binding/global reset, overrides saved with SaveBindingOverridesAsJson in PlayerPrefs), compiles, and with scenePath + actionsAsset adds a RebindingScreen object wired to the asset. Open it from your settings menu with RebindingScreen.SetOpen(true).",
        schema: || obj(json!({
            "scenePath": {"type":"string","description":"Assets/_Project/Scenes/<Scene>.unity to add the screen to (optional)"},
            "actionsAsset": {"type":"string","description":"Assets/.../<Name>.inputactions to rebind (required with scenePath)"},
            "objectName": {"type":"string"}
        }), &[]),
    },
];

/// Roles that should get each tool (mirror of `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::QaTelemetry, &["accessibility_audit"]),
    (Role::UiDesign2d, &["accessibility_audit"]),
    (Role::UnitySystems, &["input_rebind_ui_create"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

/// `None` when `name` is not one of these tools.
pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Option<Result<Value>> {
    match name {
        "accessibility_audit" => Some(audit(ctx, a).await),
        "input_rebind_ui_create" => Some(rebind_ui(ctx, a).await),
        _ => None,
    }
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

async fn audit(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let bridge = ctx.bridge();
    let live = a.get("live").and_then(Value::as_bool).unwrap_or(true) && bridge.is_online();
    let mut notes: Vec<String> = vec![];
    if a.get("live").and_then(Value::as_bool).unwrap_or(true) && !live {
        notes.push("Unity Editor is not open on this worktree: uGUI/TextMeshPro, screenshot and flash checks were skipped".into());
    }

    let mut ui_dump = None;
    let mut shot: Option<PathBuf> = None;
    if let Some(p) = s(&a, "screenshot") {
        shot = Some(ctx.read_path(p)?.0);
    }
    if live {
        match bridge.call_live("ui_colors_dump", json!({}), &ctx.bridge_opts(60)).await.and_then(|r| r.into_result()) {
            Ok(v) => ui_dump = Some(v),
            Err(e) => notes.push(format!("ui_colors_dump failed (bridge older than 0.6.0?): {e:#}")),
        }
        if shot.is_none() {
            let playing = bridge.heartbeat().is_some_and(|h| h.is_playing);
            let args = if playing { json!({"view": "game"}) } else { json!({"view": "camera", "width": 1920, "height": 1080}) };
            match bridge.call_live("screenshot", args, &ctx.bridge_opts(60)).await.and_then(|r| r.into_result()) {
                Ok(v) => shot = v.get("path").and_then(Value::as_str).map(PathBuf::from),
                Err(e) => notes.push(format!("screenshot failed: {e:#}")),
            }
            if !playing {
                notes.push("screenshot rendered from the main camera in Edit Mode — enter Play Mode first to include runtime UI".into());
            }
        }
    }

    let mut frames_dir: Option<(PathBuf, f32)> = None;
    if let Some(ft) = a.get("flashTest").filter(|v| v.is_object()) {
        if !live {
            notes.push("flashTest needs the Unity Editor open".into());
        } else {
            let fps = ft.get("fps").and_then(Value::as_u64).unwrap_or(15).clamp(10, 30) as u32;
            let secs = ft.get("seconds").and_then(Value::as_f64).unwrap_or(3.0).clamp(1.0, 20.0);
            let mut args = json!({"count": (secs * fps as f64).round() as u64, "fps": fps});
            if let Some(sp) = ft.get("scenePath").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let (_, rel) = ctx.read_path(sp)?;
                args["scenePath"] = json!(rel);
            }
            let r = bridge.call_live("capture_frames", args, &ctx.bridge_opts(300)).await?.into_result()?;
            let dir = r.get("outDir").and_then(Value::as_str).context("capture_frames returned no outDir")?;
            frames_dir = Some((PathBuf::from(dir), fps as f32));
        }
    }

    let root = ctx.worktree.clone();
    let previews = ctx.previews_dir("a11y");
    let project = ctx.project.clone();
    let idea = ctx.idea.clone();
    let role = ctx.role;
    let min_font = a.get("minFontPx").and_then(Value::as_f64).map(|v| v as f32);
    let shot2 = shot.clone();
    let (report, sheet) = tokio::task::spawn_blocking(move || -> Result<_> {
        let mut opts = studio_media::a11y_audit::AuditOptions::default();
        if let Some(m) = min_font {
            opts.min_font_px_warn = m.max(opts.min_font_px_error);
        }
        let img = match &shot2 {
            Some(p) => Some(image::open(p).with_context(|| format!("open {}", p.display()))?.to_rgba8()),
            None => None,
        };
        let flash = match &frames_dir {
            Some((d, fps)) => Some(studio_media::a11y::analyse_flashes(&studio_media::a11y_audit::load_frames(d, 1200)?, *fps)),
            None => None,
        };
        let live_in = studio_media::a11y_audit::LiveInputs { ui_dump: ui_dump.as_ref(), screenshot: img.as_ref(), flash };
        let report = studio_media::a11y_audit::audit(&root, &opts, &live_in)?;
        let sheet = match &img {
            Some(i) => {
                std::fs::create_dir_all(&previews)?;
                let sheet = studio_media::a11y::cvd_sheet(i, 640);
                let png = studio_media::exposure::encode_png(sheet.width(), sheet.height(), sheet.into_raw())?;
                let mut file = tempfile::Builder::new().prefix("cvd-").suffix(".png").tempfile_in(&previews)?;
                file.write_all(&png)?;
                let (_, path) = file.keep()?;
                let receipt = idea.as_deref().map(|idea| {
                    studio_core::tool_preview::write_accessibility_preview(&project, &root, idea, role, &png)
                });
                Some((path, png, receipt))
            }
            None => None,
        };
        Ok((report, sheet))
    })
    .await??;

    let mut written = vec![];
    if a.get("write").and_then(Value::as_bool).unwrap_or(true) {
        let project = ctx.worktree.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Game".into());
        let md = studio_media::a11y_audit::to_markdown(&report, &project, &studio_media::a11y_audit::utc_today());
        for (rel, body) in [("Docs/ACCESSIBILITY.md", md), ("Docs/QA/accessibility.json", serde_json::to_string_pretty(&report)?)] {
            match ctx.write_path(rel) {
                Ok((abs, rel)) => {
                    std::fs::create_dir_all(abs.parent().context("report path")?)?;
                    std::fs::write(&abs, body)?;
                    written.push(rel);
                }
                Err(e) => notes.push(format!("not written: {e:#}")),
            }
        }
    }

    let mut v = json!({
        "passed": report.passed(),
        "counts": report.counts,
        "checks": report.checks,
        "skipped": report.skipped,
        "findings": report.findings.iter().take(80).collect::<Vec<_>>(),
        "truncated": report.findings.len() > 80,
        "colorVision": report.color_vision,
        "flash": report.flash,
        "written": written,
        "notes": notes,
    });
    if let Some((p, png, receipt)) = sheet {
        v["cvdSheet"] = json!(p.to_string_lossy().replace('\\', "/"));
        v["cvdSheetLayout"] = json!("2 columns: original | protanopia / deuteranopia | tritanopia / achromatopsia");
        v["__image_inline"] = json!({
            "data": base64::engine::general_purpose::STANDARD.encode(png),
            "mimeType": "image/png",
        });
        match receipt {
            Some(Ok(receipt)) => v["previewReceipt"] = json!(receipt),
            Some(Err(error)) => {
                tracing::warn!(%error, "Could not save the color vision comparison");
                v["previewStatus"] = json!("The comparison was generated but could not be saved for Review.");
            }
            None => {}
        }
    }
    v["next"] = json!("Fix errors first (contrast < 3:1, text < 12 px, flashing), then warnings. Missing rebinding screen: ask the Unity Systems agent to run input_rebind_ui_create.");
    Ok(v)
}

fn check_scene(rel: &str) -> Result<()> {
    if !rel.starts_with("Assets/") || !rel.ends_with(".unity") {
        bail!("scenePath must be an Assets/.../*.unity scene, got `{rel}`");
    }
    Ok(())
}

async fn rebind_ui(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let kit = studio_core::unity_requests::starter_kit("accessibility").context("accessibility starter kit missing from this build")?;
    for (file, _) in kit.files() {
        ctx.write_path(&format!("{}/{file}", kit.install_dir()))?;
    }
    let scene = match s(&a, "scenePath") {
        Some(p) => {
            let (_, rel) = ctx.read_path(p)?;
            check_scene(&rel)?;
            Some(rel)
        }
        None => None,
    };
    let actions = match s(&a, "actionsAsset") {
        Some(p) => {
            let (abs, rel) = ctx.read_path(p)?;
            if !rel.starts_with("Assets/") || !rel.ends_with(".inputactions") || !abs.is_file() {
                bail!("actionsAsset must be an existing Assets/.../*.inputactions file, got `{rel}`");
            }
            Some(rel)
        }
        None => None,
    };
    if scene.is_some() && actions.is_none() {
        bail!("pass actionsAsset (the .inputactions to rebind) together with scenePath");
    }
    let root = ctx.worktree.clone();
    let report = tokio::task::spawn_blocking(move || studio_core::unity_requests::install_starter_kit(&root, "accessibility")).await??;
    let mut out = json!({ "installed": report });
    let compile = ctx.bridge().call("compile", json!({ "timeoutSec": 300 }), &ctx.bridge_opts(330)).await?.into_result()?;
    let errors = compile.get("errors").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
    out["compile"] = json!({ "succeeded": compile.get("succeeded"), "errors": compile.get("errors") });
    if errors > 0 {
        out["next"] = json!("Fix the compile errors (is com.unity.inputsystem ≥ 1.1 installed?), then call input_rebind_ui_create again.");
        return Ok(out);
    }
    if let (Some(scene), Some(actions)) = (scene, actions) {
        let name = s(&a, "objectName").unwrap_or("RebindingScreen").to_string();
        let b = ctx.bridge();
        let opts = ctx.bridge_opts(120);
        let mut steps = vec![];
        for args in [
            json!({"assetPath": scene, "op": "create_child", "objectPath": "", "name": name}),
            json!({"assetPath": scene, "op": "add_component", "objectPath": name, "component": "Game.Starter.Accessibility.RebindingScreen"}),
            json!({"assetPath": scene, "op": "set_field", "objectPath": name, "component": "Game.Starter.Accessibility.RebindingScreen", "field": "actions", "assetRef": {"path": actions}}),
        ] {
            steps.push(b.call("prefab_wire", args, &opts).await?.into_result()?);
        }
        out["attached"] = json!({ "scene": scene, "object": name, "actions": actions, "steps": steps });
        out["next"] = json!("Call FindAnyObjectByType<Game.Starter.Accessibility.RebindingScreen>().SetOpen(true) from the settings/pause menu (add a 'Controls' button). Verify in Play Mode with unity_screenshot.");
    } else {
        out["next"] = json!("Add a RebindingScreen to a startup scene (scenePath + actionsAsset) so saved overrides load at boot, and open it from the settings menu with SetOpen(true).");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_and_roles() {
        let mut seen = std::collections::HashSet::new();
        for t in TOOLS {
            assert!(seen.insert(t.name));
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(seen.contains(t));
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        assert!(!Role::Modeling3d.may_call("accessibility_audit"));
        assert!(check_scene("Assets/_Project/Scenes/Main.unity").is_ok());
        assert!(check_scene("Packages/x.unity").is_err());
    }

    #[test]
    fn kit_paths_are_writable_by_unity_systems() {
        let kit = studio_core::unity_requests::starter_kit("accessibility").unwrap();
        let g = studio_core::guard::WriteGuard::new(Role::UnitySystems, Some("idea-0001-a11y"));
        for (f, _) in kit.files() {
            assert!(g.check_rel(&format!("{}/{f}", kit.install_dir())).is_allowed(), "{f}");
        }
        // QA may write the report files
        let qa = studio_core::guard::WriteGuard::new(Role::QaTelemetry, Some("idea-0001-a11y"));
        assert!(qa.check_rel("Docs/ACCESSIBILITY.md").is_allowed());
        assert!(qa.check_rel("Docs/QA/accessibility.json").is_allowed());
    }
}
