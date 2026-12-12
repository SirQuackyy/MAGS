//! Lip-sync: viseme tracks for voice lines.
//!
//! A track is a list of `(time, viseme, weight)` keys plus optional word timings, written as
//! `<lineId>.visemes.json` next to the clip and played by the Unity starter kit's
//! `LipSyncPlayer` (blendshapes) — or baked to an AnimationClip by the bridge.
//!
//! Two sources:
//! * **alignment** (preferred): character timings for the line's text — from ElevenLabs
//!   text-to-speech `/with-timestamps` (free with the generation) or `/v1/forced-alignment`
//!   (an existing clip + its text). Letters map to visemes with simple English-leaning
//!   grapheme rules (digraphs like `th`, `ph`, `oo`); accented Latin letters fold to their base.
//! * **audio** (fallback, offline, deterministic): per 10 ms frame RMS energy and the
//!   zero-crossing rate (a cheap brightness / frication proxy) → silence, sibilants,
//!   fricatives, open / mid / rounded vowels; a short lip closure (MBP) before onsets that
//!   follow silence. Good enough for "the mouth moves with the voice", not phoneme-exact.
//!
//! The viseme set is Preston Blair style: rest, AA, E, I, O, U, MBP, FV, L, WQ.

use crate::audio::{self, PcmBuffer};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Viseme {
    Rest,
    Aa,
    E,
    I,
    O,
    U,
    Mbp,
    Fv,
    L,
    Wq,
}

pub const ALL: [Viseme; 10] = [Viseme::Rest, Viseme::Aa, Viseme::E, Viseme::I, Viseme::O, Viseme::U, Viseme::Mbp, Viseme::Fv, Viseme::L, Viseme::Wq];

