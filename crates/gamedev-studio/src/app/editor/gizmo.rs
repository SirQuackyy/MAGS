//! Hit testing and drawing use the same projection carried by the painted Unity frame.
//! No independent scene graph, writable Transform cache or synthetic motion.
mod modes;
mod outline;
use super::*;
use gpui::{point, PathBuilder, Point, Window};
use studio_core::editor_session::SelectionAxes;

type XY = [f32; 2];
fn add([x, y]: XY, [u, v]: XY) -> XY {
    [x + u, y + v]
}
fn sub([x, y]: XY, [u, v]: XY) -> XY {
    [x - u, y - v]
}
fn mul([x, y]: XY, k: f32) -> XY {
    [x * k, y * k]
}
fn dot([x, y]: XY, [u, v]: XY) -> f32 {
    x * u + y * v
}
fn len([x, y]: XY) -> f32 {
    x.hypot(y)
}
fn pt([x, y]: XY) -> Point<Pixels> {
    point(px(x), px(y))
}
const COLORS: [u32; 3] = [0xff6961, 0x74e484, 0x55adff];
const SEGMENTS: usize = 48;

#[derive(Clone, Copy, Debug)]
pub(super) struct Grip {
    pub field: &'static str,
    pub axis: usize,
    start: XY,
    // Project a mouse displacement onto the initial axis or ring tangent.
    slope: XY,
    depth: f32,
    pub(super) increment: Option<f64>,
}

impl Grip {
    #[cfg(any(test, debug_assertions))]
    pub(super) fn guard_fixture() -> Self {
        Self {
            field: "position",
            axis: 0,
            start: [200., 200.],
            slope: [0.01, 0.],
            depth: 0.,
            increment: None,
        }
    }

    pub(super) fn delta(&self, at: Point<Pixels>) -> f64 {
        let raw = dot(sub([at.x.into(), at.y.into()], self.start), self.slope);
        // Don't drag through the projection's vanishing point.
        f64::from(raw / (1. - raw * self.depth).max(0.1))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Gizmo {
    axes: SelectionAxes,
    tool: usize,
    active: Option<usize>,
    increments: Option<[f64; 3]>,
}
impl StudioApp {
    // Modifier-only events follow the focused window's dispatch path. The
    // painted camera surface may have no focused element under the cursor.
    pub(in crate::app) fn scene_drag_modifiers(
        &mut self,
        event: &gpui::ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.windows.main != Some(window.window_handle()) {
            return;
        }
        let boost_changed = self.movement_focused(window)
            && self.editor.fly_boost(event.modifiers.shift);
        let snap_cancelled = self.editor.surface_modifiers_changed(event.modifiers);
        if self.editor.cancel_unsupported_move(event.modifiers) || boost_changed || snap_cancelled {
            cx.notify();
        }
    }
}

impl Editor {
    fn cancel_unsupported_move(&mut self, modifiers: gpui::Modifiers) -> bool {
        // A stationary pointer can miss an entire Ctrl/Cmd+Shift press and
        // release. A modifier pressed *after* a completed mouse-up must not
        // rewrite that decision while the begin receipt is still in flight.
        self.moving_handle()
            && self.drag.as_ref().is_some_and(|d| d.finish.is_none())
            && self.reject_unsupported_snap(modifiers)
    }

    pub(super) fn moving_handle(&self) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|d| d.handle.is_some() && d.field == "position")
    }

    // A detached Inspector may own its own field drag. A Scene grip always
    // belongs to the main window, even when that Inspector is detached.
    pub(super) fn main_focus_lost(&mut self, inspector_detached: bool) {
        self.dock.moving = None;
        self.release_vertex_key();
        self.mesh_snap.vertex_latched = false;
        self.cancel_mesh_snap();
        if !inspector_detached || self.drag.as_ref().is_some_and(|d| d.handle.is_some()) {
            self.finish(false);
        }
    }

    // Handle both initial press and modifier changes during the drag. A late
    // mouse release cannot promote a pending cancellation to a commit.
    pub(super) fn reject_unsupported_snap(&mut self, m: gpui::Modifiers) -> bool {
        let message = if self.vertex_held {
            "Vertex snap requires Unity. Use Open in Unity to snap vertices."
        } else if m.shift && (m.control || m.platform) {
            "Surface snap requires Unity. Use Open in Unity to snap to a surface."
        } else {
            return false;
        };
        self.finish(false);
        self.message = message.into();
        true
    }

