//! Gameplay camera designer + ability & weapon designer tools (com.studio.agentbridge 0.9.0).
//!
//! Every action of the studio's Cameras and Abilities tabs is available to agents:
//!
//! * `camera_rig` — list / get (plan + diagram numbers) / presets / validate / save /
//!   from_preset / keep_live (write a value tuned in Play Mode back into the TOML).
//! * `camera_rig_build` — build `CameraRig_<set>` in the Editor (Cinemachine 3/2 or the kit).
//! * `camera_rig_live` — Play Mode status / set a value / switch state.
//! * `camera_rig_preview` — render each rig's view to a contact sheet.
//! * `ability_design` — list / get (with plain-language summaries) / template / validate / save.
//! * `ability_balance` — DPS, time-to-kill matrix, per-level curves, outliers.
//! * `ability_build` — write the ScriptableObjects (+ kit) and, with Unity open, import them.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true to [`run`]. Role allowlists live in `studio-core/src/roles.rs`; write
//! actions go through `Ctx::write_path`, so read-only roles (ideation) are refused there.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::abilities::{self, AbilitySet};
use studio_core::camera_rig::{self, CameraSet};
use studio_core::Role;

pub struct DesignTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[DesignTool] = &[
    DesignTool {
        name: "camera_rig",
        description: "Gameplay camera sets in Design/cameras/<name>.toml — one [[rig]] per camera state (kind: third-person, first-person, top-down, isometric, side-scroller, lock-on, aim, cinematic) with follow/look_at hierarchy paths, fov, distance, shoulder_offset, damping, dead_zone/soft_zone/look_ahead/bounds (side-scroller), targets + framing_size (lock-on), noise (none|handheld|strong), cutscene (cinematic hand-off), plus [[transition]] blends {from (id or *), to, blend seconds, style cut|ease-in-out|ease-in|ease-out|linear}. Actions: list; get {name} → set, build plan (components per Cinemachine 3 / 2.x / fallback) and diagram numbers (view size, dead-zone size in world units, camera travel inside bounds); presets (action-3rd-person, cozy-isometric, tight-platformer, twin-stick); validate/save {toml | set}; from_preset {preset, name}; keep_live {name, rig, field, value} (write a value tuned with camera_rig_live back into the file). Gameplay code switches states with StudioCameraDirector.Main.SetState(\"<rig id>\").",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","presets","validate","save","from_preset","keep_live"]},
            "name": {"type":"string"},
            "toml": {"type":"string","description":"validate/save: the set as TOML text"},
            "set": {"type":"object","description":"validate/save: the set as JSON (same keys as the TOML: name, default_state, default_blend, shake, rig:[…], transition:[…])"},
            "preset": {"type":"string"},
            "rig": {"type":"string","description":"keep_live: rig id"},
            "field": {"type":"string","description":"keep_live: fov | orthoSize | distance | damping | aimDamping | shoulderOffset | cameraSide | deadZone | softZone | lookAhead | framingSize | noiseAmplitude"},
            "value": {"description":"keep_live: number or [x,y(,z)]"}
        }), &["action"]),
    },
    DesignTool {
        name: "camera_rig_build",
        description: "Build a camera set in the open Unity scene (or scenePath): CameraRig_<name> with Rig_<id> children (the cameras starter kit's StudioCameraRig; with Cinemachine 3 or 2.x a configured Cinemachine camera each, custom blends on the CinemachineBrain), StudioCameraDirector for state switching, and the feel kit's CameraShake when shake = \"feel\". Installs the cameras kit first when missing (Unity compiles it). Rebuilding replaces the previous rig. Check framing with camera_rig_preview; tune in Play Mode with camera_rig_live.",
        schema: || obj(json!({
            "name": {"type":"string"},
            "scenePath": {"type":"string","description":"Assets/….unity (default: the active scene)"},
            "save": {"type":"boolean","description":"save the scene (default true)"}
        }), &["name"]),
    },
    DesignTool {
        name: "camera_rig_live",
        description: "Camera rigs while the game runs (Play Mode; status also works in Edit Mode): status → live state + each rig's tunable values; set {rig, field, value} changes a rig now (fov, orthoSize, distance, damping [x,y,z], aimDamping [h,v], shoulderOffset [x,y,z], cameraSide -1..1, deadZone [w,h], softZone [w,h], lookAhead, framingSize, noiseAmplitude); state {rig} switches the live camera. Values tuned live are lost when Play Mode ends — keep good ones with camera_rig action=keep_live.",
        schema: || obj(json!({
            "name": {"type":"string","description":"camera set name"},
            "action": {"type":"string","enum":["status","set","state"]},
            "rig": {"type":"string","description":"set: rig id; state: the rig id to switch to"},
            "field": {"type":"string"},
            "value": {}
        }), &["name","action"]),
    },
    DesignTool {
        name: "camera_rig_preview",
        description: "Render what the main camera sees from each rig of a built camera set (or one rig) in Edit Mode and compose a contact sheet PNG — check framing, dead zones and offsets after camera_rig_build.",
        schema: || obj(json!({
            "name": {"type":"string"},
            "rig": {"type":"string","description":"only this rig id"},
            "width": {"type":"integer"}, "height": {"type":"integer"}
        }), &["name"]),
    },
    DesignTool {
        name: "ability_design",
        description: "Abilities & weapons in Design/abilities/<name>.toml: damage_types, [[resource]] {id, max, regen}, [stats] {power = {base, per_level}}, [[status]] {id, duration, tick, tick_damage, damage_type, max_stacks, modifiers}, [[archetype]] enemy {id, hp, armor, resist = {fire = 0.25}}, and [[ability]] {id, name, kind ability|weapon, cost {resource, amount}, cooldown, windup, active, recovery, targeting self|direction|target|area|projectile, range, radius, projectile_speed, hits, magazine, reload, fire_rate, combo_next, combo_window, combo_only, unlock_level, hooks {vfx, sfx, animation, feel}} with [[ability.effect]] {kind damage|heal|status|knockback|spawn|modifier, amount, damage_type, scaling {stat, per_point}, status, stacks, force, prefab, stat, mode add|multiply, value, duration, target target|self}. Actions: list; get {name} → set + one plain-language line per ability + problems; template → a complete starter set; validate/save {toml | set}.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","template","validate","save"]},
            "name": {"type":"string"},
            "toml": {"type":"string"},
            "set": {"type":"object","description":"the set as JSON (same keys as the TOML; tables as arrays: resource, status, archetype, ability with effect)"}
        }), &["action"]),
    },
    DesignTool {
        name: "ability_balance",
        description: "Balance numbers for an ability set (saved `name`, or `toml` to try a change without saving): sustained DPS per ability (direct + damage over time at steady stacks; cycle = max(cooldown, cast), capped by resource regen; weapons by fire rate + magazine/reload), time-to-kill matrix vs every archetype at `level`, DPS by level 1..max_level (`curve` for one ability, for progression/balance_simulate models), and findings: outliers (> 3× median DPS), free spam loops, unreachable combo-only abilities, endless combo loops. Use it to justify numbers in pitches and before building.",
        schema: || obj(json!({
            "name": {"type":"string"},
            "toml": {"type":"string"},
            "level": {"type":"integer"},
            "ability": {"type":"string","description":"only this ability (and its per-level curve)"},
            "archetype": {"type":"string","description":"curve against this archetype"}
        }), &[]),
    },
    DesignTool {
        name: "ability_build",
        description: "Write an ability set's ScriptableObjects into Assets/_Project/Abilities/<name>/ (AbilityDefinition per ability, StatusEffectDefinition, ResistanceProfile per archetype, <name>_Database) for the abilities starter kit (installed when missing), removing assets of deleted entries. With Unity open it compiles a newly installed kit and imports the assets (links spawn prefabs, checks every asset loads). Runtime: AbilityRunner.TryActivate(\"fireball\"), ResourcePool, StatBlock, StatusEffectController, DamageReceiver (+ the core kit's Health).",
        schema: || obj(json!({
            "name": {"type":"string"}
        }), &["name"]),
    },
];

