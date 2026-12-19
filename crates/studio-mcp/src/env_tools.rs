//! Lighting & post-processing assistant and terrain/environment builder (bridge 0.8.0).
//!
//! * `lighting_presets` — list / get / save mood presets (`Design/lighting/<name>.toml`).
//! * `lighting_apply` — sun, ambient, fog, reflections and a URP Volume profile from a preset
//!   (+ slider overrides); before/after screenshots with an exposure verdict.
//! * `lighting_probes` — light-probe grid over walkable floors + reflection probes (plan in
//!   `studio_core::lighting::probe_plan`, ray-casts in the Editor).
//! * `lighting_bake` — Lightmapping.BakeAsync with per-quality LightingSettings.
//! * `lighting_snapshot` — main camera + orbit views, exposure analysis, realtime-light audit.
//! * `terrain_generate` — heightmap / biome / scatter preview from a spec (no Unity needed).
//! * `terrain_build` — export the data under `Design/terrain/<name>/` and build a Unity Terrain.
//! * `prop_scatter` — Poisson-disk props on any mesh surface (ray-cast onto colliders).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true to [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::lighting::{self, BakeMode, BakeQuality, Bounds3, LightBudget, LightInfo, LightingPreset};
use studio_core::terrain::{self, preview, TerrainSpec};
use studio_core::Role;

pub struct EnvTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

const SLIDER_KEYS: &str = "sun.pitch, sun.yaw, sun.intensity, ambient.intensity, fog.density, post.exposure, post.contrast, post.saturation, post.temperature, post.bloom_intensity, post.vignette_intensity";

