//! Narrative tab backend: plan and run "Generate voices" in the open project (after the user
//! confirmed the plan's line count and character total). The ElevenLabs key comes from the
//! secret store and is only handed to the HTTPS client — never logged.

use super::Backend;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use studio_core::narrative::{self, voice};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceRun {
    pub generated: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub folder: String,
}

pub fn plan(root: &Path, speakers: Vec<String>) -> voice::VoicePlan {
    let r = narrative::analyze(root);
    let existing = voice::index_clips(root);
    let f = voice::VoiceFilter { speakers, default_model: studio_media::audiogen::DEFAULT_TTS_MODEL.into(), ..Default::default() };
    voice::plan(&r.lines, &r.characters, &existing, &f)
}

impl Backend {
    fn elevenlabs_key(&self) -> Result<String> {
        match self.vault.get(studio_media::audiogen::KEY_ENV)? {
            Some(s) if !s.expose().trim().is_empty() => Ok(s.expose().trim().to_owned()),
            _ => bail!("{} is not set — add it in Settings → API keys first", studio_media::audiogen::KEY_ENV),
        }
    }

    /// Generate the clips of a confirmed plan into `Assets/_Project/Audio/Voice/`. Re-plans
    /// first and refuses when the script changed since the preview.
    pub fn generate_voices(&self, root: PathBuf, confirmed: voice::VoicePlan) -> impl std::future::Future<Output = Result<VoiceRun>> + Send + 'static {
        let key = self.elevenlabs_key();
        async move {
            let key = key?;
            let r2 = root.clone();
            let now = tokio::task::spawn_blocking(move || plan(&r2, vec![])).await?;
            let ids = |p: &voice::VoicePlan| p.jobs.iter().map(|j| (j.line_id.clone(), j.hash.clone())).collect::<Vec<_>>();
            let confirmed_ids = ids(&confirmed);
            if !confirmed_ids.iter().all(|x| ids(&now).contains(x)) {
                bail!("the script changed since the preview — review the new plan and confirm again");
            }
            let out_dir = root.join(voice::VOICE_DIR);
            let raw_dir = root.join(".gamedev-studio").join("voice-raw");
            let mut run = VoiceRun { folder: voice::VOICE_DIR.into(), ..Default::default() };
            for job in confirmed.jobs {
                let (j, k, od, rd) = (job.clone(), key.clone(), out_dir.clone(), raw_dir.clone());
                let res = tokio::task::spawn_blocking(move || -> Result<()> {
                    let clip = studio_media::voice_batch::generate(&j.line_id, &j.text, &j.voice_id, Some(&j.model), &rd, &od, &k)?;
                    let prov = voice::provenance(&j, &now_iso(), clip.request_id.as_deref(), "studio");
                    std::fs::write(clip.wav.with_file_name(format!("{}.provenance.json", j.line_id)), serde_json::to_vec_pretty(&prov)?).context("writing the provenance sidecar")?;
                    Ok(())
                })
                .await?;
                match res {
                    Ok(()) => run.generated.push(job.line_id),
                    Err(e) => {
                        let msg = studio_media::genapi::redact(&format!("{e:#}"), &key);
                        let stop = msg.contains("401") || msg.contains("402") || msg.contains("quota");
                        run.failed.push((job.line_id, msg));
                        if stop {
                            break;
                        }
                    }
                }
            }
            Ok(run)
        }
    }
}

fn now_iso() -> String {
    jiff::Timestamp::now().to_string()
}
