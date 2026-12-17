//! Native text fields stage a shot-local key, duplicate or path edit. The graph reads
//! their valid values directly. Only Apply goes through the cutscene planner.
mod retime;
use super::*;
use crate::widgets::InputEvent;
use gpui::{AnyWindowHandle, App, Window};

const LABELS: [(&str, u32); 4] = [
    ("Time (s)", TEXT),
    ("X", 0xff928c),
    ("Y", 0x74deb8),
    ("Z", 0x8eb8ff),
];
const NEIGHBOR: &str = "Keep at least 1 ms between adjacent keys.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Entry {
    Key,
    Duplicate,
    Retime,
}

// Applies must target the scope the user actually saw, including a second
// click queued before a mode toggle has been repainted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Key,
    WholePath,
    Proportional,
    ByDistance,
}

pub(super) struct Form {
    pub(super) fields: [Entity<TextInput>; 4],
    document: Arc<Revision>,
    selected: usize,
    original: CameraKey,
    pub(super) duplicate: bool,
    timing: Option<retime::Timing>,
    pub(super) whole_path: bool,
    window: AnyWindowHandle,
}

fn number(label: &str, text: &str) -> Result<f64> {
    let text = text.trim();
    ensure!(text.len() <= 64, "{label} is too long.");
    let value = text
        .parse::<f64>()
        .map_err(|_| anyhow::anyhow!("Enter a number for {label}."))?;
    ensure!(value.is_finite(), "Enter a finite number for {label}.");
    Ok(value)
}

pub(super) fn display(value: f64) -> String {
    let decimal = value.to_string();
    if decimal.len() > 22 {
        format!("{value:e}")
    } else {
        decimal
    }
}

pub(super) struct Preview {
    pub frame: Frame,
    // None preserves the current plan, including procedural blend motion.
    pub projected: Option<Vec<CameraKey>>,
}

impl Session {
    pub(super) fn preview_exact(&self, key: CameraKey) -> Result<Preview> {
        let mut frame = self.frame.clone();
        let changed = frame.keys[frame.selected] != key;
        frame.cursor = key.t;
        frame.keys[frame.selected] = key;
        frame.custom |= changed;
        let projected = changed
            .then(|| {
                self.original.shots[self.index].project_camera_keys(&frame.keys, self.duration)
            })
            .transpose()?;
        Ok(Preview { frame, projected })
    }

    pub(super) fn validate_exact(&self, time: f64, offset: [f64; 3]) -> Result<CameraKey> {
        self.validate_position(time, offset, false)
    }

    fn validate_position(&self, time: f64, offset: [f64; 3], duplicate: bool) -> Result<CameraKey> {
        ensure!(
            time.is_finite() && (0.0..=self.duration).contains(&time),
            "Time must be between 0 and {} seconds.",
            self.duration
        );
        let keys = &self.frame.keys;
        let i = if duplicate {
            ensure!(keys.len() < MAX_CAMERA_KEYS, "Camera key limit reached.");
            keys.partition_point(|k| k.t < time)
        } else {
            self.frame.selected
        };
        let after =
            |a: f64, b: f64| b - a >= 0.001 - 1e-12 && (b * 1000.).round() > (a * 1000.).round();
        ensure!(i == 0 || after(keys[i - 1].t, time), NEIGHBOR);
        ensure!(
            keys.get(if duplicate { i } else { i + 1 })
                .is_none_or(|next| after(time, next.t)),
            NEIGHBOR
        );
        self.check_position(offset)?;
        Ok(CameraKey { t: time, offset })
    }

    fn check_position(&self, offset: [f64; 3]) -> Result<()> {
        let limit = if self.original.shots[self.index].camera.space == "world" {
            1_000_000.
        } else {
            1_000.
        };
        ensure!(
            offset.iter().all(|v| v.is_finite())
                && offset.iter().map(|v| v * v).sum::<f64>() <= limit * limit,
            "Keep the position within {limit} units of the origin."
        );
        Ok(())
    }

