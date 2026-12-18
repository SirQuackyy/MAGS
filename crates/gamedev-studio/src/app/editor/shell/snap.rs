//! Increment snapping only affects Scene handles. Hold Ctrl/Cmd still works
//! for a single drag. A pin never edits Unity's grid or the project settings.
use super::*;
use studio_core::engine::Studio;

type Steps = [Option<[f64; 3]>; 3];

fn steps(state: &Value) -> Steps {
    fn positive(v: &Value) -> Option<f64> {
        let n = v.as_f64()?;
        (n.is_finite() && (n as f32).is_finite() && n as f32 > 0.).then_some(n)
    }
    let movement = state["moveSnap"].as_array().and_then(|v| {
        (v.len() == 3).then_some(())?;
        Some([positive(&v[0])?, positive(&v[1])?, positive(&v[2])?])
    });
    [
        movement,
        positive(&state["rotationSnap"]).map(|v| [v; 3]),
        positive(&state["scaleSnap"]).map(|v| [v; 3]),
    ]
}

// Keep UI values readable without rounding a small, valid increment to zero.
fn display(v: f64) -> String {
    (v as f32).to_string()
}

pub(super) fn hint(e: &Editor, detailed: bool) -> String {
    let Some(values) = steps(&e.state)
        .get(e.tool.wrapping_sub(1))
        .copied()
        .flatten()
    else {
        return String::new();
    };
    match e.tool {
        1 if values != [values[0]; 3] => {
            if !detailed {
                return "XYZ".to_string();
            }
            let [x, y, z] = values.map(display);
            format!("X {x}  Y {y}  Z {z} m")
        }
        1 => format!("{} m", display(values[0])),
        2 => format!("{}°", display(values[0])),
        _ => format!("{}×", display(values[0])),
    }
}

// Do not keep a replaced Studio or a retired editor channel alive. A fresh
// viewport may reuse scene paths, stream indices and all selection IDs.
#[derive(Clone)]
pub(in crate::app::editor) struct Pin {
    owner: Option<std::sync::Weak<Studio>>,
    channel: async_channel::WeakSender<(Operation, Instant)>,
    root: PathBuf,
    epoch: String,
    scene: String,
    stream: u64,
    steps: Steps,
}

impl Pin {
    fn read(e: &Editor, studio: Option<&Arc<Studio>>) -> Option<Self> {
        let link = e.link.as_ref()?;
        let pin = Self {
            owner: studio.map(Arc::downgrade),
            channel: link.send.downgrade(),
            root: link.root.clone(),
            epoch: e.state["epoch"].as_str()?.to_owned(),
            scene: e.state["activeScene"].as_str()?.to_owned(),
            stream: e.picture.as_ref()?.stream,
            steps: steps(&e.state),
        };
        pin.current(e, studio).then_some(pin)
    }

    fn attached(&self, e: &Editor) -> bool {
        e.connected
            && e.modern
            && !e.legacy
            && e.state["playing"] == false
            && (!(1..=3).contains(&e.tool) || self.steps[e.tool - 1].is_some())
            && !self.epoch.is_empty()
            && e.state["epoch"] == self.epoch
            && e.state["activeScene"] == self.scene
            && self.steps == steps(&e.state)
            && e.state["handleModes"]["version"] == 1
            && e.picture
                .as_ref()
                .is_some_and(|p| p.stream == self.stream && p.camera_ack.is_some())
            && e.link.as_ref().is_some_and(|link| {
                self.root == link.root
                    && !link.send.is_closed()
                    && self
                        .channel
                        .upgrade()
                        .is_some_and(|tx| tx.same_channel(&link.send))
            })
    }

    fn current(&self, e: &Editor, studio: Option<&Arc<Studio>>) -> bool {
        self.attached(e)
            && scene_dispatch::same_project(
                &self.root,
                e.lab.as_deref(),
                self.owner.as_ref(),
                studio.map(|s| (s.paths.root.as_path(), s)),
            )
    }