impl Viseme {
    pub fn name(self) -> &'static str {
        match self {
            Viseme::Rest => "rest",
            Viseme::Aa => "aa",
            Viseme::E => "e",
            Viseme::I => "i",
            Viseme::O => "o",
            Viseme::U => "u",
            Viseme::Mbp => "mbp",
            Viseme::Fv => "fv",
            Viseme::L => "l",
            Viseme::Wq => "wq",
        }
    }

    /// Display label (`AA`, `MBP`, `rest`).
    pub fn label(self) -> &'static str {
        match self {
            Viseme::Rest => "rest",
            Viseme::Aa => "AA",
            Viseme::E => "E",
            Viseme::I => "I",
            Viseme::O => "O",
            Viseme::U => "U",
            Viseme::Mbp => "MBP",
            Viseme::Fv => "FV",
            Viseme::L => "L",
            Viseme::Wq => "WQ",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        ALL.into_iter().find(|v| v.name() == s || (s == "sil" && *v == Viseme::Rest) || (s == "a" && *v == Viseme::Aa))
    }

    pub fn index(self) -> usize {
        ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VisemeKey {
    /// Seconds from the start of the clip.
    pub t: f64,
    pub v: Viseme,
    /// 0..1 strength.
    pub w: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordTiming {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackSource {
    /// Character timings (TTS timestamps or forced alignment).
    Alignment,
    /// Audio-only estimate.
    Audio,
}

/// `<lineId>.visemes.json` (also read by the Unity kit through JsonUtility: plain fields,
/// the viseme as a string).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisemeTrack {
    pub version: u32,
    pub line_id: String,
    /// `""` for the source language, else the dub's locale (`fr`, `pt-BR`).
    #[serde(default)]
    pub locale: String,
    pub duration_s: f64,
    pub source: TrackSource,
    /// sha256 prefix of the clip bytes this track was made from (stale check).
    #[serde(default)]
    pub clip_hash: String,
    pub keys: Vec<VisemeKey>,
    #[serde(default)]
    pub words: Vec<WordTiming>,
}

pub const TRACK_VERSION: u32 = 1;

/// Character timings (TTS `alignment` or forced-alignment `characters`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharTimings {
    pub chars: Vec<String>,
    pub start: Vec<f64>,
    pub end: Vec<f64>,
}

impl CharTimings {
    pub fn len(&self) -> usize {
        self.chars.len().min(self.start.len()).min(self.end.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Shift every time by `-offset` (e.g. silence trimmed by mastering), clamped at 0.
    pub fn shifted(&self, offset: f64) -> CharTimings {
        CharTimings { chars: self.chars.clone(), start: self.start.iter().map(|t| (t - offset).max(0.0)).collect(), end: self.end.iter().map(|t| (t - offset).max(0.0)).collect() }
    }

    /// Words split on whitespace.
    pub fn words(&self) -> Vec<WordTiming> {
        let mut out = vec![];
        let mut cur = String::new();
        let (mut s, mut e) = (0.0, 0.0);
        for i in 0..self.len() {
            let c = &self.chars[i];
            if c.trim().is_empty() {
                if !cur.is_empty() {
                    out.push(WordTiming { text: std::mem::take(&mut cur), start: s, end: e });
                }
                continue;
            }
            if cur.is_empty() {
                s = self.start[i];
            }
            cur.push_str(c);
            e = self.end[i];
        }
        if !cur.is_empty() {
            out.push(WordTiming { text: cur, start: s, end: e });
        }
        out
    }
}

/// Fold common accented Latin letters to their base letter (lowercase).
fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ą' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ő' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ç' | 'ć' | 'č' => 'c',
        'ñ' | 'ń' | 'ň' => 'n',
        'ś' | 'š' | 'ß' => 's',
        'ź' | 'ż' | 'ž' => 'z',
        'ł' => 'l',
        'ř' => 'r',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

/// Share of letters that the grapheme rules understand (ASCII / accented Latin).
pub fn latin_ratio(text: &str) -> f64 {
    let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.is_empty() {
        return 1.0;
    }
    letters.iter().filter(|c| fold(**c).is_ascii_lowercase()).count() as f64 / letters.len() as f64
}

/// Viseme + weight for a (folded, lowercase) letter and the next one. Returns the number of
/// characters consumed (2 for digraphs).
pub fn grapheme_viseme(c: char, next: Option<char>) -> Option<(Viseme, f32, usize)> {
    let c = fold(c);
    let n = next.map(fold);
    let pair = |a: char, b: char| c == a && n == Some(b);
    if pair('t', 'h') {
        return Some((Viseme::L, 0.8, 2));
    }
    if pair('p', 'h') {
        return Some((Viseme::Fv, 1.0, 2));
    }
    if pair('o', 'o') {
        return Some((Viseme::U, 1.0, 2));
    }
    if pair('e', 'e') {
        return Some((Viseme::I, 1.0, 2));
    }
    if pair('q', 'u') || pair('w', 'h') {
        return Some((Viseme::Wq, 1.0, 2));
    }
    if pair('o', 'u') || pair('o', 'w') {
        return Some((Viseme::O, 1.0, 2));
    }
    if pair('s', 'h') || pair('c', 'h') {
        return Some((Viseme::E, 0.6, 2));
    }
    let v = match c {
        'a' => (Viseme::Aa, 1.0),
        'e' => (Viseme::E, 0.9),
        'i' | 'y' => (Viseme::I, 0.9),
        'o' => (Viseme::O, 1.0),
        'u' => (Viseme::U, 0.9),
        'w' | 'q' => (Viseme::Wq, 1.0),
        'r' => (Viseme::Wq, 0.5),
        'm' | 'b' | 'p' => (Viseme::Mbp, 1.0),
        'f' | 'v' => (Viseme::Fv, 1.0),
        'l' => (Viseme::L, 0.8),
        'c' | 'd' | 'g' | 'h' | 'j' | 'k' | 'n' | 's' | 't' | 'x' | 'z' => (Viseme::E, 0.5),
        '0'..='9' => (Viseme::E, 0.4),
        _ => return None,
    };
    Some((v.0, v.1, 1))
}

/// Text (no timings) → visemes in order, for previews and tests.
pub fn text_visemes(text: &str) -> Vec<Viseme> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        match grapheme_viseme(chars[i], chars.get(i + 1).copied()) {
            Some((v, _, n)) => {
                if out.last() != Some(&v) {
                    out.push(v);
                }
                i += n;
            }
            None => {
                if (chars[i].is_whitespace() || chars[i].is_ascii_punctuation()) && out.last() != Some(&Viseme::Rest) && !out.is_empty() {
                    out.push(Viseme::Rest);
                }
                i += 1;
            }
        }
    }
    while out.last() == Some(&Viseme::Rest) {
        out.pop();
    }
    out
}

/// Minimum duration a viseme keeps before the next one (shorter keys are merged away).
pub const MIN_KEY_S: f64 = 0.05;
/// Lip closures are short but visible.
pub const MIN_MBP_S: f64 = 0.03;

/// Character timings → keys (then smoothed). Pauses (punctuation or a space ≥ 80 ms) close the mouth.
pub fn from_alignment(t: &CharTimings) -> Vec<VisemeKey> {
    let n = t.len();
    let mut keys: Vec<VisemeKey> = vec![VisemeKey { t: 0.0, v: Viseme::Rest, w: 1.0 }];
    let mut i = 0;
    let mut last_end = 0.0f64;
    while i < n {
        let ch = t.chars[i].chars().next().unwrap_or(' ');
        let next = t.chars.get(i + 1).and_then(|s| s.chars().next());
        let start = t.start[i];
        if let Some((v, w, used)) = grapheme_viseme(ch, next) {
            // a gap before this letter (silence between words) → rest
            if start - last_end >= 0.12 && keys.last().is_some_and(|k| k.v != Viseme::Rest) {
                keys.push(VisemeKey { t: last_end, v: Viseme::Rest, w: 1.0 });
            }
            keys.push(VisemeKey { t: start, v, w });
            last_end = t.end[(i + used - 1).min(n - 1)];
            i += used;
        } else {
            let dur = t.end[i] - t.start[i];
            if ch.is_ascii_punctuation() && ".,!?;:…".contains(ch) || (ch.is_whitespace() && dur >= 0.08) {
                keys.push(VisemeKey { t: start, v: Viseme::Rest, w: 1.0 });
            }
            last_end = last_end.max(t.end[i]);
            i += 1;
        }
    }
    let end = (0..n).map(|i| t.end[i]).fold(0.0, f64::max);
    keys.push(VisemeKey { t: end, v: Viseme::Rest, w: 1.0 });
    smooth(&keys)
}

/// Merge identical neighbours and drop keys shorter than [`MIN_KEY_S`] (MBP: [`MIN_MBP_S`]).
/// Keys come out sorted, starting at t = 0, ending with rest.
pub fn smooth(keys: &[VisemeKey]) -> Vec<VisemeKey> {
    let mut ks: Vec<VisemeKey> = keys.iter().copied().filter(|k| k.t.is_finite()).collect();
    ks.sort_by(|a, b| a.t.total_cmp(&b.t));
    let end_t = ks.last().map(|k| k.t).unwrap_or(0.0);
    if ks.first().is_none_or(|k| k.t > 0.0) {
        ks.insert(0, VisemeKey { t: 0.0, v: Viseme::Rest, w: 1.0 });
    }
    // Remove short keys one at a time — flicker sandwiched between two identical shapes
    // first, then the shortest — merging identical neighbours after each removal.
    loop {
        merge_neighbours(&mut ks);
        let n = ks.len();
        let mut cand: Option<(usize, bool, f64)> = None;
        for i in 1..n.saturating_sub(1) {
            let d = ks[i + 1].t - ks[i].t;
            let min = if ks[i].v == Viseme::Mbp { MIN_MBP_S } else { MIN_KEY_S };
            if d >= min {
                continue;
            }
            let sandwich = ks[i - 1].v == ks[i + 1].v;
            let better = match cand {
                None => true,
                Some((_, cs, cd)) => (sandwich && !cs) || (sandwich == cs && d < cd),
            };
            if better {
                cand = Some((i, sandwich, d));
            }
        }
        match cand {
            Some((i, _, _)) => {
                ks.remove(i);
            }
            None => break,
        }
    }
    if ks.last().is_some_and(|k| k.v != Viseme::Rest) {
        // the last (merged) shape holds until the last input key, then closes
        let t = ks.last().map(|k| k.t).unwrap_or(0.0).max(end_t) + MIN_KEY_S;
        ks.push(VisemeKey { t, v: Viseme::Rest, w: 1.0 });
    }
    ks
}

/// Consecutive keys with the same viseme → the first (strongest weight); keys at the same
/// time → the later one.
fn merge_neighbours(ks: &mut Vec<VisemeKey>) {
    let mut out: Vec<VisemeKey> = Vec::with_capacity(ks.len());
    for k in ks.iter() {
        if let Some(p) = out.last_mut() {
            if (k.t - p.t).abs() < 1e-9 {
                *p = *k;
                if out.len() >= 2 && out[out.len() - 2].v == out[out.len() - 1].v {
                    let last = out.pop().unwrap();
                    let p2 = out.last_mut().unwrap();
                    p2.w = p2.w.max(last.w);
                }
                continue;
            }
            if p.v == k.v {
                p.w = p.w.max(k.w);
                continue;
            }
        }
        out.push(*k);
    }
    *ks = out;
}

/// Per-frame analysis of the audio-only estimator (exposed for tests / UI).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub t: f64,
    /// RMS relative to the clip's loud level (95th percentile), 0..~1.
    pub energy: f32,
    /// Zero-crossing "frequency" in Hz (≈ dominant frequency; high for frication).
    pub zcr_hz: f32,
}