/// Roles that should get each tool (mirror of `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["camera_rig", "camera_rig_build", "camera_rig_live", "camera_rig_preview", "ability_design", "ability_balance", "ability_build"]),
    (Role::AnimationRigging, &["camera_rig", "camera_rig_build", "camera_rig_live", "camera_rig_preview"]),
    (Role::IdeationGeneralist, &["camera_rig", "ability_design", "ability_balance"]),
    (Role::QaTelemetry, &["camera_rig_live", "ability_balance"]),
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

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "camera_rig" => camera_rig(&ctx, &a).await,
        "camera_rig_build" => camera_rig_build(&ctx, &a).await,
        "camera_rig_live" => camera_rig_live(&ctx, &a).await,
        "camera_rig_preview" => camera_rig_preview(&ctx, &a).await,
        "ability_design" => ability_design(&ctx, &a).await,
        "ability_balance" => ability_balance(&ctx, &a),
        "ability_build" => ability_build(&ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

// ------------------------------------------------------------------ cameras

/// Set from `toml` text or a `set` object.
pub fn camera_set_arg(a: &Value) -> Result<CameraSet> {
    if let Some(t) = s(a, "toml") {
        return camera_rig::parse(t);
    }
    let v = a.get("set").filter(|v| v.is_object()).context("pass `toml` (text) or `set` (object)")?;
    serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("set: {e}"))
}

