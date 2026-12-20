//! A saved-object Move review against the Scene paint and Unity's mesh.
use super::*;
use gpui::{ClickEvent, Div, PathBuilder};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Destination {
    #[default]
    Surface,
    Vertex,
}

impl Destination {
    fn kind(self) -> &'static str {
        match self {
            Self::Surface => "surface",
            Self::Vertex => "targetVertex",
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Constraint {
    Axis(usize),
    FreeVertex,
    FreeSurface,
}

impl Constraint {
    fn free_mode(self) -> Option<(u8, &'static str, Destination)> {
        match self {
            Self::FreeVertex => Some((1, "snapFreeVertex", Destination::Vertex)),
            Self::FreeSurface => Some((2, "snapFreeSurface", Destination::Surface)),
            Self::Axis(_) => None,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Step {
    Beginning,
    Source,
    ReadingSource,
    Target,
    ReadingTarget,
    Review,
    Applying,
}

struct Gesture {
    scope: Value,
    stream: u64,
    projection: u64,
    destination: Destination,
    constraint: Constraint,
    pointer: Option<SnapPointer>,
    began: Instant,
    token: Option<String>,
    sequence: u64,
    step: Step,
    source: Option<(f32, f32)>,
    target: Option<(f32, f32)>,
    contact: Option<(f32, f32)>,
    pose: Option<[f64; 3]>,
    cancelled: bool,
}

struct SnapPointer {
    down: (f32, f32),
    trigger: PointerTrigger,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PointerTrigger {
    HeldVertex,
    LatchedVertex,
    SurfaceChord,
}

pub(super) struct MeshSnap {
    shown: bool,
    destination: Destination,
    constraint: Constraint,
    gesture: Option<Gesture>,
    pub(super) console_after_cancel: bool,
    pub(super) vertex_latched: bool,
    pub(super) vertex_key: Option<String>,
}

impl Default for MeshSnap {
    fn default() -> Self {
        Self {
            shown: false,
            destination: Destination::Surface,
            constraint: Constraint::Axis(1),
            gesture: None,
            console_after_cancel: false,
            vertex_latched: false,
            vertex_key: None,
        }
    }
}

impl MeshSnap {
    pub(super) fn owns_input(&self) -> bool {
        self.gesture.is_some()
    }

    fn marks(&self) -> Marks {
        let Some(g) = &self.gesture else {
            return Marks::default();
        };
        Marks {
            source: matches!(
                g.step,
                Step::Target | Step::ReadingTarget | Step::Review | Step::Applying
            )
            .then_some(g.source)
            .flatten(),
            target: g.pose.and(g.contact.or(g.target)),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Marks {
    source: Option<(f32, f32)>,
    target: Option<(f32, f32)>,
}

impl Marks {
    pub(super) fn paint(self, bounds: Bounds<Pixels>, window: &mut Window) {
        let [x, y, w, h] = shell::image_rect(bounds);
        for (mark, color) in [(self.source, 0x5b9cff), (self.target, 0x77e5b0)] {
            let Some((u, v)) = mark else { continue };
            let (mx, my) = (x + u * w, y + v * h);
            let mut path = PathBuilder::stroke(px(2.));
            path.move_to(gpui::point(px(mx), px(my - 6.)));
            for (dx, dy) in [(6., 0.), (0., 6.), (-6., 0.), (0., -6.)] {
                path.line_to(gpui::point(px(mx + dx), px(my + dy)));
            }
            if let Ok(shape) = path.build() {
                window.paint_path(shape, rgb(color));
            }
        }
    }
}

impl Editor {
    pub(super) fn mesh_snap_capable(&self) -> bool {
        self.state["snapEdit"] == 1 && self.tool == 1 && self.connected && !self.legacy
    }

    fn mesh_snap_start(&mut self) {
        self.start_mesh_snap(self.mesh_snap.destination, self.mesh_snap.constraint, None);
    }

    fn start_mesh_snap(
        &mut self,
        destination: Destination,
        constraint: Constraint,
        pointer: Option<SnapPointer>,
    ) {
        if !self.mesh_snap_capable() || self.mesh_snap.owns_input() {
            return;
        }
        let Ok(view) = self.align_request(now()) else {
            self.message = "Select one saved object and wait for a fresh Scene frame.".into();
            return;
        };
        let axis = match constraint {
            Constraint::Axis(axis) => axis,
            _ => 0,
        };
        let free = constraint.free_mode();
        if free.is_some_and(|(_, capability, kind)| self.state[capability] != 1 || kind != destination)
        {
            self.message = "Choose an axis or attach a compatible Unity bridge.".into();
            return;
        }
        let scope = json!({
            "id": self.state["selection"]["id"],
            "scene": self.state["selection"]["scene"],
            "session": self.state["cameraFollow"]["session"],
            "treeRevision": self.state["treeRevision"],
            "revision": self.state["revision"],
            "projection": view.projection,
            "stream": view.stream,
            "axis": axis,
        });
        let mut args = scope.clone();
        args["snapEdit"] = json!(1);
        args["tool"] = json!(1);
        if let Some((mode, _, _)) = free {
            args["snapFree"] = json!(mode);
        }
        self.object("begin", args);
        if self.busy {
            self.mesh_snap.gesture = Some(Gesture {
                scope,
                stream: view.stream,
                projection: view.projection,
                destination,
                constraint,
                pointer,
                began: Instant::now(),
                token: None,
                sequence: view.sequence,
                step: Step::Beginning,
                source: None,
                target: None,
                contact: None,
                pose: None,
                cancelled: false,
            });
        }
    }

    pub(super) fn snap_pointer_down(&mut self, point: (f32, f32), modifiers: gpui::Modifiers) -> bool {
        if self.tool == 1 && Self::surface_chord(modifiers) {
            if self.state["snapFreeSurface"] == 1 && self.mesh_snap_capable() {
                self.start_mesh_snap(
                    Destination::Surface,
                    Constraint::FreeSurface,
                    Some(SnapPointer {
                        down: point,
                        trigger: PointerTrigger::SurfaceChord,
                    }),
                );
            } else {
                self.reject_unsupported_snap(modifiers);
            }
            return true;
        }
        if self.tool != 1 || !(self.vertex_held || self.mesh_snap.vertex_latched) {
            return false;
        }
        if self.state["snapFreeVertex"] != 1 || !self.mesh_snap_capable() {
            self.message = "Vertex snap requires Unity. Use Open in Unity to snap vertices.".into();
        } else {
            self.start_mesh_snap(
                Destination::Vertex,
                Constraint::FreeVertex,
                Some(SnapPointer {
                    down: point,
                    trigger: if self.mesh_snap.vertex_latched {
                        PointerTrigger::LatchedVertex
                    } else {
                        PointerTrigger::HeldVertex
                    },
                }),
            );
        }
        true
    }

    pub(super) fn snap_pointer_progress(&mut self) {
        if let Some(point) = self.mesh_snap.gesture.as_ref().and_then(|g| {
            if g.step != Step::Source || g.cancelled || g.source.is_some() {
                return None;
            }
            g.pointer.as_ref().map(|p| p.down)
        }) {
            self.mesh_snap_sample(point, false);
        }
    }

    pub(super) fn snap_pointer_end(&mut self, point: Option<(f32, f32)>) -> bool {
        if !self.mesh_snap.gesture.as_ref().is_some_and(|g| g.pointer.is_some()) {
            return false;
        }
        if let Some(point) = point {
            self.mesh_snap_sample(point, true);
        }
        // Only a successfully queued release gets to await its receipt.
        self.cancel_mesh_snap();
        true
    }

    pub(super) fn surface_chord(m: gpui::Modifiers) -> bool {
        let platform_modifier = if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        platform_modifier && m.shift && !m.alt && !m.function
    }

    pub(super) fn surface_modifiers_changed(&mut self, m: gpui::Modifiers) -> bool {
        if !Self::surface_chord(m)
            && self.mesh_snap.gesture.as_ref().is_some_and(|g| {
                g.step != Step::Applying
                    && g.pointer.as_ref().is_some_and(|p| p.trigger == PointerTrigger::SurfaceChord)
            }) {
            self.cancel_mesh_snap();
            return true;
        }
        false
    }

    pub(super) fn release_vertex_key(&mut self) {
        self.mesh_snap.vertex_key = None;
        self.vertex_held = false;
        if self.mesh_snap.gesture.as_ref().and_then(|g| g.pointer.as_ref())
            .is_some_and(|p| p.trigger == PointerTrigger::HeldVertex)
        {
            self.cancel_mesh_snap();
        }
    }

    pub(super) fn cancel_mesh_snap(&mut self) {
        let Some(g) = self.mesh_snap.gesture.as_mut() else {
            return;
        };
        if g.step == Step::Applying {
            return;
        }
        if self.busy {
            g.cancelled = true;
        } else if let Some(g) = self.mesh_snap.gesture.take() {
            if let Some(token) = g.token {
                self.object("cancel", json!({ "gesture": token }));
            }
        }
    }

    pub(super) fn can_leave_mesh_snap_for_panel(&self, command: Command) -> bool {
        matches!(
            command,
            Command::Panel(Panel::Hierarchy | Panel::Inspector | Panel::Project | Panel::Console)
                | Command::Console
        )
            && self.mesh_snap.gesture.as_ref().is_some_and(|gesture| gesture.step != Step::Applying)
    }

    pub(super) fn refresh_console_after_mesh_snap(&mut self) {
        if !self.busy && !self.mesh_snap.owns_input()
            && std::mem::take(&mut self.mesh_snap.console_after_cancel)
            && self.panel == Panel::Console
        {
            self.send(Operation::Console);
        }
    }

    fn mesh_snap_invalidated(&self, g: &Gesture) -> Option<&'static str> {
        if self.panel != Panel::Scene
            || self.state["playing"] != false
            || !self.mesh_snap_capable()
            || g.constraint.free_mode().is_some_and(|(_, capability, _)| self.state[capability] != 1)
        {
            return Some("Snap cancelled. Return to an editable Scene to start again.");
        }
        if g.began.elapsed() >= Duration::from_secs(12)
            || self.state["revision"] != g.scope["revision"]
            || self.state["treeRevision"] != g.scope["treeRevision"]
            || self.state["cameraFollow"]["session"] != g.scope["session"]
            || self.state["selection"]["id"] != g.scope["id"]
            || self.state["selection"]["scene"] != g.scope["scene"]
        {
            return Some("Snap expired or selection changed. Start again.");
        }
        None
    }

    pub(super) fn refresh_mesh_snap(&mut self) {
        if let Some(message) = self
            .mesh_snap
            .gesture
            .as_ref()
            .filter(|g| !g.cancelled && g.step != Step::Applying)
            .and_then(|g| self.mesh_snap_invalidated(g))
        {
            self.cancel_mesh_snap();
            self.message = message.into();
        }
    }

    fn mesh_snap_sample(&mut self, point: (f32, f32), release: bool) {
        self.refresh_mesh_snap();
        if self.busy {
            return;
        }
        let Some(g) = self.mesh_snap.gesture.as_ref() else {
            return;
        };
        let (action, kind, step) = match (g.step, release) {
            (Step::Source, false) => ("snapQuery", "sourceVertex", Step::ReadingSource),
            (Step::Target | Step::Review, false) => (
                "snapQuery",
                g.destination.kind(),
                Step::ReadingTarget,
            ),
            (Step::Review, true) => (
                "snapCommit",
                g.destination.kind(),
                Step::Applying,
            ),
            (Step::Target, true) if g.pointer.is_some() => (
                "snapCommit",
                g.destination.kind(),
                Step::Applying,
            ),
            _ => return,
        };
        let at = now();
        let Ok(view) = self.align_request(at) else {
            self.message = "Wait for a fresh Scene frame.".into();
            return;
        };
        if view.projection != g.projection || view.stream != g.stream {
            self.cancel_mesh_snap();
            self.message = "Scene camera changed. Start a fresh snap.".into();
            return;
        }
        if view.sequence <= g.sequence {
            self.message = "Wait for the next painted frame before sampling again.".into();
            return;
        }
        let Some(token) = g.token.as_deref() else {
            return;
        };
        let mut args = g.scope.clone();
        if let Some((mode, _, _)) = g.constraint.free_mode() {
            args["snapFree"] = json!(mode);
        }
        args["gesture"] = json!(token);
        args["kind"] = json!(kind);
        args["sequence"] = json!(view.sequence);
        args["capturedMs"] = json!(view.captured);
        args["issuedMs"] = json!(at);
        args["ack"] = json!(view.ack);
        args["x"] = json!(point.0);
        args["y"] = json!(point.1);
        if kind != "sourceVertex" {
            args["planMove"] = json!(1);
        }
        self.object(action, args);
        if self.busy {
            let g = self.mesh_snap.gesture.as_mut().unwrap();
            g.step = step;
            g.sequence = view.sequence;
            if step == Step::ReadingSource {
                g.source = Some(point);
            } else if step == Step::ReadingTarget {
                g.target = Some(point);
                g.contact = None;
                g.pose = None;
            }
        }
    }

    pub(super) fn mesh_snap_receipt(&mut self, args: &Value, result: Option<&Value>) {
        let Some(g) = self.mesh_snap.gesture.as_mut() else {
            return;
        };
        let matches = match g.step {
            Step::Beginning => args["action"] == "begin" && args["snapEdit"] == 1,
            Step::ReadingSource | Step::ReadingTarget => args["action"] == "snapQuery",
            Step::Applying => args["action"] == "snapCommit",
            _ => false,
        };
        if !matches {
            return;
        }
        let Some(v) = result else {
            if g.step == Step::Applying {
                self.mesh_snap.gesture = None;
            } else {
                self.cancel_mesh_snap();
            }
            return;
        };
        if g.step == Step::Beginning {
            g.token = v["gesture"].as_str().map(str::to_owned);
            g.step = Step::Source;
            if v["snapEdit"] != 1
                || g.token.is_none()
                || g.constraint.free_mode().is_some_and(|(mode, _, _)| v["snapFree"] != mode)
            {
                self.cancel_mesh_snap();
                self.message =
                    "Compatible snap lease unavailable. Open in Unity to snap this object.".into();
                return;
            }
            g.sequence = v["snapAfterSequence"].as_u64().unwrap_or(g.sequence);
        }
        if g.cancelled {
            self.cancel_mesh_snap();
            return;
        }
        match g.step {
            Step::ReadingSource => {
                g.step = if v["snap"]["hit"] == true {
                    Step::Target
                } else {
                    Step::Source
                };
                if g.step == Step::Source && g.pointer.is_some() {
                    self.cancel_mesh_snap();
                    self.message = "Start the drag on a vertex of the selected mesh.".into();
                } else if g.step == Step::Target && g.pointer.is_some() {
                    self.message = match g.destination {
                        Destination::Surface => "Surface snap · release on a visible mesh surface",
                        Destination::Vertex => "Vertex snap · release on a target vertex",
                    }.into();
                }
            }
            Step::ReadingTarget => {
                let candidate = &v["snap"]["moveCandidate"];
                g.contact = candidate
                    .get("contact")
                    .and_then(|uv| Some((uv[0].as_f64()? as f32, uv[1].as_f64()? as f32)));
                g.pose = (candidate["issue"] == "")
                    .then(|| {
                        Some([
                            candidate["position"][0].as_f64()?,
                            candidate["position"][1].as_f64()?,
                            candidate["position"][2].as_f64()?,
                        ])
                    })
                    .flatten();
                g.step = if g.pose.is_some() {
                    Step::Review
                } else {
                    Step::Target
                };
                if let Some(issue) = candidate["issue"]
                    .as_str()
                    .filter(|issue| !issue.is_empty())
                {
                    self.message = match issue {
                        "offAxis" => "Target is outside the selected axis.",
                        "miss" => "No supported surface or vertex at that point.",
                        "unchanged" => "The source is already at that target.",
                        _ => "Unity could not verify that target.",
                    }
                    .into();
                }
            }
            Step::Applying => {
                self.mesh_snap.gesture = None;
                self.message = "Snap applied · Undo in Unity or MAGS".into();
            }
            _ => {}
        }
    }
}

fn button(id: &'static str, name: &'static str, selected: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .when(selected, |d| d.bg(rgb(0x2858c9)))
        .hover(|d| d.bg(rgb(0x404858)))
        .child(name)
}

fn available(app: &StudioApp, w: &Window) -> bool {
    w.is_window_active()
        && app.editor.windows.main == Some(w.window_handle())
        && app.editor_visible()
        && app.editor_unobstructed()
        && app.editor.mesh_snap_capable()
}

pub(super) fn toolbar(e: &Editor, cx: &mut Context<StudioApp>) -> Option<gpui::Stateful<Div>> {
    if !e.mesh_snap_capable() {
        return None;
    }
    let hint = if e.state["snapFreeSurface"] != 1 {
        "Preview a snap before applying it in Unity"
    } else if cfg!(target_os = "macos") {
        "Hold Cmd+Shift and drag a selected mesh vertex onto a surface"
    } else {
        "Hold Ctrl+Shift and drag a selected mesh vertex onto a surface"
    };
    Some(
        button("mesh-snap", "Mesh Snap", e.mesh_snap.shown)
            .tooltip(crate::app::perf::tip(hint))
            .on_click(cx.listener(
            |app, _, w, cx| {
                if available(app, w) {
                    if app.editor.mesh_snap.shown {
                        app.editor.cancel_mesh_snap();
                    }
                    app.editor.mesh_snap.shown = !app.editor.mesh_snap.shown;
                    cx.notify();
                }
            },
        )),
    )
}

pub(super) fn strip(e: &Editor, cx: &mut Context<StudioApp>) -> Option<Div> {
    let snap = &e.mesh_snap;
    if !(snap.shown || snap.vertex_latched) || !e.mesh_snap_capable() {
        return None;
    }
    let row = shell::strip();
    if let Some(g) = &snap.gesture {
        let message = match g.step {
            Step::Beginning | Step::ReadingSource | Step::ReadingTarget => {
                "Checking in Unity".to_owned()
            }
            Step::Source => "Click a vertex on the selected mesh".to_owned(),
            Step::Target if g.pointer.is_some() => match g.destination {
                Destination::Surface => "Release on a target surface · Esc cancels".to_owned(),
                Destination::Vertex => "Release on a target vertex · Esc cancels".to_owned(),
            },
            Step::Target => match g.destination {
                Destination::Surface => "Click a target surface to preview the move".to_owned(),
                Destination::Vertex => "Click a target vertex to preview the move".to_owned(),
            },
            Step::Review => {
                let [x, y, z] = g.pose.unwrap();
                format!("Preview local position · X {x:.3} · Y {y:.3} · Z {z:.3}")
            }
            Step::Applying => "Awaiting Unity snap receipt".to_owned(),
        };
        return Some(
            row.child(shell::label(message).flex_1().truncate())
                .when(g.step == Step::Review, |row| {
                    row.child(
                        button("mesh-snap-apply", "Apply", true).on_click(cx.listener(
                            |app, _, w, cx| {
                                if !available(app, w) {
                                    return;
                                }
                                if let Some(target) =
                                    app.editor.mesh_snap.gesture.as_ref().and_then(|g| g.target)
                                {
                                    app.editor.mesh_snap_sample(target, true);
                                    cx.notify();
                                }
                            },
                        )),
                    )
                })
                .when(g.step != Step::Applying, |row| {
                    row.child(
                        button("mesh-snap-cancel", "Cancel", false).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.editor.cancel_mesh_snap();
                                cx.notify();
                            },
                        )),
                    )
                }),
        );
    }
    if !snap.shown && snap.vertex_latched {
        return Some(row.child(shell::label("Vertex snap on · drag between vertices")));
    }
    Some(
        row.children(
            [
                ("mesh-surface", "Surface", Destination::Surface),
                ("mesh-vertex", "Vertex", Destination::Vertex),
            ]
            .map(|(id, name, mode)| {
                button(id, name, snap.destination == mode).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if available(app, w) && !app.editor.mesh_snap.owns_input() {
                            let snap = &mut app.editor.mesh_snap;
                            snap.destination = mode;
                            if mode == Destination::Surface && snap.constraint == Constraint::FreeVertex {
                                snap.constraint = Constraint::Axis(1);
                            }
                            cx.notify();
                        }
                    },
                ))
            }),
        )
        .children(
            [("mesh-x", "X"), ("mesh-y", "Y"), ("mesh-z", "Z")]
                .into_iter()
                .enumerate()
                .map(|(axis, (id, name))| {
                    button(id, name, snap.constraint == Constraint::Axis(axis)).on_click(cx.listener(
                        move |app, _, w, cx| {
                            if available(app, w) && !app.editor.mesh_snap.owns_input() {
                                app.editor.mesh_snap.constraint = Constraint::Axis(axis);
                                cx.notify();
                            }
                        },
                    ))
                }),
        )
        .when(snap.destination == Destination::Vertex && e.state["snapFreeVertex"] == 1, |row| {
            row.child(
                button("mesh-snap-free", "XYZ", snap.constraint == Constraint::FreeVertex)
                    .tooltip(crate::app::perf::tip("Move on all axes to the target vertex"))
                    .on_click(cx.listener(|app, _, w, cx| {
                        if available(app, w)
                            && app.editor.state["snapFreeVertex"] == 1
                            && !app.editor.mesh_snap.owns_input()
                            && app.editor.mesh_snap.destination == Destination::Vertex
                        {
                            app.editor.mesh_snap.constraint = Constraint::FreeVertex;
                            cx.notify();
                        }
                    })),
            )
        })
        .child(div().flex_1().when(snap.vertex_latched, |space| {
            space.child(shell::label("Vertex snap on").truncate())
        }))
        .child(
            button("mesh-snap-start", "Start", true).on_click(cx.listener(|app, _, w, cx| {
                if available(app, w) {
                    w.focus(&app.pane_focus(w), cx);
                    app.editor.dock.select_scene();
                    app.editor.panel = Panel::Scene;
                    app.editor.mesh_snap_start();
                    cx.notify();
                }
            })),
        ),
    )
}

pub(super) fn surface(d: Div, cx: &mut Context<StudioApp>) -> Div {
    d.child(
        div()
            .id("mesh-snap-canvas")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .cursor_pointer()
            .on_click(cx.listener(|app, event: &ClickEvent, w, cx| {
                let ClickEvent::Mouse(click) = event else {
                    return;
                };
                if !available(app, w) || !app.editor.mesh_snap.owns_input()
                    || app.editor.mesh_snap.gesture.as_ref().is_some_and(|g| g.pointer.is_some())
                {
                    return;
                }
                let Some(bounds) = app.editor.camera_bounds.get() else {
                    return;
                };
                if shell::pick_point(bounds, click.down.position).is_none() {
                    return;
                }
                if let Some(p) = shell::pick_point(bounds, click.up.position) {
                    app.editor.mesh_snap_sample(p, false);
                    cx.notify();
                }
            })),
    )
}

pub(super) fn markers(e: &Editor) -> Marks {
    e.mesh_snap.marks()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active_review() -> (Editor, async_channel::Receiver<(Operation, Instant)>) {
        let (send, commands) = async_channel::bounded(4);
        let mut editor = Editor {
            connected: true,
            modern: true,
            tool: 1,
            panel: Panel::Scene,
            state: json!({
                "snapEdit": 1,
                "playing": false,
                "revision": 8,
                "treeRevision": 4,
                "cameraFollow": {"session": "a"},
                "selection": {"id": "saved-selection", "scene": "Assets/Lab.unity"}
            }),
            link: Some(Connection {
                root: PathBuf::new(),
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            ..Editor::default()
        };
        editor.mesh_snap.gesture = Some(Gesture {
            scope: json!({
                "id": "saved-selection",
                "scene": "Assets/Lab.unity",
                "session": "a",
                "revision": 8,
                "treeRevision": 4
            }),
            stream: 1,
            projection: 2,
            destination: Destination::Surface,
            constraint: Constraint::Axis(1),
            pointer: None,
            began: Instant::now(),
            token: Some("gesture".into()),
            sequence: 3,
            step: Step::Review,
            source: None,
            target: None,
            contact: None,
            pose: None,
            cancelled: false,
        });
        (editor, commands)
    }

    #[test]
    fn leaving_scene_releases_snap_without_committing_or_cancelling_twice() {
        let (mut editor, commands) = active_review();
        editor.refresh_mesh_snap();
        assert!(commands.is_empty() && editor.mesh_snap.owns_input());
        for panel in [Panel::Hierarchy, Panel::Inspector, Panel::Project, Panel::Console] {
            assert!(editor.can_leave_mesh_snap_for_panel(Command::Panel(panel)));
        }
        assert!(editor.can_leave_mesh_snap_for_panel(Command::Console));
        assert!(!editor.can_leave_mesh_snap_for_panel(Command::Panel(Panel::Scene)));
        assert!(!editor.can_leave_mesh_snap_for_panel(Command::Play));

        editor.panel = Panel::Inspector;
        editor.mesh_snap_sample((0.3, 0.7), true);
        editor.refresh_mesh_snap();
        assert!(!editor.mesh_snap.owns_input());
        let (Operation::Objects(args), _) = commands.try_recv().unwrap() else {
            panic!("Expected a Unity object request");
        };
        assert_eq!(args["action"], "cancel");
        assert_eq!(args["gesture"], "gesture");
        assert!(commands.is_empty());
    }

    #[test]
    fn console_refresh_waits_for_snap_cancel_and_respects_current_focus() {
        for still_in_console in [true, false] {
            let (mut editor, commands) = active_review();
            let gesture = editor.mesh_snap.gesture.as_mut().unwrap();
            gesture.step = Step::ReadingTarget;
            editor.busy = true;
            editor.panel = Panel::Console;
            editor.mesh_snap.console_after_cancel = true;

            editor.refresh_mesh_snap();
            editor.refresh_console_after_mesh_snap();
            assert!(commands.is_empty());
            editor.received(Reply::Result(
                Operation::Objects(json!({"action":"snapQuery"})),
                Ok(json!({})),
                Instant::now(),
            ));
            let (cancel, start) = commands.try_recv().unwrap();
            assert!(matches!(&cancel, Operation::Objects(args) if args["action"] == "cancel"));
            assert!(commands.is_empty());

            if !still_in_console {
                editor.panel = Panel::Project;
            }
            editor.received(Reply::Result(cancel, Ok(json!({})), start));
            if still_in_console {
                assert!(matches!(commands.try_recv().unwrap().0, Operation::Console));
            }
            assert!(commands.is_empty());
            assert!(!editor.mesh_snap.console_after_cancel);
        }
    }

    #[test]
    fn scene_identity_change_while_query_is_pending_cancels_after_its_receipt() {
        let (mut editor, commands) = active_review();
        editor.mesh_snap.gesture.as_mut().unwrap().step = Step::ReadingTarget;
        editor.busy = true;
        editor.state["selection"]["scene"] = json!("Assets/Other.unity");
        editor.refresh_mesh_snap();
        assert!(editor.mesh_snap.gesture.as_ref().unwrap().cancelled);
        assert!(commands.is_empty());

        editor.busy = false;
        editor.mesh_snap_receipt(&json!({"action": "snapQuery"}), Some(&json!({})));
        let (Operation::Objects(args), _) = commands.try_recv().unwrap() else {
            panic!("Expected a Unity object request");
        };
        assert_eq!(args["action"], "cancel");
        assert_eq!(args["gesture"], "gesture");
        assert!(commands.is_empty() && !editor.mesh_snap.owns_input());
    }

    #[test]
    fn a_free_vertex_begin_requires_its_own_acknowledgement() {
        let (mut editor, commands) = active_review();
        let g = editor.mesh_snap.gesture.as_mut().unwrap();
        g.step = Step::Beginning;
        g.destination = Destination::Vertex;
        g.constraint = Constraint::FreeVertex;
        editor.mesh_snap_receipt(
            &json!({"action": "begin", "snapEdit": 1, "snapFree": 1}),
            Some(&json!({"snapEdit": 1, "gesture": "new-gesture"})),
        );
        let (Operation::Objects(args), _) = commands.try_recv().unwrap() else {
            panic!("Expected lease cancellation");
        };
        assert_eq!(args["action"], "cancel");
        assert_eq!(args["gesture"], "new-gesture");
        assert!(commands.is_empty() && !editor.mesh_snap.owns_input());
    }

    #[test]
    fn releasing_v_before_unity_confirms_the_source_cannot_write() {
        let (mut editor, commands) = active_review();
        let g = editor.mesh_snap.gesture.as_mut().unwrap();
        g.pointer = Some(SnapPointer { down: (0.4, 0.3), trigger: PointerTrigger::HeldVertex });
        g.step = Step::ReadingSource;
        editor.busy = true;
        editor.vertex_held = true;
        editor.release_vertex_key();
        assert!(!editor.vertex_held);
        assert!(editor.snap_pointer_end(Some((0.7, 0.4))));
        assert!(commands.is_empty());
        editor.busy = false;
        editor.mesh_snap_receipt(
            &json!({"action":"snapQuery"}),
            Some(&json!({"snap":{"hit":true}})),
        );
        let (Operation::Objects(args), _) = commands.try_recv().unwrap() else {
            panic!("Expected a Unity object request");
        };
        assert_eq!(args["action"], "cancel");
        assert!(commands.is_empty() && !editor.mesh_snap.owns_input());
    }

    #[test]
    fn releasing_v_does_not_end_a_latched_drag_but_an_outside_release_does() {
        let (mut editor, commands) = active_review();
        let g = editor.mesh_snap.gesture.as_mut().unwrap();
        g.pointer = Some(SnapPointer { down: (0.4, 0.3), trigger: PointerTrigger::LatchedVertex });
        editor.release_vertex_key();
        assert!(editor.mesh_snap.owns_input() && commands.is_empty());
        assert!(editor.snap_pointer_end(None));
        let (Operation::Objects(args), _) = commands.try_recv().unwrap() else {
            panic!("Expected a Unity object request");
        };
        assert_eq!(args["action"], "cancel");
        assert!(commands.is_empty() && !editor.mesh_snap.owns_input());
    }

    #[test]
    fn releasing_the_surface_chord_cancels_an_unsent_release() {
        let (mut editor, commands) = active_review();
        let gesture = editor.mesh_snap.gesture.as_mut().unwrap();
        gesture.destination = Destination::Surface;
        gesture.constraint = Constraint::FreeSurface;
        gesture.pointer = Some(SnapPointer { down: (0.4, 0.3), trigger: PointerTrigger::SurfaceChord });
        let chord = gpui::Modifiers {
            shift: true,
            platform: cfg!(target_os = "macos"),
            control: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        assert!(!editor.surface_modifiers_changed(chord));
        assert!(commands.is_empty());
        assert!(editor.surface_modifiers_changed(Default::default()));
        let (Operation::Objects(args), _) = commands.try_recv().unwrap() else {
            panic!("Expected a Unity cancellation");
        };
        assert_eq!(args["action"], "cancel");
        assert!(!editor.snap_pointer_end(Some((0.7, 0.4))));
        assert!(commands.is_empty());
    }

    #[test]
    fn waiting_for_a_sent_release_never_sends_a_cancel() {
        let (mut editor, commands) = active_review();
        editor.mesh_snap.gesture.as_mut().unwrap().step = Step::Applying;
        assert!(!editor.can_leave_mesh_snap_for_panel(Command::Panel(Panel::Project)));
        editor.state["playing"] = json!(true);
        editor.refresh_mesh_snap();
        assert!(commands.is_empty() && editor.mesh_snap.owns_input());
        editor.mesh_snap_receipt(&json!({"action": "snapCommit"}), Some(&json!({})));
        assert!(commands.is_empty() && !editor.mesh_snap.owns_input());
    }
}