    pub(super) fn gizmo(&self, frame: &Picture) -> Option<Gizmo> {
        let mut axes = frame.axes?;
        if self.handle_projection() != Some(axes.revision)
            || !self.state["selection"]["id"].is_string()
            || !self.connected
            || self.state["playing"] != false
            || self.camera_drag.is_some()
            || now().saturating_sub(frame.capture) >= 500
            || self.showing_reference()
            || self.capture
        {
            return None;
        }
        let tool = match self.drag.as_ref().map(|d| d.field) {
            Some("position") => 1,
            Some("rotation") => 2,
            Some("scale") => 3,
            Some(_) => return None,
            None => self.tool,
        };
        // Move carries world derivatives in Global mode. Reuse them as
        // the projected ring basis. Scale always uses object-local axes.
        if tool == 2 && self.state["handleModes"]["global"] == true {
            if self.state["handleModes"]["rotationIssue"] != "" {
                return None;
            }
            axes.local = axes.position.map(|[x, y, _]| [x, y]);
        }
        (1..=3).contains(&tool).then_some(Gizmo {
            axes,
            tool,
            active: self.drag.as_ref().map(|d| d.axis),
            increments: self.snap_steps(tool),
        })
    }

    pub(super) fn start_handle(&mut self, handle: Grip, revision: u64, stream: u64) -> bool {
        let tool = match handle.field {
            "position" => 1,
            "rotation" => 2,
            "scale" => 3,
            _ => return false,
        };
        if !self.navigable(stream)
            || self.busy
            || self.tool != tool
            || handle.axis >= 3
            || handle.increment != self.snap_steps(tool).map(|steps| steps[handle.axis])
            || !self
                .picture
                .as_ref()
                .and_then(|frame| self.gizmo(frame))
                .is_some_and(|g| g.revision() == revision)
        {
            return false;
        }
        let Some(value) = self.state["selection"][handle.field][handle.axis].as_f64() else {
            return false;
        };
        self.drag = Some(Drag {
            field: handle.field,
            axis: handle.axis,
            origin: handle.start[0],
            handle: Some(handle),
            value,
            initial: value,
            token: None,
            preview_since: None,
            finish: None,
        });
        let mut args = json!({"stream":stream});
        if self.state.get("handleModes").is_some() {
            args["projection"] = json!(revision);
            args["axis"] = json!(handle.axis);
            args["tool"] = json!(tool);
        }
        self.object("begin", args);
        if !self.busy {
            self.drag = None;
            return false;
        }
        true
    }
}

impl Gizmo {
    pub(super) fn revision(&self) -> u64 {
        self.axes.revision
    }
    // The image rectangle includes the actual contain fit and letterboxing.
    fn strokes(&self, bounds: Bounds<Pixels>, mut emit: impl FnMut(usize, &[XY], XY, f32)) {
        let [x, y, w, h] = shell::image_rect(bounds);
        if w < 130. || h < 80. {
            return;
        }
        let projected = |u: f32, v: f32| [u * w, v * h];
        let c = add([x, y], projected(self.axes.pivot[0], self.axes.pivot[1]));
        let r = (h * 0.155).clamp(29., 55.);
        let basis = self.axes.local.map(|[u, v]| projected(u, v));
        let max = basis.iter().map(|p| len(*p)).fold(0., f32::max);
        for i in 0..3 {
            if self.tool == 2 {
                if max < 0.01 {
                    continue;
                }
                let a = mul(basis[(i + 1) % 3], r / max);
                let b = mul(basis[(i + 2) % 3], r / max);
                let path: [XY; SEGMENTS + 1] = std::array::from_fn(|j| {
                    let t = std::f32::consts::TAU * j as f32 / SEGMENTS as f32;
                    add(c, add(mul(a, t.cos()), mul(b, t.sin())))
                });
                emit(i, &path, [0., 0.], 0.);
                continue;
            }
            let [u, v, depth] = self.axes.position[i];
            let vector = if self.tool == 1 {
                projected(u, v)
            } else {
                basis[i]
            };
            let n = len(vector);
            if n < 0.5 {
                continue;
            }
            let dir = mul(vector, 1. / n);
            let side = [-dir[1], dir[0]];
            let end = add(c, mul(dir, r));
            let tip = |x, y| add(end, add(mul(dir, x), mul(side, y)));
            if self.tool == 1 {
                emit(
                    i,
                    &[add(c, mul(dir, 5.)), end, tip(-9., -4.), tip(-9., 4.), end],
                    mul(dir, 1. / n),
                    depth,
                )
            } else {
                emit(
                    i,
                    &[
                        add(c, mul(dir, 5.)),
                        end,
                        tip(0., -4.),
                        tip(8., -4.),
                        tip(8., 4.),
                        tip(0., 4.),
                        end,
                    ],
                    mul(dir, 0.01),
                    0.,
                )
            }
        }
    }

