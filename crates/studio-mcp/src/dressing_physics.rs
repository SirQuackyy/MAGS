//! Scene dressing assistant + physics FX tools (bridge 0.10.0).
//!
//! * `dressing_probe` — measure an area (floor/ceiling, walls, doors, surfaces, NavMesh walk grid)
//!   and list candidate prefabs (`dress_scene_probe`).
//! * `dressing_plan` — plan prop placements for a theme (`Design/dressing/<theme>.toml` or a
//!   built-in preset) — deterministic per seed, keeps door paths walkable, respects a
//!   triangle/draw-call budget. Plan-only for Ideation.
//! * `dressing_apply` — instantiate a saved plan under `Dressing_<id>` (Undo-able), remove a group,
//!   or list groups; optional preview screenshot.
//! * `ragdoll_build` / `cloth_setup` — Humanoid ragdolls and Unity Cloth from studio-core
//!   `physics_fx` plans.
//! * `fracture_mesh` — Blender `fracture` recipe → `_Staging/<idea>/models/<Name>_Fractured.fbx`
//!   + a chunk-volume sidecar (3D Modeling; the FBX goes through the asset review).
//! * `destructible_build` — intact + fractured prefab pair wired to the physics-fx kit's
//!   `Destructible`, chunk masses from volume × material density.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::blender_batch as bb;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use studio_core::physics_fx::{self, ChunkInfo, ClothPreset, DestructibleOptions, FractureMethod, FractureOptions, RagdollOptions};
use studio_core::scene_dressing::{self as dressing, DressPlan, DressRoom, DressTheme, PlanOptions, PropCandidate};
use studio_core::Role;

pub struct DressTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

fn area_props() -> Value {
    json!({
        "bounds": {"type":"object","description":"world AABB {min:[x,y,z], max:[x,y,z]} of the area to dress"},
        "target": {"type":"string","description":"hierarchy path of a room object / trigger volume whose bounds define the area"},
        "cell": {"type":"number","description":"walk-grid cell size in metres (default 0.5)"},
        "scenePath": {"type":"string","description":"Assets/….unity (default: active scene)"},
        "prefabFolders": {"type":"array","items":{"type":"string"},"description":"folders searched for candidate prefabs (default Assets)"},
        "surfaceKeywords": {"type":"array","items":{"type":"string"},"description":"names that mark host surfaces (default table, desk, counter, shelf, bench, workbench, bar)"}
    })
}

