//! Architecture guardrails + test coverage tools: `architecture_check`, `architecture_rules`
//! (get / suggest / presets — read-only: agents never change the rules), `coverage_map`,
//! `coverage_gaps` and `tests_generate` (queues a QA test-writing task in the backlog).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::code_health::guardrails::{self, check, ArchitectureConfig};
use studio_core::coverage::{self, tasks};
use studio_core::Role;

pub struct GuardTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[GuardTool] = &[
    GuardTool {
        name: "architecture_check",
        description: "Check this worktree against the project's architecture rules (.gamedev-agent/architecture.toml, read from the user's project — you cannot change them): layer dependencies (which layer may use which; some only through event types), assembly-definition references, forbidden APIs per layer, APIs that must not ship in release builds, singletons, UnityEditor in runtime code, namespace ↔ folder naming and size limits. Each violation says whether it blocks the merge gate, with a fix hint. Run it on the files you changed before finishing; the merge gate blocks *new* `block` violations.",
        schema: || obj(json!({
            "paths": {"type":"array","items":{"type":"string"},"description":"only report violations under these project-relative prefixes (e.g. the folders you changed)"},
            "rules": {"type":"array","items":{"type":"string"},"description":"only these rule ids"},
            "maxViolations": {"type":"integer","minimum":1,"maximum":500}
        }), &[]),
    },
    GuardTool {
        name: "architecture_rules",
        description: "Read the project's architecture rules. action=get: the layers (folders, what each may use, events-only links, forbidden APIs, singleton/runtime flags), naming, limits and every rule's action; action=suggest: rules inferred from the current code (layers from assemblies/folders, the dominant direction of each dependency, cycles broken at the weakest edge) — a proposal for the user, never saved by this tool; action=presets: the built-in presets. Use it when planning where new code goes.",
        schema: || obj(json!({"action": {"type":"string","enum":["get","suggest","presets"]}}), &[]),
    },
    GuardTool {
        name: "coverage_map",
        description: "Test coverage map of this worktree. Static reference coverage (a test class references the type / names the public method — always available, not proof the code executes) per type, folder and assembly; plus measured line coverage from Unity's Code Coverage package when the user has run it. Also the tests found (EditMode/PlayMode) and the test assemblies.",
        schema: || obj(json!({
            "paths": {"type":"array","items":{"type":"string"},"description":"only types under these prefixes"},
            "maxTypes": {"type":"integer","minimum":1,"maximum":500},
            "depth": {"type":"integer","minimum":0,"maximum":12,"description":"folder tree depth to return (default 4)"}
        }), &[]),
    },
    GuardTool {
        name: "coverage_gaps",
        description: "Untested public API ranked by risk (complexity × recent git churn × how untested): types no test references, then untested public methods of tested types, each with the reason. Use it to pick what to test, or to check that your new tests now reference the types.",
        schema: || obj(json!({
            "paths": {"type":"array","items":{"type":"string"}},
            "top": {"type":"integer","minimum":1,"maximum":200,"description":"default 25"}
        }), &[]),
    },
    GuardTool {
        name: "tests_generate",
        description: "Queue a separate QA test-writing task for up to 12 public types (from coverage_gaps) in the backlog. The studio turns it into a QA quick task with the project's test conventions when the autopilot or the user runs the backlog item; the result is reviewed like any quick edit. Use it for gaps outside your current task — write tests for your own task's code yourself.",
        schema: || obj(json!({
            "types": {"type":"array","items":{"type":"string"},"minItems":1,"maxItems":12},
            "note": {"type":"string","description":"what to focus on (edge cases, a bug you suspect)"},
            "priority": {"type":"integer","minimum":1,"maximum":9,"description":"backlog priority (1 = first; default 4)"}
        }), &["types"]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["architecture_check", "architecture_rules", "coverage_map", "coverage_gaps", "tests_generate"]),
    (Role::QaTelemetry, &["architecture_check", "architecture_rules", "coverage_map", "coverage_gaps", "tests_generate"]),
    (Role::Orchestrator, &["architecture_check", "architecture_rules", "coverage_map", "coverage_gaps", "tests_generate"]),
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

fn strs(a: &Value, k: &str) -> Vec<String> {
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(|s| s.trim_start_matches("./").replace('\\', "/"))).collect()).unwrap_or_default()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "architecture_check" => architecture_check(ctx, a).await,
        "architecture_rules" => architecture_rules(ctx, a).await,
        "coverage_map" => coverage_map(ctx, a).await,
        "coverage_gaps" => coverage_gaps(ctx, a).await,
        "tests_generate" => tests_generate(ctx, a).await,
        other => bail!("unknown guardrail tool `{other}`"),
    }
}

fn no_rules() -> Value {
    json!({"rules": null, "message": "This project has no architecture rules yet (.gamedev-agent/architecture.toml). The user sets them up in the studio's Architecture tab; architecture_rules {action:\"suggest\"} shows what the current code implies."})
}

