//! Loop-seam check for music / ambience / looping SFX: does the end flow into
//! the start? Compares head/tail RMS (a level jump is audible as a "bump") and
//! the sample step across the wrap point against the clip's typical
//! sample-to-sample step (a click). Fix: an equal-power tail→head crossfade
//! ([`crate::audio::make_loop`], `make_loop` in mastering).

use crate::audio::{self, PcmBuffer};
use anyhow::{bail, Result};
use serde::Serialize;
use std::path::Path;

/// Max head/tail RMS difference, dB.
pub const MAX_LEVEL_JUMP_DB: f32 = 3.0;
/// Max wrap step relative to the median-ish typical step.
pub const MAX_CLICK_RATIO: f32 = 4.0;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoopSeam {
    pub duration_s: f64,
    pub window_ms: u32,
    pub head_rms_dbfs: f32,
    pub tail_rms_dbfs: f32,
    pub level_jump_db: f32,
    /// |last frame − first frame| (mean over channels).
    pub wrap_step: f32,
    /// Mean |frame[i+1] − frame[i]| over the clip.
    pub typical_step: f32,
    pub click_ratio: f32,
    pub seamless: bool,
    pub notes: Vec<String>,
}

fn db(x: f64) -> f32 {
    if x <= 1e-10 {
        -100.0
    } else {
        (20.0 * x.log10()) as f32
    }
}

fn rms(pcm: &PcmBuffer, start: usize, end: usize) -> f64 {
    let ch = pcm.channels as usize;
    let s = &pcm.samples[start * ch..end * ch];
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / s.len() as f64).sqrt()
}

fn r2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

pub fn check_pcm(pcm: &PcmBuffer, window_ms: u32) -> Result<LoopSeam> {
    let frames = pcm.frames();
    let ch = pcm.channels as usize;
    let win = ((window_ms as u64 * pcm.sample_rate as u64 / 1000) as usize).max(1);
    if ch == 0 || frames < win * 4 {
        bail!("clip too short for a loop-seam check ({:.2} s)", pcm.duration_s());
    }
    let head = db(rms(pcm, 0, win));
    let tail = db(rms(pcm, frames - win, frames));
    let frame = |i: usize| &pcm.samples[i * ch..(i + 1) * ch];
    let step = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / ch as f32;
    let wrap = step(frame(frames - 1), frame(0));
    let stride = (frames / 200_000).max(1);
    let (mut sum, mut n) = (0.0f64, 0u64);
    let mut i = 0;
    while i + 1 < frames {
        sum += step(frame(i), frame(i + 1)) as f64;
        n += 1;
        i += stride;
    }
    let typical = (sum / n.max(1) as f64) as f32;
    let click = wrap / typical.max(1e-5);
    let silent = head < -60.0 && tail < -60.0;
    let jump = (head - tail).abs();
    let mut notes = vec![];
    if !silent && jump > MAX_LEVEL_JUMP_DB {
        notes.push(format!("level jumps {jump:.1} dB at the loop point (head {head:.1} dBFS, tail {tail:.1} dBFS)"));
    }
    if click > MAX_CLICK_RATIO && wrap > 0.01 {
        notes.push(format!("waveform step at the wrap is {click:.1}× the typical step — audible click"));
    }
    let seamless = notes.is_empty();
    if !seamless {
        notes.push("fix: master with a loop crossfade (make_loop) or regenerate with loop=true".into());
    }
    Ok(LoopSeam { duration_s: pcm.duration_s(), window_ms, head_rms_dbfs: r2(head), tail_rms_dbfs: r2(tail), level_jump_db: r2(jump), wrap_step: wrap, typical_step: typical, click_ratio: r2(click), seamless, notes })
}

pub fn check(path: &Path) -> Result<LoopSeam> {
    check_pcm(&audio::decode(path)?, 50)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(sr: u32, secs: f32, f: impl Fn(f32) -> f32) -> PcmBuffer {
        let n = (sr as f32 * secs) as usize;
        PcmBuffer { sample_rate: sr, channels: 1, samples: (0..n).map(|i| f(i as f32 / sr as f32)).collect() }
    }

    #[test]
    fn seamless_and_broken_loops() {
        // 2 s of an integer number of 220 Hz cycles: wraps perfectly
        let ok = check_pcm(&tone(44_100, 2.0, |t| 0.5 * (t * 220.0 * std::f32::consts::TAU).sin()), 50).unwrap();
        assert!(ok.seamless, "{ok:?}");
        // fade-out tail: level jump at the wrap
        let fade = check_pcm(&tone(44_100, 2.0, |t| (1.0 - t / 2.0).powi(3) * 0.5 * (t * 220.0 * std::f32::consts::TAU).sin()), 50).unwrap();
        assert!(!fade.seamless && fade.level_jump_db > 10.0, "{fade:?}");
        // DC offset ramp: hard click at the wrap
        let ramp = check_pcm(&tone(44_100, 2.0, |t| -0.4 + 0.4 * t + 0.05 * (t * 220.0 * std::f32::consts::TAU).sin()), 50).unwrap();
        assert!(!ramp.seamless && ramp.click_ratio > MAX_CLICK_RATIO, "{ramp:?}");
        // the mastering crossfade fixes the click
        let mut p = tone(44_100, 2.0, |t| -0.4 + 0.4 * t + 0.05 * (t * 220.0 * std::f32::consts::TAU).sin());
        crate::audio::make_loop(&mut p, 250).unwrap();
        let fixed = check_pcm(&p, 50).unwrap();
        assert!(fixed.click_ratio < ramp.click_ratio, "{fixed:?}");
        assert!(check_pcm(&tone(44_100, 0.05, |_| 0.0), 50).is_err());
    }
}
