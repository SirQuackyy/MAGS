//! Devlog drafts — the [`Studio`] side of [`crate::devlog`]: gather what happened in a
//! window, ask the Ideation agent (read-only, structured output) to write it up, and save the
//! draft under `Docs/Devlog/`. Nothing is posted anywhere: export is copy-to-clipboard text.

use super::Studio;
use crate::db::BacklogStatus;
use crate::devlog::{self as dl, Activity, BugNote, DecisionNote, DevlogDraft, DevlogOptions, DraftInfo, ExportFormat, FeatureNote};
use crate::events::Level;
use crate::roles::Role;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static WRITING: AtomicBool = AtomicBool::new(false);

/// A devlog is being written right now (for the panel's button state).
pub fn devlog_busy() -> bool {
    WRITING.load(Ordering::SeqCst)
}

struct Busy;

impl Busy {
    fn take() -> Result<Self> {
        if WRITING.swap(true, Ordering::SeqCst) {
            bail!("a devlog is already being written");
        }
        Ok(Busy)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        WRITING.store(false, Ordering::SeqCst);
    }
}

fn tz() -> jiff::tz::TimeZone {
    jiff::tz::TimeZone::system()
}

impl Studio {
    /// The window of `opts` (default: this week so far).
    fn devlog_window(&self, opts: &DevlogOptions) -> (i64, i64) {
        let now = crate::db::now_ms();
        let until = opts.until_ms.unwrap_or(now);
        let since = opts.since_ms.unwrap_or_else(|| dl::week_start_ms(until, &tz()));
        (since, until)
    }

    /// Everything that happened in the window, with ranked media.
    pub fn devlog_activity(&self, opts: &DevlogOptions) -> Result<Activity> {
        let (since, until) = self.devlog_window(opts);
        let root = &self.paths.root;
        let ideas = self.db.ideas()?;
        let mut features = vec![];
        for (k, v) in self.db.meta_prefixed("main-merge:")? {
            let v: Value = serde_json::from_str(&v).unwrap_or_default();
            let at = v["at"].as_i64().unwrap_or(0);
            if !dl::in_window(at, since, until) {
                continue;
            }
            let idea = k.trim_start_matches("main-merge:").to_owned();
            let row = ideas.iter().find(|i| i.id == idea);
            let title = v["title"].as_str().map(str::to_owned).or_else(|| row.map(|r| r.blueprint.as_ref().map(|b| b.title.clone()).unwrap_or(r.title.clone()))).unwrap_or_else(|| idea.clone());
            let summary = row.and_then(|r| r.blueprint.as_ref().map(|b| b.summary.clone())).filter(|s| !s.trim().is_empty()).or_else(|| row.map(|r| r.prompt.clone())).unwrap_or_default();
            features.push(FeatureNote { idea, title, summary, merged_ms: at });
        }
        features.sort_by_key(|f| f.merged_ms);
        let (d0, d1) = (dl::date_of(since, &tz()), dl::date_of(until, &tz()));
        let decisions = crate::knowledge::decisions(root)
            .into_iter()
            .filter(|(_, d)| d.date >= d0 && d.date <= d1 && d.status != "Rejected")
            .map(|(_, d)| DecisionNote { id: d.id(), title: d.title.clone(), decision: d.decision.clone(), date: d.date.clone() })
            .collect();
        let backlog = self.db.backlog_items()?;
        let is_bug = |labels: &[String], prompt: &str| labels.iter().any(|l| l.eq_ignore_ascii_case("bug") || l.eq_ignore_ascii_case("crash")) || prompt.to_ascii_lowercase().starts_with("bug");
        let bugs_closed = backlog
            .iter()
            .filter(|b| b.status == BacklogStatus::Done && b.finished_ms.is_some_and(|f| dl::in_window(f, since, until)) && is_bug(&b.labels, &b.prompt))
            .map(|b| BugNote { title: b.prompt.lines().next().unwrap_or("").trim().trim_start_matches("Bug:").trim().to_owned(), finished_ms: b.finished_ms.unwrap_or(0) })
            .collect();
        let next_up = backlog.iter().filter(|b| b.status == BacklogStatus::Queued).take(8).map(|b| b.prompt.lines().next().unwrap_or("").trim().to_owned()).collect();
        let perf = dl::perf_lines(&crate::perf::perf_history(&self.db, 200).unwrap_or_default(), &crate::perf::build_history(&self.db, 200).unwrap_or_default(), since, until);
        let playtests = playtest_lines(root, since, until);
        let keywords: Vec<String> = features.iter().map(|f: &FeatureNote| f.title.clone()).collect();
        let media = dl::rank_media(dl::scan_media(root, since), &keywords, since, until);
        Ok(Activity { since_ms: since, until_ms: until, features, decisions, bugs_closed, perf, playtests, next_up, media })
    }