pub const TOOLS: &[EnvTool] = &[
    EnvTool {
        name: "lighting_presets",
        description: "Lighting mood presets: list (built-in Sunny Day, Golden Hour, Overcast, Night, Horror, Neon City, Cozy Interior, Underwater + the project's Design/lighting/*.toml), get one as JSON, or save a preset (TOML: name, description, [sun] pitch/yaw/color/intensity/shadows, [ambient] mode skybox|gradient|color + colours, [fog], [reflection], [post] exposure/contrast/saturation/tonemapping none|neutral|aces/bloom_*/vignette_*/temperature/tint/lift/gamma/gain/[post.dof]). Save a tuned preset so the team can reuse it.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","save"]},
            "name": {"type":"string","description":"get: preset name; save: base preset to start from (default Sunny Day)"},
            "preset": {"type":"object","description":"save: full preset object (same keys as the TOML)"},
            "overrides": {"type":"object","description":format!("save: slider values to change: {SLIDER_KEYS}")},
            "saveAs": {"type":"string","description":"save: new preset name"}
        }), &["action"]),
    },
    EnvTool {
        name: "lighting_apply",
        description: "Apply a lighting mood to the open scene: directional sun (rotation/colour/intensity/shadows), ambient (skybox, sky/equator/ground gradient or flat), fog, reflection intensity/bounces and — on URP — a global 'Studio Lighting Volume' with a VolumeProfile (Assets/_Project/Lighting/<Preset>_Volume.asset: ColorAdjustments, Tonemapping, Bloom, Vignette, WhiteBalance, LiftGammaGain, DepthOfField). Sun/volume edits are undoable; previous RenderSettings are returned so they can be restored. With compare (default) it renders before/after views and reports exposure (clipped highlights, crushed shadows, verdict) and how much the frame changed — look at the returned image and iterate with overrides.",
        schema: || obj(json!({
            "preset": {"type":"string","description":"preset name (lighting_presets list)"},
            "spec": {"type":"object","description":"a full preset object instead of a name"},
            "overrides": {"type":"object","description":format!("slider values on top of the preset: {SLIDER_KEYS}")},
            "scenePath": {"type":"string","description":"Assets/….unity (default: active scene)"},
            "save": {"type":"boolean","description":"save the scene afterwards (default true)"},
            "compare": {"type":"boolean","description":"before/after snapshots + exposure (default true)"},
            "views": {"type":"integer","description":"extra orbit viewpoints besides the main camera, 0..4 (default 2)"}
        }), &[]),
    },
    EnvTool {
        name: "lighting_probes",
        description: "Place (or clear) light probes and reflection probes. place: a light-probe grid every `spacing` metres over the scene bounds, ray-cast down onto every walkable floor (colliders/terrain; several storeys get several layers) at `heights` above it, capped at maxProbes (spacing widens automatically); reflection probes (box projection) per room — objects named Room*/Area* or with a collider tagged 'Room' when present — otherwise on a coarse grid. Replaces the studio's previous probes ('Studio Light Probes' / 'Studio Reflection Probes'). Undoable.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["place","clear"]},
            "spacing": {"type":"number","description":"metres between probe columns (default 4)"},
            "heights": {"type":"array","items":{"type":"number"},"description":"metres above each floor (default [1, 3])"},
            "maxProbes": {"type":"integer","description":"default 3000, max 10000"},
            "reflectionCell": {"type":"number","description":"grid size for reflection probes when no rooms are found (default 30)"},
            "scenePath": {"type":"string"},
            "save": {"type":"boolean"}
        }), &["action"]),
    },
    EnvTool {
        name: "lighting_bake",
        description: "Bake lighting for the active scene with Lightmapping.BakeAsync: mode realtime (no lightmaps — environment lighting + reflection probes only), mixed (baked indirect + shadowmask, realtime direct) or baked (static lights fully baked; sets the scene's lights to that mode); quality draft|medium|high (lightmap resolution, max size, sample counts in a LightingSettings asset). The scene must be saved (save:true saves it). Takes seconds (draft) to many minutes (high).",
        schema: || obj(json!({
            "mode": {"type":"string","enum":["realtime","mixed","baked"]},
            "quality": {"type":"string","enum":["draft","medium","high"]},
            "save": {"type":"boolean","description":"save the scene before baking (default true)"},
            "timeoutSec": {"type":"integer","description":"default 1800"}
        }), &[]),
    },
    EnvTool {
        name: "lighting_snapshot",
        description: "Render the main camera plus up to 4 orbit viewpoints of the open scene (post-processing included), analyse exposure per image (mean, clipped highlights %, crushed shadows %, verdict + advice) and audit realtime lights (shadow casters vs budget, overlapping-light hotspots beyond URP's per-object limit, extra directional lights). Returns the first image so you can look at it.",
        schema: || obj(json!({
            "views": {"type":"integer","description":"orbit views besides the main camera, 0..4 (default 2)"},
            "size": {"type":"integer","description":"image width 256..1920 (default 960)"},
            "label": {"type":"string","description":"file label (default snapshot)"},
            "maxShadowCasters": {"type":"integer","description":"budget (default 4)"},
            "maxOverlap": {"type":"integer","description":"overlapping realtime lights per spot (default 8; 4 on mobile)"}
        }), &[]),
    },
    EnvTool {
        name: "terrain_generate",
        description: "Generate a terrain preview from a spec — no Unity needed: fBm/ridged/billow noise with domain warp, island falloff, terraces, thermal + hydraulic erosion, roads flattened along splines, biome painting (height/slope/moisture → texture layers) and Poisson-disk scatter (trees, props, grass details) with clearance around roads and exclusion zones. Returns the hillshaded biome preview image, height/slope stats, layer coverage, instance counts and performance notes. Start from a preset (rolling-hills, mountains, island, canyon) or a saved Design/terrain/<name>.toml; same seed ⇒ same terrain. save:true writes the spec TOML (Unity Systems / 3D only).",
        schema: || obj(json!({
            "preset": {"type":"string","enum":["rolling-hills","mountains","island","canyon"]},
            "specPath": {"type":"string","description":"Design/terrain/<name>.toml"},
            "spec": {"type":"object","description":"full spec object (keys as in the TOML: name, seed, resolution 129|257|513|1025, size [x, height, z] m, noise{kind,octaves,frequency,lacunarity,gain,warp,exponent,base,amplitude}, island{radius,falloff}, plateaus{levels,strength}, erosion{thermal_iterations,talus_deg,hydraulic_droplets,droplet_lifetime}, water_level, roads[{points [[x,z] 0..1], width, falloff, layer}], layers[{name,texture,normal,tile,color}], biomes[{layer,height,slope,moisture,weight,blend}], scatter[{name,kind tree|prop|detail,prefab,texture,min_distance,density,height,slope_max,layers,min_layer_weight,road_clearance,above_water,scale,max_count,align_to_normal}], exclusions[{center,radius}])"},
            "name": {"type":"string"}, "seed": {"type":"integer"},
            "resolution": {"type":"integer","enum":[129,257,513,1025]},
            "save": {"type":"boolean"},
            "previewSize": {"type":"integer","description":"preview image size 128..768 (default 512)"}
        }), &[]),
    },
    EnvTool {
        name: "terrain_build",
        description: "Build a terrain in the open (or a new) scene from a spec: writes Design/terrain/<name>.toml plus the exported data (heights.r16 16-bit RAW, splat.bin layer weights, detail maps, scatter.json), then the Editor creates TerrainData + TerrainLayers under Assets/_Project/Terrain/<name>/ (layers use your Assets/… textures — fetch CC0 ground textures with asset_library_search {type:\"texture\", query:\"grass\"} → asset_library_fetch → submit_for_review — or fall back to the layer colour), tree instances, prop GameObjects (≤ 2000) and detail layers. Undoable; replaces the previous build of the same name with replace:true.",
        schema: || obj(json!({
            "preset": {"type":"string","enum":["rolling-hills","mountains","island","canyon"]},
            "specPath": {"type":"string"},
            "spec": {"type":"object"},
            "name": {"type":"string"}, "seed": {"type":"integer"},
            "scenePath": {"type":"string","description":"Assets/_Project/Scenes/<Name>.unity (opened or created)"},
            "position": {"type":"array","items":{"type":"number"},"description":"world position of the terrain corner (default centred on the origin)"},
            "replace": {"type":"boolean"},
            "save": {"type":"boolean","description":"save the scene (default true)"},
            "timeoutSec": {"type":"integer"}
        }), &[]),
    },
    EnvTool {
        name: "prop_scatter",
        description: "Scatter a prefab over the surface of any object (level geometry, a non-terrain mesh with colliders): Poisson-disk positions (min distance, density, max count, seed) inside the target's bounds, ray-cast onto its colliders, optional slope limit and align-to-normal, random yaw and scale. Instances go under '<target>/Scatter_<prefab>' (replaced on re-run). Undoable.",
        schema: || obj(json!({
            "target": {"type":"string","description":"hierarchy path of the surface object"},
            "prefab": {"type":"string","description":"Assets/….prefab"},
            "minDistance": {"type":"number","description":"metres (default 3)"},
            "density": {"type":"number","description":"0..1 share of candidate spots used (default 0.7)"},
            "maxCount": {"type":"integer","description":"default 300, max 2000"},
            "seed": {"type":"integer"},
            "maxSlope": {"type":"number","description":"degrees (default 35)"},
            "scale": {"type":"array","items":{"type":"number"},"description":"[min, max] (default [0.9, 1.1])"},
            "alignToNormal": {"type":"boolean"},
            "save": {"type":"boolean"}
        }), &["target", "prefab"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["lighting_presets", "lighting_apply", "lighting_probes", "lighting_bake", "lighting_snapshot", "terrain_generate", "terrain_build", "prop_scatter"]),
    (Role::Modeling3d, &["lighting_presets", "lighting_apply", "lighting_probes", "lighting_bake", "lighting_snapshot", "terrain_generate", "terrain_build", "prop_scatter"]),
    (Role::IdeationGeneralist, &["terrain_generate"]),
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

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "lighting_presets" => presets(&ctx, &a),
        "lighting_apply" => apply(&ctx, &a).await,
        "lighting_probes" => probes(&ctx, &a).await,
        "lighting_bake" => bake(&ctx, &a).await,
        "lighting_snapshot" => snapshot_tool(&ctx, &a).await,
        "terrain_generate" => terrain_generate(&ctx, &a).await,
        "terrain_build" => terrain_build(&ctx, &a).await,
        "prop_scatter" => prop_scatter(&ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

// ------------------------------------------------------------------ lighting

/// Resolve the preset of a call: `spec` object > `preset` / `name` > Sunny Day, then overrides.
pub fn resolve_preset(root: &std::path::Path, a: &Value, name_key: &str) -> Result<LightingPreset> {
    let mut p = match a.get("spec").or_else(|| a.get("preset")).filter(|v| v.is_object()) {
        Some(v) => serde_json::from_value::<LightingPreset>(v.clone()).map_err(|e| anyhow::anyhow!("preset object: {e}"))?,
        None => match s(a, name_key) {
            Some(n) => lighting::find_preset(root, n)?,
            None => LightingPreset::default(),
        },
    };
    if let Some(o) = a.get("overrides").and_then(Value::as_object) {
        for (k, v) in o {
            let v = v.as_f64().with_context(|| format!("override {k} must be a number"))? as f32;
            p.set(k, v)?;
        }
    }
    p.validate()?;
    Ok(p)
}

fn presets(ctx: &Ctx, a: &Value) -> Result<Value> {
    let root = &ctx.worktree;
    match s(a, "action").unwrap_or("list") {
        "list" => {
            let (all, errors) = lighting::load_presets(root);
            let list: Vec<Value> = all
                .iter()
                .map(|(p, path)| {
                    json!({
                        "name": p.name, "description": p.description,
                        "source": path.as_ref().map(|f| ctx.rel(f)).unwrap_or_else(|| "built-in".into()),
                        "sun": {"pitch": p.sun.pitch, "color": p.sun.color, "intensity": p.sun.intensity},
                        "fog": p.fog.enabled, "exposure": p.post.exposure, "tonemapping": p.post.tonemapping,
                    })
                })
                .collect();
            Ok(json!({ "presets": list, "errors": errors, "sliders": lighting::SLIDERS.iter().map(|s| json!({"key": s.0, "label": s.1, "min": s.2, "max": s.3})).collect::<Vec<_>>() }))
        }
        "get" => {
            let p = lighting::find_preset(root, s(a, "name").context("name is required")?)?;
            Ok(json!({ "preset": p, "toml": p.to_toml()? }))
        }
        "save" => {
            let mut p = resolve_preset(root, a, "name")?;
            if let Some(n) = s(a, "saveAs") {
                p.name = n.chars().take(80).collect();
            }
            p.validate()?;
            let (abs, rel) = ctx.write_path(&p.path())?;
            if let Some(d) = abs.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&abs, p.to_toml()?)?;
            Ok(json!({ "saved": rel, "name": p.name }))
        }
        other => bail!("action must be list, get or save (got `{other}`)"),
    }
}

fn scene_arg(ctx: &Ctx, a: &Value) -> Result<Option<String>> {
    match s(a, "scenePath") {
        Some(p) => {
            let (_, rel) = ctx.read_path(p)?;
            if !rel.starts_with("Assets/") || !rel.ends_with(".unity") {
                bail!("scenePath must be an Assets/… .unity scene, got `{rel}`");
            }
            Ok(Some(rel))
        }
        None => Ok(None),
    }
}

/// Exposure + light audit for a `lighting_snapshot` bridge result (adds `exposure` per shot).
pub fn analyse_snapshot(r: &mut Value, budget: &LightBudget) {
    if let Some(shots) = r.get_mut("shots").and_then(Value::as_array_mut) {
        for shot in shots.iter_mut() {
            if let Some(p) = shot.get("path").and_then(Value::as_str).map(std::path::PathBuf::from) {
                shot["exposure"] = match studio_media::exposure::analyze_path(&p) {
                    Ok(e) => json!({"mean": e.mean, "overPct": e.over_pct, "underPct": e.under_pct, "p5": e.p5, "p95": e.p95, "verdict": e.verdict, "advice": e.advice}),
                    Err(e) => json!({"error": format!("{e:#}")}),
                };
            }
        }
    }
    let lights: Vec<LightInfo> = r.get("lights").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    r["lightAudit"] = serde_json::to_value(lighting::audit_lights(&lights, budget)).unwrap_or(Value::Null);
}

fn first_shot(r: &Value) -> Option<String> {
    r.pointer("/shots/0/path").and_then(Value::as_str).map(String::from)
}

async fn snapshot(ctx: &Ctx, views: u64, size: u64, label: &str, budget: &LightBudget) -> Result<Value> {
    let mut r = ctx.bridge().call("lighting_snapshot", json!({"views": views.min(4), "size": size.clamp(256, 1920), "label": label}), &ctx.bridge_opts(180)).await?.into_result()?;
    analyse_snapshot(&mut r, budget);
    Ok(r)
}

fn changed_pct(before: &str, after: &str) -> Option<f32> {
    let a = image::open(before).ok()?.to_rgba8();
    let b = image::open(after).ok()?.to_rgba8();
    Some(studio_media::image_diff::compare(&a, &b, 8).stats.changed_pct())
}

async fn apply(ctx: &Ctx, a: &Value) -> Result<Value> {
    let p = resolve_preset(&ctx.worktree, a, "preset")?;
    let scene = scene_arg(ctx, a)?;
    let compare = b(a, "compare", true);
    let views = a.get("views").and_then(Value::as_u64).unwrap_or(2);
    let budget = LightBudget::default();
    let before = if compare { snapshot(ctx, views, 960, "before", &budget).await.ok() } else { None };
    let mut args = p.plan(scene.as_deref());
    args["save"] = json!(b(a, "save", true));
    let mut r = ctx.bridge().call("lighting_apply", args, &ctx.bridge_opts(180)).await?.into_result()?;
    if let Some(idea) = ctx.idea.as_deref() {
        let assets: Vec<String> = r["assets"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &assets)?;
    }
    if compare {
        let after = snapshot(ctx, views, 960, "after", &budget).await?;
        let changed = match (before.as_ref().and_then(first_shot), first_shot(&after)) {
            (Some(x), Some(y)) => changed_pct(&x, &y),
            _ => None,
        };
        if let Some(img) = first_shot(&after) {
            r["__image"] = json!(img);
        }
        r["before"] = before.unwrap_or(Value::Null);
        r["after"] = after;
        r["changedPct"] = json!(changed);
    }
    r["preset"] = json!(p.name);
    r["next"] = json!("Look at the after image and its exposure verdict; tune with overrides (e.g. {\"post.exposure\": -0.3}) and apply again, then lighting_probes place → lighting_bake. Save a tuned mood with lighting_presets save.");
    Ok(r)
}

async fn probes(ctx: &Ctx, a: &Value) -> Result<Value> {
    let bridge = ctx.bridge();
    let mut base = json!({});
    if let Some(sc) = scene_arg(ctx, a)? {
        base["scenePath"] = json!(sc);
    }
    base["save"] = json!(b(a, "save", true));
    match s(a, "action").unwrap_or("place") {
        "clear" => lighting::clear_probes(&bridge, &ctx.bridge_opts(120), base).await,
        "place" => {
            let heights: Vec<f32> = a.get("heights").and_then(Value::as_array).map(|h| h.iter().filter_map(Value::as_f64).map(|v| v as f32).collect()).unwrap_or_default();
            let mut r = lighting::place_probes(
                &bridge,
                &ctx.bridge_opts(300),
                base,
                a.get("spacing").and_then(Value::as_f64).unwrap_or(4.0) as f32,
                &heights,
                a.get("maxProbes").and_then(Value::as_u64).unwrap_or(3000) as usize,
                a.get("reflectionCell").and_then(Value::as_f64).unwrap_or(30.0) as f32,
            )
            .await?;
            r["next"] = json!("lighting_bake {mode:\"mixed\", quality:\"draft\"} to bake probes + lightmaps, then lighting_snapshot to check.");
            Ok(r)
        }
        other => bail!("action must be place or clear (got `{other}`)"),
    }
}

pub fn bake_args(a: &Value) -> Result<Value> {
    let mode: BakeMode = serde_json::from_value(json!(s(a, "mode").unwrap_or("mixed"))).map_err(|_| anyhow::anyhow!("mode must be realtime, mixed or baked"))?;
    let quality: BakeQuality = serde_json::from_value(json!(s(a, "quality").unwrap_or("draft"))).map_err(|_| anyhow::anyhow!("quality must be draft, medium or high"))?;
    let mut v = lighting::bake_settings(mode, quality);
    v["save"] = json!(b(a, "save", true));
    Ok(v)
}

async fn bake(ctx: &Ctx, a: &Value) -> Result<Value> {
    let args = bake_args(a)?;
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(1800).clamp(60, 3600);
    let mut r = ctx.bridge().call("lighting_bake", args, &ctx.bridge_opts(secs)).await?.into_result()?;
    if let Some(idea) = ctx.idea.as_deref() {
        let assets: Vec<String> = r["assets"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &assets)?;
    }
    r["next"] = json!("lighting_snapshot to check the baked result (dark patches = missing probes or lightmap UVs; set 'Generate Lightmap UVs' on imported models).");
    Ok(r)
}

async fn snapshot_tool(ctx: &Ctx, a: &Value) -> Result<Value> {
    let budget = LightBudget {
        max_shadow_casters: a.get("maxShadowCasters").and_then(Value::as_u64).unwrap_or(4) as usize,
        max_overlap: a.get("maxOverlap").and_then(Value::as_u64).unwrap_or(8) as usize,
    };
    let label: String = s(a, "label").unwrap_or("snapshot").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(32).collect();
    let mut r = snapshot(ctx, a.get("views").and_then(Value::as_u64).unwrap_or(2), a.get("size").and_then(Value::as_u64).unwrap_or(960), if label.is_empty() { "snapshot" } else { &label }, &budget).await?;
    if let Some(img) = first_shot(&r) {
        r["__image"] = json!(img);
    }
    Ok(r)
}

// ------------------------------------------------------------------ terrain

/// The spec of a terrain call: `spec` object > `specPath` TOML > `preset` (default rolling-hills),
/// then `name` / `seed` / `resolution` overrides.
pub fn terrain_spec(ctx: &Ctx, a: &Value) -> Result<TerrainSpec> {
    let mut spec = if let Some(v) = a.get("spec").filter(|v| v.is_object()) {
        serde_json::from_value::<TerrainSpec>(v.clone()).map_err(|e| anyhow::anyhow!("spec: {e}"))?
    } else if let Some(p) = s(a, "specPath") {
        let (abs, rel) = ctx.read_path(p)?;
        if !rel.ends_with(".toml") {
            bail!("specPath must be a Design/terrain/<name>.toml");
        }
        TerrainSpec::load(&abs)?
    } else {
        let id = s(a, "preset").unwrap_or("rolling-hills");
        terrain::preset(id).with_context(|| format!("unknown preset `{id}` (rolling-hills, mountains, island, canyon)"))?
    };
    if let Some(n) = s(a, "name") {
        spec.name = n.chars().take(64).collect();
    }
    if let Some(seed) = a.get("seed").and_then(Value::as_u64) {
        spec.seed = seed;
    }
    if let Some(r) = a.get("resolution").and_then(Value::as_u64) {
        spec.resolution = r as usize;
    }
    spec.validate()?;
    Ok(spec)
}

fn summary(spec: &TerrainSpec, out: &terrain::TerrainOutput) -> Value {
    json!({
        "name": spec.name,
        "seed": spec.seed,
        "resolution": spec.resolution,
        "size": spec.size,
        "stats": out.stats,
        "scatter": out.scatter.iter().map(|x| json!({"name": x.name, "kind": x.kind, "count": x.count, "capped": x.capped, "prefab": x.prefab})).collect::<Vec<_>>(),
        "notes": out.notes,
    })
}

async fn generate(spec: TerrainSpec) -> Result<(TerrainSpec, terrain::TerrainOutput)> {
    tokio::task::spawn_blocking(move || terrain::generate(&spec).map(|o| (spec, o))).await?
}

async fn terrain_generate(ctx: &Ctx, a: &Value) -> Result<Value> {
    let spec = terrain_spec(ctx, a)?;
    let save = b(a, "save", false);
    let saved = if save {
        let (abs, rel) = ctx.write_path(&format!("{}/{}.toml", terrain::SPEC_DIR, spec.stem()))?;
        if let Some(d) = abs.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&abs, spec.to_toml()?)?;
        Some(rel)
    } else {
        None
    };
    let size = a.get("previewSize").and_then(Value::as_u64).unwrap_or(512).clamp(128, 768) as usize;
    let (spec, out) = generate(spec).await?;
    let img = preview::render(&out, &preview::PreviewOptions { max_px: size, ..Default::default() });
    let png = studio_media::exposure::encode_png(img.width as u32, img.height as u32, img.rgba)?;
    use base64::Engine;
    let mut r = summary(&spec, &out);
    r["saved"] = json!(saved);
    r["__image_inline"] = json!({"data": base64::engine::general_purpose::STANDARD.encode(&png), "mimeType": "image/png"});
    if let Some(idea) = ctx.idea.clone() {
        let project = ctx.project.clone();
        let worktree = ctx.worktree.clone();
        let role = ctx.role;
        match crate::gen::blocking(move || {
            studio_core::tool_preview::write_terrain_preview(&project, &worktree, &idea, role, &png)
        }).await {
            Ok(receipt) => r["previewReceipt"] = json!(receipt),
            Err(error) => {
                tracing::warn!(%error, "Could not save the terrain map");
                r["previewStatus"] = json!("The terrain map was generated but could not be saved for Review.");
            }
        }
    }
    r["next"] = json!(if ctx.role == Role::IdeationGeneralist {
        "Describe the terrain in the pitch (preset, seed, notable features); Unity Systems or 3D builds it with terrain_build."
    } else {
        "Iterate on seed / spec (noise, erosion, biomes, scatter), set layer textures (Assets/… — CC0 via asset_library_search) and prefabs, then terrain_build."
    });
    Ok(r)
}

async fn terrain_build(ctx: &Ctx, a: &Value) -> Result<Value> {
    let spec = terrain_spec(ctx, a)?;
    let scene = match s(a, "scenePath") {
        Some(p) => {
            let (_, rel) = ctx.read_path(p)?;
            if !rel.starts_with("Assets/_Project/Scenes/") || !rel.ends_with(".unity") {
                bail!("scenePath must be Assets/_Project/Scenes/<Name>.unity, got `{rel}`");
            }
            Some(rel)
        }
        None => None,
    };
    let (spec, out) = generate(spec).await?;
    if out.notes.iter().any(|n| n.level == terrain::NoteLevel::Error) {
        bail!("fix the errors first: {}", out.notes.iter().filter(|n| n.level == terrain::NoteLevel::Error).map(|n| n.message.as_str()).collect::<Vec<_>>().join("; "));
    }
    let mut written = vec![];
    for (rel, bytes) in terrain::export_files(&spec, &out)? {
        let (abs, rel) = ctx.write_path(&rel)?;
        if let Some(d) = abs.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&abs, bytes)?;
        written.push(rel);
    }
    let mut args = terrain::build_args(&spec, &out, scene.as_deref());
    for k in ["position", "replace"] {
        if let Some(v) = a.get(k) {
            args[k] = v.clone();
        }
    }
    args["save"] = json!(b(a, "save", true));
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(600).clamp(60, 1800);
    let mut r = ctx.bridge().call("terrain_build", args, &ctx.bridge_opts(secs)).await?.into_result()?;
    if let Some(idea) = ctx.idea.as_deref() {
        let assets: Vec<String> = r["assets"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &assets)?;
    }
    r["exported"] = json!(written);
    r["generated"] = summary(&spec, &out);
    r["next"] = json!("unity_screenshot or lighting_snapshot to look at it; lighting_apply a mood; adjust the spec and terrain_build {replace:true}.");
    Ok(r)
}