/// Numbers the UI draws and agents reason with: view size, dead/soft zone sizes, camera travel.
pub fn diagram(set: &CameraSet) -> Value {
    let rigs: Vec<Value> = set
        .rigs
        .iter()
        .map(|r| {
            let st = camera_rig::resolve(r);
            let view = camera_rig::view_size(&st, set.aspect);
            let (dz, sz) = camera_rig::zone_world_sizes(&st, set.aspect);
            let travel = st.bounds.as_ref().map(|b| camera_rig::camera_travel(b, view));
            json!({
                "id": r.id,
                "kind": r.kind.map(|k| k.name()),
                "viewSize": [round2(view[0]), round2(view[1])],
                "deadZoneWorld": [round2(dz[0]), round2(dz[1])],
                "softZoneWorld": [round2(sz[0]), round2(sz[1])],
                "cameraTravel": travel.map(|t| t.map(|b| json!({"min": b.min, "max": b.max})).unwrap_or(json!("view larger than bounds"))),
                "followOffset": r.kind.and_then(|k| camera_rig::fixed_angle_offset(k, &st)),
            })
        })
        .collect();
    json!({ "aspect": set.aspect, "rigs": rigs })
}

fn round2(v: f32) -> f64 {
    ((v as f64) * 100.0).round() / 100.0
}

fn plan_summary(p: &camera_rig::RigPlan) -> Value {
    json!({
        "root": p.root_name,
        "defaultState": p.default_state,
        "defaultBlend": {"style": p.default_blend.style.name(), "seconds": p.default_blend.time},
        "blends": p.blends.iter().map(|b| json!({"from": b.from, "to": b.to, "style": b.style.name(), "seconds": b.time})).collect::<Vec<_>>(),
        "rigs": p.rigs.iter().map(|r| json!({
            "id": r.id, "kind": r.kind.name(), "object": r.object_name, "follow": r.follow, "priority": r.priority,
            "cinemachine3": r.components.cinemachine3, "cinemachine2": r.components.cinemachine2, "fallback": r.components.fallback,
            "followOffset": r.follow_offset, "rotationEuler": r.rotation_euler, "cutsceneRoot": r.cutscene_root, "returnTo": r.return_to, "notes": r.notes,
        })).collect::<Vec<_>>(),
        "warnings": p.warnings,
    })
}

async fn save_camera_set(ctx: &Ctx, set: CameraSet) -> Result<String> {
    if !camera_rig::valid_name(&set.name) {
        bail!("set name (A–Z a–z 0–9 - _) before saving");
    }
    ctx.write_path(&camera_rig::set_rel(&set.name))?;
    let root = ctx.worktree.clone();
    tokio::task::spawn_blocking(move || camera_rig::save(&root, &set)).await?
}

