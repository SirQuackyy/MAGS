//! Dynamic difficulty tools: `difficulty_profile` (list / get / new / set / validate / apply to
//! Unity), `difficulty_simulate` (Monte Carlo of the director over recorded playtests) and
//! `difficulty_fit` (tune gain / hysteresis / initial level for time in the flow band).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`; writes go through the
//! role's write guard (`Design/difficulty/**`).

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::difficulty::{self, DifficultyProfile, SessionStats, SimOptions, SimReport};
use studio_core::Role;

pub struct DifficultyTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[DifficultyTool] = &[
    DifficultyTool {
        name: "difficulty_profile",
        description: "Dynamic difficulty profiles in Design/difficulty/<name>.toml (the `difficulty` starter kit's DifficultyDirector reads them as a DifficultyProfile asset). Actions: list; get {name}; new {name, experience?: Relaxed | Challenging but fair | Hardcore}; set {name, profile} (full profile JSON as returned by get — validated); validate {profile}; apply {name} writes Assets/_Project/Settings/Difficulty/<name>.asset in the open Editor (install the kit first: unity_starter_kit_install kit=difficulty). Profile: target {deaths_per_10min, band, damage_per_min}, director {initial, min, max, gain, hysteresis, max_step, update_interval_s, window_s}, assist_level, signals {weights, checkpoint_par_s, accuracy_target}, parameters [{name, label, points [[level, value]…]}], elasticity (simulation model).",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","new","set","validate","apply"]},
            "name": {"type":"string"},
            "experience": {"type":"string"},
            "profile": {"type":"object"}
        }), &["action"]),
    },
    DifficultyTool {
        name: "difficulty_simulate",
        description: "Simulate a difficulty profile over the recorded playtests (Tests/Replays with StudioTelemetry player_death / player_damage / difficulty events): per session the level over time (mean and p10–p90 over runs), time in the target flow band, oscillations, deaths per 10 min. Use it to compare tunings before changing the game.",
        schema: || obj(json!({
            "name": {"type":"string","description":"saved profile (or pass profile)"},
            "profile": {"type":"object"},
            "scenePath": {"type":"string","description":"only sessions recorded in this scene"},
            "runs": {"type":"integer","minimum":1,"maximum":500},
            "seed": {"type":"integer","minimum":0},
            "assist": {"type":"boolean","description":"simulate assist mode (level capped at assist_level)"}
        }), &[]),
    },
    DifficultyTool {
        name: "difficulty_fit",
        description: "Fit the director to the recorded playtests: grid-searches gain × hysteresis × initial level for the most time inside the target band (penalising oscillation and distance from the target death rate) and reports before/after plus the top candidates. save:true writes the fitted profile back (roles that may write Design/difficulty/).",
        schema: || obj(json!({
            "name": {"type":"string"},
            "scenePath": {"type":"string"},
            "runs": {"type":"integer","minimum":5,"maximum":200},
            "seed": {"type":"integer","minimum":0},
            "save": {"type":"boolean"}
        }), &["name"]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["difficulty_profile", "difficulty_simulate", "difficulty_fit"]),
    (Role::IdeationGeneralist, &["difficulty_profile", "difficulty_simulate", "difficulty_fit"]),
    (Role::QaTelemetry, &["difficulty_profile", "difficulty_simulate", "difficulty_fit"]),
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

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "difficulty_profile" => profile_tool(ctx, a).await,
        "difficulty_simulate" => simulate_tool(ctx, a).await,
        "difficulty_fit" => fit_tool(ctx, a).await,
        other => bail!("unknown difficulty tool `{other}`"),
    }
}

fn name_arg(a: &Value) -> Result<String> {
    a.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).context("name is required")
}

/// Profile JSON → profile (serde defaults fill what's missing; the name argument wins).
pub fn profile_from(v: &Value, name: Option<&str>) -> Result<DifficultyProfile> {
    let mut p: DifficultyProfile = serde_json::from_value(v.clone()).context("profile must match the shape difficulty_profile get returns")?;
    if let Some(n) = name {
        p.name = n.into();
    }
    Ok(p)
}