/// Poisson-disk XZ points inside `bounds` for `prop_scatter` (`[x, z, yaw, scale]`).
pub fn scatter_points(bounds: &Bounds3, min_distance: f32, density: f32, max_count: usize, seed: u64, scale: [f32; 2]) -> Vec<[f32; 4]> {
    let size = bounds.size();
    let mut rng = studio_core::levelgen::rng::Rng::new(seed ^ 0xC0FF_EE11);
    let r = min_distance.max(size[0].max(size[2]) / 1000.0).max(0.1);
    let mut out = vec![];
    for p in terrain::scatter::poisson_disk(size[0], size[2], r, seed, 200_000) {
        if !rng.chance(density) {
            continue;
        }
        if out.len() >= max_count {
            break;
        }
        let s = scale[0] + (scale[1] - scale[0]) * rng.f32();
        out.push([bounds.min[0] + p[0], bounds.min[2] + p[1], rng.f32() * 360.0, s]);
    }
    out
}

async fn prop_scatter(ctx: &Ctx, a: &Value) -> Result<Value> {
    let target = s(a, "target").context("target is required")?;
    if target.len() > 300 {
        bail!("target path is too long");
    }
    let (_, prefab) = ctx.read_path(s(a, "prefab").context("prefab is required")?)?;
    if !prefab.starts_with("Assets/") || !prefab.to_ascii_lowercase().ends_with(".prefab") {
        bail!("prefab must be an Assets/… .prefab");
    }
    let bridge = ctx.bridge();
    let info = bridge.call("prop_scatter", json!({"action": "bounds", "target": target}), &ctx.bridge_opts(60)).await?.into_result()?;
    let bounds: Bounds3 = serde_json::from_value(info["bounds"].clone()).context("bridge returned no bounds for the target")?;
    let scale = a.get("scale").and_then(Value::as_array).filter(|v| v.len() == 2).map(|v| [v[0].as_f64().unwrap_or(1.0) as f32, v[1].as_f64().unwrap_or(1.0) as f32]).unwrap_or([0.9, 1.1]);
    if !(scale[0] > 0.0 && scale[1] >= scale[0]) {
        bail!("scale must be [min, max] with 0 < min ≤ max");
    }
    let points = scatter_points(
        &bounds,
        a.get("minDistance").and_then(Value::as_f64).unwrap_or(3.0) as f32,
        a.get("density").and_then(Value::as_f64).unwrap_or(0.7).clamp(0.0, 1.0) as f32,
        (a.get("maxCount").and_then(Value::as_u64).unwrap_or(300) as usize).min(terrain::MAX_PROPS),
        a.get("seed").and_then(Value::as_u64).unwrap_or(1),
        scale,
    );
    let args = json!({
        "action": "place", "target": target, "prefab": prefab, "points": points,
        "maxSlope": a.get("maxSlope").and_then(Value::as_f64).unwrap_or(35.0),
        "alignToNormal": b(a, "alignToNormal", false), "save": b(a, "save", true),
    });
    let r = bridge.call("prop_scatter", args, &ctx.bridge_opts(300)).await?.into_result()?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_and_roles() {
        let mut seen = std::collections::HashSet::new();
        for t in TOOLS {
            assert!(seen.insert(t.name), "{}", t.name);
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for n in *tools {
                assert!(seen.contains(n), "{n}");
                assert!(role.may_call(n), "{role} should be allowed {n}");
            }
        }
        assert!(handles("terrain_build") && !handles("terrain_paint"));
        assert_eq!(list(Role::IdeationGeneralist).len(), 1);
        assert_eq!(list(Role::QaTelemetry).len(), 0);
        assert_eq!(list(Role::Modeling3d).len(), TOOLS.len());
    }

    #[test]
    fn preset_resolution_and_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let p = resolve_preset(tmp.path(), &json!({"preset": "golden hour", "overrides": {"post.exposure": 9.0, "sun.pitch": 20}}), "preset").unwrap();
        assert_eq!(p.name, "Golden Hour");
        assert_eq!(p.post.exposure, 3.0, "clamped to the slider range");
        assert_eq!(p.sun.pitch, 20.0);
        assert!(resolve_preset(tmp.path(), &json!({"overrides": {"sun.color": 1}}), "preset").is_err());
        assert!(resolve_preset(tmp.path(), &json!({"preset": "disco"}), "preset").is_err());
        let spec = serde_json::to_value(lighting::builtin_presets().pop().unwrap()).unwrap();
        assert_eq!(resolve_preset(tmp.path(), &json!({"spec": spec}), "preset").unwrap().name, "Underwater");
        assert_eq!(resolve_preset(tmp.path(), &json!({}), "preset").unwrap().name, "Sunny Day");
    }

    #[test]
    fn bake_args_parse() {
        let a = bake_args(&json!({"mode": "baked", "quality": "high", "save": false})).unwrap();
        assert_eq!(a["lightBakeType"], "Baked");
        assert_eq!(a["save"], false);
        assert_eq!(bake_args(&json!({})).unwrap()["mode"], "mixed");
        assert!(bake_args(&json!({"mode": "photon"})).is_err());
    }

    #[test]
    fn snapshot_analysis_adds_exposure_and_audit() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255])).save(&p).unwrap();
        let mut r = json!({
            "shots": [{"path": p.to_string_lossy(), "view": "main"}],
            "lights": [{"name": "Sun", "kind": "Directional", "mode": "Mixed", "shadows": "Soft", "position": [0, 0, 0], "range": 10, "intensity": 1}]
        });
        analyse_snapshot(&mut r, &LightBudget::default());
        assert_eq!(r["shots"][0]["exposure"]["verdict"], "overexposed");
        assert_eq!(r["lightAudit"]["ok"], true);
        assert_eq!(r["lightAudit"]["total"], 1);
    }

    #[test]
    fn prop_points_stay_in_bounds() {
        let b = Bounds3 { min: [-10.0, 0.0, 5.0], max: [10.0, 4.0, 25.0] };
        let pts = scatter_points(&b, 2.0, 1.0, 50, 3, [0.5, 2.0]);
        assert_eq!(pts.len(), 50);
        assert!(pts.iter().all(|p| p[0] >= -10.0 && p[0] < 10.0 && p[1] >= 5.0 && p[1] < 25.0 && (0.5..=2.0).contains(&p[3])));
        assert_eq!(pts, scatter_points(&b, 2.0, 1.0, 50, 3, [0.5, 2.0]));
        assert!(scatter_points(&b, 2.0, 0.0, 50, 3, [1.0, 1.0]).is_empty());
    }
}