async fn camera_rig(ctx: &Ctx, a: &Value) -> Result<Value> {
    let action = s(a, "action").context("action is required")?;
    match action {
        "list" => {
            let root = ctx.worktree.clone();
            let l = tokio::task::spawn_blocking(move || camera_rig::list(&root)).await?;
            Ok(json!({
                "dir": camera_rig::RIGS_DIR,
                "sets": l.iter().map(|e| json!({"name": e.name, "path": e.path, "rigs": e.set.as_ref().map(|s| s.rigs.iter().map(|r| json!({"id": r.id, "kind": r.kind.map(|k| k.name())})).collect::<Vec<_>>()), "issues": e.issues})).collect::<Vec<_>>(),
                "presets": camera_rig::PRESETS.iter().map(|p| p.id).collect::<Vec<_>>(),
            }))
        }
        "get" => {
            let n = s(a, "name").context("name is required")?;
            let e = camera_rig::find(&ctx.worktree, n)?;
            let set = e.set.clone();
            Ok(json!({
                "path": e.path,
                "set": e.set,
                "issues": e.issues,
                "plan": set.as_ref().map(|st| match camera_rig::plan(st) { Ok(p) => plan_summary(&p), Err(err) => json!({"error": format!("{err:#}")}) }),
                "diagram": set.as_ref().map(diagram),
                "kinds": camera_rig::RigKind::ALL.iter().map(|k| json!({"kind": k.name(), "what": k.blurb()})).collect::<Vec<_>>(),
            }))
        }
        "presets" => Ok(json!({ "presets": camera_rig::PRESETS.iter().map(|p| json!({"id": p.id, "title": p.title, "summary": p.summary, "toml": p.toml})).collect::<Vec<_>>() })),
        "validate" => {
            let set = camera_set_arg(a)?;
            let issues = camera_rig::validate(&set);
            let plan = if camera_rig::has_errors(&issues) { None } else { camera_rig::plan(&set).ok().map(|p| plan_summary(&p)) };
            Ok(json!({ "ok": !camera_rig::has_errors(&issues), "issues": issues, "plan": plan, "diagram": diagram(&set) }))
        }
        "save" => {
            let set = camera_set_arg(a)?;
            let rel = save_camera_set(ctx, set.clone()).await?;
            Ok(json!({ "saved": rel, "plan": plan_summary(&camera_rig::plan(&set)?), "next": "camera_rig_build to create it in the scene; camera_rig_preview to check framing" }))
        }
        "from_preset" => {
            let preset = s(a, "preset").context("preset is required")?;
            let set = camera_rig::preset_set(preset, s(a, "name").unwrap_or(""))?;
            let rel = save_camera_set(ctx, set.clone()).await?;
            Ok(json!({ "saved": rel, "set": set, "next": "edit follow/targets to match your hierarchy (camera_rig save), then camera_rig_build" }))
        }
        "keep_live" => {
            let n = s(a, "name").context("name is required")?;
            let rig = s(a, "rig").context("rig is required")?;
            let field = s(a, "field").context("field is required")?;
            let value = a.get("value").cloned().context("value is required")?;
            let e = camera_rig::find(&ctx.worktree, n)?;
            let mut set = e.set.context("the set does not parse — fix it first")?;
            camera_rig::apply_live_value(&mut set, rig, field, &value)?;
            let rel = save_camera_set(ctx, set).await?;
            Ok(json!({ "saved": rel, "rig": rig, "field": camera_rig::live_to_spec_field(field), "value": value }))
        }
        other => bail!("unknown action `{other}` (list|get|presets|validate|save|from_preset|keep_live)"),
    }
}

fn kit_installed(root: &std::path::Path, kit: &str) -> bool {
    studio_core::unity_requests::starter_kit(kit).map(|k| k.files().iter().all(|(f, _)| !f.ends_with(".cs") || root.join(k.install_dir()).join(f).is_file())).unwrap_or(false)
}

