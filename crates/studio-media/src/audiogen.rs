//! ElevenLabs sound effects, music and text-to-speech.
//!
//! Endpoints and parameters follow the official API reference
//! (elevenlabs.io/docs/api-reference + api.elevenlabs.io/openapi.json, checked 2026-12-11):
//!
//! | kind | request |
//! |---|---|
//! | sfx | `POST /v1/sound-generation?output_format=…` `{text, duration_seconds (0.5-30), prompt_influence (0-1), loop, model_id}` |
//! | music | `POST /v1/music?output_format=…` `{prompt, music_length_ms (3000-600000), model_id, force_instrumental}` (`seed` is not allowed together with `prompt`) |
//! | voice | `POST /v1/text-to-speech/{voice_id}?output_format=…` `{text, model_id, seed (0-4294967295)}` |
//! | voices | `GET /v2/voices?page_size=…&search=…` → `{voices:[{voice_id,name,category,labels,…}], has_more, next_page_token}` |
//!
//! Auth: `xi-api-key` header. Audio is requested as `mp3_44100_128` (available
//! on every plan; 44.1 kHz PCM/WAV needs Pro) and decoded by symphonia for mastering.

use crate::genapi::{self, ApiClient, Auth};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;

pub const BASE: &str = "https://api.elevenlabs.io";
pub const KEY_ENV: &str = "ELEVENLABS_API_KEY";
pub const OUTPUT_FORMAT: &str = "mp3_44100_128";
pub const DEFAULT_SFX_MODEL: &str = "eleven_text_to_sound_v2";
pub const DEFAULT_MUSIC_MODEL: &str = "music_v1";
pub const DEFAULT_TTS_MODEL: &str = "eleven_multilingual_v2";
const MAX_AUDIO: u64 = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GenKind {
    Sfx,
    Music,
    Voice,
}

impl GenKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sfx" | "sound" | "ambience" => Some(GenKind::Sfx),
            "music" => Some(GenKind::Music),
            "voice" | "tts" | "speech" => Some(GenKind::Voice),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioRequest {
    /// SFX / music prompt or the line to speak.
    pub text: String,
    pub duration_s: Option<f64>,
    pub voice_id: Option<String>,
    pub looped: bool,
    pub seed: Option<u64>,
    pub model_id: Option<String>,
    /// SFX only, 0..1.
    pub prompt_influence: Option<f64>,
    /// Music only.
    pub instrumental: bool,
}

fn model_ok(m: &str) -> Result<()> {
    if !regex::Regex::new(r"^[a-z0-9_]{2,64}$").unwrap().is_match(m) {
        bail!("model id `{m}` is not valid");
    }
    Ok(())
}

/// ElevenLabs voice ids are short alphanumeric strings (e.g. `JBFqnCBsd6RMkjVDRZzb`).
pub fn voice_id_ok(v: &str) -> Result<()> {
    if !regex::Regex::new(r"^[A-Za-z0-9]{8,40}$").unwrap().is_match(v) {
        bail!("voiceId `{v}` is not a valid ElevenLabs voice id — call voice_list");
    }
    Ok(())
}

/// URL + JSON body for one generation.
pub fn build(kind: GenKind, r: &AudioRequest) -> Result<(String, Value)> {
    let text = r.text.trim();
    if text.is_empty() {
        bail!("prompt/text is required");
    }
    if let Some(m) = &r.model_id {
        model_ok(m)?;
    }
    let q = format!("?output_format={OUTPUT_FORMAT}");
    match kind {
        GenKind::Sfx => {
            if text.chars().count() > 1000 {
                bail!("SFX prompts are limited to 1000 characters here; describe one sound");
            }
            let mut b = json!({ "text": text, "loop": r.looped, "model_id": r.model_id.as_deref().unwrap_or(DEFAULT_SFX_MODEL) });
            if let Some(d) = r.duration_s {
                if !(0.5..=30.0).contains(&d) {
                    bail!("durationSec for sfx must be 0.5..30");
                }
                b["duration_seconds"] = json!(d);
            }
            if let Some(p) = r.prompt_influence {
                b["prompt_influence"] = json!(p.clamp(0.0, 1.0));
            }
            Ok((format!("{BASE}/v1/sound-generation{q}"), b))
        }
        GenKind::Music => {
            let mut prompt = text.to_owned();
            if r.looped {
                prompt.push_str(". Seamless loop for a video game: the ending flows straight back into the beginning, no intro, no fade-out, no final cadence.");
            }
            if prompt.chars().count() > 4100 {
                bail!("music prompt is too long");
            }
            let mut b = json!({ "prompt": prompt, "model_id": r.model_id.as_deref().unwrap_or(DEFAULT_MUSIC_MODEL) });
            if let Some(d) = r.duration_s {
                let ms = (d * 1000.0).round() as i64;
                if !(3_000..=600_000).contains(&ms) {
                    bail!("durationSec for music must be 3..600");
                }
                b["music_length_ms"] = json!(ms);
            }
            if r.instrumental {
                b["force_instrumental"] = json!(true);
            }
            Ok((format!("{BASE}/v1/music{q}"), b))
        }
        GenKind::Voice => {
            let v = r.voice_id.as_deref().context("voiceId is required for kind=voice (see voice_list)")?;
            voice_id_ok(v)?;
            if text.chars().count() > 5000 {
                bail!("voice lines are limited to 5000 characters per call; split the script");
            }
            let mut b = json!({ "text": text, "model_id": r.model_id.as_deref().unwrap_or(DEFAULT_TTS_MODEL) });
            if let Some(s) = r.seed {
                b["seed"] = json!(s.min(4_294_967_295));
            }
            Ok((format!("{BASE}/v1/text-to-speech/{v}{q}"), b))
        }
    }
}

