//! Localized voice dubbing: every voiced ink line × every target locale.
//!
//! Two methods (selectable per run, default from `[dubbing]` in `.gamedev-agent/project.toml`):
//!
//! * **tts** — text-to-speech of the line's translation (the `Dialogue` string table that
//!   `dialogue_lines syncSubtitles` writes and the localization autopilot translates) in the
//!   character's ElevenLabs voice. Billed per character; comes with character timings, so the
//!   lip-sync track is exact.
//! * **dub** — ElevenLabs Dubbing of the source clip (keeps the performance; needs no
//!   translation). Billed per minute of source audio; lip-sync falls back to the audio estimate.
//!
//! Every dubbed clip is mastered to the source line's loudness, length-checked against the
//! source (more than `max_growth_pct` longer → "too long", it may not fit lip-sync, subtitles or
//! the scene timing) and gets a `<lineId>.provenance.json` (`kind: "dub"`, `dubHash`) and a
//! `<lineId>.visemes.json`. Studio runs stage clips under [`STAGE_DIR`] and queue them in
//! [`PENDING_FILE`] for review (A/B against the source, Accept / Reject per line or locale;
//! Accept moves them to `Assets/_Project/Audio/Voice/<locale>/`). Agent runs stage in their
//! `_Staging/<idea>/audio/voice/<locale>/` folder and go through the Tier-2 review.
//!
//! Pure planning here — the network calls and audio work live in studio-media `dubbing`.

use crate::capabilities::ProjectCapabilities;
use crate::engine::Studio;
use crate::events::Level;
use crate::l10n::{self, Tables};
use crate::narrative::characters::Character;
use crate::narrative::lines::{DialogueLine, LineKind};
use crate::narrative::voice::{self, ExistingClip};
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

pub const SETTINGS_TABLE: &str = "dubbing";
/// Accepted dubs: `Assets/_Project/Audio/Voice/<locale>/<lineId>.wav`.
pub const DUB_DIR: &str = "Assets/_Project/Audio/Voice";
/// Studio-run dubs waiting for review (`<locale>/<lineId>.wav`).
pub const STAGE_DIR: &str = ".gamedev-studio/dubbing/staged";
pub const RAW_DIR: &str = ".gamedev-studio/dubbing/raw";
pub const PENDING_FILE: &str = ".gamedev-studio/dubbing/pending.json";
/// Hard cap of clips per run (cost guard).
pub const MAX_PER_RUN: usize = 200;
/// Maximum size of a WAV with an interactive waveform receipt.
pub const WAVEFORM_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Dub clips searched for in these roots (plus [`STAGE_DIR`]).
pub const DUB_ROOTS: &[&str] = &["Assets/_Project/Audio", "_Staging", STAGE_DIR];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DubMethod {
    Tts,
    Dub,
}

impl DubMethod {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tts" | "text" | "text-to-speech" => Some(DubMethod::Tts),
            "dub" | "dubbing" => Some(DubMethod::Dub),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DubMethod::Tts => "tts",
            DubMethod::Dub => "dub",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DubMethod::Tts => "Translated text → character voice (TTS)",
            DubMethod::Dub => "Dub the source recording (ElevenLabs Dubbing)",
        }
    }
}

/// `[dubbing]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DubSettings {
    pub method: DubMethod,
    /// Multilingual TTS model when the character has none.
    pub model: String,
    /// Flag dubs longer than the source by more than this many percent.
    pub max_growth_pct: u32,
    /// Locales to dub (empty = the localization settings' target locales).
    pub locales: Vec<String>,
    /// Dubbing API: poll interval / give-up time per line.
    pub poll_s: u64,
    pub timeout_s: u64,
}

impl Default for DubSettings {
    fn default() -> Self {
        Self { method: DubMethod::Tts, model: "eleven_multilingual_v2".into(), max_growth_pct: 25, locales: vec![], poll_s: 5, timeout_s: 600 }
    }
}

impl DubSettings {
    pub fn load(root: &Path) -> Self {
        ProjectCapabilities::feature(root, SETTINGS_TABLE)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        ProjectCapabilities::set_feature(root, SETTINGS_TABLE, self)
    }

    pub fn validate(&self) -> Result<()> {
        for l in &self.locales {
            if !l10n::valid_locale(l) {
                bail!("`{l}` is not a locale code (e.g. fr, de, ja, pt-BR)");
            }
        }
        if !(5..=300).contains(&self.max_growth_pct) {
            bail!("max_growth_pct must be 5..300");
        }
        if !regex::Regex::new(r"^[a-z0-9_]{2,64}$").unwrap().is_match(&self.model) {
            bail!("model `{}` is not a valid ElevenLabs model id", self.model);
        }
        Ok(())
    }

    /// Target locales: this table's list, else the localization targets (never the source).
    pub fn targets(&self, l10n: &l10n::L10nSettings) -> Vec<String> {
        let base = if self.locales.is_empty() { l10n.locales.clone() } else { self.locales.clone() };
        base.into_iter().filter(|l| l != &l10n.source && l != l10n::PSEUDO_LOCALE).collect()
    }
}

/// `Assets/_Project/Audio/Voice/fr/k_1.wav`.
pub fn dub_rel(locale: &str, line_id: &str) -> String {
    format!("{DUB_DIR}/{locale}/{line_id}.wav")
}

pub fn staged_rel(locale: &str, line_id: &str) -> String {
    format!("{STAGE_DIR}/{locale}/{line_id}.wav")
}

