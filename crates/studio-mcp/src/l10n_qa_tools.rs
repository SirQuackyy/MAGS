//! `l10n_visual_qa`: localization visual QA for agents (QA & Telemetry, 2D/UI). Same run as the
//! Localization tab's "Localization QA", in the agent's own worktree: every UI screen × locale
//! rendered with the translations (Unity Play Mode when the worktree's Editor is open, else the
//! studio's offline layout estimate) and checked for overflow, ellipsis, missing glyphs,
//! right-to-left text and clipping.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; calls for which [`handles`] is true go to
//! [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::l10n_qa::{self, QaRun, RunRequest, Severity};
use studio_core::Role;

pub struct L10nQaTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

pub const TOOLS: &[L10nQaTool] = &[L10nQaTool {
    name: "l10n_visual_qa",
    description: "Localization visual QA: render every UI screen (UI flow screens, UXML under Assets/_Project/UI, uGUI/TMP scenes from [l10n_qa] in project.toml) in every locale (string-table translations; `pseudo` adds the en-XA pseudo-locale) and report text that overflows or is truncated, characters the font cannot draw, right-to-left text without RTL shaping, and elements clipped by their parent. `run` captures in your worktree's Unity Editor (Play Mode, real font metrics) or falls back to the offline layout estimate when it is closed; `offline` forces the estimate; `report` returns the latest run. Fix overflow by giving elements room (wrap / flexible widths) or, for translators, by shorter text; missing glyphs need a fallback font. Writes Docs/QA/l10n-visual-qa.md.",
    schema: || {
        json!({"type":"object","additionalProperties":false,"properties":{
            "action": {"type":"string","enum":["run","offline","report"]},
            "locales": {"type":"array","items":{"type":"string"},"description":"only these locale codes (default: [localization] source + targets)"},
            "screens": {"type":"array","items":{"type":"string"},"description":"only screens whose path or title contains one of these"},
            "pseudo": {"type":"boolean","description":"also check the en-XA pseudo-locale (accented, ~30% longer)"},
            "severity": {"type":"string","enum":["error","warning","all"],"description":"report filter (default all)"},
            "limit": {"type":"integer","minimum":1,"maximum":300}
        },"required":["action"]})
    },
}];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[(Role::QaTelemetry, &["l10n_visual_qa"]), (Role::UiDesign2d, &["l10n_visual_qa"])];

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
        "l10n_visual_qa" => visual_qa(ctx, a).await,
        other => bail!("unknown localization QA tool `{other}`"),
    }
}

fn strs(a: &Value, k: &str) -> Option<Vec<String>> {
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
}

/// Summary + issues (filtered, capped) + the worst screenshot as an image the model can see.
pub fn run_json(run: &QaRun, root: &std::path::Path, severity: Option<Severity>, limit: usize) -> Value {
    let s = l10n_qa::summarize(run);
    let issues: Vec<Value> = run
        .issues
        .iter()
        .filter(|i| severity.is_none_or(|sv| i.severity == sv))
        .take(limit)
        .map(|i| {
            json!({"id": i.id, "kind": i.kind, "severity": i.severity, "screen": i.screen, "locale": i.locale, "resolution": i.resolution,
                   "element": i.element, "text": i.text, "sourceText": i.source_text, "detail": i.detail, "missing": i.missing})
        })
        .collect();
    let mut out = json!({
        "run": run.id, "mode": run.mode, "screens": run.screens.iter().map(|s| &s.path).collect::<Vec<_>>(), "locales": run.locales,
        "errors": s.errors, "warnings": s.warnings, "byKind": s.by_kind, "worstLocales": s.worst_locales, "untranslated": run.untranslated,
        "issues": issues, "notes": run.warnings, "report": l10n_qa::REPORT_MD,
    });
    // the screenshot with the most errors
    let worst = s
        .cells
        .iter()
        .flat_map(|(screen, row)| row.iter().map(move |(l, c)| (screen, l, c.errors)))
        .filter(|(_, _, e)| *e > 0)
        .max_by_key(|(_, _, e)| *e)
        .and_then(|(screen, l, _)| l10n_qa::shot_for(run, screen, l, None));
    if let Some(shot) = worst {
        let p = root.join(&shot.png);
        if p.is_file() {
            out["__image"] = json!(p.to_string_lossy());
        }
    }
    out
}

