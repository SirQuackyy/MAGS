//! `license_audit`: read-only third-party license inventory of this worktree (Unity / git /
//! NuGet packages, CC0 library downloads, generated assets, fonts, third-party folders) with
//! issues and fix hints. Writing Docs/LICENSES.md / CREDITS.md / the credits JSON is a user action
//! in the studio's Licenses tab, so agents only read.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::licenses::{self, ItemKind, LicenseSettings, Severity};
use studio_core::Role;

pub struct LicenseTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

pub const TOOLS: &[LicenseTool] = &[LicenseTool {
    name: "license_audit",
    description: "Third-party license audit of this worktree: every Unity package (packages-lock.json + the package's LICENSE.md), git package, NuGet package, CC0 library download (.license.json sidecars), AI-generated asset (.provenance.json: OpenAI / ElevenLabs terms), font (license file next to it) and third-party folder (Asset Store imports), each classified (MIT, Apache-2.0, BSD, MPL, LGPL/GPL, CC0, CC-BY(-SA/-NC), OFL, Unity Companion, Asset Store EULA, unknown) with issues: GPL/LGPL in the build, non-commercial licenses in a commercial game, unknown licenses, missing license files, attribution needed. Run it after adding a package, font or asset pack and fix (or report) every error/warning before finishing. Read-only.",
    schema: || {
        json!({"type":"object","properties":{
            "kinds":{"type":"array","items":{"type":"string","enum":["unity-package","git-package","nu-get","library-asset","generated-asset","font","third-party-folder","declared","studio-tool"]},"description":"only these item kinds"},
            "problemsOnly":{"type":"boolean","description":"list only items with errors/warnings (default false)"},
            "maxItems":{"type":"integer","minimum":1,"maximum":2000}
        },"required":[],"additionalProperties":false})
    },
}];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[(Role::UnitySystems, &["license_audit"]), (Role::QaTelemetry, &["license_audit"])];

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
        "license_audit" => audit(ctx, a).await,
        other => bail!("unknown license tool `{other}`"),
    }
}

fn kind_from(s: &str) -> Option<ItemKind> {
    serde_json::from_value(json!(s)).ok()
}

async fn audit(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let root = ctx.worktree.clone();
    let report = tokio::task::spawn_blocking(move || {
        let settings = LicenseSettings::load(&root);
        licenses::audit(&root, &settings)
    })
    .await?;
    let kinds: Vec<ItemKind> = a.get("kinds").and_then(Value::as_array).map(|v| v.iter().filter_map(|k| k.as_str().and_then(kind_from)).collect()).unwrap_or_default();
    let problems_only = a.get("problemsOnly").and_then(Value::as_bool).unwrap_or(false);
    let max = a.get("maxItems").and_then(Value::as_u64).unwrap_or(300).clamp(1, 2000) as usize;
    let flagged = |name: &str| report.issues.iter().any(|i| i.item == name && i.severity != Severity::Info);
    let items: Vec<Value> = report
        .items
        .iter()
        .filter(|i| kinds.is_empty() || kinds.contains(&i.kind))
        .filter(|i| !problems_only || flagged(&i.name))
        .take(max)
        .map(|i| {
            json!({"kind": i.kind, "name": i.name, "version": i.version, "license": i.license.id(), "assumed": i.assumed,
                   "shipped": i.shipped, "path": i.path, "licenseSource": i.license_source, "notes": i.notes, "obligation": i.license.obligation()})
        })
        .collect();
    let (errors, warnings, notes) = report.counts();
    Ok(json!({
        "summary": report.summary(),
        "commercial": report.commercial,
        "counts": {"errors": errors, "warnings": warnings, "notes": notes},
        "issues": report.issues.iter().filter(|i| i.severity != Severity::Info || !problems_only).collect::<Vec<_>>(),
        "items": items,
        "next": "Fix errors (replace NC / GPL items or get a license) and warnings (find the license, add the license file next to fonts); attribution notes are handled by the credits the user generates in the Licenses tab. Never invent a license — report unknown ones in your final summary.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_schema() {
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for n in *tools {
                assert!(role.may_call(n), "{role} should be allowed {n}");
            }
        }
        assert!(handles("license_audit") && !handles("code_health"));
        assert_eq!(list(Role::QaTelemetry).len(), 1);
        assert_eq!(list(Role::AudioSound).len(), 0);
        assert_eq!(kind_from("third-party-folder"), Some(ItemKind::ThirdPartyFolder));
        assert_eq!(kind_from("nu-get"), Some(ItemKind::NuGet));
        assert_eq!(kind_from("nope"), None);
    }

    #[test]
    fn audit_tool_runs_on_a_worktree() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("Assets/Fonts/X")).unwrap();
        std::fs::write(t.path().join("Assets/Fonts/X/X.ttf"), "ttf").unwrap();
        std::fs::create_dir_all(t.path().join("Packages")).unwrap();
        std::fs::write(t.path().join("Packages/manifest.json"), r#"{"dependencies":{"com.unity.inputsystem":"1.11.2"}}"#).unwrap();
        let root = t.path().to_path_buf();
        let report = licenses::audit(&root, &LicenseSettings::default());
        assert!(report.items.iter().any(|i| i.name == "X.ttf"));
        assert!(report.issues.iter().any(|i| i.code == "missing-license-file"));
    }
}
