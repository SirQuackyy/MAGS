//! Voice-line planning for `voice_lines_generate` and the Narrative panel's "Generate voices".
//!
//! A clip is (re)generated only when its line changed: every clip `<lineId>.wav` has a
//! `<lineId>.provenance.json` sidecar carrying `lineId` + `textHash` (sha256 of text, voice id
//! and model). Sidecars travel with the clip through the Tier-2 review, so the hash check works
//! for clips in `_Staging/` and for accepted ones under `Assets/_Project/Audio/`.
//!
//! The plan never calls the network — the callers do (studio-media `voice_batch`), after the
//! user confirmed the count and character total (ElevenLabs bills text-to-speech per character).

use super::characters::Character;
use super::lines::{DialogueLine, LineKind};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

pub mod preview;

/// Where the studio's own "Generate voices" writes clips (agents write to their staging folder).
pub const VOICE_DIR: &str = "Assets/_Project/Audio/Voice";
/// Folders searched for existing clips.
pub const CLIP_ROOTS: &[&str] = &["Assets/_Project/Audio", "_Staging"];
/// Hard cap per run (cost guard).
pub const MAX_PER_RUN: usize = 300;

pub fn line_hash(text: &str, voice_id: &str, model: &str) -> String {
    let h = Sha256::digest(format!("{}\0{voice_id}\0{model}", text.trim()).as_bytes());
    h.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExistingClip {
    /// Project-relative clip path.
    pub path: String,
    pub hash: Option<String>,
}

/// `lineId → clip` for every voice clip under [`CLIP_ROOTS`] (a clip without a provenance
/// sidecar has no hash and is regenerated only when `regenerate_unknown`).
pub fn index_clips(root: &Path) -> BTreeMap<String, ExistingClip> {
    let mut out: BTreeMap<String, ExistingClip> = BTreeMap::new();
    visit_clips(root, |id, clip, has_provenance| {
        if !has_provenance {
            out.entry(id.to_owned()).or_insert(clip);
        } else if !(clip.path.starts_with("_Staging/")
            && out.get(id).is_some_and(|old| !old.path.starts_with("_Staging/")))
        {
            out.insert(id.to_owned(), clip);
        }
    });
    out
}

fn visit_clips(root: &Path, mut visit: impl FnMut(&str, ExistingClip, bool)) {
    for r in CLIP_ROOTS {
        let dir = root.join(r);
        if !dir.is_dir() {
            continue;
        }
        for e in walkdir::WalkDir::new(&dir).max_depth(8).into_iter().flatten() {
            let p = e.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
            let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
            if let Some(stem) = name.strip_suffix(".provenance.json") {
                if !e.file_type().is_file() { continue; }
                let Ok(text) = std::fs::read_to_string(p) else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                // localized dubs (studio-core `dubbing`) have their own index
                if v["kind"] == "dub" {
                    continue;
                }
                let Some(id) = v["lineId"].as_str() else { continue };
                let clip = ["wav", "ogg", "mp3"].iter().map(|x| p.with_file_name(format!("{stem}.{x}"))).find(|c| c.is_file());
                let Some(clip) = clip else { continue };
                let crel = clip.strip_prefix(root).unwrap_or(&clip).to_string_lossy().replace('\\', "/");
                visit(id, ExistingClip { path: crel, hash: v["textHash"].as_str().map(str::to_owned) }, true);
            } else if let Some(stem) = name.strip_suffix(".wav").or_else(|| name.strip_suffix(".ogg")) {
                // `Voice/<locale>/<id>.wav` is a dub, not the source line
                let in_locale_dir = p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).is_some_and(|n| n != "voice" && n != "Voice" && crate::l10n::valid_locale(n));
                if (rel.contains("/Voice/") || rel.contains("/voice/")) && !in_locale_dir {
                    visit(stem, ExistingClip { path: rel, hash: None }, false);
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceJob {
    pub line_id: String,
    pub speaker: String,
    pub voice_id: String,
    pub model: String,
    pub text: String,
    pub hash: String,
    pub file: String,
    pub line: usize,
    /// Clip being replaced (text changed).
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePlan {
    pub jobs: Vec<VoiceJob>,
    /// Line ids whose clip is up to date.
    pub unchanged: Vec<String>,
    /// Speakers without a `voiceId` in their bible (or without a bible) → line count.
    pub missing_voice: BTreeMap<String, usize>,
    pub no_speaker: usize,
    /// Spoken lines without `#id:` (run dialogue_lines with addIds first).
    pub no_id: usize,
    /// Lines with run-time variations (`{…}`) — not voiced automatically.
    pub dynamic: usize,
    /// Jobs left out by `limit`.
    pub deferred: usize,
    /// Characters to synthesise (ElevenLabs bills per character).
    pub total_chars: usize,
}

#[derive(Debug, Clone, Default)]
pub struct VoiceFilter {
    pub speakers: Vec<String>,
    pub line_ids: Vec<String>,
    pub limit: Option<usize>,
    /// Model when the character has none.
    pub default_model: String,
    /// Regenerate clips that have no provenance hash.
    pub regenerate_unknown: bool,
}

pub fn plan(lines: &[DialogueLine], chars: &[Character], existing: &BTreeMap<String, ExistingClip>, f: &VoiceFilter) -> VoicePlan {
    let mut p = VoicePlan::default();
    let limit = f.limit.unwrap_or(MAX_PER_RUN).min(MAX_PER_RUN);
    for l in lines.iter().filter(|l| l.kind == LineKind::Line) {
        let Some(id) = &l.id else {
            p.no_id += 1;
            continue;
        };
        if !f.line_ids.is_empty() && !f.line_ids.iter().any(|x| x == id) {
            continue;
        }
        let Some(speaker) = &l.speaker else {
            p.no_speaker += 1;
            continue;
        };
        if !f.speakers.is_empty() && !f.speakers.iter().any(|s| s.eq_ignore_ascii_case(speaker)) {
            continue;
        }
        if l.dynamic {
            p.dynamic += 1;
            continue;
        }
        let Some((c, voice)) = chars.iter().find(|c| c.is(speaker)).and_then(|c| c.voice_id.clone().map(|v| (c, v))) else {
            *p.missing_voice.entry(speaker.clone()).or_default() += 1;
            continue;
        };
        let model = c.voice_model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| f.default_model.clone());
        let hash = line_hash(&l.text, &voice, &model);
        let prev = existing.get(id);
        match prev {
            Some(e) if e.hash.as_deref() == Some(hash.as_str()) => {
                p.unchanged.push(id.clone());
                continue;
            }
            Some(e) if e.hash.is_none() && !f.regenerate_unknown => {
                p.unchanged.push(id.clone());
                continue;
            }
            _ => {}
        }
        if p.jobs.len() >= limit {
            p.deferred += 1;
            continue;
        }
        p.total_chars += l.text.chars().count();
        p.jobs.push(VoiceJob {
            line_id: id.clone(),
            speaker: c.name.clone(),
            voice_id: voice,
            model,
            text: l.text.clone(),
            hash,
            file: l.file.clone(),
            line: l.line,
            replaces: prev.map(|e| e.path.clone()),
        });
    }
    p
}

/// Sidecar written next to each generated clip.
pub fn provenance(job: &VoiceJob, date: &str, request_id: Option<&str>, role: &str) -> Value {
    json!({
        "generator": "elevenlabs",
        "kind": "voice",
        "lineId": job.line_id,
        "speaker": job.speaker,
        "voiceId": job.voice_id,
        "model": job.model,
        "text": job.text,
        "textHash": job.hash,
        "source": format!("{}:{}", job.file, job.line),
        "date": date,
        "requestId": request_id,
        "role": role,
        "license": "AI-generated with the ElevenLabs API under the account holder's ElevenLabs plan terms (commercial use depends on the plan)",
    })
}

/// Human summary for the confirmation dialog.
pub fn summary(p: &VoicePlan) -> String {
    let mut s = format!("{} line(s) to generate, ≈ {} characters of ElevenLabs credit", p.jobs.len(), p.total_chars);
    if !p.unchanged.is_empty() {
        s.push_str(&format!(" · {} unchanged", p.unchanged.len()));
    }
    if p.deferred > 0 {
        s.push_str(&format!(" · {} more after this run", p.deferred));
    }
    if !p.missing_voice.is_empty() {
        s.push_str(&format!(" · no voiceId for {}", p.missing_voice.keys().cloned().collect::<Vec<_>>().join(", ")));
    }
    if p.no_id > 0 {
        s.push_str(&format!(" · {} line(s) without #id (add ids first)", p.no_id));
    }
    if p.dynamic > 0 {
        s.push_str(&format!(" · {} dynamic line(s) skipped", p.dynamic));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::super::characters::parse;
    use super::*;

    fn line(id: Option<&str>, speaker: Option<&str>, text: &str, dynamic: bool) -> DialogueLine {
        DialogueLine { id: id.map(str::to_owned), file: "a.ink".into(), line: 1, section: "k".into(), kind: LineKind::Line, speaker: speaker.map(str::to_owned), speaker_source: None, text: text.into(), dynamic, tags: vec![] }
    }

    #[test]
    fn skips_unchanged_and_counts_reasons() {
        let chars = vec![parse("Design/characters/ann.md", "---\nname: Ann\nvoiceId: JBFqnCBsd6RMkjVDRZzb\n---\n"), parse("Design/characters/bob.md", "# Bob\n")];
        let f = VoiceFilter { default_model: "eleven_multilingual_v2".into(), ..Default::default() };
        let lines = vec![
            line(Some("k_1"), Some("Ann"), "Hello there.", false),
            line(Some("k_2"), Some("ann"), "Changed text.", false),
            line(Some("k_3"), Some("Bob"), "Hi.", false),
            line(None, Some("Ann"), "No id.", false),
            line(Some("k_4"), None, "Narration.", false),
            line(Some("k_5"), Some("Ann"), "You have {gold}.", true),
        ];
        let mut existing = BTreeMap::new();
        existing.insert("k_1".to_string(), ExistingClip { path: "Assets/_Project/Audio/Voice/k_1.wav".into(), hash: Some(line_hash("Hello there.", "JBFqnCBsd6RMkjVDRZzb", "eleven_multilingual_v2")) });
        existing.insert("k_2".to_string(), ExistingClip { path: "Assets/_Project/Audio/Voice/k_2.wav".into(), hash: Some("stale".into()) });
        let p = plan(&lines, &chars, &existing, &f);
        assert_eq!(p.unchanged, vec!["k_1"]);
        assert_eq!(p.jobs.len(), 1);
        assert_eq!(p.jobs[0].line_id, "k_2");
        assert_eq!(p.jobs[0].replaces.as_deref(), Some("Assets/_Project/Audio/Voice/k_2.wav"));
        assert_eq!(p.total_chars, "Changed text.".len());
        assert_eq!(p.missing_voice.get("Bob"), Some(&1));
        assert_eq!((p.no_id, p.no_speaker, p.dynamic), (1, 1, 1));
        // same text, other voice → new hash
        assert_ne!(line_hash("Hello there.", "a", "m"), line_hash("Hello there.", "b", "m"));
        assert!(summary(&p).contains("1 line(s) to generate"));
        // limit defers the rest
        let f2 = VoiceFilter { limit: Some(0), ..f.clone() };
        let p2 = plan(&lines, &chars, &existing, &f2);
        assert_eq!((p2.jobs.len(), p2.deferred), (0, 1));
        // filters
        let f3 = VoiceFilter { line_ids: vec!["k_1".into()], ..f };
        assert!(plan(&lines, &chars, &existing, &f3).jobs.is_empty());
    }

    #[test]
    fn indexes_clips_by_provenance_sidecar() {
        let d = tempfile::tempdir().unwrap();
        let v = d.path().join("Assets/_Project/Audio/idea-1/voice");
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(v.join("k_1.wav"), b"RIFF").unwrap();
        std::fs::write(v.join("k_1.provenance.json"), r#"{"lineId":"k_1","textHash":"abc"}"#).unwrap();
        let s = d.path().join("_Staging/idea-2/audio/voice");
        std::fs::create_dir_all(&s).unwrap();
        std::fs::write(s.join("k_1.wav"), b"RIFF").unwrap();
        std::fs::write(s.join("k_1.provenance.json"), r#"{"lineId":"k_1","textHash":"zzz"}"#).unwrap();
        std::fs::write(s.join("k_9.wav"), b"RIFF").unwrap();
        let ix = index_clips(d.path());
        assert_eq!(ix["k_1"], ExistingClip { path: "Assets/_Project/Audio/idea-1/voice/k_1.wav".into(), hash: Some("abc".into()) }, "accepted clip wins over a staged one");
        assert_eq!(ix["k_9"].hash, None);
        let job = VoiceJob { line_id: "k_1".into(), speaker: "Ann".into(), voice_id: "v".into(), model: "m".into(), text: "t".into(), hash: "h".into(), file: "a.ink".into(), line: 3, replaces: None };
        let pv = provenance(&job, "2026-12-11T00:00:00Z", None, "audio-sound");
        assert_eq!((pv["lineId"].as_str(), pv["textHash"].as_str()), (Some("k_1"), Some("h")));
    }
}
