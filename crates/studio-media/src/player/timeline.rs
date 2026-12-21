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
const PEAK_BINS: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputDevice {
    name: String,
    #[cfg(any(windows, target_os = "macos"))]
    id: rodio::cpal::DeviceId,
}

impl OutputDevice {
    pub fn name(&self) -> &str {
        &self.name
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn open(&self) -> Result<rodio::MixerDeviceSink> {
        use rodio::cpal::traits::HostTrait;

        let device = rodio::cpal::default_host()
            .device_by_id(&self.id)
            .ok_or_else(|| anyhow::anyhow!("Audio output disconnected · {}", self.name))?;
        rodio::DeviceSinkBuilder::from_device(device)
            .and_then(super::open_output)
            .map_err(|e| anyhow::anyhow!("Open audio output {}: {e}", self.name))
    }
}

pub fn output_devices() -> Result<Vec<OutputDevice>> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        use rodio::cpal::traits::{DeviceTrait, HostTrait};

        let mut outputs = Vec::new();
        for device in rodio::cpal::default_host().output_devices()? {
            let (Ok(id), Ok(description)) = (device.id(), device.description()) else {
                continue;
            };
            if !outputs.iter().any(|output: &OutputDevice| output.id == id) {
                outputs.push(OutputDevice {
                    id,
                    name: description.name().to_owned(),
                });
            }
        }
        outputs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(outputs)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    anyhow::bail!("Audio outputs require macOS or Windows")
}

/// One stereo sample before the preview gain. `frame` is zero-based at RATE.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub frame: usize,
    pub left: f32,
    pub right: f32,
}

impl Peak {
    pub fn magnitude(self) -> f32 {
        self.left.abs().max(self.right.abs())
    }

    pub fn seconds(self) -> f64 {
        self.frame as f64 / RATE as f64
    }
}

pub struct Builder {
    stereo: Vec<f32>,
    work: usize,
    pub rates: std::collections::BTreeSet<u32>,
    ranges: Vec<std::ops::Range<usize>>,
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
            ranges: Vec::new(),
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
        self.ranges.push(first..first + span);
        Ok(())
    }

    pub fn finish(self) -> Result<Mix> {
        ensure!(!self.ranges.is_empty(), "No audio cues");
        let frames = self.stereo.len() / 2;
        let mut bins = vec![None::<Peak>; PEAK_BINS.min(frames)];
        let mut peak = 0f32;
        let mut over = 0;
        let mut first_over = None;
        let mut loudest = None;
        for (frame, pair) in self.stereo.chunks_exact(2).enumerate() {
            let sample = Peak {
                frame,
                left: pair[0],
                right: pair[1],
            };
            let v = sample.magnitude();
            if v == 0. {
                continue;
            }
            if v > 1. {
                over += 1;
                first_over.get_or_insert(sample);
            }
            if v > peak {
                peak = v;
                loudest = Some(sample);
            }
            // Keep the earliest equally loud sample, both globally and within
            // each interval. Silent regions have no peak to snap to.
            let bin = frame * bins.len() / frames;
            if bins[bin].is_none_or(|old| old.magnitude() < v) {
                bins[bin] = Some(sample);
            }
        }
        // A single monitor-only gain preserves exact relative balances.
        let gain = 0.5f32 / peak.max(1.);
        Ok(Mix {
            samples: Arc::new(self.stereo),
            peak,
            over,
            gain,
            count: self.ranges.len(),
            ranges: self.ranges,
            bins: bins.into(),
            first_over,
            loudest,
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
    /// Equal-duration peak envelope, measured before the monitor gain.
    pub bins: Arc<[Option<Peak>]>,
    pub first_over: Option<Peak>,
    pub loudest: Option<Peak>,
    ranges: Vec<std::ops::Range<usize>>,
}
impl Mix {
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }
    /// Cue indices in insertion order, including a silent clip if it spans
    /// this sample. This describes overlap, not attribution of clipping.
    pub fn overlapping(&self, frame: usize) -> impl Iterator<Item = usize> + '_ {
        self.ranges
            .iter()
            .enumerate()
            .filter_map(move |(i, r)| r.contains(&frame).then_some(i))
    }

    pub fn play(&self, position: f64, silent: bool, now: Instant) -> Result<Sink> {
        self.play_on(position, false, silent, None, now)
    }

    /// Audition one prepared cue on the timeline clock. Prepare the buffer
    /// with only this cue so overlapping clips never contribute to the signal.
    pub fn play_solo(&self, position: f64, silent: bool, now: Instant) -> Result<Sink> {
        self.play_on(position, true, silent, None, now)
    }

    pub fn play_on(
        &self,
        position: f64,
        solo: bool,
        silent: bool,
        device: Option<&OutputDevice>,
        now: Instant,
    ) -> Result<Sink> {
        ensure!(position.is_finite() && position >= 0., "Invalid playhead");
        ensure!(
            !silent || device.is_none(),
            "Silent preview cannot use an audio output"
        );
        let frame = (position * RATE as f64).round() as usize;
        let (start, end) = if solo {
            let [cue] = self.ranges.as_slice() else {
                anyhow::bail!("Expected one prepared cue");
            };
            let start = if cue.contains(&frame) {
                frame
            } else {
                cue.start
            };
            (start, cue.end)
        } else {
            (frame, self.frames())
        };
        self.play_frames(start, end, silent, device, now)
    }

    fn play_frames(
        &self,
        frame: usize,
        end: usize,
        silent: bool,
        device: Option<&OutputDevice>,
        now: Instant,
    ) -> Result<Sink> {
        ensure!(frame < end, "End of audio");
        let clock = Arc::new(AtomicUsize::new(frame));
        let source = Stream {
            samples: self.samples.clone(),
            clock: clock.clone(),
            next: frame * 2,
            end: end * 2,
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
                let device = match device {
                    Some(device) => device.open()?,
                    None => super::output_sink()?,
                };
                let player = rodio::Player::connect_new(device.mixer());
                player.append(source);
                Output::Device {
                    player,
                    _device: device,
                }
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                let _ = device;
                anyhow::bail!("Voice playback requires macOS or Windows")
            }
        };
        Ok(Sink { output, clock, end })
    }
}

