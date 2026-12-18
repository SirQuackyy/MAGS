//! Recognize a completed Unity failure without treating an interruption as evidence.
use super::*;
use regex::Regex;
use std::fmt;

const TEST_FAILURE_EXIT: &str =
    "Test run completed. Exiting with code 2 (Failed). One or more tests failed.";

#[derive(Debug)]
pub(crate) struct RecordedFailure {
    pub(super) log: String,
    pub(super) xml: Option<String>,
    pub(super) diagnostic: String,
}

impl RecordedFailure {
    pub(crate) fn new(log: String, xml: Option<String>, diagnostic: String) -> Self {
        Self {
            log,
            xml,
            diagnostic,
        }
    }
}

impl fmt::Display for RecordedFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Unity recorded a verified failing stage")
    }
}

impl std::error::Error for RecordedFailure {}

pub(crate) fn diagnostic(
    log: &str,
    stage: &str,
    xml: Option<&str>,
    required: Option<&BTreeSet<String>>,
) -> Result<String> {
    let lines: Vec<_> = log.lines().collect();
    ensure!(
        !lines.contains(&"Exiting batchmode successfully now!"),
        "Unity recorded a successful batch exit"
    );
    let exits: Vec<_> = lines
        .iter()
        .copied()
        .filter(|line| line.starts_with("Test run completed. Exiting with code "))
        .collect();
    if stage == "Compile" {
        ensure!(
            xml.is_none()
                && required.is_none_or(|names| names.is_empty())
                && exits.is_empty()
                && lines.contains(&"Scripts have compiler errors."),
            "Unity did not record a compiler failure"
        );
        let format = Regex::new(
            r"^((?:Assets|Packages)/[^():\r\n]+\.cs)\(([0-9]+),([0-9]+)\): error (CS[0-9]{4,6}):",
        )?;
        let mut errors = BTreeSet::new();
        for line in lines {
            let normal = line.replace('\\', "/");
            if let Some(hit) = format.captures(&normal) {
                let source = &hit[1];
                if source.chars().any(char::is_control)
                    || source.split('/').any(|part| matches!(part, "" | "." | ".."))
                {
                    continue;
                }
                let (Ok(line), Ok(column)) = (hit[2].parse::<i32>(), hit[3].parse::<i32>()) else {
                    continue;
                };
                if line > 0 && column > 0 {
                    errors.insert((source.to_owned(), line, column, hit[4].to_owned()));
                }
            }
        }
        ensure!(!errors.is_empty() && errors.len() <= 256, "Missing bounded Unity compiler diagnostics");
        return planning::digest(&("unity-compiler-errors-v1", errors));
    }

    ensure!(
        matches!(stage, "EditMode" | "PlayMode")
            && exits == [TEST_FAILURE_EXIT]
            && !log.contains("error CS")
            && !log.contains("Scripts have compiler errors"),
        "Unity did not complete the requested failing test stage"
    );
    let platforms: Vec<_> = lines
        .windows(2)
        .filter(|pair| pair[0] == "-testPlatform")
        .map(|pair| pair[1])
        .collect();
    ensure!(
        lines.contains(&"-runTests") && !platforms.is_empty() && platforms.iter().all(|name| *name == stage),
        "Unity did not record the required test platform"
    );
    let xml = xml.context("Missing failed Unity test results")?.trim_start_matches('\u{feff}');
    ensure!(!xml.contains("<!DOCTYPE") && !xml.contains("<!ENTITY"), "Unexpected Unity XML declaration");
    let doc = roxmltree::Document::parse(xml)?;
    let root = doc.root_element();
    let cases: Vec<_> = root.descendants().filter(|node| node.has_tag_name("test-case")).collect();
    let mut names = BTreeSet::new();
    let mut failures = BTreeSet::new();
    let mut passed = 0;
    for case in &cases {
        match case.attribute("result") {
            Some("Passed") => passed += 1,
            Some("Failed") => {
                let name = case.attribute("fullname").context("Missing failed test name")?;
                ensure!(
                    !name.is_empty() && name.chars().count() <= 1024
                        && case.children().any(|child| child.has_tag_name("failure"))
                        && failures.insert(name),
                    "Missing or duplicate failed Unity test result"
                );
            }
            _ => bail!("Unity test results include cases without a verdict"),
        }
        for field in ["name", "fullname", "methodname"] {
            if let Some(name) = case.attribute(field) {
                names.insert(name.to_owned());
            }
        }
        if let (Some(class), Some(method)) = (case.attribute("classname"), case.attribute("methodname")) {
            if !class.is_empty() && !method.is_empty() {
                names.insert(format!("{class}.{method}"));
            }
        }
    }
    let counts = [("total", cases.len()), ("passed", passed), ("failed", failures.len()), ("skipped", 0), ("inconclusive", 0)];
    ensure!(
        root.has_tag_name("test-run")
            && matches!(root.attribute("result"), Some("Failed" | "Failed(Child)"))
            && !failures.is_empty() && failures.len() <= 256
            && counts.iter().all(|(field,count)| root.attribute(*field) == Some(count.to_string().as_str()))
            && root.attribute("testcasecount").is_none_or(|n| n == cases.len().to_string())
            && required.is_none_or(|required| required.is_subset(&names)),
        "Unity failure results are incomplete or did not run the requested cases"
    );
    planning::digest(&("unity-test-failures-v1", stage, failures))
}
