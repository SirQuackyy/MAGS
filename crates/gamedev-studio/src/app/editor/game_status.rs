//! Only the wire's end-of-frame channel supplies Game pixels. A Scene
//! camera (or still) may be visible alongside it, never in its place.
use super::{Editor, Picture};

pub(super) struct GameStatus<'a> {
    pub(super) title: &'static str,
    pub(super) detail: String,
    pub(super) frame: Option<&'a Picture>,
}

impl Editor {
    pub(super) fn game_status(&self, stamp: u64) -> GameStatus<'_> {
        self.describe_game(stamp, true)
    }

    pub(super) fn game_monitor(&self, stamp: u64) -> GameStatus<'_> {
        self.describe_game(stamp, false)
    }

    fn describe_game(&self, stamp: u64, interactive: bool) -> GameStatus<'_> {
        let empty = |title: &'static str, detail: &str| GameStatus {
            title,
            detail: detail.into(),
            frame: None,
        };
        if !self.connected {
            return if self.retry_at.is_some() {
                empty("Game · reconnecting", "Waiting for Unity")
            } else {
                empty("Game · offline", "Connect Unity to see Game")
            };
        }
        if self.link.as_ref().is_none_or(|l| l.game.is_closed()) {
            return empty("Game · unavailable", "Use the Game view in Unity");
        }
        if self.state["playing"] == false {
            return empty("Game · stopped", "Enter Play to capture Game");
        }
        if self.state["playing"] != true || !self.state["paused"].is_boolean() {
            return empty("Game · waiting", "Checking Play status");
        }

        let paused = self.state["paused"] == true;
        // The two latest-frame slots drain independently. A newer Scene
        // stream retires old Game pixels. Game may also arrive first.
        let frame = self.game.as_ref().filter(|p| {
            self.picture.as_ref().is_none_or(|s| s.stream <= p.stream)
                && self.preview_gate.accepts(p.capture)
                && p.capture > self.game_after_ms
                && p.capture <= stamp
        });
        let Some(frame) = frame else {
            return if paused {
                empty("Game · paused", "No final frame · Resume to capture")
            } else if self.still.is_some() || self.cached.is_some() {
                empty("Game · waiting", "Scene still only · Focus Unity Game")
            } else if self
                .picture
                .as_ref()
                .is_some_and(|p| stamp.checked_sub(p.capture).is_some_and(|age| age < 1000))
            {
                empty("Game · waiting", "Scene camera only · Focus Unity Game")
            } else {
                empty("Game · waiting", "No final frame · Focus Unity Game")
            };
        };
        let age = stamp - frame.capture;
        let (title, detail) = if paused {
            // The bridge skips Game capture while paused, including Step.
            // This is the last known final image, not proof of a stepped HUD.
            (
                "Game · paused",
                format!("Final frame held · #{}", frame.seq),
            )
        } else if age >= 1000 {
            (
                "Game · stalled",
                format!("{:.1} s old · Focus Unity Game", age as f64 / 1000.),
            )
        } else {
            let input = if !interactive {
                if self.game_ready_at(stamp) {
                    "Input in Playtest"
                } else {
                    "Input in Unity"
                }
            } else if !self.game_ready_at(stamp) {
                "Input in Unity"
            } else if self.capture {
                "WASD · Esc releases"
            } else {
                "Click to capture WASD"
            };
            ("Game · final frame", format!("{input} · {age} ms"))
        };
        GameStatus {
            title,
            detail,
            frame: Some(frame),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::editor::{Connection, Mode, Operation, PreviewGate, PreviewSize, Reply};
    use gpui::RenderImage;
    use serde_json::json;
    use std::{sync::Arc, time::Instant};

    fn frame(stream: u64, capture: u64) -> Picture {
        Picture {
            size: PreviewSize::Full,
            image: Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
            input: true,
            camera_ack: None,
            transform_preview: false,
            axes: None,
            stream,
            seq: 595,
            capture,
            drops: 0,
        }
    }

    fn player() -> (Editor, async_channel::Sender<Picture>) {
        let (tx, game) = async_channel::bounded(1);
        let e = Editor {
            connected: true,
            modern: true,
            mode: Mode::Playtest,
            state: json!({"playing":true, "paused":false}),
            link: Some(Connection {
                root: Default::default(),
                send: async_channel::bounded(1).0,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game,
            }),
            game: Some(frame(1, 1000)),
            ..Default::default()
        };
        (e, tx)
    }

    #[test]
    fn game_preview_reuses_pixels_but_never_requests_input() {
        let (mut e, _source) = player();
        for captured in [false, true] {
            e.capture = captured;
            let live = e.game_status(1030);
            let monitor = e.game_monitor(1030);
            assert!(std::ptr::eq(live.frame.unwrap(), monitor.frame.unwrap()));
            assert_eq!(monitor.detail, "Input in Playtest · 30 ms");
            assert_eq!(e.game_monitor(2000).title, "Game · stalled");
            assert_eq!(e.capture, captured);
        }
        e.state["paused"] = true.into();
        assert!(e.game_monitor(1100).detail.starts_with("Final frame held"));
        e.state["playing"] = false.into();
        assert!(e.game_monitor(1100).frame.is_none());
    }

    #[test]
    fn final_frame_is_independent_of_wasd_and_stalls_at_the_input_deadline() {
        let (mut e, _source) = player();
        let fresh = e.game_status(1999);
        assert_eq!(fresh.title, "Game · final frame");
        assert_eq!(fresh.detail, "Click to capture WASD · 999 ms");
        e.capture = true;
        assert_eq!(e.game_status(1030).detail, "WASD · Esc releases · 30 ms");
        let stale = e.game_status(2000);
        assert_eq!(stale.title, "Game · stalled");
        assert!(stale.detail.contains("Focus Unity Game"));
        assert!(stale.frame.is_some());
        assert!(e.capture, "presentation must not change input state");
        e.capture = false;
        e.game.as_mut().unwrap().input = false;
        let view_only = e.game_status(1010);
        assert_eq!(view_only.title, "Game · final frame");
        assert_eq!(view_only.detail, "Input in Unity · 10 ms");
    }

    #[test]
    fn pause_and_step_hold_the_last_final_until_a_post_resume_capture() {
        let (mut e, _source) = player();
        for action in ["pause", "step"] {
            e.received(Reply::Result(
                Operation::Play(action),
                Ok(json!({"isPaused":true})),
                Instant::now(),
            ));
            let held = e.game_status(2373);
            assert_eq!(held.title, "Game · paused");
            assert_eq!(held.detail, "Final frame held · #595");
            assert_eq!(held.frame.unwrap().seq, 595);
        }
        e.received(Reply::Result(
            Operation::Play("resume"),
            Ok(json!({"isPaused":false})),
            Instant::now(),
        ));
        let at = e.game_after_ms;
        assert!(at > 1000);
        e.game = Some(frame(1, at)); // late or same-millisecond pre-resume packet
        assert!(e.game_status(at + 2).frame.is_none());
        e.game = Some(frame(1, at + 1));
        assert_eq!(e.game_status(at + 2).title, "Game · final frame");
    }

    #[test]
    fn stop_loss_and_stream_replacement_never_reuse_a_held_image() {
        let (mut e, _source) = player();
        e.state["paused"] = json!(true);
        e.picture = Some(frame(2, 1009));
        let waiting = e.game_status(1010);
        assert_eq!(waiting.title, "Game · paused");
        assert!(waiting.frame.is_none() && waiting.detail.contains("No final frame"));
        e.game = Some(frame(3, 1010)); // first packet of a new stream can be Game
        assert!(e.game_status(1010).frame.is_some());
        e.received(Reply::Poll(json!({"playing":false,"paused":false})));
        assert_eq!(e.game_status(1010).title, "Game · stopped");
        assert!(e.game_status(1010).frame.is_none());
        e.received(Reply::Poll(json!({"playing":true,"paused":false})));
        let at = e.game_after_ms;
        assert!(e.game_status(at + 1).frame.is_none());
        e.game = Some(frame(3, at + 1));
        assert!(e.game_status(at + 1).frame.is_some());
        e.received(Reply::Lost("Editor gone".into()));
        let lost = e.game_status(at + 2);
        assert!(lost.frame.is_none());
        assert_eq!(lost.title, "Game · offline");

        let (mut e, _source) = player();
        e.received(Reply::Result(
            Operation::Play("exit"),
            Ok(json!({"isPlaying":false})),
            Instant::now(),
        ));
        let transitioning = e.game_status(1010);
        assert!(transitioning.frame.is_none());
        assert_eq!(transitioning.title, "Game · reconnecting");
    }

    #[test]
    fn scene_pixels_stills_and_closed_channels_never_supply_final_game() {
        let (mut e, source) = player();
        e.game = None;
        e.picture = Some(frame(1, 1000));
        let camera = e.game_status(1001);
        assert!(camera.frame.is_none());
        assert!(camera.detail.starts_with("Scene camera only"));
        assert!(e.game_status(2000).detail.starts_with("No final frame"));
        e.still = Some("fixture.png".into());
        assert!(e.game_status(1001).detail.starts_with("Scene still only"));
        e.game = Some(frame(1, 1010));
        assert!(e.game_status(1009).frame.is_none());
        e.preview_gate = PreviewGate::resumed(1010);
        assert!(e.game_status(1011).frame.is_none());
        e.preview_gate = PreviewGate::default();
        assert_eq!(e.game_status(1011).title, "Game · final frame");
        drop(source);
        let disconnected = e.game_status(1011);
        assert!(disconnected.frame.is_none());
        assert_eq!(disconnected.title, "Game · unavailable");
    }
}