struct Stream {
    samples: Arc<Vec<f32>>,
    clock: Arc<AtomicUsize>,
    next: usize,
    end: usize,
    gain: f32,
}
impl Iterator for Stream {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.next >= self.end {
            return None;
        }
        let sample = self.samples[self.next];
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
            (self.end - self.next) as f64 / (2 * RATE) as f64,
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
    fn peak_inspection_finds_first_over_and_loudest_with_exact_overlaps() {
        let mut b = Builder::new(8. / RATE as f64).unwrap();
        b.add(0., &wav(48_000, 1, &[0, 8192, 8192, 16384, 16384, 0, 0, 0]))
            .unwrap();
        b.add(
            1. / RATE as f64,
            &wav(48_000, 2, &[0, 24576, 0, 28672, 0, 28672, 0, 28672]),
        )
        .unwrap();
        let m = b.finish().unwrap();
        assert_eq!(m.over, 3);
        assert_eq!(m.bins.len(), 8);
        assert_eq!(m.bins[0], None);
        assert_eq!(m.bins[1].unwrap().magnitude(), 1.);
        assert_eq!(m.first_over.unwrap().frame, 2);
        let p = m.loudest.unwrap();
        assert_eq!((p.frame, p.left, p.right), (3, 0.5, 1.375));
        assert_eq!(m.overlapping(3).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(m.overlapping(5).collect::<Vec<_>>(), [0]);
        assert!(m.overlapping(8).next().is_none());
        let now = Instant::now();
        let mut sink = m.play(p.seconds(), true, now).unwrap();
        assert_eq!(sink.position(now), (p.seconds(), false));

        let mut b = Builder::new(1.).unwrap();
        b.add(0., &wav(48_000, 1, &[0; 512])).unwrap();
        let m = b.finish().unwrap();
        assert_eq!(m.bins.len(), PEAK_BINS);
        assert!(m.bins.iter().all(Option::is_none));
        assert!(m.first_over.is_none() && m.loudest.is_none());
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
