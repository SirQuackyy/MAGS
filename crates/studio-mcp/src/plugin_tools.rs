//! Plugin tools (`studio_core::plugins`): command-backed tools from the project's enabled,
//! consented plugins, plus the persona filter on built-in tools.
//!
//! Wiring (main.rs / tools.rs): `tools/list` = [`filter_builtin`] of the built-in list +
//! [`list`]; `tools::call` asks [`intercept`] first. The plugin set is loaded once per
//! server start (one server per agent thread), so a plugin edited mid-thread keeps its old
//! definition until the next thread — and an edit also revokes consent for new threads.

use crate::Ctx;
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::plugins::{self, RunCtx};

/// Plugins active for this project on this machine (enabled in project.toml + consented).
pub fn load(project: &std::path::Path, cfg: &studio_core::config::StudioConfig) -> Vec<plugins::Plugin> {
    let a = plugins::active(project, &cfg.plugin_consent);
    for (name, why) in &a.blocked {
        tracing::warn!(plugin = %name, "plugin inactive: {why}");
    }
    a.plugins
}

/// Plugin tools visible to this agent.
pub fn list(ctx: &Ctx) -> Vec<Value> {
    plugins::visible_tools(&ctx.plugins, ctx.role, ctx.persona.as_deref()).into_iter().map(|(p, t)| plugins::tool_json(p, t)).collect()
}

/// Drop built-in tools a plugin persona does not list.
pub fn filter_builtin(ctx: &Ctx, tools: Vec<Value>) -> Vec<Value> {
    if ctx.persona.is_none() {
        return tools;
    }
    tools.into_iter().filter(|t| t["name"].as_str().is_some_and(|n| plugins::builtin_visible(&ctx.plugins, ctx.persona.as_deref(), n))).collect()
}

fn err(msg: String) -> Value {
    json!({"content": [{"type": "text", "text": msg}], "isError": true})
}

fn ok(v: Value) -> Value {
    let text = serde_json::to_string_pretty(&v).unwrap_or_default();
    let mut r = json!({"content": [{"type": "text", "text": text}], "isError": false});
    if v.is_object() {
        r["structuredContent"] = v;
    }
    r
}

/// `Some(result)` when the call is a plugin tool (or a built-in hidden by the persona).
pub async fn intercept(ctx: &Arc<Ctx>, name: &str, args: &Value) -> Option<Value> {
    if let Some((p, t)) = plugins::visible_tools(&ctx.plugins, ctx.role, ctx.persona.as_deref()).into_iter().find(|(_, t)| t.name == name) {
        let rc = RunCtx { project: ctx.project.clone(), worktree: ctx.worktree.clone(), role: ctx.role, idea: ctx.idea.clone(), persona: ctx.persona.clone() };
        tracing::info!(plugin = %p.name(), tool = %name, "plugin tool call");
        return Some(match plugins::run_tool(p, t, args, &rc).await {
            Ok(v) => ok(v),
            Err(e) => err(format!("{e:#}")),
        });
    }
    if ctx.persona.is_some() && !plugins::builtin_visible(&ctx.plugins, ctx.persona.as_deref(), name) {
        return Some(err(format!("tool `{name}` is not available to the {} plugin role", ctx.persona.as_deref().unwrap_or_default())));
    }
    None
}