    // Translate authored points, never the extra keys projected for Unity's
    // pre-roll or endpoint holds. Reject a conversion that would retime the
    // original procedural path (for example, an orbit through a blend).
    fn preview_path(&self, time: f64, offset: [f64; 3]) -> Result<Preview> {
        let f = &self.frame;
        ensure!(f.keys.len() >= 2, "Move the single key with Exact values.");
        let anchor = f
            .keys
            .get(f.selected)
            .ok_or_else(|| anyhow::anyhow!("Select a camera key first."))?;
        ensure!(
            anchor.t == time,
            "Whole path keeps timing. Reset time to {} s or switch to one key.",
            display(anchor.t)
        );
        let shot = &self.original.shots[self.index];
        ensure!(
            f.custom || shot.project_camera_keys(&f.keys, self.duration)? == shot.camera.keys,
            "This preset uses different blend timing. Customize one key before moving the path."
        );
        let mut frame = f.clone();
        if offset == anchor.offset {
            return Ok(Preview {
                frame,
                projected: None,
            });
        }
        let delta = difference(offset, anchor.offset);
        for (i, key) in frame.keys.iter_mut().enumerate() {
            if i == f.selected {
                // Keep the user's precise anchor even when x + (new - x)
                // would lose a very small entered value to cancellation.
                key.offset = offset;
            } else {
                for (v, change) in key.offset.iter_mut().zip(delta) {
                    if change != 0. {
                        *v += change;
                    }
                }
            }
            self.check_position(key.offset)
                .map_err(|e| anyhow::anyhow!("Key {} · {e}", i + 1))?;
        }
        frame.custom = true;
        let projected = shot.project_camera_keys(&frame.keys, self.duration)?;
        Ok(Preview {
            frame,
            projected: Some(projected),
        })
    }

    fn apply_path_preview(&mut self, preview: Preview) -> Result<Option<Arc<CutscenePlan>>> {
        // Zero movement must not materialize a preset or invalidate Redo.
        if preview.projected.is_none() {
            return Ok(None);
        }
        self.install(preview.frame, None)
    }

    // A deliberate playhead or cue selection is never shifted out of the way
    // of another key. When the source itself is under the playhead, suggest
    // the adjacent frame instead. Every suggestion is editable before Apply.
    fn duplicate_time(&self) -> f64 {
        let f = &self.frame;
        if f.cursor == f.keys[f.selected].t {
            for forward in [true, false] {
                if let Some(time) = panel::step_time(f.cursor, self.duration, forward) {
                    if f.free(time, false) {
                        return time;
                    }
                }
            }
        }
        f.cursor
    }

    pub(super) fn preview_duplicate(&self, time: f64, offset: [f64; 3]) -> Result<Preview> {
        let key = self.validate_position(time, offset, true)?;
        let mut frame = self.frame.clone();
        let index = frame.keys.partition_point(|k| k.t < key.t);
        frame.keys.insert(index, key);
        frame.select(index)?;
        frame.custom = true;
        // This also checks quantized Unity times and any blend boundary holds.
        let projected =
            self.original.shots[self.index].project_camera_keys(&frame.keys, self.duration)?;
        Ok(Preview {
            frame,
            projected: Some(projected),
        })
    }
}

fn difference(to: [f64; 3], from: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| to[i] - from[i])
}

