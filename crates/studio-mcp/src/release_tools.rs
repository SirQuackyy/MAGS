//! Release manager + agent review tools.
//!
//! * `release_status` (every role): the go/no-go checklist of the user's project — tests,
//!   compile, golden images, soak, performance budget, build size, licenses, accessibility,
//!   crash reports, save compatibility, localization, store settings, code health, architecture,
//!   coverage — from recorded results; `refresh` re-runs the offline checks. Read-only.
//! * `release_prepare` (orchestrator): the release plan — version, tag, branch, notes, targets,
//!   blocking items — without creating anything. Tagging, building and publishing are the
//!   user's actions in the Release / Ship tabs.
//! * `agent_stats` (orchestrator, ideation): per-role success rates, gate failures, rejection
//!   patterns, A/B outcomes and routing advice. Proposals to change AGENT.md files are made and
//!   accepted in the studio's Agent review tab, never by agents.
//!
//! Also records `unity_run_tests` / `unity_compile` results ([`record_tests`], [`record_compile`])
//! so the checklist knows the last run.

use crate::Ctx;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::agent_review as ar;
use studio_core::release::{self, checks, ReleaseSettings};
use studio_core::Role;

pub struct ReleaseTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

pub const TOOLS: &[ReleaseTool] = &[
    ReleaseTool {
        name: "release_status",
        description: "Go/no-go checklist for shipping the user's project: tests, C# compile, golden images, soak tests, performance budget, build size, licenses, accessibility, crash reports, save-data compatibility, localization completeness, store settings, code health, architecture rules and test coverage — each pass / warn / fail / not configured with how old the answer is, plus the overall verdict. Read-only. `refresh: true` re-runs the offline checks first (license, accessibility, save-compat, code-health, architecture, coverage; seconds). Use it before calling work \"release-ready\" and to find what still blocks a release.",
        schema: || {
            json!({"type":"object","properties":{
                "refresh":{"type":"boolean","description":"re-run the offline checks before answering (default false)"},
                "only":{"type":"array","items":{"type":"string"},"description":"only these check ids"}
            },"required":[],"additionalProperties":false})
        },
    },
    ReleaseTool {
        name: "release_prepare",
        description: "Plan a release without doing anything: the version (default: the suggested next version), tag v<version>, branch release/<version>, the commit it would point at, the build targets, the draft release notes (features merged since the last release tag) and every failing / warning checklist item. Creating the tag, building and publishing are the user's actions in the Release tab — report the plan and what blocks it.",
        schema: || {
            json!({"type":"object","properties":{
                "version":{"type":"string","description":"semantic version, e.g. 1.3.0"},
                "targets":{"type":"array","items":{"type":"string"},"description":"build targets (windows64, macos, linux64, android, ios, webgl)"}
            },"required":[],"additionalProperties":false})
        },
    },
    ReleaseTool {
        name: "agent_stats",
        description: "How the studio's agents perform: per role task success rate, retries, merge-gate failures by gate (compile, tests, code health, architecture, coverage, golden, write scope, save data…), Tier-1 blueprint rejections and Tier-2 asset rejections, tokens and minutes per task, A/B model outcomes, the common failure patterns in review feedback, and routing advice (cheaper / stronger model settings). Read-only — use it to plan around a role's known weak spots (e.g. add an explicit budget check to a 3D task) and to explain why a pipeline keeps failing.",
        schema: || {
            json!({"type":"object","properties":{
                "role":{"type":"string","description":"only this role (dir name, e.g. 3d-modeling)"},
                "sinceDays":{"type":"integer","minimum":1,"maximum":365,"description":"only activity of the last N days (default: all)"}
            },"required":[],"additionalProperties":false})
        },
    },
];

/// Intended roles (must match `Role::tools()` / COMMON_TOOLS in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[(Role::Orchestrator, &["release_status", "release_prepare", "agent_stats"]), (Role::IdeationGeneralist, &["release_status", "agent_stats"]), (Role::QaTelemetry, &["release_status"])];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS.iter().filter(|t| role.may_call(t.name)).map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()})).collect()
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "release_status" => status(ctx, a).await,
        "release_prepare" => prepare(ctx, a).await,
        "agent_stats" => stats(ctx, a).await,
        other => bail!("unknown release tool `{other}`"),
    }
}

