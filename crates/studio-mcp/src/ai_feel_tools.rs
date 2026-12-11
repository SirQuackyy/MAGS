//! Enemy AI behaviour trees and the controller feel tuner (com.studio.agentbridge 0.8.0).
//!
//! * `ai_tree_check` — validate a `Design/ai/<enemy>.toml|json` tree (or an inline one): unknown
//!   leaves, missing/mistyped blackboard keys, unreachable children, branches that never finish;
//!   optional dry-run with scripted condition/action results (`studio_core::ai_tree::sim`).
//! * `ai_tree_build` — compile + write the BehaviourTreeAsset in the Editor (`ai_tree_build`).
//! * `ai_debug` — live debugger: running enemies, snapshots of a watched one (`ai_debug`).
//! * `feel_profile` — presets / derived physics / save / apply a `CharacterFeel` (`feel_profile_apply`).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true to [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::ai_tree::{self, sim, validate, TreeDef};
use studio_core::feel_tuner::{self, FeelDesign};
use studio_core::Role;

pub struct AiTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[AiTool] = &[
    AiTool {
        name: "ai_tree_check",
        description: "Check an enemy behaviour tree (ai-behaviour starter kit) from Design/ai/<enemy>.toml|json or inline: unknown node types/actions/conditions, missing arguments, undeclared or mistyped blackboard keys (reserved keys: self, target, can_see, can_hear, last_seen, has_last_seen, health, home), children that can never run (after a child that can't fail in a selector / can't succeed in a sequence), repeaters without an exit under a parallel, cycles and orphans. Optional `simulate` dry-runs the tick semantics with scripted results: {ticks, dt, conditions: {nodeId|name: [bool…]}, actions: {nodeId|name: [\"running\"|\"success\"|\"failure\"…]}, values: {key: [number…]}} → per tick the root result, running path, ticked and aborted nodes. Also lists the built-in leaves when `catalog` is true.",
        schema: || obj(json!({
            "path": {"type":"string","description":"Design/ai/<enemy>.toml or .json"},
            "tree": {"type":"object","description":"inline tree (flat [[node]] list as `node`, or nested `root`)"},
            "simulate": {"type":"object"},
            "catalog": {"type":"boolean"}
        }), &[]),
    },
    AiTool {
        name: "ai_tree_build",
        description: "Validate and compile Design/ai/<enemy>.toml into a BehaviourTreeAsset (default Assets/_Project/AI/<Name>.asset) in the open Editor. Refuses trees with errors. Then add an EnemyBrain (Game/AI/Enemy Brain) to the enemy prefab, assign the asset and patrol waypoints.",
        schema: || obj(json!({
            "path": {"type":"string","description":"Design/ai/<enemy>.toml"},
            "asset": {"type":"string","description":"Assets/….asset (default Assets/_Project/AI/<tree name>.asset)"}
        }), &["path"]),
    },
    AiTool {
        name: "ai_debug",
        description: "Live behaviour-tree debugger (Play Mode): action list → running enemies {id, name, tree, position}; watch {agent, since} → snapshots since the cursor: running path (root → leaf), the result of every node ticked and the blackboard; stop {agent}. Use it to verify AI behaviour while unity_play_step drives the player.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","watch","stop"]},
            "agent": {"type":"string"},
            "since": {"type":"integer"},
            "max": {"type":"integer","description":"watch: return at most this many newest snapshots (default 20)"}
        }), &["action"]),
    },
    AiTool {
        name: "feel_profile",
        description: "Controller feel tuner: describe movement in designer terms (jump_height m, time_to_apex s, time_to_fall s, jump_cut 0..1 velocity kept on early release, terminal_velocity, coyote_ms, jump_buffer_ms, max_speed, accel_time, decel_time, air_control 0..1, dash_distance, dash_duration) and get the physics: rising/falling gravity, jump velocity, accelerations, 2D gravity scales, air time, jump distance, shortest hop, plus design warnings. Actions: presets (Snappy, Floaty, Heavy, Precise), derive {design|preset}, save {design} → Design/feel/<name>.toml, apply {design|preset|name, path?} → CharacterFeel asset in the Editor (assign it to PlatformerController2D / ThirdPersonController's Feel field).",
        schema: || obj(json!({
            "action": {"type":"string","enum":["presets","derive","save","apply"]},
            "preset": {"type":"string"},
            "name": {"type":"string","description":"saved design name (Design/feel/<name>.toml)"},
            "design": {"type":"object"},
            "path": {"type":"string","description":"apply: Assets/….asset (default Assets/_Project/Settings/Feel/CharacterFeel_<name>.asset)"}
        }), &["action"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["ai_tree_check", "ai_tree_build", "ai_debug", "feel_profile"]),
    (Role::QaTelemetry, &["ai_tree_check", "ai_debug"]),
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
        "ai_tree_check" => tree_check(&ctx, &a),
        "ai_tree_build" => tree_build(&ctx, &a).await,
        "ai_debug" => debug(&ctx, &a).await,
        "feel_profile" => feel(&ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

/// Tree from `path` (inside the worktree, .toml/.json) or an inline `tree`.
fn tree_arg(ctx: &Ctx, a: &Value) -> Result<(TreeDef, String, String)> {
    match (a.get("tree").filter(|v| v.is_object()), s(a, "path")) {
        (Some(v), _) => {
            let text = serde_json::to_string(v)?;
            Ok((ai_tree::parse_value(v.clone())?, "inline".into(), text))
        }
        (None, Some(p)) => {
            let (_, rel) = ctx.read_path(p)?;
            let lower = rel.to_ascii_lowercase();
            if !(lower.ends_with(".toml") || lower.ends_with(".json")) {
                bail!("path must be a .toml or .json tree (Design/ai/<enemy>.toml)");
            }
            let (t, text) = ai_tree::load(&ctx.worktree, &rel)?;
            Ok((t, rel, text))
        }
        (None, None) => bail!("pass path (Design/ai/<enemy>.toml) or an inline tree"),
    }
}

pub fn check(t: &TreeDef, simulate: Option<&Value>) -> Result<Value> {
    let report = validate::validate(t);
    let mut out = json!({
        "name": t.name,
        "ok": report.ok(),
        "errors": report.errors(),
        "warnings": report.warnings(),
        "nodes": report.nodes,
        "findings": report.findings,
        "keysUsed": report.keys_used,
        "outline": outline(t),
    });
    if let Some(script) = simulate {
        let script: sim::Script = serde_json::from_value(script.clone()).context("simulate: {ticks, dt, conditions, actions, values}")?;
        if script.ticks > 500 {
            bail!("simulate.ticks must be ≤ 500");
        }
        out["simulation"] = json!(sim::simulate(t, script)?);
    }
    Ok(out)
}

/// Indented one-line-per-node outline of the tree (from the root).
pub fn outline(t: &TreeDef) -> String {
    fn walk(t: &TreeDef, id: &str, depth: usize, seen: &mut Vec<String>, out: &mut String) {
        if depth > 40 || out.len() > 8000 {
            return;
        }
        let Some(n) = t.node(id) else { return };
        let args = if n.args.is_empty() { String::new() } else { format!(" ({})", validate::args_text(&n.args)) };
        out.push_str(&format!("{}{} [{}]{}\n", "  ".repeat(depth), n.label(), n.id, args));
        if seen.iter().any(|s| s == id) {
            return;
        }
        seen.push(id.to_owned());
        for c in &n.children {
            walk(t, c, depth + 1, seen, out);
        }
    }
    let mut out = String::new();
    walk(t, &t.root, 0, &mut vec![], &mut out);
    out
}

fn tree_check(ctx: &Ctx, a: &Value) -> Result<Value> {
    if a.get("catalog").and_then(Value::as_bool) == Some(true) && a.get("tree").is_none() && s(a, "path").is_none() {
        return Ok(catalog());
    }
    let (t, rel, _) = tree_arg(ctx, a)?;
    let mut out = check(&t, a.get("simulate").filter(|v| v.is_object()))?;
    out["source"] = json!(rel);
    if a.get("catalog").and_then(Value::as_bool) == Some(true) {
        out["catalog"] = catalog();
    }
    Ok(out)
}

fn catalog() -> Value {
    json!({
        "leaves": ai_tree::catalog::LEAVES.iter().map(|l| json!({
            "name": l.name,
            "kind": match l.kind { ai_tree::catalog::LeafKind::Action => "action", ai_tree::catalog::LeafKind::Condition => "condition" },
            "description": l.description,
            "args": l.args.iter().map(|x| json!({"name": x.name, "default": x.default})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "reservedKeys": ai_tree::catalog::RESERVED_KEYS.iter().map(|(n, t, d)| json!({"name": n, "type": t.label(), "description": d})).collect::<Vec<_>>(),
        "templates": ai_tree::TEMPLATES.iter().map(|(id, title, _)| json!({"id": id, "title": title})).collect::<Vec<_>>(),
    })
}

async fn tree_build(ctx: &Ctx, a: &Value) -> Result<Value> {
    let (t, rel, text) = tree_arg(ctx, a)?;
    if let Some(asset) = s(a, "asset") {
        ctx.read_path(asset)?;
    }
    let req = ai_tree::bridge::build_request(&t, &rel, &text, s(a, "asset"))?;
    let mut r = ctx.bridge().call("ai_tree_build", req, &ctx.bridge_opts(60)).await?.into_result()?;
    let written: Vec<String> = r["written"].as_array().map(|w| w.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    if let Some(idea) = ctx.idea.as_deref() {
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &written)?;
    }
    r["warnings"] = json!(validate::validate(&t).findings.iter().filter(|f| f.severity != studio_core::narrative::graph::Severity::Error).map(|f| format!("{}: {}", f.subject, f.message)).collect::<Vec<_>>());
    Ok(r)
}

async fn debug(ctx: &Ctx, a: &Value) -> Result<Value> {
    let action = s(a, "action").unwrap_or("list");
    let mut args = json!({ "action": action });
    for k in ["agent", "since"] {
        if let Some(v) = a.get(k) {
            args[k] = v.clone();
        }
    }
    let mut r = ctx.bridge().call("ai_debug", args, &ctx.bridge_opts(15)).await?.into_result()?;
    if action == "watch" {
        let max = a.get("max").and_then(Value::as_u64).unwrap_or(20).clamp(1, 120) as usize;
        if let Some(list) = r["snapshots"].as_array_mut() {
            let drop = list.len().saturating_sub(max);
            list.drain(..drop);
        }
    }
    Ok(r)
}

fn design_arg(ctx: &Ctx, a: &Value) -> Result<FeelDesign> {
    if let Some(d) = a.get("design").filter(|v| v.is_object()) {
        let mut base = match s(a, "preset") {
            Some(p) => feel_tuner::preset(p).with_context(|| format!("unknown preset `{p}` (Snappy, Floaty, Heavy, Precise)"))?,
            None => FeelDesign::default(),
        };
        for (k, v) in d.as_object().expect("object") {
            if k == "name" {
                base.name = v.as_str().unwrap_or_default().chars().take(60).collect();
                continue;
            }
            let x = v.as_f64().with_context(|| format!("design.{k} must be a number"))?;
            base.set(k, x)?;
        }
        if base.name.trim().is_empty() {
            base.name = "Custom".into();
        }
        return Ok(base);
    }
    if let Some(p) = s(a, "preset") {
        return feel_tuner::preset(p).with_context(|| format!("unknown preset `{p}` (Snappy, Floaty, Heavy, Precise)"));
    }
    if let Some(n) = s(a, "name") {
        return feel_tuner::load(&ctx.worktree, n);
    }
    bail!("pass design {{…}}, preset or name")
}

pub fn describe(d: &FeelDesign) -> Value {
    let arc = feel_tuner::sample_arc(d, 0.02);
    json!({
        "design": d,
        "derived": feel_tuner::derive(d),
        "warnings": feel_tuner::review(d),
        "arc": { "apex": arc.apex, "landing": arc.landing, "points": arc.points.len() },
    })
}

async fn feel(ctx: &Ctx, a: &Value) -> Result<Value> {
    match s(a, "action").unwrap_or("presets") {
        "presets" => Ok(json!({ "presets": feel_tuner::presets().iter().map(describe).collect::<Vec<_>>(), "fields": feel_tuner::FIELDS })),
        "derive" => Ok(describe(&design_arg(ctx, a)?)),
        "save" => {
            let d = design_arg(ctx, a)?;
            ctx.write_path(&feel_tuner::design_path(&d.name))?;
            let rel = feel_tuner::save(&ctx.worktree, &d)?;
            let mut out = describe(&d);
            out["saved"] = json!(rel);
            Ok(out)
        }
        "apply" => {
            let d = design_arg(ctx, a)?;
            if let Some(p) = s(a, "path") {
                ctx.read_path(p)?;
            }
            let req = feel_tuner::apply_request(&d, s(a, "path"));
            let mut r = ctx.bridge().call("feel_profile_apply", req, &ctx.bridge_opts(30)).await?.into_result()?;
            let written: Vec<String> = r["written"].as_array().map(|w| w.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
            if let Some(idea) = ctx.idea.as_deref() {
                studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &written)?;
            }
            r["derived"] = json!(feel_tuner::derive(&d));
            Ok(r)
        }
        other => bail!("unknown action `{other}` (presets, derive, save, apply)"),
    }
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
        assert!(!Role::QaTelemetry.may_call("ai_tree_build"), "QA checks and debugs, it doesn't write assets");
        assert!(list(Role::UnitySystems).len() == 4);
    }

    #[test]
    fn check_reports_and_simulates() {
        let t = ai_tree::parse(&ai_tree::TEMPLATES[0].2.replace("{{NAME}}", "G"), false).unwrap();
        let r = check(&t, Some(&json!({ "ticks": 2, "conditions": { "sees_target": [true] }, "actions": { "chase": ["running"] } }))).unwrap();
        assert_eq!(r["ok"], true);
        assert!(r["outline"].as_str().unwrap().starts_with("selector [root]"));
        let sim = r["simulation"].as_array().unwrap();
        assert_eq!(sim.len(), 2);
        assert_eq!(sim[0]["runningPath"], json!(["root", "fight", "chase"]));
        assert!(check(&t, Some(&json!({ "ticks": 9999 }))).is_err());
    }

    #[test]
    fn describe_feel() {
        let d = feel_tuner::preset("Heavy").unwrap();
        let v = describe(&d);
        assert!(v["derived"]["gravityUp"].as_f64().unwrap() > 0.0);
        assert_eq!(v["design"]["name"], "Heavy");
    }
}