async fn visual_qa(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = a.get("action").and_then(Value::as_str).unwrap_or("report");
    let severity = match a.get("severity").and_then(Value::as_str) {
        Some("error") => Some(Severity::Error),
        Some("warning") => Some(Severity::Warning),
        _ => None,
    };
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(60).clamp(1, 300) as usize;
    let wt = ctx.worktree.clone();
    match action {
        "report" => {
            let run = l10n_qa::latest_run(&wt).or_else(|| l10n_qa::latest_run(&ctx.project));
            match run {
                Some(r) => Ok(run_json(&r, if l10n_qa::latest_run(&wt).is_some() { &wt } else { &ctx.project }, severity, limit)),
                None => Ok(json!({"run": null, "hint": "no localization QA run yet — call l10n_visual_qa {action:\"run\"}"})),
            }
        }
        "run" | "offline" => {
            // only QA writes Docs/QA (the run itself stays in .gamedev-studio/l10n-qa/)
            let req = RunRequest { locales: strs(&a, "locales"), screens: strs(&a, "screens"), pseudo: a.get("pseudo").and_then(Value::as_bool).unwrap_or(false), offline: action == "offline", skip_reports: ctx.role != Role::QaTelemetry };
            let run = l10n_qa::run(&wt, &ctx.bridge(), &ctx.bridge_opts(900), &req).await?;
            Ok(run_json(&run, &wt, severity, limit))
        }
        other => bail!("unknown action `{other}` (run, offline, report)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_and_roles() {
        let s = (TOOLS[0].schema)();
        assert_eq!(s["required"], json!(["action"]));
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role:?} should be allowed to call {t}");
            }
        }
        assert!(!Role::AudioSound.may_call("l10n_visual_qa"));
    }

    #[test]
    fn run_json_filters_and_attaches_the_worst_shot() {
        let d = tempfile::tempdir().unwrap();
        let shot = ".gamedev-studio/l10n-qa/r/shots/Menu__de__1920x1080.png";
        std::fs::create_dir_all(d.path().join(shot).parent().unwrap()).unwrap();
        std::fs::write(d.path().join(shot), b"png").unwrap();
        let metric = |locale: &str, pref: f32| l10n_qa::ElementMetric {
            screen: "Assets/_Project/UI/Menu.uxml".into(),
            locale: locale.into(),
            resolution: "1920x1080".into(),
            element: "Button#play".into(),
            text: "x".repeat(10),
            content: [100.0, 30.0],
            preferred: [pref, 30.0],
            elided: locale == "fr",
            ..Default::default()
        };
        let cap = l10n_qa::CaptureResult { elements: vec![metric("de", 300.0), metric("fr", 300.0)], ..Default::default() };
        let run = QaRun {
            id: "r".into(),
            started_ms: 0,
            finished_ms: 0,
            mode: l10n_qa::Mode::Offline,
            source_locale: "en".into(),
            locales: vec!["de".into(), "fr".into()],
            resolutions: vec!["1920x1080".into()],
            screens: vec![l10n_qa::Screen { path: "Assets/_Project/UI/Menu.uxml".into(), kind: l10n_qa::ScreenKind::Uxml, title: "Menu".into() }],
            shots: vec![l10n_qa::Shot { screen: "Assets/_Project/UI/Menu.uxml".into(), locale: "de".into(), resolution: "1920x1080".into(), png: shot.into() }],
            issues: l10n_qa::analyze(&cap, 1.0),
            canvas_text_layouts: vec![],
            untranslated: Default::default(),
            warnings: vec![],
        };
        let all = run_json(&run, d.path(), None, 50);
        assert_eq!((all["errors"].as_u64(), all["warnings"].as_u64()), (Some(1), Some(1)));
        assert_eq!(all["issues"].as_array().unwrap().len(), 2);
        assert!(all["__image"].as_str().unwrap().ends_with("Menu__de__1920x1080.png"));
        let errs = run_json(&run, d.path(), Some(Severity::Error), 50);
        assert_eq!(errs["issues"].as_array().unwrap().len(), 1);
        assert_eq!(errs["issues"][0]["locale"], "de");
    }
}