    fn available(&self, e: &Editor) -> bool {
        !e.busy
            && e.camera_drag.is_none()
            && e.navigable(self.stream)
            && self
                .steps
                .get(e.tool.wrapping_sub(1))
                .is_some_and(Option::is_some)
            && e.picture.as_ref().and_then(|p| e.gizmo(p)).is_some()
    }
}

impl Editor {
    pub(in crate::app::editor) fn snap_steps(&self, tool: usize) -> Option<[f64; 3]> {
        let pin = self.dock.snap.as_ref()?;
        pin.attached(self).then_some(())?;
        pin.steps.get(tool.checked_sub(1)?).copied().flatten()
    }

    pub(super) fn refresh_snap(&mut self, studio: Option<&Arc<Studio>>) {
        if self
            .dock
            .snap
            .as_ref()
            .is_some_and(|p| !p.current(self, studio))
        {
            self.dock.snap = None;
        }
    }
}

pub(super) fn control(
    e: &Editor,
    studio: Option<&Arc<Studio>>,
    cx: &mut Context<StudioApp>,
) -> gpui::AnyElement {
    let tool = e.tool;
    let active = e.dock.snap.is_some();
    let ticket = Pin::read(e, studio).filter(|p| p.available(e));
    let detail = hint(e, true);
    let tip = if detail.is_empty() {
        "Check this tool’s snap increments in Unity.".to_string()
    } else if ticket.is_none() {
        format!("{detail} · Select an editable object with a visible Scene handle. Finish any drag first.")
    } else {
        format!("Snap Scene handles by {detail}. Hold Ctrl or Cmd for a single drag. Set increments in Unity.")
    };
    let button = div()
        .id("scene-increment-snap")
        .h(px(24.))
        .px_2()
        .flex_none()
        .flex()
        .items_center()
        .rounded_sm()
        .when(active, |d| d.bg(rgb(COBALT)))
        .child(if active { "Snap on" } else { "Snap" })
        .tooltip(crate::app::perf::tip(tip));
    let Some(ticket) = ticket else {
        return button
            .when(!active, |d| d.text_color(rgb(MUTED)))
            .into_any_element();
    };
    #[cfg(debug_assertions)]
    let button = if e.lab.is_some() && std::env::var("MAGS_SNAP_INCREMENT").as_deref() == Ok("1") {
        let targets = e.lab_targets.clone();
        let name = if active { "snap-on" } else { "snap-off" };
        button.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    let mut measurements = targets.borrow_mut();
                    measurements.remove(if active { "snap-off" } else { "snap-on" });
                    measurements.insert(name, bounds);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    } else {
        button
    };
    button
        .cursor_pointer()
        .hover(|d| d.bg(rgb(0x404858)))
        .on_click(cx.listener(move |app, _, w, cx| {
            if !w.is_window_active()
                || app.editor.windows.main != Some(w.window_handle())
                || !app.editor_visible()
                || !app.editor_unobstructed()
                || app.editor.tool != tool
                || app.editor.dock.snap.is_some() != active
                || !ticket.current(&app.editor, app.backend.studio().as_ref())
                || !ticket.available(&app.editor)
            {
                return;
            }
            w.focus(&app.pane_focus(w), cx);
            let e = &mut app.editor;
            e.dock.select_scene();
            e.panel = Panel::Scene;
            e.dock.snap = (!active).then(|| ticket.clone());
            cx.notify();
        }))
        .into_any_element()
}

fn quantize(origin: f64, value: f64, step: f64) -> f64 {
    origin + ((value - origin) / step).round() * step
}

pub(super) fn update_drag(d: &mut Drag, value: f64, state: &Value, momentary: bool) -> bool {
    let previous = d.value;
    d.value = value;
    apply(d, state, momentary);
    // GPUI replays the last drag event on macOS for autoscroll. An unchanged
    // transform must not renew Unity's edit lease while the pointer is still.
    d.value != previous
}

