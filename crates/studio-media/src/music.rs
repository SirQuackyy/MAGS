//! Adaptive-music audio work: tempo / beat-grid detection, stem alignment against a cue,
//! bar-exact length fitting, a loop de-click, stem mastering and the preview mix buffers.
//!
//! Tempo: an onset-strength envelope (log-energy rises, 5.8 ms hop at 44.1 kHz), its
//! autocorrelation over the 60–200 BPM lag range weighted by a log-normal tempo prior centred at
//! 120 BPM, parabolic refinement, then a "faster pulse" check (when half the lag correlates
//! almost as well, the faster tempo is the beat). The phase of the beat grid is the offset whose
//! comb collects the most onset energy. Detection is a suggestion — the Music tab lets the user
//! type the tempo.

use crate::audio::{self, AudioKind, MasterOptions, MasterReport, OutputFormat, PcmBuffer};
use crate::loop_seam::{self, LoopSeam};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const MIN_BPM: f32 = 60.0;
pub const MAX_BPM: f32 = 200.0;
/// Peaks drawn per stem lane.
pub const PEAK_BUCKETS: usize = 480;
/// Lengths within this of the cue length count as exact (one 44.1 kHz frame is 0.02 ms).
pub const LENGTH_TOLERANCE_S: f64 = 0.02;

// ------------------------------------------------------------------ tempo

fn mono(pcm: &PcmBuffer) -> Vec<f32> {
    let c = pcm.channels.max(1) as usize;
    pcm.samples.chunks(c).map(|f| f.iter().sum::<f32>() / c as f32).collect()
}

/// Onset strength per hop and the hop length in seconds.
pub fn onset_envelope(pcm: &PcmBuffer) -> (Vec<f32>, f64) {
    let x = mono(pcm);
    let hop = ((pcm.sample_rate as usize) / 172).max(32); // ≈5.8 ms
    let win = hop * 2;
    if x.len() < win * 4 {
        return (vec![], hop as f64 / pcm.sample_rate.max(1) as f64);
    }
    let frames = (x.len() - win) / hop + 1;
    let energy: Vec<f32> = (0..frames)
        .map(|i| {
            let s = &x[i * hop..i * hop + win];
            let rms = (s.iter().map(|v| v * v).sum::<f32>() / win as f32).sqrt();
            // mild compression: quieter hits (hi-hats) count less than kicks, unlike a pure log
            (1.0 + 100.0 * rms).ln()
        })
        .collect();
    let mut env = vec![0f32; frames];
    for i in 1..frames {
        env[i] = (energy[i] - energy[i - 1]).max(0.0);
    }
    // remove the slowly varying part (a moving average over ~0.4 s) so sustained swells don't count
    let w = ((0.4 / (hop as f64 / pcm.sample_rate as f64)) as usize).max(3);
    let mut prefix = vec![0f64; frames + 1];
    for i in 0..frames {
        prefix[i + 1] = prefix[i] + env[i] as f64;
    }
    let out: Vec<f32> = (0..frames)
        .map(|i| {
            let a = i.saturating_sub(w / 2);
            let b = (i + w / 2 + 1).min(frames);
            let mean = (prefix[b] - prefix[a]) / (b - a) as f64;
            (env[i] as f64 - mean).max(0.0) as f32
        })
        .collect();
    // light smoothing (5-tap triangle) so beat periods that fall between two hops still line up
    let k = [1.0f32, 2.0, 3.0, 2.0, 1.0];
    let smooth: Vec<f32> = (0..frames)
        .map(|i| {
            let mut acc = 0.0;
            for (j, w) in k.iter().enumerate() {
                let idx = i as isize + j as isize - 2;
                if idx >= 0 && (idx as usize) < frames {
                    acc += out[idx as usize] * w;
                }
            }
            acc / 9.0
        })
        .collect();
    (smooth, hop as f64 / pcm.sample_rate as f64)
}