impl Form {
    fn scope(&self) -> Scope {
        match &self.timing {
            Some(t) if t.by_distance => Scope::ByDistance,
            Some(_) => Scope::Proportional,
            None if self.whole_path => Scope::WholePath,
            None => Scope::Key,
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn distance_readout(&self, p: Option<&Preview>) -> Option<(bool, Option<String>)> {
        let timing = self.timing.as_ref()?;
        let label = p.filter(|_| timing.by_distance).map(|p| timing.summary(p));
        Some((timing.by_distance, label))
    }

    pub(super) fn retiming(&self) -> bool {
        self.timing.is_some()
    }

    pub(super) fn can_apply(stale: bool, marked: bool, error: Option<&str>) -> bool {
        !stale && !marked && error.is_none()
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.fields.iter().any(|f| f.read(cx).composition_pending())
    }

    pub(super) fn preview(&self, c: &Session, cx: &App) -> Result<Preview> {
        ensure!(
            !self.composing(cx),
            "Finish composing text before applying."
        );
        ensure!(
            self.selected == c.frame.selected
                && c.frame.keys.get(self.selected) == Some(&self.original),
            "Selection changed. Cancel and reopen exact values."
        );
        if let Some(timing) = &self.timing {
            let start = number("Start", &self.fields[0].read(cx).text)?;
            let end = number("End", &self.fields[1].read(cx).text)?;
            return timing.preview(c, start, end);
        }
        let n = |i: usize| number(LABELS[i].0, &self.fields[i].read(cx).text);
        let (time, offset) = (n(0)?, [n(1)?, n(2)?, n(3)?]);
        if self.duplicate {
            c.preview_duplicate(time, offset)
        } else if self.whole_path {
            c.preview_path(time, offset)
        } else {
            c.preview_exact(c.validate_exact(time, offset)?)
        }
    }

    pub(super) fn error(&self, t: &Transport, c: &Session, cx: &App) -> Option<String> {
        if let Some(notice) = &t.notice {
            return Some(notice.clone());
        }
        if self.composing(cx) {
            return None;
        }
        self.preview(c, cx).err().map(|e| e.to_string())
    }
}

impl Transport {
    pub(in crate::app::cutscenes::transport::trim) fn exact_open(&self) -> bool {
        self.draft
            .as_ref()
            .and_then(Draft::camera)
            .is_some_and(|c| c.exact.is_some())
    }

    pub(in crate::app::cutscenes::transport::trim) fn exact_composing(&self, cx: &App) -> bool {
        self.draft
            .as_ref()
            .and_then(Draft::camera)
            .and_then(|c| c.exact.as_ref())
            .is_some_and(|f| f.composing(cx))
    }

    pub(in crate::app::cutscenes::transport::trim) fn close_exact(&mut self) {
        if let Some(Draft {
            edit: Edit::Camera(c),
            stale,
        }) = &mut self.draft
        {
            c.exact = None;
            c.revision = Arc::new(());
            if !*stale {
                self.notice = None;
            }
        }
    }

    pub(super) fn exact_button(
        &self,
        c: &Session,
        enabled: bool,
        entry: Entry,
        cx: &Context<StudioApp>,
    ) -> impl IntoElement {
        let ticket = c.revision.clone();
        let (id, label, slot, help) = if entry == Entry::Retime {
            (
                "camera-retime",
                "Retime…",
                None,
                if c.frame.keys.len() < 2 {
                    "Retime needs at least two keys."
                } else {
                    "Fit between two shot times. Keep timing ratios or space linear keys by distance. XYZ and cues stay fixed."
                },
            )
        } else if entry == Entry::Duplicate {
            (
                "camera-duplicate",
                "Duplicate…",
                Some(6),
                if c.frame.keys.len() >= MAX_CAMERA_KEYS {
                    "Camera key limit reached."
                } else {
                    "Preview a copy of the selected XYZ at the playhead or enter a new time. No existing key is replaced."
                },
            )
        } else {
            (
                "camera-exact",
                "Exact values",
                Some(0),
                "Edit the selected key, or move the whole path from this key",
            )
        };
        #[cfg(debug_assertions)]
        let slot = if entry == Entry::Retime
            && matches!(
                std::env::var("MAGS_CAMERA_EXACT").as_deref(),
                Ok("retime" | "distance")
            ) {
            // Only the disconnected timing replays mount the Retime target here.
            Some(4)
        } else {
            slot
        };
        button(id, label, ACCENT)
            .tooltip(crate::app::perf::tip(help))
            .relative()
            .when_some(slot, |b, slot| b.child(self.target(slot)))
            .when(enabled, |b| {
                b.on_click(
                    cx.listener(move |s, _, w, cx| s.open_camera_values(&ticket, entry, w, cx)),
                )
            })
            .when(!enabled, |b| b.opacity(0.45).cursor_default())
    }

    pub(super) fn exact_fields(
        &self,
        c: &Session,
        form: &Form,
        preview: Option<&Preview>,
        stale: bool,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let error = form.error(self, c, cx);
        let marked = form.composing(cx);
        let retiming = form.retiming();
        let changed = preview.is_some_and(|p| p.projected.is_some());
        let can_apply = Form::can_apply(stale, marked, error.as_deref()) && (!retiming || changed);
        let mut fields = div().flex().flex_col().gap_1();
        let timing_labels = [("Start (s)", TEXT), ("End (s)", TEXT)];
        let labels = if retiming {
            &timing_labels[..]
        } else {
            &LABELS[..]
        };
        for pair in 0..labels.len() / 2 {
            let mut row = div().flex().items_center().gap_2().flex_wrap();
            for i in 2 * pair..2 * pair + 2 {
                row = row.child(
                    div()
                        .flex_1()
                        .min_w(px(144.))
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .w(px(48.))
                                .flex_none()
                                .text_color(rgb(labels[i].1))
                                .child(labels[i].0),
                        )
                        .child(div().flex_1().min_w_0().child(form.fields[i].clone())),
                );
            }
            fields = fields.child(row);
        }
        let scope = form.whole_path;
        let painted_scope = form.scope();
        let mut header = div().flex().gap_2().items_center().flex_wrap().child(
            div()
                .text_color(rgb(TEXT))
                .child(if let Some(timing) = &form.timing {
                    let (start, end) = timing.bounds();
                    format!(
                        "Retime {} keys   ·   Was {}–{} s   ·   Shot 0–{} s",
                        c.frame.keys.len(),
                        display(start),
                        display(end),
                        display(c.duration)
                    )
                } else if form.duplicate {
                    format!(
                        "Copy key {} at {} s   ·   New time from shot start",
                        form.selected + 1,
                        display(form.original.t)
                    )
                } else if scope {
                    format!(
                        "Anchor {} / {}   ·   Fixed time {} s",
                        form.selected + 1,
                        c.frame.keys.len(),
                        display(form.original.t)
                    )
                } else {
                    format!(
                        "Exact values   ·   Key {} / {}   ·   Shot time",
                        form.selected + 1,
                        c.frame.keys.len()
                    )
                }),
        );
        if !form.duplicate && c.frame.keys.len() > 1 {
            let ticket = c.revision.clone();
            let (id, label, active, available, hint) = if let Some(timing) = &form.timing {
                let issue = timing.distances().err();
                (
                    "camera-by-distance",
                    if timing.by_distance { "✓ By distance" } else { "By distance" },
                    timing.by_distance,
                    issue.is_none(),
                    issue.map(|e| e.to_string()).unwrap_or_else(||
                        "Space interior times by 3D distance. Keep XYZ and cues fixed. Click again for the original timing ratios.".to_owned()
                    ),
                )
            } else {
                (
                    "camera-whole-path",
                    if scope { "✓ Whole path" } else { "Whole path" },
                    scope,
                    true,
                    "Move all keys from this anchor without changing times. Click again for one key.".to_owned(),
                )
            };
            let enabled = !stale && !marked && available;
            header = header.child(
                button(id, label, if active { ACCENT } else { MUTED })
                    .relative()
                    .child(self.target(6))
                    .tooltip(crate::app::perf::tip(hint))
                    .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.switch_camera_scope(&ticket, painted_scope, w, cx)
                        }))
                    })
                    .when(!enabled, |b| b.opacity(0.45).cursor_default()),
            );
        }
        let mut footer = div().flex().gap_2().items_center().flex_wrap().child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(if error.is_some() { WARN } else { MUTED }))
                .child(error.unwrap_or_else(|| {
                    if marked {
                        "Finish composing to preview.".into()
                    } else if let Some(timing) = &form.timing {
                        match preview.filter(|_| changed || timing.by_distance) {
                            Some(p) => timing.summary(p),
                            None => {
                                "Change the start or end to preview. Cues stay in place.".into()
                            }
                        }
                    } else if scope {
                        let Some(p) = preview.filter(|p| p.projected.is_some()) else {
                            return "Set anchor XYZ to move all keys.".into();
                        };
                        let [x, y, z] =
                            difference(p.frame.keys[form.selected].offset, form.original.offset);
                        let concise = |v: f64| {
                            if v == 0. {
                                "0".into()
                            } else if v.abs() < 0.001 {
                                format!("{v:+.2e}")
                            } else {
                                format!("{v:+.4}")
                            }
                        };
                        format!(
                            "{} keys  ·  Δ X {}   Y {}   Z {}",
                            c.frame.keys.len(),
                            concise(x),
                            concise(y),
                            concise(z)
                        )
                    } else {
                        "Apply updates this draft only.".into()
                    }
                })),
        );
        for (apply, id, label, slot) in [
            (false, "cancel-camera-values", "Cancel", 2),
            (
                true,
                "apply-camera-values",
                if retiming {
                    "Apply timing"
                } else if form.duplicate {
                    "Add copy"
                } else if scope {
                    "Apply path"
                } else {
                    "Apply"
                },
                1,
            ),
        ] {
            let ticket = c.revision.clone();
            let enabled = !apply || can_apply;
            footer = footer.child(
                button(id, label, if apply { ACCENT } else { MUTED })
                    .relative()
                    .child(self.target(slot))
                    // GPUI otherwise moves focus to the surrounding pane on mouse-down,
                    // before the click can reject an invalid key or detect a stale script.
                    // A successful submission moves focus explicitly after closing.
                    .when(apply, |b| {
                        b.on_mouse_down(gpui::MouseButton::Left, move |_, w, cx| {
                            w.prevent_default();
                            if !enabled {
                                cx.stop_propagation();
                            }
                        })
                    })
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            if !apply || s.camera_values_scope() == Some(painted_scope) {
                                s.finish_camera_values(&ticket, apply, w, cx)
                            }
                        }))
                    })
                    .when(!enabled, |b| b.opacity(0.45).cursor_default()),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .child(fields)
            .child(footer)
    }
}