    /// Prepare the exact candidate the desktop can preview before an explicit save.
    pub async fn devlog_prepare(
        self: Arc<Self>,
        opts: DevlogOptions,
        template_only: bool,
    ) -> Result<(String, String)> {
        let _busy = Busy::take()?;
        let act = self.devlog_activity(&opts)?;
        if act.is_empty() {
            bail!("nothing to write about between {} and {} — merge a feature or pick a longer window", dl::date_of(act.since_ms, &tz()), dl::date_of(act.until_ms, &tz()));
        }
        let date = dl::date_of(crate::db::now_ms(), &tz());
        let draft: DevlogDraft = if template_only {
            dl::template_draft(&act, &opts, &date)
        } else {
            let project = self.paths.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "game".into());
            let prompt = dl::devlog_prompt(&act, &opts, &project, &tz());
            let v = self.structured_turns(Role::IdeationGeneralist, "devlog", &[prompt], dl::devlog_schema()).await.context("the writer agent failed (try \"Template draft\")")?;
            dl::draft_from_json(v.first().context("no reply")?, &act, &opts, &date)?
        };
        let path = dl::draft_path(&self.paths.root, &draft);
        let rel = path.strip_prefix(&self.paths.root)?.to_string_lossy().replace('\\', "/");
        let _ = dl::checked_draft_path(&self.paths.root, &rel)?;
        Ok((rel, dl::render_markdown(&draft)))
    }

    /// Generate and save for the existing explicit background job.
    pub async fn devlog_generate(self: Arc<Self>, opts: DevlogOptions, template_only: bool) -> Result<String> {
        let (rel, text) = self.clone().devlog_prepare(opts, template_only).await?;
        self.devlog_save_review(&rel, &text, None)?;
        self.log(Level::Info, "devlog", format!("draft written: {rel}"));
        Ok(rel)
    }

    pub fn devlog_drafts(&self) -> Vec<DraftInfo> {
        dl::list_drafts(&self.paths.root)
    }

    pub fn devlog_read(&self, rel: &str) -> Result<String> {
        let p = dl::checked_draft_path(&self.paths.root, rel)?;
        std::fs::read_to_string(&p).with_context(|| format!("reading {rel}"))
    }

    pub fn devlog_save(&self, rel: &str, text: &str) -> Result<()> {
        let p = dl::checked_draft_path(&self.paths.root, rel)?;
        std::fs::write(&p, text).with_context(|| format!("saving {rel}"))
    }

    pub fn devlog_save_review(&self, rel: &str, text: &str, expected: Option<&str>) -> Result<()> {
        use std::io::Write;

        let p = dl::checked_draft_path(&self.paths.root, rel)?;
        let parent = p.parent().context("Devlog drafts need a parent folder")?;
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(text.as_bytes())?;
        if let Some(expected) = expected {
            Self::verify_devlog_source(&p, expected)?;
            temp.as_file().set_permissions(std::fs::metadata(&p)?.permissions())?;
            temp.persist(&p).with_context(|| format!("saving {rel}"))?;
        } else {
            temp.persist_noclobber(&p).with_context(|| format!("creating {rel}"))?;
        }
        Ok(())
    }

    pub fn devlog_delete_review(&self, rel: &str, expected: &str) -> Result<()> {
        let p = dl::checked_draft_path(&self.paths.root, rel)?;
        Self::verify_devlog_source(&p, expected)?;
        std::fs::remove_file(&p).with_context(|| format!("deleting {rel}"))
    }

    fn verify_devlog_source(path: &std::path::Path, expected: &str) -> Result<()> {
        anyhow::ensure!(
            std::fs::read_to_string(path).ok().as_deref() == Some(expected),
            "The saved draft changed on disk. Reopen it before saving or deleting."
        );
        Ok(())
    }

    pub fn devlog_delete(&self, rel: &str) -> Result<()> {
        let p = dl::checked_draft_path(&self.paths.root, rel)?;
        std::fs::remove_file(&p).with_context(|| format!("deleting {rel}"))
    }

    /// Export text for copy & paste plus the media files to upload with it.
    pub fn devlog_export(&self, rel: &str, fmt: ExportFormat) -> Result<(String, Vec<String>)> {
        Ok(dl::export(&self.devlog_read(rel)?, fmt))
    }

    /// Absolute path of a project-relative media file (for previews).
    pub fn devlog_media_path(&self, rel: &str) -> Option<PathBuf> {
        if std::path::Path::new(rel).is_absolute() || rel.split(['/', '\\']).any(|c| c == "..") {
            return None;
        }
        let (path, _) = crate::guard::resolve_in_root(&self.paths.root, rel).ok()?;
        path.is_file().then_some(path)
    }
}

/// AI playtest reports and human recordings inside the window.
fn playtest_lines(root: &std::path::Path, since: i64, until: i64) -> Vec<String> {
    let mut out = vec![];
    let mtime = |p: &std::path::Path| p.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
    if let Ok(rd) = std::fs::read_dir(root.join("Tests").join("Playtests")) {
        for e in rd.flatten() {
            let rep = e.path().join("report.json");
            if !rep.is_file() || !dl::in_window(mtime(&rep), since, until) {
                continue;
            }
            let v: Value = std::fs::read(&rep).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let bugs = v["bugs"].as_array().map(Vec::len).unwrap_or(0);
            let locks = v["softLocks"].as_array().map(Vec::len).unwrap_or(0);
            let fun = v["funNotes"].as_array().and_then(|a| a.first()).and_then(Value::as_str).map(|s| format!(" — \"{}\"", s.chars().take(120).collect::<String>())).unwrap_or_default();
            out.push(format!("AI playtest {}: {bugs} bug(s), {locks} soft-lock(s){fun}", e.file_name().to_string_lossy()));
        }
    }
    if let Ok(rd) = std::fs::read_dir(root.join("Tests").join("Replays")) {
        for e in rd.flatten() {
            let log = e.path().join("log.json");
            if !log.is_file() || !dl::in_window(mtime(&log), since, until) {
                continue;
            }
            let v: Value = std::fs::read(&log).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let mins = v["duration"].as_f64().map(|d| (d / 60.0).round().max(1.0) as i64).unwrap_or(0);
            let errs = v["errors"].as_array().map(Vec::len).unwrap_or(0);
            out.push(format!("Playtest \"{}\" ({mins} min, {})", e.file_name().to_string_lossy(), if errs == 0 { "no errors".to_owned() } else { format!("{errs} error(s)") }));
        }
    }
    out.sort();
    out
}
