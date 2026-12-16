//! Local voice preview. Mix in project time, measure before attenuation and
//! use the same interleaved iterator for the device and the silent test sink.
use anyhow::{ensure, Result};
use hound::{SampleFormat, WavReader};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

pub const RATE: usize = 48_000;
const MAX_SECONDS: usize = 120;

pub struct Builder {
    stereo: Vec<f32>,
    work: usize,
    pub rates: std::collections::BTreeSet<u32>,
    count: usize,
    cropped: usize,
}

impl Builder {
    pub fn new(duration: f64) -> Result<Self> {
        ensure!(
            duration.is_finite() && duration > 0. && duration <= MAX_SECONDS as f64,
            "Mix supports timelines up to 120 s"
        );
        let frames = (duration * RATE as f64).round() as usize;
        ensure!(frames > 0, "Empty timeline");
        Ok(Self {
            stereo: vec![0.; frames * 2],
            work: 0,
            rates: Default::default(),
            count: 0,
            cropped: 0,
        })
    }

    /// Add a cue at unity gain, interpolating within the source clock. Mono
    /// routes equally to both sides. No downmix of unknown channel layouts.
    pub fn add(&mut self, at: f64, bytes: &[u8]) -> Result<()> {
        ensure!(at.is_finite() && at >= 0., "Invalid cue time");
        let first = (at * RATE as f64).round() as usize;
        let out = self.stereo.len() / 2;
        ensure!(first < out, "Cue begins beyond the final frame");
        ensure!(bytes.len() <= 8 * 1024 * 1024, "Clip exceeds 8 MiB");
        let mut wav = WavReader::new(bytes)?;
        let spec = wav.spec();
        let count = wav.duration() as usize;
        let channels = usize::from(spec.channels);
        ensure!(
            (1..=2).contains(&channels)
                && spec.sample_format == SampleFormat::Int
                && spec.bits_per_sample == 16
                && (8_000..=192_000).contains(&spec.sample_rate)
                && count > 0
                && wav.len() as usize <= bytes.len() / 2,
            "Expected mono/stereo PCM16 WAV, 8–192 kHz"
        );
        let n = (count as u64 * RATE as u64).div_ceil(u64::from(spec.sample_rate)) as usize;
        let span = n.min(out - first);
        ensure!(
            self.work + span <= RATE * MAX_SECONDS * 4,
            "Too many overlapping voices"
        );
        let data = wav
            .samples::<i16>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ensure!(data.len() == count * channels, "Incomplete audio clip");
        for frame in 0..span {
            let sample = frame as u64 * u64::from(spec.sample_rate);
            let a = (sample / RATE as u64) as usize;
            let b = (a + 1).min(count - 1);
            let blend = (sample % RATE as u64) as f32 / RATE as f32;
            for side in 0..2 {
                let v = |i| f32::from(data[i * channels + side % channels]) / 32768.;
                self.stereo[(first + frame) * 2 + side] += v(a) + (v(b) - v(a)) * blend;
            }
        }
        self.work += span;
        self.cropped += usize::from(span != n);
        self.rates.insert(spec.sample_rate);
        self.count += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<Mix> {
        ensure!(self.count > 0, "No audio cues");
        let mut peak = 0f32;
        let mut over = 0;
        for pair in self.stereo.chunks_exact(2) {
            let v = pair[0].abs().max(pair[1].abs());
            peak = peak.max(v);
            over += usize::from(v > 1.);
        }
        // A single monitor-only gain preserves exact relative balances.
        let gain = 0.5f32 / peak.max(1.);
        Ok(Mix {
            samples: Arc::new(self.stereo),
            peak,
            over,
            gain,
            count: self.count,
            cropped: self.cropped,
            rates: self.rates.into_iter().collect(),
        })
    }
}

pub struct Mix {
    samples: Arc<Vec<f32>>,
    pub peak: f32,
    pub over: usize,
    pub gain: f32,
    pub count: usize,
    pub cropped: usize,
    pub rates: Vec<u32>,
}
impl Mix {
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }
    pub fn play(&self, position: f64, silent: bool, now: Instant) -> Result<Sink> {
        ensure!(position.is_finite() && position >= 0., "Invalid playhead");
        let frame = (position * RATE as f64).round() as usize;
        ensure!(frame < self.frames(), "End of audio");
        let clock = Arc::new(AtomicUsize::new(frame));
        let source = Stream {
            samples: self.samples.clone(),
            clock: clock.clone(),
            next: frame * 2,
            gain: self.gain,
        };
        let output = if silent {
            Output::Silent {
                source,
                first: frame,
                started: now,
                peak: 0.,
            }
        } else {
            #[cfg(any(windows, target_os = "macos"))]
            {
                let device = super::output_sink()?;
                let player = rodio::Player::connect_new(device.mixer());
                player.append(source);
                Output::Device {
                    player,
                    _device: device,
                }
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            anyhow::bail!("Voice playback requires macOS or Windows")
        };
        Ok(Sink {
            output,
            clock,
            end: self.frames(),
        })
    }
}

struct Stream {
    samples: Arc<Vec<f32>>,
    clock: Arc<AtomicUsize>,
    next: usize,
    gain: f32,
}
impl Iterator for Stream {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let sample = *self.samples.get(self.next)?;
        self.next += 1;
        if self.next % 2 == 0 {
            self.clock.store(self.next / 2, Ordering::Relaxed);
        }
        Some(sample * self.gain)
    }
}
#[cfg(any(windows, target_os = "macos"))]
impl rodio::Source for Stream {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        std::num::NonZero::new(2).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        std::num::NonZero::new(RATE as u32).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f64(
            self.samples.len() as f64 / (2 * RATE) as f64,
        ))
    }
}

