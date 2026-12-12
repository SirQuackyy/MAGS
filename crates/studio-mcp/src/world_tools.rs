//! Weather, day/night & water and the vehicle kit (com.studio.agentbridge 0.10.0).
//!
//! * `environment_spec` — presets / list / get / validate / save / preview (hour by hour) /
//!   timeline (weather preview) / events (what the music link listens to) for
//!   `Design/environment/<name>.toml` (`studio_core::environment`).
//! * `environment_build` — weather particles (VFX presets), water shader + material, the
//!   EnvironmentProfile and the scene setup in the Editor (`vfx_build`, `environment_build`).
//! * `environment_live` — clock / weather control in Play Mode (`environment_live`).
//! * `vehicle_profile` — presets / get / estimate / save / fields for `Design/vehicles/<name>.toml`.
//! * `vehicle_apply` — VehicleProfile asset (+ assign to a scene vehicle) (`vehicle_profile_apply`).
//! * `vehicle_test_track` — oval / figure-8 / hill-climb blockouts (`level_build`).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which [`handles`]
//! is true to [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::environment::{self as env, BuildOptions, EnvSpec};
use studio_core::vehicles::{self, TrackKind, VehicleProfile};
use studio_core::Role;

pub struct WorldTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[WorldTool] = &[
    WorldTool {
        name: "environment_spec",
        description: "Weather, day/night & water design (environment starter kit) in Design/environment/<name>.toml. Actions: presets (Temperate, Tropical Coast, Arctic), list, get {name|preset} (spec + validation + 3-hourly preview), validate {spec|toml|name}, save {spec|toml} (Unity Systems / 3D Modeling), preview {name|spec, step?} (sun elevation/azimuth, colours, fog per hour), timeline {name|spec, hours?=48, seed?} (weather changes from the schedule and random weather), events {name|spec} (HourChanged / PhaseChanged / WeatherChanged and the music mappings — what the adaptive music reacts to). Spec shape: name, [day] {start_hour, day_length_minutes, latitude, declination, north_offset, moon, moon_intensity, moon_color, [[day.key]] {hour, lighting_preset? (a Lighting tab preset fills sun/ambient/fog), sun_color, sun_intensity, ambient_sky/equator/ground, fog_color, fog_density, sky_exposure, sky_tint}, [[day.phase]] {name, start_hour}}, [weather] {initial, default_blend_seconds, [[weather.state]] {id, label, particles: rain|snow|Assets/….prefab, particle_rate, fog_density_add, wind, light_dim, wetness, ambient_loop, ambient_volume}, [[weather.transition]] {from, to, seconds} (* wildcard), [[weather.schedule]] {hour, state}, [weather.random] {enabled, min_minutes, max_minutes, weights}}, [water] {enabled, level, size, shallow_color, deep_color, wave_height, wave_scale, wave_speed, displacement, depth_before_submerged, …}, [music] {phase, weather, weather_intensity}, [deterministic] {freeze_in_batch_mode, hour, weather}.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["presets","list","get","validate","save","preview","timeline","events"]},
            "name": {"type":"string","description":"saved spec (Design/environment/<name>.toml)"},
            "preset": {"type":"string"},
            "spec": {"type":"object","description":"full spec (TOML shape as JSON)"},
            "toml": {"type":"string","description":"full spec as TOML text"},
            "hours": {"type":"number"},
            "seed": {"type":"integer"},
            "step": {"type":"number","description":"preview step in hours (default 3)"}
        }), &["action"]),
    },
    WorldTool {
        name: "environment_build",
        description: "Build an environment in the open Editor: weather particle prefabs from the rain/snow VFX presets (only when missing unless force), the water shader (Studio/Environment/Water from the water template) + material, the EnvironmentProfile asset (default Assets/_Project/Settings/Environment/Environment_<name>.asset) and — setupScene, default true — Environment_<name> in the open scene (TimeOfDay on the sun, WeatherSystem, Moon, EnvironmentMusicLink, Water plane + WaterVolume, UnderwaterEffect on the main camera). Needs the environment starter kit (unity_starter_kit_install kit=environment).",
        schema: || obj(json!({
            "name": {"type":"string","description":"saved spec name"},
            "preset": {"type":"string"},
            "spec": {"type":"object"},
            "setupScene": {"type":"boolean"},
            "saveScene": {"type":"boolean"},
            "force": {"type":"boolean","description":"rebuild particle prefabs and overwrite an edited water shader"},
            "assetPath": {"type":"string"}
        }), &[]),
    },
    WorldTool {
        name: "environment_live",
        description: "Drive the environment kit: status (hour, phase, weather, blend, frozen, sun elevation, dimming, fog, wind, wetness), set_time {hour} (also previews lighting in Edit Mode), set_weather {weather, seconds?} (Play Mode), freeze {hour?, weather?} (deterministic screenshots / golden images), unfreeze.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["status","set_time","set_weather","freeze","unfreeze"]},
            "hour": {"type":"number"},
            "weather": {"type":"string"},
            "seconds": {"type":"number"}
        }), &["action"]),
    },
    WorldTool {
        name: "vehicle_profile",
        description: "Vehicle tuner (vehicles starter kit): presets (Arcade, Sim-lite, Drift, Heavy truck, Kart, Speedboat, Hover racer), fields (every tunable with unit, range and which kinds use it), get {name|preset}, estimate {profile|preset|name} → top speed (and the gear that holds it; redline or drag limited), 0–100 km/h (5 ms simulation with automatic shifts and the traction limit), peak power/torque, kW per tonne, km/h per gear at the redline, axle weights, warnings; save {profile} → Design/vehicles/<name>.toml (Unity Systems). `profile` overrides a preset/base: numbers by field key (mass, max_torque, gears:[…], torque_curve:[[rpm frac, torque frac]…], kind car|boat|hover, drivetrain fwd|rwd|awd, differential open|locked, …).",
        schema: || obj(json!({
            "action": {"type":"string","enum":["presets","fields","get","estimate","save"]},
            "name": {"type":"string"},
            "preset": {"type":"string"},
            "profile": {"type":"object"}
        }), &["action"]),
    },
    WorldTool {
        name: "vehicle_apply",
        description: "Create/update the VehicleProfile asset (default Assets/_Project/Settings/Vehicles/Vehicle_<name>.asset) in the Editor from a saved profile, preset or inline profile; assignTo (scene object path) sets it on that vehicle's Car/Boat/Hover controller. Tune live afterwards with tweak_list / tweak_set (every value is [Tweakable]).",
        schema: || obj(json!({
            "name": {"type":"string"},
            "preset": {"type":"string"},
            "profile": {"type":"object"},
            "path": {"type":"string"},
            "assignTo": {"type":"string"}
        }), &[]),
    },
    WorldTool {
        name: "vehicle_test_track",
        description: "Generate a vehicle test track as a level layout: oval, figure-8 (two loops joined in the middle) or hill-climb (ramped steps up to level 4 and back down), scale 1..3, road width 2..6 cells; returns the ASCII preview and the validated layout. build:true builds it as a blockout in the Editor (level_build, 4 m cells, low walls as barriers; scenePath for a dedicated scene).",
        schema: || obj(json!({
            "kind": {"type":"string","enum":["oval","figure-8","hill-climb"]},
            "scale": {"type":"integer"},
            "width": {"type":"integer"},
            "build": {"type":"boolean"},
            "scenePath": {"type":"string"}
        }), &["kind"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["environment_spec", "environment_build", "environment_live", "vehicle_profile", "vehicle_apply", "vehicle_test_track"]),
    (Role::Modeling3d, &["environment_spec", "environment_build", "environment_live"]),
    (Role::AudioSound, &["environment_spec"]),
    (Role::IdeationGeneralist, &["environment_spec", "vehicle_profile"]),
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

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "environment_spec" => env_spec(&ctx, &a),
        "environment_build" => env_build(&ctx, &a).await,
        "environment_live" => env_live(&ctx, &a).await,
        "vehicle_profile" => vehicle_profile(&ctx, &a),
        "vehicle_apply" => vehicle_apply(&ctx, &a).await,
        "vehicle_test_track" => test_track(&ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

fn record(ctx: &Ctx, r: &Value, extra: &[String]) -> Result<()> {
    let Some(idea) = ctx.idea.as_deref() else { return Ok(()) };
    let mut paths: Vec<String> = r["written"].as_array().map(|w| w.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    paths.extend(extra.iter().cloned());
    paths.sort();
    paths.dedup();
    studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &paths)?;
    Ok(())
}

// ------------------------------------------------------------------ environment

/// Spec from `spec` (JSON in the TOML shape), `toml`, `preset` or a saved `name`.
fn spec_arg(ctx: &Ctx, a: &Value) -> Result<EnvSpec> {
    if let Some(v) = a.get("spec").filter(|v| v.is_object()) {
        return serde_json::from_value(v.clone()).context("spec must use the environment TOML shape (snake_case keys, day.key / day.phase / weather.state lists)");
    }
    if let Some(t) = s(a, "toml") {
        if t.len() > 200_000 {
            bail!("toml is larger than 200 kB");
        }
        return env::parse(t);
    }
    if let Some(p) = s(a, "preset") {
        return env::preset(p).with_context(|| format!("unknown preset `{p}` (Temperate, Tropical Coast, Arctic)"));
    }
    if let Some(n) = s(a, "name") {
        return env::load(&ctx.worktree, n);
    }
    bail!("pass spec {{…}}, toml, preset or name")
}

fn env_spec(ctx: &Ctx, a: &Value) -> Result<Value> {
    let lighting = env::lighting_presets(&ctx.worktree);
    match s(a, "action").unwrap_or("presets") {
        "presets" => Ok(json!({ "presets": env::presets().iter().map(|p| json!({ "name": p.name, "description": p.description, "water": p.water.enabled, "randomWeather": p.weather.random.enabled })).collect::<Vec<_>>(), "particlePresets": env::PARTICLE_PRESETS, "lightingPresets": lighting.iter().map(|p| p.name.clone()).collect::<Vec<_>>() })),
        "list" => Ok(json!({ "saved": env::list(&ctx.worktree), "presets": env::presets().iter().map(|p| p.name.clone()).collect::<Vec<_>>() })),
        "get" => {
            let spec = spec_arg(ctx, a)?;
            let report = env::validate(&spec, &lighting);
            let preview = if report.ok() { json!(env::day_preview(&spec, &lighting, 3.0)?) } else { Value::Null };
            Ok(json!({ "spec": spec, "toml": env::to_toml(&spec)?, "validation": report, "preview": preview, "events": env::music_events(&spec) }))
        }
        "validate" => {
            let spec = spec_arg(ctx, a)?;
            let report = env::validate(&spec, &lighting);
            Ok(json!({ "ok": report.ok(), "errors": report.errors, "warnings": report.warnings }))
        }
        "save" => {
            let spec = spec_arg(ctx, a)?;
            let report = env::validate(&spec, &lighting);
            if !report.ok() {
                bail!("not saved — fix these first:\n  {}", report.errors.join("\n  "));
            }
            ctx.write_path(&env::design_path(&spec.name))?;
            let rel = env::save(&ctx.worktree, &spec)?;
            Ok(json!({ "saved": rel, "warnings": report.warnings, "next": "environment_build {name} builds it in the Editor (needs the environment starter kit)." }))
        }
        "preview" => {
            let spec = spec_arg(ctx, a)?;
            let step = a.get("step").and_then(Value::as_f64).unwrap_or(3.0) as f32;
            Ok(json!({ "name": spec.name, "hours": env::day_preview(&spec, &lighting, step)? }))
        }
        "timeline" => {
            let spec = spec_arg(ctx, a)?;
            let hours = a.get("hours").and_then(Value::as_f64).unwrap_or(48.0) as f32;
            let seed = a.get("seed").and_then(Value::as_u64).unwrap_or(1);
            Ok(json!({ "name": spec.name, "startHour": spec.day.start_hour, "initial": spec.weather.initial, "events": env::weather_timeline(&spec, hours, seed), "note": "random weather in the game draws its own times; this preview shows how often and which states" }))
        }
        "events" => Ok(env::music_events(&spec_arg(ctx, a)?)),
        other => bail!("unknown action `{other}` (presets|list|get|validate|save|preview|timeline|events)"),
    }
}

async fn env_build(ctx: &Ctx, a: &Value) -> Result<Value> {
    let spec = spec_arg(ctx, a)?;
    let lighting = env::lighting_presets(&ctx.worktree);
    let opts = BuildOptions {
        setup_scene: a.get("setupScene").and_then(Value::as_bool).unwrap_or(true),
        save_scene: a.get("saveScene").and_then(Value::as_bool).unwrap_or(false),
        force: a.get("force").and_then(Value::as_bool).unwrap_or(false),
        asset_path: s(a, "assetPath").map(str::to_owned),
    };
    if let Some(p) = &opts.asset_path {
        ctx.read_path(p)?;
    }
    let plan = env::build_plan(&spec, &lighting, &opts)?;
    let bridge = ctx.bridge();
    let mut built = vec![];
    for p in &plan.vfx {
        if !opts.force && ctx.worktree.join(&p.prefab_path).is_file() {
            continue;
        }
        let tex = studio_core::vfx::procedural_textures(p);
        let root = ctx.worktree.clone();
        tokio::task::spawn_blocking(move || studio_media::vfx_textures::ensure(&root, &tex)).await??;
        bridge.call("vfx_build", json!({ "plan": p }), &ctx.bridge_opts(120)).await?.into_result()?;
        built.push(p.prefab_path.clone());
    }
    let mut r = bridge.call("environment_build", plan.request.clone(), &ctx.bridge_opts(120)).await?.into_result()?;
    record(ctx, &r, &env::written_paths(&plan))?;
    r["builtParticles"] = json!(built);
    r["validation"] = json!(env::validate(&spec, &lighting));
    Ok(r)
}

async fn env_live(ctx: &Ctx, a: &Value) -> Result<Value> {
    let action = s(a, "action").unwrap_or("status");
    let mut args = json!({ "action": action });
    for k in ["hour", "weather", "seconds"] {
        if let Some(v) = a.get(k) {
            args[k] = v.clone();
        }
    }
    ctx.bridge().call("environment_live", args, &ctx.bridge_opts(20)).await?.into_result()
}

// ------------------------------------------------------------------ vehicles

/// Apply a partial `profile` object over a base profile.
pub fn apply_overrides(mut base: VehicleProfile, o: &Value) -> Result<VehicleProfile> {
    let Some(map) = o.as_object() else { bail!("profile must be an object") };
    for (k, v) in map {
        match k.as_str() {
            "name" => base.name = v.as_str().unwrap_or_default().chars().take(60).collect(),
            "kind" | "drivetrain" | "differential" => {
                let text = v.as_str().with_context(|| format!("profile.{k} must be a string"))?;
                let quoted = Value::String(text.trim().to_ascii_lowercase());
                match k.as_str() {
                    "kind" => base.kind = serde_json::from_value(quoted).context("kind: car, boat or hover")?,
                    "drivetrain" => base.drivetrain = serde_json::from_value(quoted).context("drivetrain: fwd, rwd or awd")?,
                    _ => base.differential = serde_json::from_value(quoted).context("differential: open or locked")?,
                }
            }
            "gears" => base.gears = serde_json::from_value(v.clone()).context("gears: [ratio, …]")?,
            "torque_curve" => base.torque_curve = serde_json::from_value(v.clone()).context("torque_curve: [[rpm fraction, torque fraction], …]")?,
            key => {
                let x = v.as_f64().with_context(|| format!("profile.{key} must be a number"))?;
                base.set(key, x as f32)?;
            }
        }
    }
    if base.name.trim().is_empty() {
        base.name = "Custom".into();
    }
    Ok(base.clamped())
}

fn profile_arg(ctx: &Ctx, a: &Value) -> Result<VehicleProfile> {
    let base = match (s(a, "preset"), s(a, "name")) {
        (Some(p), _) => vehicles::preset(p).with_context(|| format!("unknown preset `{p}` (Arcade, Sim-lite, Drift, Heavy truck, Kart, Speedboat, Hover racer)"))?,
        (None, Some(n)) => vehicles::load(&ctx.worktree, n)?,
        (None, None) => VehicleProfile::default(),
    };
    match a.get("profile").filter(|v| v.is_object()) {
        Some(o) => apply_overrides(base, o),
        None if s(a, "preset").is_some() || s(a, "name").is_some() => Ok(base),
        None => bail!("pass profile {{…}}, preset or name"),
    }
}

fn vehicle_profile(ctx: &Ctx, a: &Value) -> Result<Value> {
    match s(a, "action").unwrap_or("presets") {
        "presets" => Ok(json!({ "presets": vehicles::presets().iter().map(vehicles::describe).collect::<Vec<_>>(), "saved": vehicles::list(&ctx.worktree) })),
        "fields" => Ok(json!({ "fields": vehicles::FIELDS, "kinds": ["car", "boat", "hover"], "drivetrains": ["fwd", "rwd", "awd"], "differentials": ["open", "locked"] })),
        "get" | "estimate" => Ok(vehicles::describe(&profile_arg(ctx, a)?)),
        "save" => {
            let p = profile_arg(ctx, a)?;
            ctx.write_path(&vehicles::design_path(&p.name))?;
            let rel = vehicles::save(&ctx.worktree, &p)?;
            let mut out = vehicles::describe(&p);
            out["saved"] = json!(rel);
            Ok(out)
        }
        other => bail!("unknown action `{other}` (presets|fields|get|estimate|save)"),
    }
}

async fn vehicle_apply(ctx: &Ctx, a: &Value) -> Result<Value> {
    let p = profile_arg(ctx, a)?;
    if let Some(path) = s(a, "path") {
        ctx.read_path(path)?;
    }
    let req = vehicles::apply_request(&p, s(a, "path"), s(a, "assignTo"));
    let mut r = ctx.bridge().call("vehicle_profile_apply", req, &ctx.bridge_opts(30)).await?.into_result()?;
    record(ctx, &r, &[])?;
    r["estimate"] = json!(vehicles::estimate(&p));
    Ok(r)
}

async fn test_track(ctx: &Ctx, a: &Value) -> Result<Value> {
    let kind: TrackKind = s(a, "kind").unwrap_or("oval").parse().map_err(anyhow::Error::msg)?;
    let scale = a.get("scale").and_then(Value::as_u64).unwrap_or(1) as usize;
    let width = a.get("width").and_then(Value::as_u64).unwrap_or(4) as usize;
    let t = vehicles::test_track(kind, scale, width)?;
    let mut out = json!({
        "kind": kind.as_str(),
        "ascii": t.layout.ascii(),
        "summary": t.layout.summary(),
        "validation": t.layout.validation,
        "lapCells": t.lap_cells,
        "cellSize": t.cell_size,
        "layout": t.layout,
    });
    if a.get("build").and_then(Value::as_bool) == Some(true) {
        if let Some(scene) = s(a, "scenePath") {
            ctx.read_path(scene)?;
        }
        let r = ctx.bridge().call("level_build", vehicles::track_build_request(&t, s(a, "scenePath")), &ctx.bridge_opts(120)).await?.into_result()?;
        record(ctx, &r, &[])?;
        out["build"] = r;
    } else {
        out["next"] = json!("vehicle_test_track {kind, build:true} builds it as a blockout (Unity Systems).");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_tools_match_roles_rs() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{t} not allowed for {role:?} in roles.rs");
                assert!(handles(t));
            }
        }
        assert!(!Role::IdeationGeneralist.may_call("environment_build"), "ideation only reads environments");
        assert!(!Role::AudioSound.may_call("environment_live"));
        assert_eq!(list(Role::UnitySystems).len(), 6);
        for t in list(Role::UnitySystems) {
            assert_eq!(t["inputSchema"]["type"], "object");
        }
    }

    #[test]
    fn profile_overrides() {
        let base = vehicles::preset("Sim-lite").unwrap();
        let p = apply_overrides(base, &json!({ "name": "Rally", "drivetrain": "AWD", "mass": 1200, "gears": [3.0, 2.0, 1.4], "torque_curve": [[0.0, 0.6], [1.0, 0.8]] })).unwrap();
        assert_eq!(p.name, "Rally");
        assert_eq!(p.drivetrain, vehicles::Drivetrain::Awd);
        assert_eq!(p.mass, 1200.0);
        assert_eq!(p.gears, vec![3.0, 2.0, 1.4]);
        assert!(apply_overrides(vehicles::VehicleProfile::default(), &json!({ "kind": "spaceship" })).is_err());
        assert!(apply_overrides(vehicles::VehicleProfile::default(), &json!({ "warp": 9 })).is_err());
        assert!(apply_overrides(vehicles::VehicleProfile::default(), &json!({ "mass": "heavy" })).is_err());
    }

    #[test]
    fn json_spec_matches_toml_shape() {
        let spec = env::preset("Temperate").unwrap();
        let v = serde_json::to_value(&spec).unwrap();
        let back: EnvSpec = serde_json::from_value(v).unwrap();
        assert_eq!(back, spec);
    }

    /// Each role's AGENT.md (bundled into new projects) and the layout doc describe its tools.
    #[test]
    fn docs_mention_the_world_tools() {
        let docs: &[(Role, &str)] = &[
            (Role::UnitySystems, include_str!("../../studio-templates/bundle/.gamedev-agent/unity-systems/AGENT.md")),
            (Role::Modeling3d, include_str!("../../studio-templates/bundle/.gamedev-agent/3d-modeling/AGENT.md")),
            (Role::AudioSound, include_str!("../../studio-templates/bundle/.gamedev-agent/audio-sound/AGENT.md")),
            (Role::IdeationGeneralist, include_str!("../../studio-templates/bundle/.gamedev-agent/ideation-generalist/AGENT.md")),
        ];
        let layout = include_str!("../../../docs/project-layout.md");
        for (role, text) in docs {
            for (r, tools) in ROLE_TOOLS {
                if r == role {
                    for t in *tools {
                        assert!(text.contains(t), "{role}/AGENT.md does not mention {t}");
                        assert!(layout.contains(&format!("`{t}`")), "docs/project-layout.md lacks {t}");
                    }
                }
            }
        }
        // Windows checkouts may convert the doc to CRLF
        let guide = include_str!("../../../docs/environment-and-vehicles.md").replace("\r\n", "\n");
        let guide = guide.as_str();
        for t in names() {
            assert!(guide.contains(t), "docs/environment-and-vehicles.md lacks {t}");
        }
        // the documented example spec parses with today's schema
        let example = guide.split("```toml\n").nth(1).and_then(|s| s.split("```").next()).expect("toml example");
        let spec = env::parse(example).expect("doc example parses");
        assert_eq!(spec.name, "Island");
        assert_eq!(spec.weather.states.len(), 1);
        assert_eq!(spec.day.keys.len(), 2);
    }
}
