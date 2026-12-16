//! A single expiring camera delta per authenticated stream. The client never
//! predicts geometry or edits the scene. The next frame comes from Unity.
use super::*;
use gpui::{Div, MouseDownEvent, MouseMoveEvent, ScrollEvent};
use std::sync::Mutex;
use studio_core::editor_session::{CameraDelta, CameraGesture};

#[derive(Default)]
pub(super) struct MotionQueue(Mutex<Option<(u64, CameraDelta)>>);
impl MotionQueue {
    fn push(&self, stream: u64, mut next: CameraDelta) {
        if !next.x.is_finite() || !next.y.is_finite() {
            return;
        }
        let Ok(mut slot) = self.0.lock() else { return };
        if let Some((owner, prev)) = *slot {
            if owner == stream
                && prev.gesture == next.gesture
                && next.sent_ms.saturating_sub(prev.sent_ms) < 200
            {
                next.x += prev.x;
                next.y += prev.y;
            }
        }
        next.x = next.x.clamp(-1., 1.);
        next.y = next.y.clamp(-1., 1.);
        *slot = Some((stream, next));
    }
    pub(super) fn take(&self, stream: u64, at: u64) -> Option<CameraDelta> {
        let (owner, delta) = self.0.lock().ok()?.take()?;
        (owner == stream && at.checked_sub(delta.sent_ms)? <= 200).then_some(delta)
    }
    fn clear(&self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}

pub(super) struct Drag {
    button: MouseButton,
    gesture: CameraGesture,
    stream: u64,
    last: (f32, f32),
    keys: u8,
    speed: u8,
    boost: bool,
}
impl Drag {
    pub(super) fn blocks_tool_switch(&self, command: Command) -> bool {
        self.gesture == CameraGesture::Look && matches!(command, Command::Tool(_))
    }
}

impl Editor {
    pub(super) fn fly_key(&mut self, key: &str, pressed: bool, boost: bool) -> bool {
        let Some(d) = self
            .camera_drag
            .as_mut()
            .filter(|d| d.gesture == CameraGesture::Look)
        else {
            return false;
        };
        let bit = match key {
            "w" => 1,
            "a" => 2,
            "s" => 4,
            "d" => 8,
            "q" => 16,
            "e" => 32,
            _ => return false,
        };
        d.boost = boost;
        if pressed {
            d.keys |= bit;
        } else {
            d.keys &= !bit;
        }
        if self.lab.is_some() {
            println!("MAGS_FLY {key} {pressed} {} {boost}", d.keys);
        }
        true
    }
    pub(super) fn fly_tick(&mut self) {
        if let Some(d) = self
            .camera_drag
            .as_ref()
            .filter(|d| d.gesture == CameraGesture::Look && d.keys != 0)
        {
            self.move_camera(d.stream, CameraGesture::Look, 0., 0.);
        }
    }
    pub(super) fn cancel_camera(&mut self) {
        self.camera_drag = None;
        self.activity.motion.clear();
    }
    pub(super) fn navigable(&self, stream: u64) -> bool {
        self.connected
            && !self.capture
            && self.still.is_none()
            && self.drag.is_none()
            && self.state["playing"] == false
            && self.picture.as_ref().is_some_and(|p| {
                p.stream == stream
                    && p.camera_ack.is_some()
                    && now().saturating_sub(p.capture) < 500
            })
    }
    fn move_camera(&mut self, stream: u64, gesture: CameraGesture, x: f32, y: f32) {
        if !self.navigable(stream) {
            self.cancel_camera();
            return;
        }
        let sent_ms = now();
        self.last_scene_motion = Some((stream, sent_ms));
        self.align_paint.set(None);
        // A navigation override invalidates the last lock acknowledgement.
        // Wait for normal Unity status before showing it again, including
        // when a packet is dropped or another motion supersedes this one.
        if matches!(gesture, CameraGesture::Pan | CameraGesture::Look | CameraGesture::Reset)
            && self.state.get("cameraFollow").is_some()
        {
            if self.state["cameraFollow"]["ack"].is_u64()
                || self.follow_motion.is_some_and(|(s, _)| s == stream)
            {
                self.follow_motion = Some((stream, sent_ms));
            }
            self.state["cameraFollow"] = Value::Null;
        }
        #[cfg(target_os = "macos")]
        self.motion_lease.sample();
        self.activity.motion.push(
            stream,
            CameraDelta {
                gesture,
                x,
                y,
                sent_ms,
                fly: self
                    .camera_drag
                    .as_ref()
                    .map_or(0, |d| d.keys | if d.boost { 64 } else { 0 }),
                speed: self.camera_drag.as_ref().map_or(100, |d| d.speed),
            },
        );
        if self.lab.is_some() {
            println!("MAGS_MOTION {gesture:?} {stream} {sent_ms}");
        }
    }
    pub(super) fn reset_camera(&mut self) {
        self.cancel_camera();
        if let Some(p) = &self.picture {
            self.move_camera(p.stream, CameraGesture::Reset, 0., 0.);
        }
    }
    pub(super) fn start_camera(
        &mut self,
        stream: u64,
        ev: &MouseDownEvent,
        at: (f32, f32),
    ) -> bool {
        let gesture = match ev.button {
            MouseButton::Left
                if ev.modifiers.alt && (ev.modifiers.control || ev.modifiers.platform) =>
            {
                CameraGesture::Pan
            }
            MouseButton::Left if ev.modifiers.alt => CameraGesture::Orbit,
            MouseButton::Left if self.tool == 0 => CameraGesture::Pan,
            MouseButton::Middle => CameraGesture::Pan,
            MouseButton::Right if ev.modifiers.alt => CameraGesture::Zoom,
            MouseButton::Right => CameraGesture::Look,
            _ => return false,
        };
        if self.navigable(stream) {
            self.camera_drag = Some(Drag {
                button: ev.button,
                gesture,
                stream,
                last: at,
                keys: 0,
                speed: 100,
                boost: ev.modifiers.shift,
            });
            self.message =
                "Alt-drag orbits   ·   Middle drag pans   ·   Hold right and WASD to fly".into();
        } else {
            self.message = "Camera navigation needs a fresh, compatible Unity preview".into();
        }
        true
    }
}

pub(super) fn surface(mut view: Div, stream: u64, cx: &mut Context<StudioApp>) -> Div {
    for button in [MouseButton::Middle, MouseButton::Right] {
        view = view.on_mouse_down(
            button,
            cx.listener(move |s, ev: &MouseDownEvent, w, cx| {
                if !w.is_window_active() || s.palette_open || !s.editor.navigable(stream) {
                    return;
                }
                let Some(at) = s
                    .editor
                    .camera_bounds
                    .get()
                    .and_then(|b| shell::pick_point(b, ev.position))
                else {
                    return;
                };
                w.focus(&s.pane_focus(w), cx);
                s.editor.release();
                s.editor.panel = Panel::Scene;
                s.editor.dock.select_scene();
                s.editor.start_camera(stream, ev, at);
                cx.stop_propagation();
                cx.notify();
            }),
        );
    }
    for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
        view = view
            .on_mouse_up(
                button,
                cx.listener(|s, _, _, _| s.editor.camera_drag = None),
            )
            .on_mouse_up_out(
                button,
                cx.listener(|s, _, _, _| s.editor.camera_drag = None),
            );
    }
    view.on_modifiers_changed(cx.listener(|s, ev: &gpui::ModifiersChangedEvent, _, _| {
        if let Some(d) = &mut s.editor.camera_drag {
            d.boost = ev.modifiers.shift;
        }
    }))
    .on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, w, cx| {
        let e = &mut s.editor;
        let Some(d) = &mut e.camera_drag else { return };
        if ev.pressed_button != Some(d.button)
            || stream != d.stream
            || !w.is_window_active()
            || s.palette_open
        {
            e.cancel_camera();
            return;
        }
        let Some(pt) = e
            .camera_bounds
            .get()
            .and_then(|b| shell::pick_point(b, ev.position))
        else {
            e.camera_drag = None;
            return;
        };
        let (x, y) = std::mem::replace(&mut d.last, pt);
        let gesture = d.gesture;
        d.boost = ev.modifiers.shift;
        if gesture == CameraGesture::Zoom {
            e.move_camera(stream, gesture, 0., (pt.0 - x) - (pt.1 - y));
        } else {
            e.move_camera(stream, gesture, pt.0 - x, pt.1 - y);
        }
        cx.stop_propagation();
    }))
    .on_scroll(cx.listener(move |s, ev: &ScrollEvent, w, cx| {
        if !w.is_window_active()
            || s.palette_open
            || s.editor
                .camera_bounds
                .get()
                .and_then(|b| shell::pick_point(b, ev.position))
                .is_none()
        {
            return;
        }
        let dy = f32::from(ev.delta.pixel_delta(px(20.)).y);
        if let Some(d) = s
            .editor
            .camera_drag
            .as_mut()
            .filter(|d| d.gesture == CameraGesture::Look)
        {
            d.speed = (f32::from(d.speed) + dy * 0.4).clamp(10., 240.) as u8;
            s.editor.message = format!("Fly speed   ·   {:.1} m/s", f32::from(d.speed) * 0.04);
            cx.notify();
        } else if dy != 0. {
            s.editor
                .move_camera(stream, CameraGesture::Zoom, 0., dy / 300.);
        }
        cx.stop_propagation();
    }))
}