fn client(timeout_s: u64) -> ApiClient {
    ApiClient::new(MAX_AUDIO, Duration::from_secs(timeout_s))
}

/// Generated audio bytes (MP3) + the provider's request id.
#[derive(Debug, Clone)]
pub struct Generated {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub request_id: Option<String>,
}

/// Is this plausibly MP3 (ID3 tag or an MPEG frame sync)?
pub fn looks_like_mp3(b: &[u8]) -> bool {
    b.starts_with(b"ID3") || (b.len() > 2 && b[0] == 0xFF && (b[1] & 0xE0) == 0xE0)
}

pub fn generate(kind: GenKind, r: &AudioRequest, key: &str) -> Result<Generated> {
    let (url, body) = build(kind, r)?;
    let resp = client(if kind == GenKind::Music { 900 } else { 300 }).post_json(&url, &Auth::Header("xi-api-key", key), &body, "audio/mpeg")?;
    if !resp.ok() {
        bail!(genapi::error_message("ElevenLabs", &resp, key));
    }
    if !looks_like_mp3(&resp.body) {
        bail!("ElevenLabs returned {} ({} bytes) instead of MP3 audio", resp.content_type, resp.body.len());
    }
    Ok(Generated { bytes: resp.body, content_type: resp.content_type, request_id: resp.request_id })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    pub voice_id: String,
    pub name: String,
    pub category: Option<String>,
    pub description: Option<String>,
    pub labels: Value,
    pub preview_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePage {
    pub voices: Vec<Voice>,
    pub has_more: bool,
    pub next_page_token: Option<String>,
}

pub fn voices_url(search: Option<&str>, page_size: u32, page_token: Option<&str>) -> String {
    let mut u = format!("{BASE}/v2/voices?page_size={}", page_size.clamp(1, 100));
    if let Some(s) = search.filter(|s| !s.trim().is_empty()) {
        u.push_str(&format!("&search={}", crate::library::http::encode(s.trim())));
    }
    if let Some(t) = page_token.filter(|s| !s.is_empty()) {
        u.push_str(&format!("&next_page_token={}", crate::library::http::encode(t)));
    }
    u
}

pub fn parse_voices(v: &Value) -> Result<VoicePage> {
    let arr = v.get("voices").and_then(Value::as_array).context("response has no `voices` array")?;
    let st = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    let voices = arr
        .iter()
        .filter_map(|o| {
            Some(Voice {
                voice_id: st(o, "voice_id")?,
                name: st(o, "name").unwrap_or_default(),
                category: st(o, "category"),
                description: st(o, "description").map(|d| d.chars().take(200).collect()),
                labels: o.get("labels").cloned().unwrap_or(json!({})),
                preview_url: st(o, "preview_url"),
            })
        })
        .collect();
    Ok(VoicePage { voices, has_more: v.get("has_more").and_then(Value::as_bool).unwrap_or(false), next_page_token: st(v, "next_page_token") })
}

pub fn list_voices(search: Option<&str>, page_size: u32, page_token: Option<&str>, key: &str) -> Result<VoicePage> {
    let resp = client(60).get(&voices_url(search, page_size, page_token), &Auth::Header("xi-api-key", key))?;
    if !resp.ok() {
        bail!(genapi::error_message("ElevenLabs", &resp, key));
    }
    parse_voices(&resp.json()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_shapes() {
        let (u, b) = build(GenKind::Sfx, &AudioRequest { text: "wooden door creak".into(), duration_s: Some(2.5), looped: false, prompt_influence: Some(0.6), ..Default::default() }).unwrap();
        assert_eq!(u, "https://api.elevenlabs.io/v1/sound-generation?output_format=mp3_44100_128");
        assert_eq!(b, json!({"text":"wooden door creak","loop":false,"model_id":"eleven_text_to_sound_v2","duration_seconds":2.5,"prompt_influence":0.6}));
        assert!(build(GenKind::Sfx, &AudioRequest { text: "x".into(), duration_s: Some(45.0), ..Default::default() }).is_err());

        let (u, b) = build(GenKind::Music, &AudioRequest { text: "cozy marimba exploration theme".into(), duration_s: Some(60.0), looped: true, seed: Some(7), instrumental: true, ..Default::default() }).unwrap();
        assert_eq!(u, "https://api.elevenlabs.io/v1/music?output_format=mp3_44100_128");
        assert_eq!(b["music_length_ms"], 60_000);
        assert_eq!(b["force_instrumental"], true);
        assert!(b.get("seed").is_none(), "seed cannot be combined with prompt");
        assert!(b["prompt"].as_str().unwrap().contains("Seamless loop"));
        assert!(build(GenKind::Music, &AudioRequest { text: "x".into(), duration_s: Some(1.0), ..Default::default() }).is_err());

        let (u, b) = build(GenKind::Voice, &AudioRequest { text: "Halt! Who goes there?".into(), voice_id: Some("JBFqnCBsd6RMkjVDRZzb".into()), seed: Some(42), ..Default::default() }).unwrap();
        assert_eq!(u, "https://api.elevenlabs.io/v1/text-to-speech/JBFqnCBsd6RMkjVDRZzb?output_format=mp3_44100_128");
        assert_eq!(b, json!({"text":"Halt! Who goes there?","model_id":"eleven_multilingual_v2","seed":42}));
        assert!(build(GenKind::Voice, &AudioRequest { text: "x".into(), voice_id: Some("../../v1/user".into()), ..Default::default() }).is_err(), "no path injection");
        assert!(build(GenKind::Voice, &AudioRequest { text: "x".into(), ..Default::default() }).is_err());
        assert!(build(GenKind::Sfx, &AudioRequest { text: " ".into(), ..Default::default() }).is_err());
        for (u, _) in [build(GenKind::Sfx, &AudioRequest { text: "a".into(), ..Default::default() }).unwrap()] {
            genapi::check_api_url(&u).unwrap();
        }
    }

    /// Trimmed copy of the documented `GET /v2/voices` 200 example.
    #[test]
    fn parses_voices() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/genapi/elevenlabs-voices-200.json")).unwrap();
        let p = parse_voices(&v).unwrap();
        assert_eq!(p.voices.len(), 2);
        assert_eq!(p.voices[0].voice_id, "21m00Tcm4TlvDq8ikWAM");
        assert_eq!(p.voices[0].labels["accent"], "american");
        assert!(p.has_more && p.next_page_token.as_deref() == Some("tok_2"));
        assert_eq!(voices_url(Some("old wizard"), 500, None), "https://api.elevenlabs.io/v2/voices?page_size=100&search=old%20wizard");
        assert!(looks_like_mp3(b"ID3\x04\x00") && looks_like_mp3(&[0xFF, 0xFB, 0x90]) && !looks_like_mp3(b"{\"detail\""));
    }

    /// Live calls (need ELEVENLABS_API_KEY; use a few credits): `cargo test -p studio-media -- --ignored elevenlabs_live`.
    #[test]
    #[ignore]
    fn elevenlabs_live() {
        let key = genapi::api_key(KEY_ENV).unwrap();
        let page = list_voices(None, 5, None, &key).unwrap();
        assert!(!page.voices.is_empty());
        let g = generate(GenKind::Sfx, &AudioRequest { text: "short soft UI click".into(), duration_s: Some(0.5), ..Default::default() }, &key).unwrap();
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("click.mp3");
        std::fs::write(&p, &g.bytes).unwrap();
        assert!(crate::audio::analyze(&p).unwrap().duration_s > 0.3);
    }
}