/// New profile for a target experience preset.
pub fn new_profile(name: &str, experience: Option<&str>) -> Result<DifficultyProfile> {
    let mut p = DifficultyProfile { name: name.into(), ..Default::default() };
    if let Some(e) = experience.filter(|e| !e.trim().is_empty()) {
        let (_, deaths, band) = difficulty::EXPERIENCES.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(e.trim())).with_context(|| format!("unknown experience `{e}` (Relaxed, Challenging but fair, Hardcore)"))?;
        p.target.deaths_per_10min = *deaths;
        p.target.band = *band;
    }
    p.validate()?;
    Ok(p)
}

/// Profiles live in the worktree; fall back to the main project for reading.
fn load(ctx: &Ctx, name: &str) -> Result<DifficultyProfile> {
    difficulty::load_profile(&ctx.worktree, name).or_else(|e| if ctx.project != ctx.worktree { difficulty::load_profile(&ctx.project, name) } else { Err(e) })
}

fn save(ctx: &Ctx, p: &DifficultyProfile) -> Result<String> {
    if ctx.role == Role::QaTelemetry {
        bail!("QA reads and simulates difficulty profiles; Unity Systems or Ideation change them");
    }
    p.validate()?;
    let (_, rel) = ctx.write_path(&format!("{}/{}.toml", difficulty::DIR, p.name))?;
    difficulty::save_profile(&ctx.worktree, p)?;
    Ok(rel)
}

async fn profile_tool(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = a.get("action").and_then(Value::as_str).unwrap_or("");
    match action {
        "list" => {
            let mut names = difficulty::list_profiles(&ctx.worktree);
            if names.is_empty() && ctx.project != ctx.worktree {
                names = difficulty::list_profiles(&ctx.project);
            }
            Ok(json!({"profiles": names, "experiences": difficulty::EXPERIENCES.iter().map(|(n, d, b)| json!({"name": n, "deathsPer10Min": d, "band": b})).collect::<Vec<_>>()}))
        }
        "get" => {
            let p = load(&ctx, &name_arg(&a)?)?;
            Ok(json!({"profile": p, "problems": p.problems()}))
        }
        "new" => {
            let name = name_arg(&a)?;
            if difficulty::profile_path(&ctx.worktree, &name).exists() {
                bail!("profile `{name}` exists — use set");
            }
            let p = new_profile(&name, a.get("experience").and_then(Value::as_str))?;
            let rel = save(&ctx, &p)?;
            Ok(json!({"saved": rel, "profile": p}))
        }
        "set" => {
            let name = name_arg(&a)?;
            let p = profile_from(a.get("profile").context("profile is required")?, Some(&name))?;
            let rel = save(&ctx, &p)?;
            Ok(json!({"saved": rel}))
        }
        "validate" => {
            let p = profile_from(a.get("profile").context("profile is required")?, a.get("name").and_then(Value::as_str))?;
            Ok(json!({"problems": p.problems()}))
        }
        "apply" => {
            if ctx.role != Role::UnitySystems {
                bail!("only Unity Systems writes the DifficultyProfile asset into the project");
            }
            let p = load(&ctx, &name_arg(&a)?)?;
            let r = difficulty::apply_to_unity(&ctx.bridge(), &ctx.bridge_opts(60), &p).await?;
            if let (Some(idea), Some(path)) = (ctx.idea.as_deref(), r["path"].as_str()) {
                studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &[path.to_owned()])?;
            }
            Ok(r)
        }
        other => bail!("unknown action `{other}` (list, get, new, set, validate, apply)"),
    }
}

fn sessions(ctx: &Ctx, a: &Value) -> Vec<SessionStats> {
    let scene = a.get("scenePath").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let mut s = difficulty::load_sessions(&ctx.worktree, scene);
    if s.is_empty() && ctx.project != ctx.worktree {
        s = difficulty::load_sessions(&ctx.project, scene);
    }
    s
}