pub const HOP_S: f64 = 0.010;
const WIN_S: f64 = 0.020;

pub fn frames(pcm: &PcmBuffer) -> Vec<Frame> {
    let ch = pcm.channels.max(1) as usize;
    let n = pcm.frames();
    if n == 0 || pcm.sample_rate == 0 {
        return vec![];
    }
    let mono: Vec<f32> = (0..n).map(|i| pcm.samples[i * ch..i * ch + ch].iter().sum::<f32>() / ch as f32).collect();
    let sr = pcm.sample_rate as f64;
    let hop = ((sr * HOP_S) as usize).max(1);
    let win = ((sr * WIN_S) as usize).max(2);
    let mut raw = vec![];
    let mut start = 0;
    while start < n {
        let end = (start + win).min(n);
        let w = &mono[start..end];
        let rms = (w.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>() / w.len() as f64).sqrt();
        let zc = w.windows(2).filter(|p| (p[0] >= 0.0) != (p[1] >= 0.0)).count();
        let zcr = zc as f64 / (w.len().max(2) - 1) as f64;
        raw.push((start as f64 / sr, rms, zcr * sr / 2.0));
        start += hop;
    }
    let mut sorted: Vec<f64> = raw.iter().map(|r| r.1).filter(|r| *r > 1e-7).collect();
    sorted.sort_by(f64::total_cmp);
    let loud = sorted.get(((sorted.len() as f64) * 0.95) as usize).or(sorted.last()).copied().unwrap_or(1.0).max(1e-7);
    raw.into_iter().map(|(t, rms, z)| Frame { t, energy: (rms / loud) as f32, zcr_hz: z as f32 }).collect()
}

