//! File work behind the Music tab (blocking — run on the tokio runtime with `spawn_blocking`):
//! waveform peaks, cue analysis, AI generation (ElevenLabs via studio-media), importing files,
//! mastering, fixes and loading a cue's stems for the preview mix.

use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use studio_core::music::{self, Layer, MusicProject};
use studio_media::audio::{self, PcmBuffer};
use studio_media::audiogen::{self, AudioRequest, GenKind};
use studio_media::music as media;

/// Waveform peaks of a project-relative file.
pub fn peaks(root: &Path, rel: &str) -> Result<Vec<(f32, f32)>> {
    media::peaks_file(&root.join(rel))
}

pub struct CueAnalysis {
    pub cue: String,
    /// (layer id, analysis) for every layer with a readable file.
    pub stems: Vec<(String, media::StemAnalysis)>,
    pub notes: Vec<media::AlignmentNote>,
    pub unreadable: Vec<(String, String)>,
}

pub fn analyze_cue(root: &Path, p: &MusicProject, cue_id: &str) -> Result<CueAnalysis> {
    let c = p.cue(cue_id).with_context(|| format!("no cue {cue_id}"))?;
    let mut stems = vec![];
    let mut unreadable = vec![];
    for l in c.layers.iter().filter(|l| !l.file.is_empty()) {
        match media::analyze_file(&root.join(&l.file)) {
            Ok(a) => stems.push((l.id.clone(), a)),
            Err(e) => unreadable.push((l.id.clone(), format!("{e:#}"))),
        }
    }
    let grid = media::CueGrid { bpm: c.bpm, beats_per_bar: c.beats_per_bar, bars: c.bars, looped: c.looped };
    let only: Vec<media::StemAnalysis> = stems.iter().map(|s| s.1.clone()).collect();
    let notes = media::alignment(grid, &only);
    Ok(CueAnalysis { cue: cue_id.to_owned(), stems, notes, unreadable })
}

fn write_provenance(path: &Path, prompt: &str, model: &str, kind: &str) {
    let side = path.with_extension("provenance.json");
    let _ = std::fs::write(
        side,
        serde_json::to_string_pretty(&json!({
            "generator": "elevenlabs", "kind": kind, "model": model, "prompt": prompt,
            "date": jiff::Timestamp::now().to_string(), "tool": "GameDev Agent Studio · Music tab",
        }))
        .unwrap_or_default(),
    );
}

/// Generate one stem with ElevenLabs music (instrumental), fit it to the exact cue length and
/// save it as WAV at the layer's path. Returns the project-relative path.
pub fn generate_layer(root: &Path, p: &MusicProject, cue_id: &str, layer_id: &str, extra: &str, key: &str) -> Result<String> {
    let c = p.cue(cue_id).with_context(|| format!("no cue {cue_id}"))?;
    let l = c.layers.iter().find(|l| l.id == layer_id).with_context(|| format!("no layer {layer_id}"))?;
    let prompt = music::layer_prompt(c, l, extra);
    let len = c.length_s();
    let req = AudioRequest { text: prompt.clone(), duration_s: Some(len.max(3.0)), instrumental: true, looped: c.looped, ..Default::default() };
    let g = audiogen::generate(GenKind::Music, &req, key)?;
    let rel = if l.file.is_empty() || !l.file.to_ascii_lowercase().ends_with(".wav") { p.stem_path(cue_id, layer_id, "wav") } else { l.file.clone() };
    save_generated(root, &rel, &g.bytes, Some(len))?;
    write_provenance(&root.join(&rel), &prompt, audiogen::DEFAULT_MUSIC_MODEL, "music stem");
    Ok(rel)
}

/// Generate a stinger (ElevenLabs sound effects, ≤ 4 s).
pub fn generate_stinger(root: &Path, p: &MusicProject, id: &str, extra: &str, key: &str) -> Result<String> {
    let s = p.stinger(id).with_context(|| format!("no stinger {id}"))?;
    let prompt = music::stinger_prompt(s, extra);
    let req = AudioRequest { text: prompt.clone(), duration_s: Some(3.0), ..Default::default() };
    let g = audiogen::generate(GenKind::Sfx, &req, key)?;
    let rel = format!("{}/stinger_{}.wav", p.audio_dir(), id);
    save_generated(root, &rel, &g.bytes, None)?;
    write_provenance(&root.join(&rel), &prompt, audiogen::DEFAULT_SFX_MODEL, "stinger");
    Ok(rel)
}

