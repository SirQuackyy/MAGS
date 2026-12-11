//! Studio jobs agents can queue (`studio_job` MCP tool). The MCP server runs in a separate
//! process and cannot drive the engine, so a job is a backlog item whose first line is
//! `studio-job: <kind> <json args>`; the engine runs it when the autopilot or the user runs
//! that item (see `engine/agent_jobs.rs`). Every job is local, bounded and non-destructive —
//! publishing, merges, GitHub writes and other human-only actions are not jobs.

use crate::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const PREFIX: &str = "studio-job:";

/// Longest soak an agent may queue (the Soak tab allows up to 12 h for humans).
pub const MAX_AGENT_SOAK_MIN: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobKind {
    /// Replay every recorded playtest; failures become backlog bugs.
    PlaytestReplayAll,
    /// QA quick task that turns one recording into a regression test.
    PlaytestRegression,
    /// One AI playtest session (bounded by the project's `[ai_playtest]` caps).
    AiPlaytest,
    /// Translate missing strings for the configured locales (results wait in the review queue).
    L10nTranslate,
    /// Generate the pseudo-locale for overflow testing.
    L10nPseudo,
    /// Capture + compare all golden-image views (baseline acceptance stays human).
    GoldenRun,
    /// A bounded soak test session.
    Soak,
    /// Draft this week's devlog (draft only — posting is always manual).
    DevlogDraft,
    /// GDD ↔ implementation consistency check (findings wait for the user).
    GddCheck,
    /// Propose an updated Docs/CONVENTIONS.md (the user accepts or rejects the diff).
    ConventionsDistill,
    /// Local player build for a target.
    Build,
    /// AI "new player" run of the tutorial with a per-step funnel.
    TutorialTestAi,
}

impl JobKind {
    pub const ALL: [JobKind; 12] = [
        JobKind::PlaytestReplayAll,
        JobKind::PlaytestRegression,
        JobKind::AiPlaytest,
        JobKind::L10nTranslate,
        JobKind::L10nPseudo,
        JobKind::GoldenRun,
        JobKind::Soak,
        JobKind::DevlogDraft,
        JobKind::GddCheck,
        JobKind::ConventionsDistill,
        JobKind::Build,
        JobKind::TutorialTestAi,
    ];

    pub fn id(self) -> &'static str {
        match self {
            JobKind::PlaytestReplayAll => "playtest-replay-all",
            JobKind::PlaytestRegression => "playtest-regression",
            JobKind::AiPlaytest => "ai-playtest",
            JobKind::L10nTranslate => "l10n-translate",
            JobKind::L10nPseudo => "l10n-pseudo",
            JobKind::GoldenRun => "golden-run",
            JobKind::Soak => "soak",
            JobKind::DevlogDraft => "devlog-draft",
            JobKind::GddCheck => "gdd-check",
            JobKind::ConventionsDistill => "conventions-distill",
            JobKind::Build => "build",
            JobKind::TutorialTestAi => "tutorial-test-ai",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == s.trim())
    }

    pub fn describe(self) -> &'static str {
        match self {
            JobKind::PlaytestReplayAll => "replay every recorded playtest (Tests/Replays); each failure becomes a backlog bug",
            JobKind::PlaytestRegression => "QA quick task: turn recording `name` into a Play Mode regression test",
            JobKind::AiPlaytest => "one AI playtest session toward `goal` (project step/time caps apply); bugs go to the backlog",
            JobKind::L10nTranslate => "translate missing strings for the configured locales; results wait in the review queue",
            JobKind::L10nPseudo => "regenerate the pseudo-locale (accented, +30 % length) for overflow testing",
            JobKind::GoldenRun => "capture and compare every golden-image view; new baselines still need the user",
            JobKind::Soak => "soak test for `minutes` (≤ 60) in `mode` random|idle|replay|ai; findings become bugs",
            JobKind::DevlogDraft => "draft a devlog for this week into Docs/Devlog (`tone`, `audience`, `length`, `quick`); never posted",
            JobKind::GddCheck => "check Docs/GDD.md against the implementation; findings wait for the user",
            JobKind::ConventionsDistill => "propose an updated Docs/CONVENTIONS.md from recent merges (the user accepts or rejects)",
            JobKind::Build => "local player build for `target` (windows64|macos|linux64|android|ios|webgl), `development` flag",
            JobKind::TutorialTestAi => "AI new-player run of the generated tutorial with a per-step funnel; slow steps become backlog items",
        }
    }

    /// Roles that may queue this job.
    pub fn roles(self) -> &'static [Role] {
        use Role::*;
        match self {
            JobKind::PlaytestReplayAll => &[QaTelemetry, Orchestrator],
            JobKind::PlaytestRegression => &[QaTelemetry],
            JobKind::AiPlaytest => &[QaTelemetry, Orchestrator],
            JobKind::L10nTranslate => &[UiDesign2d, QaTelemetry, Orchestrator],
            JobKind::L10nPseudo => &[UiDesign2d, QaTelemetry],
            JobKind::GoldenRun => &[QaTelemetry],
            JobKind::Soak => &[QaTelemetry],
            JobKind::DevlogDraft => &[Orchestrator, IdeationGeneralist],
            JobKind::GddCheck => &[Orchestrator, IdeationGeneralist],
            JobKind::ConventionsDistill => &[Orchestrator],
            JobKind::Build => &[UnitySystems, QaTelemetry, Orchestrator],
            JobKind::TutorialTestAi => &[QaTelemetry, UiDesign2d],
        }
    }
}