pub const TOOLS: &[DressTool] = &[
    DressTool {
        name: "dressing_probe",
        description: "Measure an area to dress in the open scene: floor and ceiling heights, walls and door openings (ray-casts), host surfaces (tables, shelves…), existing obstacles, a walkable grid from the NavMesh (ray-casts + capsule checks without one) and candidate prefabs (bounds, triangles, renderers) — optionally only prefabs matching a theme's keywords. The result is saved for dressing_plan {probe:true}.",
        schema: || {
            let mut p = area_props();
            p["theme"] = json!({"type":"string","description":"only list prefabs matching this theme's keywords (preset id or Design/dressing stem)"});
            p["maxPrefabs"] = json!({"type":"integer","description":"default 300"});
            obj(p, &[])
        },
    },
    DressTool {
        name: "dressing_plan",
        description: "Plan scene dressing ('furnish this room'): a theme (built-in tavern, sci-fi-lab, forest-clearing, dungeon, or Design/dressing/<theme>.toml; or a full theme object: name, density 0..1, clearance, door_clearance, max_per_room, [budget] max_triangles/max_draw_calls, [[prop]] sets with match keywords or prefab, tags, mode wall|corner|center|surface|ceiling|floor, weight, max, spacing, footprint, rotation_jitter, scale [min,max], cluster, wall_offset, hang, surfaces) and an area: probe:true (the last dressing_probe, or probe now with bounds/target), room (a DressRoom object), or layout {path: Design/levels/<name>.json, room: id, cellSize 2, wallHeight 3}. Deterministic per seed; keeps door-to-door paths walkable (NavMesh corridors stay clear), never overlaps footprints, stops at the budget. Returns placements + per-set counts + notes; saves the plan for dressing_apply. save:true also writes the theme TOML (Unity Systems / 3D).",
        schema: || {
            let mut p = area_props();
            p["theme"] = json!({"description":"preset id / saved theme stem, or a full theme object"});
            p["probe"] = json!({"type":"boolean","description":"use the last probe (or probe now when bounds/target are given)"});
            p["room"] = json!({"type":"object","description":"DressRoom: id, min [x,z], max [x,z], floorY, ceilingY, walls [{a,b,normal}], doors [{center,width}], surfaces [{name,center,size,yaw}], obstacles [{x,z,radius}], walkable {origin,cell,cols,rows,cells}"});
            p["layout"] = json!({"type":"object","description":"{path, room, cellSize?, wallHeight?} — a levelgen layout room"});
            p["seed"] = json!({"type":"integer"});
            p["density"] = json!({"type":"number","description":"0..1 override"});
            p["id"] = json!({"type":"string","description":"plan / Dressing_<id> group name"});
            p["catalog"] = json!({"type":"array","items":{"type":"object"},"description":"candidate prefabs [{path, name, labels, size [x,y,z], triangles, renderers}] (default: from the probe, else the project's prefab files)"});
            p["save"] = json!({"type":"boolean","description":"write the theme to Design/dressing/<theme>.toml"});
            obj(p, &["theme"])
        },
    },
    DressTool {
        name: "dressing_apply",
        description: "Apply a dressing plan in the open scene: instantiate every placement under Dressing_<id>/<set> (one Undo step; replaces an earlier group with the same id), remove a group (action:remove) or list groups (action:list). preview:true returns a screenshot from the main camera.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["apply","remove","list"]},
            "id": {"type":"string","description":"plan id (from dressing_plan) / group to remove"},
            "plan": {"type":"object","description":"a plan object instead of the saved one"},
            "scenePath": {"type":"string"},
            "save": {"type":"boolean","description":"save the scene (default true)"},
            "preview": {"type":"boolean","description":"screenshot after applying (default true)"}
        }), &[]),
    },
    DressTool {
        name: "ragdoll_build",
        description: "Build a ragdoll on a Humanoid character (scene object `target`, or prefab `prefab` with optional inner `target`): Rigidbody + Box/Capsule/Sphere collider + CharacterJoint per body (hips, chest, head, upper/lower arms and legs; feet and hands with extremities:true) with Unity Ragdoll-wizard joint limits and the total mass split by anthropometric shares. Replaces earlier ragdoll parts on those bones. Add the physics-fx kit's RagdollController to switch animation ↔ ragdoll at runtime.",
        schema: || obj(json!({
            "target": {"type":"string","description":"hierarchy path of the character (scene) or of a child inside the prefab"},
            "prefab": {"type":"string","description":"Assets/….prefab to edit instead of a scene object"},
            "totalMass": {"type":"number","description":"kg (default 70)"},
            "extremities": {"type":"boolean","description":"also make feet and hands bodies"},
            "continuousCollision": {"type":"boolean"},
            "scenePath": {"type":"string"},
            "save": {"type":"boolean"}
        }), &[]),
    },
    DressTool {
        name: "cloth_setup",
        description: "Add Unity Cloth to a skinned cape / flag / skirt / hair mesh: preset stiffness, bending, damping and world-motion scales, per-vertex max distance pinned at the anchor (top for cape/skirt/hair, pole edge for flags) growing towards the free edge, and capsule/sphere colliders on the character's Humanoid bones. Override maxDistance / pinFraction / exponent to tune.",
        schema: || obj(json!({
            "target": {"type":"string","description":"object with (or above) the SkinnedMeshRenderer"},
            "prefab": {"type":"string"},
            "renderer": {"type":"string","description":"SkinnedMeshRenderer object name when there are several"},
            "preset": {"type":"string","enum":["cape","flag","skirt","hair"]},
            "maxDistance": {"type":"number"}, "pinFraction": {"type":"number"}, "exponent": {"type":"number"},
            "stretchingStiffness": {"type":"number"}, "bendingStiffness": {"type":"number"}, "damping": {"type":"number"},
            "scenePath": {"type":"string"},
            "save": {"type":"boolean"}
        }), &["preset"]),
    },
    DressTool {
        name: "fracture_mesh",
        description: "Fracture a model for destruction with headless Blender: Voronoi chunks (Cell Fracture add-on when Blender has it, else bisect cells — always available), interior faces get their own material, chunk origins at their centres. Writes _Staging/<idea>/models/<Name>_Fractured.fbx (+ <Name>_Fractured.chunks.json with each chunk's volume) — submit_for_review it, then destructible_build.",
        schema: || obj(json!({
            "input": {"type":"string","description":"model in the worktree (.fbx/.glb/.obj/.blend)"},
            "name": {"type":"string"},
            "chunks": {"type":"integer","description":"2..128 (default 16)"},
            "seed": {"type":"integer"},
            "method": {"type":"string","enum":["auto","cell_fracture","bisect"]},
            "margin": {"type":"number","description":"gap between chunks in metres (default 0.001)"},
            "interiorMaterial": {"type":"string"},
            "centerBias": {"type":"number","description":"0..1: smaller chunks in the middle"},
            "timeoutSec": {"type":"integer"}
        }), &["input"]),
    },
    DressTool {
        name: "destructible_build",
        description: "Make a destructible prop: an intact prefab (collider, Rigidbody, the physics-fx kit's Destructible) and a fractured prefab (every chunk a convex MeshCollider + Rigidbody, masses from chunk volume × material density) in Assets/_Project/Prefabs/Destructibles/. Breaks on Damage/Break or impacts above impactSpeed, explosion force from the hit point, pooled chunks fading after chunkLifetime. Needs the physics-fx starter kit.",
        schema: || obj(json!({
            "intact": {"type":"string","description":"Assets/… model or prefab of the whole prop"},
            "fractured": {"type":"string","description":"Assets/… fractured FBX (from fracture_mesh, accepted in review)"},
            "name": {"type":"string"},
            "sidecar": {"type":"string","description":"<Name>_Fractured.chunks.json (default: next to the fractured FBX or in _Staging)"},
            "material": {"type":"string","enum":["wood","stone","concrete","brick","glass","ceramic","metal","plastic","ice"]},
            "health": {"type":"number"}, "impactSpeed": {"type":"number"},
            "explosionForce": {"type":"number"}, "explosionRadius": {"type":"number"},
            "chunkLifetime": {"type":"number"}, "pool": {"type":"integer"}
        }), &["intact", "fractured"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["dressing_probe", "dressing_plan", "dressing_apply", "ragdoll_build", "cloth_setup", "destructible_build"]),
    (Role::Modeling3d, &["dressing_probe", "dressing_plan", "dressing_apply", "ragdoll_build", "cloth_setup", "fracture_mesh", "destructible_build"]),
    (Role::AnimationRigging, &["ragdoll_build", "cloth_setup"]),
    (Role::IdeationGeneralist, &["dressing_plan"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS.iter().filter(|t| role.may_call(t.name)).map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()})).collect()
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn b(a: &Value, k: &str, d: bool) -> bool {
    a.get(k).and_then(Value::as_bool).unwrap_or(d)
}

fn f(a: &Value, k: &str) -> Option<f32> {
    a.get(k).and_then(Value::as_f64).map(|v| v as f32)
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "dressing_probe" => probe(&ctx, &a).await,
        "dressing_plan" => plan_tool(&ctx, &a).await,
        "dressing_apply" => apply(&ctx, &a).await,
        "ragdoll_build" => ragdoll(&ctx, &a).await,
        "cloth_setup" => cloth(&ctx, &a).await,
        "fracture_mesh" => fracture(&ctx, &a).await,
        "destructible_build" => destructible(&ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

// ------------------------------------------------------------------ helpers

fn dressing_dir(ctx: &Ctx) -> PathBuf {
    ctx.project.join(".gamedev-studio").join("dressing")
}

fn record(ctx: &Ctx, r: &Value) -> Result<()> {
    if let Some(idea) = ctx.idea.as_deref() {
        let assets: Vec<String> = r["assets"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        if !assets.is_empty() {
            studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &assets)?;
        }
    }
    Ok(())
}

fn scene_arg(ctx: &Ctx, a: &Value, args: &mut Value) -> Result<()> {
    if let Some(p) = s(a, "scenePath") {
        let (_, rel) = ctx.read_path(p)?;
        if !rel.starts_with("Assets/") || !rel.ends_with(".unity") {
            bail!("scenePath must be an Assets/… .unity scene, got `{rel}`");
        }
        args["scenePath"] = json!(rel);
    }
    Ok(())
}

/// The theme of a call: an object, or a preset id / saved stem.
pub fn resolve_theme(root: &Path, v: Option<&Value>) -> Result<DressTheme> {
    match v {
        Some(Value::String(n)) => dressing::find_theme(root, n),
        Some(o @ Value::Object(_)) => {
            let t: DressTheme = serde_json::from_value(o.clone()).map_err(|e| anyhow::anyhow!("theme object: {e}"))?;
            t.validate()?;
            Ok(t)
        }
        _ => bail!("theme is required (a preset id: {}; a saved Design/dressing stem; or a theme object)", dressing::PRESETS.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")),
    }
}

/// Every keyword a theme matches prefabs with (narrows the probe's prefab list).
pub fn theme_keywords(t: &DressTheme) -> Vec<String> {
    let mut v: Vec<String> = t.props.iter().flat_map(|p| p.keywords.iter().cloned().chain(p.prefab.iter().cloned())).collect();
    v.sort();
    v.dedup();
    v
}

/// Prefab files in the project (names only — no bounds / triangles without the Editor).
pub fn scan_prefabs(root: &Path, limit: usize) -> Vec<PropCandidate> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<PropCandidate>, limit: usize, depth: usize) {
        if depth > 12 || out.len() >= limit {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<std::fs::DirEntry> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if out.len() >= limit {
                return;
            }
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                walk(&p, root, out, limit, depth + 1);
            } else if ft.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("prefab")) {
                let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                out.push(PropCandidate { path: rel, name, labels: vec![], size: None, triangles: 0, renderers: 1 });
            }
        }
    }
    let mut out = vec![];
    walk(&root.join("Assets"), root, &mut out, limit, 0);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

async fn run_probe(ctx: &Ctx, a: &Value, theme: Option<&DressTheme>) -> Result<Value> {
    let mut args = json!({});
    for k in ["bounds", "target", "cell", "prefabFolders", "surfaceKeywords", "maxPrefabs"] {
        if let Some(v) = a.get(k) {
            args[k] = v.clone();
        }
    }
    if a.get("bounds").is_none() && s(a, "target").is_none() {
        bail!("pass bounds {{min:[x,y,z], max:[x,y,z]}} or target (a room object / volume)");
    }
    if let Some(t) = theme {
        args["keywords"] = json!(theme_keywords(t));
    }
    scene_arg(ctx, a, &mut args)?;
    let r = ctx.bridge().call("dress_scene_probe", args, &ctx.bridge_opts(180)).await?.into_result()?;
    let dir = dressing_dir(ctx);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("last-probe.json"), serde_json::to_vec_pretty(&r)?)?;
    Ok(r)
}