/// One frame → viseme (the estimator's rule table).
pub fn classify(f: &Frame) -> Viseme {
    if f.energy < 0.05 {
        return Viseme::Rest;
    }
    if f.zcr_hz > 2500.0 {
        // frication: sibilants (s, sh, z) show teeth, softer f/v-like noise → FV
        return if f.zcr_hz > 4000.0 { Viseme::E } else { Viseme::Fv };
    }
    if f.energy >= 0.65 {
        if f.zcr_hz < 300.0 {
            Viseme::O
        } else {
            Viseme::Aa
        }
    } else if f.energy >= 0.35 {
        if f.zcr_hz < 300.0 {
            Viseme::U
        } else if f.zcr_hz > 800.0 {
            Viseme::I
        } else {
            Viseme::E
        }
    } else if f.zcr_hz < 300.0 {
        Viseme::Wq
    } else {
        Viseme::L
    }
}

fn weight_for(v: Viseme, e: f32) -> f32 {
    match v {
        Viseme::Rest | Viseme::Mbp | Viseme::Fv => 1.0,
        Viseme::Aa | Viseme::O => (0.4 + 0.6 * e).clamp(0.4, 1.0),
        _ => (0.3 + 0.7 * e).clamp(0.3, 1.0),
    }
}

/// Audio-only estimate (deterministic).
pub fn estimate(pcm: &PcmBuffer) -> Vec<VisemeKey> {
    let fs = frames(pcm);
    if fs.is_empty() {
        return vec![VisemeKey { t: 0.0, v: Viseme::Rest, w: 1.0 }];
    }
    let mut labels: Vec<Viseme> = fs.iter().map(classify).collect();
    // lip closure before an onset that follows ≥ 40 ms of silence
    let closure = 3usize;
    let mut i = 4;
    while i < labels.len() {
        if labels[i] != Viseme::Rest && fs[i].energy >= 0.3 && labels[i - 4..i].iter().all(|l| *l == Viseme::Rest) {
            for l in &mut labels[i - closure..i] {
                *l = Viseme::Mbp;
            }
        }
        i += 1;
    }
    // 3-frame majority filter (keeps runs, removes single-frame flicker; MBP runs survive)
    let mut filtered = labels.clone();
    for i in 1..labels.len().saturating_sub(1) {
        let (a, b, c) = (labels[i - 1], labels[i], labels[i + 1]);
        if a == c && b != a && b != Viseme::Mbp {
            filtered[i] = a;
        }
    }
    let mut keys = vec![];
    let mut run_start = 0usize;
    for i in 1..=filtered.len() {
        if i == filtered.len() || filtered[i] != filtered[run_start] {
            let e = fs[run_start..i].iter().map(|f| f.energy).sum::<f32>() / (i - run_start) as f32;
            keys.push(VisemeKey { t: fs[run_start].t, v: filtered[run_start], w: weight_for(filtered[run_start], e) });
            run_start = i;
        }
    }
    let end = pcm.duration_s();
    keys.push(VisemeKey { t: end, v: Viseme::Rest, w: 1.0 });
    smooth(&keys)
}