/// Install a kit into the worktree (role write guard checked per file). Returns files written.
async fn install_kit(ctx: &Ctx, kit: &'static str) -> Result<usize> {
    let k = studio_core::unity_requests::starter_kit(kit).context("starter kit missing")?;
    for dep in k.requires.iter().copied().chain(std::iter::once(k.id)) {
        let d = studio_core::unity_requests::starter_kit(dep).context("starter kit dependency")?;
        for (file, _) in d.files() {
            ctx.write_path(&format!("{}/{file}", d.install_dir())).with_context(|| format!("the {kit} starter kit is not installed and your role cannot write it — ask Unity Systems to run unity_starter_kit_install kit={kit}"))?;
        }
    }
    let root = ctx.worktree.clone();
    let r = tokio::task::spawn_blocking(move || studio_core::unity_requests::install_starter_kit(&root, kit)).await??;
    Ok(r.written.len())
}

async fn compile_after_install(ctx: &Ctx) -> Result<()> {
    let c = ctx.bridge().call("compile", json!({}), &ctx.bridge_opts(300)).await?.into_result()?;
    if c["errors"].as_array().is_some_and(|e| !e.is_empty()) {
        bail!("Unity reports compile errors after installing the kit: {}", c["errors"]);
    }
    Ok(())
}

async fn camera_rig_build(ctx: &Ctx, a: &Value) -> Result<Value> {
    let n = s(a, "name").context("name is required")?;
    let e = camera_rig::find(&ctx.worktree, n)?;
    let set = e.set.with_context(|| e.issues.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("; "))?;
    let plan = camera_rig::plan(&set)?;
    let bridge = ctx.bridge();
    if !bridge.is_online() {
        bail!("Unity is not open — camera rigs are built in the Editor (the plan is valid: {} rig(s))", plan.rigs.len());
    }
    let mut installed = 0;
    if !kit_installed(&ctx.worktree, camera_rig::KIT_ID) {
        installed = install_kit(ctx, camera_rig::KIT_ID).await?;
        if installed > 0 {
            compile_after_install(ctx).await?;
        }
    }
    let mut args = json!({ "plan": plan, "save": a.get("save").and_then(Value::as_bool).unwrap_or(true) });
    if let Some(p) = s(a, "scenePath") {
        let (_, rel) = ctx.read_path(p)?;
        if !rel.starts_with("Assets/") || !rel.ends_with(".unity") {
            bail!("scenePath must be an Assets/….unity scene");
        }
        args["scenePath"] = json!(rel);
    }
    let mut r = bridge.call("camera_rig_build", args.clone(), &ctx.bridge_opts(240)).await?.into_result()?;
    if let Some(idea) = ctx.idea.as_deref() {
        let paths = camera_rig::written_paths(&plan, args["scenePath"].as_str().or(r["scene"].as_str()));
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &paths)?;
    }
    if installed > 0 {
        r["kitInstalled"] = json!(installed);
    }
    Ok(r)
}

async fn camera_rig_live(ctx: &Ctx, a: &Value) -> Result<Value> {
    let n = s(a, "name").context("name is required")?;
    let action = s(a, "action").context("action is required")?;
    let args = camera_rig::live_args(n, action, s(a, "rig"), s(a, "field"), a.get("value").cloned())?;
    let bridge = ctx.bridge();
    if !bridge.is_online() {
        bail!("Unity is not open — enter Play Mode in the Editor to tune cameras live");
    }
    bridge.call("camera_rig_live", args, &ctx.bridge_opts(30)).await?.into_result()
}

