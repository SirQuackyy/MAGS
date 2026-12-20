//! Playback-only gain and loop seam inspection for one immutable decoded source. The measured signals
//! and waveform never pass through a file encoder or a second decoder.
use crate::audio::{self, AudioStats, PcmBuffer};
use anyhow::{ensure, Result};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

const REFERENCE_LUFS: f64 = -23.;
const CEILING_DBTP: f64 = -1.;

pub struct Clip {
    pcm: Arc<PcmBuffer>,
    pub stats: AudioStats,
    pub envelope: Vec<(f32, f32)>,
    seam: Option<Seam>,
}

/// Two equal, non-overlapping slices of the decoded signal. The last source
/// frame and the first source frame meet at exactly half the preview width.
pub struct Seam {
    frames_per_side: usize,
    pub seconds_per_side: f64,
    pub envelope: Vec<(f32, f32)>,
}

fn columns(pcm: &PcmBuffer, offset: usize, frames: usize, limit: usize) -> Vec<(f32, f32)> {
    let count = frames.min(limit);
    let channels = usize::from(pcm.channels);
    (0..count)
        .map(|i| {
            let start = (offset + i * frames / count) * channels;
            let end = (offset + (i + 1) * frames / count) * channels;
            pcm.samples[start..end]
                .iter()
                .fold((0f32, 0f32), |(lo, hi), &x| (lo.min(x), hi.max(x)))
        })
        .collect()
}

impl Clip {
    pub fn read(path: &Path, active: impl Fn() -> bool) -> Result<Self> {
        let pcm = audio::decode_preview(path, &active)?;
        ensure!(active(), "Audio selection changed");
        Self::from_pcm(pcm)
    }

    pub fn read_bytes(path: &Path, bytes: Vec<u8>, active: impl Fn() -> bool) -> Result<Self> {
        let pcm = audio::decode_preview_bytes(path, bytes, &active)?;
        ensure!(active(), "Audio selection changed");
        Self::from_pcm(pcm)
    }

    pub fn from_pcm(pcm: PcmBuffer) -> Result<Self> {
        ensure!(
            (1..=8).contains(&pcm.channels)
                && (8_000..=192_000).contains(&pcm.sample_rate)
                && pcm.frames() > 0
                && pcm.samples.len() % pcm.channels as usize == 0
                && pcm.samples.len() <= 24 * 1024 * 1024
                && pcm.samples.iter().all(|v| v.is_finite()),
            "Preview needs finite, complete audio frames, 1–8 channels, 8–192 kHz"
        );
        // Keep opposite-phase channels visible. Averaging them before
        // drawing would present a loud stereo clip as digital silence.
        let frames = pcm.frames();
        let envelope = columns(&pcm, 0, frames, 480);
        // Compute at most one extra second on the same decoding worker.
        // Short clips divide at the midpoint. Skip an odd middle frame
        // instead of repeating it or nudging the end-to-start boundary.
        let half = (pcm.sample_rate as usize / 2).min(frames / 2);
        let seam = (half > 0).then(|| {
            let mut envelope = columns(&pcm, frames - half, half, 240);
            envelope.extend(columns(&pcm, 0, half, 240));
            Seam {
                frames_per_side: half,
                seconds_per_side: half as f64 / pcm.sample_rate as f64,
                envelope,
            }
        });
        Ok(Self {
            stats: audio::analyze_pcm(&pcm, -60.)?,
            envelope,
            seam,
            pcm: Arc::new(pcm),
        })
    }

