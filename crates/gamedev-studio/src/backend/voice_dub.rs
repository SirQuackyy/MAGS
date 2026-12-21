//! Lip-sync + dubbing backend for the Narrative / Localization tabs: build viseme tracks for
//! accepted voice clips, run a confirmed dubbing plan into the studio's review queue
//! (`.gamedev-studio/dubbing/`), and cancel a running batch. The ElevenLabs key comes from
//! the OS secret store and is only handed to the HTTPS client — never logged.

use super::Backend;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use studio_core::dubbing::{self, DubJob, DubMethod, DubOutcome, DubPlan, PendingDub, PendingWriter};
use studio_core::lipsync::{self, LipsyncJob};

static CANCEL: AtomicBool = AtomicBool::new(false);

/// Ask a running dub batch to stop after the current line.
pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DubRun {
    pub generated: Vec<(String, String)>,
    pub failed: Vec<(String, String, String)>,
    pub flagged: usize,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackRun {
    pub built: usize,
    pub alignment: usize,
    pub failed: Vec<(String, String)>,
}

/// `(line id, locale, clip path, text)` of one voice clip.
pub type ClipRef = (String, String, String, Option<String>);

/// Every voice clip (source + accepted / staged dubs) with its line text, for the lip-sync plan.
pub fn lipsync_clips(root: &Path) -> (Vec<ClipRef>, Vec<studio_core::narrative::lines::DialogueLine>) {
    let r = studio_core::narrative::analyze(root);
    let mut clips = lipsync::source_clips(root, &r.lines);
    for ((id, loc), d) in dubbing::index_dubs(root) {
        clips.push((id, loc, d.path, d.text));
    }
    (clips, r.lines)
}

pub fn lipsync_plan(root: &Path, force: bool) -> lipsync::LipsyncPlan {
    let (clips, lines) = lipsync_clips(root);
    lipsync::plan(root, &clips, &lines, force, &[])
}

/// Seconds of audio forced alignment would upload (cost preview).
pub fn alignment_seconds(root: &Path, jobs: &[LipsyncJob]) -> f64 {
    jobs.iter().filter(|j| j.text.is_some()).filter_map(|j| studio_media::audio::analyze(&root.join(&j.clip)).ok()).map(|s| s.duration_s).sum()
}

/// Source clip durations (dubbing estimates).
pub fn source_durations(root: &Path, snap: &dubbing::Snapshot) -> std::collections::BTreeMap<String, f64> {
    snap.sources.iter().filter_map(|(id, c)| studio_media::audio::analyze(&root.join(&c.path)).ok().map(|s| (id.clone(), s.duration_s))).collect()
}

fn write_track(root: &Path, job_line: &str, locale: &str, clip_rel: &str, timings: Option<&studio_media::lipsync::CharTimings>) -> Result<studio_media::lipsync::TrackSource> {
    let clip = root.join(clip_rel);
    let hash = lipsync::clip_hash_file(&clip)?;
    let track = studio_media::lipsync::build_track(job_line, locale, &clip, &hash, timings)?;
    std::fs::write(root.join(lipsync::track_rel(clip_rel)), serde_json::to_vec_pretty(&track)?).context("writing the viseme track")?;
    Ok(track.source)
}

impl Backend {
    fn dub_key(&self) -> Result<String> {
        match self.vault.get(studio_media::audiogen::KEY_ENV)? {
            Some(s) if !s.expose().trim().is_empty() => Ok(s.expose().trim().to_owned()),
            _ => bail!("{} is not set — add it in Settings → API keys first", studio_media::audiogen::KEY_ENV),
        }
    }

    /// Build the plan's tracks. `forced` = ElevenLabs forced alignment for lines with text
    /// (the user confirmed the seconds); otherwise the free audio estimate.
    pub fn build_tracks(&self, root: PathBuf, jobs: Vec<LipsyncJob>, forced: bool) -> impl std::future::Future<Output = Result<TrackRun>> + Send + 'static {
        let key = if forced { Some(self.dub_key()) } else { None };
        async move {
            let key = key.transpose()?;
            tokio::task::spawn_blocking(move || {
                let mut run = TrackRun::default();
                for j in &jobs {
                    let res = (|| -> Result<bool> {
                        let timings = match (&key, &j.text) {
                            (Some(k), Some(t)) => Some(studio_media::dubbing::forced_alignment(&root.join(&j.clip), t, k)?.chars),
                            _ => None,
                        };
                        let src = write_track(&root, &j.line_id, &j.locale, &j.clip, timings.as_ref())?;
                        Ok(src == studio_media::lipsync::TrackSource::Alignment)
                    })();
                    match res {
                        Ok(aligned) => {
                            run.built += 1;
                            run.alignment += aligned as usize;
                        }
                        Err(e) => {
                            let msg = key.as_deref().map(|k| studio_media::genapi::redact(&format!("{e:#}"), k)).unwrap_or_else(|| format!("{e:#}"));
                            let stop = msg.contains("401") || msg.contains("402") || msg.contains("quota");
                            run.failed.push((j.line_id.clone(), msg));
                            if stop {
                                break;
                            }
                        }
                    }
                }
                Ok(run)
            })
            .await?
        }
    }

    /// Run a confirmed dubbing plan: each line is generated, mastered to the source loudness,
    /// length-checked, given provenance + viseme sidecars and queued for review.
    pub fn run_dubs(&self, root: PathBuf, plan: DubPlan) -> impl std::future::Future<Output = Result<DubRun>> + Send + 'static {
        let key = self.dub_key();
        async move {
            let key = key?;
            let writer = PendingWriter::open(&root)?;
            let mut pending = writer.read()?;
            CANCEL.store(false, Ordering::SeqCst);
            let settings = dubbing::DubSettings::load(&root);
            let src_locale = studio_core::l10n::L10nSettings::load(&root).source;
            let key = Arc::new(key);
            let mut run = DubRun::default();
            for job in plan.jobs {
                if CANCEL.load(Ordering::SeqCst) {
                    run.cancelled = true;
                    break;
                }
                let (r, k, st, sl) = (root.clone(), key.clone(), settings.clone(), src_locale.clone());
                let j = job.clone();
                let res = tokio::task::spawn_blocking(move || dub_one(&r, &j, &st, &sl, &k)).await?;
                match res {
                    Ok(item) => {
                        run.flagged += (!item.flags.is_empty()) as usize;
                        run.generated.push((job.line_id.clone(), job.locale.clone()));
                        pending.add(item);
                    }
                    Err(e) => {
                        let msg = studio_media::genapi::redact(&format!("{e:#}"), &key);
                        let stop = msg.contains("401") || msg.contains("402") || msg.contains("quota") || msg == "cancelled";
                        pending.fail(&job.line_id, &job.locale, &msg, studio_core::db::now_ms());
                        run.failed.push((job.line_id.clone(), job.locale.clone(), msg));
                        if stop {
                            writer.save(&pending)?;
                            break;
                        }
                    }
                }
                writer.save(&pending)?;
            }
            Ok(run)
        }
    }
}

