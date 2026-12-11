//! Click-to-play audio preview for the Tier-2 review queue.
//!
//! Windows and macOS builds use `rodio` (WASAPI / CoreAudio via cpal). Other platforms
//! compile the same API but [`AudioPlayer::new`] returns an error, so the rest of the
//! studio does not need `cfg` gates.

use std::path::Path;

use anyhow::Result;

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use std::fs::File;
    use std::io::BufReader;
    use std::path::Path;
    use std::time::Duration;

    use anyhow::{anyhow, Context, Result};
    use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};

    pub struct AudioPlayer {
        // Dropping the device sink stops all audio, so it lives as long as the player.
        sink: MixerDeviceSink,
        player: Option<Player>,
    }

    impl AudioPlayer {
        pub fn new() -> Result<Self> {
            let sink = DeviceSinkBuilder::open_default_sink()
                .map_err(|e| anyhow!("open default audio device: {e}"))?;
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

        pub fn stop(&mut self) {
            if let Some(p) = self.player.take() {
                p.stop();
            }
        }

        pub fn is_playing(&self) -> bool {
            self.player.as_ref().is_some_and(|p| !p.empty())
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
        pub fn stop(&mut self) {}
        pub fn is_playing(&self) -> bool {
            false
        }
        pub fn position_s(&self) -> f64 {
            0.0
        }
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
    pub fn stop(&mut self) {
        self.0.stop()
    }
    pub fn is_playing(&self) -> bool {
        self.0.is_playing()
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
    }
}