fn load_last_probe(ctx: &Ctx) -> Result<Value> {
    let p = dressing_dir(ctx).join("last-probe.json");
    let raw = std::fs::read(&p).context("no saved probe — run dressing_probe first, or pass bounds/target")?;
    Ok(serde_json::from_slice(&raw)?)
}

fn probe_room(r: &Value) -> Result<DressRoom> {
    serde_json::from_value(r["room"].clone()).map_err(|e| anyhow::anyhow!("probe room: {e}"))
}

fn probe_catalog(r: &Value) -> Vec<PropCandidate> {
    r["prefabs"].as_array().map(|a| a.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()).unwrap_or_default()
}

fn plan_summary(p: &DressPlan) -> Value {
    json!({
        "id": p.id,
        "theme": p.theme,
        "seed": p.seed,
        "placements": p.placements.len(),
        "sets": p.sets,
        "budget": p.budget,
        "notes": p.notes,
        "sample": p.placements.iter().take(40).collect::<Vec<_>>(),
    })
}

// ------------------------------------------------------------------ dressing tools

async fn probe(ctx: &Ctx, a: &Value) -> Result<Value> {
    let theme = match a.get("theme") {
        Some(v) => Some(resolve_theme(&ctx.worktree, Some(v))?),
        None => None,
    };
    let mut r = run_probe(ctx, a, theme.as_ref()).await?;
    let n = r["prefabs"].as_array().map(|x| x.len()).unwrap_or(0);
    r["summary"] = json!(format!(
        "{} prefab candidate(s), {} door(s), {} surface(s), {} walkable cell(s){}",
        n,
        r["room"]["doors"].as_array().map(|x| x.len()).unwrap_or(0),
        r["room"]["surfaces"].as_array().map(|x| x.len()).unwrap_or(0),
        r["walkableCells"],
        if r["navMesh"] == json!(true) { " (NavMesh)" } else { " (no NavMesh: ray-cast samples)" }
    ));
    r["next"] = json!("dressing_plan {theme, probe:true} → look at the notes → dressing_apply {id}");
    Ok(r)
}