    /// Bring both sides down to one level. Neither a quiet reference nor a
    /// high transient on either side can cause amplification or a clipped match.
    pub fn level(&self, other: Option<&Self>) -> Option<Level> {
        fn upper(stats: &AudioStats) -> Option<f64> {
            let loudness = stats.integrated_lufs.filter(|v| v.is_finite())?;
            let peak = stats.true_peak_dbtp.filter(|v| v.is_finite())?;
            Some(loudness + (CEILING_DBTP - peak).min(0.))
        }
        let mut target = REFERENCE_LUFS.min(upper(&self.stats)?);
        if let Some(other) = other {
            target = target.min(upper(&other.stats)?);
        }
        let db = target - self.stats.integrated_lufs?;
        let gain = 10f64.powf(db / 20.) as f32;
        (gain > 0. && gain <= 1. && db.is_finite()).then_some(Level {
            target_lufs: target,
            gain_db: db,
            gain,
        })
    }

    pub fn seam(&self) -> Option<&Seam> {
        self.seam.as_ref()
    }

    /// One pass from tail into head. Repeating this excerpt would introduce
    /// an artificial jump from head back to tail, so loop controls cannot
    /// turn it into a repeating source. No fade is added at the real seam.
    pub fn seam_stream(&self, level: Option<Level>) -> Option<(Monitor, Stream)> {
        let width = self.seam()?.frames_per_side * usize::from(self.pcm.channels);
        let (monitor, mut source) = self.stream(level, false);
        source.index = self.pcm.samples.len() - width;
        source.wrap_once = Some(width);
        Some((monitor, source))
    }

    pub fn stream(&self, level: Option<Level>, looped: bool) -> (Monitor, Stream) {
        self.stream_from(level, looped, 0.)
    }

    pub fn stream_from(
        &self,
        level: Option<Level>,
        looped: bool,
        seconds: f64,
    ) -> (Monitor, Stream) {
        let frame = if seconds.is_finite() {
            (seconds.max(0.) * f64::from(self.pcm.sample_rate)).round() as usize
        } else {
            0
        }
        .min(self.pcm.frames() - 1);
        let gain = level.map_or(1., |v| v.gain);
        let controls = Arc::new(Controls {
            gain: AtomicU32::new(gain.to_bits()),
            looped: AtomicBool::new(looped),
        });
        let source = Stream {
            pcm: self.pcm.clone(),
            controls: controls.clone(),
            index: frame * usize::from(self.pcm.channels),
            end: self.pcm.samples.len(),
            wrap_once: None,
            remaining: 0,
            gain,
            goal: gain,
        };
        (Monitor(controls), source)
    }
}

#[derive(Clone, Copy)]
pub struct Level {
    pub target_lufs: f64,
    pub gain_db: f64,
    gain: f32,
}

struct Controls {
    gain: AtomicU32,
    looped: AtomicBool,
}

pub struct Monitor(Arc<Controls>);
impl Monitor {
    pub fn level(&self, level: Option<Level>) {
        self.0
            .gain
            .store(level.map_or(1., |v| v.gain).to_bits(), Ordering::Relaxed);
    }
    pub fn looped(&self, looped: bool) {
        self.0.looped.store(looped, Ordering::Relaxed);
    }
}

pub struct Stream {
    pcm: Arc<PcmBuffer>,
    controls: Arc<Controls>,
    index: usize,
    end: usize,
    wrap_once: Option<usize>,
    remaining: u32,
    gain: f32,
    goal: f32,
}

