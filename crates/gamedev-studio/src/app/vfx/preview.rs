use anyhow::Result;
use serde_json::Value;
use std::{
    ops::Deref,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use studio_media::frame_capture::{Capture, Request};

pub(super) const SAMPLES: usize = 8;
pub(super) const SIZE: u32 = 256;

pub(super) struct Preview {
    capture: Capture,
    pub(super) prefab: String,
    pub(super) root: PathBuf,
    pub(super) timeline: Option<Timeline>,
    pub(super) framing_size: Option<[f64; 3]>,
    pub(super) source: &'static str,
}

impl Deref for Preview {
    type Target = Capture;

    fn deref(&self) -> &Capture {
        &self.capture
    }
}

impl Preview {
    pub(super) fn compose(
        root: &Path,
        prefab: String,
        times: &[f64],
        reply: Value,
        gif: bool,
    ) -> Result<Self> {
        let framing_size = framing_size(&reply);
        let capture = Capture::compose(
            root,
            root,
            Path::new(".gamedev-studio/vfx"),
            Request {
                prefab: &prefab,
                size: SIZE,
                times,
                bridge_id: None,
                gif,
            },
            reply,
        )?;
        let timeline = Timeline::new(capture.frames.iter().map(|frame| frame.seconds));
        Ok(Self {
            capture,
            timeline,
            framing_size,
            prefab,
            root: root.to_path_buf(),
            source: "Unity VFX preview",
        })
    }
}

// The bridge reports the box it used to frame the camera at the latest sample.
fn framing_size(reply: &Value) -> Option<[f64; 3]> {
    let axes = reply.pointer("/bounds/size")?.as_array()?;
    let [x, y, z] = axes.as_slice() else { return None };
    let size = [x.as_f64()?, y.as_f64()?, z.as_f64()?];
    size.iter().all(|axis| axis.is_finite() && *axis > 0.).then_some(size)
}

/// The final sample is displayed for one more sampling interval before looping.
pub(in crate::app) struct Timeline {
    starts: Vec<f64>,
    end: f64,
}

impl Timeline {
    pub(in crate::app) fn new(times: impl Iterator<Item = f64>) -> Option<Self> {
        let mut starts: Vec<_> = times.collect();
        if starts.len() < 2
            || !starts.iter().all(|time| time.is_finite())
            || !starts.windows(2).all(|pair| pair[1] > pair[0])
        {
            return None;
        }
        let first = starts[0];
        let [.., previous, last] = starts.as_slice() else { return None };
        let end = (last - first) + (last - previous);
        for start in &mut starts {
            *start -= first;
        }
        Some(Self { starts, end })
    }

    pub(in crate::app) fn start(&self, sample: usize) -> f64 {
        self.starts.get(sample.saturating_sub(1)).copied().unwrap_or_default()
    }

    fn at(&self, offset: f64, rate: f64) -> (usize, Duration) {
        let position = offset.rem_euclid(self.end);
        let sample = self.starts.partition_point(|start| *start <= position);
        let next = self.starts.get(sample).copied().unwrap_or(self.end);
        let delay = Duration::from_secs_f64(((next - position) / rate).max(0.016));
        (sample, delay)
    }
}

#[derive(Clone, Copy)]
struct Clock {
    start: Instant,
    position: f64,
}

#[derive(Clone, Copy)]
pub(in crate::app) struct Player {
    rate: f64,
    position: f64,
    clock: Option<Clock>,
}

impl Default for Player {
    fn default() -> Self {
        Self { rate: 1., position: 0., clock: None }
    }
}

impl Player {
    pub(in crate::app) fn playing(&self) -> bool {
        self.clock.is_some()
    }

    pub(in crate::app) fn rate(&self) -> f64 {
        self.rate
    }

    pub(in crate::app) fn seek(&mut self, position: f64) {
        self.clock = None;
        self.position = position;
    }

    pub(in crate::app) fn start(&mut self, now: Instant) {
        self.clock = Some(Clock { start: now, position: self.position });
    }

    pub(in crate::app) fn pause(&mut self, now: Instant) {
        if let Some(clock) = self.clock.take() {
            self.position = clock.position + now.saturating_duration_since(clock.start).as_secs_f64() * self.rate;
        }
    }

    pub(in crate::app) fn set_rate(&mut self, rate: f64, now: Instant) {
        let playing = self.playing();
        self.pause(now);
        self.rate = rate;
        if playing {
            self.start(now);
        }
    }

    pub(in crate::app) fn tick(&self, timeline: &Timeline, now: Instant) -> Option<(usize, Duration)> {
        let clock = self.clock?;
        let elapsed = now.saturating_duration_since(clock.start).as_secs_f64();
        Some(timeline.at(clock.position + elapsed * self.rate, self.rate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_size_is_optional_and_requires_three_positive_dimensions() {
        use serde_json::json;
        assert_eq!(framing_size(&json!({"bounds": {"size": [1.5, 2, 3]}})), Some([1.5, 2., 3.]));
        for reply in [
            json!({}),
            json!({"bounds": {"size": [1, 2]}}),
            json!({"bounds": {"size": [1, 2, 3, 4]}}),
            json!({"bounds": {"size": ["1", 2, 3]}}),
            json!({"bounds": {"size": [0, 2, 3]}}),
            json!({"bounds": {"size": [1, -2, 3]}}),
        ] {
            assert_eq!(framing_size(&reply), None, "{reply}");
        }
    }

    #[test]
    fn sampled_playback_preserves_nonuniform_spacing_and_late_loop() {
        let timeline = Timeline::new([1.5, 1.625, 2.].into_iter()).unwrap();
        let mut player = Player::default();
        let now = Instant::now();
        player.start(now);
        for (ms, expected) in [(0, 1), (124, 1), (125, 2), (500, 3), (874, 3), (875, 1), (1410, 3)] {
            assert_eq!(player.tick(&timeline, now + Duration::from_millis(ms)).unwrap().0, expected);
        }
        assert!(Timeline::new([0., 0.].into_iter()).is_none());
        assert!(Timeline::new([0., 2., 1.].into_iter()).is_none());
    }

    #[test]
    fn changing_speed_and_resuming_keep_the_current_sample_offset() {
        let timeline = Timeline::new([0., 0.25, 0.5].into_iter()).unwrap();
        let mut player = Player::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        player.start(now);
        player.set_rate(0.5, at(125));
        assert_eq!(player.tick(&timeline, at(374)).unwrap().0, 1);
        assert_eq!(player.tick(&timeline, at(375)).unwrap().0, 2);
        player.pause(at(625));
        assert!(player.tick(&timeline, at(2000)).is_none());
        player.start(at(2000));
        player.set_rate(2., at(2000));
        assert_eq!(player.tick(&timeline, at(2062)).unwrap().0, 2);
        assert_eq!(player.tick(&timeline, at(2063)).unwrap().0, 3);
        player.seek(timeline.start(1));
        player.start(at(2100));
        assert_eq!(player.tick(&timeline, at(2100)).unwrap().0, 1);
    }
}