async fn plan_tool(ctx: &Ctx, a: &Value) -> Result<Value> {
    let theme = resolve_theme(&ctx.worktree, a.get("theme"))?;
    let mut catalog: Vec<PropCandidate> = match a.get("catalog") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("catalog: {e}"))?,
        None => vec![],
    };
    let room: DressRoom = if let Some(r) = a.get("room") {
        serde_json::from_value(r.clone()).map_err(|e| anyhow::anyhow!("room: {e}"))?
    } else if let Some(l) = a.get("layout") {
        let path = l.get("path").and_then(Value::as_str).context("layout.path is required")?;
        let (abs, _) = ctx.read_path(path)?;
        let layout: studio_core::levelgen::Layout = serde_json::from_slice(&std::fs::read(&abs).with_context(|| format!("reading {path}"))?).context("level layout JSON")?;
        let id = l.get("room").and_then(Value::as_u64).context("layout.room is required")? as usize;
        let cs = l.get("cellSize").and_then(Value::as_f64).unwrap_or(2.0) as f32;
        let wh = l.get("wallHeight").and_then(Value::as_f64).unwrap_or(3.0) as f32;
        dressing::room_from_layout(&layout, id, cs, wh)?
    } else if b(a, "probe", false) || a.get("bounds").is_some() || s(a, "target").is_some() {
        let r = if a.get("bounds").is_some() || s(a, "target").is_some() { run_probe(ctx, a, Some(&theme)).await? } else { load_last_probe(ctx)? };
        if catalog.is_empty() {
            catalog = probe_catalog(&r);
        }
        probe_room(&r)?
    } else {
        bail!("pass probe:true (or bounds/target), room, or layout");
    };
    if catalog.is_empty() {
        catalog = scan_prefabs(&ctx.worktree, 4000);
    }
    let opts = PlanOptions {
        seed: a.get("seed").and_then(Value::as_u64).unwrap_or(1),
        density: f(a, "density"),
        id: s(a, "id").map(String::from),
    };
    let plan = dressing::plan(&theme, std::slice::from_ref(&room), &catalog, &opts)?;
    let dir = dressing_dir(ctx);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(format!("plan-{}.json", plan.id)), serde_json::to_vec_pretty(&plan)?)?;
    let mut out = plan_summary(&plan);
    if b(a, "save", false) {
        let (abs, rel) = ctx.write_path(&theme.path())?;
        if let Some(d) = abs.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&abs, theme.to_toml()?)?;
        out["savedTheme"] = json!(rel);
    }
    out["next"] = json!(format!("dressing_apply {{id:\"{}\"}} instantiates it (one Undo step); re-plan with another seed or density if it looks off", plan.id));
    Ok(out)
}

