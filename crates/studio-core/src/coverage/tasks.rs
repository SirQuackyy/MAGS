//! "Generate missing tests": a QA quick task for selected types, written with the project's
//! existing test conventions (test assemblies, folders, `<Type>Tests` naming, EditMode for plain
//! C#, PlayMode `[UnityTest]` for MonoBehaviours). Agents queue the same task through the
//! backlog with a `tests-generate:` first line.

use super::discover::TestKind;
use super::CoverageReport;
use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, TestSpec, QUICK_EDIT_TASK};
use crate::roles::Role;
use anyhow::{bail, Result};

/// First line of a backlog item that becomes a test-writing task.
pub const BACKLOG_PREFIX: &str = "tests-generate:";

/// Most types one task covers (keeps the task reviewable).
pub const MAX_TYPES: usize = 12;

fn valid_type_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

/// Backlog prompt for `types` (+ an optional note from whoever queued it).
pub fn backlog_prompt(types: &[String], note: &str) -> String {
    let mut s = format!("{BACKLOG_PREFIX} {}\nWrite tests for {} (from the coverage map).", types.join(", "), types.join(", "));
    if !note.trim().is_empty() {
        s += &format!("\nNote: {}", note.trim());
    }
    s
}

/// Types named on a `tests-generate:` first line.
pub fn backlog_marker(prompt: &str) -> Option<Vec<String>> {
    let rest = prompt.lines().next()?.trim().strip_prefix(BACKLOG_PREFIX)?;
    let types: Vec<String> = rest.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
    (!types.is_empty() && types.iter().all(|t| valid_type_name(t))).then_some(types)
}

/// Note text after `Note:` in a backlog prompt.
pub fn backlog_note(prompt: &str) -> String {
    prompt.lines().find_map(|l| l.strip_prefix("Note: ")).unwrap_or("").to_owned()
}

/// What the project's tests already look like.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Conventions {
    /// (folder, assembly) of an EditMode / PlayMode test assembly.
    pub edit_mode: Option<(String, String)>,
    pub play_mode: Option<(String, String)>,
    /// An existing test file to imitate.
    pub example: Option<String>,
    /// e.g. `<Type>Tests`
    pub naming: String,
}

pub fn conventions(report: &CoverageReport) -> Conventions {
    let folder_of = |f: &str| f.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
    let mut c = Conventions { naming: "<Type>Tests".into(), ..Default::default() };
    let asm_for = |kind: TestKind| report.tests.iter().find(|t| t.kind == kind).map(|t| folder_of(&t.file));
    let name_for = |dir: &str| report.summary.test_assemblies.iter().find(|a| (a.contains("Edit") && dir.contains("Edit")) || (a.contains("Play") && dir.contains("Play"))).cloned().unwrap_or_default();
    if let Some(d) = asm_for(TestKind::EditMode) {
        c.edit_mode = Some((d.clone(), name_for(&d)));
    }
    if let Some(d) = asm_for(TestKind::PlayMode) {
        c.play_mode = Some((d.clone(), name_for(&d)));
    }
    c.example = report.tests.first().map(|t| t.file.clone());
    let classes: Vec<&str> = report.tests.iter().map(|t| t.class.as_str()).collect();
    if !classes.is_empty() && classes.iter().filter(|c| c.ends_with("Test")).count() * 2 > classes.len() {
        c.naming = "<Type>Test".into();
    }
    c
}

