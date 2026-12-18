//! Shared Unity result policy for task delivery, repair previews and final evidence.
//! A deferred case must be present in the runner's XML. A missing test, a
//! generic ignore, an assertion failure or a worker's notes cannot grant it.
use super::acceptance::Outcome;
use anyhow::{bail, ensure, Context, Result};
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub(in crate::engine) struct Assessment {
    pub(in crate::engine) summary: String,
    pub(in crate::engine) deferred: Vec<String>,
}

// A decimal or a namespace in an argument is not a class delimiter.
fn split_case_name(name: &str) -> (Option<&str>, &str) {
    let identity = name.split_once('(').map_or(name, |(method, _)| method);
    match identity.rsplit_once('.') {
        Some((class, _)) => (Some(class), &name[class.len() + 1..]),
        None => (None, name),
    }
}

fn matches_name(case: Node<'_, '_>, test: &str) -> bool {
    // NUnit display names can be set by the test author. Never let an alias
    // impersonate another method when the runner emitted its real identity.
    let full = case.attribute("fullname");
    let identity = test.split_once('(').map_or(test, |(name, _)| name);
    let (wanted_class, wanted_method) = split_case_name(identity);
    if wanted_method.is_empty() || wanted_class == Some("") {
        return false;
    }
    if let Some(method) = case.attribute("methodname") {
        if method != wanted_method {
            return false;
        }
        if let Some(class) = wanted_class {
            let actual = case
                .attribute("classname")
                .or_else(|| full.and_then(|s| split_case_name(s).0));
            if actual != Some(class) {
                return false;
            }
        }
        return identity == test
            || full == Some(test)
            || (wanted_class.is_none() && case.attribute("name") == Some(test));
    }
    if let Some(class) = wanted_class {
        if case.attribute("classname").is_some_and(|c| c != class) {
            return false;
        }
    }
    match full {
        Some(full) => full == test || (wanted_class.is_none() && split_case_name(full).1 == test),
        None => case.attribute("name") == Some(test),
    }
}

fn passed(case: Node<'_, '_>) -> bool {
    case.attribute("result") == Some("Passed")
        && case
            .attribute("executed")
            .is_none_or(|v| v.eq_ignore_ascii_case("true"))
        && !matches!(
            case.attribute("runstate"),
            Some("NotRunnable" | "Ignored" | "Skipped" | "Invalid" | "Cancelled")
        )
        && !matches!(
            case.attribute("label"),
            Some(
                "Invalid"
                    | "Error"
                    | "Cancelled"
                    | "Ignored"
                    | "Skipped"
                    | "Inconclusive"
                    | "Explicit"
            )
        )
        && !case.descendants().any(|n| n.has_tag_name("failure"))
}

fn observed_cases<'a, 'input>(root: Node<'a, 'input>) -> Result<Vec<Node<'a, 'input>>> {
    let mut ids = BTreeSet::new();
    let mut names = BTreeMap::new();
    let cases: Vec<_> = root
        .descendants()
        .filter(|node| node.has_tag_name("test-case"))
        .collect();
    for &case in &cases {
        let name = ["fullname", "name", "methodname"]
            .iter()
            .filter_map(|&key| case.attribute(key))
            .find(|name| !name.trim().is_empty())
            .context("Missing Unity test identity")?;
        let id = case.attribute("id");
        if let Some(id) = id {
            ensure!(
                !id.trim().is_empty() && ids.insert(id),
                "Duplicate or empty Unity runner ID · {}",
                describe(case)
            );
        }
        let assembly = case.ancestors().find(|node| {
            node.has_tag_name("test-suite") && node.attribute("type") == Some("Assembly")
        });
        // Distinct runner IDs can represent parameterized cases with the
        // same display name. Without IDs, repeated names in the same
        // assembly and fixture cannot prove separate executions.
        let class = if case.attribute("fullname").is_some_and(|full| full == name) {
            ""
        } else {
            case.attribute("classname").unwrap_or_default()
        };
        let identity = (assembly.map(|node| node.id().get()), class, name);
        if let Some(previous_has_id) = names.insert(identity, id.is_some()) {
            ensure!(
                previous_has_id && id.is_some(),
                "Duplicate Unity test without distinct runner IDs · {}",
                describe(case)
            );
        }
    }
    Ok(cases)
}

