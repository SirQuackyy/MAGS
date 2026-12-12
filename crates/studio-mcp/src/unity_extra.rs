//! Unity tools added with com.studio.agentbridge 0.3.0/0.4.0: `.unitypackage` imports,
//! ASCII-grid level blockouts, starter kits (+ playable starter scenes), sprite-sheet
//! slicing and frame-by-frame sprite animation clips.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` falls through to
//! [`dispatch`] before reporting an unknown tool. The role allowlists in
//! `studio-core/src/roles.rs` decide who sees each tool (checked again in `tools::call`).

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::Role;

pub struct ExtraTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ExtraTool] = &[
    ExtraTool {
        name: "unity_import_unitypackage",
        description: "Import a .unitypackage (Asset Store download, CC0 pack) that is staged under _Staging/ into the project without the import dialog. Returns every asset path the package contains — check them against the style bible and budgets before using them.",
        schema: || obj(json!({"path": {"type":"string","description":"_Staging/<idea>/.../Pack.unitypackage"}, "timeoutSec": {"type":"integer"}}), &["path"]),
    },
    ExtraTool {
        name: "unity_blockout",
        description: "Greybox a level in the open scene from an ASCII grid (row 0 = far/top edge). Default legend: '#' wall, '.' floor, '=' platform, 'S' spawn, 'P'/'C' pickup, 'E' enemy, 'G'/'X' goal, 'H'/'^'/'~' hazard, ' ' empty. 3d: primitives + colliders + flat blockout materials; 2d: sprite tiles + BoxCollider2D, '=' becomes a one-way platform. Runs of equal tiles are merged. Undoable; saves the scene.",
        schema: || obj(json!({
            "grid": {"type":"array","items":{"type":"string"},"description":"one string per row"},
            "legend": {"type":"object","description":"char -> floor|wall|platform|spawn|pickup|enemy|goal|hazard|empty"},
            "mode": {"type":"string","enum":["3d","2d"]},
            "cellSize": {"type":"number"}, "wallHeight": {"type":"number"}, "platformHeight": {"type":"number"},
            "name": {"type":"string","description":"root object name (default Blockout)"},
            "parent": {"type":"string","description":"hierarchy path of an active parent"},
            "replace": {"type":"boolean"}, "save": {"type":"boolean"},
            "origin": {"type":"array","items":{"type":"number"}},
            "materialColors": {"type":"object","description":"type -> #RRGGBB"}
        }), &["grid"]),
    },
    ExtraTool {
        name: "unity_starter_kit_install",
        description: "Install a deterministic, tested C# starter kit into Assets/_Project/Scripts/Starter/ (no agent time): core (input, event channels, save system, audio manager, scene loader, pools, state machine, health, cooldowns, pause/settings menu), third-person, first-person, platformer-2d, top-down, multiplayer (Netcode for GameObjects: NetworkManager on 127.0.0.1, player prefab, RPC/NetworkVariable samples — compiles once the packages it lists are added), feel (camera shake, hit-stop, squash & stretch, flash, particle bursts, tweens — see feel_apply), steam (Steamworks achievements/stats/cloud saves/rich presence/Workshop + data-only mod loader; test backend without Steam), credits (UI Toolkit credits screen reading the Licenses tab's generated credits.json), soak (SoakProbe for player-build soak tests started from the Soak tab), adaptive-music (MusicDirector: states, intensity layers, beat-synced transitions/stingers — build its assets with music_build), ai-behaviour (enemy behaviour trees: EnemyBrain with perception + Patrol/Chase/Attack/Flee/Search — trees from Design/ai via ai_tree_build), difficulty (dynamic difficulty director + parameter curves — tune with difficulty_profile / difficulty_fit), lipsync (LipSyncPlayer, VisemeMap, FaceIdle blinks, VoiceLibrary/VoiceLocale for voice lines + their viseme tracks), cameras (StudioCameraRig/StudioCameraDirector — build rigs with camera_rig_build), abilities (AbilityRunner, statuses, resources, damage — data from ability_build), environment (TimeOfDay, WeatherSystem, WaterVolume/BuoyantBody — build profiles with environment_build), vehicles (car/boat/hover controllers + VehicleProfile — tune with vehicle_profile / vehicle_apply), physics-fx (RagdollController + Destructible for ragdoll_build / destructible_build). System kits (menus & inventory, all UI Toolkit, gamepad navigable, localization-ready, themed by ui-kit's StarterTheme.uss): settings-menu, save-slots-ui, pause-menu, main-menu, photo-mode, inventory — see system_kits_list for what each provides, then add them to a scene with unity_system_kit_hookup. Reuse these instead of writing new controllers. Never overwrites edited files. Run unity_compile afterwards.",
        // every bundled kit (the list grows with new kits; no hand-kept enum)
        schema: || obj(json!({"kit": {"type":"string","enum": studio_core::unity_requests::starter_kits().iter().map(|k| k.id).collect::<Vec<_>>()}}), &["kit"]),
    },
    ExtraTool {
        name: "unity_starter_scene",
        description: "Build a playable scene for an installed starter kit: greybox level, player with the kit controller, camera rig, and a Systems object (AudioManager, SceneLoader, PauseMenu). Saved to Assets/_Project/Scenes/Starter_<Kit>.unity and added to Build Settings.",
        schema: || obj(json!({
            "kit": {"type":"string","enum":["third-person","first-person","platformer-2d","top-down-2d","top-down-3d","multiplayer"]},
            "scenePath": {"type":"string"}, "overwrite": {"type":"boolean"}, "force": {"type":"boolean","description":"discard unsaved changes in open scenes"},
            "addToBuild": {"type":"boolean"}
        }), &["kit"]),
    },
    ExtraTool {
        name: "unity_sprite_slice",
        description: "Slice a texture in Assets/_Project/ into sprites: a regular grid (sprite sheets, animation strips; empty cells skipped) or explicit rects (e.g. the JSON from sprite_tool pack_atlas). Rect x/y are pixels from the TOP-left unless origin is bottom-left. Re-slicing keeps sprite IDs for unchanged names.",
        schema: || obj(json!({
            "path": {"type":"string"},
            "grid": {"type":"object","properties":{"cellWidth":{"type":"integer"},"cellHeight":{"type":"integer"},"padding":{},"offset":{"type":"array","items":{"type":"integer"}},"skipEmpty":{"type":"boolean"}}},
            "rects": {"type":"array","items":{"type":"object"}},
            "pivot": {"description":"[x,y] 0..1 or center|bottom-center|bottom-left|top-left|top-center"},
            "origin": {"type":"string","enum":["top-left","bottom-left"]},
            "namePrefix": {"type":"string"}, "pixelsPerUnit": {"type":"number"},
            "filterMode": {"type":"string","enum":["point","bilinear"]}
        }), &["path"]),
    },
    ExtraTool {
        name: "unity_sprite_animation",
        description: "Build a frame-by-frame AnimationClip (.anim) from a sliced sprite sheet in Assets/_Project/ (frames in natural name order, e.g. after unity_sprite_slice) or an explicit sprite list, at a locked fps (default: [capabilities.pixelfx] default_fps in .gamedev-agent/project.toml, else 12). Keys SpriteRenderer.m_Sprite (or a uGUI Image), sets loop time, and can create or extend an AnimatorController state. Rebuilding an existing clip keeps its GUID. Import the sheet with unity_import_settings preset sprite-pixel first for pixel art.",
        schema: || obj(json!({
            "path": {"type":"string","description":"sliced texture in Assets/_Project/ (all its sprites, natural order)"},
            "sprites": {"type":"array","items":{"type":"string"},"description":"explicit frames: \"Assets/_Project/.../sheet.png#sheet_3\" or single-sprite asset paths"},
            "fps": {"type":"number"}, "loop": {"type":"boolean"},
            "clipPath": {"type":"string","description":"Assets/_Project/.../<Name>.anim (default Assets/_Project/Art/Animations/<texture>.anim)"},
            "property": {"type":"string","enum":["SpriteRenderer","Image"]},
            "targetPath": {"type":"string","description":"child path of the animated object relative to the Animator (default: the Animator's own object)"},
            "namePrefix": {"type":"string"}, "from": {"type":"integer"}, "to": {"type":"integer"},
            "overwrite": {"type":"boolean"},
            "controllerPath": {"type":"string","description":"Assets/_Project/.../<Name>.controller — created if missing, else the state is added/updated"},
            "stateName": {"type":"string"}, "setDefault": {"type":"boolean"}
        }), &[]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (
        Role::UnitySystems,
        &["unity_import_unitypackage", "unity_blockout", "unity_starter_kit_install", "unity_starter_scene", "unity_sprite_slice", "unity_sprite_animation"],
    ),
    (Role::UiDesign2d, &["unity_sprite_slice", "unity_sprite_animation"]),
    (Role::AnimationRigging, &["unity_sprite_slice", "unity_sprite_animation"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().chain(crate::unity_playtest::TOOLS).chain(crate::unity_ai_play::TOOLS).chain(crate::unity_tweak::TOOLS).chain(crate::tutorial_tools::TOOLS).chain(crate::steam::TOOLS).chain(crate::unity_cinematics::TOOLS).map(|t| t.name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .chain(crate::unity_playtest::TOOLS)
        .chain(crate::unity_ai_play::TOOLS)
        .chain(crate::unity_tweak::TOOLS)
        .chain(crate::tutorial_tools::TOOLS)
        .chain(crate::steam::TOOLS)
        .chain(crate::unity_cinematics::TOOLS)
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn secs(a: &Value, default: u64, max: u64) -> u64 {
    a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(default).clamp(10, max)
}

/// `None` when `name` is not one of these tools.
pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Option<Result<Value>> {
    if crate::unity_playtest::contains(name) {
        return Some(crate::unity_playtest::run(ctx, name, a).await);
    }
    if crate::unity_ai_play::contains(name) {
        return Some(crate::unity_ai_play::run(ctx, name, a).await);
    }
    if crate::unity_tweak::contains(name) {
        return Some(crate::unity_tweak::run(ctx, name, a).await);
    }
    if crate::tutorial_tools::contains(name) {
        return Some(crate::tutorial_tools::run(ctx, name, a).await);
    }
    if crate::steam::contains(name) {
        return Some(crate::steam::run(ctx, name, a).await);
    }
    if crate::unity_cinematics::contains(name) {
        return Some(crate::unity_cinematics::run(ctx, name, a).await);
    }
    if !TOOLS.iter().any(|t| t.name == name) {
        return None;
    }
    Some(run(ctx, name, a).await)
}

async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "unity_import_unitypackage" => {
            let (abs, rel) = ctx.read_path(s(&a, "path").context("path is required")?)?;
            check_unitypackage(&rel)?;
            if !abs.is_file() {
                bail!("`{rel}` not found");
            }
            let t = secs(&a, 900, 3600);
            let mut r = ctx.bridge().call("import_unitypackage", json!({ "path": rel }), &ctx.bridge_opts(t)).await?.into_result()?;
            let imported: Vec<String> = r["imported"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
            // Keep the package's files through the post-turn sweep and the merge gate.
            if let Some(idea) = ctx.idea.as_deref() {
                studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &imported)?;
            }
            // Third-party code runs inside the Editor as soon as it compiles: make it visible.
            let code: Vec<&String> = imported.iter().filter(|p| { let l = p.to_ascii_lowercase(); l.ends_with(".cs") || l.ends_with(".dll") || l.ends_with(".asmdef") }).collect();
            if !code.is_empty() {
                r["containsCode"] = json!(code);
                r["warning"] = json!(format!("this package contains {} script/assembly file(s); they are listed in the PR/merge diff for human review", code.len()));
            }
            r["next"] = json!("Review the imported paths; move what you keep under Assets/_Project/ or Assets/ThirdParty/, record the license in Docs/CREDITS.md, then run unity_compile.");
            Ok(r)
        }
        "unity_blockout" => {
            let grid = a.get("grid").and_then(Value::as_array).context("grid must be an array of strings")?;
            check_grid(grid)?;
            let r = ctx.bridge().call("blockout", a.clone(), &ctx.bridge_opts(120)).await?.into_result()?;
            if let Some(idea) = ctx.idea.as_deref() {
                // flat-colour materials + the 2D square sprite live here
                studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &["Assets/_Project/Art/Materials/Blockout/BlockoutSquare.png".to_string()])?;
            }
            Ok(r)
        }
        "unity_starter_kit_install" => {
            let kit = s(&a, "kit").context("kit is required")?.to_owned();
            let k = studio_core::unity_requests::starter_kit(&kit).with_context(|| format!("unknown starter kit `{kit}`"))?;
            // The role allowlist must cover every file the kit (and its dependencies) writes.
            for dep in k.requires.iter().copied().chain(std::iter::once(k.id)) {
                let d = studio_core::unity_requests::starter_kit(dep).context("starter kit dependency")?;
                for (file, _) in d.files() {
                    ctx.write_path(&format!("{}/{file}", d.install_dir()))?;
                }
            }
            let root = ctx.worktree.clone();
            let id = k.id;
            let report = tokio::task::spawn_blocking(move || studio_core::unity_requests::install_starter_kit(&root, id)).await??;
            let mut v = serde_json::to_value(&report)?;
            v["next"] = json!(format!(
                "Run unity_compile, then unity_starter_scene{} to get a playable scene. Extend these scripts instead of duplicating them.",
                if k.scenes.is_empty() { String::new() } else { format!(" (kit: {})", k.scenes.join(" or ")) }
            ));
            if id == "multiplayer" {
                // the kit's assemblies compile only once Netcode for GameObjects is in the project
                let editor = std::fs::read_to_string(ctx.worktree.join("ProjectSettings/ProjectVersion.txt"))
                    .ok()
                    .and_then(|t| t.lines().find_map(|l| l.strip_prefix("m_EditorVersion:")).map(|v| v.trim().to_owned()));
                let settings = studio_core::capabilities::ProjectCapabilities::load(&ctx.worktree).unwrap_or_default().settings("netcode");
                let pkgs = studio_core::netcode::package_requirements(&settings, editor.as_deref(), &Default::default());
                v["packages"] = json!(pkgs.iter().map(|p| json!({"name": p.name, "version": p.spec, "why": p.why})).collect::<Vec<_>>());
                v["next"] = json!("unity_package_add each entry of `packages` (skip ones already in Packages/manifest.json), unity_compile, then unity_starter_scene {kit:\"multiplayer\"} (or unity_multiplayer_scene). Local tests listen on 127.0.0.1 only; run netcode_check before finishing.");
            }
            Ok(v)
        }
        "unity_starter_scene" => {
            let mut args = a.clone();
            if let Some(p) = s(&a, "scenePath") {
                let (_, rel) = ctx.read_path(p)?;
                check_scene_path(&rel)?;
                args["scenePath"] = json!(rel);
            }
            ctx.bridge().call("starter_scene", args, &ctx.bridge_opts(180)).await?.into_result()
        }
        "unity_sprite_slice" => {
            let (_, rel) = ctx.read_path(s(&a, "path").context("path is required")?)?;
            check_texture_path(&rel)?;
            if a.get("grid").is_none() && a.get("rects").is_none() {
                bail!("pass grid {{cellWidth, cellHeight}} or rects [{{name,x,y,w,h}}]");
            }
            let mut args = a.clone();
            args["path"] = json!(rel);
            ctx.bridge().call("sprite_slice", args, &ctx.bridge_opts(120)).await?.into_result()
        }
        "unity_sprite_animation" => {
            let mut args = a.clone();
            match (s(&a, "path"), a.get("sprites").and_then(Value::as_array)) {
                (Some(p), _) => {
                    let (_, rel) = ctx.read_path(p)?;
                    check_texture_path(&rel)?;
                    args["path"] = json!(rel);
                }
                (None, Some(list)) if !list.is_empty() => {
                    let mut out = vec![];
                    for v in list {
                        let full = v.as_str().context("sprites[] entries must be strings")?;
                        let (file, frag) = full.split_once('#').map(|(f, n)| (f, Some(n))).unwrap_or((full, None));
                        let (_, rel) = ctx.read_path(file)?;
                        check_texture_path(&rel)?;
                        out.push(match frag { Some(n) => format!("{rel}#{n}"), None => rel });
                    }
                    args["sprites"] = json!(out);
                }
                _ => bail!("pass path (a sliced texture) or sprites [..]"),
            }
            for (key, ext) in [("clipPath", ".anim"), ("controllerPath", ".controller")] {
                if let Some(p) = s(&a, key) {
                    let (_, rel) = ctx.read_path(p)?;
                    check_project_asset(&rel, ext)?;
                    args[key] = json!(rel);
                }
            }
            if a.get("fps").is_none() {
                args["fps"] = json!(default_fps(&ctx.project));
            }
            ctx.bridge().call("sprite_animation", args, &ctx.bridge_opts(120)).await?.into_result()
        }
        other => bail!("unknown tool `{other}`"),
    }
}

/// `[capabilities.pixelfx] default_fps` from `.gamedev-agent/project.toml`, else 12.
fn default_fps(project: &std::path::Path) -> f64 {
    std::fs::read_to_string(project.join(".gamedev-agent").join("project.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| {
            let v = t.get("capabilities")?.get("pixelfx")?.get("default_fps")?.clone();
            v.as_float().or_else(|| v.as_integer().map(|i| i as f64))
        })
        .filter(|f| *f > 0.0 && *f <= 240.0)
        .unwrap_or(12.0)
}

fn check_project_asset(rel: &str, ext: &str) -> Result<()> {
    if !rel.starts_with("Assets/_Project/") || !rel.to_ascii_lowercase().ends_with(ext) {
        bail!("`{rel}` must be an Assets/_Project/.../*{ext} path");
    }
    Ok(())
}

fn check_unitypackage(rel: &str) -> Result<()> {
    if !rel.to_ascii_lowercase().ends_with(".unitypackage") {
        bail!("`{rel}` is not a .unitypackage");
    }
    if !rel.starts_with("_Staging/") {
        bail!("stage the package under _Staging/<idea>/ first (asset_library_fetch does this), got `{rel}`");
    }
    Ok(())
}

fn check_grid(grid: &[Value]) -> Result<()> {
    if grid.is_empty() || grid.len() > 256 {
        bail!("grid must have 1..=256 rows");
    }
    let mut cells = 0usize;
    for (i, row) in grid.iter().enumerate() {
        let r = row.as_str().with_context(|| format!("grid[{i}] must be a string"))?;
        let n = r.chars().count();
        if n > 256 {
            bail!("grid[{i}] is wider than 256 cells");
        }
        cells += n;
    }
    if cells > 40_000 {
        bail!("grid has {cells} cells (max 40000); use a larger cellSize");
    }
    Ok(())
}

fn check_scene_path(rel: &str) -> Result<()> {
    if !rel.starts_with("Assets/_Project/Scenes/") || !rel.ends_with(".unity") {
        bail!("scenePath must be Assets/_Project/Scenes/<Name>.unity, got `{rel}`");
    }
    Ok(())
}

fn check_texture_path(rel: &str) -> Result<()> {
    let lower = rel.to_ascii_lowercase();
    if !rel.starts_with("Assets/_Project/") {
        bail!("`{rel}` must be under Assets/_Project/");
    }
    if ![".png", ".psd", ".tga", ".jpg", ".jpeg"].iter().any(|e| lower.ends_with(e)) {
        bail!("`{rel}` must be a .png/.psd/.tga/.jpg texture");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_are_objects_and_names_unique() {
        let mut seen = std::collections::HashSet::new();
        for t in TOOLS {
            assert!(seen.insert(t.name), "{}", t.name);
            assert_eq!((t.schema)()["type"], "object");
            assert!(t.name.starts_with("unity_"));
        }
        for (_, tools) in ROLE_TOOLS {
            for n in *tools {
                assert!(seen.contains(n), "{n}");
            }
        }
    }

    #[test]
    fn argument_validation() {
        assert!(check_unitypackage("_Staging/i1/models/Pack.unitypackage").is_ok());
        assert!(check_unitypackage("Assets/Pack.unitypackage").is_err());
        assert!(check_unitypackage("_Staging/i1/a.zip").is_err());
        assert!(check_grid(&[json!("#..#"), json!("#S.#")]).is_ok());
        assert!(check_grid(&[]).is_err());
        assert!(check_grid(&[json!(3)]).is_err());
        assert!(check_grid(&[json!("x".repeat(300))]).is_err());
        assert!(check_scene_path("Assets/_Project/Scenes/Starter_FPS.unity").is_ok());
        assert!(check_scene_path("Assets/Scenes/A.unity").is_err());
        assert!(check_texture_path("Assets/_Project/Art/Sprites/hero_sheet.png").is_ok());
        assert!(check_texture_path("Assets/_Project/Art/Sprites/hero.fbx").is_err());
        assert!(check_project_asset("Assets/_Project/Art/Animations/fx/Burst.anim", ".anim").is_ok());
        assert!(check_project_asset("Assets/Other/Burst.anim", ".anim").is_err());
        assert!(check_project_asset("Assets/_Project/Art/Animations/Burst.controller", ".anim").is_err());
    }

    #[test]
    fn default_fps_reads_project_toml() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(default_fps(tmp.path()), 12.0);
        std::fs::create_dir_all(tmp.path().join(".gamedev-agent")).unwrap();
        std::fs::write(tmp.path().join(".gamedev-agent/project.toml"), "[capabilities.pixelfx]\nenabled = true\ndefault_fps = 15\n").unwrap();
        assert_eq!(default_fps(tmp.path()), 15.0);
        std::fs::write(tmp.path().join(".gamedev-agent/project.toml"), "[capabilities.pixelfx]\ndefault_fps = 999\n").unwrap();
        assert_eq!(default_fps(tmp.path()), 12.0, "out-of-range values fall back");
    }
}