fn autocorr(env: &[f32], lag: usize) -> f64 {
    if lag >= env.len() {
        return 0.0;
    }
    let n = env.len() - lag;
    env[..n].iter().zip(&env[lag..]).map(|(a, b)| (*a as f64) * (*b as f64)).sum::<f64>() / n as f64
}

fn prior(bpm: f64) -> f64 {
    let o = (bpm / 120.0).log2();
    (-0.5 * (o / 1.0).powi(2)).exp()
}

/// Estimated tempo and a 0..1 confidence, or `None` for material without a clear pulse.
pub fn estimate_tempo(env: &[f32], hop_s: f64, min_bpm: f32, max_bpm: f32) -> Option<(f32, f32)> {
    if env.len() < 64 || hop_s <= 0.0 {
        return None;
    }
    let lag_of = |bpm: f64| 60.0 / (bpm * hop_s);
    let lo = lag_of(max_bpm as f64).floor().max(2.0) as usize;
    let hi = (lag_of(min_bpm as f64).ceil() as usize).min(env.len() / 2);
    if hi <= lo + 2 {
        return None;
    }
    let r: Vec<f64> = (0..=hi + 1).map(|l| if l < lo.saturating_sub(1) { 0.0 } else { autocorr(env, l) }).collect();
    let score = |l: usize| r[l] * prior(60.0 / (l as f64 * hop_s));
    let mut best = lo;
    for l in lo..=hi {
        if score(l) > score(best) {
            best = l;
        }
    }
    // faster pulse: half the lag correlates nearly as well → that's the beat
    loop {
        let half = (best as f64 / 2.0).round() as usize;
        if half < lo {
            break;
        }
        let h = (half.saturating_sub(1)..=half + 1).filter(|&l| l >= lo && l <= hi).max_by(|a, b| r[*a].total_cmp(&r[*b]));
        match h {
            Some(h) if r[h] >= 0.85 * r[best] => best = h,
            _ => break,
        }
    }
    if r[best] <= 0.0 {
        return None;
    }
    // parabolic refinement of the peak
    let lag = if best > lo && best < hi {
        let (a, b, c) = (r[best - 1], r[best], r[best + 1]);
        let d = a - 2.0 * b + c;
        if d.abs() > 1e-12 {
            best as f64 + (0.5 * (a - c) / d).clamp(-0.5, 0.5)
        } else {
            best as f64
        }
    } else {
        best as f64
    };
    let bpm = 60.0 / (lag * hop_s);
    let vals = &r[lo..=hi];
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let sd = (vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64).sqrt().max(1e-12);
    let z = ((r[best] - mean) / sd).max(0.0);
    Some((bpm as f32, (z / (z + 3.0)) as f32))
}

/// Seconds from the file start to the first beat of the strongest grid at `bpm`.
pub fn beat_offset(env: &[f32], hop_s: f64, bpm: f32) -> f32 {
    if env.is_empty() || bpm <= 0.0 {
        return 0.0;
    }
    let period = 60.0 / bpm as f64 / hop_s;
    let steps = period.ceil() as usize;
    let mut best = (0usize, f64::MIN);
    for phase in 0..steps.max(1) {
        let mut s = 0.0;
        let mut t = phase as f64;
        while (t as usize) < env.len() {
            let i = t.round() as usize;
            let lo = i.saturating_sub(1);
            let hi = (i + 1).min(env.len() - 1);
            s += env[lo..=hi].iter().copied().fold(0f32, f32::max) as f64;
            t += period;
        }
        if s > best.1 {
            best = (phase, s);
        }
    }
    (best.0 as f64 * hop_s) as f32
}

// ------------------------------------------------------------------ stems

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StemAnalysis {
    pub path: PathBuf,
    pub duration_s: f64,
    pub sample_rate: u32,
    pub channels: u16,
    pub bpm: Option<f32>,
    pub bpm_confidence: f32,
    /// First beat of the detected grid (s).
    pub beat_offset_s: f32,
    pub integrated_lufs: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub loop_seam: Option<LoopSeam>,
    /// (min, max) per bucket for the lane waveform.
    pub peaks: Vec<(f32, f32)>,
}