/// The QA quick-task blueprint for `types`.
pub fn tests_blueprint(report: &CoverageReport, types: &[String], note: &str) -> Result<FeatureBlueprint> {
    if types.is_empty() {
        bail!("select at least one type to write tests for");
    }
    if types.len() > MAX_TYPES {
        bail!("at most {MAX_TYPES} types per test task (got {}) — queue the rest as another task", types.len());
    }
    let mut missing = vec![];
    let mut detail = String::from("WRITE MISSING TESTS. Add tests for the types below; do not change production code — if a test exposes a bug, keep the failing test, mark it [Ignore(\"bug: …\")] with a one-line reason and report it in NOTES.\n\n");
    let conv = conventions(report);
    let (mut any_play, mut any_edit) = (false, false);
    for name in types {
        let Some(t) = report.type_named(name) else {
            missing.push(name.clone());
            continue;
        };
        let play = t.unity_object;
        any_play |= play;
        any_edit |= !play;
        detail += &format!(
            "## {} ({}:{}) — {}\n- {}\n",
            t.name,
            t.file,
            t.line,
            if play { "MonoBehaviour/ScriptableObject → PlayMode [UnityTest] (create it with new GameObject().AddComponent<…>() and destroy it in [TearDown])" } else { "plain C# → EditMode [Test]" },
            t.risk_reason(report.churn_days)
        );
        if !t.methods.is_empty() {
            detail += "- public methods: ";
            detail += &t.methods.iter().map(|m| format!("{}{}", m.name, if m.tested { " (referenced)" } else { " (UNTESTED)" })).collect::<Vec<_>>().join(", ");
            detail.push('\n');
        }
        if !t.tests.is_empty() {
            detail += &format!("- existing tests that reference it: {}\n", t.tests.iter().take(6).cloned().collect::<Vec<_>>().join(", "));
        }
    }
    if !missing.is_empty() {
        bail!("not in the coverage map (public classes/structs only): {}", missing.join(", "));
    }
    detail += "\nCONVENTIONS\n";
    match &conv.edit_mode {
        Some((dir, asm)) => detail += &format!("- EditMode tests go in `{dir}/` (assembly `{asm}`).\n"),
        None if any_edit => detail += "- No EditMode test assembly yet: create `Assets/_Project/Tests/EditMode/<Project>.Tests.EditMode.asmdef` (includePlatforms [\"Editor\"], defineConstraints [\"UNITY_INCLUDE_TESTS\"], references to the tested runtime assemblies + UnityEngine.TestRunner/UnityEditor.TestRunner, overrideReferences with nunit.framework.dll).\n",
        None => {}
    }
    match &conv.play_mode {
        Some((dir, asm)) => detail += &format!("- PlayMode tests go in `{dir}/` (assembly `{asm}`).\n"),
        None if any_play => detail += "- No PlayMode test assembly yet: create `Assets/_Project/Tests/PlayMode/<Project>.Tests.PlayMode.asmdef` (all platforms, defineConstraints [\"UNITY_INCLUDE_TESTS\"], references to the tested runtime assemblies + UnityEngine.TestRunner).\n",
        None => {}
    }
    detail += &format!("- One test class per type named `{}`; one behaviour per test, Arrange/Act/Assert; no sleeps — yield frames in [UnityTest].\n", conv.naming);
    if let Some(e) = &conv.example {
        detail += &format!("- Imitate the style of `{e}`.\n");
    }
    if !note.trim().is_empty() {
        detail += &format!("- Requester's note: {}\n", note.trim());
    }
    detail += "\nRun `unity_run_tests` (EditMode and PlayMode) until the new tests pass, then call `coverage_gaps` to confirm the types are now referenced.";
    let title: String = format!("Tests for {}", types.join(", ")).chars().take(80).collect();
    Ok(FeatureBlueprint {
        title: title.clone(),
        summary: format!("QA writes missing tests for {} type(s) from the coverage map.", types.len()),
        activated_agents: vec![Role::QaTelemetry],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: [(any_edit, "edit-mode"), (any_play, "play-mode")].into_iter().filter(|(on, _)| *on).map(|(_, k)| TestSpec { name: format!("new {k} tests"), kind: k.into(), asserts: "all pass".into() }).collect(),
        tasks: vec![BlueprintTask { contract: Default::default(), id: QUICK_EDIT_TASK.into(), role: Role::QaTelemetry, title, detail, deps: vec![], produces_assets: vec![], consumes_assets: vec![], persona: None }],
        risks: vec![],
        scope: ScopeEstimate { scripts: types.len() as u32, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Tests only: no production-code changes".into()],
        gdd_sections: vec![],
        alternatives: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backlog_round_trip() {
        let p = backlog_prompt(&["Wallet".into(), "Game.Boss".into()], "focus on Spend");
        assert_eq!(backlog_marker(&p), Some(vec!["Wallet".to_string(), "Game.Boss".into()]));
        assert_eq!(backlog_note(&p), "focus on Spend");
        assert_eq!(backlog_marker("tests-generate: rm -rf /"), None, "only type names");
        assert_eq!(backlog_marker("quick: jump 7"), None);
        assert_eq!(backlog_marker("tests-generate:"), None);
    }

    #[test]
    fn blueprint_uses_conventions_and_picks_test_modes() {
        let d = tempfile::tempdir().unwrap();
        super::super::tests::fixture(d.path());
        let r = super::super::analyze(d.path()).unwrap();
        let c = conventions(&r);
        assert_eq!(c.edit_mode, Some(("Assets/_Project/Tests/EditMode".into(), "Game.Tests.EditMode".into())));
        assert!(c.play_mode.is_none() && c.naming == "<Type>Tests");
        let bp = tests_blueprint(&r, &["Wallet".into(), "Boss".into()], "keep it short").unwrap();
        assert_eq!(bp.activated_agents, vec![Role::QaTelemetry]);
        assert_eq!(bp.tasks[0].role, Role::QaTelemetry);
        let det = &bp.tasks[0].detail;
        assert!(det.contains("## Wallet") && det.contains("Spend (UNTESTED)") && det.contains("Add (referenced)"), "{det}");
        assert!(det.contains("## Boss") && det.contains("PlayMode [UnityTest]"));
        assert!(det.contains("EditMode tests go in `Assets/_Project/Tests/EditMode/`"));
        assert!(det.contains("No PlayMode test assembly yet"), "Boss needs PlayMode and none exists");
        assert!(det.contains("keep it short"));
        assert_eq!(bp.test_plan.len(), 2);
        assert!(tests_blueprint(&r, &["Nope".into()], "").is_err());
        assert!(tests_blueprint(&r, &[], "").is_err());
        let many: Vec<String> = (0..13).map(|i| format!("T{i}")).collect();
        assert!(format!("{:#}", tests_blueprint(&r, &many, "").unwrap_err()).contains("at most 12"));
    }
}