/// A validated job.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentJob {
    pub kind: JobKind,
    pub args: Value,
}

fn str_arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn one_of(a: &Value, k: &str, allowed: &[&str]) -> Result<()> {
    if let Some(v) = a.get(k) {
        let s = v.as_str().with_context(|| format!("`{k}` must be a string"))?;
        if !allowed.contains(&s) {
            bail!("`{k}` must be one of {allowed:?} (got `{s}`)");
        }
    }
    Ok(())
}

fn only_keys(a: &Value, keys: &[&str]) -> Result<()> {
    if let Some(o) = a.as_object() {
        for k in o.keys() {
            if !keys.contains(&k.as_str()) {
                bail!("unknown argument `{k}` (allowed: {keys:?})");
            }
        }
        Ok(())
    } else if a.is_null() {
        Ok(())
    } else {
        bail!("arguments must be an object")
    }
}

impl AgentJob {
    /// Validate `args` for `kind` (also re-run by the engine before executing).
    pub fn new(kind: JobKind, args: Value) -> Result<Self> {
        let args = if args.is_null() { json!({}) } else { args };
        match kind {
            JobKind::PlaytestReplayAll | JobKind::L10nPseudo | JobKind::GoldenRun | JobKind::GddCheck | JobKind::ConventionsDistill | JobKind::TutorialTestAi => {
                only_keys(&args, &[])?;
            }
            JobKind::PlaytestRegression => {
                only_keys(&args, &["name"])?;
                let n = str_arg(&args, "name").context("`name` (the recording under Tests/Replays) is required")?;
                if n.contains(['/', '\\']) || n.contains("..") || n.len() > 120 {
                    bail!("`name` must be a recording folder name");
                }
            }
            JobKind::AiPlaytest => {
                only_keys(&args, &["goal"])?;
                let g = str_arg(&args, "goal").context("`goal` is required")?;
                if g.len() > 600 {
                    bail!("`goal` is limited to 600 characters");
                }
            }
            JobKind::L10nTranslate => only_keys(&args, &[])?,
            JobKind::Soak => {
                only_keys(&args, &["mode", "minutes", "replay", "scene"])?;
                one_of(&args, "mode", &["random", "idle", "replay", "ai"])?;
                let m = args.get("minutes").and_then(Value::as_u64).unwrap_or(30);
                if !(1..=MAX_AGENT_SOAK_MIN as u64).contains(&m) {
                    bail!("`minutes` must be 1…{MAX_AGENT_SOAK_MIN} (longer soaks are started by the user on the Soak tab)");
                }
                if args.get("mode").and_then(Value::as_str) == Some("replay") && str_arg(&args, "replay").is_none() {
                    bail!("mode `replay` needs `replay` (a recording name)");
                }
            }
            JobKind::DevlogDraft => {
                only_keys(&args, &["tone", "audience", "length", "focus", "quick"])?;
                one_of(&args, "tone", &["casual", "technical", "patch-notes"])?;
                one_of(&args, "audience", &["players", "developers"])?;
                one_of(&args, "length", &["short", "medium", "long"])?;
                if str_arg(&args, "focus").is_some_and(|f| f.len() > 200) {
                    bail!("`focus` is limited to 200 characters");
                }
            }
            JobKind::Build => {
                only_keys(&args, &["target", "development"])?;
                let t = str_arg(&args, "target").context("`target` is required")?;
                if crate::build_targets::BuildTarget::parse(t).is_none() {
                    bail!("unknown build target `{t}`");
                }
            }
        }
        Ok(Self { kind, args })
    }