#[test]
fn fly_mode_blocks_all_tool_commands_but_keeps_escape_and_transport() {
    let mut drag = Drag {
        button: MouseButton::Right,
        gesture: CameraGesture::Look,
        stream: 1,
        last: (0., 0.),
        keys: 1,
        speed: 100,
        boost: false,
    };
    for tool in 0..6 {
        assert!(drag.blocks_tool_switch(Command::Tool(tool)));
    }
    for cmd in [Command::Cancel, Command::Play, Command::Pause, Command::Step] {
        assert!(!drag.blocks_tool_switch(cmd));
    }
    for gesture in [CameraGesture::Orbit, CameraGesture::Pan, CameraGesture::Zoom] {
        drag.gesture = gesture;
        assert!(!drag.blocks_tool_switch(Command::Tool(3)));
    }
}

#[test]
fn navigation_is_coalesced_expiring_and_bound_to_its_original_stream() {
    let q = MotionQueue::default();
    let delta = CameraDelta {
        gesture: CameraGesture::Orbit,
        x: 0.8,
        y: -0.1,
        sent_ms: 1000,
        fly: 0,
        speed: 0,
    };
    q.push(1, delta);
    q.push(1, delta);
    let combined = q.take(1, 1050).unwrap();
    assert_eq!((combined.x, combined.y), (1., -0.2));
    assert!(q.take(1, 1051).is_none());
    q.push(1, delta);
    assert!(q.take(2, 1051).is_none());
    q.push(2, delta);
    assert!(q.take(2, 1201).is_none());
    q.push(2, delta);
    q.clear();
    assert!(q.take(2, 1050).is_none());
    q.push(
        2,
        CameraDelta {
            x: f32::NAN,
            ..delta
        },
    );
    assert!(q.take(2, 1050).is_none());
}
