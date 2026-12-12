//! ElevenLabs dubbing, timestamped text-to-speech and forced alignment — for localized voice
//! lines (`voice_dub`) and lip-sync timings (`lipsync_generate`).
//!
//! Endpoints (api.elevenlabs.io/openapi.json, checked 2026-12-11):
//!
//! | call | request | response |
//! |---|---|---|
//! | dub | `POST /v1/dubbing` multipart `file, source_lang, target_lang, num_speakers, watermark, name, mode, drop_background_audio` | `{dubbing_id, expected_duration_sec}` |
//! | status | `GET /v1/dubbing/{id}` | `{dubbing_id, name, status: "dubbing"\|"dubbed"\|"failed", target_languages, error}` |
//! | download | `GET /v1/dubbing/{id}/audio/{language_code}` | `audio/mpeg` (425 while not ready) |
//! | TTS + timings | `POST /v1/text-to-speech/{voice}/with-timestamps?output_format=…` `{text, model_id, language_code?}` | `{audio_base64, alignment:{characters, character_start_times_seconds, character_end_times_seconds}, normalized_alignment}` |
//! | forced alignment | `POST /v1/forced-alignment` multipart `file, text` | `{characters:[{text,start,end}], words:[{text,start,end,loss}], loss}` |
//!
//! Language codes: ElevenLabs expects ISO 639-1 (`pt`, `zh`); locales like `pt-BR` /
//! `zh-Hans` are reduced to their language subtag ([`lang_code`]).

use crate::audio::{self, MasterReport};
use crate::audiogen::{self, AudioRequest, GenKind, BASE, OUTPUT_FORMAT};
use crate::genapi::{self, ApiClient, Auth};
use crate::lipsync::{CharTimings, WordTiming};
use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_AUDIO: u64 = 64 << 20;
/// Forced alignment and dubbing upload limits we enforce before sending (the API's are larger).
pub const MAX_UPLOAD: u64 = 50 << 20;

/// `pt-BR` → `pt`, `zh-Hans` → `zh`, `FR` → `fr`.
pub fn lang_code(locale: &str) -> String {
    locale.split(['-', '_']).next().unwrap_or(locale).trim().to_ascii_lowercase()
}

fn client(timeout_s: u64) -> ApiClient {
    ApiClient::new(MAX_AUDIO, Duration::from_secs(timeout_s))
}

fn auth(key: &str) -> Auth<'_> {
    Auth::Header("xi-api-key", key)
}

/// Dubbing ids are opaque alphanumeric tokens; refuse anything that could change the URL path.
pub fn dub_id_ok(id: &str) -> Result<()> {
    if id.len() < 6 || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        bail!("dubbing id `{id}` is not valid");
    }
    Ok(())
}

fn lang_ok(l: &str) -> Result<()> {
    if !(2..=3).contains(&l.len()) || !l.chars().all(|c| c.is_ascii_lowercase()) {
        bail!("`{l}` is not an ISO 639 language code");
    }
    Ok(())
}

fn content_type_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        _ => "application/octet-stream",
    }
}

fn read_upload(path: &Path) -> Result<(Vec<u8>, String)> {
    let len = std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?.len();
    if len > MAX_UPLOAD {
        bail!("{} is {} MB — over the {} MB upload limit", path.display(), len >> 20, MAX_UPLOAD >> 20);
    }
    let name = path.file_name().and_then(|n| n.to_str()).filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))).unwrap_or("clip.wav").to_owned();
    Ok((std::fs::read(path)?, name))
}

// ------------------------------------------------------------------ dubbing

/// Form fields for `POST /v1/dubbing` (one voice line → one target language).
pub fn dub_fields(source_lang: &str, target_lang: &str, name: &str) -> Result<Vec<(&'static str, String)>> {
    lang_ok(source_lang)?;
    lang_ok(target_lang)?;
    if source_lang == target_lang {
        bail!("source and target language are both `{source_lang}`");
    }
    let name: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || "._- ".contains(*c)).take(80).collect();
    Ok(vec![
        ("source_lang", source_lang.into()),
        ("target_lang", target_lang.into()),
        ("num_speakers", "1".into()),
        ("watermark", "false".into()),
        ("mode", "automatic".into()),
        ("drop_background_audio", "false".into()),
        ("name", if name.is_empty() { "gamedev-studio voice line".into() } else { name }),
    ])
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DubCreated {
    pub dubbing_id: String,
    pub expected_duration_sec: f64,
}