async fn camera_rig_preview(ctx: &Ctx, a: &Value) -> Result<Value> {
    let n = s(a, "name").context("name is required")?;
    let (w, h) = (a.get("width").and_then(Value::as_u64).unwrap_or(480) as u32, a.get("height").and_then(Value::as_u64).unwrap_or(270) as u32);
    let bridge = ctx.bridge();
    if !bridge.is_online() {
        bail!("Unity is not open — previews render in the Editor");
    }
    let mut r = bridge.call("camera_rig_preview", camera_rig::preview_args(n, s(a, "rig"), w, h), &ctx.bridge_opts(120)).await?.into_result()?;
    let frames: Vec<std::path::PathBuf> = r["frames"].as_array().map(|f| f.iter().filter_map(|x| x["path"].as_str().map(std::path::PathBuf::from)).collect()).unwrap_or_default();
    if frames.len() > 1 {
        let out = ctx.previews_dir("cameras").join(format!("{}.png", studio_core::heatmap::sanitize(n)));
        let o = out.clone();
        tokio::task::spawn_blocking(move || studio_media::contact_sheet::compose(&frames, 4, 1920, &o)).await??;
        r["sheet"] = json!(out.to_string_lossy().replace('\\', "/"));
    }
    Ok(r)
}

// ------------------------------------------------------------------ abilities

pub fn ability_set_arg(a: &Value) -> Result<AbilitySet> {
    if let Some(t) = s(a, "toml") {
        return abilities::parse(t);
    }
    let v = a.get("set").filter(|v| v.is_object()).context("pass `toml` (text) or `set` (object)")?;
    serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("set: {e}"))
}

fn summaries(set: &AbilitySet) -> Vec<Value> {
    set.abilities.iter().map(|ab| json!({"id": ab.id, "name": abilities::display_name(ab), "kind": ab.kind, "summary": abilities::ability_summary(set, ab)})).collect()
}

async fn ability_design(ctx: &Ctx, a: &Value) -> Result<Value> {
    let action = s(a, "action").context("action is required")?;
    match action {
        "list" => {
            let root = ctx.worktree.clone();
            let l = tokio::task::spawn_blocking(move || abilities::list(&root)).await?;
            Ok(json!({ "dir": abilities::SETS_DIR, "sets": l.iter().map(|e| json!({"name": e.name, "path": e.path, "abilities": e.set.as_ref().map(|s| s.abilities.len()), "issues": e.issues})).collect::<Vec<_>>() }))
        }
        "get" => {
            let n = s(a, "name").context("name is required")?;
            let e = abilities::find(&ctx.worktree, n)?;
            Ok(json!({ "path": e.path, "issues": e.issues, "summaries": e.set.as_ref().map(summaries), "set": e.set }))
        }
        "template" => Ok(json!({ "toml": abilities::TEMPLATE, "summaries": summaries(&abilities::parse(abilities::TEMPLATE)?) })),
        "validate" => {
            let set = ability_set_arg(a)?;
            let issues = abilities::validate(&set);
            Ok(json!({ "ok": !abilities::has_errors(&issues), "issues": issues, "summaries": summaries(&set), "findings": abilities::outliers(&set) }))
        }
        "save" => {
            let set = ability_set_arg(a)?;
            if !camera_rig::valid_name(&set.name) {
                bail!("set name (A–Z a–z 0–9 - _) before saving");
            }
            ctx.write_path(&abilities::set_rel(&set.name))?;
            let root = ctx.worktree.clone();
            let s2 = set.clone();
            let rel = tokio::task::spawn_blocking(move || abilities::save(&root, &s2)).await??;
            Ok(json!({ "saved": rel, "summaries": summaries(&set), "findings": abilities::outliers(&set), "next": "ability_balance to check DPS/TTK, ability_build to write the ScriptableObjects" }))
        }
        other => bail!("unknown action `{other}` (list|get|template|validate|save)"),
    }
}