impl StudioApp {
    fn accepts_camera_values(&self, ticket: &Arc<()>) -> bool {
        let ui = &self.cutscene_ui;
        self.tab == crate::app::Tab::Cutscenes
            && self.editor_visible()
            && !self.palette_open
            && ui.busy.is_none()
            && ui.loaded_root == self.output_root()
            && ui.same_engine(self.backend.studio().as_ref())
            && ui.transport.current_camera(ticket)
    }

    fn open_camera_values(
        &mut self,
        ticket: &Arc<()>,
        entry: Entry,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_camera_values(ticket) {
            return;
        }
        let ui = &mut self.cutscene_ui;
        let Some(document) = ui.revision.clone().filter(|r| ui.current(r)) else {
            return;
        };
        let t = &mut ui.transport;
        let Some(Draft {
            edit: Edit::Camera(c),
            stale,
        }) = &mut t.draft
        else {
            return;
        };
        let duplicate = entry == Entry::Duplicate;
        if c.exact.is_some()
            || c.drag.is_some()
            || (entry == Entry::Retime && c.frame.keys.len() < 2)
            || c.review.is_some()
            || *stale
            || (duplicate && c.frame.keys.len() >= MAX_CAMERA_KEYS)
        {
            return;
        }
        if document.bytes != c.base || !document.matches_disk() {
            *stale = true;
            t.notice = Some(STALE.into());
            cx.notify();
            return;
        }
        c.revision = Arc::new(());
        let original = c.frame.keys[c.frame.selected].clone();
        let [x, y, z] = original.offset;
        let time = if duplicate {
            c.duplicate_time()
        } else {
            original.t
        };
        let timing = (entry == Entry::Retime).then(|| retime::Timing::capture(c));
        let values = if let Some(range) = &timing {
            let (start, end) = range.bounds();
            [start, end, 0., 0.]
        } else {
            [time, x, y, z]
        };
        let fields = values.map(|value| {
            let field = cx.new(|cx| {
                let mut input = TextInput::new(cx, "Number", false);
                input.edit_selected_text(display(value));
                input
            });
            let expected = c.revision.clone();
            cx.subscribe_in(&field, w, move |s, field, ev: &InputEvent, w, cx| {
                if !field.read(cx).focus_handle().is_focused(w)
                    || field.read(cx).composition_pending()
                {
                    return;
                }
                match ev {
                    InputEvent::Submit(_) => s.finish_camera_values(&expected, true, w, cx),
                    InputEvent::Cancel => s.finish_camera_values(&expected, false, w, cx),
                    _ => {}
                }
            })
            .detach();
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            field
        });
        w.focus(&fields[0].read(cx).focus_handle(), cx);
        c.exact = Some(Form {
            fields,
            document,
            selected: c.frame.selected,
            original,
            duplicate,
            timing,
            whole_path: false,
            window: w.window_handle(),
        });
        t.notice = None;
        cx.notify();
    }