fn strs(a: &Value, k: &str) -> Vec<String> {
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

async fn status(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let refresh = a.get("refresh").and_then(Value::as_bool).unwrap_or(false);
    let only = strs(&a, "only");
    let (root, db) = (ctx.project.clone(), ctx.db.clone());
    let list = tokio::task::spawn_blocking(move || {
        let mut errors = vec![];
        if refresh {
            for id in checks::OFFLINE_CHECKS {
                if only.is_empty() || only.iter().any(|o| o == id) {
                    if let Err(e) = checks::run_offline(&root, &db, id) {
                        errors.push(format!("{id}: {e:#}"));
                    }
                }
            }
        }
        let version = release::read_player_version(&root).bundle_version;
        let mut c = release::evaluate(&checks::gather(&root, &db, version), &ReleaseSettings::load(&root));
        if !only.is_empty() {
            c.items.retain(|i| only.contains(&i.id));
        }
        (c, errors)
    })
    .await?;
    let (c, errors) = list;
    let mut v = c.to_json(studio_core::db::now_ms());
    v["refreshErrors"] = json!(errors);
    v["next"] = json!("Fix `fail` items in your area before calling the work release-ready; items marked refresh:\"unity\" need the user's Editor (tests, compile, localization) — ask QA or the user to run them. Tagging and publishing are the user's actions.");
    Ok(v)
}

async fn prepare(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (root, db) = (ctx.project.clone(), ctx.db.clone());
    let version = a.get("version").and_then(Value::as_str).map(str::to_owned);
    let targets = strs(&a, "targets");
    tokio::task::spawn_blocking(move || {
        let version = version.unwrap_or_else(|| release::suggested_version(&root));
        let settings = ReleaseSettings::load(&root);
        let targets = if targets.is_empty() { settings.targets.clone() } else { targets };
        let checklist = release::evaluate(&checks::gather(&root, &db, Some(version.clone())), &settings);
        let notes = release::draft_notes(&root, &db, &version, &studio_core::knowledge::today());
        let plan = release::plan(&root, &version, targets, notes, &checklist);
        Ok(json!({
            "plan": plan,
            "steps": plan.steps(),
            "verdict": checklist.verdict,
            "next": "This is a plan only: the user creates the tag, builds and publishes from the Release tab. Report blocking items with who should fix them.",
        }))
    })
    .await?
}

async fn stats(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let role_filter = a.get("role").and_then(Value::as_str).map(|r| r.parse::<Role>()).transpose().map_err(|_| anyhow::anyhow!("unknown role"))?;
    let since_days = a.get("sinceDays").and_then(Value::as_u64);
    let data = ar::load(&ctx.db)?;
    let now = studio_core::db::now_ms();
    let since = since_days.map(|d| now - d as i64 * 86_400_000).unwrap_or(0);
    let routes: std::collections::BTreeMap<Role, studio_core::models::ModelChoice> =
        studio_core::roles::ALL_ROLES.iter().map(|r| (*r, studio_core::models::choice_for(&ctx.cfg, &ctx.project, &ctx.db, *r, None))).collect();
    let mut stats = ar::aggregate(&data, now, since);
    for s in &mut stats {
        if let Some(c) = s.role.and_then(|r| routes.get(&r)) {
            s.route = if c.is_empty() { "default model".into() } else { c.label() };
        }
    }
    let advice = ar::routing_advice(&stats, &routes);
    let mut texts = ar::failure_texts(&data);
    if let Some(r) = role_filter {
        stats.retain(|s| s.role == Some(r));
        texts.retain(|(t, _)| *t == Some(r));
    }
    let clusters = ar::cluster(&texts, 10);
    let mut v = ar::stats_json(&stats, &clusters, &advice, &ar::ab_scores(&data));
    v["next"] = json!("Read-only. Plan around weak spots (e.g. add an explicit check to a task for a role that keeps failing a gate). Instruction changes and model routing are the user's decisions in the Agent review tab.");
    Ok(v)
}

/// Record a `unity_run_tests` result for the release checklist (project runs only).
pub fn record_tests(ctx: &Ctx, a: &Value, r: &Value) {
    if ctx.worktree == ctx.project {
        let mode = a.get("mode").and_then(Value::as_str).unwrap_or("tests");
        checks::record_tests(&ctx.db, ctx.idea.as_deref(), Some(ctx.role), mode, r);
    }
}

/// Record a `unity_compile` result for the release checklist (project runs only).
pub fn record_compile(ctx: &Ctx, r: &Value) {
    if ctx.worktree == ctx.project {
        checks::record_compile(&ctx.db, ctx.idea.as_deref(), Some(ctx.role), r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_schemas() {
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object", "{}", t.name);
        }
        for (role, tools) in ROLE_TOOLS {
            for n in *tools {
                assert!(role.may_call(n), "{role} should be allowed {n}");
            }
        }
        // every role sees release_status (common), only the orchestrator plans releases
        for r in studio_core::roles::ALL_ROLES {
            assert!(r.may_call("release_status"), "{r}");
        }
        assert!(!Role::UnitySystems.may_call("release_prepare") && !Role::UnitySystems.may_call("agent_stats"));
        assert!(handles("agent_stats") && !handles("license_audit"));
        assert_eq!(list(Role::Orchestrator).len(), 3);
        assert_eq!(list(Role::AudioSound).len(), 1);
    }
}