fn sim_opts(a: &Value, default_runs: usize) -> SimOptions {
    SimOptions {
        runs: a.get("runs").and_then(Value::as_u64).map(|r| r as usize).unwrap_or(default_runs).clamp(1, 500),
        seed: a.get("seed").and_then(Value::as_u64).unwrap_or(1),
        assist: a.get("assist").and_then(Value::as_bool).unwrap_or(false),
    }
}

/// Report with level series thinned to ≤ 40 points per session (agents don't need every step).
pub fn sim_json(r: &SimReport) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
    if let Some(ss) = v["sessions"].as_array_mut() {
        for s in ss {
            if let Some(series) = s["level"].as_array() {
                let n = series.len();
                if n > 40 {
                    let step = n.div_ceil(40);
                    let thin: Vec<Value> = series.iter().enumerate().filter(|(i, _)| i % step == 0 || *i == n - 1).map(|(_, x)| x.clone()).collect();
                    s["level"] = json!(thin);
                }
            }
        }
    }
    v
}

async fn simulate_tool(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let p = match a.get("profile") {
        Some(v) => profile_from(v, a.get("name").and_then(Value::as_str))?,
        None => load(&ctx, &name_arg(&a)?)?,
    };
    let s = sessions(&ctx, &a);
    let opts = sim_opts(&a, 40);
    let r = tokio::task::spawn_blocking(move || difficulty::simulate(&p, &s, &opts)).await??;
    Ok(sim_json(&r))
}

async fn fit_tool(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let p = load(&ctx, &name_arg(&a)?)?;
    let s = sessions(&ctx, &a);
    let opts = sim_opts(&a, 20);
    let r = tokio::task::spawn_blocking(move || difficulty::fit(&p, &s, &opts)).await??;
    let saved = if a.get("save").and_then(Value::as_bool).unwrap_or(false) { Some(save(&ctx, &r.fitted)?) } else { None };
    Ok(json!({
        "before": {"timeInBand": r.before.mean_time_in_band, "oscillations": r.before.mean_oscillations, "deathsPer10Min": r.before.mean_deaths_per_10min},
        "after": {"timeInBand": r.after.mean_time_in_band, "oscillations": r.after.mean_oscillations, "deathsPer10Min": r.after.mean_deaths_per_10min},
        "fittedDirector": r.fitted.director,
        "top": r.top,
        "notes": r.after.notes,
        "saved": saved,
        "next": if saved.is_some() { "difficulty_profile apply (Unity Systems) writes it into the game" } else { "save:true writes the fitted profile; then difficulty_profile apply" },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_and_roles() {
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        assert!(!Role::AudioSound.may_call("difficulty_fit"));
    }

    #[test]
    fn presets_and_profile_json() {
        let p = new_profile("boss", Some("hardcore")).unwrap();
        assert_eq!(p.target.deaths_per_10min, 10.0);
        assert!(new_profile("boss", Some("nightmare")).is_err());
        let v = serde_json::to_value(&p).unwrap();
        let back = profile_from(&v, Some("boss2")).unwrap();
        assert_eq!(back.name, "boss2");
        assert_eq!(back.target, p.target);
        // partial JSON: defaults fill the rest
        let partial = profile_from(&json!({"director": {"gain": 0.5}}), Some("x")).unwrap();
        assert_eq!(partial.director.gain, 0.5);
        assert_eq!(partial.director.window_s, 300.0);
    }

    #[test]
    fn sim_json_thins_series() {
        let s = SessionStats { name: "a".into(), scene: String::new(), duration_s: 3600.0, deaths: 20, damage_events: 0, damage_total: 0.0, recorded_level: None };
        let p = DifficultyProfile { director: difficulty::Director { update_interval_s: 10.0, ..Default::default() }, ..Default::default() };
        let r = difficulty::simulate(&p, &[s], &SimOptions { runs: 3, seed: 1, assist: false }).unwrap();
        assert!(r.sessions[0].level.len() > 300);
        let v = sim_json(&r);
        let n = v["sessions"][0]["level"].as_array().unwrap().len();
        assert!(n <= 41, "{n}");
    }
}