impl Iterator for Stream {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.index >= self.end {
            if let Some(head_end) = self.wrap_once.take() {
                self.end = head_end;
            } else if self.end != self.pcm.samples.len()
                || !self.controls.looped.load(Ordering::Relaxed)
            {
                return None;
            }
            self.index = 0;
        }
        // Read the target once per frame, keeping stereo channels together.
        // An 8 ms ramp preserves position and avoids a gain step at the switch.
        if self.index % self.pcm.channels as usize == 0 {
            let goal = f32::from_bits(self.controls.gain.load(Ordering::Relaxed));
            if self.goal != goal {
                self.goal = goal;
                self.remaining = self.pcm.sample_rate * 8 / 1000;
            }
            if self.remaining > 0 {
                self.gain += (self.goal - self.gain) / self.remaining as f32;
                self.remaining -= 1;
            }
        }
        let value = self.pcm.samples[self.index] * self.gain;
        self.index += 1;
        Some(value)
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl rodio::Source for Stream {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        std::num::NonZero::new(self.pcm.channels).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        std::num::NonZero::new(self.pcm.sample_rate).unwrap()
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        // Looping can be switched during playback.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_from_a_time_selects_a_complete_frame_and_preserves_the_seam() {
        let clip = Clip::from_pcm(PcmBuffer {
            sample_rate: 8000,
            channels: 2,
            samples: vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
        })
        .unwrap();
        let (_, source) = clip.stream_from(None, true, 2. / 8000.);
        assert_eq!(
            source.take(6).collect::<Vec<_>>(),
            [0.5, 0.6, 0.7, 0.8, 0.1, 0.2]
        );
        let (_, source) = clip.stream_from(None, false, f64::INFINITY);
        assert_eq!(source.take(2).collect::<Vec<_>>(), [0.1, 0.2]);
    }

    fn tone(amp: f32) -> Clip {
        Clip::from_pcm(PcmBuffer {
            sample_rate: 24_000,
            channels: 2,
            samples: (0..24_000)
                .flat_map(|i| {
                    let sample = (std::f32::consts::TAU * 440. * i as f32 / 24_000.).sin() * amp;
                    [sample, -sample]
                })
                .collect(),
        })
        .unwrap()
    }

    #[test]
    fn matching_uses_both_real_signals_without_boost_or_a_write() {
        let a = tone(0.8);
        let b = tone(0.025);
        assert!(a.envelope.iter().any(|&(lo, hi)| lo < -0.7 && hi > 0.7));
        let va = a.level(Some(&b)).unwrap();
        let vb = b.level(Some(&a)).unwrap();
        assert_eq!(va.target_lufs, vb.target_lufs);
        assert!(va.gain_db < -25. && vb.gain_db.abs() < 1e-6);
        let (_, first) = a.stream(Some(va), false);
        let (_, second) = b.stream(Some(vb), false);
        assert!(first.zip(second).all(|(x, y)| (x - y).abs() < 0.0001));
        assert!(a.pcm.samples.iter().any(|v| *v > 0.7));
        let mut transient = tone(0.05);
        transient.stats.true_peak_dbtp = Some(2.);
        let cap = transient.level(Some(&a)).unwrap();
        assert!(cap.gain_db <= -3. + 1e-6);
        assert_eq!(
            a.level(Some(&transient)).unwrap().target_lufs,
            cap.target_lufs
        );
        let silence = tone(0.);
        assert!(a.level(Some(&silence)).is_none());
        assert!(silence.level(None).is_none());
    }

    #[test]
    fn switching_preserves_position_and_channels_and_loop_toggle_takes_effect() {
        let clip = tone(0.75);
        let matched = clip.level(None).unwrap();
        let (handle, mut stream) = clip.stream(None, true);
        for i in 0..1_000 {
            let left = stream.next().unwrap();
            if i == 32 {
                handle.level(Some(matched));
            }
            if i == 350 {
                handle.level(None);
            }
            let right = stream.next().unwrap();
            assert_eq!(left, -right);
            if i == 320 {
                assert_eq!(left, clip.pcm.samples[i * 2] * matched.gain);
            }
            if i > 600 {
                assert_eq!(left, clip.pcm.samples[i * 2]);
            }
        }
        let rest = clip.pcm.samples.len() - 2_000;
        assert_eq!(stream.nth(rest), Some(clip.pcm.samples[0]));
        handle.looped(false);
        assert_eq!(stream.count(), clip.pcm.samples.len() - 1);
    }