fn load_plan(ctx: &Ctx, id: &str) -> Result<DressPlan> {
    let p = dressing_dir(ctx).join(format!("plan-{}.json", dressing::sanitize_id(id)));
    let raw = std::fs::read(&p).with_context(|| format!("no saved plan `{id}` — run dressing_plan first"))?;
    Ok(serde_json::from_slice(&raw)?)
}

async fn apply(ctx: &Ctx, a: &Value) -> Result<Value> {
    let action = s(a, "action").unwrap_or("apply");
    let mut args = match action {
        "list" => json!({"action": "list"}),
        "remove" => json!({"action": "remove", "id": s(a, "id").context("id is required")?}),
        "apply" => {
            let plan = match a.get("plan") {
                Some(v) => serde_json::from_value::<DressPlan>(v.clone()).map_err(|e| anyhow::anyhow!("plan: {e}"))?,
                None => load_plan(ctx, s(a, "id").context("id (from dressing_plan) or plan is required")?)?,
            };
            if plan.placements.is_empty() {
                bail!("the plan has no placements — {}", plan.notes.join("; "));
            }
            dressing::apply_args(&plan, None)
        }
        other => bail!("action must be apply, remove or list (got `{other}`)"),
    };
    args["save"] = json!(b(a, "save", true));
    scene_arg(ctx, a, &mut args)?;
    let mut r = ctx.bridge().call("dress_scene", args, &ctx.bridge_opts(240)).await?.into_result()?;
    record(ctx, &r)?;
    if action == "apply" && b(a, "preview", true) {
        if let Ok(shot) = ctx.bridge().call("screenshot", json!({"view": "camera", "width": 960, "height": 540}), &ctx.bridge_opts(60)).await.and_then(|x| x.into_result()) {
            if let Some(p) = shot["path"].as_str() {
                r["__image"] = json!(p);
                r["preview"] = json!(p);
            }
        }
    }
    Ok(r)
}