    fn camera_values_scope(&self) -> Option<Scope> {
        self.cutscene_ui
            .transport
            .draft
            .as_ref()?
            .camera()?
            .exact
            .as_ref()
            .map(Form::scope)
    }

    fn switch_camera_scope(
        &mut self,
        ticket: &Arc<()>,
        expected: Scope,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_camera_values(ticket) || self.camera_values_scope() != Some(expected) {
            return;
        }
        let ui = &mut self.cutscene_ui;
        let Some(document) = ui.revision.clone().filter(|r| ui.current(r)) else {
            return;
        };
        let t = &mut ui.transport;
        let Some(Draft {
            edit: Edit::Camera(c),
            stale,
        }) = &mut t.draft
        else {
            return;
        };
        let Some(form) = c.exact.as_ref() else { return };
        if form.window != w.window_handle()
            || form.duplicate
            || form
                .timing
                .as_ref()
                .is_some_and(|t| t.check_source(c).is_err() || t.distances().is_err())
            || form.composing(cx)
            || form.selected != c.frame.selected
            || c.frame.keys.len() < 2
            || c.frame.keys.get(form.selected) != Some(&form.original)
            || !Arc::ptr_eq(&document, &form.document)
        {
            return;
        }
        if *stale || document.bytes != c.base || !document.matches_disk() {
            *stale = true;
            t.notice = Some(STALE.into());
        } else {
            // Keep the text entities, IME subscriptions and their revision ticket.
            let Some(form) = c.exact.as_mut() else { return };
            if let Some(timing) = &mut form.timing {
                timing.by_distance = expected == Scope::Proportional;
            } else {
                form.whole_path = expected == Scope::Key;
            }
            t.notice = None;
        }
        cx.notify();
    }

