//! Multiplayer + crash tools (batch 3): `netcode_check` (static Netcode for GameObjects checks),
//! `unity_multiplayer_scene` (multiplayer starter scene via the bridge) and `crash_list`
//! (deduplicated crash groups imported on the studio's Crashes tab).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` falls through to [`dispatch`]
//! before reporting an unknown tool. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::Role;

pub struct McpTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[McpTool] = &[
    McpTool {
        name: "netcode_check",
        description: "Static Netcode for GameObjects check over Assets/ (no Unity needed): NetworkVariables outside a NetworkBehaviour or uninitialised, networked state written from plain MonoBehaviours or without IsServer/IsOwner, RPC methods missing the Rpc/ServerRpc/ClientRpc suffix, prefabs with NetworkBehaviours but no NetworkObject, networked prefabs not in any NetworkPrefabsList, and listen addresses on all interfaces (0.0.0.0). Run it before finishing any multiplayer task; fix every error.",
        schema: || obj(json!({"maxFindings": {"type":"integer","description":"default 100"}}), &[]),
    },
    McpTool {
        name: "unity_multiplayer_scene",
        description: "Build the multiplayer starter scene (needs unity_starter_kit_install kit=multiplayer + com.unity.netcode.gameobjects compiled): NetworkManager prefab with Unity Transport on 127.0.0.1:7777, NetworkPlayer prefab (NetworkObject + owner/server authority switch + sample NetworkVariables/RPCs), a NetworkPrefabsList and a Host/Client/Server panel. Saved to Assets/_Project/Scenes/Starter_Multiplayer.unity.",
        schema: || obj(json!({"scenePath": {"type":"string"}, "overwrite": {"type":"boolean"}, "force": {"type":"boolean","description":"discard unsaved changes in open scenes"}, "addToBuild": {"type":"boolean"}}), &[]),
    },
    McpTool {
        name: "crash_list",
        description: "Crash groups imported from player logs / crash folders / macOS crash reports (deduplicated by exception + top in-project frames): title, count, platforms, first/last seen, linked build commit, suggested owner role, backlog item and the stack. Native frames are not symbolicated.",
        schema: || obj(json!({
            "status": {"type":"string","enum":["open","filed","ignored","all"],"description":"default open"},
            "limit": {"type":"integer","description":"default 20"},
            "signature": {"type":"string","description":"one group by signature (includes the full stack)"}
        }), &[]),
    },
];

/// Roles that should get each tool (mirror of `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] =
    &[(Role::UnitySystems, &["netcode_check", "unity_multiplayer_scene", "crash_list"]), (Role::QaTelemetry, &["netcode_check", "crash_list"])];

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

/// `None` when `name` is not one of these tools.
pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Option<Result<Value>> {
    if !TOOLS.iter().any(|t| t.name == name) {
        return None;
    }
    Some(run(ctx, name, a).await)
}

async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "netcode_check" => {
            let root = ctx.worktree.clone();
            let max = a.get("maxFindings").and_then(Value::as_u64).unwrap_or(100).clamp(1, 1000) as usize;
            let mut r = tokio::task::spawn_blocking(move || studio_core::netcode_check::check_project(&root)).await??;
            let total = r.findings.len();
            r.findings.truncate(max);
            let mut v = serde_json::to_value(&r)?;
            v["pass"] = json!(r.errors == 0);
            if total > max {
                v["truncated"] = json!(total - max);
            }
            Ok(v)
        }
        "unity_multiplayer_scene" => {
            let mut args = a.clone();
            if let Some(p) = a.get("scenePath").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let (_, rel) = ctx.read_path(p)?;
                if !rel.starts_with("Assets/_Project/") || !rel.ends_with(".unity") {
                    anyhow::bail!("scenePath must be Assets/_Project/…/<Name>.unity");
                }
                args["scenePath"] = json!(rel);
            }
            ctx.bridge().call("multiplayer_scene", args, &ctx.bridge_opts(240)).await?.into_result()
        }
        "crash_list" => {
            let db = ctx.db.clone();
            if let Some(sig) = a.get("signature").and_then(Value::as_str) {
                let g = studio_core::crashes::group(&db, sig)?.with_context(|| format!("no crash group `{sig}`"))?;
                return Ok(json!({ "group": g, "note": studio_core::crashes::SYMBOLICATION_NOTE }));
            }
            let status = a.get("status").and_then(Value::as_str).unwrap_or("open");
            let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 200) as usize;
            let all = studio_core::crashes::groups(&db, (status != "all").then_some(status))?;
            let total = all.len();
            let groups: Vec<Value> = all
                .into_iter()
                .take(limit)
                .map(|g| {
                    let top: Vec<&str> = g.stack.lines().take(5).collect();
                    json!({
                        "signature": g.signature, "kind": g.kind, "title": g.title, "count": g.count, "hits": g.hits,
                        "platforms": g.platforms, "firstMs": g.first_ms, "lastMs": g.last_ms, "engine": g.engine,
                        "buildCommit": g.build_commit, "buildMatch": g.build_match, "suggestedRole": g.suggested_role,
                        "backlogId": g.backlog_id, "status": g.status, "message": g.message, "topFrames": top,
                    })
                })
                .collect();
            Ok(json!({ "total": total, "groups": groups, "note": studio_core::crashes::SYMBOLICATION_NOTE }))
        }
        other => anyhow::bail!("unknown tool `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_for_the_right_roles() {
        let names = |r: Role| list(r).into_iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(names(Role::UnitySystems), vec!["netcode_check", "unity_multiplayer_scene", "crash_list"]);
        assert_eq!(names(Role::QaTelemetry), vec!["netcode_check", "crash_list"]);
        assert!(names(Role::Modeling3d).is_empty());
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
        }
    }
}
