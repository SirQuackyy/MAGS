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
    // A camera packet can be waiting on the preview socket when a key
    // comes up. Keep its final mouse delta, but retire released movement.
    fn release_axes(&self, stream: u64, axes: u8) {
        let Ok(mut slot) = self.0.lock() else { return };
        let Some((owner, next)) = slot.as_mut() else {
            return;
        };
        if *owner != stream || next.gesture != CameraGesture::Look {
            return;
        }
        next.fly = axes;
        if axes & 63 == 0 && next.x == 0.0 && next.y == 0.0 {
            *slot = None;
        }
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
    fn axes(&self) -> u8 {
        self.keys | if self.boost && self.keys != 0 { 64 } else { 0 }
    }
    pub(super) fn fly_status(&self, compact: bool) -> Option<String> {
        if self.gesture != CameraGesture::Look {
            return None;
        }
        let held: String = "WASDQE"
            .chars()
            .enumerate()
            .filter_map(|(n, c)| (self.keys & (1 << n) != 0).then_some(c))
            .collect();
        let keys = if held.is_empty() { "WASD" } else { &held };
        let speed = f32::from(self.speed) * if self.boost { 0.12 } else { 0.04 };
        let more = if compact {
            ""
        } else {
            "   ·   Q/E height   ·   Shift boost   ·   Scroll speed"
        };
        Some(format!("Fly   ·   {keys}   ·   {speed:.1} m/s{more}"))
    }

    pub(super) fn blocks_tool_switch(&self, command: Command) -> bool {
        self.gesture == CameraGesture::Look && matches!(command, Command::Tool(_))
    }
}

impl Editor {
    // The movement timer runs independently of a window paint. Retire both
    // the held axes and any unsent delta as soon as the input owner blurs.
    #[track_caller]
    pub(super) fn release_movement(&mut self) {
        self.cancel_camera();
        if self.capture {
            self.release();
        }
    }

    pub(super) fn fly_boost(&mut self, shift: bool) -> bool {
        let Some(d) = self
            .camera_drag
            .as_mut()
            .filter(|d| d.gesture == CameraGesture::Look && d.boost != shift)
        else {
            return false;
        };
        d.boost = shift;
        // Keep the queued pointer delta and its original expiry. The next
        // tick will send the new speed even with a completely still mouse.
        self.activity.motion.release_axes(d.stream, d.axes());
        true
    }

    pub(super) fn fly_key(&mut self, key: &str, pressed: bool, boost: bool, repeat: bool) -> bool {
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
        // Flight already ticks while the key is down. A repeat after Escape,
        // blur or another RMB press must not re-arm movement or a tool.
        if pressed && repeat {
            return true;
        }
        let old = d.axes();
        d.boost = boost;
        if pressed {
            d.keys |= bit;
        } else {
            d.keys &= !bit;
        }
        if self.lab.is_some() {
            println!("MAGS_FLY {key} {pressed} {} {boost}", d.keys);
        }
        let axes = d.axes();
        let stream = d.stream;
        if old != axes {
            if pressed {
                // Do not wait for the next 16 ms tick before starting flight.
                self.move_camera(stream, CameraGesture::Look, 0., 0.);
            } else {
                self.activity.motion.release_axes(stream, axes);
            }
        }
        true
    }
    fn end_camera_button(&mut self, button: MouseButton) {
        let Some(d) = self.camera_drag.as_ref().filter(|d| d.button == button) else {
            return;
        };
        if d.gesture == CameraGesture::Look {
            self.activity.motion.release_axes(d.stream, 0);
        }
        self.trace_camera_end("button-up");
        self.camera_drag = None;
    }

    // Only a press inside the painted image can start a look. Once held,
    // continue through the letterbox and across other panes in this window.
    pub(super) fn mouse_look(&mut self, ev: &MouseMoveEvent, active: bool) -> bool {
        let Some(d) = self
            .camera_drag
            .as_mut()
            .filter(|d| d.gesture == CameraGesture::Look)
        else {
            return false;
        };
        if !active {
            self.cancel_camera();
            return false;
        }
        if ev.pressed_button != Some(MouseButton::Right) {
            self.cancel_camera();
            return false;
        }
        let Some(bounds) = self.camera_bounds.get() else {
            self.cancel_camera();
            return false;
        };
        let [left, top, w, h] = shell::image_rect(bounds);
        if !(w > 0. && h > 0.) {
            self.cancel_camera();
            return false;
        }
        let pt = (
            (f32::from(ev.position.x) - left) / w,
            (f32::from(ev.position.y) - top) / h,
        );
        let (x, y) = std::mem::replace(&mut d.last, pt);
        let stream = d.stream;
        d.boost = ev.modifiers.shift;
        // GPUI Y grows down. The camera packet's look Y grows up.
        self.move_camera(stream, CameraGesture::Look, pt.0 - x, y - pt.1);
        true
    }