/// Assessing a test run records deferrals for the task log. Releasing a
/// candidate additionally requires real execution of every named case.
pub(super) fn require_passes(
    text: &str,
    names: Option<&BTreeSet<String>>,
    full_suite: bool,
) -> Result<()> {
    let doc = roxmltree::Document::parse(text)?;
    let cases = observed_cases(doc.root_element())?;
    let cases = cases.iter().copied();
    let rejection = |case: Node<'_, '_>, binding: &str| {
        let state = match case.attribute("result") {
            Some("Skipped") => Outcome::Skipped,
            Some("Inconclusive") => Outcome::Inconclusive,
            Some("Failed") => Outcome::Failed,
            _ => Outcome::Blocked,
        };
        state.reject(format!("{binding} was {state:?}. {}", describe(case)))
    };
    for name in names.into_iter().flatten() {
        let mut identities = BTreeSet::new();
        let mut found = false;
        for case in cases.clone().filter(|&c| matches_name(c, name)) {
            found = true;
            let class = case
                .attribute("classname")
                .or_else(|| {
                    case.attribute("fullname")
                        .and_then(|v| split_case_name(v).0)
                })
                .unwrap_or_default();
            let assembly = case.ancestors().find(|node| {
                node.has_tag_name("test-suite") && node.attribute("type") == Some("Assembly")
            });
            identities.insert((
                assembly.map(|n| n.id().get()),
                class,
                case.attribute("methodname").unwrap_or(name),
            ));
            if !passed(case) {
                return Err(rejection(case, &format!("Required test '{name}'")));
            }
        }
        ensure!(found, "Required test '{name}' was not observed in the run");
        ensure!(
            identities.len() == 1,
            "Ambiguous required test '{name}'. Bind one method from one assembly."
        );
    }
    // An explicit "all pass" contract cannot degrade into "any passed",
    // even when the plan also lists a narrower, successful named binding.
    if full_suite || !cases.clone().any(passed) {
        ensure!(
            cases.clone().next().is_some(),
            "No Unity test cases were observed"
        );
        for case in cases {
            if !passed(case) {
                return Err(rejection(case, "Required suite test"));
            }
            ensure!(
                ["fullname", "methodname", "name"].iter().any(|&field| {
                    case.attribute(field)
                        .is_some_and(|name| !name.trim().is_empty())
                }),
                "Missing test identity in the required suite"
            );
        }
    }
    Ok(())
}

fn message<'a>(case: Node<'a, '_>) -> &'a str {
    case.children()
        .filter(|c| c.has_tag_name("reason") || c.has_tag_name("failure"))
        .flat_map(|c| c.children())
        .find(|n| n.has_tag_name("message"))
        .and_then(|n| n.text())
        .unwrap_or_default()
        .trim()
}

fn describe(case: Node<'_, '_>) -> String {
    let name = case
        .attribute("fullname")
        .or_else(|| case.attribute("name"))
        .unwrap_or("Unnamed case");
    let reason = message(case).lines().next().unwrap_or_default();
    format!("{name} · {reason}")
        .chars()
        .filter(|c| !c.is_control())
        .take(380)
        .collect()
}