    pub(super) fn hit(&self, bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<Grip> {
        let p = [at.x.into(), at.y.into()];
        let mut closest = 8.;
        let mut grip = None;
        self.strokes(bounds, |axis, path, slope, depth| {
            for pair in path.windows(2) {
                let dir = sub(pair[1], pair[0]);
                let norm = dot(dir, dir);
                if norm < 0.1 {
                    continue;
                }
                let ratio = (dot(sub(p, pair[0]), dir) / norm).clamp(0., 1.);
                let distance = len(sub(p, add(pair[0], mul(dir, ratio))));
                if distance < closest {
                    closest = distance;
                    let slope = if self.tool == 2 {
                        mul(
                            dir,
                            (360. / SEGMENTS as f32 / norm.sqrt()).min(2.) / norm.sqrt(),
                        )
                    } else {
                        slope
                    };
                    grip = Some(Grip {
                        field: ["", "position", "rotation", "scale"][self.tool],
                        axis,
                        start: p,
                        slope,
                        depth,
                        increment: self.increments.map(|steps| steps[axis]),
                    });
                }
            }
        });
        grip
    }
    pub(super) fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        self.strokes(bounds, |i, path, _, _| {
            let active = self.active == Some(i);
            let color = if active { 0xffdf70 } else { COLORS[i] };
            for (thickness, ink) in [(4.5, 0x17202d), (if active { 3. } else { 2. }, color)] {
                let mut pb = PathBuilder::stroke(px(thickness));
                pb.move_to(pt(path[0]));
                for position in &path[1..] {
                    pb.line_to(pt(*position));
                }
                if let Ok(shape) = pb.build() {
                    window.paint_path(shape, rgb(ink));
                }
            }
        });
    }