pub fn estimate_file(path: &Path) -> Result<(Vec<VisemeKey>, f64)> {
    let pcm = audio::decode(path)?;
    Ok((estimate(&pcm), pcm.duration_s()))
}

/// Blend time between visemes and how early the next one starts (co-articulation). Mirrored
/// by the Unity kit's `LipSyncPlayer` (same defaults).
pub const BLEND_S: f64 = 0.06;
pub const LEAD_S: f64 = 0.02;

/// Viseme weights at time `t` (index = [`Viseme::index`]): the active key fades in over
/// `blend` starting `lead` early, the previous one fades out.
pub fn weights_at(keys: &[VisemeKey], t: f64, blend: f64, lead: f64) -> [f32; 10] {
    let mut w = [0f32; 10];
    if keys.is_empty() {
        w[0] = 1.0;
        return w;
    }
    let k = match keys.iter().rposition(|k| k.t - lead <= t) {
        Some(k) => k,
        None => {
            w[keys[0].v.index()] = keys[0].w;
            return w;
        }
    };
    let cur = keys[k];
    let alpha = if k == 0 || blend <= 0.0 { 1.0 } else { ((t - (cur.t - lead)) / blend).clamp(0.0, 1.0) as f32 };
    w[cur.v.index()] += cur.w * alpha;
    if k > 0 && alpha < 1.0 {
        let prev = keys[k - 1];
        w[prev.v.index()] += prev.w * (1.0 - alpha);
    }
    w
}

/// A simple 2D mouth for previews: opening (0..1), width (0..1), roundness (0..1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MouthShape {
    pub open: f32,
    pub width: f32,
    pub round: f32,
}

pub fn mouth_shape(v: Viseme) -> MouthShape {
    let (open, width, round) = match v {
        Viseme::Rest => (0.05, 0.5, 0.0),
        Viseme::Aa => (0.9, 0.6, 0.1),
        Viseme::E => (0.45, 0.75, 0.0),
        Viseme::I => (0.3, 0.85, 0.0),
        Viseme::O => (0.7, 0.4, 0.8),
        Viseme::U => (0.35, 0.3, 0.9),
        Viseme::Mbp => (0.0, 0.5, 0.0),
        Viseme::Fv => (0.15, 0.6, 0.0),
        Viseme::L => (0.4, 0.6, 0.1),
        Viseme::Wq => (0.25, 0.25, 1.0),
    };
    MouthShape { open, width, round }
}