// This code runs only for Unity's explicit non-execution results. The test
// name is never used to infer availability. Multiplayer assertions still run.
fn external(case: Node<'_, '_>) -> bool {
    if !case
        .attribute("fullname")
        .or_else(|| case.attribute("name"))
        .is_some_and(|n| !n.trim().is_empty())
        || matches!(
            case.attribute("label"),
            Some("Invalid" | "Error" | "Cancelled")
        )
        || case.attribute("runstate") == Some("NotRunnable")
        || case.attribute("asserts").is_some_and(|n| n != "0")
    {
        return false;
    }
    let reason = message(case).to_ascii_lowercase();
    let words = reason
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>();
    if words.iter().any(|w| {
        matches!(
            *w,
            "bug"
                | "broken"
                | "regression"
                | "failure"
                | "failed"
                | "failing"
                | "invalid"
                | "flaky"
                | "timeout"
                | "todo"
                | "fixme"
                | "defect"
                | "crash"
                | "incorrect"
                | "mismatch"
                | "exception"
                | "error"
                | "errors"
                | "cancelled"
                | "canceled"
        )
    }) {
        return false;
    }
    if case.attribute("result") == Some("Skipped")
        && (case.attribute("label") == Some("Explicit")
            || case.attribute("runstate") == Some("Explicit"))
    {
        return true;
    }
    // Match whole terms, not e.g. "no" in "piano". Require both a
    // capability and an indication that it is missing on this host.
    let reason = format!(" {} ", words.join(" "));
    let has = |phrases: &[&str]| phrases.iter().any(|s| reason.contains(&format!(" {s} ")));
    let needs = has(&[
        "require",
        "requires",
        "required",
        "needs",
        "need",
        "only runs",
        "only supported",
        "unavailable",
        "not available",
        "not supported",
        "unsupported",
        "not running",
        "no",
        "cannot run",
        "can t run",
        "not connected",
        "not present",
        "not installed",
        "not enabled",
        "disabled in",
        "skipped in",
        "not possible",
        "not on",
        "excluded platform",
        "only on",
        "not allowed",
        "does not support",
        "missing",
    ]);
    let equipment = has(&[
        "independent process",
        "separate process",
        "external runner",
        "process runner",
        "opt in runner",
        "multi process",
        "multiplayer",
        "another player",
        "second player",
        "multiple players",
        "players connected",
        "multiple peers",
        "second peer",
        "independent peer",
        "dedicated server",
        "remote host",
        "hardware",
        "physical device",
        "real device",
        "target device",
        "headset",
        "gamepad",
        "controller connected",
        "graphics device",
        "graphics context",
        "graphics api",
        "renderer",
        "gpu",
        "headless",
        "batch mode",
        "batchmode",
        "nographics",
        "display server",
        "interactive editor",
        "manual interaction",
        "manual input",
        "human input",
        "platform",
        "player build",
        "standalone player",
        "native device",
        "windows player",
        "windows editor",
        "ios device",
        "android device",
        "profiler capture",
        "network access",
        "internet connection",
        "external service",
        "test server",
        "credentials",
        "microphone",
        "webcam",
        "audio device",
    ]);
    let group = words.windows(2).any(|w| {
        matches!(w[1], "players" | "peers" | "clients" | "devices")
            && (matches!(w[0], "two" | "three" | "four")
                || w[0].parse::<usize>().is_ok_and(|n| n > 1))
    });
    (needs && (equipment || group))
        || matches!(
            reason.trim(),
            "windows only"
                | "macos only"
                | "linux only"
                | "ios only"
                | "android only"
                | "manual test"
                | "headless"
                | "batchmode"
        )
}

