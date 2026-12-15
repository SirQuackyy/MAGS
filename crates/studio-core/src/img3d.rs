//! Image → 3D jobs (`model_from_image`): the stage machine shared by the MCP tool, which
//! drives it, and the Asset Forge panel, which shows it. A job lives in db `meta` under
//! `img3d:<idea>:<job>` as JSON, so both processes see the same progress without a socket.
//!
//! Also the pure budget / scale / naming math and the monthly paid-generation spend guard.

use crate::db::Db;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const META_PREFIX: &str = "img3d:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Upload,
    Generate,
    Download,
    PostProcess,
    Audit,
    Thumbnails,
    Submit,
}

pub const STAGES: &[Stage] = &[Stage::Upload, Stage::Generate, Stage::Download, Stage::PostProcess, Stage::Audit, Stage::Thumbnails, Stage::Submit];

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Upload => "Upload image",
            Stage::Generate => "Generate (Tripo)",
            Stage::Download => "Download model",
            Stage::PostProcess => "Clean up in Blender",
            Stage::Audit => "Budget & style checks",
            Stage::Thumbnails => "Turntable",
            Stage::Submit => "Send to review",
        }
    }

    /// Share of the overall progress bar (generation dominates wall time).
    pub fn weight(self) -> f32 {
        match self {
            Stage::Upload => 0.03,
            Stage::Generate => 0.6,
            Stage::Download => 0.05,
            Stage::PostProcess => 0.2,
            Stage::Audit => 0.05,
            Stage::Thumbnails => 0.05,
            Stage::Submit => 0.02,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum StageState {
    Pending,
    Running,
    Done,
    Skipped,
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageRecord {
    pub stage: Stage,
    #[serde(flatten)]
    pub state: StageState,
    pub started_ms: Option<i64>,
    pub ended_ms: Option<i64>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JobOutputs {
    /// Raw provider result (worktree-relative).
    pub raw: Option<String>,
    /// Cleaned, Unity-ready model.
    pub model: Option<String>,
    pub textures: Vec<String>,
    pub report: Option<Value>,
    pub thumbnails: Vec<String>,
    /// Provider's own render of the result.
    pub preview_image: Option<String>,
    pub provenance: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub idea: String,
    pub name: String,
    /// The source image as given (worktree-relative or a studio reference path).
    pub image: String,
    pub created_ms: i64,
    pub stages: Vec<StageRecord>,
    /// Provider task progress 0..100.
    pub provider_progress: u32,
    pub task_id: Option<String>,
    pub outputs: JobOutputs,
    pub cost_usd: Option<f64>,
    pub review_id: Option<i64>,
    /// The options the job ran with (for "run again").
    pub options: Value,
}

impl Job {
    pub fn new(id: &str, idea: &str, name: &str, image: &str, options: Value, submit: bool, now_ms: i64) -> Self {
        let stages = STAGES
            .iter()
            .map(|s| StageRecord {
                stage: *s,
                state: if *s == Stage::Submit && !submit { StageState::Skipped } else { StageState::Pending },
                started_ms: None,
                ended_ms: None,
                detail: None,
            })
            .collect();
        Self { id: id.into(), idea: idea.into(), name: name.into(), image: image.into(), created_ms: now_ms, stages, provider_progress: 0, task_id: None, outputs: JobOutputs::default(), cost_usd: None, review_id: None, options }
    }

    pub fn key(&self) -> String {
        format!("{META_PREFIX}{}:{}", self.idea, self.id)
    }

    fn rec(&mut self, s: Stage) -> &mut StageRecord {
        self.stages.iter_mut().find(|r| r.stage == s).expect("every stage is present")
    }

    pub fn state(&self, s: Stage) -> &StageState {
        &self.stages.iter().find(|r| r.stage == s).expect("every stage is present").state
    }

    /// Start a stage; every earlier stage must be done or skipped, and nothing may have failed.
    pub fn start(&mut self, s: Stage, now_ms: i64) -> Result<()> {
        if self.failed().is_some() {
            bail!("job {} already failed", self.id);
        }
        for r in &self.stages {
            if r.stage == s {
                break;
            }
            if !matches!(r.state, StageState::Done | StageState::Skipped) {
                bail!("cannot start {:?} before {:?} is done", s, r.stage);
            }
        }
        let r = self.rec(s);
        match r.state {
            StageState::Pending => {
                r.state = StageState::Running;
                r.started_ms = Some(now_ms);
                Ok(())
            }
            ref other => bail!("{s:?} is {other:?}, not pending"),
        }
    }

    pub fn finish(&mut self, s: Stage, detail: Option<String>, now_ms: i64) -> Result<()> {
        let r = self.rec(s);
        if r.state != StageState::Running {
            bail!("{s:?} is not running");
        }
        r.state = StageState::Done;
        r.ended_ms = Some(now_ms);
        r.detail = detail;
        if s == Stage::Generate {
            self.provider_progress = 100;
        }
        Ok(())
    }

    pub fn skip(&mut self, s: Stage, why: &str) {
        let r = self.rec(s);
        if matches!(r.state, StageState::Pending) {
            r.state = StageState::Skipped;
            r.detail = Some(why.into());
        }
    }

    /// Mark the running (or given) stage failed; later stages stay pending.
    pub fn fail(&mut self, s: Stage, message: &str, now_ms: i64) {
        let r = self.rec(s);
        r.state = StageState::Failed { message: message.chars().take(600).collect() };
        r.ended_ms = Some(now_ms);
    }

    pub fn failed(&self) -> Option<(Stage, &str)> {
        self.stages.iter().find_map(|r| match &r.state {
            StageState::Failed { message } => Some((r.stage, message.as_str())),
            _ => None,
        })
    }

    pub fn current(&self) -> Option<Stage> {
        self.stages.iter().find(|r| matches!(r.state, StageState::Running | StageState::Pending)).map(|r| r.stage)
    }

    pub fn is_finished(&self) -> bool {
        self.failed().is_none() && self.stages.iter().all(|r| matches!(r.state, StageState::Done | StageState::Skipped))
    }

    /// 0..1 for the progress bar (the running Generate stage counts its provider progress).
    pub fn progress(&self) -> f32 {
        let total: f32 = self.stages.iter().filter(|r| r.state != StageState::Skipped).map(|r| r.stage.weight()).sum();
        if total <= 0.0 {
            return 1.0;
        }
        let done: f32 = self
            .stages
            .iter()
            .map(|r| match r.state {
                StageState::Done => r.stage.weight(),
                StageState::Running if r.stage == Stage::Generate => r.stage.weight() * self.provider_progress.min(100) as f32 / 100.0,
                StageState::Running => r.stage.weight() * 0.5,
                _ => 0.0,
            })
            .sum();
        (done / total).clamp(0.0, 1.0)
    }

    /// One-line status for lists and `report_progress`.
    pub fn summary(&self) -> String {
        if let Some((s, m)) = self.failed() {
            return format!("{} — failed at {}: {m}", self.name, s.label());
        }
        if self.is_finished() {
            return format!("{} — ready{}", self.name, self.cost_usd.map(|c| format!(" (Tripo ${c:.2})")).unwrap_or_default());
        }
        match self.current() {
            Some(Stage::Generate) => format!("{} — {} {}%", self.name, Stage::Generate.label(), self.provider_progress),
            Some(s) => format!("{} — {}", self.name, s.label()),
            None => self.name.clone(),
        }
    }
}

pub fn save(db: &Db, job: &Job) -> Result<()> {
    db.meta_set(&job.key(), &serde_json::to_string(job)?)
}

/// All jobs, newest first.
pub fn load_all(db: &Db) -> Result<Vec<Job>> {
    let mut v: Vec<Job> = db.meta_prefixed(META_PREFIX)?.into_iter().filter_map(|(_, j)| serde_json::from_str(&j).ok()).collect();
    v.sort_by_key(|j| std::cmp::Reverse(j.created_ms));
    Ok(v)
}

pub fn delete(db: &Db, job: &Job) -> Result<()> {
    db.meta_delete(&job.key())
}

// ----------------------------------------------------------------------------- math

/// Uniform scale that makes a model `current_h` tall measure `target_h` metres.
pub fn scale_to_height(current_h: f64, target_h: f64) -> Result<f64> {
    if !(0.01..=500.0).contains(&target_h) {
        bail!("target height must be 0.01..500 m (got {target_h})");
    }
    if current_h <= 1e-6 || !current_h.is_finite() {
        bail!("the model has no height to scale");
    }
    Ok(target_h / current_h)
}

/// Decimate ratio to reach `budget` triangles (1.0 when already under; never below 1 %).
pub fn decimate_ratio(current_tris: u64, budget: u64) -> f64 {
    if budget == 0 || current_tris <= budget {
        return 1.0;
    }
    (budget as f64 / current_tris as f64).clamp(0.01, 1.0)
}

/// Default triangle budgets by asset kind (matches the audit tiers).
pub fn tri_budget(kind: &str) -> u64 {
    match kind {
        "character" => 20_000,
        "hero" => 50_000,
        "environment" | "env" => 10_000,
        _ => 3_000,
    }
}

/// Provider face limit to request for a final budget: ask for headroom (Tripo meshes are
/// cleaned and decimated afterwards) but stay within the documented H-series range.
pub fn provider_face_limit(budget: u64, smart_low_poly: bool) -> u32 {
    if smart_low_poly {
        return budget.clamp(500, 20_000) as u32;
    }
    (budget.saturating_mul(4)).clamp(20_000, 1_500_000) as u32
}

/// `"rusty lantern"` → `SM_RustyLantern` (Unity static-mesh naming).
pub fn mesh_asset_name(name: &str) -> String {
    let name = if name.len() > 3 && name.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("sm_")) { &name[3..] } else { name };
    let pascal: String = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect();
    format!("SM_{}", if pascal.is_empty() { "Generated".into() } else { pascal.chars().take(48).collect::<String>() })
}

// -------------------------------------------------------------------- spend guard

/// `YYYY-MM` (UTC) for a unix-ms timestamp.
pub fn month_key(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}")
}

fn spend_key(provider: &str, ms: i64) -> String {
    format!("paid-spend:{provider}:{}", month_key(ms))
}

/// USD recorded for `provider` this month.
pub fn month_spend(db: &Db, provider: &str, now_ms: i64) -> f64 {
    db.meta_get(&spend_key(provider, now_ms)).ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(0.0)
}

pub fn add_spend(db: &Db, provider: &str, usd: f64, now_ms: i64) -> Result<f64> {
    let total = month_spend(db, provider, now_ms) + usd.max(0.0);
    db.meta_set(&spend_key(provider, now_ms), &format!("{total:.4}"))?;
    Ok(total)
}

/// `Err` when a monthly cap (`[generation] <provider>_monthly_usd_cap` in project.toml) is reached.
pub fn check_cap(cap: Option<f64>, spent: f64) -> Result<()> {
    match cap {
        Some(c) if spent >= c => bail!("this month's paid-generation cap is reached (${spent:.2} of ${c:.2}; raise `[generation]` in .gamedev-agent/project.toml)"),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GenerationSettings {
    /// Monthly USD cap for Tripo image → 3D (None = no cap).
    pub tripo_monthly_usd_cap: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_machine() {
        let mut j = Job::new("j1", "idea-1", "Lantern", "Docs/ref.png", serde_json::json!({}), true, 0);
        assert_eq!(j.current(), Some(Stage::Upload));
        assert!(j.start(Stage::Generate, 1).is_err(), "upload first");
        j.start(Stage::Upload, 1).unwrap();
        assert!(j.start(Stage::Upload, 1).is_err(), "already running");
        j.finish(Stage::Upload, Some("file_abc".into()), 2).unwrap();
        j.start(Stage::Generate, 3).unwrap();
        j.provider_progress = 50;
        let p = j.progress();
        assert!(p > 0.3 && p < 0.4, "{p}");
        j.finish(Stage::Generate, None, 4).unwrap();
        for s in [Stage::Download, Stage::PostProcess, Stage::Audit, Stage::Thumbnails, Stage::Submit] {
            j.start(s, 5).unwrap();
            j.finish(s, None, 6).unwrap();
        }
        assert!(j.is_finished());
        assert!((j.progress() - 1.0).abs() < 1e-6);
        assert!(j.summary().contains("ready"));
        // failure stops the machine and is reported
        let mut f = Job::new("j2", "idea-1", "Crate", "x.png", serde_json::json!({}), false, 0);
        assert_eq!(f.state(Stage::Submit), &StageState::Skipped);
        f.start(Stage::Upload, 1).unwrap();
        f.fail(Stage::Upload, "HTTP 401", 2);
        assert_eq!(f.failed().map(|(s, _)| s), Some(Stage::Upload));
        assert!(f.start(Stage::Generate, 3).is_err());
        assert!(f.summary().contains("failed at Upload image: HTTP 401"));
        assert!(!f.is_finished());
        // serde round trip (meta storage)
        let back: Job = serde_json::from_str(&serde_json::to_string(&j).unwrap()).unwrap();
        assert_eq!(back, j);
    }

    #[test]
    fn persistence_in_meta() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::open(&d.path().join("s.db")).unwrap();
        let a = Job::new("a", "idea-1", "A", "a.png", serde_json::json!({}), true, 10);
        let b = Job::new("b", "idea-2", "B", "b.png", serde_json::json!({}), true, 20);
        save(&db, &a).unwrap();
        save(&db, &b).unwrap();
        let all = load_all(&db).unwrap();
        assert_eq!(all.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["b", "a"], "newest first");
        delete(&db, &a).unwrap();
        assert_eq!(load_all(&db).unwrap().len(), 1);
    }

    #[test]
    fn budget_scale_and_naming() {
        assert!((scale_to_height(2.0, 1.0).unwrap() - 0.5).abs() < 1e-9);
        assert!(scale_to_height(0.0, 1.0).is_err() && scale_to_height(1.0, 0.0).is_err());
        assert_eq!(decimate_ratio(2_000, 3_000), 1.0);
        assert!((decimate_ratio(30_000, 3_000) - 0.1).abs() < 1e-9);
        assert_eq!(decimate_ratio(10_000_000, 3_000), 0.01, "never below 1 %");
        assert_eq!(tri_budget("character"), 20_000);
        assert_eq!(tri_budget("prop"), 3_000);
        assert_eq!(provider_face_limit(3_000, false), 20_000, "docs: keep H3 ≥ 20k");
        assert_eq!(provider_face_limit(50_000, false), 200_000);
        assert_eq!(provider_face_limit(3_000, true), 3_000);
        assert_eq!(provider_face_limit(100, true), 500);
        assert_eq!(mesh_asset_name("🪴 fern"), "SM_Fern");
        assert_eq!(mesh_asset_name("A木 door"), "SM_ADoor");
        assert_eq!(mesh_asset_name("rusty lantern"), "SM_RustyLantern");
        assert_eq!(mesh_asset_name("SM_Crate"), "SM_Crate");
        assert_eq!(mesh_asset_name("SMG rifle"), "SM_SMGRifle");
        assert_eq!(mesh_asset_name("!!"), "SM_Generated");
    }

    #[test]
    fn spend_guard() {
        assert_eq!(month_key(0), "1970-01");
        assert_eq!(month_key(1_796_985_386_000), "2026-12");
        let d = tempfile::tempdir().unwrap();
        let db = Db::open(&d.path().join("s.db")).unwrap();
        let now = 1_796_985_386_000;
        assert_eq!(month_spend(&db, "tripo", now), 0.0);
        add_spend(&db, "tripo", 0.30, now).unwrap();
        let t = add_spend(&db, "tripo", 0.45, now).unwrap();
        assert!((t - 0.75).abs() < 1e-6);
        assert!(check_cap(Some(1.0), t).is_ok());
        assert!(check_cap(Some(0.75), t).is_err());
        assert!(check_cap(None, 1e9).is_ok());
        assert_eq!(month_spend(&db, "tripo", now + 40 * 86_400_000), 0.0, "a new month starts at zero");
    }
}
