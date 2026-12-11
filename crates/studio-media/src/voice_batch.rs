//! One voice line → ElevenLabs text-to-speech → mastered WAV (`<lineId>.wav`), used by the
//! MCP tool `voice_lines_generate` (agent staging folder) and by the studio's Narrative panel
//! (`Assets/_Project/Audio/Voice/`). The caller decides which lines (studio-core
//! `narrative::voice::plan`) and writes the provenance sidecar.

use crate::audio::{AudioKind, MasterOptions, MasterReport, OutputFormat};
use crate::audiogen::{self, AudioRequest, GenKind};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct VoiceClip {
    /// Raw MP3 as delivered by the API.
    pub raw: PathBuf,
    /// Mastered WAV.
    pub wav: PathBuf,
    pub request_id: Option<String>,
    pub report: MasterReport,
}

/// A line id is a file stem: letters, digits, `_`, `-`, `.` (no paths).
pub fn line_id_ok(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 96 || id.starts_with('.') || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        bail!("line id `{id}` can't be used as a file name (letters, digits, _ - . only)");
    }
    Ok(())
}

/// The request for one line (validated by `audiogen::build` before any network call).
pub fn request(text: &str, voice_id: &str, model: Option<&str>) -> Result<AudioRequest> {
    let req = AudioRequest { text: text.trim().to_owned(), voice_id: Some(voice_id.to_owned()), model_id: model.filter(|m| !m.is_empty()).map(str::to_owned), ..Default::default() };
    audiogen::build(GenKind::Voice, &req)?;
    Ok(req)
}

/// Mastering for dialogue: SFX loudness (-18 LUFS, like `audio_generate` voice), silence
/// trimmed with a short pad, WAV.
pub fn master_options(out_dir: &Path) -> MasterOptions {
    let mut mo = MasterOptions::new(AudioKind::Sfx, out_dir);
    mo.output = OutputFormat::Wav;
    mo.trim_silence = true;
    mo.pad_ms = 30;
    mo
}

/// Generate + master one line. `raw_dir` receives `<id>.mp3`, `out_dir` `<id>.wav`.
pub fn generate(line_id: &str, text: &str, voice_id: &str, model: Option<&str>, raw_dir: &Path, out_dir: &Path, key: &str) -> Result<VoiceClip> {
    line_id_ok(line_id)?;
    let req = request(text, voice_id, model)?;
    let g = audiogen::generate(GenKind::Voice, &req, key)?;
    if !audiogen::looks_like_mp3(&g.bytes) {
        bail!("ElevenLabs returned {} instead of audio for line {line_id}", g.content_type);
    }
    std::fs::create_dir_all(raw_dir)?;
    std::fs::create_dir_all(out_dir)?;
    let raw = raw_dir.join(format!("{line_id}.mp3"));
    std::fs::write(&raw, &g.bytes).with_context(|| format!("writing {}", raw.display()))?;
    let report = crate::audio::master(&raw, &master_options(out_dir))?;
    Ok(VoiceClip { raw, wav: report.output.clone(), request_id: g.request_id, report })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_requests_are_validated_offline() {
        assert!(line_id_ok("intro_3fa2c1").is_ok());
        assert!(line_id_ok("../x").is_err() && line_id_ok("a/b").is_err() && line_id_ok(".x").is_err());
        assert!(request("Hello.", "JBFqnCBsd6RMkjVDRZzb", None).is_ok());
        assert!(request("Hello.", "bad id!", None).is_err());
        assert!(request("  ", "JBFqnCBsd6RMkjVDRZzb", None).is_err());
        let mo = master_options(Path::new("/tmp/x"));
        assert_eq!((mo.kind, mo.output), (AudioKind::Sfx, OutputFormat::Wav));
    }
}