fn apply(d: &mut Drag, state: &Value, momentary: bool) {
    // A pinned handle carries its original settings through begin, preview
    // and mouse-up. A late poll or modifier cannot quantize it a second time.
    if let Some(step) = d.handle.and_then(|grip| grip.increment) {
        d.value = quantize(d.initial, d.value, step);
    } else if momentary {
        let increment = match d.field {
            "rotation" => &state["rotationSnap"],
            "scale" => &state["scaleSnap"],
            _ => &state["moveSnap"][d.axis],
        };
        let step = increment
            .as_f64()
            .filter(|s| s.is_finite() && *s > 0.)
            .unwrap_or(if d.field == "rotation" { 15. } else { 0.5 });
        // Preserve the old Inspector and legacy bridge's absolute grid.
        let origin = if d.handle.is_some() && state.get("handleModes").is_some() {
            d.initial
        } else {
            0.
        };
        d.value = quantize(origin, d.value, step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> (Editor, async_channel::Receiver<(Operation, Instant)>) {
        let root = PathBuf::from("disposable");
        let (send, ops) = async_channel::bounded(2);
        let e = Editor {
            connected: true,
            modern: true,
            tool: 1,
            lab: Some(root.clone()),
            link: Some(Connection {
                root,
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            state: json!({
                "epoch":"first", "playing":false, "activeScene":"Assets/Pier.unity", "revision":7,
                "handleModes":{"version":1,"projection":42,"revision":7,"target":"bell",
                    "center":false,"global":false,"blocked":"","rotationIssue":"","centerIssue":""},
                "selection":{"id":"bell","position":[0.125,0.125,0.125]},
                "moveSnap":[0.25,0.5,1.0], "rotationSnap":15.0, "scaleSnap":0.1
            }),
            picture: Some(Picture {
                size: PreviewSize::Compact,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(
                    image::RgbaImage::new(1, 1),
                )])),
                input: false,
                camera_ack: Some(1),
                transform_preview: true,
                axes: Some(studio_core::editor_session::SelectionAxes {
                    revision: 42,
                    pivot: [0.5, 0.5],
                    position: [[0.2, 0., 0.], [0., 0.2, 0.], [0., 0., 0.]],
                    local: [[0.2, 0.], [0., 0.2], [0., 0.]],
                    outline: None,
                }),
                stream: 3,
                seq: 9,
                capture: now(),
                drops: 0,
            }),
            ..Default::default()
        };
        (e, ops)
    }

    #[test]
    fn actual_unity_steps_and_no_fabricated_pin_for_old_or_incomplete_state() {
        let (mut e, _ops) = scene();
        assert_eq!(hint(&e, true), "X 0.25  Y 0.5  Z 1 m");
        assert_eq!(hint(&e, false), "XYZ");
        e.dock.snap = Pin::read(&e, None);
        assert_eq!(e.snap_steps(1), Some([0.25, 0.5, 1.]));
        e.tool = 2;
        assert_eq!(e.snap_steps(2), Some([15.; 3]));
        assert_eq!(hint(&e, true), "15°");
        e.tool = 3;
        assert_eq!(hint(&e, true), "0.1×");
        assert_eq!(e.snap_steps(3), Some([0.1; 3]));
        e.tool = 1;
        for value in [
            json!(null),
            json!([1, 2]),
            json!([1, 0, 1]),
            json!([-1, 1, 1]),
            json!([1, 1, "1"]),
        ] {
            e.state["moveSnap"] = value;
            assert!(Pin::read(&e, None).is_none());
            assert!(hint(&e, true).is_empty());
        }
        e.state["moveSnap"] = json!([1, 1, 1]);
        e.state["handleModes"] = Value::Null;
        assert!(Pin::read(&e, None).is_none());
    }

    #[test]
    fn replacing_owner_stream_scene_epoch_or_grid_expires_the_pin() {
        for stale in 0..8 {
            let (mut e, ops) = scene();
            e.dock.snap = Pin::read(&e, None);
            assert!(e.dock.snap.is_some());
            let (mut replacement, _open) = scene();
            match stale {
                0 => e.link = replacement.link.take(),
                1 => e.picture.as_mut().unwrap().stream += 1,
                2 => e.state["epoch"] = json!("next"),
                3 => e.state["activeScene"] = json!("Assets/Other.unity"),
                4 => e.state["moveSnap"][1] = json!(1.0),
                5 => e.connected = false,
                6 => e.state["playing"] = json!(true),
                _ => e.lab = Some(PathBuf::from("different")),
            }
            e.refresh_snap(None);
            assert!(e.dock.snap.is_none() && ops.is_empty(), "case {stale}");
        }
    }

    #[test]
    fn only_idle_current_scene_handles_can_arm_the_button() {
        let (mut e, _open) = scene();
        let ticket = Pin::read(&e, None).unwrap();
        assert!(ticket.available(&e));
        e.busy = true;
        assert!(!ticket.available(&e));
        e.busy = false;
        e.capture = true;
        assert!(!ticket.available(&e));
        e.capture = false;
        e.picture.as_mut().unwrap().capture = now().saturating_sub(501);
        assert!(!ticket.available(&e));
        e.picture.as_mut().unwrap().capture = now();
        e.state["handleModes"]["projection"] = json!(43);
        assert!(!ticket.available(&e));
    }

    #[test]
    fn painted_grip_cannot_change_grid_and_one_drag_sends_one_commit_or_cancel() {
        for (raw, command, expected) in [(0.285, "commit", 0.375), (0.2, "cancel", 0.125)] {
            let (mut e, ops) = scene();
            let mut grip = gizmo::Grip::guard_fixture();
            e.dock.snap = Pin::read(&e, None);
            assert!(!e.start_handle(grip, 42, 3)); // Painted before pinning.
            grip.increment = Some(0.25);
            assert!(e.start_handle(grip, 42, 3));
            let (begin, time) = ops.try_recv().unwrap();
            let Operation::Objects(args) = &begin else {
                panic!("missing begin");
            };
            assert_eq!(args["action"], "begin");
            assert_eq!(args["projection"], 42);
            let mut reply = e.state.clone();
            reply["gesture"] = json!("reviewed-token");
            reply["moveSnap"][0] = json!(1.0);
            e.received(Reply::Result(begin, Ok(reply), time));
            for momentary in [true, false] {
                let d = e.drag.as_mut().unwrap();
                d.value = raw;
                apply(d, &e.state, momentary);
                assert_eq!(d.value, expected);
            }
            e.finish(true);
            e.finish(true);
            let (Operation::Objects(done), _) = ops.try_recv().unwrap() else {
                panic!("missing finish");
            };
            assert_eq!(done["action"], command);
            assert_eq!(done["gesture"], "reviewed-token");
            assert_eq!(done["value"], expected);
            assert_eq!(done["id"], "bell");
            assert!(ops.is_empty() && e.drag.is_none());
        }
    }

    #[test]
    fn replayed_drag_and_unchanged_snap_do_not_send_a_proposal() {
        let (mut e, _open) = scene();
        assert!(e.start_handle(gizmo::Grip::guard_fixture(), 42, 3));
        let d = e.drag.as_mut().unwrap();
        let initial = d.initial;
        assert!(update_drag(d, initial + 0.25, &e.state, true));
        assert!(!update_drag(d, initial + 0.25, &e.state, true));
        assert!(!update_drag(d, initial + 0.26, &e.state, true));
        assert!(update_drag(d, initial + 0.26, &e.state, false));
        assert!(update_drag(d, initial, &e.state, false));
        assert!(!update_drag(d, initial, &e.state, false));
    }

    #[test]
    fn manual_snap_keeps_inspector_absolute_and_handles_relative_to_pressed_origin() {
        let (mut e, _open) = scene();
        let grip = gizmo::Grip::guard_fixture();
        assert!(e.start_handle(grip, 42, 3));
        let d = e.drag.as_mut().unwrap();
        d.axis = 1;
        d.value = -0.24;
        apply(d, &e.state, false);
        assert_eq!(d.value, -0.24);
        apply(d, &e.state, true);
        assert_eq!(d.value, -0.375);
        d.handle = None;
        d.value = -0.24;
        apply(d, &e.state, true);
        assert_eq!(d.value, 0.);
    }
}