/// What a dub was made from: method + (translation or source clip) + voice + model + locale.
pub fn dub_hash(method: DubMethod, input: &str, voice_id: &str, model: &str, locale: &str) -> String {
    let h = Sha256::digest(format!("{}\0{}\0{voice_id}\0{model}\0{locale}", method.as_str(), input.trim()).as_bytes());
    h.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------ translations

/// `lineId → locale → text` from the `Dialogue` string table.
pub type Translations = BTreeMap<String, BTreeMap<String, String>>;

/// Remove the `Speaker: ` prefix the subtitle sync writes (`Ann: Hello.`) — only when the source
/// value has one too, so a translated line that happens to contain a colon is kept.
pub fn strip_speaker(value: &str, source_value: &str) -> String {
    let has_prefix = |s: &str| s.split_once(": ").is_some_and(|(p, _)| !p.is_empty() && p.chars().count() <= 40 && !p.contains(['.', '!', '?', '\n']));
    if has_prefix(source_value) && has_prefix(value) {
        value.split_once(": ").map(|(_, t)| t.trim().to_owned()).unwrap_or_default()
    } else {
        value.trim().to_owned()
    }
}

pub fn translations_from_tables(tables: &Tables, source: &str) -> Translations {
    let mut out = Translations::new();
    for c in tables.collections.iter().filter(|c| c.name == crate::narrative::SUBTITLE_TABLE) {
        for e in &c.entries {
            let src = e.value(source).unwrap_or("");
            for (loc, v) in &e.values {
                if loc == source || v.trim().is_empty() {
                    continue;
                }
                out.entry(e.key.clone()).or_default().insert(loc.clone(), strip_speaker(v, src));
            }
        }
    }
    out
}

/// Same from a `Docs/Localization/Dialogue.csv` round-trip file (key column + one per locale).
pub fn translations_from_csv(text: &str, source: &str) -> Result<Translations> {
    let sheet = l10n::from_csv(text)?;
    let mut out = Translations::new();
    for (key, values) in &sheet.rows {
        let src = values.get(source).map(String::as_str).unwrap_or("");
        for (loc, v) in values {
            if loc == source || v.trim().is_empty() {
                continue;
            }
            out.entry(key.clone()).or_default().insert(loc.clone(), strip_speaker(v, src));
        }
    }
    Ok(out)
}

/// Read the saved Dialogue export without contacting Unity.
pub fn saved_dialogue_translations(root: &Path) -> Result<Translations> {
    const MAX_CSV_BYTES: u64 = 8 * 1024 * 1024;
    let root = root.canonicalize()?;
    let csv = root.join(l10n::csv_rel(crate::narrative::SUBTITLE_TABLE)).canonicalize()?;
    if !csv.starts_with(&root) || !csv.is_file() {
        bail!("Dialogue export must be a file inside the current project");
    }
    let mut text = String::new();
    std::fs::File::open(csv)?.take(MAX_CSV_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_CSV_BYTES {
        bail!("Dialogue export exceeds the 8 MiB preview limit");
    }
    translations_from_csv(&text, &l10n::L10nSettings::load(&root).source)
}

// ------------------------------------------------------------------ index

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DubClip {
    pub line_id: String,
    pub locale: String,
    pub path: String,
    pub dub_hash: Option<String>,
    pub method: Option<DubMethod>,
    pub duration_s: f64,
    pub source_duration_s: f64,
    /// Under `_Staging/` or the studio's staging folder (not accepted yet).
    pub staged: bool,
    /// The spoken (translated) text, when the sidecar has it.
    pub text: Option<String>,
}

/// `(lineId, locale) → clip` for every dub with a `kind: "dub"` provenance sidecar
/// (accepted ones win over staged ones).
pub fn index_dubs(root: &Path) -> BTreeMap<(String, String), DubClip> {
    let mut out: BTreeMap<(String, String), DubClip> = BTreeMap::new();
    for r in DUB_ROOTS {
        let dir = root.join(r);
        if !dir.is_dir() {
            continue;
        }
        for e in walkdir::WalkDir::new(&dir).max_depth(8).into_iter().flatten() {
            let p = e.path();
            let Some(stem) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".provenance.json")) else { continue };
            let Ok(v) = std::fs::read_to_string(p).map_err(anyhow::Error::from).and_then(|t| Ok(serde_json::from_str::<Value>(&t)?)) else { continue };
            if v["kind"] != "dub" {
                continue;
            }
            let (Some(id), Some(loc)) = (v["lineId"].as_str(), v["locale"].as_str()) else { continue };
            let Some(clip) = ["wav", "ogg", "mp3"].iter().map(|x| p.with_file_name(format!("{stem}.{x}"))).find(|c| c.is_file()) else { continue };
            let rel = clip.strip_prefix(root).unwrap_or(&clip).to_string_lossy().replace('\\', "/");
            let staged = rel.starts_with("_Staging/") || rel.starts_with(".gamedev-studio/");
            let key = (id.to_owned(), loc.to_owned());
            if out.get(&key).is_some_and(|c| !c.staged && staged) {
                continue;
            }
            out.insert(
                key,
                DubClip {
                    line_id: id.into(),
                    locale: loc.into(),
                    path: rel,
                    dub_hash: v["dubHash"].as_str().map(str::to_owned),
                    method: v["method"].as_str().and_then(DubMethod::parse),
                    duration_s: v["durationS"].as_f64().unwrap_or(0.0),
                    source_duration_s: v["sourceDurationS"].as_f64().unwrap_or(0.0),
                    staged,
                    text: v["text"].as_str().map(str::to_owned),
                },
            );
        }
    }
    out
}

// ------------------------------------------------------------------ plan + status

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DubJob {
    pub line_id: String,
    pub locale: String,
    pub speaker: String,
    pub voice_id: String,
    pub model: String,
    pub method: DubMethod,
    /// Translation (TTS) or the source text (dub; for reference / alignment).
    pub text: String,
    pub source_text: String,
    pub source_clip: String,
    pub hash: String,
    /// Dub being replaced (input changed).
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DubPlan {
    pub jobs: Vec<DubJob>,
    pub locales: Vec<String>,
    pub up_to_date: usize,
    /// reason → count (`noSourceClip`, `needsTranslation`, `noVoice`, `pendingReview`, …).
    pub skipped: BTreeMap<String, usize>,
    pub deferred: usize,
    /// TTS characters to synthesise.
    pub chars: usize,
    /// Seconds of source audio sent to Dubbing.
    pub dub_seconds: f64,
}

#[derive(Debug, Clone, Default)]
pub struct DubFilter {
    pub locales: Vec<String>,
    pub line_ids: Vec<String>,
    pub speakers: Vec<String>,
    pub limit: Option<usize>,
    /// Override the settings' method.
    pub method: Option<DubMethod>,
}

/// Inputs every plan / status call needs.
pub struct DubInputs<'a> {
    pub lines: &'a [DialogueLine],
    pub chars: &'a [Character],
    /// Source clips (`voice::index_clips`).
    pub sources: &'a BTreeMap<String, ExistingClip>,
    /// Source clip durations in seconds (for estimates), when known.
    pub source_durations: &'a BTreeMap<String, f64>,
    pub dubs: &'a BTreeMap<(String, String), DubClip>,
    pub pending: &'a DubPending,
    pub translations: &'a Translations,
    pub settings: &'a DubSettings,
    pub targets: &'a [String],
}

fn source_clip_hash(c: &ExistingClip) -> String {
    c.hash.clone().unwrap_or_else(|| c.path.clone())
}