    pub(super) fn fly_axes(&self) -> Option<u8> {
        self.camera_drag
            .as_ref()
            .filter(|d| d.gesture == CameraGesture::Look)
            .map(Drag::axes)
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
    #[track_caller]
    pub(super) fn cancel_camera(&mut self) {
        self.trace_camera_end("cancel");
        self.camera_drag = None;
        self.activity.motion.clear();
    }

    #[track_caller]
    fn trace_camera_end(&self, event: &str) {
        let Some(drag) = self.camera_drag.as_ref().filter(|_| self.lab.is_some()) else {
            return;
        };
        if std::env::var("MAGS_TRACE_STREAM").as_deref() != Ok("1") {
            return;
        }
        let caller = std::panic::Location::caller();
        let file = caller
            .file()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("unknown");
        let stamp = now();
        let age = self
            .picture
            .as_ref()
            .map(|frame| stamp.saturating_sub(frame.capture));
        println!(
            "MAGS_CAMERA_END {stamp} {event} {:?} {} {file}:{} axes={} frame_age={age:?}",
            drag.gesture,
            drag.stream,
            caller.line(),
            drag.axes(),
        );
    }
    pub(super) fn navigable(&self, stream: u64) -> bool {
        self.connected
            && !self.capture
            && !self.showing_reference()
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
        if matches!(
            gesture,
            CameraGesture::Pan | CameraGesture::Look | CameraGesture::Reset
        ) && self.state.get("cameraFollow").is_some()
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
                fly: self.camera_drag.as_ref().map_or(0, Drag::axes),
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
            if self.camera_drag.is_some() {
                return true;
            }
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
                if !w.is_window_active()
                    || !s.editor_unobstructed()
                    || !s.editor.navigable(stream)
                    || s.editor.windows.main != Some(w.window_handle())
                    || s.editor.camera_drag.is_some()
                {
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
                cx.listener(move |s, _, _, cx| {
                    s.editor.end_camera_button(button);
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                button,
                cx.listener(move |s, _, _, cx| {
                    s.editor.end_camera_button(button);
                    cx.notify();
                }),
            );
    }
    view.on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, w, cx| {
        let active = w.is_window_active()
            && s.editor_unobstructed()
            && s.focus.is_focused(w)
            && s.editor.windows.main == Some(w.window_handle());
        let e = &mut s.editor;
        if e.mouse_look(ev, active) {
            cx.stop_propagation();
            return;
        }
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
            e.cancel_camera();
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
    for cmd in [
        Command::Cancel,
        Command::Play,
        Command::Pause,
        Command::Step,
    ] {
        assert!(!drag.blocks_tool_switch(cmd));
    }
    for gesture in [
        CameraGesture::Orbit,
        CameraGesture::Pan,
        CameraGesture::Zoom,
    ] {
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

#[test]
fn releasing_fly_axes_stops_pending_translation_without_eating_the_last_look() {
    let q = MotionQueue::default();
    let movement = CameraDelta {
        gesture: CameraGesture::Look,
        fly: 9,
        speed: 100,
        x: 0.,
        y: 0.,
        sent_ms: 10,
    };
    q.push(1, movement);
    q.release_axes(1, 0);
    assert!(q.take(1, 11).is_none());
    q.push(
        1,
        CameraDelta {
            x: 0.2,
            y: 0.3,
            ..movement
        },
    );
    q.push(
        1,
        CameraDelta {
            sent_ms: 11,
            ..movement
        },
    );
    q.release_axes(1, 8);
    q.release_axes(2, 0);
    let diagonal = q.take(1, 12).unwrap();
    assert_eq!((diagonal.fly, diagonal.x, diagonal.y), (8, 0.2, 0.3));
    q.push(1, diagonal);
    q.release_axes(1, 0);
    let end = q.take(1, 13).unwrap();
    assert_eq!((end.fly, end.x, end.y), (0, 0.2, 0.3));
}

#[test]
fn fly_chords_display_the_same_axes_and_boost_as_the_camera_packet() {
    let mut held = Drag {
        button: MouseButton::Right,
        gesture: CameraGesture::Look,
        stream: 3,
        last: (0., 0.),
        keys: 9,
        boost: true,
        speed: 100,
    };
    assert_eq!(held.axes(), 73);
    assert_eq!(
        held.fly_status(true).as_deref(),
        Some("Fly   ·   WD   ·   12.0 m/s")
    );
    held.keys = 0;
    assert_eq!(held.axes(), 0);
    held.gesture = CameraGesture::Zoom;
    assert_eq!(held.fly_status(true), None);
}
