//! Workspace tools: the developer's other projects (read-only, orchestrator), the machine-level
//! shared asset library (asset roles: search + stage into your worktree for review) and shared
//! kits (Unity Systems: list + install into the worktree). Promoting assets into the shared
//! library and exporting kits/plugins stay human actions (they write outside the project and
//! affect every project on this machine).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; calls for which [`handles`] is true go to
//! [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::blueprint::AssetKind;
use studio_core::workspace;
use studio_core::Role;

pub struct WsTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[WsTool] = &[
    WsTool {
        name: "workspace_projects",
        description: "The developer's other game projects in this studio workspace (read-only): name, path, Unity version, whether the studio bundle is installed, Editor online, blueprints waiting for approval, assets waiting for review, today's tokens, last activity. Use it to spot reusable work (e.g. a system already built in another project → suggest exporting it as a shared kit) — never edit other projects.",
        schema: || obj(json!({}), &[]),
    },
    WsTool {
        name: "shared_library_search",
        description: "Search the machine's shared asset library: models, sprites, UI, audio, animations and VFX the developer already approved in another project, each with its licence and origin. Prefer reusing these over generating or downloading new assets. Import one with shared_library_import.",
        schema: || obj(json!({
            "query": {"type":"string","description":"words matched against name, tags, kind and source project (empty = newest)"},
            "kind": {"type":"string","enum":["model","animation","sprite","ui","audio","vfx"]},
            "limit": {"type":"integer","minimum":1,"maximum":100}
        }), &[]),
    },
    WsTool {
        name: "shared_library_import",
        description: "Stage a shared library asset into YOUR staging folder (_Staging/<idea>/<kind>/<name>/, with its provenance sidecar and licence) so it goes through the normal Tier-2 review: run your usual checks for its kind, then submit_for_review the main file. The library copy is checksum-verified.",
        schema: || obj(json!({"id": {"type":"string"}}), &["id"]),
    },
    WsTool {
        name: "shared_kits_list",
        description: "Shared script/UI kits the developer exported from other projects (id, title, files, source project). Install one with shared_kit_install instead of rewriting a system that already exists.",
        schema: || obj(json!({}), &[]),
    },
    WsTool {
        name: "shared_kit_install",
        description: "Install a shared kit into your worktree under Assets/_Project/Scripts/Shared/<id>/ (never overwrites files that differ). Compile afterwards (unity_compile) and adapt namespaces/references if needed.",
        schema: || obj(json!({"id": {"type":"string"}}), &["id"]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::Orchestrator, &["workspace_projects", "shared_library_search", "shared_kits_list"]),
    (Role::Modeling3d, &["shared_library_search", "shared_library_import"]),
    (Role::AnimationRigging, &["shared_library_search", "shared_library_import"]),
    (Role::UiDesign2d, &["shared_library_search", "shared_library_import"]),
    (Role::AudioSound, &["shared_library_search", "shared_library_import"]),
    (Role::UnitySystems, &["shared_kits_list", "shared_kit_install", "shared_library_search"]),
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
        "workspace_projects" => projects(&ctx),
        "shared_library_search" => library_search(&ctx, &a),
        "shared_library_import" => library_import(&ctx, &a),
        "shared_kits_list" => kits_list(),
        "shared_kit_install" => kit_install(&ctx, &a),
        other => bail!("unknown workspace tool `{other}`"),
    }
}

fn projects(ctx: &Ctx) -> Result<Value> {
    let day = workspace::today_start_ms();
    let v: Vec<Value> = ctx
        .cfg
        .projects
        .iter()
        .map(|p| {
            let st = workspace::project_status(p, None, day, ctx.cfg.budget.count_cached_input);
            let this = studio_core::guard::dunce_canonical(&p.path) == ctx.project;
            json!({"name": st.name, "path": st.root, "thisProject": this, "exists": st.exists, "initialized": st.initialized, "unityVersion": st.unity_version,
                   "editorOnline": st.bridge_online, "blueprintsToApprove": st.open_gates, "assetsToReview": st.pending_reviews, "todayTokens": st.today_tokens, "lastActivityMs": st.last_activity_ms})
        })
        .collect();
    Ok(json!({"projects": v, "sharedAssets": lib(ctx).map(|d| workspace::list_shared(&d).len()).unwrap_or(0), "sharedKits": workspace::shared_kits_dir().map(|d| workspace::list_kits(&d).len()).unwrap_or(0)}))
}