pub fn plan(inp: &DubInputs, f: &DubFilter) -> DubPlan {
    let method = f.method.unwrap_or(inp.settings.method);
    let limit = f.limit.unwrap_or(MAX_PER_RUN).min(MAX_PER_RUN);
    let locales: Vec<String> = if f.locales.is_empty() { inp.targets.to_vec() } else { inp.targets.iter().filter(|l| f.locales.contains(l)).cloned().collect() };
    let mut p = DubPlan { locales: locales.clone(), ..Default::default() };
    let skip = |p: &mut DubPlan, r: &str| *p.skipped.entry(r.into()).or_default() += 1;
    for l in inp.lines.iter().filter(|l| l.kind == LineKind::Line && !l.dynamic) {
        let Some(id) = &l.id else { continue };
        if !f.line_ids.is_empty() && !f.line_ids.contains(id) {
            continue;
        }
        let Some(speaker) = &l.speaker else { continue };
        if !f.speakers.is_empty() && !f.speakers.iter().any(|s| s.eq_ignore_ascii_case(speaker)) {
            continue;
        }
        for loc in &locales {
            let Some(src) = inp.sources.get(id) else {
                skip(&mut p, "noSourceClip");
                continue;
            };
            if inp.pending.items.iter().any(|x| &x.line_id == id && &x.locale == loc) {
                skip(&mut p, "pendingReview");
                continue;
            }
            let Some(c) = inp.chars.iter().find(|c| c.is(speaker)) else {
                skip(&mut p, "noCharacter");
                continue;
            };
            let voice = c.voice_id.clone().unwrap_or_default();
            let model = c.voice_model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| inp.settings.model.clone());
            let (text, input) = match method {
                DubMethod::Tts => {
                    let Some(t) = inp.translations.get(id).and_then(|m| m.get(loc)).filter(|t| !t.trim().is_empty()) else {
                        skip(&mut p, "needsTranslation");
                        continue;
                    };
                    if voice.is_empty() {
                        skip(&mut p, "noVoice");
                        continue;
                    }
                    (t.clone(), t.clone())
                }
                DubMethod::Dub => (l.text.clone(), source_clip_hash(src)),
            };
            let hash = dub_hash(method, &input, &voice, &model, loc);
            let existing = inp.dubs.get(&(id.clone(), loc.clone()));
            if existing.and_then(|d| d.dub_hash.as_deref()) == Some(hash.as_str()) {
                p.up_to_date += 1;
                continue;
            }
            if p.jobs.len() >= limit {
                p.deferred += 1;
                continue;
            }
            match method {
                DubMethod::Tts => p.chars += text.chars().count(),
                DubMethod::Dub => p.dub_seconds += inp.source_durations.get(id).copied().unwrap_or(0.0),
            }
            p.jobs.push(DubJob {
                line_id: id.clone(),
                locale: loc.clone(),
                speaker: c.name.clone(),
                voice_id: voice,
                model,
                method,
                text,
                source_text: l.text.clone(),
                source_clip: src.path.clone(),
                hash,
                replaces: existing.map(|d| d.path.clone()),
            });
        }
    }
    p
}

/// Cost preview for the confirmation dialog.
pub fn estimate(p: &DubPlan) -> String {
    if p.jobs.is_empty() {
        return format!("nothing to dub{}", skipped_text(p));
    }
    let locales: BTreeSet<&str> = p.jobs.iter().map(|j| j.locale.as_str()).collect();
    let mut s = format!("{} clip(s) in {} locale(s) ({})", p.jobs.len(), locales.len(), locales.into_iter().collect::<Vec<_>>().join(", "));
    if p.chars > 0 {
        s.push_str(&format!(" · ≈ {} characters of ElevenLabs text-to-speech", p.chars));
    }
    if p.dub_seconds > 0.0 {
        s.push_str(&format!(" · ≈ {:.1} min of source audio through ElevenLabs Dubbing", p.dub_seconds / 60.0));
    } else if p.jobs.iter().any(|j| j.method == DubMethod::Dub) {
        s.push_str(" · ElevenLabs Dubbing (billed per minute of source audio)");
    }
    if p.up_to_date > 0 {
        s.push_str(&format!(" · {} up to date", p.up_to_date));
    }
    if p.deferred > 0 {
        s.push_str(&format!(" · {} more after this run", p.deferred));
    }
    s.push_str(&skipped_text(p));
    s
}

fn skipped_text(p: &DubPlan) -> String {
    if p.skipped.is_empty() {
        return String::new();
    }
    let human = |k: &str| match k {
        "noSourceClip" => "no source clip (generate voices first)",
        "needsTranslation" => "need a translation (Translate missing strings)",
        "noVoice" => "speaker has no voiceId",
        "noCharacter" => "speaker has no character bible",
        "pendingReview" => "waiting for review",
        other => other,
    }
    .to_owned();
    format!(" · skipped: {}", p.skipped.iter().map(|(k, n)| format!("{n} {}", human(k))).collect::<Vec<_>>().join(", "))
}