pub fn analyze_pcm(path: &Path, pcm: &PcmBuffer) -> Result<StemAnalysis> {
    if pcm.frames() == 0 {
        bail!("{} has no audio", path.display());
    }
    let stats = audio::analyze_pcm(pcm, -60.0)?;
    let (env, hop) = onset_envelope(pcm);
    let tempo = estimate_tempo(&env, hop, MIN_BPM, MAX_BPM);
    let offset = tempo.map(|(b, _)| beat_offset(&env, hop, b)).unwrap_or(0.0);
    Ok(StemAnalysis {
        path: path.to_path_buf(),
        duration_s: pcm.duration_s(),
        sample_rate: pcm.sample_rate,
        channels: pcm.channels,
        bpm: tempo.map(|t| (t.0 * 10.0).round() / 10.0),
        bpm_confidence: tempo.map(|t| t.1).unwrap_or(0.0),
        beat_offset_s: offset,
        integrated_lufs: stats.integrated_lufs,
        true_peak_dbtp: stats.true_peak_dbtp,
        loop_seam: loop_seam::check_pcm(pcm, 50).ok(),
        peaks: audio::waveform_pcm(pcm, PEAK_BUCKETS),
    })
}

pub fn analyze_file(path: &Path) -> Result<StemAnalysis> {
    let pcm = audio::decode(path).with_context(|| format!("decoding {}", path.display()))?;
    analyze_pcm(path, &pcm)
}

/// Waveform only (cheap enough for drawing lanes without a full analysis).
pub fn peaks_file(path: &Path) -> Result<Vec<(f32, f32)>> {
    audio::waveform(path, PEAK_BUCKETS)
}

/// What a cue expects of its stems.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CueGrid {
    pub bpm: f32,
    pub beats_per_bar: u32,
    pub bars: u32,
    pub looped: bool,
}