fn lib(ctx: &Ctx) -> Option<std::path::PathBuf> {
    workspace::shared_library_dir(&ctx.cfg.workspace)
}

fn kind_of(s: &str) -> Option<AssetKind> {
    serde_json::from_value(json!(s)).ok()
}

fn asset_json(a: &workspace::SharedAsset) -> Value {
    json!({"id": a.id, "name": a.name, "kind": a.kind, "files": a.files, "tags": a.tags, "license": a.provenance.license, "origin": a.provenance.origin,
           "credit": a.provenance.credit, "sourceProject": a.provenance.source_project, "sourcePath": a.provenance.source_path})
}

fn library_search(ctx: &Ctx, a: &Value) -> Result<Value> {
    let Some(dir) = lib(ctx) else { return Ok(json!({"results": [], "note": "no shared library on this machine"})) };
    let kind = a.get("kind").and_then(Value::as_str).map(|k| kind_of(k).with_context(|| format!("unknown kind `{k}`"))).transpose()?;
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 100) as usize;
    let hits = workspace::search_shared(&dir, a.get("query").and_then(Value::as_str).unwrap_or(""), kind);
    Ok(json!({"results": hits.iter().take(limit).map(asset_json).collect::<Vec<_>>(), "total": hits.len()}))
}

fn library_import(ctx: &Ctx, a: &Value) -> Result<Value> {
    let dir = lib(ctx).context("no shared library on this machine")?;
    let id = a.get("id").and_then(Value::as_str).context("id is required")?;
    let asset = workspace::find_shared(&dir, id)?;
    let sub = ctx.staging_sub().with_context(|| format!("the {} role has no staging folder", ctx.role))?;
    if sub != asset.kind.staging_dir() && !(ctx.role == Role::UiDesign2d && matches!(asset.kind, AssetKind::Ui | AssetKind::Sprite)) {
        bail!("`{}` is a {} asset — the {} agent imports those", asset.name, asset.kind.staging_dir(), asset.kind.owner().display_name());
    }
    let (_, rel) = ctx.staging_dir("")?;
    // stage under the asset's own kind folder so the review moves it to the right Assets/ folder
    let rel = rel.rsplit_once('/').map(|(p, _)| format!("{p}/{}", asset.kind.staging_dir())).unwrap_or(rel);
    let staged = workspace::stage_shared(&dir, &asset, &ctx.worktree, &rel)?;
    Ok(json!({"staged": staged, "main": staged.first(), "license": asset.provenance.license,
              "next": format!("run your checks for this {} and submit_for_review {{path:\"{}\"}}", asset.kind.staging_dir(), staged.first().cloned().unwrap_or_default())}))
}

fn kits_list() -> Result<Value> {
    let kits = workspace::shared_kits_dir().map(|d| workspace::list_kits(&d)).unwrap_or_default();
    Ok(json!({"kits": kits}))
}

fn kit_install(ctx: &Ctx, a: &Value) -> Result<Value> {
    let id = a.get("id").and_then(Value::as_str).context("id is required")?;
    let kits = workspace::shared_kits_dir().context("no shared kits on this machine")?;
    // the path guard: the kit lands under Assets/_Project/Scripts/Shared/ (Unity Systems may write there)
    ctx.write_path(&format!("{}/{id}/.probe", workspace::KIT_INSTALL_DIR))?;
    let r = workspace::install_kit(&kits, id, &ctx.worktree)?;
    Ok(json!({"written": r.written, "unchanged": r.unchanged, "keptBecauseEdited": r.kept, "next": "unity_compile, then adapt namespaces / references"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_schemas() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role:?} should be allowed to call {t}");
            }
        }
        assert!(!Role::QaTelemetry.may_call("shared_library_import"));
        assert!(!Role::Orchestrator.may_call("shared_kit_install"), "orchestrator never writes");
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
        }
        assert_eq!(kind_of("model"), Some(AssetKind::Model));
        assert_eq!(kind_of("texture"), None);
    }
}