fn save_generated(root: &Path, rel: &str, mp3: &[u8], fit: Option<f64>) -> Result<()> {
    let out = root.join(rel);
    std::fs::create_dir_all(out.parent().unwrap())?;
    let tmp = out.with_extension("download.mp3");
    std::fs::write(&tmp, mp3)?;
    let decoded = audio::decode(&tmp);
    let _ = std::fs::remove_file(&tmp);
    let mut pcm = decoded.context("decoding the generated audio")?;
    if let Some(len) = fit {
        media::fit_to_length(&mut pcm, len, 15);
    }
    audio::write_wav(&pcm, &out, 24)
}

/// Guess an instrument role from a file name ("Combat_Drums_120bpm.wav" → drums).
pub fn guess_role(file_name: &str) -> &'static str {
    let n = file_name.to_ascii_lowercase();
    for (needle, role) in [("drum", "drums"), ("kick", "drums"), ("perc", "percussion"), ("bass", "bass"), ("pad", "pads"), ("string", "pads"), ("chord", "chords"), ("piano", "melody"), ("melod", "melody"), ("lead", "lead"), ("synth", "lead"), ("fx", "fx"), ("riser", "fx")] {
        if n.contains(needle) {
            return role;
        }
    }
    "other"
}

/// Copy files into the project's music folder and add one layer per file to `cue_id`.
/// Returns the ids of the new layers.
pub fn import_files(root: &Path, p: &mut MusicProject, cue_id: &str, files: &[PathBuf]) -> Result<Vec<String>> {
    let dir_rel = p.audio_dir();
    let dir = root.join(&dir_rel);
    std::fs::create_dir_all(&dir)?;
    let mut added = vec![];
    for f in files {
        let name = f.file_name().and_then(|n| n.to_str()).context("file without a name")?;
        if !music::is_audio(name) {
            bail!("{name} is not an audio file (.wav, .ogg, .mp3, .flac, .aif)");
        }
        let inside = f.canonicalize().ok().zip(root.canonicalize().ok()).and_then(|(a, b)| a.strip_prefix(&b).ok().map(|r| r.to_string_lossy().replace('\\', "/")));
        let rel = match inside.filter(|r| r.starts_with("Assets/")) {
            Some(r) => r, // already in the project: reference it in place
            None => {
                let mut target = dir.join(name);
                let mut n = 2;
                while target.exists() {
                    let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or("stem");
                    let ext = Path::new(name).extension().and_then(|s| s.to_str()).unwrap_or("wav");
                    target = dir.join(format!("{stem}_{n}.{ext}"));
                    n += 1;
                }
                std::fs::copy(f, &target).with_context(|| format!("copying {}", f.display()))?;
                format!("{dir_rel}/{}", target.file_name().unwrap().to_string_lossy())
            }
        };
        let cue = p.cue_mut(cue_id).with_context(|| format!("no cue {cue_id}"))?;
        let taken: Vec<&str> = cue.layers.iter().map(|l| l.id.as_str()).collect();
        let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or("layer");
        let id = music::unique_id(stem, &taken);
        let mut l = Layer::new(&id, guess_role(name), 0.0, 1.0);
        l.file = rel;
        cue.layers.push(l);
        added.push(id);
    }
    Ok(added)
}

/// Master a cue's stems in place (bar-exact WAV) so the full mix lands near −14 LUFS.
pub fn master_cue(root: &Path, p: &MusicProject, cue_id: &str) -> Result<Vec<String>> {
    let c = p.cue(cue_id).with_context(|| format!("no cue {cue_id}"))?;
    let files: Vec<PathBuf> = c.layers.iter().filter(|l| l.file.to_ascii_lowercase().ends_with(".wav")).map(|l| root.join(&l.file)).collect();
    if files.is_empty() {
        bail!("no WAV stems to master in {} (generated stems are WAV; convert imports with Fit length first)", c.display());
    }
    Ok(media::master_stems(&files, c.layers.len())
        .into_iter()
        .map(|r| match r {
            Ok(m) => format!("{}: {:+.1} dB", m.output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), m.gain_db),
            Err(e) => format!("failed — {e}"),
        })
        .collect())
}