fn dub_one(root: &Path, job: &DubJob, st: &dubbing::DubSettings, src_locale: &str, key: &str) -> Result<PendingDub> {
    let spec = studio_media::dubbing::DubLineSpec {
        line_id: job.line_id.clone(),
        locale: job.locale.clone(),
        method: match job.method {
            DubMethod::Tts => studio_media::dubbing::Method::Tts,
            DubMethod::Dub => studio_media::dubbing::Method::Dub,
        },
        text: job.text.clone(),
        voice_id: job.voice_id.clone(),
        model: Some(job.model.clone()),
        source_clip: root.join(&job.source_clip),
        source_locale: src_locale.to_owned(),
        out_dir: root.join(dubbing::STAGE_DIR).join(&job.locale),
        raw_dir: root.join(dubbing::RAW_DIR).join(&job.locale),
        poll: Duration::from_secs(st.poll_s.clamp(2, 60)),
        timeout: Duration::from_secs(st.timeout_s.clamp(30, 3600)),
    };
    let r = studio_media::dubbing::dub_line(&spec, key, &|| CANCEL.load(Ordering::SeqCst))?;
    let o = DubOutcome { duration_s: r.duration_s, source_duration_s: r.source_duration_s, lufs: r.lufs, source_lufs: r.source_lufs, request_id: r.request_id.clone(), dubbing_id: r.dubbing_id.clone() };
    let prov = dubbing::provenance(job, &o, &jiff::Timestamp::now().to_string(), "studio", st.max_growth_pct);
    std::fs::write(r.wav.with_file_name(format!("{}.provenance.json", job.line_id)), serde_json::to_vec_pretty(&prov)?)?;
    let staged = dubbing::staged_rel(&job.locale, &job.line_id);
    write_track(root, &job.line_id, &job.locale, &staged, r.timings.as_ref())?;
    let (ratio, flags) = dubbing::duration_flags(r.duration_s, r.source_duration_s, st.max_growth_pct);
    Ok(PendingDub {
        line_id: job.line_id.clone(),
        locale: job.locale.clone(),
        method: job.method,
        speaker: job.speaker.clone(),
        text: job.text.clone(),
        staged,
        source_clip: job.source_clip.clone(),
        hash: job.hash.clone(),
        duration_s: r.duration_s,
        source_duration_s: r.source_duration_s,
        ratio,
        flags,
        created_ms: studio_core::db::now_ms(),
    })
}
