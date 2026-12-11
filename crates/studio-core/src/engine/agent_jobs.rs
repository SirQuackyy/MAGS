//! Runs `studio-job:` backlog items queued by agents through the `studio_job` MCP tool
//! (see `crate::agent_jobs`). Each job calls the same Studio method the matching button in
//! the app calls, so humans and agents get identical behaviour.

use super::*;
use crate::agent_jobs::{AgentJob, JobKind};

fn summary(v: &impl serde::Serialize) -> String {
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.len() > 600 { format!("{}…", &s[..s.char_indices().nth(600).map(|(i, _)| i).unwrap_or(s.len())]) } else { s }
}

impl Studio {
    /// Execute a validated agent job. Returns the idea id when the job started a task
    /// (the backlog item then follows that idea), `None` when it finished in place.
    pub(crate) async fn run_agent_job(self: Arc<Self>, job: AgentJob) -> Result<Option<String>> {
        // re-validate: the backlog row may have been edited by hand
        let job = AgentJob::new(job.kind, job.args)?;
        let a = &job.args;
        let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_owned);
        self.log(Level::Info, "studio-job", format!("running {} {}", job.kind.id(), a));
        let done: String = match job.kind {
            JobKind::PlaytestReplayAll => summary(&self.clone().replay_playtests("agent job", None).await?),
            JobKind::PlaytestRegression => {
                let idea = self.make_regression_test(&s("name").unwrap_or_default())?;
                return Ok(Some(idea));
            }
            JobKind::AiPlaytest => summary(&self.clone().ai_playtest(s("goal").unwrap_or_default()).await?),
            JobKind::L10nTranslate => summary(&self.clone().l10n_translate_missing(None).await?),
            JobKind::L10nPseudo => format!("{} pseudo-localized strings", self.l10n_pseudo().await?),
            JobKind::GoldenRun => summary(&self.golden_run_project().await?),
            JobKind::Soak => {
                let mode = match s("mode").as_deref() {
                    Some("idle") => crate::soak::SoakMode::Idle,
                    Some("replay") => crate::soak::SoakMode::Replay,
                    Some("ai") => crate::soak::SoakMode::Ai,
                    _ => crate::soak::SoakMode::Random,
                };
                let opts = crate::soak::SoakOptions {
                    mode,
                    scene: s("scene"),
                    duration_min: a.get("minutes").and_then(Value::as_u64).unwrap_or(30) as u32,
                    replay: s("replay"),
                    ..Default::default()
                };
                format!("soak run {}", self.clone().soak_start(opts.validated()?).await?)
            }
            JobKind::DevlogDraft => {
                fn parse<T: serde::de::DeserializeOwned + Default>(a: &Value, k: &str) -> Result<T> {
                    Ok(a.get(k).cloned().map(serde_json::from_value).transpose()?.unwrap_or_default())
                }
                let opts = crate::devlog::DevlogOptions {
                    tone: parse(a, "tone")?,
                    audience: parse(a, "audience")?,
                    length: parse(a, "length")?,
                    focus: s("focus"),
                    ..Default::default()
                };
                let quick = a.get("quick").and_then(Value::as_bool).unwrap_or(false);
                format!("devlog draft {}", self.clone().devlog_generate(opts, quick).await?)
            }
            JobKind::GddCheck => summary(&self.clone().gdd_check_consistency().await?),
            JobKind::ConventionsDistill => match self.clone().kb_distill_conventions().await? {
                Some(id) => format!("conventions proposal #{id} waits on the Knowledge tab"),
                None => "no convention changes proposed".into(),
            },
            JobKind::Build => {
                let target = crate::build_targets::BuildTarget::parse(&s("target").unwrap_or_default()).context("unknown build target")?;
                let dev = a.get("development").and_then(Value::as_bool).unwrap_or(true);
                let out = self.clone().build_for_target(None, target, dev, None).await?;
                format!("built {} → {}", target.id(), out.display())
            }
            JobKind::TutorialTestAi => summary(&self.clone().tutorial_test_ai().await?),
        };
        self.log(Level::Info, "studio-job", format!("{} finished: {done}", job.kind.id()));
        Ok(None)
    }
}