    fn finish_camera_values(
        &mut self,
        ticket: &Arc<()>,
        apply: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_camera_values(ticket) {
            return;
        }
        let ui = &mut self.cutscene_ui;
        let Some(form) = ui
            .transport
            .draft
            .as_ref()
            .and_then(Draft::camera)
            .and_then(|c| c.exact.as_ref())
        else {
            return;
        };
        if apply {
            if form.window != w.window_handle() || form.composing(cx) {
                return;
            }
            let document = form.document.clone();
            let current = ui.current(&document);
            let t = &mut ui.transport;
            let Some(Draft {
                edit: Edit::Camera(c),
                stale,
            }) = &mut t.draft
            else {
                return;
            };
            let Some((_, rel, plan)) = &mut t.source else {
                return;
            };
            if *stale || document.bytes != c.base || !document.matches_disk() {
                *stale = true;
                t.notice = Some(STALE.into());
                cx.notify();
                return;
            }
            if !current || *rel != document.rel {
                t.notice = Some("Project changed. Cancel and reopen exact values.".into());
                cx.notify();
                return;
            }
            let Some(form) = &c.exact else { return };
            let Ok(preview) = form.preview(c, cx) else {
                cx.notify();
                return;
            };
            if form.retiming() && preview.projected.is_none() {
                // Return submits focused text too. Match the disabled button.
                return;
            }
            let result = if form.whole_path || form.retiming() {
                c.apply_path_preview(preview)
            } else if form.duplicate {
                c.install(preview.frame, None)
            } else {
                let key = &preview.frame.keys[preview.frame.selected];
                c.apply(Action::Exact(key.t, key.offset))
            };
            match result {
                Ok(Some(updated)) => *plan = updated,
                Ok(None) => {}
                Err(e) => {
                    t.notice = Some(e.to_string());
                    cx.notify();
                    return;
                }
            }
        }
        ui.transport.close_exact();
        w.focus(&self.focus, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_composing_or_stale_forms_cannot_enable_apply() {
        assert!(Form::can_apply(false, false, None));
        assert!(!Form::can_apply(false, false, Some(NEIGHBOR)));
        assert!(!Form::can_apply(false, true, None));
        assert!(!Form::can_apply(true, false, None));
        assert!(!Form::can_apply(true, false, Some(STALE)));
    }

    #[test]
    fn decimal_input_is_finite_bounded_and_round_trips_every_displayed_key() {
        for bad in ["", " ", "NaN", "Inf", "-Inf", "1e400", "1,2", "1.0 s", "\0"] {
            assert!(number("X", bad).is_err(), "{bad:?}");
        }
        assert!(number("X", &"0".repeat(65)).is_err());
        assert_eq!(number("Time", " 1.375 ").unwrap(), 1.375);
        assert_eq!(number("X", "-3.125").unwrap(), -3.125);
        for value in [
            0.,
            -0.,
            1.2 + 1. / RATE,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            -1e-200,
            1_000_000.,
        ] {
            let text = display(value);
            assert!(text.len() <= 64);
            assert_eq!(number("Y", &text).unwrap().to_bits(), value.to_bits());
        }
    }
}

#[cfg(test)]
mod duplicate_tests;

#[cfg(test)]
mod path_tests;