async fn architecture_check(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let paths = strs(&a, "paths");
    for p in &paths {
        ctx.read_path(p)?;
    }
    let Some(cfg) = ArchitectureConfig::load(&ctx.project)? else { return Ok(no_rules()) };
    let opts = check::CheckOptions { paths, rules: strs(&a, "rules") };
    let max = a.get("maxViolations").and_then(Value::as_u64).unwrap_or(100).clamp(1, 500) as usize;
    let root = ctx.worktree.clone();
    let report = blocking(move || check::analyze(&root, &cfg, &opts)).await?;
    let mut v = report.to_json(max);
    v["next"] = json!(if report.count(guardrails::Action::Block) > 0 {
        "Fix the `block` violations in code you touched (the merge gate rejects new ones); `warn` ones are advisory. Hints say how."
    } else {
        "No blocking violations."
    });
    Ok(v)
}

async fn architecture_rules(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    match a.get("action").and_then(Value::as_str).unwrap_or("get") {
        "get" => {
            let Some(cfg) = ArchitectureConfig::load(&ctx.project)? else { return Ok(no_rules()) };
            let actions: Vec<Value> = guardrails::RULES.iter().map(|(id, _, desc, _)| json!({"rule": id, "action": cfg.action(id).label(), "description": desc})).collect();
            Ok(json!({"summary": guardrails::summary(&cfg), "rules": cfg, "actions": actions}))
        }
        "suggest" => {
            let root = ctx.worktree.clone();
            let s = blocking(move || guardrails::suggest::suggest(&root)).await?;
            Ok(json!({"suggestion": s.config, "toml": s.config.to_toml()?, "notes": s.notes, "observed": s.observed, "saved": false, "message": "A proposal only — the user reviews and saves rules in the Architecture tab."}))
        }
        "presets" => Ok(json!(guardrails::PRESETS.iter().map(|(id, title, desc)| json!({"id": id, "title": title, "description": desc})).collect::<Vec<_>>())),
        other => bail!("action must be get, suggest or presets (got `{other}`)"),
    }
}

fn filter_types(report: &mut coverage::CoverageReport, paths: &[String]) {
    if !paths.is_empty() {
        report.types.retain(|t| paths.iter().any(|p| t.file.starts_with(p.as_str())));
    }
}

async fn coverage_map(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let paths = strs(&a, "paths");
    for p in &paths {
        ctx.read_path(p)?;
    }
    let max = a.get("maxTypes").and_then(Value::as_u64).unwrap_or(60).clamp(1, 500) as usize;
    let depth = a.get("depth").and_then(Value::as_u64).unwrap_or(4).min(12) as usize;
    let root = ctx.worktree.clone();
    let mut r = blocking(move || coverage::analyze(&root)).await?;
    filter_types(&mut r, &paths);
    Ok(r.to_json(max, depth))
}

async fn coverage_gaps(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let paths = strs(&a, "paths");
    for p in &paths {
        ctx.read_path(p)?;
    }
    let top = a.get("top").and_then(Value::as_u64).unwrap_or(25).clamp(1, 200) as usize;
    let root = ctx.worktree.clone();
    let mut r = blocking(move || coverage::analyze(&root)).await?;
    filter_types(&mut r, &paths);
    Ok(json!({"gaps": r.gaps(top), "churnDays": r.churn_days, "next": "Write tests for the top entries in your task, or queue a QA task with tests_generate {types:[…]}."}))
}

async fn tests_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let types = strs(&a, "types");
    let note = a.get("note").and_then(Value::as_str).unwrap_or("").to_owned();
    let priority = a.get("priority").and_then(Value::as_i64).unwrap_or(4).clamp(1, 9);
    if types.is_empty() || types.len() > tasks::MAX_TYPES {
        bail!("pass 1–{} type names", tasks::MAX_TYPES);
    }
    let root = ctx.worktree.clone();
    let check_types = types.clone();
    let r = blocking(move || coverage::analyze(&root)).await?;
    // validates the names (and the 12-type cap) the same way the studio will
    tasks::tests_blueprint(&r, &check_types, &note)?;
    let prompt = tasks::backlog_prompt(&types, &note);
    let id = ctx.db.backlog_add(&prompt, &["tests".to_string(), format!("from:{}", ctx.role.dir())], &[], priority)?;
    Ok(json!({"queued": true, "backlogId": id, "types": types, "message": "Queued in the backlog; the studio starts it as a QA quick task when the autopilot or the user runs it."}))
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
                assert!(seen.contains(t), "{t}");
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        assert!(!Role::AudioSound.may_call("architecture_check"));
        assert!(list(Role::QaTelemetry).iter().any(|t| t["name"] == "tests_generate"));
    }
}