/// The mouth for a weight vector (weights normalised; all-zero → rest).
pub fn blended_mouth(w: &[f32; 10]) -> MouthShape {
    let total: f32 = w.iter().sum();
    if total <= 1e-6 {
        return mouth_shape(Viseme::Rest);
    }
    let mut m = MouthShape { open: 0.0, width: 0.0, round: 0.0 };
    for v in ALL {
        let k = w[v.index()] / total;
        let s = mouth_shape(v);
        m.open += s.open * k;
        m.width += s.width * k;
        m.round += s.round * k;
    }
    // partial weights (a fade) pull toward rest
    let strength = total.min(1.0);
    let r = mouth_shape(Viseme::Rest);
    MouthShape { open: r.open + (m.open - r.open) * strength, width: r.width + (m.width - r.width) * strength, round: m.round * strength }
}

/// Build a track. `alignment` (already shifted to the clip's timeline) wins when the text is
/// mostly Latin script; otherwise the audio estimate is used.
pub fn build_track(line_id: &str, locale: &str, clip: &Path, clip_hash: &str, alignment: Option<&CharTimings>) -> Result<VisemeTrack> {
    let pcm = audio::decode(clip)?;
    let duration = pcm.duration_s();
    let text: String = alignment.map(|a| a.chars.concat()).unwrap_or_default();
    let (keys, words, source) = match alignment.filter(|a| !a.is_empty() && latin_ratio(&text) >= 0.7) {
        Some(a) => (from_alignment(a), a.words(), TrackSource::Alignment),
        None => (estimate(&pcm), alignment.map(|a| a.words()).unwrap_or_default(), TrackSource::Audio),
    };
    Ok(VisemeTrack { version: TRACK_VERSION, line_id: line_id.into(), locale: locale.into(), duration_s: duration, source, clip_hash: clip_hash.into(), keys: clamp_to(keys, duration), words })
}

/// Keep keys inside the clip (a final rest at the end).
fn clamp_to(mut keys: Vec<VisemeKey>, duration: f64) -> Vec<VisemeKey> {
    if duration <= 0.0 {
        return keys;
    }
    keys.retain(|k| k.t <= duration + 1e-6);
    if keys.last().is_none_or(|k| k.v != Viseme::Rest) {
        keys.push(VisemeKey { t: duration, v: Viseme::Rest, w: 1.0 });
    }
    keys
}