// ------------------------------------------------------------------ physics tools

fn edit_target(ctx: &Ctx, a: &Value, args: &mut Value) -> Result<()> {
    if let Some(p) = s(a, "prefab") {
        let (_, rel) = ctx.read_path(p)?;
        if !rel.starts_with("Assets/") || !rel.to_ascii_lowercase().ends_with(".prefab") {
            bail!("prefab must be an Assets/….prefab, got `{rel}`");
        }
        args["prefab"] = json!(rel);
    } else if s(a, "target").is_none() {
        bail!("pass target (scene object) or prefab");
    }
    if let Some(t) = s(a, "target") {
        args["target"] = json!(t);
    }
    args["save"] = json!(b(a, "save", true));
    scene_arg(ctx, a, args)
}

async fn ragdoll(ctx: &Ctx, a: &Value) -> Result<Value> {
    let o = RagdollOptions {
        total_mass: f(a, "totalMass").unwrap_or(70.0),
        extremities: b(a, "extremities", false),
        continuous_collision: b(a, "continuousCollision", true),
    };
    let plan = physics_fx::ragdoll_plan(&o)?;
    plan.validate()?;
    let mut args = plan.bridge_args("", None);
    edit_target(ctx, a, &mut args)?;
    if args["target"] == json!("") {
        args.as_object_mut().map(|m| m.remove("target"));
    }
    let mut r = ctx.bridge().call("ragdoll_build", args, &ctx.bridge_opts(120)).await?.into_result()?;
    record(ctx, &r)?;
    r["plan"] = json!({"masses": plan.masses()});
    Ok(r)
}

async fn cloth(ctx: &Ctx, a: &Value) -> Result<Value> {
    let preset = ClothPreset::parse(s(a, "preset").context("preset is required")?)?;
    let mut plan = physics_fx::cloth_plan(preset);
    if let Some(v) = f(a, "maxDistance") {
        plan.max_distance = v.clamp(0.0, 10.0);
    }
    if let Some(v) = f(a, "pinFraction") {
        plan.pin_fraction = v.clamp(0.0, 0.95);
    }
    if let Some(v) = f(a, "exponent") {
        plan.exponent = v.clamp(0.2, 5.0);
    }
    if let Some(v) = f(a, "stretchingStiffness") {
        plan.stretching_stiffness = v.clamp(0.0, 1.0);
    }
    if let Some(v) = f(a, "bendingStiffness") {
        plan.bending_stiffness = v.clamp(0.0, 1.0);
    }
    if let Some(v) = f(a, "damping") {
        plan.damping = v.clamp(0.0, 1.0);
    }
    let mut args = plan.bridge_args("", s(a, "renderer"));
    edit_target(ctx, a, &mut args)?;
    let r = ctx.bridge().call("cloth_setup", args, &ctx.bridge_opts(120)).await?.into_result()?;
    record(ctx, &r)?;
    Ok(r)
}

fn blender() -> Result<PathBuf> {
    bb::resolve_blender(studio_core::config::studio_config_dir().map(|d| d.join("toolchain.toml")).as_deref(), &bb::default_program_files())
        .context("Blender not found — install it from the Setup tab or set [paths] blender in the studio's toolchain.toml")
}

/// `fracture` recipe output paths for a model name: (fbx, sidecar) relative to the worktree.
pub fn fracture_outputs(idea: &str, name: &str) -> (String, String) {
    let base = format!("_Staging/{idea}/models/{name}_Fractured");
    (format!("{base}.fbx"), format!("{base}.chunks.json"))
}

