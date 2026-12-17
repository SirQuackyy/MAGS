//! Shared Unity result policy for task delivery, repair previews and final evidence.
//! A deferred case must be present in the runner's XML. A missing test, a
//! generic ignore, an assertion failure or a worker's notes cannot grant it.
use anyhow::{bail, ensure, Context, Result};
use roxmltree::Node;
use std::collections::BTreeSet;

#[derive(Debug)]
pub(in crate::engine) struct Assessment {
    pub(in crate::engine) summary: String,
    pub(in crate::engine) deferred: Vec<String>,
}

fn matches_name(case: Node<'_, '_>, test: &str) -> bool {
    ["name", "fullname", "methodname"]
        .iter()
        .any(|k| case.attribute(*k) == Some(test))
        || test.rsplit_once('.').is_some_and(|(class, method)| {
            case.attribute("classname") == Some(class)
                && case.attribute("methodname") == Some(method)
        })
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
    let cases: Vec<_> = root
        .descendants()
        .filter(|n| n.has_tag_name("test-case"))
        .collect();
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
    const PEER: &str = r#"<test-run total="2" passed="1" failed="0" skipped="1" inconclusive="0" result="Skipped:Ignored"><test-case name="Local" result="Passed"/><test-case fullname="Game.Peer" result="Skipped" label="Ignored" asserts="0"><reason><message><![CDATA[Requires the opt-in independent process runner.]]></message></reason></test-case></test-run>"#;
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
}