/// Share of the track's duration spent per viseme (UI summary).
pub fn coverage(track: &VisemeTrack) -> Vec<(Viseme, f64)> {
    let mut acc = [0f64; 10];
    for (i, k) in track.keys.iter().enumerate() {
        let end = track.keys.get(i + 1).map(|n| n.t).unwrap_or(track.duration_s.max(k.t));
        acc[k.v.index()] += (end - k.t).max(0.0);
    }
    let total: f64 = acc.iter().sum::<f64>().max(1e-9);
    ALL.into_iter().map(|v| (v, acc[v.index()] / total)).filter(|(_, s)| *s > 0.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(sr: u32, samples: Vec<f32>) -> PcmBuffer {
        PcmBuffer { sample_rate: sr, channels: 1, samples }
    }

    fn sine(sr: u32, hz: f64, secs: f64, amp: f32) -> Vec<f32> {
        (0..(sr as f64 * secs) as usize).map(|i| amp * (2.0 * std::f64::consts::PI * hz * i as f64 / sr as f64).sin() as f32).collect()
    }

    /// Deterministic white-ish noise (LCG).
    fn noise(sr: u32, secs: f64, amp: f32) -> Vec<f32> {
        let mut x: u32 = 12345;
        (0..(sr as f64 * secs) as usize)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                amp * (((x >> 8) & 0xFFFF) as f32 / 32768.0 - 1.0)
            })
            .collect()
    }

    fn dominant(keys: &[VisemeKey], dur: f64) -> Viseme {
        let t = VisemeTrack { version: 1, line_id: "x".into(), locale: String::new(), duration_s: dur, source: TrackSource::Audio, clip_hash: String::new(), keys: keys.to_vec(), words: vec![] };
        coverage(&t).into_iter().filter(|(v, _)| *v != Viseme::Rest).max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0).unwrap_or(Viseme::Rest)
    }

    #[test]
    fn silence_is_rest() {
        let k = estimate(&pcm(16000, vec![0.0; 16000]));
        assert!(k.iter().all(|k| k.v == Viseme::Rest), "{k:?}");
        let k = estimate(&pcm(16000, vec![]));
        assert_eq!(k.len(), 1);
    }

    #[test]
    fn tones_and_noise_map_to_open_rounded_and_sibilant_shapes() {
        let sr = 44100;
        let low = pcm(sr, sine(sr, 140.0, 0.8, 0.6));
        assert_eq!(dominant(&estimate(&low), 0.8), Viseme::O, "loud low tone → rounded open");
        let mid = pcm(sr, sine(sr, 500.0, 0.8, 0.6));
        assert_eq!(dominant(&estimate(&mid), 0.8), Viseme::Aa, "loud mid tone → open AA");
        let hiss = pcm(sr, noise(sr, 0.8, 0.5));
        assert_eq!(dominant(&estimate(&hiss), 0.8), Viseme::E, "broadband noise → sibilant (teeth)");
        // deterministic
        assert_eq!(estimate(&mid), estimate(&mid));
    }

    #[test]
    fn onsets_after_silence_get_a_lip_closure() {
        let sr = 16000;
        let mut s = sine(sr, 500.0, 0.3, 0.6);
        s.extend(vec![0.0; (sr as f64 * 0.25) as usize]);
        s.extend(sine(sr, 500.0, 0.3, 0.6));
        let k = estimate(&pcm(sr, s));
        let second_onset = 0.55;
        assert!(k.iter().any(|k| k.v == Viseme::Mbp && (second_onset - 0.06..second_onset).contains(&k.t)), "{k:?}");
        assert!(k.iter().any(|k| k.v == Viseme::Rest && (0.3..0.5).contains(&k.t)));
    }

    #[test]
    fn text_rules_and_digraphs() {
        assert_eq!(text_visemes("Mama"), vec![Viseme::Mbp, Viseme::Aa, Viseme::Mbp, Viseme::Aa]);
        assert_eq!(text_visemes("the food"), vec![Viseme::L, Viseme::E, Viseme::Rest, Viseme::Fv, Viseme::U, Viseme::E]);
        assert_eq!(text_visemes("phew"), vec![Viseme::Fv, Viseme::E, Viseme::Wq]);
        assert_eq!(text_visemes("Où"), vec![Viseme::O], "accents fold, ou is one O");
        assert_eq!(grapheme_viseme('é', None).unwrap().0, Viseme::E);
        assert!(grapheme_viseme('の', None).is_none());
        assert!(latin_ratio("こんにちは") < 0.1 && latin_ratio("Ça va très bien") > 0.99);
    }

    fn timings(text: &str, per_char: f64) -> CharTimings {
        let chars: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        let start: Vec<f64> = (0..chars.len()).map(|i| 0.2 + i as f64 * per_char).collect();
        let end: Vec<f64> = start.iter().map(|s| s + per_char).collect();
        CharTimings { chars, start, end }
    }

    #[test]
    fn alignment_keys_follow_the_letters() {
        let t = timings("Hi, mom.", 0.08);
        let k = from_alignment(&t);
        assert_eq!(k[0], VisemeKey { t: 0.0, v: Viseme::Rest, w: 1.0 });
        let seq: Vec<Viseme> = k.iter().map(|k| k.v).collect();
        assert!(seq.windows(3).any(|w| w == [Viseme::Mbp, Viseme::O, Viseme::Mbp]), "{seq:?}");
        assert!(seq.contains(&Viseme::I));
        assert_eq!(*seq.last().unwrap(), Viseme::Rest);
        // sorted, no zero-length keys
        assert!(k.windows(2).all(|w| w[1].t > w[0].t), "{k:?}");
        let words = t.words();
        assert_eq!(words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), vec!["Hi,", "mom."]);
        let sh = t.shifted(0.1);
        assert!((sh.start[0] - 0.1).abs() < 1e-9);
    }

    #[test]
    fn smoothing_merges_and_drops_flicker() {
        let raw = vec![
            VisemeKey { t: 0.10, v: Viseme::Aa, w: 0.8 },
            VisemeKey { t: 0.12, v: Viseme::E, w: 1.0 }, // 20 ms → dropped
            VisemeKey { t: 0.14, v: Viseme::Aa, w: 1.0 }, // merges into the first AA
            VisemeKey { t: 0.30, v: Viseme::Mbp, w: 1.0 },
            VisemeKey { t: 0.335, v: Viseme::O, w: 1.0 }, // MBP 35 ms → kept
            VisemeKey { t: 0.50, v: Viseme::O, w: 0.5 },
        ];
        let s = smooth(&raw);
        let seq: Vec<(f64, Viseme)> = s.iter().map(|k| ((k.t * 1000.0).round() / 1000.0, k.v)).collect();
        assert_eq!(seq, vec![(0.0, Viseme::Rest), (0.1, Viseme::Aa), (0.3, Viseme::Mbp), (0.335, Viseme::O), (0.55, Viseme::Rest)]);
        assert_eq!(s[1].w, 1.0, "merged keys keep the strongest weight");
    }

    #[test]
    fn coarticulation_weights_and_mouth_preview() {
        let keys = vec![VisemeKey { t: 0.0, v: Viseme::Rest, w: 1.0 }, VisemeKey { t: 0.5, v: Viseme::Aa, w: 1.0 }, VisemeKey { t: 1.0, v: Viseme::Rest, w: 1.0 }];
        let w = weights_at(&keys, 0.3, BLEND_S, LEAD_S);
        assert_eq!(w[Viseme::Rest.index()], 1.0);
        // halfway through the fade (starts LEAD early)
        let mid = 0.5 - LEAD_S + BLEND_S / 2.0;
        let w = weights_at(&keys, mid, BLEND_S, LEAD_S);
        assert!((w[Viseme::Aa.index()] - 0.5).abs() < 1e-3 && (w[Viseme::Rest.index()] - 0.5).abs() < 1e-3, "{w:?}");
        let w = weights_at(&keys, 0.7, BLEND_S, LEAD_S);
        assert_eq!(w[Viseme::Aa.index()], 1.0);
        let open = blended_mouth(&w);
        assert!(open.open > 0.85);
        assert!(blended_mouth(&[0.0; 10]).open < 0.1);
        assert_eq!(Viseme::parse("MBP"), Some(Viseme::Mbp));
        assert_eq!(Viseme::parse("sil"), Some(Viseme::Rest));
        assert_eq!(serde_json::to_value(VisemeKey { t: 0.0, v: Viseme::Mbp, w: 1.0 }).unwrap()["v"], "mbp");
    }

    #[test]
    fn tracks_from_files_choose_alignment_for_latin_text() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("k_1.wav");
        audio::write_wav(&pcm(16000, sine(16000, 500.0, 1.0, 0.5)), &p, 16).unwrap();
        let t = build_track("k_1", "", &p, "abc", Some(&timings("Hello there", 0.07))).unwrap();
        assert_eq!(t.source, TrackSource::Alignment);
        assert_eq!(t.words.len(), 2);
        assert!((t.duration_s - 1.0).abs() < 0.01 && t.keys.last().unwrap().v == Viseme::Rest);
        let j = build_track("k_1", "ja", &p, "abc", Some(&timings("こんにちは", 0.1))).unwrap();
        assert_eq!(j.source, TrackSource::Audio, "non-Latin text → audio estimate");
        let a = build_track("k_1", "", &p, "abc", None).unwrap();
        assert_eq!(a.source, TrackSource::Audio);
        let v = serde_json::to_value(&a).unwrap();
        assert!(v["durationS"].is_number() && v["lineId"] == "k_1" && v["source"] == "audio");
        let back: VisemeTrack = serde_json::from_value(v).unwrap();
        assert_eq!(back, a);
    }
}