/// The balance report (`ability_balance`); pure so the UI and tests share it.
pub fn balance_report(set: &AbilitySet, level: u32, ability: Option<&str>, archetype: Option<&str>) -> Result<Value> {
    let level = level.clamp(1, set.max_level.max(1));
    let picked: Vec<&abilities::Ability> = match ability {
        Some(id) => vec![set.ability(id).with_context(|| format!("no ability `{id}`"))?],
        None => set.abilities.iter().collect(),
    };
    let arch = match archetype {
        Some(id) => Some(set.archetype(id).with_context(|| format!("no archetype `{id}`"))?),
        None => None,
    };
    let dps: Vec<Value> = picked
        .iter()
        .map(|ab| {
            let d = abilities::dps(set, ab, arch, level);
            json!({"ability": ab.id, "perUse": d.per_use, "cycleS": d.cycle_s, "directDps": d.direct_dps, "dotDps": d.dot_dps, "dps": d.dps, "ttkS": d.ttk_s, "note": d.note})
        })
        .collect();
    let curve = ability.map(|_| abilities::dps_by_level(set, picked[0], arch).into_iter().map(|(l, d)| json!([l, d])).collect::<Vec<_>>());
    Ok(json!({
        "level": level,
        "against": arch.map(|a| a.id.clone()).unwrap_or_else(|| "no resistances/armor".into()),
        "dps": dps,
        "ttkMatrix": abilities::matrix(set, level),
        "curve": curve,
        "findings": abilities::outliers(set),
        "issues": abilities::validate(set),
    }))
}

fn ability_balance(ctx: &Ctx, a: &Value) -> Result<Value> {
    let set = if s(a, "toml").is_some() || a.get("set").is_some() {
        ability_set_arg(a)?
    } else {
        let n = s(a, "name").context("pass name (a saved set) or toml")?;
        let e = abilities::find(&ctx.worktree, n)?;
        e.set.with_context(|| e.issues.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("; "))?
    };
    let level = a.get("level").and_then(Value::as_u64).map(|l| l as u32).unwrap_or(set.level);
    balance_report(&set, level, s(a, "ability"), s(a, "archetype"))
}