    #[cfg(debug_assertions)]
    pub(super) fn test_handle(&self, bounds: Bounds<Pixels>, axis: usize) -> Option<(XY, XY)> {
        let mut best = 0.;
        let mut result = None;
        self.strokes(bounds, |i, path, _, _| {
            if axis != i {
                return;
            }
            for p in path.iter().rev() {
                let Some(hit) = self.hit(bounds, pt(*p)).filter(|h| h.axis == axis) else {
                    continue;
                };
                let quality = if self.tool == 2 {
                    hit.slope[0].abs() / len(hit.slope).max(0.001)
                } else {
                    1.
                };
                if quality > best {
                    best = quality;
                    result = Some((*p, mul(hit.slope, 1. / len(hit.slope))));
                }
            }
        });
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn axes(tool: usize) -> Gizmo {
        Gizmo {
            tool,
            active: None,
            increments: None,
            axes: SelectionAxes {
                outline: None,
                revision: 11,
                pivot: [0.5, 0.5],
                position: [[0.1, 0., 0.2], [0., -0.2, 0.], [0., 0., 0.]],
                local: [[0.1, 0.], [0., -0.2], [0.05, 0.05]],
            },
        }
    }
    fn moving_editor() -> Editor {
        Editor {
            drag: Some(Drag {
                field: "position",
                axis: 0,
                origin: 200.,
                handle: Some(Grip::guard_fixture()),
                initial: 0.,
                value: 1.25,
                token: None,
                preview_since: None,
                finish: None,
            }),
            ..Editor::default()
        }
    }

    #[test]
    fn losing_main_focus_cancels_scene_even_with_a_floating_inspector() {
        let mut e = moving_editor();
        e.vertex_held = true;
        e.main_focus_lost(true);
        e.finish(true);
        assert!(!e.vertex_held);
        assert_eq!(e.drag.unwrap().finish, Some(false));
        let mut e = moving_editor();
        e.drag.as_mut().unwrap().handle = None;
        e.main_focus_lost(true);
        assert!(e.drag.as_ref().unwrap().finish.is_none());
        e.main_focus_lost(false);
        assert_eq!(e.drag.unwrap().finish, Some(false));
    }

    #[test]
    fn unsupported_snapping_cannot_promote_an_unacknowledged_move() {
        for (control, platform, shift, vertex, blocked) in [
            (false, false, false, true, true),
            (true, false, true, false, true),
            (false, true, true, false, true),
            (false, false, true, false, false),
            (true, false, false, false, false),
            (false, true, false, false, false),
        ] {
            let mut e = moving_editor();
            e.vertex_held = vertex;
            assert!(e.moving_handle());
            let mods = gpui::Modifiers {
                control,
                platform,
                shift,
                ..Default::default()
            };
            assert_eq!(e.reject_unsupported_snap(mods), blocked);
            e.finish(true);
            assert_eq!(e.drag.unwrap().finish, Some(!blocked));
        }
    }

    #[test]
    fn stationary_surface_snap_cancels_exactly_once_before_or_after_begin_receipt() {
        for control in [false, true] {
            for acknowledged in [false, true] {
                let (send, operations) = async_channel::bounded(2);
                let mut e = moving_editor();
                e.modern = true;
                e.connected = true;
                e.link = Some(Connection {
                    root: PathBuf::new(),
                    send,
                    updates: async_channel::bounded(1).1,
                    frames: async_channel::bounded(1).1,
                    game: async_channel::bounded(1).1,
                });
                e.state = json!({"selection":{"id":"bell"},"revision":7,"gesture":"ticket"});
                if acknowledged {
                    e.drag.as_mut().unwrap().token = Some("ticket".into());
                } else {
                    e.busy = true;
                }
                let chord = gpui::Modifiers {
                    shift: true,
                    control,
                    platform: !control,
                    ..Default::default()
                };
                assert!(e.cancel_unsupported_move(chord));
                assert!(!e.cancel_unsupported_move(chord));
                assert!(!e.cancel_unsupported_move(Default::default()));
                e.finish(true);
                if !acknowledged {
                    assert!(operations.is_empty());
                    assert_eq!(e.drag.as_ref().unwrap().finish, Some(false));
                    e.received(Reply::Result(
                        Operation::Objects(json!({"action":"begin"})),
                        Ok(e.state.clone()),
                        Instant::now(),
                    ));
                }
                let (Operation::Objects(args), _) = operations.try_recv().unwrap() else {
                    panic!("Only a gesture cancellation may be sent");
                };
                assert_eq!(args["action"], "cancel");
                assert_eq!(args["gesture"], "ticket");
                assert_eq!(args["id"], "bell");
                assert_eq!(args["revision"], 7);
                assert!(operations.is_empty() && e.drag.is_none());
            }
        }
    }

    #[test]
    fn stationary_surface_snap_does_not_hijack_other_gestures_or_completed_releases() {
        let chord = gpui::Modifiers {
            shift: true,
            control: true,
            ..Default::default()
        };
        let mut e = moving_editor();
        assert!(!e.cancel_unsupported_move(gpui::Modifiers {
            control: true,
            ..Default::default()
        }));
        e.finish(true);
        assert!(!e.cancel_unsupported_move(chord));
        assert_eq!(e.drag.unwrap().finish, Some(true));
        for field in ["rotation", "scale"] {
            let mut e = moving_editor();
            e.drag.as_mut().unwrap().field = field;
            assert!(!e.cancel_unsupported_move(chord));
            assert_eq!(e.drag.unwrap().finish, None);
        }
        let mut e = moving_editor();
        e.drag.as_mut().unwrap().handle = None;
        assert!(!e.cancel_unsupported_move(chord));
        assert_eq!(e.drag.unwrap().finish, None);
    }

    #[test]
    fn drag_accounts_for_letterbox_and_perspective() {
        let b = Bounds::new(pt([50., 30.]), gpui::size(px(400.), px(400.)));
        let a = axes(1);
        let g = a.hit(b, pt([275., 230.])).unwrap();
        assert_eq!(g.axis, 0);
        assert!((g.delta(pt([295., 230.])) - 0.5 / 0.9).abs() < 0.0001);
        assert!(a.hit(b, pt([100., 50.])).is_none());
        let g = axes(3).hit(b, pt([250., 200.])).unwrap();
        assert_eq!(g.field, "scale");
        assert_eq!(g.axis, 1);
        assert!((g.delta(pt([250., 180.])) - 0.2).abs() < 0.0001);
    }
}
