//! Code health + build size tools: `code_health` (Unity C# lints, architecture map, unused
//! assets), `build_size_report` (size by category / asset with deltas, Addressables, optional
//! import-settings audit) and `import_fix` (apply recommended import settings; undo journal).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::code_health::{self, Options};
use studio_core::size_audit::{self, build_report, ImportData, ImportFix, JournalEntry, Platform};
use studio_core::Role;

pub struct HealthTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[HealthTool] = &[
    HealthTool {
        name: "code_health",
        description: "Static code health for this worktree: Unity perf lints in C# (GetComponent/Find/Camera.main in Update/FixedUpdate/LateUpdate and helpers only they call, per-frame allocations: new collections/arrays, string concat/format, LINQ, capturing lambdas, foreach over interfaces; SendMessage, empty callbacks, tag ==, public fields), architecture (asmdef graph + cycles, namespace cycles, god classes) and optionally unused scripts/assets from the GUID reference graph. Run it on the files you changed before finishing; the merge gate reports findings your branch introduces.",
        schema: || obj(json!({
            "paths": {"type":"array","items":{"type":"string"},"description":"only report findings under these project-relative prefixes"},
            "rules": {"type":"array","items":{"type":"string"},"description":"only these rule ids (see the rule list in the result)"},
            "sections": {"type":"array","items":{"type":"string","enum":["lints","architecture","unused"]},"description":"default lints + architecture (unused scans every asset: slower)"},
            "maxFindings": {"type":"integer","minimum":1,"maximum":1000}
        }), &[]),
    },
    HealthTool {
        name: "build_size_report",
        description: "Player build size breakdown: total, size by category (textures, meshes, audio, shaders…) and the largest assets of the latest build (bridge report from build_player, else Unity's Editor.log Build Report), the delta vs the previous build of the same target, the Addressables group/bundle breakdown, and — with importAudit — per-platform import-setting findings (oversized/uncompressed textures, wrong format for the platform, UI mipmaps, sRGB data maps, Read/Write, long clips decompressed on load, PCM, stereo SFX, meshes without LODs) with estimated savings and the exact fix import_fix applies.",
        schema: || obj(json!({
            "target": {"type":"string","description":"windows64 | macos | linux64 | android | ios | webgl (default: latest of any target)"},
            "platform": {"type":"string","description":"import-audit platform (default: from target, else standalone)"},
            "top": {"type":"integer","minimum":1,"maximum":200,"description":"largest assets / deltas to list (default 25)"},
            "importAudit": {"type":"boolean","description":"also audit import settings via the Unity bridge (Editor must be reachable)"},
            "paths": {"type":"array","items":{"type":"string"},"description":"limit the import audit to these assets/folders under Assets/"}
        }), &[]),
    },
    HealthTool {
        name: "import_fix",
        description: "Apply recommended import settings (from build_size_report importAudit) through the Unity bridge — max size / format (ASTC on mobile) / compression / mipmaps / sRGB / Read-Write for textures, load type / Vorbis / sample rate / force mono for audio, Read-Write / mesh compression for models. Platform-specific values go into that platform's override. Pass explicit `fixes`, or `paths` (+ optional `rules`) to apply the audit's recommendations. Previous values are journaled so the user can undo from the Size panel. Only assets under Assets/.",
        schema: || obj(json!({
            "platform": {"type":"string","description":"standalone | android | ios | webgl"},
            "fixes": {"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"kind":{"type":"string","enum":["texture","audio","model"]},"settings":{"type":"object"}},"required":["path","kind","settings"]}},
            "paths": {"type":"array","items":{"type":"string"}},
            "rules": {"type":"array","items":{"type":"string"}},
            "dryRun": {"type":"boolean"}
        }), &["platform"]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["code_health", "build_size_report", "import_fix"]),
    (Role::QaTelemetry, &["code_health", "build_size_report"]),
    (Role::Modeling3d, &["build_size_report", "import_fix"]),
    (Role::AnimationRigging, &["build_size_report", "import_fix"]),
    (Role::UiDesign2d, &["build_size_report", "import_fix"]),
    (Role::AudioSound, &["build_size_report", "import_fix"]),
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
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "code_health" => code_health_tool(ctx, a).await,
        "build_size_report" => build_size_report(ctx, a).await,
        "import_fix" => import_fix(ctx, a).await,
        other => bail!("unknown code-health tool `{other}`"),
    }
}

/// `sections` → analysis options (default lints + architecture).
pub fn options_from(a: &Value) -> Options {
    let sections = strs(a, "sections");
    let has = |s: &str| sections.iter().any(|x| x == s);
    let (lints, architecture, unused) = if sections.is_empty() { (true, true, false) } else { (has("lints"), has("architecture"), has("unused")) };
    Options { paths: strs(a, "paths").into_iter().map(|p| p.trim_start_matches("./").replace('\\', "/")).collect(), rules: strs(a, "rules"), lints, architecture, unused }
}

async fn code_health_tool(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let opts = options_from(&a);
    for p in &opts.paths {
        ctx.read_path(p)?; // inside the worktree
    }
    let max = a.get("maxFindings").and_then(Value::as_u64).unwrap_or(200).clamp(1, 1000) as usize;
    let root = ctx.worktree.clone();
    let report = blocking(move || code_health::analyze(&root, &opts)).await?;
    let mut v = report.to_json(max);
    v["rules"] = json!(code_health::RULES.iter().map(|(id, cat, sev, d)| json!({"id": id, "category": cat, "severity": sev.label(), "description": d})).collect::<Vec<_>>());
    v["next"] = json!("Fix High findings in code you touched; Medium ones in per-frame paths too. Unused lists are candidates only — code may load assets by name.");
    Ok(v)
}

fn platform_for(a: &Value) -> Platform {
    a.get("platform").and_then(Value::as_str).and_then(Platform::parse).or_else(|| a.get("target").and_then(Value::as_str).and_then(Platform::parse)).unwrap_or(Platform::Standalone)
}

/// Asset paths/folders for the bridge (must be under Assets/ in this worktree).
fn audit_paths(ctx: &Ctx, a: &Value) -> Result<(Vec<String>, Vec<String>)> {
    let mut files = vec![];
    let mut folders = vec![];
    for p in strs(a, "paths") {
        let (abs, rel) = ctx.read_path(&p)?;
        if !rel.starts_with("Assets/") && rel != "Assets" {
            bail!("`{rel}` must be under Assets/");
        }
        if abs.is_dir() {
            folders.push(rel);
        } else {
            files.push(rel);
        }
    }
    Ok((files, folders))
}

async fn run_import_audit(ctx: &Ctx, platform: Platform, files: &[String], folders: &[String]) -> Result<ImportData> {
    let mut args = json!({"platform": platform.unity_name(), "limit": 5000});
    if !files.is_empty() {
        args["paths"] = json!(files);
    }
    if !folders.is_empty() {
        args["folders"] = json!(folders);
    }
    let v = ctx.bridge().call("import_audit", args, &ctx.bridge_opts(600)).await?.into_result()?;
    serde_json::from_value(v).context("import_audit result")
}

async fn build_size_report(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let top = a.get("top").and_then(Value::as_u64).unwrap_or(25).clamp(1, 200) as usize;
    let target = a.get("target").and_then(Value::as_str).map(str::to_owned);
    let (project, worktree) = (ctx.project.clone(), ctx.worktree.clone());
    let t2 = target.clone();
    let (reports, latest, addr) = blocking(move || {
        // builds run in the main project; a worktree may have its own Library too
        let mut reports = build_report::load_reports(&project, t2.as_deref());
        if reports.is_empty() && worktree != project {
            reports = build_report::load_reports(&worktree, t2.as_deref());
        }
        let latest = reports.last().cloned().or_else(|| build_report::latest(&project, t2.as_deref()));
        let addr = size_audit::addressables::report(&worktree, None);
        Ok((reports, latest, addr))
    })
    .await?;
    let mut out = json!({});
    match &latest {
        Some(r) => {
            out["build"] = json!({
                "target": r.target, "source": r.source, "tsMs": r.ts_ms, "result": r.result, "outputPath": r.output_path,
                "totalBytes": r.total_bytes, "assetsBytes": r.assets_bytes, "categories": r.categories,
                "largest": r.assets.iter().take(top).collect::<Vec<_>>(),
            });
            if reports.len() >= 2 {
                let prev = &reports[reports.len() - 2];
                out["delta"] = json!(build_report::delta(prev, r, top));
                out["previousTsMs"] = json!(prev.ts_ms);
            }
        }
        None => out["build"] = json!(null),
    }
    if addr.installed {
        out["addressables"] = json!(addr);
    }
    if a.get("importAudit").and_then(Value::as_bool).unwrap_or(false) {
        let platform = platform_for(&a);
        let (files, folders) = audit_paths(&ctx, &a)?;
        let data = run_import_audit(&ctx, platform, &files, &folders).await?;
        let findings = size_audit::audit(&data, platform);
        let saving: u64 = findings.iter().filter_map(|f| f.saving_bytes).sum();
        out["importAudit"] = json!({
            "platform": platform.unity_name(),
            "assets": data.textures.len() + data.audio.len() + data.models.len(),
            "truncated": data.truncated,
            "estimatedSavingBytes": saving,
            "findings": findings.iter().take(top * 4).collect::<Vec<_>>(),
            "moreFindings": findings.len().saturating_sub(top * 4),
        });
    }
    if latest.is_none() {
        out["note"] = json!("no build report yet — run a player build (build_player writes Library/AgentBridge/build-reports/) or build from Unity once (Editor.log).");
    }
    Ok(out)
}

/// Fixes must target assets under Assets/; import settings live in the `.meta`, which only the
/// bridge writes — record the folders so the merge gate keeps those changes.
fn check_fix_paths(ctx: &Ctx, fixes: &[ImportFix]) -> Result<Vec<String>> {
    let mut rels = vec![];
    for f in fixes {
        let (_, rel) = ctx.read_path(&f.path)?;
        if !rel.starts_with("Assets/") {
            bail!("`{rel}` must be an asset under Assets/");
        }
        if !matches!(f.kind.as_str(), "texture" | "audio" | "model") {
            bail!("kind must be texture, audio or model (got `{}`)", f.kind);
        }
        rels.push(rel);
    }
    Ok(rels)
}

async fn import_fix(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let platform = platform_for(&a);
    let dry = a.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
    let fixes: Vec<ImportFix> = match a.get("fixes").filter(|v| v.as_array().is_some_and(|x| !x.is_empty())) {
        Some(v) => serde_json::from_value(v.clone()).context("fixes must be [{path, kind, settings}]")?,
        None => {
            let (files, folders) = audit_paths(&ctx, &a)?;
            if files.is_empty() && folders.is_empty() {
                bail!("pass `fixes`, or `paths` to apply the audit's recommendations for those assets");
            }
            let data = run_import_audit(&ctx, platform, &files, &folders).await?;
            let rules = strs(&a, "rules");
            let findings = size_audit::audit(&data, platform);
            size_audit::merge_fixes(findings.iter().filter(|f| rules.is_empty() || rules.contains(&f.rule)))
        }
    };
    if fixes.is_empty() {
        return Ok(json!({"applied": [], "note": "nothing to fix for these assets on this platform"}));
    }
    if fixes.len() > 500 {
        bail!("{} fixes — apply at most 500 per call", fixes.len());
    }
    let rels = check_fix_paths(&ctx, &fixes)?;
    let mut r = ctx.bridge().call("import_fix", json!({"platform": platform.unity_name(), "fixes": fixes, "dryRun": dry}), &ctx.bridge_opts(900)).await?.into_result()?;
    if !dry {
        let items: Vec<Value> = r["applied"].as_array().cloned().unwrap_or_default();
        if !items.is_empty() {
            let e = JournalEntry { ts_ms: studio_core::db::now_ms(), platform: platform.unity_name().into(), items };
            size_audit::journal_append(&ctx.worktree, &e)?;
        }
        if let Some(idea) = ctx.idea.as_deref() {
            studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &rels)?;
        }
        r["undo"] = json!("previous values are journaled in .gamedev-studio/import-fixes.jsonl (Performance → Size → Undo last fix)");
    }
    Ok(r)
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
        assert!(!Role::Orchestrator.may_call("import_fix"));
        assert!(!Role::QaTelemetry.may_call("import_fix"), "QA reports, it does not change assets");
    }

    #[test]
    fn options_and_platforms() {
        let o = options_from(&json!({}));
        assert!(o.lints && o.architecture && !o.unused);
        let o = options_from(&json!({"sections": ["unused"], "paths": ["./Assets/_Project/"], "rules": ["unused-asset"]}));
        assert!(!o.lints && !o.architecture && o.unused);
        assert_eq!(o.paths, vec!["Assets/_Project/"]);
        assert_eq!(platform_for(&json!({"target": "android"})), Platform::Android);
        assert_eq!(platform_for(&json!({"platform": "ios", "target": "android"})), Platform::Ios);
        assert_eq!(platform_for(&json!({})), Platform::Standalone);
    }
}