pub fn parse_dub_created(v: &Value) -> Result<DubCreated> {
    let id = v["dubbing_id"].as_str().context("response has no dubbing_id")?.to_owned();
    dub_id_ok(&id)?;
    Ok(DubCreated { dubbing_id: id, expected_duration_sec: v["expected_duration_sec"].as_f64().unwrap_or(0.0) })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DubState {
    Dubbing,
    Dubbed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DubStatus {
    pub state: DubState,
    /// The API's raw status string.
    pub status: String,
    pub target_languages: Vec<String>,
    pub error: Option<String>,
}

pub fn parse_dub_status(v: &Value) -> Result<DubStatus> {
    let status = v["status"].as_str().context("response has no status")?.to_owned();
    let error = v["error"].as_str().filter(|e| !e.is_empty()).map(str::to_owned);
    let state = match status.as_str() {
        "dubbed" | "completed" | "ready" => DubState::Dubbed,
        "failed" | "error" | "cancelled" => DubState::Failed,
        _ if error.is_some() => DubState::Failed,
        _ => DubState::Dubbing,
    };
    let target_languages = v["target_languages"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    Ok(DubStatus { state, status, target_languages, error })
}

pub fn dub_create(clip: &Path, source_lang: &str, target_lang: &str, name: &str, key: &str) -> Result<DubCreated> {
    let fields = dub_fields(source_lang, target_lang, name)?;
    let (bytes, file_name) = read_upload(clip)?;
    let resp = client(300).post_multipart(&format!("{BASE}/v1/dubbing"), &auth(key), &fields, &[("file", &file_name, content_type_for(clip), &bytes)], "application/json")?;
    if !resp.ok() {
        bail!(genapi::error_message("ElevenLabs", &resp, key));
    }
    parse_dub_created(&resp.json()?)
}

pub fn dub_status(id: &str, key: &str) -> Result<DubStatus> {
    dub_id_ok(id)?;
    let resp = client(60).get(&format!("{BASE}/v1/dubbing/{id}"), &auth(key))?;
    if !resp.ok() {
        bail!(genapi::error_message("ElevenLabs", &resp, key));
    }
    parse_dub_status(&resp.json()?)
}

/// `Ok(None)` while the dub is not ready yet (HTTP 425).
pub fn dub_download(id: &str, lang: &str, key: &str) -> Result<Option<Vec<u8>>> {
    dub_id_ok(id)?;
    lang_ok(lang)?;
    let resp = client(300).get_bytes(&format!("{BASE}/v1/dubbing/{id}/audio/{lang}"), &auth(key), "audio/mpeg")?;
    if resp.status == 425 {
        return Ok(None);
    }
    if !resp.ok() {
        bail!(genapi::error_message("ElevenLabs", &resp, key));
    }
    if resp.content_type.starts_with("video/") {
        bail!("ElevenLabs returned a video ({}) for an audio dub", resp.content_type);
    }
    if !audiogen::looks_like_mp3(&resp.body) {
        bail!("ElevenLabs returned {} ({} bytes) instead of MP3 audio", resp.content_type, resp.body.len());
    }
    Ok(Some(resp.body))
}

// ------------------------------------------------------------------ TTS with timestamps

/// URL + body for `/with-timestamps` (validated like plain TTS).
pub fn tts_timestamps_request(text: &str, voice_id: &str, model: Option<&str>, language: Option<&str>) -> Result<(String, Value)> {
    let req = AudioRequest { text: text.trim().to_owned(), voice_id: Some(voice_id.to_owned()), model_id: model.filter(|m| !m.is_empty()).map(str::to_owned), ..Default::default() };
    let (_, mut body) = audiogen::build(GenKind::Voice, &req)?;
    if let Some(l) = language {
        let l = lang_code(l);
        lang_ok(&l)?;
        body["language_code"] = json!(l);
    }
    Ok((format!("{BASE}/v1/text-to-speech/{voice_id}/with-timestamps?output_format={OUTPUT_FORMAT}"), body))
}

/// The alignment object (`characters` + start/end arrays) → timings.
pub fn parse_char_alignment(a: &Value) -> Option<CharTimings> {
    let chars: Vec<String> = a["characters"].as_array()?.iter().map(|c| c.as_str().unwrap_or(" ").to_owned()).collect();
    let nums = |k: &str| -> Option<Vec<f64>> { a[k].as_array().map(|v| v.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect()) };
    let (start, end) = (nums("character_start_times_seconds")?, nums("character_end_times_seconds")?);
    if start.len() != chars.len() || end.len() != chars.len() {
        return None;
    }
    Some(CharTimings { chars, start, end })
}

/// `(mp3 bytes, timings)` — `alignment` (the text as sent) wins over `normalized_alignment`.
pub fn parse_tts_timestamps(v: &Value) -> Result<(Vec<u8>, Option<CharTimings>)> {
    let b64 = v["audio_base64"].as_str().context("response has no audio_base64")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).context("audio_base64 is not valid base64")?;
    let timings = parse_char_alignment(&v["alignment"]).or_else(|| parse_char_alignment(&v["normalized_alignment"]));
    Ok((bytes, timings))
}

pub fn tts_with_timestamps(text: &str, voice_id: &str, model: Option<&str>, language: Option<&str>, key: &str) -> Result<(Vec<u8>, Option<CharTimings>, Option<String>)> {
    let (url, body) = tts_timestamps_request(text, voice_id, model, language)?;
    let resp = client(300).post_json(&url, &auth(key), &body, "application/json")?;
    if !resp.ok() {
        bail!(genapi::error_message("ElevenLabs", &resp, key));
    }
    let (bytes, timings) = parse_tts_timestamps(&resp.json()?)?;
    if !audiogen::looks_like_mp3(&bytes) {
        bail!("ElevenLabs returned {} bytes of non-MP3 audio", bytes.len());
    }
    Ok((bytes, timings, resp.request_id))
}

// ------------------------------------------------------------------ forced alignment

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alignment {
    pub chars: CharTimings,
    pub words: Vec<WordTiming>,
    /// Average alignment loss (lower is better).
    pub loss: f64,
}

pub fn parse_forced_alignment(v: &Value) -> Result<Alignment> {
    let arr = v["characters"].as_array().context("response has no characters")?;
    let mut t = CharTimings::default();
    for c in arr {
        t.chars.push(c["text"].as_str().unwrap_or(" ").to_owned());
        t.start.push(c["start"].as_f64().unwrap_or(0.0));
        t.end.push(c["end"].as_f64().unwrap_or(0.0));
    }
    let words = v["words"]
        .as_array()
        .map(|a| a.iter().map(|w| WordTiming { text: w["text"].as_str().unwrap_or("").to_owned(), start: w["start"].as_f64().unwrap_or(0.0), end: w["end"].as_f64().unwrap_or(0.0) }).collect())
        .unwrap_or_else(|| t.words());
    Ok(Alignment { chars: t, words, loss: v["loss"].as_f64().unwrap_or(0.0) })
}

pub fn forced_alignment(clip: &Path, text: &str, key: &str) -> Result<Alignment> {
    let text = text.trim();
    if text.is_empty() {
        bail!("forced alignment needs the line's text");
    }
    if text.chars().count() > 5000 {
        bail!("line text is too long to align (5000 characters max)");
    }
    let (bytes, file_name) = read_upload(clip)?;
    let resp = client(300).post_multipart(&format!("{BASE}/v1/forced-alignment"), &auth(key), &[("text", text.to_owned())], &[("file", &file_name, content_type_for(clip), &bytes)], "application/json")?;
    if !resp.ok() {
        bail!(genapi::error_message("ElevenLabs", &resp, key));
    }
    parse_forced_alignment(&resp.json()?)
}

// ------------------------------------------------------------------ one dubbed line

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// Text-to-speech of the translated line in the character's voice (timestamps included).
    Tts,
    /// ElevenLabs Dubbing of the source clip (keeps the performance, translates the audio).
    Dub,
}

impl Method {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tts" | "text" => Some(Method::Tts),
            "dub" | "dubbing" => Some(Method::Dub),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DubLineSpec {
    pub line_id: String,
    pub locale: String,
    pub method: Method,
    /// Translated text (TTS); ignored for `Dub`.
    pub text: String,
    pub voice_id: String,
    pub model: Option<String>,
    pub source_clip: PathBuf,
    pub source_locale: String,
    /// Mastered `<lineId>.wav` goes here.
    pub out_dir: PathBuf,
    /// Raw `<lineId>.mp3` from the API goes here.
    pub raw_dir: PathBuf,
    pub poll: Duration,
    pub timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct DubLineResult {
    pub wav: PathBuf,
    pub raw: PathBuf,
    pub duration_s: f64,
    pub source_duration_s: f64,
    pub lufs: Option<f64>,
    pub source_lufs: Option<f64>,
    pub request_id: Option<String>,
    pub dubbing_id: Option<String>,
    /// Character timings on the mastered clip's timeline (TTS only).
    pub timings: Option<CharTimings>,
    pub report: MasterReport,
}

/// Generate one localized line, master it to the source line's loudness and return both
/// durations for the length check. `cancelled` is polled while a dub job runs.
pub fn dub_line(spec: &DubLineSpec, key: &str, cancelled: &dyn Fn() -> bool) -> Result<DubLineResult> {
    crate::voice_batch::line_id_ok(&spec.line_id)?;
    let src = audio::analyze(&spec.source_clip).with_context(|| format!("reading the source clip {}", spec.source_clip.display()))?;
    let (bytes, timings, request_id, dubbing_id) = match spec.method {
        Method::Tts => {
            if spec.text.trim().is_empty() {
                bail!("no {} translation for line {} — translate the Dialogue table first", spec.locale, spec.line_id);
            }
            let (b, t, rid) = tts_with_timestamps(&spec.text, &spec.voice_id, spec.model.as_deref(), Some(&spec.locale), key)?;
            (b, t, rid, None)
        }
        Method::Dub => {
            let job = dub_create(&spec.source_clip, &lang_code(&spec.source_locale), &lang_code(&spec.locale), &format!("{} {}", spec.line_id, spec.locale), key)?;
            let started = Instant::now();
            let lang = lang_code(&spec.locale);
            let bytes = loop {
                if cancelled() {
                    bail!("cancelled");
                }
                if started.elapsed() > spec.timeout {
                    bail!("dubbing {} did not finish within {} s", job.dubbing_id, spec.timeout.as_secs());
                }
                std::thread::sleep(spec.poll);
                let st = dub_status(&job.dubbing_id, key)?;
                match st.state {
                    DubState::Failed => bail!("dubbing {} failed: {}", job.dubbing_id, st.error.unwrap_or(st.status)),
                    DubState::Dubbing => continue,
                    DubState::Dubbed => {
                        if let Some(b) = dub_download(&job.dubbing_id, &lang, key)? {
                            break b;
                        }
                    }
                }
            };
            (bytes, None, None, Some(job.dubbing_id))
        }
    };
    std::fs::create_dir_all(&spec.raw_dir)?;
    std::fs::create_dir_all(&spec.out_dir)?;
    let raw = spec.raw_dir.join(format!("{}.mp3", spec.line_id));
    std::fs::write(&raw, &bytes).with_context(|| format!("writing {}", raw.display()))?;
    let mut mo = crate::voice_batch::master_options(&spec.out_dir);
    // loudness match: the dub plays where the source line plays
    if let Some(l) = src.integrated_lufs.filter(|l| l.is_finite()) {
        mo.target_lufs = Some(l as f32);
    }
    let report = audio::master(&raw, &mo)?;
    let timings = timings.map(|t| t.shifted(report.trimmed_start_s));
    Ok(DubLineResult {
        wav: report.output.clone(),
        raw,
        duration_s: report.after.duration_s,
        source_duration_s: src.duration_s,
        lufs: report.after.integrated_lufs,
        source_lufs: src.integrated_lufs,
        request_id,
        dubbing_id,
        timings,
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/genapi").join(name);
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn language_codes_and_dub_form() {
        assert_eq!(lang_code("pt-BR"), "pt");
        assert_eq!(lang_code("zh-Hans"), "zh");
        assert_eq!(lang_code("FR"), "fr");
        let f = dub_fields("en", "fr", "k_1 fr").unwrap();
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!((get("source_lang"), get("target_lang"), get("num_speakers"), get("watermark")), (Some("en"), Some("fr"), Some("1"), Some("false")));
        assert!(dub_fields("en", "en", "x").is_err());
        assert!(dub_fields("en", "pt-BR", "x").is_err(), "callers pass language codes, not locales");
        assert!(dub_fields("en", "f\"r", "x").is_err());
        assert_eq!(dub_fields("en", "de", "a\"b\r\nc").unwrap().last().unwrap().1, "abc", "name sanitised");
        assert!(dub_id_ok("21m00Tcm4TlvDq8ikWAM").is_ok() && dub_id_ok("../v1/user").is_err() && dub_id_ok("abc").is_err());
        assert_eq!(Method::parse("Dubbing"), Some(Method::Dub));
    }

    /// Documented examples (OpenAPI `example`s) for the 200 shapes; live error bodies for 401/404/422.
    #[test]
    fn parses_dubbing_responses() {
        let c = parse_dub_created(&fixture("elevenlabs-dubbing-200.json")).unwrap();
        assert_eq!(c, DubCreated { dubbing_id: "21m00Tcm4TlvDq8ikWAM".into(), expected_duration_sec: 127.5 });
        let s = parse_dub_status(&fixture("elevenlabs-dubbing-status-200.json")).unwrap();
        assert_eq!(s.state, DubState::Dubbed);
        assert_eq!(s.target_languages, vec!["es", "fr", "de"]);
        assert_eq!(parse_dub_status(&json!({"status": "dubbing"})).unwrap().state, DubState::Dubbing);
        assert_eq!(parse_dub_status(&json!({"status": "dubbing", "error": "bad audio"})).unwrap().state, DubState::Failed);
        assert!(parse_dub_created(&json!({"dubbing_id": "../x"})).is_err());
        let err = |name: &str, status: u16| {
            let r = genapi::ApiResponse { status, content_type: "application/json".into(), body: serde_json::to_vec(&fixture(name)).unwrap(), request_id: None };
            genapi::error_message("ElevenLabs", &r, "k")
        };
        assert!(err("elevenlabs-dubbing-401.json", 401).contains("Neither authorization header nor xi-api-key"));
        assert!(err("elevenlabs-dubbing-404.json", 404).contains("Dubbing with id 'abc123' not found"));
        assert!(err("elevenlabs-forced-alignment-422.json", 422).contains("body.file: Field required"));
    }

    #[test]
    fn parses_timestamps_and_alignment() {
        let mut v = fixture("elevenlabs-tts-timestamps-200.json");
        v["audio_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(b"ID3\x04fake"));
        let (bytes, t) = parse_tts_timestamps(&v).unwrap();
        assert!(bytes.starts_with(b"ID3"));
        let t = t.unwrap();
        assert_eq!(t.chars.concat(), "Hello");
        assert_eq!((t.start[0], t.end[4]), (0.0, 0.5));
        assert!(parse_char_alignment(&json!({"characters": ["a"], "character_start_times_seconds": [], "character_end_times_seconds": []})).is_none(), "length mismatch");
        let (u, b) = tts_timestamps_request("Bonjour.", "JBFqnCBsd6RMkjVDRZzb", None, Some("fr-CA")).unwrap();
        assert_eq!(u, "https://api.elevenlabs.io/v1/text-to-speech/JBFqnCBsd6RMkjVDRZzb/with-timestamps?output_format=mp3_44100_128");
        assert_eq!(b["language_code"], "fr");
        assert_eq!(b["model_id"], "eleven_multilingual_v2");
        assert!(tts_timestamps_request("x", "../x", None, None).is_err());
        genapi::check_api_url(&u).unwrap();
        let a = parse_forced_alignment(&fixture("elevenlabs-forced-alignment-200.json")).unwrap();
        assert_eq!(a.chars.chars.concat(), "Hi there");
        assert_eq!(a.words.len(), 2);
        assert!((a.words[1].start - 0.36).abs() < 1e-9 && a.loss > 0.0);
    }

    /// Live calls (need ELEVENLABS_API_KEY; cost credits):
    /// `cargo test -p studio-media -- --ignored dubbing_live`.
    #[test]
    #[ignore]
    fn dubbing_live() {
        let key = genapi::api_key(audiogen::KEY_ENV).unwrap();
        let voice = audiogen::list_voices(None, 1, None, &key).unwrap().voices[0].voice_id.clone();
        let (bytes, t, _) = tts_with_timestamps("Hello there.", &voice, None, Some("en"), &key).unwrap();
        assert!(t.is_some() && audiogen::looks_like_mp3(&bytes));
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hello.mp3");
        std::fs::write(&p, &bytes).unwrap();
        let a = forced_alignment(&p, "Hello there.", &key).unwrap();
        assert!(a.words.len() >= 2);
        let job = dub_create(&p, "en", "fr", "studio live test", &key).unwrap();
        let st = dub_status(&job.dubbing_id, &key).unwrap();
        assert!(matches!(st.state, DubState::Dubbing | DubState::Dubbed));
    }
}