enum Output {
    Silent {
        source: Stream,
        first: usize,
        started: Instant,
        peak: f32,
    },
    #[cfg(any(windows, target_os = "macos"))]
    Device {
        player: rodio::Player,
        _device: rodio::MixerDeviceSink,
    },
}
pub struct Sink {
    output: Output,
    clock: Arc<AtomicUsize>,
    end: usize,
}
impl Sink {
    pub fn position(&mut self, now: Instant) -> (f64, bool) {
        let done = match &mut self.output {
            Output::Silent {
                source,
                first,
                started,
                peak,
            } => {
                let elapsed = now.saturating_duration_since(*started).as_secs_f64();
                let next = first
                    .saturating_add((elapsed * RATE as f64) as usize)
                    .min(self.end);
                let samples = (next * 2).saturating_sub(source.next);
                for v in source.take(samples) {
                    *peak = peak.max(v.abs());
                }
                next >= self.end
            }
            #[cfg(any(windows, target_os = "macos"))]
            Output::Device { player, .. } => player.empty(),
        };
        let frame = self.clock.load(Ordering::Relaxed);
        (frame as f64 / RATE as f64, done)
    }

    pub fn silent_peak(&self) -> Option<f32> {
        match &self.output {
            Output::Silent { peak, .. } => Some(*peak),
            #[cfg(any(windows, target_os = "macos"))]
            Output::Device { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::{WavSpec, WavWriter};
    fn wav(rate: u32, channels: u16, data: &[i16]) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let mut writer = WavWriter::new(
            &mut bytes,
            WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )
        .unwrap();
        for v in data {
            writer.write_sample(*v).unwrap();
        }
        writer.finalize().unwrap();
        bytes.into_inner()
    }

    #[test]
    fn offset_overlap_stereo_crop_and_clock_use_one_sample_grid() {
        let mut builder = Builder::new(0.01).unwrap();
        builder
            .add(0.001, &wav(24_000, 1, &[16_384, 8_192]))
            .unwrap();
        builder
            .add(0.001, &wav(48_000, 2, &[24_576, -24_576, 0, 16_384]))
            .unwrap();
        builder.add(0.00999, &wav(44_100, 1, &[1, 1])).unwrap_err();
        builder
            .add(479. / 48_000., &wav(44_100, 1, &[1, 1]))
            .unwrap();
        let mix = builder.finish().unwrap();
        assert_eq!(mix.rates, [24_000, 44_100, 48_000]);
        assert_eq!(
            (mix.count, mix.cropped, mix.over, mix.peak),
            (3, 1, 1, 1.25)
        );
        assert_eq!(
            &mix.samples[94..102],
            &[0., 0., 1.25, -0.25, 0.375, 0.875, 0.25, 0.25,]
        );
        let start = Instant::now();
        let mut sink = mix.play(0.001, true, start).unwrap();
        assert_eq!(sink.position(start), (0.001, false));
        assert_eq!(
            sink.position(start + Duration::from_millis(1)),
            (0.002, false)
        );
        assert_eq!(sink.silent_peak(), Some(0.5));
        assert_eq!(sink.position(start + Duration::from_secs(2)), (0.01, true));
        assert!(mix.play(0.01, true, start).is_err());
    }

    #[test]
    fn mixer_refuses_invalid_sources_and_never_silently_downmixes_multichannel() {
        for seconds in [0., -1., 121., f64::INFINITY, f64::NAN] {
            assert!(Builder::new(seconds).is_err());
        }
        let mut b = Builder::new(1.).unwrap();
        assert!(b.add(0., b"not wave audio").is_err());
        assert!(b.add(0., &wav(48_000, 4, &[1, 2, 3, 4])).is_err());
        let mut clip = wav(44_100, 1, &[1, 2, 3, 4]);
        assert!(b.add(f64::NAN, &clip).is_err());
        clip.pop();
        assert!(b.add(0., &clip).is_err());
        assert!(b.finish().is_err());
    }
}
