//! `knowledge_search`: BM25 search over the project knowledge base (decision records,
//! Docs/CONVENTIONS.md, Docs/GDD.md sections, agent memories, recent commits, Tier-2 gate
//! feedback, C# comments) — see `studio_core::knowledge`. Every role may call it.
//!
//! The index lives in the main project (`<project>/.gamedev-studio/knowledge.db`, shared with the
//! app) so agents see decisions made after their worktree was branched. Read-only for agents.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true here.

use crate::Ctx;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use studio_core::knowledge::{self as kb, Kind};
use studio_core::Role;

pub const NAME: &str = "knowledge_search";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "what you want to know (words, identifiers, file names)"},
            "k": {"type": "integer", "minimum": 1, "maximum": 20, "description": "results (default 6)"},
            "kinds": {"type": "array", "items": {"type": "string", "enum": ["decision", "convention", "gdd", "memory", "commit", "gate", "code"]}, "description": "only these kinds (default all)"},
            "full": {"type": "string", "description": "return the full text of one result by id (e.g. ADR-0007) instead of searching"}
        },
        "required": [],
        "additionalProperties": false
    })
}

pub fn list(role: Role) -> Vec<Value> {
    if !role.may_call(NAME) {
        return vec![];
    }
    vec![json!({
        "name": NAME,
        "description": "Search the project's knowledge base before making design or architecture choices: decision records (Docs/decisions, ids like ADR-0007), conventions (CONV:<section>), design doc sections (GDD:<id>), agent memories, recent commits, Tier-2 gate feedback and C# comments. Returns ids to cite, titles, paths and snippets; pass `full: <id>` to read one item completely.",
        "inputSchema": schema(),
    })]
}

pub fn handles(name: &str) -> bool {
    name == NAME
}

pub async fn dispatch(ctx: Arc<Ctx>, _name: &str, a: Value) -> Result<Value> {
    tokio::task::spawn_blocking(move || run(&ctx, &a)).await?
}

fn run(ctx: &Ctx, a: &Value) -> Result<Value> {
    let root = ctx.project.clone();
    if let Some(id) = a.get("full").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        let doc = kb::with_kb(&root, Some(&ctx.db), Duration::from_secs(10), |k| k.get(id.trim()))?;
        let doc = doc.with_context(|| format!("no knowledge item `{id}` — search first"))?;
        return Ok(json!({ "item": doc }));
    }
    let query = a.get("query").and_then(Value::as_str).unwrap_or_default();
    if query.trim().is_empty() {
        anyhow::bail!("`query` is required (or `full: <id>`)");
    }
    let k = a.get("k").and_then(Value::as_u64).unwrap_or(6).clamp(1, 20) as usize;
    let kinds: Option<Vec<Kind>> = a.get("kinds").and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).filter_map(Kind::parse).collect()).filter(|v: &Vec<Kind>| !v.is_empty());
    let hits = kb::with_kb(&root, Some(&ctx.db), Duration::from_secs(10), |k2| k2.search(query, k, kinds.as_deref()))?;
    Ok(json!({ "results": hits, "note": if hits.is_empty() { "no matches — try other words or identifiers" } else { "cite ids in [brackets]; `full: <id>` reads one item" } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_gets_the_tool() {
        for r in studio_core::roles::ALL_ROLES {
            assert_eq!(list(r).len(), 1, "{r}");
        }
        assert_eq!(list(Role::UnitySystems)[0]["inputSchema"]["type"], "object");
        assert!(handles(NAME) && !handles("x"));
    }
}