/// Apply a file fix to one layer; MP3/OGG inputs become a WAV next to them (the project is
/// updated by the caller with the returned path).
pub fn fix_layer(root: &Path, p: &MusicProject, cue_id: &str, layer_id: &str, fix: &media::Fix) -> Result<String> {
    let c = p.cue(cue_id).with_context(|| format!("no cue {cue_id}"))?;
    let l = c.layers.iter().find(|l| l.id == layer_id).with_context(|| format!("no layer {layer_id}"))?;
    let out_rel = if l.file.to_ascii_lowercase().ends_with(".wav") { l.file.clone() } else { format!("{}.wav", l.file.rsplit_once('.').map(|x| x.0).unwrap_or(&l.file)) };
    media::apply_fix(&root.join(&l.file), &root.join(&out_rel), fix)?;
    Ok(out_rel)
}

/// Decode a cue's stems for the preview mix (layers without a readable file stay silent).
pub fn load_mix(root: &Path, p: &MusicProject, cue_id: &str) -> Result<media::MixBuffers> {
    let c = p.cue(cue_id).with_context(|| format!("no cue {cue_id}"))?;
    let mut pcms: Vec<PcmBuffer> = vec![];
    let mut any = false;
    for l in &c.layers {
        let pcm = if l.file.is_empty() { None } else { audio::decode(&root.join(&l.file)).ok() };
        any |= pcm.is_some();
        pcms.push(pcm.unwrap_or(PcmBuffer { sample_rate: 44_100, channels: 2, samples: vec![] }));
    }
    if !any {
        bail!("no stems to play yet — generate or import a layer first");
    }
    media::prepare_mix(&pcms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::music::{template, Template};

    #[test]
    fn import_adds_layers_and_copies_files() {
        let t = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let f = src.path().join("Combat_Drums.wav");
        audio::write_wav(&media::click_track(140.0, 8, 22_050, 4), &f, 16).unwrap();
        let mut p = template(Template::Action, "Main");
        let added = import_files(t.path(), &mut p, "combat", &[f.clone(), f]).unwrap();
        assert_eq!(added, vec!["combat_drums", "combat_drums_2"]);
        let c = p.cue("combat").unwrap();
        let l = c.layers.iter().find(|l| l.id == "combat_drums_2").unwrap();
        assert_eq!(l.role, "drums");
        assert_eq!(l.file, "Assets/_Project/Audio/Music/Main/Combat_Drums_2.wav");
        assert!(t.path().join(&l.file).is_file());
        assert!(import_files(t.path(), &mut p, "combat", &[src.path().join("notes.txt")]).is_err());
    }

    #[test]
    fn mix_loads_and_analysis_flags_length() {
        let t = tempfile::tempdir().unwrap();
        let mut p = template(Template::Action, "Main");
        let rel = "Assets/_Project/Audio/Music/Main/combat_bass.wav";
        std::fs::create_dir_all(t.path().join(rel).parent().unwrap()).unwrap();
        audio::write_wav(&media::click_track(140.0, 30, 22_050, 4), &t.path().join(rel), 16).unwrap();
        p.cue_mut("combat").unwrap().layers[0].file = rel.into();
        let m = load_mix(t.path(), &p, "combat").unwrap();
        assert_eq!(m.stems.len(), 3, "silent stems for layers without files");
        let a = analyze_cue(t.path(), &p, "combat").unwrap();
        assert_eq!(a.stems.len(), 1);
        assert!(a.notes.iter().any(|n| matches!(n.fix, Some(media::Fix::FitLength { .. }))));
        let out = fix_layer(t.path(), &p, "combat", "bass", &media::Fix::FitLength { target_s: p.cue("combat").unwrap().length_s() }).unwrap();
        assert_eq!(out, rel);
        assert!(analyze_cue(t.path(), &p, "combat").unwrap().notes.iter().all(|n| !matches!(n.fix, Some(media::Fix::FitLength { .. }))));
        assert_eq!(guess_role("Pad_Warm.ogg"), "pads");
    }
}