pub(in crate::engine) fn assess(
    text: &str,
    names: Option<&BTreeSet<String>>,
) -> Result<Assessment> {
    let doc = roxmltree::Document::parse(text)?;
    let root = doc.root_element();
    let cases = observed_cases(root)?;
    if let Some(failed) = cases.iter().find(|c| {
        c.attribute("result") == Some("Failed")
            || c.descendants().any(|n| n.has_tag_name("failure"))
    }) {
        bail!("Failed · {}", describe(*failed));
    }
    let count = |key: &str| -> Result<usize> {
        root.attribute(key)
            .context("Missing test count")?
            .parse()
            .context("Invalid test count")
    };
    ensure!(
        root.has_tag_name("test-run")
            && !cases.is_empty()
            && count("total")? == cases.len()
            && root
                .attribute("testcasecount")
                .is_none_or(|n| n.parse::<usize>().ok() == Some(cases.len()))
            && count("failed")? == 0
            && !root.descendants().any(|n| n.has_tag_name("failure")
                || (n.has_tag_name("test-suite")
                    && n.attribute("result")
                        .is_some_and(|s| s.starts_with("Failed")))),
        "Failed, empty or incomplete Unity suite"
    );
    let (mut passed, mut skipped, mut inconclusive) = (0, 0, 0);
    let mut deferred = Vec::new();
    for &case in &cases {
        match case.attribute("result") {
            Some("Passed") => {
                ensure!(
                    self::passed(case),
                    "Contradictory Unity result · {}",
                    describe(case)
                );
                passed += 1;
                continue;
            }
            Some("Skipped") => skipped += 1,
            Some("Inconclusive") => inconclusive += 1,
            _ => bail!("Invalid Unity result · {}", describe(case)),
        }
        ensure!(
            external(case),
            "{} · {}",
            case.attribute("result").unwrap_or_default(),
            describe(case)
        );
        deferred.push(describe(case));
    }
    let valid_state = match root.attribute("result") {
        Some("Passed") => inconclusive == 0 && passed > 0,
        Some("Skipped" | "Skipped:Ignored" | "Skipped:Explicit") => skipped > 0,
        Some("Inconclusive") => inconclusive > 0,
        _ => false,
    };
    ensure!(
        valid_state
            && count("passed")? == passed
            && count("skipped")? == skipped
            && count("inconclusive")? == inconclusive,
        "Inconsistent Unity results"
    );
    for test in names.into_iter().flatten() {
        ensure!(
            cases.iter().any(|&case| matches_name(case, test)),
            "Required test '{test}' was not observed in the run"
        );
    }
    let mut summary = format!("{passed} passed");
    if !deferred.is_empty() {
        summary.push_str(&format!(" · {} deferred", deferred.len()));
    }
    Ok(Assessment { summary, deferred })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn require_named(text: &str, names: Option<&BTreeSet<String>>) -> Result<()> {
        require_passes(text, names, false)
    }
    const PEER: &str = r#"<test-run total="2" passed="1" failed="0" skipped="1" inconclusive="0" result="Skipped:Ignored"><test-case name="Local" result="Passed"/><test-case fullname="Game.Peer" result="Skipped" label="Ignored" asserts="0"><reason><message><![CDATA[Requires the opt-in independent process runner.]]></message></reason></test-case></test-run>"#;
    #[test]
    fn all_pass_contract_cannot_be_satisfied_by_one_passing_case() {
        let local = BTreeSet::from(["Local".to_owned()]);
        for bindings in [None, Some(&local)] {
            let issue = require_passes(PEER, bindings, true)
                .unwrap_err()
                .to_string();
            assert!(
                issue.contains("Skipped") && issue.contains("Game.Peer"),
                "{issue}"
            );
        }
        let only_peer = PEER.replace(r#"<test-case name="Local" result="Passed"/>"#, "");
        let name = BTreeSet::from(["Game.Peer".to_owned()]);
        let issue = require_passes(&only_peer, Some(&name), false)
            .unwrap_err()
            .to_string();
        assert!(
            issue.contains("Game.Peer") && issue.contains("Skipped"),
            "{issue}"
        );
        let stale = BTreeSet::from(["Game.OldPeer".to_owned()]);
        assert!(require_passes(&only_peer, Some(&stale), false)
            .unwrap_err()
            .to_string()
            .contains("Game.OldPeer"));
    }

    #[test]
    fn decimal_arguments_are_not_method_or_class_delimiters() {
        let legacy =
            r#"<test-run><test-case fullname="Game.A.Case(1.5)" result="Passed"/></test-run>"#;
        let named = |s: &str| BTreeSet::from([s.to_owned()]);
        assert!(require_named(legacy, Some(&named("5)"))).is_err());
        assert!(require_named(legacy, Some(&named("Case(1.5)"))).is_ok());
        let variants = r#"<test-run><test-case fullname="Game.A.Case(1.5)" methodname="Case" result="Passed"/><test-case fullname="Game.A.Case(2.5)" methodname="Case" result="Passed"/></test-run>"#;
        assert!(require_named(variants, Some(&named("Game.A.Case"))).is_ok());
    }

    #[test]
    fn required_bindings_cannot_hide_missing_or_duplicate_identities() {
        let anonymous = r#"<test-run><test-case result="Passed"/></test-run>"#;
        assert!(require_passes(anonymous, None, true).is_err());
        let case = r#"<test-suite type="Assembly"><test-case fullname="A.Case" result="Passed"/></test-suite>"#;
        let duplicate = format!("<test-run>{case}{case}</test-run>");
        let named = BTreeSet::from(["A.Case".to_owned()]);
        assert!(require_named(&duplicate, Some(&named))
            .unwrap_err()
            .to_string()
            .contains("Ambiguous"));
    }

    #[test]
    fn unavailable_cases_preserve_their_own_outcome() {
        let required = BTreeSet::from(["Local".into(), "Game.Peer".into()]);
        let r = assess(PEER, Some(&required)).unwrap();
        assert_eq!(r.summary, "1 passed · 1 deferred");
        assert_eq!(
            r.deferred,
            ["Game.Peer · Requires the opt-in independent process runner."]
        );
        assert!(assess(PEER, Some(&BTreeSet::from(["Absent".into()]))).is_err());
        for reason in [
            "Requires 2 players",
            "No graphics device in batch mode",
            "A physical device is required",
            "Unsupported platform",
            "Requires manual interaction",
        ] {
            let xml = PEER.replace("Requires the opt-in independent process runner.", reason);
            assert_eq!(assess(&xml, None).unwrap().deferred.len(), 1);
        }
        let only = PEER
            .replace(r#"<test-case name="Local" result="Passed"/>"#, "")
            .replace(r#"total="2" passed="1""#, r#"total="1" passed="0""#);
        assert_eq!(
            assess(&only, None).unwrap().summary,
            "0 passed · 1 deferred"
        );
        let inconclusive = PEER
            .replace("Skipped:Ignored", "Inconclusive")
            .replace("Skipped", "Inconclusive")
            .replace(
                r#"skipped="1" inconclusive="0""#,
                r#"skipped="0" inconclusive="1""#,
            );
        assert_eq!(
            assess(&inconclusive, None).unwrap().summary,
            "1 passed · 1 deferred"
        );
    }
    #[test]
    fn never_hide_a_failure_or_an_unexplained_skip() {
        for reason in [
            "",
            "TODO",
            "Ignored",
            "bug: requires another player",
            "multiplayer regression",
            "Need to fix GPU crash",
            "missing replay.json",
            "No working gameplay",
            "Flaky on this platform",
        ] {
            let xml = PEER.replace("Requires the opt-in independent process runner.", reason);
            assert!(assess(&xml, None).is_err(), "{reason}");
        }
        for xml in [
            PEER.replace("Skipped:Ignored", "Failed"),
            PEER.replace(r#"result="Skipped""#, r#"result="Failed""#),
            PEER.replace(r#"asserts="0""#, r#"asserts="1""#),
            PEER.replace("label=\"Ignored\"", "label=\"Invalid\""),
            PEER.replace("skipped=\"1\"", "skipped=\"0\""),
            PEER.replace("total=\"2\"", "total=\"1\""),
            PEER.replace("failed=\"0\"", "failed=\"1\""),
            PEER.replace("</test-run>", "<failure/></test-run>"),
            PEER.replace("</test-run>", r#"<test-suite result="Failed"/></test-run>"#),
            PEER.replace("passed=\"1\"", "passed=\"2\""),
        ] {
            assert!(assess(&xml, None).is_err(), "{xml}");
        }
    }
    #[test]
    fn displayed_passes_cannot_override_execution_or_method_identity() {
        let named = |s: &str| BTreeSet::from([s.to_owned()]);
        let alias = r#"<test-run><test-case name="Required" fullname="Game.Required" classname="Game" methodname="Other" result="Passed"/></test-run>"#;
        assert!(require_named(alias, Some(&named("Required"))).is_err());
        assert!(require_named(alias, Some(&named("Game.Required"))).is_err());
        assert!(require_named(alias, Some(&named("Game.Other"))).is_ok());
        let multiple = r#"<test-run><test-case name="Case(1.5)" fullname="Game.Case(1.5)" classname="Game" methodname="Case" result="Passed"/><test-case name="Case(2.5)" fullname="Game.Case(2.5)" classname="Game" methodname="Case" result="Skipped"/></test-run>"#;
        assert!(require_named(multiple, Some(&named("Game.Case(1.5)"))).is_ok());
        assert!(require_named(multiple, Some(&named("Game.Case"))).is_err());
        for attr in [
            r#"executed="False""#,
            r#"label="Invalid""#,
            r#"label="Ignored""#,
            r#"label="Skipped""#,
            r#"label="Inconclusive""#,
            r#"runstate="NotRunnable""#,
        ] {
            let xml = PEER.replace(r#"name="Local""#, &format!(r#"name="Local" {attr}"#));
            assert!(assess(&xml, None).is_err());
            assert!(require_named(&xml, None).is_err());
        }
    }

    #[test]
    fn release_never_uses_skips_ambiguous_names_or_display_name_spoofing() {
        let named = |s: &str| BTreeSet::from([s.to_owned()]);
        assert!(require_named(PEER, Some(&named("Local"))).is_ok());
        assert!(require_named(PEER, Some(&named("Game.Peer")))
            .unwrap_err()
            .to_string()
            .contains("Skipped"));
        let ambiguous = r#"<test-run><test-case fullname="A.Case" methodname="Case" classname="A" result="Passed"/><test-case name="Other.Case" fullname="B.Case" methodname="Case" classname="B" result="Passed"/></test-run>"#;
        assert!(require_named(ambiguous, Some(&named("Case"))).is_err());
        assert!(require_named(ambiguous, Some(&named("B.Case"))).is_ok());
        assert!(require_named(ambiguous, Some(&named("Other.Case"))).is_err());
        let skipped = PEER.replace("Passed", "Skipped");
        assert!(require_named(&skipped, None).is_err());
    }

    #[test]
    fn duplicate_or_anonymous_cases_cannot_inflate_a_passing_run() {
        let first = r#"<test-case id="1-2" fullname="Game.Case(1)" methodname="Case" result="Passed"/>"#;
        let run = |entries: &str| {
            format!(r#"<test-run total="2" passed="2" failed="0" skipped="0" inconclusive="0" result="Passed"><test-suite type="Assembly">{first}{entries}</test-suite></test-run>"#)
        };
        let required = BTreeSet::from(["Game.Case".to_owned()]);
        for (xml, reason) in [
            (run(first), "Duplicate or empty Unity runner ID"),
            (run(&first.replace("Game.Case(1)", "Game.Case(2)")), "Duplicate or empty Unity runner ID"),
            (run(&first.replace(r#"id="1-2" "#, "")), "Duplicate Unity test"),
            (run(r#"<test-case result="Passed"/>"#), "Missing Unity test identity"),
        ] {
            assert!(assess(&xml, None).unwrap_err().to_string().contains(reason));
            assert!(require_passes(&xml, Some(&required), false).unwrap_err().to_string().contains(reason));
        }
        for valid in [
            first.replace("1-2", "1-3").replace("Game.Case(1)", "Game.Case(2)"),
            first.replace("1-2", "1-3"), // NUnit may assign duplicate display names.
        ] {
            let xml = run(&valid);
            assert_eq!(assess(&xml, Some(&required)).unwrap().summary, "2 passed");
            assert!(require_passes(&xml, Some(&required), true).is_ok());
        }
    }

}