async fn fracture(ctx: &Ctx, a: &Value) -> Result<Value> {
    let (in_abs, in_rel) = ctx.read_path(s(a, "input").context("input is required")?)?;
    if !in_abs.is_file() || !bb::MODEL_INPUTS.contains(&studio_media::library::ext_lower(&in_abs).as_str()) {
        bail!("`{in_rel}` must be an existing {:?} file", bb::MODEL_INPUTS);
    }
    let idea = ctx.idea.as_deref().context("fracture_mesh needs an idea context (STUDIO_IDEA_ID)")?;
    let name = physics_fx::asset_stem(s(a, "name").unwrap_or_else(|| in_abs.file_stem().and_then(|s| s.to_str()).unwrap_or("Prop")));
    let (out_rel, side_rel) = fracture_outputs(idea, &name);
    let (out_abs, out_rel) = ctx.write_path(&out_rel)?;
    let (side_abs, side_rel) = ctx.write_path(&side_rel)?;
    if let Some(d) = out_abs.parent() {
        std::fs::create_dir_all(d)?;
    }
    let o = FractureOptions {
        chunks: a.get("chunks").and_then(Value::as_u64).unwrap_or(16) as u32,
        seed: a.get("seed").and_then(Value::as_u64).unwrap_or(1),
        method: match s(a, "method").unwrap_or("auto") {
            "auto" => FractureMethod::Auto,
            "cell_fracture" => FractureMethod::CellFracture,
            "bisect" => FractureMethod::Bisect,
            other => bail!("method must be auto, cell_fracture or bisect (got `{other}`)"),
        },
        margin: f(a, "margin").unwrap_or(0.001),
        interior_material: s(a, "interiorMaterial").unwrap_or("Interior").to_owned(),
        center_bias: f(a, "centerBias").unwrap_or(0.0),
    };
    let args = physics_fx::fracture_args(&in_abs, &out_abs, &side_abs, &o)?;
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(900).clamp(60, 3600);
    let r = bb::run(&blender()?, "fracture", &args, Duration::from_secs(secs)).await?;
    Ok(json!({
        "input": in_rel,
        "output": out_rel,
        "sidecar": side_rel,
        "method": r["method"],
        "chunks": r["chunkCount"],
        "warnings": r["warnings"],
        "next": format!("submit_for_review {{path:\"{out_rel}\"}} (keep the .chunks.json next to it), then destructible_build {{intact, fractured}} once it is accepted"),
    }))
}

/// Find the chunk sidecar for a fractured asset: an explicit path, next to the asset, or in _Staging.
pub fn find_sidecar(root: &Path, fractured_rel: &str, explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(e) = explicit {
        let p = root.join(e);
        return p.is_file().then_some(p);
    }
    let stem = fractured_rel.rsplit('/').next()?.rsplit_once('.').map(|(s, _)| s.to_string())?;
    let beside = root.join(fractured_rel).with_file_name(format!("{stem}.chunks.json"));
    if beside.is_file() {
        return Some(beside);
    }
    // fracture_mesh writes _Staging/<idea>/models/<Name>_Fractured.chunks.json
    std::fs::read_dir(root.join("_Staging")).ok()?.flatten().map(|idea| idea.path().join("models").join(format!("{stem}.chunks.json"))).find(|p| p.is_file())
}

fn parse_sidecar(raw: &[u8]) -> Result<Vec<ChunkInfo>> {
    let v: Value = serde_json::from_slice(raw).context("chunk sidecar JSON")?;
    Ok(serde_json::from_value(v["chunks"].clone())?)
}