/// Length check: `(ratio dub/source, flags)`.
pub fn duration_flags(duration_s: f64, source_s: f64, max_growth_pct: u32) -> (Option<f64>, Vec<String>) {
    if source_s <= 0.05 || duration_s <= 0.0 {
        return (None, vec![]);
    }
    let ratio = duration_s / source_s;
    let mut flags = vec![];
    let limit = 1.0 + max_growth_pct as f64 / 100.0;
    if ratio > limit {
        flags.push(format!("too long: {:+.0}% vs the source line ({:.2} s vs {:.2} s) — may break lip-sync, subtitles or scene timing", (ratio - 1.0) * 100.0, duration_s, source_s));
    }
    if ratio < 0.5 {
        flags.push(format!("much shorter than the source ({:.2} s vs {:.2} s) — check nothing was cut off", duration_s, source_s));
    }
    (Some(ratio), flags)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CellStatus {
    /// No dub yet (can be generated).
    Missing,
    /// TTS method and no translation for this locale.
    NeedsTranslation,
    /// The source line has no voice clip yet.
    NoSourceClip,
    /// Generated, waiting for Accept / Reject (studio queue or Tier-2).
    NeedsReview,
    Ready,
    /// Accepted but longer than allowed.
    TooLong,
    /// Accepted, but the translation / source / voice changed since.
    Stale,
    /// Last attempt failed.
    Failed,
}

impl CellStatus {
    pub fn label(self) -> &'static str {
        match self {
            CellStatus::Missing => "missing",
            CellStatus::NeedsTranslation => "needs translation",
            CellStatus::NoSourceClip => "no source clip",
            CellStatus::NeedsReview => "needs review",
            CellStatus::Ready => "ready",
            CellStatus::TooLong => "too long",
            CellStatus::Stale => "stale",
            CellStatus::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    pub locale: String,
    pub status: CellStatus,
    pub path: Option<String>,
    pub ratio: Option<f64>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub line_id: String,
    pub speaker: String,
    pub text: String,
    pub source_clip: Option<String>,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Matrix {
    pub locales: Vec<String>,
    pub rows: Vec<Row>,
    pub counts: BTreeMap<CellStatus, usize>,
}

/// Lines × locales status grid for the Dubbing panel and `voice_dub_status`.
pub fn matrix(inp: &DubInputs) -> Matrix {
    let method = inp.settings.method;
    let mut m = Matrix { locales: inp.targets.to_vec(), ..Default::default() };
    for l in inp.lines.iter().filter(|l| l.kind == LineKind::Line && !l.dynamic) {
        let (Some(id), Some(speaker)) = (&l.id, &l.speaker) else { continue };
        let src = inp.sources.get(id);
        let ch = inp.chars.iter().find(|c| c.is(speaker));
        let mut row = Row { line_id: id.clone(), speaker: speaker.clone(), text: l.text.clone(), source_clip: src.map(|s| s.path.clone()), cells: vec![] };
        for loc in inp.targets {
            let key = (id.clone(), loc.clone());
            let pend = inp.pending.items.iter().find(|x| &x.line_id == id && &x.locale == loc);
            let failed = inp.pending.failed.iter().find(|x| &x.line_id == id && &x.locale == loc);
            let dub = inp.dubs.get(&key);
            let translation = inp.translations.get(id).and_then(|t| t.get(loc));
            let cell = if let Some(pd) = pend {
                Cell { locale: loc.clone(), status: CellStatus::NeedsReview, path: Some(pd.staged.clone()), ratio: pd.ratio, note: pd.flags.first().cloned() }
            } else if let Some(d) = dub {
                let (ratio, flags) = duration_flags(d.duration_s, d.source_duration_s, inp.settings.max_growth_pct);
                let voice = ch.and_then(|c| c.voice_id.clone()).unwrap_or_default();
                let model = ch.and_then(|c| c.voice_model.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| inp.settings.model.clone());
                let m2 = d.method.unwrap_or(method);
                let input = match m2 {
                    DubMethod::Tts => translation.cloned().unwrap_or_default(),
                    DubMethod::Dub => src.map(source_clip_hash).unwrap_or_default(),
                };
                let current = dub_hash(m2, &input, &voice, &model, loc);
                let status = if d.staged {
                    CellStatus::NeedsReview
                } else if !input.is_empty() && d.dub_hash.as_deref().is_some_and(|h| h != current) {
                    CellStatus::Stale
                } else if !flags.is_empty() && ratio.is_some_and(|r| r > 1.0) {
                    CellStatus::TooLong
                } else {
                    CellStatus::Ready
                };
                Cell { locale: loc.clone(), status, path: Some(d.path.clone()), ratio, note: flags.into_iter().next() }
            } else if let Some(fl) = failed {
                Cell { locale: loc.clone(), status: CellStatus::Failed, path: None, ratio: None, note: Some(fl.error.clone()) }
            } else if src.is_none() {
                Cell { locale: loc.clone(), status: CellStatus::NoSourceClip, path: None, ratio: None, note: None }
            } else if method == DubMethod::Tts && translation.is_none_or(|t| t.trim().is_empty()) {
                Cell { locale: loc.clone(), status: CellStatus::NeedsTranslation, path: None, ratio: None, note: None }
            } else {
                Cell { locale: loc.clone(), status: CellStatus::Missing, path: None, ratio: None, note: None }
            };
            *m.counts.entry(cell.status).or_default() += 1;
            row.cells.push(cell);
        }
        m.rows.push(row);
    }
    m
}

// ------------------------------------------------------------------ provenance + review queue

#[derive(Debug, Clone, Default)]
pub struct DubOutcome {
    pub duration_s: f64,
    pub source_duration_s: f64,
    pub lufs: Option<f64>,
    pub source_lufs: Option<f64>,
    pub request_id: Option<String>,
    pub dubbing_id: Option<String>,
}

pub fn provenance(job: &DubJob, o: &DubOutcome, date: &str, role: &str, max_growth_pct: u32) -> Value {
    let (ratio, flags) = duration_flags(o.duration_s, o.source_duration_s, max_growth_pct);
    json!({
        "generator": "elevenlabs",
        "kind": "dub",
        "method": job.method.as_str(),
        "lineId": job.line_id,
        "locale": job.locale,
        "speaker": job.speaker,
        "voiceId": job.voice_id,
        "model": job.model,
        "text": job.text,
        "sourceText": job.source_text,
        "sourceClip": job.source_clip,
        "dubHash": job.hash,
        "durationS": o.duration_s,
        "sourceDurationS": o.source_duration_s,
        "ratio": ratio,
        "flags": flags,
        "lufs": o.lufs,
        "sourceLufs": o.source_lufs,
        "date": date,
        "requestId": o.request_id,
        "dubbingId": o.dubbing_id,
        "role": role,
        "license": "AI-generated with the ElevenLabs API under the account holder's ElevenLabs plan terms (commercial use depends on the plan)",
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingDub {
    pub line_id: String,
    pub locale: String,
    pub method: DubMethod,
    pub speaker: String,
    pub text: String,
    /// Project-relative staged clip.
    pub staged: String,
    pub source_clip: String,
    pub hash: String,
    pub duration_s: f64,
    pub source_duration_s: f64,
    pub ratio: Option<f64>,
    pub flags: Vec<String>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedDub {
    pub line_id: String,
    pub locale: String,
    pub error: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DubPending {
    pub items: Vec<PendingDub>,
    pub failed: Vec<FailedDub>,
}

impl DubPending {
    pub fn load(root: &Path) -> Self {
        Self::read(root).unwrap_or_default()
    }

    fn read(root: &Path) -> Result<Self> {
        let (path, _) = crate::guard::resolve_in_root(root, PENDING_FILE)?;
        if let Ok(meta) = path.symlink_metadata() {
            anyhow::ensure!(meta.is_file(), "Invalid pending dub file");
        }
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).context("Invalid pending dub file"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).context("Could not read pending dubs"),
        }
    }

    fn save(&self, root: &Path) -> Result<()> {
        let path = root.join(PENDING_FILE);
        let parent = path.parent().context("No review directory")?;
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&serde_json::to_vec_pretty(self)?)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }

    pub fn add(&mut self, item: PendingDub) {
        self.failed.retain(|f| !(f.line_id == item.line_id && f.locale == item.locale));
        self.items.retain(|x| !(x.line_id == item.line_id && x.locale == item.locale));
        self.items.push(item);
    }

    pub fn fail(&mut self, line_id: &str, locale: &str, error: &str, at_ms: i64) {
        self.failed.retain(|f| !(f.line_id == line_id && f.locale == locale));
        self.failed.push(FailedDub { line_id: line_id.into(), locale: locale.into(), error: error.chars().take(400).collect(), at_ms });
    }

    pub fn by_locale(&self) -> BTreeMap<String, usize> {
        let mut m = BTreeMap::new();
        for i in &self.items {
            *m.entry(i.locale.clone()).or_default() += 1;
        }
        m
    }
}

/// Holds the project’s single writer while generation or a decision changes the queue.
pub struct PendingWriter<'a> {
    root: &'a Path,
    lock: std::fs::File,
}

impl<'a> PendingWriter<'a> {
    pub fn open(root: &'a Path) -> Result<Self> {
        let (path, _) = crate::guard::resolve_in_root(root, ".gamedev-studio/dubbing/pending.lock")?;
        std::fs::create_dir_all(path.parent().context("No review directory")?)?;
        if let Ok(meta) = path.symlink_metadata() {
            anyhow::ensure!(meta.is_file(), "Invalid pending dub lock");
        }
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        lock.try_lock().context("Another dubbing operation is updating this project")?;
        Ok(Self { root, lock })
    }

    pub fn read(&self) -> Result<DubPending> {
        DubPending::read(self.root)
    }

    pub fn save(&self, pending: &DubPending) -> Result<()> {
        pending.save(self.root)
    }

    /// Check the exact row or exact locale batch the reviewer saw before touching assets.
    pub fn decide(
        &self,
        line: Option<&str>,
        locale: &str,
        reviewed: &[PendingDub],
        accept_dub: bool,
        waveform_digest: Option<&str>,
    ) -> Result<String> {
        let mut pending = self.read()?;
        let current = pending.items.iter().filter(|item| {
            item.locale == locale && line.is_none_or(|id| item.line_id == id)
        });
        anyhow::ensure!(
            !reviewed.is_empty() && current.eq(reviewed),
            "Pending dubs changed. Read saved Dialogue before deciding."
        );
        if let Some(digest) = waveform_digest {
            let take = reviewed.first().context("No reviewed recording")?;
            let (clip, _) = crate::guard::resolve_in_root(self.root, &take.staged)?;
            let meta = clip.symlink_metadata().context(
                "Staged recording is unavailable. Refresh waveforms before deciding.",
            )?;
            anyhow::ensure!(
                meta.is_file()
                    && meta.len() <= WAVEFORM_MAX_BYTES
                    && crate::review::sha256_file(&clip)? == digest,
                "Staged recording changed. Refresh waveforms before deciding."
            );
        }
        let before = pending.clone();
        let outcome = match line {
            Some(id) if accept_dub => accept(self.root, &mut pending, id, locale)
                .map(|path| format!("accepted → {path}")),
            Some(id) => reject(self.root, &mut pending, id, locale)
                .map(|_| format!("{id} / {locale} rejected")),
            None => decide_locale(self.root, &mut pending, locale, accept_dub).map(|count| {
                let action = if accept_dub { "accepted" } else { "rejected" };
                format!("{locale}: {count} dub(s) {action}")
            }),
        };
        // The existing action can have updated the queue even when a later
        // file in the locale fails. Do not overwrite it using a stale snapshot.
        if pending != before {
            self.save(&pending).context(
                "Could not save the decision queue. Check the staged and project files before retrying.",
            )?;
        }
        outcome
    }
}

impl Drop for PendingWriter<'_> {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

/// Files that travel with a clip (`<id>.wav`, `<id>.provenance.json`, `<id>.visemes.json`).
fn clip_family(dir: &Path, line_id: &str) -> Vec<std::path::PathBuf> {
    ["wav", "provenance.json", "visemes.json"].iter().map(|x| dir.join(format!("{line_id}.{x}"))).filter(|p| p.is_file()).collect()
}

fn move_file(src: &Path, dst: &Path) -> Result<()> {
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d)?;
    }
    if std::fs::rename(src, dst).is_err() {
        std::fs::copy(src, dst).with_context(|| format!("copying {}", src.display()))?;
        std::fs::remove_file(src)?;
    }
    Ok(())
}

/// Accept one staged dub: move it (and its sidecars) to `Assets/_Project/Audio/Voice/<locale>/`.
/// Returns the new clip path.
pub fn accept(root: &Path, pending: &mut DubPending, line_id: &str, locale: &str) -> Result<String> {
    let ix = pending.items.iter().position(|x| x.line_id == line_id && x.locale == locale).with_context(|| format!("no pending dub for {line_id} / {locale}"))?;
    let item = pending.items[ix].clone();
    let (src_abs, _) = crate::guard::resolve_in_root(root, &item.staged)?;
    let src_dir = src_abs.parent().context("bad staged path")?.to_path_buf();
    if !src_abs.is_file() {
        pending.items.remove(ix);
        bail!("staged clip {} is missing (removed from the queue)", item.staged);
    }
    let dest_rel = dub_rel(locale, line_id);
    let (dest_abs, _) = crate::guard::resolve_in_root(root, &dest_rel)?;
    let dest_dir = dest_abs.parent().unwrap().to_path_buf();
    for f in clip_family(&src_dir, line_id) {
        move_file(&f, &dest_dir.join(f.file_name().unwrap()))?;
    }
    pending.items.remove(ix);
    Ok(dest_rel)
}

/// Reject one staged dub (its files are deleted).
pub fn reject(root: &Path, pending: &mut DubPending, line_id: &str, locale: &str) -> Result<()> {
    let ix = pending.items.iter().position(|x| x.line_id == line_id && x.locale == locale).with_context(|| format!("no pending dub for {line_id} / {locale}"))?;
    let item = pending.items.remove(ix);
    if let Ok((abs, _)) = crate::guard::resolve_in_root(root, &item.staged) {
        if let Some(dir) = abs.parent() {
            for f in clip_family(dir, line_id) {
                let _ = std::fs::remove_file(f);
            }
        }
    }
    Ok(())
}

/// Accept / reject every pending dub of one locale. Returns how many were processed.
pub fn decide_locale(root: &Path, pending: &mut DubPending, locale: &str, accept_all: bool) -> Result<usize> {
    let ids: Vec<String> = pending.items.iter().filter(|x| x.locale == locale).map(|x| x.line_id.clone()).collect();
    for id in &ids {
        if accept_all {
            accept(root, pending, id, locale)?;
        } else {
            reject(root, pending, id, locale)?;
        }
    }
    Ok(ids.len())
}

/// Source clip durations from their provenance / analysis cache is not available here; the
/// callers that decode audio fill this map (studio-media). Missing entries count as 0 s.
pub fn empty_durations() -> BTreeMap<String, f64> {
    BTreeMap::new()
}

// ------------------------------------------------------------------ studio (bridge)

impl Studio {
    fn dub_bridge(&self) -> (UnityBridge, CallOptions) {
        let cfg = self.config();
        let b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        (b, CallOptions { timeout: Duration::from_secs(600), role: "studio".into(), allow_batch: cfg.unity.allow_batch })
    }

    /// Translations of every voiced line from the `Dialogue` string table (Editor or batch mode),
    /// falling back to `Docs/Localization/Dialogue.csv`.
    pub async fn dub_translations(&self) -> Result<Translations> {
        let src = l10n::L10nSettings::load(&self.paths.root).source;
        match self.l10n_export().await {
            Ok(t) => Ok(translations_from_tables(&t, &src)),
            Err(e) => {
                let csv = self.paths.root.join(l10n::csv_rel(crate::narrative::SUBTITLE_TABLE));
                match std::fs::read_to_string(&csv) {
                    Ok(text) => translations_from_csv(&text, &src),
                    Err(_) => Err(e.context("no string tables (and no Docs/Localization/Dialogue.csv)")),
                }
            }
        }
    }

    /// Read the current Dialogue table from the attached Editor without batch fallback.
    pub async fn dub_translations_attached(&self) -> Result<Translations> {
        let source = l10n::L10nSettings::load(&self.paths.root).source;
        Ok(translations_from_tables(&self.l10n_export_attached().await?, &source))
    }

    /// Register every accepted voice clip (source + dubs) in the starter kit's `VoiceLibrary`
    /// asset and — when com.unity.localization is installed and `asset_table` is set — in the
    /// `VoiceLines` Asset Table, so runtime playback picks the active locale's clip.
    pub async fn voice_library_build(&self, asset_table: bool) -> Result<Value> {
        let (b, o) = self.dub_bridge();
        let r = b.call("voice_library_build", json!({ "folder": DUB_DIR, "assetTable": asset_table }), &o).await?.into_result()?;
        self.log(Level::Info, "dubbing", format!("voice library: {} clip(s) in {} locale(s){}", r["clips"], r["locales"].as_array().map(Vec::len).unwrap_or(0), if r["assetTable"].is_string() { format!(", Asset Table {}", r["assetTable"]) } else { String::new() }));
        Ok(r)
    }

    /// Blendshape names on the SkinnedMeshRenderers under a scene object or prefab.
    pub async fn lipsync_blendshapes(&self, target: &str) -> Result<Value> {
        let (b, o) = self.dub_bridge();
        b.call("lipsync_blendshapes", json!({ "target": target }), &o).await?.into_result()
    }

    /// Bake viseme tracks to AnimationClips (blendshape curves) for cutscenes.
    pub async fn lipsync_bake(&self, args: Value) -> Result<Value> {
        let (b, o) = self.dub_bridge();
        b.call("lipsync_bake", args, &o).await?.into_result()
    }
}

/// The studio's own view (no network): every input [`matrix`] / [`plan`] needs, loaded from disk.
pub struct Snapshot {
    pub lines: Vec<DialogueLine>,
    pub chars: Vec<Character>,
    pub sources: BTreeMap<String, ExistingClip>,
    pub dubs: BTreeMap<(String, String), DubClip>,
    pub pending: DubPending,
    pub settings: DubSettings,
    pub targets: Vec<String>,
    pub source_locale: String,
}

impl Snapshot {
    pub fn load(root: &Path) -> Self {
        let r = crate::narrative::analyze(root);
        let l10n = l10n::L10nSettings::load(root);
        let settings = DubSettings::load(root);
        let targets = settings.targets(&l10n);
        Snapshot { lines: r.lines, chars: r.characters, sources: voice::index_clips(root), dubs: index_dubs(root), pending: DubPending::load(root), settings, targets, source_locale: l10n.source }
    }

    pub fn inputs<'a>(&'a self, translations: &'a Translations, durations: &'a BTreeMap<String, f64>) -> DubInputs<'a> {
        DubInputs { lines: &self.lines, chars: &self.chars, sources: &self.sources, source_durations: durations, dubs: &self.dubs, pending: &self.pending, translations, settings: &self.settings, targets: &self.targets }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::narrative::characters::parse;

    fn line(id: &str, speaker: &str, text: &str) -> DialogueLine {
        DialogueLine { id: Some(id.into()), file: "a.ink".into(), line: 1, section: "k".into(), kind: LineKind::Line, speaker: Some(speaker.into()), speaker_source: None, text: text.into(), dynamic: false, tags: vec![] }
    }

    struct Fx {
        lines: Vec<DialogueLine>,
        chars: Vec<Character>,
        sources: BTreeMap<String, ExistingClip>,
        durs: BTreeMap<String, f64>,
        dubs: BTreeMap<(String, String), DubClip>,
        pending: DubPending,
        tr: Translations,
        st: DubSettings,
        targets: Vec<String>,
    }

    impl Fx {
        fn new() -> Self {
            let chars = vec![parse("Design/characters/ann.md", "---\nname: Ann\nvoiceId: JBFqnCBsd6RMkjVDRZzb\n---\n"), parse("Design/characters/bob.md", "# Bob\n")];
            let lines = vec![line("k_1", "Ann", "Hello there."), line("k_2", "Ann", "Where is the map?"), line("k_3", "Bob", "No idea."), line("k_4", "Ann", "Not voiced yet.")];
            let mut sources = BTreeMap::new();
            for id in ["k_1", "k_2", "k_3"] {
                sources.insert(id.to_string(), ExistingClip { path: format!("Assets/_Project/Audio/Voice/{id}.wav"), hash: Some(format!("h{id}")) });
            }
            let mut tr = Translations::new();
            tr.entry("k_1".into()).or_default().insert("fr".into(), "Bonjour.".into());
            tr.entry("k_1".into()).or_default().insert("de".into(), "Hallo.".into());
            tr.entry("k_2".into()).or_default().insert("fr".into(), "Où est la carte ?".into());
            tr.entry("k_3".into()).or_default().insert("fr".into(), "Aucune idée.".into());
            let durs = [("k_1", 1.2), ("k_2", 1.5), ("k_3", 0.8)].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            Fx { lines, chars, sources, durs, dubs: BTreeMap::new(), pending: DubPending::default(), tr, st: DubSettings::default(), targets: vec!["fr".into(), "de".into()] }
        }

        fn inputs(&self) -> DubInputs<'_> {
            DubInputs { lines: &self.lines, chars: &self.chars, sources: &self.sources, source_durations: &self.durs, dubs: &self.dubs, pending: &self.pending, translations: &self.tr, settings: &self.st, targets: &self.targets }
        }
    }

    #[test]
    fn tts_plan_counts_characters_and_skip_reasons() {
        let fx = Fx::new();
        let p = plan(&fx.inputs(), &DubFilter::default());
        let jobs: Vec<(&str, &str)> = p.jobs.iter().map(|j| (j.line_id.as_str(), j.locale.as_str())).collect();
        assert_eq!(jobs, vec![("k_1", "fr"), ("k_1", "de"), ("k_2", "fr")]);
        assert_eq!(p.chars, "Bonjour.".chars().count() + "Hallo.".chars().count() + "Où est la carte ?".chars().count());
        assert_eq!(p.skipped.get("needsTranslation"), Some(&2), "k_2 de + k_3 de");
        assert_eq!(p.skipped.get("noVoice"), Some(&1), "Bob has no voiceId");
        assert_eq!(p.skipped.get("noSourceClip"), Some(&2), "k_4 × 2 locales");
        let e = estimate(&p);
        assert!(e.contains("3 clip(s) in 2 locale(s)") && e.contains("characters") && e.contains("need a translation"), "{e}");
        // filters + limit
        let p2 = plan(&fx.inputs(), &DubFilter { locales: vec!["de".into()], limit: Some(1), ..Default::default() });
        assert_eq!(p2.jobs.len(), 1);
        assert_eq!(p2.jobs[0].locale, "de");
    }

    #[test]
    fn dub_method_needs_no_translation_and_estimates_minutes() {
        let mut fx = Fx::new();
        fx.st.method = DubMethod::Dub;
        let p = plan(&fx.inputs(), &DubFilter::default());
        assert_eq!(p.jobs.len(), 6, "k_1..k_3 × fr, de — Bob too (dubbing keeps the source voice)");
        assert!((p.dub_seconds - 2.0 * (1.2 + 1.5 + 0.8)).abs() < 1e-9);
        assert_eq!(p.chars, 0);
        assert!(estimate(&p).contains("min of source audio"));
        // up-to-date dubs are skipped by hash
        let j = p.jobs[0].clone();
        fx.dubs.insert((j.line_id.clone(), j.locale.clone()), DubClip { line_id: j.line_id.clone(), locale: j.locale.clone(), path: dub_rel(&j.locale, &j.line_id), dub_hash: Some(j.hash.clone()), method: Some(DubMethod::Dub), duration_s: 1.3, source_duration_s: 1.2, staged: false, text: None });
        let p = plan(&fx.inputs(), &DubFilter::default());
        assert_eq!((p.jobs.len(), p.up_to_date), (5, 1));
    }

    #[test]
    fn duration_check_rules() {
        assert_eq!(duration_flags(1.2, 1.0, 25).1.len(), 0);
        let (r, f) = duration_flags(1.31, 1.0, 25);
        assert!((r.unwrap() - 1.31).abs() < 1e-9 && f[0].starts_with("too long: +31%"), "{f:?}");
        assert!(duration_flags(0.4, 1.0, 25).1[0].contains("shorter"));
        assert_eq!(duration_flags(1.0, 0.0, 25), (None, vec![]));
    }

    #[test]
    fn matrix_status_chips() {
        let mut fx = Fx::new();
        // k_1/fr accepted & current; k_1/de accepted but translation changed → stale; k_2/fr too long
        let mk = |fx: &Fx, id: &str, loc: &str, input: &str, dur: f64| DubClip { line_id: id.into(), locale: loc.into(), path: dub_rel(loc, id), dub_hash: Some(dub_hash(DubMethod::Tts, input, "JBFqnCBsd6RMkjVDRZzb", &fx.st.model, loc)), method: Some(DubMethod::Tts), duration_s: dur, source_duration_s: 1.0, staged: false, text: None };
        let a = mk(&fx, "k_1", "fr", "Bonjour.", 1.0);
        let b = mk(&fx, "k_1", "de", "Hallo (old).", 1.0);
        let c = mk(&fx, "k_2", "fr", "Où est la carte ?", 1.6);
        fx.dubs.insert(("k_1".into(), "fr".into()), a);
        fx.dubs.insert(("k_1".into(), "de".into()), b);
        fx.dubs.insert(("k_2".into(), "fr".into()), c);
        fx.pending.fail("k_3", "fr", "HTTP 401", 1);
        let m = matrix(&fx.inputs());
        let get = |id: &str, loc: &str| m.rows.iter().find(|r| r.line_id == id).unwrap().cells.iter().find(|c| c.locale == loc).unwrap().status;
        assert_eq!(get("k_1", "fr"), CellStatus::Ready);
        assert_eq!(get("k_1", "de"), CellStatus::Stale);
        assert_eq!(get("k_2", "fr"), CellStatus::TooLong);
        assert_eq!(get("k_2", "de"), CellStatus::NeedsTranslation);
        assert_eq!(get("k_3", "fr"), CellStatus::Failed);
        assert_eq!(get("k_4", "fr"), CellStatus::NoSourceClip);
        assert_eq!(m.counts[&CellStatus::Ready], 1);
        assert_eq!(CellStatus::TooLong.label(), "too long");
    }

    #[test]
    fn translations_strip_the_subtitle_speaker_prefix() {
        assert_eq!(strip_speaker("Ann : Bonjour.", "Ann: Hello."), "Bonjour.", "French spacing before the colon");
        assert_eq!(strip_speaker("Ann: Bonjour.", "Ann: Hello."), "Bonjour.");
        assert_eq!(strip_speaker("Note: ceci reste.", "Note this stays."), "Note: ceci reste.", "source had no prefix");
        let t = Tables {
            available: true,
            locales: vec!["en".into(), "fr".into()],
            collections: vec![l10n::Collection { name: "Dialogue".into(), locales: vec!["en".into(), "fr".into()], entries: vec![l10n::Entry { key: "k_1".into(), id: 1, smart: false, values: [("en".to_string(), "Ann: Hello.".to_string()), ("fr".to_string(), "Ann: Bonjour.".to_string())].into() }] }],
        };
        let tr = translations_from_tables(&t, "en");
        assert_eq!(tr["k_1"]["fr"], "Bonjour.");
        let csv = "key,en,fr\nk_1,\"Ann: Hello.\",\"Ann: Bonjour.\"\n";
        let tr = translations_from_csv(csv, "en").unwrap();
        assert_eq!(tr["k_1"]["fr"], "Bonjour.");
    }

    #[test]
    fn saved_dialogue_preview_reads_local_export_and_bounds_its_size() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let missing = saved_dialogue_translations(root).unwrap_err();
        assert_eq!(missing.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::NotFound);

        let csv = root.join(l10n::csv_rel(crate::narrative::SUBTITLE_TABLE));
        std::fs::create_dir_all(csv.parent().unwrap()).unwrap();
        std::fs::write(&csv, "key,en,fr\nk_1,Ann: Hello.,Ann: Bonjour.\n").unwrap();
        assert_eq!(saved_dialogue_translations(root).unwrap()["k_1"]["fr"], "Bonjour.");

        std::fs::OpenOptions::new().write(true).open(csv).unwrap().set_len(8 * 1024 * 1024 + 1).unwrap();
        assert!(saved_dialogue_translations(root).unwrap_err().to_string().contains("preview limit"));
    }

    #[cfg(unix)]
    #[test]
    fn saved_dialogue_preview_rejects_an_export_outside_the_project() {
        let project = tempfile::tempdir().unwrap();
        let external = tempfile::NamedTempFile::new().unwrap();
        let csv = project.path().join(l10n::csv_rel(crate::narrative::SUBTITLE_TABLE));
        std::fs::create_dir_all(csv.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(external.path(), csv).unwrap();
        assert!(saved_dialogue_translations(project.path()).unwrap_err().to_string().contains("inside the current project"));
    }

    #[test]
    fn staged_dubs_are_indexed_reviewed_and_moved() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let fx = Fx::new();
        let job = plan(&fx.inputs(), &DubFilter::default()).jobs[0].clone();
        let staged = root.join(staged_rel("fr", "k_1"));
        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
        std::fs::write(&staged, b"RIFF").unwrap();
        std::fs::write(staged.with_file_name("k_1.visemes.json"), "{}").unwrap();
        let o = DubOutcome { duration_s: 1.0, source_duration_s: 1.2, ..Default::default() };
        std::fs::write(staged.with_file_name("k_1.provenance.json"), serde_json::to_vec(&provenance(&job, &o, "now", "studio", 25)).unwrap()).unwrap();
        let ix = index_dubs(root);
        assert!(ix[&("k_1".to_string(), "fr".to_string())].staged);
        let mut pend = DubPending::default();
        pend.add(PendingDub { line_id: "k_1".into(), locale: "fr".into(), method: DubMethod::Tts, speaker: "Ann".into(), text: "Bonjour.".into(), staged: staged_rel("fr", "k_1"), source_clip: job.source_clip.clone(), hash: job.hash.clone(), duration_s: 1.0, source_duration_s: 1.2, ratio: Some(0.83), flags: vec![], created_ms: 1 });
        pend.save(root).unwrap();
        assert_eq!(DubPending::load(root).by_locale().get("fr"), Some(&1));
        let dest = accept(root, &mut pend, "k_1", "fr").unwrap();
        assert_eq!(dest, "Assets/_Project/Audio/Voice/fr/k_1.wav");
        assert!(root.join(&dest).is_file() && root.join("Assets/_Project/Audio/Voice/fr/k_1.visemes.json").is_file() && !staged.exists());
        let ix = index_dubs(root);
        let c = &ix[&("k_1".to_string(), "fr".to_string())];
        assert!(!c.staged && c.dub_hash.as_deref() == Some(job.hash.as_str()));
        // the source-voice index ignores dubs
        assert!(voice::index_clips(root).is_empty());
        // reject deletes the files
        std::fs::write(&staged, b"RIFF").unwrap();
        pend.add(PendingDub { line_id: "k_1".into(), locale: "fr".into(), method: DubMethod::Tts, speaker: "Ann".into(), text: "x".into(), staged: staged_rel("fr", "k_1"), source_clip: String::new(), hash: "h".into(), duration_s: 1.0, source_duration_s: 1.0, ratio: None, flags: vec![], created_ms: 2 });
        assert_eq!(decide_locale(root, &mut pend, "fr", false).unwrap(), 1);
        assert!(!staged.exists() && pend.items.is_empty());
        assert!(accept(root, &mut pend, "k_1", "fr").is_err());
    }

    #[test]
    fn decisions_use_the_reviewed_queue_and_waveform_under_the_writer_lock() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let clip = staged_rel("fr", "k_1");
        let stage = root.join(&clip);
        std::fs::create_dir_all(stage.parent().unwrap()).unwrap();
        std::fs::write(&stage, b"original").unwrap();
        let draft = PendingDub {
            line_id: "k_1".into(),
            locale: "fr".into(),
            method: DubMethod::Tts,
            speaker: "Ann".into(),
            text: "Bonjour".into(),
            staged: clip,
            source_clip: String::new(),
            hash: "recipe".into(),
            duration_s: 1.0,
            source_duration_s: 1.0,
            ratio: Some(1.0),
            flags: vec![],
            created_ms: 1,
        };
        let snapshot = [draft.clone()];
        let writer = PendingWriter::open(root).unwrap();
        let mut pending = writer.read().unwrap();
        pending.add(draft.clone());
        writer.save(&pending).unwrap();
        assert!(PendingWriter::open(root).is_err());

        let mut replacement = draft.clone();
        replacement.created_ms += 1;
        pending.add(replacement.clone());
        writer.save(&pending).unwrap();
        let stale = writer.decide(None, "fr", &snapshot, true, None).unwrap_err();
        assert!(stale.to_string().contains("Pending dubs changed"));
        assert_eq!(std::fs::read(&stage).unwrap(), b"original");
        assert!(!root.join(dub_rel("fr", "k_1")).exists());

        let hash = crate::review::sha256_file(&stage).unwrap();
        std::fs::write(&stage, b"replaced").unwrap();
        let rows = [replacement];
        let stale = writer.decide(Some("k_1"), "fr", &rows, true, Some(&hash)).unwrap_err();
        assert!(stale.to_string().contains("Staged recording changed"));
        assert_eq!(writer.read().unwrap().items, rows);
        assert_eq!(std::fs::read(&stage).unwrap(), b"replaced");
        let current = crate::review::sha256_file(&stage).unwrap();
        writer.decide(Some("k_1"), "fr", &rows, true, Some(&current)).unwrap();
        assert_eq!(std::fs::read(root.join(dub_rel("fr", "k_1"))).unwrap(), b"replaced");
        assert!(!stage.exists());
        assert!(writer.decide(Some("k_1"), "fr", &rows, true, Some(&current)).is_err());

        drop(writer);
        let reopened = PendingWriter::open(root).unwrap();
        assert!(reopened.read().unwrap().items.is_empty());
        std::fs::write(root.join(PENDING_FILE), b"{broken").unwrap();
        assert!(reopened.read().is_err());
        assert!(reopened.decide(None, "fr", &rows, false, None).is_err());
        assert_eq!(std::fs::read(root.join(PENDING_FILE)).unwrap(), b"{broken");
    }

    #[test]
    fn settings_validate_and_targets() {
        let mut s = DubSettings::default();
        assert!(s.validate().is_ok());
        let l = l10n::L10nSettings { source: "en".into(), locales: vec!["fr".into(), "de".into(), l10n::PSEUDO_LOCALE.into()], ..Default::default() };
        assert_eq!(s.targets(&l), vec!["fr", "de"]);
        s.locales = vec!["ja".into()];
        assert_eq!(s.targets(&l), vec!["ja"]);
        s.locales = vec!["not a locale".into()];
        assert!(s.validate().is_err());
        s.locales.clear();
        s.max_growth_pct = 1;
        assert!(s.validate().is_err());
        assert_eq!(DubMethod::parse("Dubbing"), Some(DubMethod::Dub));
        assert_ne!(dub_hash(DubMethod::Tts, "a", "v", "m", "fr"), dub_hash(DubMethod::Tts, "a", "v", "m", "de"));
    }
}