async fn ability_build(ctx: &Ctx, a: &Value) -> Result<Value> {
    let n = s(a, "name").context("name is required")?;
    let e = abilities::find(&ctx.worktree, n)?;
    let set = e.set.with_context(|| e.issues.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("; "))?;
    // The assets are Unity YAML written by this tool (agents never write .asset files directly):
    // only roles that own the generated folder may build, and the paths are recorded below so
    // the post-turn sweep and merge gate keep them.
    if !ctx.role.write_globs().iter().any(|g| g.starts_with(abilities::ASSETS_DIR)) {
        bail!("role {} cannot build abilities — ask Unity Systems (ability_build)", ctx.role);
    }
    let fresh_kit = !kit_installed(&ctx.worktree, abilities::KIT_ID);
    if fresh_kit {
        install_kit(ctx, abilities::KIT_ID).await?;
    }
    let root = ctx.worktree.clone();
    let s2 = set.clone();
    let report = tokio::task::spawn_blocking(move || abilities::build(&root, &s2)).await??;
    if let Some(idea) = ctx.idea.as_deref() {
        let mut paths: Vec<String> = vec![];
        for p in report.written.iter().chain(report.removed.iter()) {
            paths.push(p.clone());
            paths.push(format!("{p}.meta"));
        }
        // the build gives the kit's ScriptableObject scripts stable GUIDs (their .meta files)
        for f in [abilities::SCRIPT_ABILITY, abilities::SCRIPT_STATUS, abilities::SCRIPT_PROFILE, abilities::SCRIPT_DATABASE] {
            paths.push(format!("{}/{f}.meta", abilities::kit_dir()));
        }
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &paths)?;
    }
    let mut out = json!({ "report": report, "summaries": summaries(&set) });
    let bridge = ctx.bridge();
    if bridge.is_online() {
        if fresh_kit {
            compile_after_install(ctx).await?;
        }
        match bridge.call("ability_build", abilities::bridge_args(&set, &report), &ctx.bridge_opts(240)).await.and_then(|r| r.into_result()) {
            Ok(r) => out["unity"] = r,
            Err(err) => out["unityError"] = json!(format!("{err:#}")),
        }
    } else {
        out["note"] = json!("Unity is not open: the assets import when the Editor opens");
    }
    out["usage"] = json!("Add AbilityRunner + ResourcePool + StatBlock (database = the _Database asset) to the player, DamageReceiver + StatusEffectController + Health to enemies; call runner.TryActivate(\"<id>\").");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_registered_for_their_roles() {
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
            assert!(handles(t.name));
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(handles(t), "{t}");
                assert!(role.may_call(t), "{role} should be allowed {t}");
                assert!(list(*role).iter().any(|v| v["name"] == *t), "{t} listed for {role}");
            }
        }
        assert!(!Role::AudioSound.may_call("camera_rig_build"));
        assert!(!Role::IdeationGeneralist.may_call("ability_build"), "ideation reads and balances, it does not build");
        // write access matches the tools: builders may write the design files and assets, ideation may not
        let us = studio_core::guard::WriteGuard::new(Role::UnitySystems, Some("i1"));
        for p in ["Design/cameras/player.toml", "Design/abilities/player.toml"] {
            assert!(us.check_rel(p).is_allowed(), "unity-systems may write {p}");
        }
        // generated .asset YAML is written by ability_build / the bridge (recorded), never by hand
        assert!(!us.check_rel("Assets/_Project/Abilities/player/player_Database.asset").is_allowed());
        assert!(Role::UnitySystems.write_globs().iter().any(|g| g.starts_with(abilities::ASSETS_DIR)));
        assert!(!Role::AnimationRigging.write_globs().iter().any(|g| g.starts_with(abilities::ASSETS_DIR)));
        assert!(studio_core::guard::WriteGuard::new(Role::AnimationRigging, Some("i1")).check_rel("Design/cameras/player.toml").is_allowed());
        assert!(!studio_core::guard::WriteGuard::new(Role::IdeationGeneralist, None).check_rel("Design/cameras/player.toml").is_allowed());
    }

    #[test]
    fn camera_args_accept_toml_or_json_and_diagram_numbers() {
        let t = json!({"toml": camera_rig::PRESETS[2].toml});
        let set = camera_set_arg(&t).unwrap();
        assert_eq!(set.rigs[0].kind, Some(camera_rig::RigKind::SideScroller));
        let j = json!({"set": {"name": "p", "rig": [{"id": "explore", "kind": "third-person", "follow": "Player"}]}});
        let sj = camera_set_arg(&j).unwrap();
        assert_eq!(sj.rigs[0].id, "explore");
        assert!(camera_set_arg(&json!({})).is_err());
        assert!(camera_set_arg(&json!({"set": {"name": "p", "rigs": []}})).is_err(), "unknown keys are rejected");
        let d = diagram(&set);
        let run = &d["rigs"][0];
        // ortho 6, 16:9 → 21.33 × 12 view; dead zone 0.08 × 0.18 of it
        assert_eq!(run["viewSize"], json!([21.33, 12.0]));
        assert_eq!(run["deadZoneWorld"], json!([1.71, 2.16]));
        assert!(run["cameraTravel"]["min"].is_array());
        let p = plan_summary(&camera_rig::plan(&set).unwrap());
        assert_eq!(p["rigs"][0]["cinemachine3"][1], "CinemachinePositionComposer");
    }

    #[test]
    fn balance_report_matches_core_math() {
        let set = abilities::parse(abilities::TEMPLATE).unwrap();
        let r = balance_report(&set, 1, None, None).unwrap();
        assert_eq!(r["dps"].as_array().unwrap().len(), set.abilities.len());
        assert!(r["ttkMatrix"]["archetypes"].as_array().unwrap().len() == 2);
        assert!(r["curve"].is_null());
        let one = balance_report(&set, 3, Some("slash"), Some("brute")).unwrap();
        assert_eq!(one["dps"].as_array().unwrap().len(), 1);
        assert_eq!(one["curve"].as_array().unwrap().len(), 20);
        assert_eq!(one["against"], "brute");
        assert!(balance_report(&set, 1, Some("nope"), None).is_err());
        assert_eq!(balance_report(&set, 99, None, None).unwrap()["level"], 20, "level clamps to max_level");
        let v = ability_set_arg(&json!({"toml": abilities::TEMPLATE})).unwrap();
        assert_eq!(summaries(&v).len(), 5);
    }
}
