//! External model imports (`extmodels_import`, Asset Forge → External models): the stage machine
//! the MCP tool drives and the Asset Forge panel shows (db `meta` under `extimport:<idea>:<job>`,
//! like Image → 3D jobs), plus the per-source download rate limit.
//!
//! Stages: Resolve (model details from the source — the licence is read from the source, never
//! taken from the caller) → Licence (policy check against `[licenses] commercial`) → Download →
//! Unpack → Clean up (Blender `model_postprocess`) → Audit (budget + turntable) → Submit (Tier-2
//! review, optional).

use crate::db::Db;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const META_PREFIX: &str = "extimport:";
const RATE_PREFIX: &str = "extmodels:rate:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportStage {
    Resolve,
    License,
    Download,
    Unpack,
    PostProcess,
    Audit,
    Submit,
}

pub const IMPORT_STAGES: &[ImportStage] = &[ImportStage::Resolve, ImportStage::License, ImportStage::Download, ImportStage::Unpack, ImportStage::PostProcess, ImportStage::Audit, ImportStage::Submit];

impl ImportStage {
    pub fn label(self) -> &'static str {
        match self {
            ImportStage::Resolve => "Model details",
            ImportStage::License => "Licence check",
            ImportStage::Download => "Download",
            ImportStage::Unpack => "Unpack",
            ImportStage::PostProcess => "Clean up in Blender",
            ImportStage::Audit => "Budget check & turntable",
            ImportStage::Submit => "Send to review",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ImportState {
    Pending,
    Running,
    Done,
    Skipped { why: String },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportStageRecord {
    pub stage: ImportStage,
    #[serde(flatten)]
    pub state: ImportState,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportOutputs {
    /// Downloaded/unpacked model (worktree-relative).
    pub raw: Option<String>,
    /// Cleaned SM_<Name> model.
    pub model: Option<String>,
    pub license_sidecar: Option<String>,
    pub attribution: Option<String>,
    pub thumbnails: Vec<String>,
    pub report: Option<Value>,
    pub review_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportJob {
    pub id: String,
    pub idea: String,
    /// `sketchfab` | `polypizza` | `fab`.
    pub source: String,
    pub source_id: String,
    pub name: String,
    pub license: String,
    pub created_ms: i64,
    pub stages: Vec<ImportStageRecord>,
    pub outputs: ImportOutputs,
    /// Set when a blocked licence was imported anyway (with the stated reason).
    pub license_override: Option<String>,
    pub warnings: Vec<String>,
}

impl ImportJob {
    #[allow(clippy::too_many_arguments)]
    pub fn new(id: &str, idea: &str, source: &str, source_id: &str, name: &str, postprocess: bool, submit: bool, now_ms: i64) -> Self {
        let stages = IMPORT_STAGES
            .iter()
            .map(|s| ImportStageRecord {
                stage: *s,
                state: match s {
                    ImportStage::PostProcess if !postprocess => ImportState::Skipped { why: "clean-up off".into() },
                    ImportStage::Submit if !submit => ImportState::Skipped { why: "not requested".into() },
                    _ => ImportState::Pending,
                },
                detail: None,
            })
            .collect();
        Self {
            id: id.into(),
            idea: idea.into(),
            source: source.into(),
            source_id: source_id.into(),
            name: name.into(),
            license: String::new(),
            created_ms: now_ms,
            stages,
            outputs: ImportOutputs::default(),
            license_override: None,
            warnings: vec![],
        }
    }

    pub fn key(&self) -> String {
        format!("{META_PREFIX}{}:{}", self.idea, self.id)
    }

    fn rec(&mut self, s: ImportStage) -> &mut ImportStageRecord {
        self.stages.iter_mut().find(|r| r.stage == s).expect("every stage is present")
    }

    pub fn state(&self, s: ImportStage) -> &ImportState {
        &self.stages.iter().find(|r| r.stage == s).expect("every stage is present").state
    }

    pub fn start(&mut self, s: ImportStage) -> Result<()> {
        if let Some((f, _)) = self.failed() {
            bail!("the import already failed at {}", f.label());
        }
        let r = self.rec(s);
        match r.state {
            ImportState::Pending => {
                r.state = ImportState::Running;
                Ok(())
            }
            ImportState::Skipped { .. } => bail!("{} is skipped for this import", s.label()),
            _ => bail!("{} already ran", s.label()),
        }
    }

    pub fn finish(&mut self, s: ImportStage, detail: Option<String>) {
        let r = self.rec(s);
        r.state = ImportState::Done;
        r.detail = detail;
    }

    pub fn skip(&mut self, s: ImportStage, why: &str) {
        self.rec(s).state = ImportState::Skipped { why: why.into() };
    }

    pub fn fail(&mut self, s: ImportStage, message: &str) {
        self.rec(s).state = ImportState::Failed { message: message.into() };
    }

    pub fn failed(&self) -> Option<(ImportStage, &str)> {
        self.stages.iter().find_map(|r| match &r.state {
            ImportState::Failed { message } => Some((r.stage, message.as_str())),
            _ => None,
        })
    }

    pub fn is_finished(&self) -> bool {
        self.failed().is_some() || self.stages.iter().all(|r| matches!(r.state, ImportState::Done | ImportState::Skipped { .. }))
    }

    /// 0..1 share of finished stages (skipped ones count as done).
    pub fn progress(&self) -> f32 {
        let done = self.stages.iter().filter(|r| matches!(r.state, ImportState::Done | ImportState::Skipped { .. })).count();
        done as f32 / self.stages.len() as f32
    }

    pub fn summary(&self) -> String {
        if let Some((s, m)) = self.failed() {
            return format!("import of {} failed at {}: {m}", self.name, s.label());
        }
        match self.stages.iter().find(|r| matches!(r.state, ImportState::Running | ImportState::Pending)) {
            Some(r) => format!("importing {} — {}", self.name, r.stage.label()),
            None => format!("imported {} ({})", self.name, self.license),
        }
    }
}

pub fn save(db: &Db, job: &ImportJob) -> Result<()> {
    db.meta_set(&job.key(), &serde_json::to_string(job)?)
}

/// All import jobs, newest first.
pub fn load_all(db: &Db) -> Result<Vec<ImportJob>> {
    let mut v: Vec<ImportJob> = db.meta_prefixed(META_PREFIX)?.into_iter().filter_map(|(_, j)| serde_json::from_str(&j).ok()).collect();
    v.sort_by_key(|j| std::cmp::Reverse(j.created_ms));
    Ok(v)
}

pub fn delete(db: &Db, job: &ImportJob) -> Result<()> {
    db.meta_delete(&job.key())
}

// ----------------------------------------------------------- licence exceptions

/// Db key of the developer's licence exception for one model (`source`: sketchfab | polypizza | fab).
pub fn override_key(source: &str, id: &str) -> String {
    format!("extmodels:override:{source}:{id}")
}

/// Record a licence exception — only the app writes these, on the developer's explicit click.
pub fn approve_override(db: &Db, source: &str, id: &str, reason: &str) -> Result<()> {
    if reason.trim().is_empty() {
        bail!("a licence exception needs a reason");
    }
    db.meta_set(&override_key(source, id), reason.trim())
}

pub fn approved_override(db: &Db, source: &str, id: &str) -> Option<String> {
    db.meta_get(&override_key(source, id)).ok().flatten().filter(|s| !s.is_empty())
}

// -------------------------------------------------------------------- rate limit

/// Downloads allowed per source in [`RATE_WINDOW_MS`] (be a polite API client; Sketchfab's
/// download API is meant for user-initiated downloads).
pub const RATE_MAX: usize = 20;
pub const RATE_WINDOW_MS: i64 = 3_600_000;

/// Whether one more download may start now, given earlier start times (pure).
pub fn rate_ok(history: &[i64], now_ms: i64) -> Result<(), i64> {
    let recent: Vec<i64> = history.iter().copied().filter(|t| now_ms - *t < RATE_WINDOW_MS).collect();
    if recent.len() < RATE_MAX {
        return Ok(());
    }
    let oldest = recent.iter().copied().min().unwrap_or(now_ms);
    Err(RATE_WINDOW_MS - (now_ms - oldest))
}

/// Check and record a download for `source` (db meta, shared by every role and the app).
pub fn take_download_slot(db: &Db, source: &str, now_ms: i64) -> Result<()> {
    let key = format!("{RATE_PREFIX}{source}");
    let mut hist: Vec<i64> = db.meta_get(&key)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    hist.retain(|t| now_ms - *t < RATE_WINDOW_MS);
    if let Err(wait) = rate_ok(&hist, now_ms) {
        bail!("{RATE_MAX} {source} downloads in the last hour — try again in {} min", (wait + 59_999) / 60_000);
    }
    hist.push(now_ms);
    db.meta_set(&key, &serde_json::to_string(&hist)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_machine_runs_in_order_and_records_failure() {
        let mut j = ImportJob::new("j1", "idea-1", "sketchfab", "abc", "Barrel", true, false, 5);
        assert_eq!(j.state(ImportStage::Submit), &ImportState::Skipped { why: "not requested".into() });
        j.start(ImportStage::Resolve).unwrap();
        j.finish(ImportStage::Resolve, Some("CC-BY".into()));
        assert!(j.start(ImportStage::Resolve).is_err(), "no stage runs twice");
        assert!(j.start(ImportStage::Submit).is_err(), "skipped stages cannot start");
        j.start(ImportStage::License).unwrap();
        j.fail(ImportStage::License, "non-commercial");
        assert!(j.is_finished());
        assert!(j.start(ImportStage::Download).is_err());
        assert!(j.summary().contains("failed at Licence check: non-commercial"));
        let mut k = ImportJob::new("j2", "idea-1", "polypizza", "x", "Tree", false, true, 6);
        assert!(matches!(k.state(ImportStage::PostProcess), ImportState::Skipped { .. }));
        for s in IMPORT_STAGES {
            if k.start(*s).is_ok() {
                k.finish(*s, None);
            }
        }
        assert!(k.is_finished() && (k.progress() - 1.0).abs() < 1e-6);
        assert!(k.key().starts_with("extimport:idea-1:"));
    }

    #[test]
    fn rate_limit_window() {
        let now = 10 * RATE_WINDOW_MS;
        let full: Vec<i64> = (0..RATE_MAX as i64).map(|i| now - 1000 * (i + 1)).collect();
        let wait = rate_ok(&full, now).unwrap_err();
        assert!(wait > 0 && wait <= RATE_WINDOW_MS);
        let old: Vec<i64> = (0..RATE_MAX as i64).map(|i| now - RATE_WINDOW_MS - i).collect();
        assert!(rate_ok(&old, now).is_ok(), "old downloads fall out of the window");
        assert!(rate_ok(&[], now).is_ok());
    }

    #[test]
    fn jobs_and_slots_persist() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::open(&d.path().join("s.db")).unwrap();
        let j = ImportJob::new("j1", "idea-1", "sketchfab", "abc", "Barrel", true, true, 1);
        save(&db, &j).unwrap();
        let mut j2 = j.clone();
        j2.id = "j2".into();
        j2.created_ms = 2;
        save(&db, &j2).unwrap();
        let all = load_all(&db).unwrap();
        assert_eq!(all.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["j2", "j1"]);
        delete(&db, &j).unwrap();
        assert_eq!(load_all(&db).unwrap().len(), 1);
        for i in 0..RATE_MAX as i64 {
            take_download_slot(&db, "sketchfab", 1000 + i).unwrap();
        }
        assert!(take_download_slot(&db, "sketchfab", 2000).is_err());
        assert!(take_download_slot(&db, "polypizza", 2000).is_ok(), "per source");
        assert!(approved_override(&db, "sketchfab", "abc").is_none());
        assert!(approve_override(&db, "sketchfab", "abc", " ").is_err());
        approve_override(&db, "sketchfab", "abc", "free game jam build").unwrap();
        assert_eq!(approved_override(&db, "sketchfab", "abc").as_deref(), Some("free game jam build"));
        assert_eq!(override_key("fab", "x"), "extmodels:override:fab:x");
    }
}
