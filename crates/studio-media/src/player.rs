//! Click-to-play audio preview for the Tier-2 review queue.
//!
//! Windows and macOS builds use `rodio` (WASAPI / CoreAudio via cpal). Other platforms
//! compile the same API but [`AudioPlayer::new`] returns an error, so the rest of the
//! studio does not need `cfg` gates.

pub mod audition;
pub mod timeline;

use std::path::Path;

use anyhow::Result;

/// Honor the selected endpoint. Some Bluetooth routes reject Rodio's fixed
/// buffer size even at their own sample rate. Let the driver choose the buffer
/// and try other supported formats on this same device before reporting failure.
#[cfg(any(windows, target_os = "macos"))]
fn output_sink() -> Result<rodio::MixerDeviceSink> {
    rodio::DeviceSinkBuilder::from_default_device()
        .and_then(open_output)
        .map_err(|e| anyhow::anyhow!("open default audio device: {e}"))
}

#[cfg(any(windows, target_os = "macos"))]
fn open_output(
    builder: rodio::DeviceSinkBuilder,
) -> std::result::Result<rodio::MixerDeviceSink, rodio::DeviceSinkError> {
    builder
        .with_buffer_size(rodio::cpal::BufferSize::Default)
        .open_sink_or_fallback()
}

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use std::fs::File;
    use std::io::BufReader;
    use std::path::Path;
    use std::time::Duration;

    use anyhow::{anyhow, Context, Result};
    use rodio::{Decoder, MixerDeviceSink, Player};

    pub struct AudioPlayer {
        // Dropping the device sink stops all audio, so it lives as long as the player.
        sink: MixerDeviceSink,
        player: Option<Player>,
    }

    impl AudioPlayer {
        pub fn new() -> Result<Self> {
            let sink = super::output_sink()?;
            Ok(Self { sink, player: None })
        }

        pub fn play(&mut self, path: &Path, looped: bool) -> Result<()> {
            self.stop();
            let player = Player::connect_new(self.sink.mixer());
            let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
            if looped {
                let src = Decoder::new_looped(BufReader::new(file))
                    .map_err(|e| anyhow!("decode {}: {e}", path.display()))?;
                player.append(src);
            } else {
                let src = Decoder::try_from(file).map_err(|e| anyhow!("decode {}: {e}", path.display()))?;
                player.append(src);
            }
            self.player = Some(player);
            Ok(())
        }

        /// Stream the exact PCM that was measured, including any live monitor gain.
        pub fn play_preview(&mut self, source: super::audition::Stream) -> Result<()> {
            self.stop();
            let player = Player::connect_new(self.sink.mixer());
            player.append(source);
            self.player = Some(player);
            Ok(())
        }

        pub fn stop(&mut self) {
            if let Some(p) = self.player.take() {
                p.stop();
            }
        }

        pub fn is_playing(&self) -> bool {
            self.player.as_ref().is_some_and(|p| !p.empty() && !p.is_paused())
        }

        pub fn is_paused(&self) -> bool {
            self.player.as_ref().is_some_and(|p| !p.empty() && p.is_paused())
        }

        pub fn set_paused(&self, paused: bool) {
            if let Some(p) = &self.player {
                if paused { p.pause() } else { p.play() }
            }
        }

        pub fn position_s(&self) -> f64 {
            self.player.as_ref().map(|p| p.get_pos()).unwrap_or(Duration::ZERO).as_secs_f64()
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use std::path::Path;

    use anyhow::{bail, Result};

    pub struct AudioPlayer {
        _private: (),
    }

    impl AudioPlayer {
        pub fn new() -> Result<Self> {
            bail!("audio playback is only available on Windows and macOS builds")
        }
        pub fn play(&mut self, _path: &Path, _looped: bool) -> Result<()> {
            bail!("audio playback is only available on Windows and macOS builds")
        }
        pub fn play_preview(&mut self, _source: super::audition::Stream) -> Result<()> {
            bail!("audio playback is only available on Windows and macOS builds")
        }
        pub fn is_paused(&self) -> bool {
            false
        }
        pub fn set_paused(&self, _paused: bool) {}
        pub fn stop(&mut self) {}
        pub fn is_playing(&self) -> bool {
            false
        }
        pub fn position_s(&self) -> f64 {
            0.0
        }
    }
}

/// Multi-stem preview for the Music tab: every stem plays sample-aligned through one mixing
/// source; per-stem gains change live (ramped, no clicks) while the loop plays.
#[cfg(any(windows, target_os = "macos"))]
mod mix_imp {
    use crate::music::{mix_frame, MixBuffers};
    use anyhow::{Context, Result};
    use rodio::{ChannelCount, MixerDeviceSink, Player, Sample, SampleRate, Source};
    use std::num::NonZero;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    struct MixSource {
        buf: Arc<MixBuffers>,
        targets: Arc<Vec<AtomicU32>>,
        tgt: Vec<f32>,
        gains: Vec<f32>,
        frame: usize,
        right: Option<f32>,
        looped: bool,
        pos: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
        channels: ChannelCount,
        rate: SampleRate,
    }

    impl Iterator for MixSource {
        type Item = Sample;
        fn next(&mut self) -> Option<Sample> {
            if let Some(r) = self.right.take() {
                return Some(r as Sample);
            }
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            if self.frame >= self.buf.frames {
                if !self.looped {
                    return None;
                }
                self.frame = 0;
            }
            for (t, a) in self.tgt.iter_mut().zip(self.targets.iter()) {
                *t = f32::from_bits(a.load(Ordering::Relaxed));
            }
            let (l, r) = mix_frame(&self.buf, self.frame, &mut self.gains, &self.tgt);
            self.frame += 1;
            self.pos.store(self.frame as u64, Ordering::Relaxed);
            self.right = Some(r);
            Some(l as Sample)
        }
    }

    impl Source for MixSource {
        fn current_span_len(&self) -> Option<usize> {
            None
        }
        fn channels(&self) -> ChannelCount {
            self.channels
        }
        fn sample_rate(&self) -> SampleRate {
            self.rate
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    pub struct MixPlayer {
        sink: MixerDeviceSink,
        player: Option<Player>,
        targets: Arc<Vec<AtomicU32>>,
        pos: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
        rate: u32,
        frames: usize,
    }

    impl MixPlayer {
        pub fn new() -> Result<Self> {
            let sink = super::output_sink()?;
            Ok(Self { sink, player: None, targets: Arc::new(vec![]), pos: Arc::new(AtomicU64::new(0)), stop: Arc::new(AtomicBool::new(false)), rate: 1, frames: 0 })
        }

        pub fn play(&mut self, mix: MixBuffers, gains: &[f32], looped: bool) -> Result<()> {
            self.stop();
            let n = mix.stems.len();
            let targets: Arc<Vec<AtomicU32>> = Arc::new((0..n).map(|i| AtomicU32::new(gains.get(i).copied().unwrap_or(0.0).to_bits())).collect());
            let stop = Arc::new(AtomicBool::new(false));
            let pos = Arc::new(AtomicU64::new(0));
            self.rate = mix.sample_rate;
            self.frames = mix.frames;
            let src = MixSource {
                rate: NonZero::new(mix.sample_rate).context("sample rate 0")?,
                channels: NonZero::new(2).unwrap(),
                buf: Arc::new(mix),
                targets: targets.clone(),
                tgt: vec![0.0; n],
                gains: (0..n).map(|i| gains.get(i).copied().unwrap_or(0.0)).collect(),
                frame: 0,
                right: None,
                looped,
                pos: pos.clone(),
                stop: stop.clone(),
            };
            let player = Player::connect_new(self.sink.mixer());
            player.append(src);
            self.player = Some(player);
            self.targets = targets;
            self.stop = stop;
            self.pos = pos;
            Ok(())
        }

        pub fn set_gains(&self, gains: &[f32]) {
            for (a, g) in self.targets.iter().zip(gains) {
                a.store(g.max(0.0).to_bits(), Ordering::Relaxed);
            }
        }

        pub fn stop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(p) = self.player.take() {
                p.stop();
            }
        }

        pub fn is_playing(&self) -> bool {
            self.player.as_ref().is_some_and(|p| !p.empty())
        }

        pub fn position_s(&self) -> f64 {
            let f = self.pos.load(Ordering::Relaxed) as f64;
            if self.frames == 0 {
                0.0
            } else {
                (f % self.frames as f64) / self.rate.max(1) as f64
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod mix_imp {
    use crate::music::MixBuffers;
    use anyhow::{bail, Result};

    pub struct MixPlayer {
        _private: (),
    }

    impl MixPlayer {
        pub fn new() -> Result<Self> {
            bail!("audio playback is only available on Windows and macOS builds")
        }
        pub fn play(&mut self, _mix: MixBuffers, _gains: &[f32], _looped: bool) -> Result<()> {
            bail!("audio playback is only available on Windows and macOS builds")
        }
        pub fn set_gains(&self, _gains: &[f32]) {}
        pub fn stop(&mut self) {}
        pub fn is_playing(&self) -> bool {
            false
        }
        pub fn position_s(&self) -> f64 {
            0.0
        }
    }
}

/// Plays a cue's stems together (sample-aligned) with live per-stem gains.
pub struct MixPlayer(mix_imp::MixPlayer);

impl MixPlayer {
    pub fn new() -> Result<Self> {
        mix_imp::MixPlayer::new().map(Self)
    }
    /// Start the mix (replaces what plays); `gains` per stem, 0..1+.
    pub fn play(&mut self, mix: crate::music::MixBuffers, gains: &[f32], looped: bool) -> Result<()> {
        self.0.play(mix, gains, looped)
    }
    /// New target gains (ramped over ~45 ms).
    pub fn set_gains(&self, gains: &[f32]) {
        self.0.set_gains(gains)
    }
    pub fn stop(&mut self) {
        self.0.stop()
    }
    pub fn is_playing(&self) -> bool {
        self.0.is_playing()
    }
    /// Position inside the loop, seconds.
    pub fn position_s(&self) -> f64 {
        self.0.position_s()
    }
}

/// Single-voice preview player (one clip at a time; `play` replaces the current clip).
pub struct AudioPlayer(imp::AudioPlayer);

impl AudioPlayer {
    /// Open the default output device.
    pub fn new() -> Result<Self> {
        imp::AudioPlayer::new().map(Self)
    }
    /// Start playing `path`, optionally looping forever (loop tester).
    pub fn play(&mut self, path: &Path, looped: bool) -> Result<()> {
        self.0.play(path, looped)
    }
    pub fn play_preview(&mut self, source: audition::Stream) -> Result<()> {
        self.0.play_preview(source)
    }
    pub fn stop(&mut self) {
        self.0.stop()
    }
    pub fn is_playing(&self) -> bool {
        self.0.is_playing()
    }
    pub fn is_paused(&self) -> bool {
        self.0.is_paused()
    }
    /// Pause or resume the existing decoder without reopening the file.
    pub fn set_paused(&self, paused: bool) {
        self.0.set_paused(paused);
    }
    /// Playback position of the current clip in seconds.
    pub fn position_s(&self) -> f64 {
        self.0.position_s()
    }
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
mod tests {
    #[test]
    fn unsupported_platforms_report_unavailable() {
        let e = super::AudioPlayer::new().err().unwrap().to_string();
        assert!(e.contains("only available on"), "{e}");
        let e = super::MixPlayer::new().err().unwrap().to_string();
        assert!(e.contains("only available on"), "{e}");
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod device_tests {
    use super::MixPlayer;
    use crate::music::MixBuffers;
    use std::time::{Duration, Instant};

    // Zero samples verify output clocking without sending a tone to the user.
    #[test]
    #[ignore = "requires an available OS audio endpoint"]
    fn silent_mix_advances_changes_gain_stops_and_reopens() {
        let mix = MixBuffers {
            sample_rate: 48_000,
            frames: 144_000,
            stems: vec![vec![0.; 288_000], vec![0.; 288_000]],
        };
        for _ in 0..2 {
            let mut player = MixPlayer::new().expect("default output");
            player.play(mix.clone(), &[1., 0.], false).unwrap();
            let start = Instant::now();
            let wait_for = |minimum| {
                while player.position_s() < minimum && start.elapsed() < Duration::from_secs(4) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(player.is_playing() && player.position_s() >= minimum);
            };
            wait_for(0.05);
            let first = player.position_s();
            player.set_gains(&[0., 1.]);
            wait_for(first + 0.1);
            println!("silent mix clock {first:.3} → {:.3} s", player.position_s());
            player.stop();
            assert!(!player.is_playing());
        }
    }
}