    /// First line of the backlog prompt.
    pub fn marker(&self) -> String {
        if self.args.as_object().is_some_and(|o| o.is_empty()) {
            format!("{PREFIX} {}", self.kind.id())
        } else {
            format!("{PREFIX} {} {}", self.kind.id(), self.args)
        }
    }

    /// Backlog prompt: the marker plus a human-readable line and who asked.
    pub fn backlog_prompt(&self, by: Role, note: Option<&str>) -> String {
        let mut p = format!("{}\n{} (queued by the {} agent)", self.marker(), self.kind.describe(), by.display_name());
        if let Some(n) = note.map(str::trim).filter(|n| !n.is_empty()) {
            p += &format!("\nWhy: {}", n.chars().take(400).collect::<String>());
        }
        p
    }
}

/// Parse a `studio-job:` first line (None when the prompt is not a job; Err when it is malformed).
pub fn parse_marker(prompt: &str) -> Option<Result<AgentJob>> {
    let first = prompt.lines().next()?.trim();
    let rest = first.strip_prefix(PREFIX)?.trim();
    Some((|| {
        let (kind, args) = match rest.split_once(char::is_whitespace) {
            Some((k, a)) => (k, serde_json::from_str::<Value>(a.trim()).context("job arguments are not valid JSON")?),
            None => (rest, json!({})),
        };
        let kind = JobKind::parse(kind).with_context(|| format!("unknown studio job `{kind}`"))?;
        AgentJob::new(kind, args)
    })())
}

pub fn is_job(prompt: &str) -> bool {
    prompt.trim_start().starts_with(PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_round_trip_and_validation() {
        let j = AgentJob::new(JobKind::Soak, json!({"mode": "random", "minutes": 20})).unwrap();
        let p = j.backlog_prompt(Role::QaTelemetry, Some("memory creep after level 3"));
        assert!(p.starts_with("studio-job: soak {"));
        assert!(is_job(&p));
        assert_eq!(parse_marker(&p).unwrap().unwrap(), j);
        let plain = AgentJob::new(JobKind::GoldenRun, Value::Null).unwrap();
        assert_eq!(plain.marker(), "studio-job: golden-run");
        assert_eq!(parse_marker(&plain.backlog_prompt(Role::QaTelemetry, None)).unwrap().unwrap().kind, JobKind::GoldenRun);
        assert!(parse_marker("add a jump").is_none());
        assert!(parse_marker("studio-job: publish {}").unwrap().is_err(), "publishing is never a job");
        assert!(AgentJob::new(JobKind::Soak, json!({"minutes": 600})).is_err(), "agents get bounded soaks");
        assert!(AgentJob::new(JobKind::Soak, json!({"mode": "build"})).is_err(), "player-build soaks are the user's");
        assert!(AgentJob::new(JobKind::PlaytestRegression, json!({"name": "../x"})).is_err());
        assert!(AgentJob::new(JobKind::Build, json!({"target": "xbox"})).is_err());
        assert!(AgentJob::new(JobKind::Build, json!({"target": "webgl", "development": true})).is_ok());
        assert!(AgentJob::new(JobKind::GoldenRun, json!({"accept": true})).is_err(), "no extra knobs");
        assert!(parse_marker("studio-job: soak {not json").unwrap().is_err());
    }

    #[test]
    fn every_kind_has_roles_and_round_trips() {
        for k in JobKind::ALL {
            assert_eq!(JobKind::parse(k.id()), Some(k));
            assert!(!k.roles().is_empty(), "{k:?}");
            assert!(!k.describe().is_empty());
        }
    }
}