async fn destructible(ctx: &Ctx, a: &Value) -> Result<Value> {
    let (_, intact) = ctx.read_path(s(a, "intact").context("intact is required")?)?;
    let (_, fractured) = ctx.read_path(s(a, "fractured").context("fractured is required")?)?;
    for p in [&intact, &fractured] {
        if !p.starts_with("Assets/") {
            bail!("`{p}` must be an Assets/… asset (accept the fractured FBX in review first)");
        }
    }
    let o = DestructibleOptions {
        material: s(a, "material").unwrap_or("wood").to_owned(),
        health: f(a, "health").unwrap_or(50.0),
        impact_speed: f(a, "impactSpeed").unwrap_or(8.0),
        explosion_force: f(a, "explosionForce").unwrap_or(250.0),
        explosion_radius: f(a, "explosionRadius").unwrap_or(2.0),
        chunk_lifetime: f(a, "chunkLifetime").unwrap_or(6.0),
        pool: a.get("pool").and_then(Value::as_u64).unwrap_or(1) as u32,
        ..Default::default()
    };
    let chunks = match find_sidecar(&ctx.worktree, &fractured, s(a, "sidecar")) {
        Some(p) => parse_sidecar(&std::fs::read(&p)?)?,
        None => vec![],
    };
    let name = physics_fx::asset_stem(s(a, "name").unwrap_or(&intact));
    let args = o.bridge_args(&name, &intact, &fractured, &chunks)?;
    let mut r = ctx.bridge().call("destructible_build", args, &ctx.bridge_opts(180)).await?.into_result()?;
    record(ctx, &r)?;
    if chunks.is_empty() {
        r["note"] = json!("no .chunks.json found: every chunk got the default mass — keep the sidecar from fracture_mesh next to the FBX for volume-based masses");
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_schemas() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        assert!(!Role::IdeationGeneralist.may_call("dressing_apply"), "ideation only plans");
        assert!(!Role::UnitySystems.may_call("fracture_mesh"), "fracturing writes staged art (3D)");
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object", "{}", t.name);
        }
        assert_eq!(list(Role::Modeling3d).len(), 7);
    }

    #[test]
    fn theme_resolution_and_keywords() {
        let d = tempfile::tempdir().unwrap();
        let t = resolve_theme(d.path(), Some(&json!("tavern"))).unwrap();
        assert!(theme_keywords(&t).contains(&"barrel".to_string()));
        let custom = json!({"name": "Mine", "prop": [{"name": "rocks", "match": ["rock"], "mode": "floor"}]});
        assert_eq!(resolve_theme(d.path(), Some(&custom)).unwrap().name, "Mine");
        assert!(resolve_theme(d.path(), None).is_err());
        assert!(resolve_theme(d.path(), Some(&json!("nope"))).is_err());
        // saved themes win over presets with the same stem
        std::fs::create_dir_all(d.path().join("Design/dressing")).unwrap();
        let mut mine = dressing::preset("tavern").unwrap();
        mine.density = 0.2;
        std::fs::write(d.path().join("Design/dressing/tavern.toml"), mine.to_toml().unwrap()).unwrap();
        assert_eq!(resolve_theme(d.path(), Some(&json!("Tavern"))).unwrap().density, 0.2);
    }

    #[test]
    fn prefab_scan_and_sidecar_lookup() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("Assets/Props/Sub")).unwrap();
        std::fs::write(d.path().join("Assets/Props/Barrel.prefab"), "x").unwrap();
        std::fs::write(d.path().join("Assets/Props/Sub/Table.prefab"), "x").unwrap();
        std::fs::write(d.path().join("Assets/Props/Readme.txt"), "x").unwrap();
        let c = scan_prefabs(d.path(), 100);
        assert_eq!(c.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["Assets/Props/Barrel.prefab", "Assets/Props/Sub/Table.prefab"]);
        assert_eq!(c[0].name, "Barrel");

        let (fbx, side) = fracture_outputs("idea-1", "Crate");
        assert_eq!(fbx, "_Staging/idea-1/models/Crate_Fractured.fbx");
        assert_eq!(side, "_Staging/idea-1/models/Crate_Fractured.chunks.json");
        std::fs::create_dir_all(d.path().join("_Staging/idea-1/models")).unwrap();
        std::fs::write(d.path().join(&side), r#"{"chunks":[{"name":"Chunk_000","volume":0.01,"center":[0,0,0],"triangles":12}]}"#).unwrap();
        let found = find_sidecar(d.path(), "Assets/Art/Crate_Fractured.fbx", None).unwrap();
        assert!(found.ends_with("Crate_Fractured.chunks.json"));
        let chunks = parse_sidecar(&std::fs::read(found).unwrap()).unwrap();
        assert_eq!(chunks[0].name, "Chunk_000");
        assert!(find_sidecar(d.path(), "Assets/Art/Other.fbx", None).is_none());
    }
}