    #[test]
    fn rejects_invalid_frames_and_cancels_a_decode_without_replacing_a_file() {
        for samples in [vec![f32::NAN, 0.], vec![0.], vec![]] {
            assert!(Clip::from_pcm(PcmBuffer {
                sample_rate: 24_000,
                channels: 2,
                samples
            })
            .is_err());
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("check.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 24_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut file = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..2048 {
            file.write_sample((i as i16) * 10).unwrap();
        }
        file.finalize().unwrap();
        let original = std::fs::read(&path).unwrap();
        assert!(Clip::read(&path, || false).is_err());
        let clip = Clip::read(&path, || true).unwrap();
        assert_eq!(clip.stream(None, false).1.count(), 2048);
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn inspect_seam_matches_exact_tail_then_head_and_never_adds_a_second_jump() {
        let pcm = PcmBuffer {
            sample_rate: 8_000,
            channels: 2,
            samples: (0..16_000)
                .flat_map(|frame| {
                    let v = if frame < 4_000 {
                        0.25
                    } else if frame >= 12_000 {
                        -0.75
                    } else {
                        0.99
                    };
                    [v, -v]
                })
                .collect(),
        };
        let clip = Clip::from_pcm(pcm).unwrap();
        let seam = clip.seam().unwrap();
        assert_eq!(seam.seconds_per_side, 0.5);
        assert_eq!(seam.envelope.len(), 480);
        assert_eq!(seam.envelope[..240], [(-0.75, 0.75); 240]);
        assert_eq!(seam.envelope[240..], [(-0.25, 0.25); 240]);
        let (monitor, mut stream) = clip.seam_stream(None).unwrap();
        monitor.looped(true);
        let samples: Vec<_> = stream.by_ref().take(16_001).collect();
        assert_eq!(samples.len(), 16_000);
        assert_eq!(&samples[..8_000], &clip.pcm.samples[24_000..]);
        assert_eq!(&samples[8_000..], &clip.pcm.samples[..8_000]);
        assert_eq!(stream.next(), None);
        assert!((clip.stats.loop_seam_db.unwrap() - 0.).abs() < 1e-6);
        // Full playback still starts at the first frame and can wrap.
        assert_eq!(clip.stream(None, true).1.nth(32_000), Some(0.25));
    }

    #[test]
    fn short_and_odd_clips_never_duplicate_the_middle_or_split_channels() {
        for n in [1, 2, 3, 4, 11, 12] {
            let clip = Clip::from_pcm(PcmBuffer {
                sample_rate: 8_000,
                channels: 2,
                samples: (1..=n)
                    .flat_map(|i| [i as f32 / 20., -(i as f32) / 20.])
                    .collect(),
            })
            .unwrap();
            let half = n / 2;
            if n == 1 {
                assert!(clip.seam().is_none() && clip.seam_stream(None).is_none());
                continue;
            }
            let seam = clip.seam().unwrap();
            assert_eq!(seam.envelope.len(), half * 2);
            assert_eq!(seam.seconds_per_side, half as f64 / 8_000.);
            let out = clip.seam_stream(None).unwrap().1.collect::<Vec<_>>();
            assert_eq!(out.len(), half * 4);
            let samples = &clip.pcm.samples;
            assert_eq!(&out[..half * 2], &samples[(n - half) * 2..]);
            assert_eq!(&out[half * 2..], &samples[..half * 2]);
        }
    }

    #[test]
    fn monitor_matching_remains_frame_aligned_across_the_raw_boundary() {
        let clip = tone(0.75);
        let matched = clip.level(None).unwrap();
        let (monitor, mut stream) = clip.seam_stream(Some(matched)).unwrap();
        let middle = clip.pcm.samples.len() / 2;
        for i in (0..middle).step_by(2) {
            let l = stream.next().unwrap();
            assert_eq!(l, clip.pcm.samples[middle + i] * matched.gain);
            if i == middle - 2 {
                monitor.level(None);
            }
            assert_eq!(stream.next(), Some(-l));
        }
        for i in (0..middle).step_by(2) {
            let l = stream.next().unwrap();
            assert_eq!(stream.next(), Some(-l));
            if i > 400 {
                assert_eq!(l, clip.pcm.samples[i]);
            }
        }
        assert_eq!(stream.next(), None);
    }
}