impl CueGrid {
    pub fn length_s(&self) -> f64 {
        60.0 / self.bpm.max(1.0) as f64 * self.beats_per_bar.max(1) as f64 * self.bars as f64
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Fix {
    /// Trim/pad the stem to exactly the cue length.
    FitLength { target_s: f64 },
    /// Set the cue's tempo to the detected one.
    UseTempo { bpm: f32 },
    /// Set the cue's bar count (the stem holds that many bars).
    UseBars { bars: u32 },
    /// Short fades at the wrap point.
    Declick,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignmentNote {
    /// Index into the stems passed in.
    pub stem: usize,
    /// `error` | `warning` | `info`.
    pub level: &'static str,
    pub message: String,
    pub fix: Option<Fix>,
}

fn tempo_matches(detected: f32, bpm: f32) -> bool {
    [1.0f32, 2.0, 0.5, 1.5, 2.0 / 3.0].iter().any(|m| ((detected * m) - bpm).abs() / bpm <= 0.02)
}

/// Compare each stem with the cue: length in bars, tempo, sample rate, loop seam.
pub fn alignment(grid: CueGrid, stems: &[StemAnalysis]) -> Vec<AlignmentNote> {
    let mut v = vec![];
    let want = grid.length_s();
    let bar = want / grid.bars.max(1) as f64;
    for (i, s) in stems.iter().enumerate() {
        let name = s.path.file_name().and_then(|n| n.to_str()).unwrap_or("stem").to_owned();
        let diff = s.duration_s - want;
        if diff.abs() > LENGTH_TOLERANCE_S {
            let bars_in = s.duration_s / bar;
            let whole = bars_in.round();
            if diff > 0.0 && whole >= 2.0 * grid.bars as f64 && (bars_in - whole).abs() < 0.02 {
                v.push(AlignmentNote { stem: i, level: "info", message: format!("{name} holds {whole:.0} bars; the cue is set to {} bars", grid.bars), fix: Some(Fix::UseBars { bars: whole as u32 }) });
            } else {
                v.push(AlignmentNote {
                    stem: i,
                    level: "warning",
                    message: format!("{name} is {:.2} s, but {} bars at {} BPM are {:.2} s — the layers would drift apart when looping", s.duration_s, grid.bars, fmt_bpm(grid.bpm), want),
                    fix: Some(Fix::FitLength { target_s: want }),
                });
            }
        }
        if let Some(b) = s.bpm {
            if s.bpm_confidence >= 0.35 && !tempo_matches(b, grid.bpm) {
                v.push(AlignmentNote { stem: i, level: "warning", message: format!("{name} sounds like {} BPM; the cue is set to {} BPM", fmt_bpm(b), fmt_bpm(grid.bpm)), fix: Some(Fix::UseTempo { bpm: b }) });
            }
        }
        if grid.looped {
            if let Some(ls) = &s.loop_seam {
                if !ls.seamless {
                    v.push(AlignmentNote { stem: i, level: "info", message: format!("{name} may click or jump when it loops ({})", ls.notes.join("; ")), fix: Some(Fix::Declick) });
                }
            }
        }
    }
    if let Some(first) = stems.first() {
        for (i, s) in stems.iter().enumerate().skip(1) {
            if s.sample_rate != first.sample_rate {
                v.push(AlignmentNote { stem: i, level: "info", message: format!("{} Hz here vs {} Hz in the first stem — Unity resamples, but matching rates keep the layers tighter", s.sample_rate, first.sample_rate), fix: None });
            }
        }
    }
    v
}

fn fmt_bpm(b: f32) -> String {
    let s = format!("{b:.1}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Trim (with a short fade-out) or pad with silence to exactly `target_s`.
pub fn fit_to_length(pcm: &mut PcmBuffer, target_s: f64, fade_ms: u32) {
    let c = pcm.channels.max(1) as usize;
    let want = (target_s * pcm.sample_rate as f64).round() as usize;
    let have = pcm.frames();
    if want < have {
        pcm.samples.truncate(want * c);
        let f = ((fade_ms as usize * pcm.sample_rate as usize) / 1000).min(want);
        for i in 0..f {
            let g = i as f32 / f.max(1) as f32;
            for ch in 0..c {
                pcm.samples[(want - 1 - i) * c + ch] *= g;
            }
        }
    } else {
        pcm.samples.resize(want * c, 0.0);
    }
}

/// Short fades at both ends so the wrap point doesn't click (length unchanged).
pub fn declick_wrap(pcm: &mut PcmBuffer, ms: u32) {
    let c = pcm.channels.max(1) as usize;
    let n = pcm.frames();
    let f = ((ms as usize * pcm.sample_rate as usize) / 1000).min(n / 4);
    for i in 0..f {
        let g = i as f32 / f.max(1) as f32;
        for ch in 0..c {
            pcm.samples[i * c + ch] *= g;
            pcm.samples[(n - 1 - i) * c + ch] *= g;
        }
    }
}

/// Apply a fix to a stem file; writes a 24-bit WAV (`out`, may equal the input when it is a WAV).
pub fn apply_fix(input: &Path, out: &Path, fix: &Fix) -> Result<()> {
    let mut pcm = audio::decode(input)?;
    match fix {
        Fix::FitLength { target_s } => fit_to_length(&mut pcm, *target_s, 15),
        Fix::Declick => declick_wrap(&mut pcm, 8),
        Fix::UseTempo { .. } | Fix::UseBars { .. } => bail!("that fix changes the cue, not the file"),
    }
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d)?;
    }
    audio::write_wav(&pcm, out, 24)
}

/// Loudness target per stem so `n` layers together land near −14 LUFS.
pub fn stem_target_lufs(n_layers: usize) -> f32 {
    -14.0 - 10.0 * (n_layers.max(1) as f32).log10()
}

/// Master stems in place (WAV, no silence trimming — lengths stay bar-exact).
pub fn master_stems(files: &[PathBuf], n_layers: usize) -> Vec<Result<MasterReport, String>> {
    files
        .iter()
        .map(|f| {
            let mut o = MasterOptions::new(AudioKind::Music, f.parent().unwrap_or(Path::new(".")));
            o.target_lufs = Some(stem_target_lufs(n_layers));
            o.trim_silence = false;
            o.make_loop = false;
            o.output = OutputFormat::Wav;
            audio::master(f, &o).map_err(|e| format!("{}: {e:#}", f.display()))
        })
        .collect()
}

// ------------------------------------------------------------------ preview mix

/// Stems converted to one sample rate and stereo, ready to mix sample-accurately.
#[derive(Debug, Clone)]
pub struct MixBuffers {
    pub sample_rate: u32,
    /// Frames of the longest stem (shorter ones are silent past their end).
    pub frames: usize,
    /// Interleaved stereo per stem.
    pub stems: Vec<Vec<f32>>,
}

fn to_stereo_at(pcm: &PcmBuffer, sr: u32) -> Vec<f32> {
    let c = pcm.channels.max(1) as usize;
    let n = pcm.frames();
    let frame = |i: usize| -> (f32, f32) {
        let f = &pcm.samples[i * c..i * c + c];
        if c == 1 {
            (f[0], f[0])
        } else {
            (f[0], f[1])
        }
    };
    if pcm.sample_rate == sr || n == 0 {
        return (0..n).flat_map(|i| {
            let (l, r) = frame(i);
            [l, r]
        })
        .collect();
    }
    let ratio = pcm.sample_rate as f64 / sr as f64;
    let out_n = ((n as f64) / ratio).floor() as usize;
    let mut v = Vec::with_capacity(out_n * 2);
    for j in 0..out_n {
        let pos = j as f64 * ratio;
        let i = pos.floor() as usize;
        let t = (pos - i as f64) as f32;
        let (a, b) = (frame(i.min(n - 1)), frame((i + 1).min(n - 1)));
        v.push(a.0 + (b.0 - a.0) * t);
        v.push(a.1 + (b.1 - a.1) * t);
    }
    v
}

/// Resample (linear) everything to the highest sample rate among the stems.
pub fn prepare_mix(stems: &[PcmBuffer]) -> Result<MixBuffers> {
    let sr = stems.iter().map(|p| p.sample_rate).max().context("no stems to play")?;
    if sr == 0 {
        bail!("stem without a sample rate");
    }
    let stems: Vec<Vec<f32>> = stems.iter().map(|p| to_stereo_at(p, sr)).collect();
    let frames = stems.iter().map(|s| s.len() / 2).max().unwrap_or(0);
    if frames == 0 {
        bail!("the stems are empty");
    }
    Ok(MixBuffers { sample_rate: sr, frames, stems })
}

/// Largest per-sample gain change (≈ 45 ms for a full 0→1 sweep at 44.1 kHz): no zipper noise.
pub const GAIN_STEP: f32 = 1.0 / 2048.0;

pub fn step_gain(cur: f32, target: f32) -> f32 {
    if (target - cur).abs() <= GAIN_STEP {
        target
    } else if target > cur {
        cur + GAIN_STEP
    } else {
        cur - GAIN_STEP
    }
}

/// One output frame: Σ stem × gain, soft-clipped. `gains` move toward `targets`.
pub fn mix_frame(m: &MixBuffers, frame: usize, gains: &mut [f32], targets: &[f32]) -> (f32, f32) {
    let (mut l, mut r) = (0f32, 0f32);
    for (k, s) in m.stems.iter().enumerate() {
        let t = targets.get(k).copied().unwrap_or(0.0);
        let g = step_gain(gains[k], t);
        gains[k] = g;
        if g > 0.0 && frame * 2 + 1 < s.len() {
            l += s[frame * 2] * g;
            r += s[frame * 2 + 1] * g;
        }
    }
    (soft_clip(l), soft_clip(r))
}

fn soft_clip(x: f32) -> f32 {
    if x.abs() <= 0.9 {
        x
    } else {
        x.signum() * (0.9 + 0.1 * ((x.abs() - 0.9) / 0.1).tanh())
    }
}

/// Synthetic click track (tests and the doc example): a 10 ms 1 kHz burst on every beat, accented downbeats.
pub fn click_track(bpm: f32, beats: usize, sample_rate: u32, beats_per_bar: usize) -> PcmBuffer {
    let period = (60.0 / bpm as f64 * sample_rate as f64) as usize;
    let len = (10 * sample_rate as usize) / 1000;
    let mut s = vec![0f32; period * beats];
    for b in 0..beats {
        let amp = if beats_per_bar > 0 && b % beats_per_bar == 0 { 0.9 } else { 0.5 };
        for i in 0..len {
            let t = i as f32 / sample_rate as f32;
            let env = 1.0 - i as f32 / len as f32;
            s[b * period + i] = amp * env * (t * 1000.0 * std::f32::consts::TAU).sin();
        }
    }
    PcmBuffer { sample_rate, channels: 1, samples: s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_tempo_of_click_tracks() {
        for bpm in [72.0f32, 90.0, 100.0, 120.0, 128.0, 140.0, 174.0] {
            let pcm = click_track(bpm, (bpm as usize / 4).max(24), 44_100, 4);
            let (env, hop) = onset_envelope(&pcm);
            let (got, conf) = estimate_tempo(&env, hop, MIN_BPM, MAX_BPM).expect("tempo");
            assert!((got - bpm).abs() <= 1.0, "{bpm}: got {got}");
            assert!(conf > 0.3, "{bpm}: confidence {conf}");
        }
    }

    #[test]
    fn eighth_note_hats_do_not_double_the_tempo() {
        let sr = 44_100;
        let bpm = 100.0f32;
        let beat = (60.0 / bpm as f64 * sr as f64) as usize;
        let mut s = vec![0f32; beat * 32];
        for b in 0..32 {
            for (start, amp, freq) in [(b * beat, 0.9f32, 80.0f32), (b * beat + beat / 2, 0.12, 6000.0)] {
                for i in 0..(sr as usize / 100) {
                    let t = i as f32 / sr as f32;
                    s[start + i] += amp * (1.0 - i as f32 / (sr as f32 / 100.0)) * (t * freq * std::f32::consts::TAU).sin();
                }
            }
        }
        let pcm = PcmBuffer { sample_rate: sr, channels: 1, samples: s };
        let (env, hop) = onset_envelope(&pcm);
        let (got, _) = estimate_tempo(&env, hop, MIN_BPM, MAX_BPM).unwrap();
        assert!((got - bpm).abs() <= 1.0, "got {got}");
    }

    #[test]
    fn beat_grid_offset() {
        let sr = 44_100;
        let mut pcm = click_track(120.0, 32, sr, 4);
        let pad = (0.125 * sr as f64) as usize; // first beat at 125 ms
        let mut s = vec![0f32; pad];
        s.extend(pcm.samples);
        pcm.samples = s;
        let (env, hop) = onset_envelope(&pcm);
        let off = beat_offset(&env, hop, 120.0);
        assert!((off - 0.125).abs() < 0.015, "offset {off}");
    }

    #[test]
    fn silence_has_no_tempo() {
        let pcm = PcmBuffer { sample_rate: 44_100, channels: 1, samples: vec![0.0; 44_100 * 4] };
        let (env, hop) = onset_envelope(&pcm);
        assert!(estimate_tempo(&env, hop, MIN_BPM, MAX_BPM).is_none());
    }

    fn stem(name: &str, dur: f64, bpm: Option<f32>) -> StemAnalysis {
        StemAnalysis {
            path: PathBuf::from(name),
            duration_s: dur,
            sample_rate: 44_100,
            channels: 2,
            bpm,
            bpm_confidence: 0.8,
            beat_offset_s: 0.0,
            integrated_lufs: None,
            true_peak_dbtp: None,
            loop_seam: None,
            peaks: vec![],
        }
    }

    #[test]
    fn alignment_notes() {
        let grid = CueGrid { bpm: 120.0, beats_per_bar: 4, bars: 8, looped: true }; // 16 s
        let notes = alignment(grid, &[stem("ok.wav", 16.0, Some(120.0)), stem("short.wav", 15.8, Some(60.0)), stem("double.wav", 32.0, None), stem("fast.wav", 16.0, Some(128.0))]);
        assert!(!notes.iter().any(|n| n.stem == 0), "{notes:#?}");
        assert!(notes.iter().any(|n| n.stem == 1 && n.fix == Some(Fix::FitLength { target_s: 16.0 }) && n.message.contains("15.80 s")), "half-time tempo counts as matching");
        assert!(notes.iter().any(|n| n.stem == 2 && n.fix == Some(Fix::UseBars { bars: 16 })));
        assert!(notes.iter().any(|n| n.stem == 3 && n.fix == Some(Fix::UseTempo { bpm: 128.0 })));
        assert_eq!(notes.iter().filter(|n| n.stem == 1).count(), 1);
    }

    #[test]
    fn fit_and_declick() {
        let mut pcm = PcmBuffer { sample_rate: 1000, channels: 2, samples: vec![1.0; 2 * 1500] };
        fit_to_length(&mut pcm, 1.0, 10);
        assert_eq!(pcm.frames(), 1000);
        assert_eq!(pcm.samples[2 * 999], 0.0, "faded out");
        fit_to_length(&mut pcm, 1.2, 10);
        assert_eq!(pcm.frames(), 1200);
        assert_eq!(pcm.samples[2 * 1100], 0.0, "padded with silence");
        let mut p = PcmBuffer { sample_rate: 1000, channels: 1, samples: vec![1.0; 400] };
        declick_wrap(&mut p, 10);
        assert_eq!(p.samples[0], 0.0);
        assert_eq!(p.samples[399], 0.0);
        assert_eq!(p.samples[200], 1.0);
        assert_eq!(p.frames(), 400);
    }

    #[test]
    fn stem_targets_sum_near_minus_14() {
        assert_eq!(stem_target_lufs(1), -14.0);
        assert!((stem_target_lufs(4) - (-20.02)).abs() < 0.01);
    }

    #[test]
    fn mix_buffers_and_gains() {
        let a = PcmBuffer { sample_rate: 48_000, channels: 2, samples: vec![0.5; 2 * 480] };
        let b = PcmBuffer { sample_rate: 24_000, channels: 1, samples: vec![0.25; 120] };
        let m = prepare_mix(&[a, b]).unwrap();
        assert_eq!(m.sample_rate, 48_000);
        assert_eq!(m.frames, 480);
        assert_eq!(m.stems[1].len(), 2 * 240, "resampled 2× and made stereo");
        let mut g = vec![1.0, 1.0];
        let (l, r) = mix_frame(&m, 10, &mut g, &[1.0, 1.0]);
        assert!((l - 0.75).abs() < 1e-6 && (r - 0.75).abs() < 1e-6);
        let (l, _) = mix_frame(&m, 300, &mut g, &[1.0, 1.0]);
        assert!((l - 0.5).abs() < 1e-6, "past the short stem's end only the long one plays");
        let mut g = vec![0.0, 0.0];
        mix_frame(&m, 0, &mut g, &[1.0, 0.0]);
        assert!((g[0] - GAIN_STEP).abs() < 1e-9, "gains ramp, they don't jump");
        assert!(soft_clip(3.0) <= 1.0 && soft_clip(0.5) == 0.5);
    }
}
