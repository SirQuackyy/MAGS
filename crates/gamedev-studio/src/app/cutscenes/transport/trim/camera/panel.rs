//! One ruler and three aligned, independently scaled position channels.
mod compare;
use super::*;
use crate::app::{editor::shortcuts::label, perf::tip};
use gpui::PathBuilder;

const AXES: [(&str, u32); 3] = [("X", 0xff928c), ("Y", 0x74deb8), ("Z", 0x8eb8ff)];
const INSET: f32 = 6.;
const RULER: f32 = 20.;
const ROW: f32 = 36.;
const HEIGHT: f32 = ROW * 3. + RULER;

fn key_x(t: f64, duration: f64, width: f32) -> f32 {
    INSET + (t / duration).clamp(0., 1.) as f32 * (width - INSET * 2.)
}

// The camera editor uses a shot-local grid. Preserve a cue's subframe time
// until the user steps, then land on the adjacent boundary in that direction.
fn frame_position(time: f64) -> f64 {
    let frame = time * RATE;
    if (frame - frame.round()).abs() <= 4. * f64::EPSILON * frame.max(1.) {
        frame.round()
    } else {
        frame
    }
}

pub(super) fn step_time(time: f64, duration: f64, forward: bool) -> Option<f64> {
    if !duration.is_finite() || !(0.0..=duration).contains(&time) {
        return None;
    }
    let frame = frame_position(time);
    let next = if forward {
        (frame.floor() + 1.) / RATE
    } else {
        (frame.ceil() - 1.) / RATE
    };
    // The exact authored endpoint is editable even on a partial final frame.
    let next = next.clamp(0., duration);
    (next != time).then_some(next)
}

pub(super) fn frame_badge(time: f64) -> String {
    let frame = frame_position(time);
    let suffix = if frame.fract() == 0. { "" } else { "+" };
    format!("F {}{suffix}", frame.floor() as u64)
}

// Unlike equal tenths of a shot, these ticks coincide with the positions
// reached by stepping. Keep enough space for cue ticks in small docks.
pub(super) fn ruler_ticks(duration: f64, width: f32) -> impl Iterator<Item = (f64, bool)> {
    let pixels = f64::from((width - INSET * 2.).max(1.));
    let frames = (duration * RATE).clamp(0., cutscene::MAX_SHOT_S * RATE);
    let min_step = frames / (pixels / 12.).clamp(1., 64.);
    let stride = [
        1, 2, 3, 5, 10, 15, 30, 60, 90, 150, 300, 600, 900, 1800, 3600,
    ]
    .into_iter()
    .find(|&n| f64::from(n) >= min_step)
    .unwrap_or(3600);
    (0..=64)
        .map(move |i| (f64::from(i * stride) / RATE, i % 5 == 0))
        .take_while(move |&(time, _)| time == 0. || (duration - time) * pixels >= 6. * duration)
        .chain(std::iter::once((duration, true)))
}

// Paint and hit testing must share each channel's independent value range.
// Distinct times can project onto the same horizontal pixel on a long shot.
fn channel_y(frame: &Frame, axis: usize, changes: &[compare::Change]) -> impl Fn(f64) -> f32 {
    scaled_y(frame, axis, changes, &[])
}

fn scaled_y(
    frame: &Frame,
    axis: usize,
    changes: &[compare::Change],
    origins: &[CameraKey],
) -> impl Fn(f64) -> f32 {
    let (lo, hi) = frame
        .keys
        .iter()
        .chain(changes.iter().flat_map(|m| [&m.script, &m.unity]))
        .chain(origins)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), key| {
            (lo.min(key.offset[axis]), hi.max(key.offset[axis]))
        });
    let middle = RULER + ROW * (axis as f32 + 0.5);
    move |value| middle - (((value - (hi + lo) / 2.) / (hi - lo).max(0.001)) as f32) * (ROW - 14.)
}

#[cfg(test)]
#[test]
fn overlay_keeps_old_and_moved_path_in_view_on_one_scale() {
    let before = vec![
        CameraKey {
            t: 0.,
            offset: [-12.; 3],
        },
        CameraKey {
            t: 1.,
            offset: [-8.; 3],
        },
    ];
    let mut moved = Frame {
        cue: None,
        ease_span: None,
        custom: true,
        selected: 0,
        cursor: 0.,
        imported: None,
        interpolation: CameraInterpolation::Linear,
        keys: before.clone(),
    };
    for k in &mut moved.keys {
        k.offset[1] += 32.;
    }
    let y = scaled_y(&moved, 1, &[], &before);
    assert!(y(-12.) > y(-8.) && y(-8.) > y(20.) && y(20.) > y(24.));
    assert!(y(-12.) < RULER + 2. * ROW && y(24.) > RULER + ROW);
    // Constant translation of a moving curve retains the shape.
    assert!(((y(-12.) - y(20.)) - (y(-8.) - y(24.))).abs() < 1e-4);
    let normal = channel_y(&moved, 0, &[]);
    let paired = scaled_y(&moved, 0, &[], &before);
    assert_eq!(normal(-12.), paired(-12.));
    assert_eq!(normal(-8.), paired(-8.));
}

pub(super) fn hit(frame: &Frame, duration: f64, x: f32, y: f32, width: f32) -> Option<Action> {
    if !width.is_finite()
        || width <= 2. * INSET
        || !duration.is_finite()
        || duration <= 0.
        || !(0.0..=width).contains(&x)
        || !(0.0..HEIGHT).contains(&y)
    {
        return None;
    }
    let scale = width - INSET * 2.;
    let t = f64::from(((x - INSET) / scale).clamp(0., 1.)) * duration;
    if y >= RULER {
        let axis = ((y - RULER) / ROW) as usize;
        let at_y = channel_y(frame, axis, &[]);
        let nearest = frame
            .keys
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let dx = x - key_x(k.t, duration, width);
                let dy = y - at_y(k.offset[axis]);
                (i, dx * dx + dy * dy)
            })
            .filter(|(_, distance)| *distance <= 6. * 6.)
            .min_by(|(_, left), (_, right)| left.total_cmp(right));
        if let Some((i, _)) = nearest {
            return Some(Action::Select(i));
        }
    }
    let cursor = if x >= width - INSET {
        duration
    } else {
        ((t * RATE).round() / RATE).min(duration)
    };
    Some(Action::Seek(cursor))
}

// Unity builds a float curve per axis. Boundary holds contribute real
// keyframes and therefore change the tangent mode of a moving two-key edit.
pub(super) fn interpolation(keys: &[CameraKey]) -> &'static str {
    if keys
        .windows(2)
        .all(|pair| pair[0].offset.map(|v| v as f32) == pair[1].offset.map(|v| v as f32))
    {
        "Unity holds position"
    } else if keys.len() == 2 {
        "Unity uses ease in/out"
    } else {
        "Unity uses clamped auto tangents"
    }
}

pub(super) fn guide(mode: CameraInterpolation, keys: &[CameraKey], unknown_curve: bool) -> String {
    if unknown_curve {
        // Legacy receipts and arbitrary artist tangents have no exact mode.
        let shape = match mode {
            CameraInterpolation::Auto => "Auto · linear guide",
            CameraInterpolation::Linear => "Linear",
            CameraInterpolation::Hold => "Hold",
        };
        return format!("Script guide · {shape} · Unity tangents are not imported");
    }
    match mode {
        CameraInterpolation::Auto => format!("Linear guide   ·   {}", interpolation(keys)),
        CameraInterpolation::Linear => "Linear   ·   Move at a constant rate between keys".into(),
        CameraInterpolation::Hold => "Hold   ·   Jump to each new position at its key".into(),
    }
}

impl Transport {
    pub(in crate::app::cutscenes::transport) fn camera_button(
        &self,
        cx: &mut Context<StudioApp>,
    ) -> impl IntoElement {
        let plan = self.source.as_ref().unwrap().2.clone();
        let index = self.camera_owner();
        let selected = self.key_lane.current();
        let locked = plan.shots[index].camera.follow;
        button(
            "camera-edit",
            if locked {
                "Tracking · Locked"
            } else if selected.is_some() {
                "Edit key"
            } else {
                "Camera keys"
            },
            if locked { MUTED } else { ACCENT },
        )
        .relative()
        .child(self.target(8))
        .when(locked, |b| b.opacity(0.7).cursor_default())
        .when(!locked, |b| {
            b.on_click(cx.listener(move |s, _, w, cx| {
                let t = &s.cutscene_ui.transport;
                if t.draft.is_some()
                    || t.mix.open
                    || t.camera_owner() != index
                    || t.key_lane.current() != selected
                    || !t
                        .source
                        .as_ref()
                        .is_some_and(|(_, _, p)| Arc::ptr_eq(p, &plan))
                {
                    return;
                }
                w.focus(&s.focus, cx);
                s.cue_action(Act::Camera, cx);
            }))
        })
    }

    pub(in crate::app::cutscenes::transport) fn camera_panel(
        &self,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        let draft = self.draft.as_ref()?;
        let c = draft.camera()?;
        let shot = &c.original.shots[c.index];
        let preview = c
            .exact
            .as_ref()
            .filter(|_| !draft.stale)
            .and_then(|form| form.preview(c, cx).ok());
        let drag = c.drag.as_ref().filter(|_| !draft.stale);
        let preview = preview
            .as_ref()
            .or_else(|| drag.and_then(|d| d.preview.as_ref()));
        let review = c.review.as_ref();
        let f = review
            .map(|r| &r.frame)
            .or_else(|| preview.map(|p| &p.frame))
            .unwrap_or(&c.frame);
        let planned = &self.source.as_ref()?.2.shots[c.index].camera.keys;
        let effective = preview
            .and_then(|p| p.projected.as_deref())
            .or_else(|| review.map(|r| r.projected.as_slice()))
            .unwrap_or(planned);
        let selected = &f.keys[f.selected];
        let cursor = f.sample(f.cursor);
        let dirty = c.modified(&c.frame);
        let editable = !draft.stale && c.exact.is_none() && review.is_none();
        let enabled = editable && drag.is_none();
        let has_points = review.is_some_and(|r| r.graph_keys().next().is_some());
        let inspect =
            has_points && !draft.stale && self.notice.as_deref() != Some(readback::CHANGED);
        let imported = f.imported.is_some();
        let control = |slot: usize, text: String, color, action: Act, active: bool| {
            let revision = c.revision.clone();
            button(("key-command", slot), text, color)
                .relative()
                .child(self.target(slot))
                .when(active, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        if !s.cutscene_ui.transport.current_camera(&revision) {
                            return;
                        }
                        if imported && matches!(action, Act::Command(Command::Save)) {
                            s.timeline_read_click(&revision, action, w, cx);
                        } else {
                            w.focus(&s.focus, cx);
                            s.cue_action(action, cx);
                        }
                    }))
                })
                .when(!active, |b| b.opacity(0.45).cursor_default())
        };
        let space = if shot.camera.space == "world" {
            "World position"
        } else {
            "Subject offset · X right, Y up, Z forward"
        };
        let unknown_curve = f
            .imported
            .as_ref()
            .is_some_and(|source| source.position_curve.interpolation().is_none());
        let partial = review.is_some_and(|r| r.partial());
        let curve_hint = if f.eased() {
            let t = f.cursor / c.duration;
            let distance = easing::ease(t);
            format!(
                "Auto · Ease in/out preview   ·   {:.1}% time   ·   {:.1}% travel",
                t * 100.,
                distance * 100.
            )
        } else if f.imported.as_ref().is_some_and(|source| {
            source
                .position_curve
                .interpolation()
                .is_some_and(|mode| mode != f.interpolation || source.keys != f.keys)
        }) {
            match f.interpolation {
                CameraInterpolation::Auto => "Script guide · Auto · Straight lines between keys",
                CameraInterpolation::Linear => "Script guide · Linear",
                CameraInterpolation::Hold => "Script guide · Hold until next key",
            }
            .to_owned()
        } else {
            guide(f.interpolation, effective, unknown_curve)
        };
        let mut motion = div().flex().items_center().min_w_0().gap_1();
        if let Some((i, times)) = f.interval().filter(|_| enabled) {
            motion = motion.child(div().flex_none().child(format!("{}→{}", i + 1, i + 2)));
            for (n, label) in ["¼", "½", "¾"].into_iter().enumerate() {
                let time = times[n];
                let [x, y, z] = f.sample(time);
                let revision = c.revision.clone();
                let current = (time - f.cursor).abs() < 1e-9;
                let probe = button(
                    ("camera-interval", n),
                    label,
                    if current { ACCENT } else { MUTED },
                );
                #[cfg(debug_assertions)]
                let probe = probe.when(
                    std::env::var("MAGS_CAMERA_CUES").as_deref() == Ok("easing"),
                    |b| {
                        // The timing editor is not mounted while the camera panel is open.
                        b.relative().child(self.target([1, 2, 7][n]))
                    },
                );
                motion = motion.child(
                    probe.flex_none()
                        .px(px(6.))
                        .py(px(0.))
                        .tooltip(tip(format!(
                            "Inspect {}% between keys {} and {} at {} s\nDraft preview · X {x:.3}   Y {y:.3}   Z {z:.3}",
                            25 * (n + 1), i + 1, i + 2, exact::display(time)
                        )))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.cutscene_ui.transport.current_camera(&revision) {
                                w.focus(&s.focus, cx);
                                s.cue_action(Act::Key(Action::Seek(time)), cx);
                            }
                        })),
                );
            }
        }
        motion = motion.child(
            div()
                .id("camera-curve-hint")
                .flex_1()
                .min_w_0()
                .truncate()
                .tooltip(tip(curve_hint.clone()))
                .child(curve_hint),
        );
        let drag_hint = drag.and_then(|d| d.hint(&c.frame.keys[c.frame.selected]));
        let subtitle = format!(
            "{}    ·    {}    ·    {:.3} s",
            shot.camera.preset.name(),
            space,
            c.duration
        );
        let row = || div().flex().items_center().flex_wrap().gap_1();
        let mut axis_labels = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w(px(52.))
            .text_xs()
            .child(
                div()
                    .id("camera-frame-counter")
                    .h(px(RULER))
                    .text_color(rgb(0xffcb75))
                    .tooltip(tip(format!(
                        "Shot frame at 30 fps, starting at 0. + means between frames.\n{} s after the cut. Blend pre-roll is excluded.",
                        exact::display(f.cursor)
                    )))
                    .child(frame_badge(f.cursor)),
            );
        let mut offsets = row();
        for (axis, (label, color)) in AXES.into_iter().enumerate() {
            axis_labels = axis_labels.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(ROW))
                    .text_color(rgb(color))
                    .child(format!("{label}  {:.3}", cursor[axis])),
            );
            offsets = offsets.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(control(
                        13 + axis * 2,
                        "−".into(),
                        color,
                        Act::Key(Action::Nudge(axis, false)),
                        enabled,
                    ))
                    .child(
                        div()
                            .text_color(rgb(color))
                            .child(format!("{label} {:.3}", selected.offset[axis])),
                    )
                    .child(control(
                        14 + axis * 2,
                        "+".into(),
                        color,
                        Act::Key(Action::Nudge(axis, true)),
                        enabled,
                    )),
            );
        }
        let can_shift = |right| enabled && c.shifted(right).is_some_and(|t| f.free(t, true));
        let mut modes = row().child("Position");
        for (slot, label, mode) in [
            (28, "Auto", CameraInterpolation::Auto),
            (29, "Linear", CameraInterpolation::Linear),
            (30, "Hold", CameraInterpolation::Hold),
        ] {
            let selected = f.interpolation == mode;
            modes = modes.child(
                control(
                    slot,
                    label.into(),
                    if selected { ACCENT } else { MUTED },
                    Act::Key(Action::Interpolation(mode)),
                    enabled,
                )
                .when(selected, |b| {
                    b.bg(rgb(0x254775))
                        .text_color(rgb(0xe0edff))
                        .cursor_default()
                }),
            );
        }
        modes = modes
            .child(self.exact_button(c, enabled && f.keys.len() > 1, exact::Entry::Retime, cx))
            .child(div().flex_1().min_w_0().truncate().child(format!(
                "{} clip keys   ·   30 fps   ·   Drag ↔ time or ↕ value",
                effective.len()
            )));
        let editing = row()
            .child(
                control(
                    9,
                    "Insert here".into(),
                    ACCENT,
                    Act::Key(Action::Insert),
                    enabled && c.shortcut(Command::InsertCameraKey).is_some(),
                )
                .tooltip(tip(label(Command::InsertCameraKey))),
            )
            .child(self.exact_button(
                c,
                enabled && f.keys.len() < MAX_CAMERA_KEYS,
                exact::Entry::Duplicate,
                cx,
            ))
            .child(
                control(
                    10,
                    "Move here".into(),
                    MUTED,
                    Act::Key(Action::Move),
                    enabled && c.shortcut(Command::MoveCameraKey).is_some(),
                )
                .tooltip(tip(label(Command::MoveCameraKey))),
            )
            .child(control(
                12,
                "Remove".into(),
                MUTED,
                Act::Key(Action::Remove),
                enabled && f.keys.len() > 1,
            ))
            .child(control(
                11,
                "Reset to preset".into(),
                MUTED,
                Act::Key(Action::Reset),
                enabled && f.custom,
            ))
            .child(div().flex_1())
            .child(self.exact_button(c, enabled, exact::Entry::Key, cx));
        let navigation = row()
            .child(control(
                22,
                format!("{} Prev", key(Command::Row(true))),
                MUTED,
                Act::Command(Command::Row(true)),
                enabled && f.selected > 0,
            ))
            .child(div().text_color(rgb(TEXT)).child(format!(
                "Key {} / {}   ·   {:.3} s",
                f.selected + 1,
                f.keys.len(),
                selected.t
            )))
            .child(control(
                23,
                format!("Next {}", key(Command::Row(false))),
                MUTED,
                Act::Command(Command::Row(false)),
                enabled && f.selected + 1 < f.keys.len(),
            ))
            .child(div().flex_1())
            .child(
                control(
                    24,
                    format!("{} −1f", key(Command::Branch(false))),
                    MUTED,
                    Act::Command(Command::Branch(false)),
                    can_shift(false),
                )
                .tooltip(tip("Move the selected key one frame earlier")),
            )
            .child(
                control(
                    25,
                    format!("+1f {}", key(Command::Branch(true))),
                    MUTED,
                    Act::Command(Command::Branch(true)),
                    can_shift(true),
                )
                .tooltip(tip("Move the selected key one frame later")),
            );
        offsets = offsets.child(div().flex_1()).child(control(
            21,
            format!("Step  {}", STEPS[c.step]),
            MUTED,
            Act::Key(Action::Step),
            enabled,
        ));
        let actions = row()
            .child(control(
                26,
                "Undo".into(),
                MUTED,
                Act::Command(Command::Undo),
                enabled && !c.undo.is_empty(),
            ))
            .child(control(
                27,
                "Redo".into(),
                MUTED,
                Act::Command(Command::Redo),
                enabled && !c.redo.is_empty(),
            ))
            .when(!dirty, |d| d.child(self.camera_read_button(c, enabled, cx)))
            .child(div().flex_1())
            .child(control(
                20,
                "Cancel".into(),
                MUTED,
                Act::Command(Command::Cancel),
                true,
            ))
            .child(control(
                19,
                if f.imported.is_some() {
                    "Recheck & save"
                } else {
                    "Save keys"
                }
                .into(),
                OK,
                Act::Command(Command::Save),
                enabled && dirty,
            ));
        let controls = if let Some(r) = review {
            self.camera_review_controls(c, r, draft.stale, cx)
        } else if let Some(form) = &c.exact {
            self.exact_fields(c, form, preview, draft.stale, cx)
        } else {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(modes)
                .child(editing)
                .child(navigation)
                .child(offsets)
                .when_some(self.notice.clone(), |d, msg| {
                    d.child(div().text_color(rgb(WARN)).child(msg))
                })
                .child(actions)
        };
        let seek = |forward: bool| {
            let time = step_time(f.cursor, c.duration, forward);
            let revision = c.revision.clone();
            let (id, caption) = if forward {
                ("camera-seek-next", "›")
            } else {
                ("camera-seek-prev", "‹")
            };
            let hint = label(Command::CameraFrame(forward));
            button(id, caption, MUTED)
                .flex_none()
                .py(px(2.))
                .tooltip(tip(format!(
                    "{hint}\nMove only the playhead, leaving the selected key in place."
                )))
                .when(time.is_none(), |b| b.opacity(0.45).cursor_default())
                .when_some(time, |b, time| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        if s.cutscene_ui.transport.current_camera(&revision) {
                            w.focus(&s.focus, cx);
                            s.cue_action(Act::Key(Action::Seek(time)), cx);
                        }
                    }))
                })
        };
        let mut playhead = row()
            .when(editable, |d| d.child(seek(false)))
            .child(
                div()
                    .text_color(rgb(TEXT))
                    .child(format!("Playhead   {:.3} s", f.cursor)),
            )
            .when(editable, |d| d.child(seek(true)));
        if editable && !c.cues.is_empty() {
            playhead = playhead.child(c.cue_strip(self, cx));
        } else {
            playhead = playhead.child(if inspect {
                "·  Click a change    □ Script   + Unity   ■ Draft"
            } else if partial {
                "·  Previewing included changes"
            } else if review.is_some() {
                "·  Previewing saved Unity keys"
            } else if c.exact.is_some() {
                if preview.is_some() {
                    if c.exact.as_ref().is_some_and(|form| form.retiming()) {
                        if preview.is_some_and(|p| p.projected.is_some()) {
                            "·  □ Before   ■ Retimed   ·   XYZ unchanged"
                        } else {
                            "·  Original timing   ·   XYZ and cues stay in place"
                        }
                    } else if c.exact.as_ref().is_some_and(|form| form.duplicate) {
                        "·  Previewing a new key"
                    } else if c.exact.as_ref().is_some_and(|form| form.whole_path) {
                        "·  □ Before   ■ Moved   ·   Times unchanged"
                    } else {
                        "·  Previewing entered values"
                    }
                } else {
                    "·  Showing draft position"
                }
            } else {
                "·  Drag a point ↔ time or ↕ value"
            });
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL))
                .text_xs()
                .text_color(rgb(MUTED))
                .child(
                    row()
                        .child(section("CAMERA KEYS"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(TEXT))
                                .child(shot.id.clone()),
                        )
                        .child(chip(
                            if drag_hint.is_some() {
                                "Drag preview"
                            } else if preview.is_some() {
                                "Key preview"
                            } else if partial {
                                "Draft preview"
                            } else if review.is_some() {
                                "Unity preview"
                            } else if f.imported.is_some() {
                                "Imported draft"
                            } else if dirty {
                                "Local draft"
                            } else if f.custom {
                                "Saved keys"
                            } else {
                                "Preset"
                            },
                            ACCENT,
                        )),
                )
                .child(subtitle)
                .child(playhead)
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(axis_labels)
                        .child(c.plot(f, editable, inspect, cx)),
                )
                .child(if let Some((hint, color)) = drag_hint {
                    div().text_color(rgb(color)).child(hint)
                } else {
                    motion
                })
                .child(controls),
        )
    }

    pub(super) fn current_camera(&self, revision: &Arc<()>) -> bool {
        self.draft
            .as_ref()
            .and_then(Draft::camera)
            .is_some_and(|c| Arc::ptr_eq(revision, &c.revision))
    }
}

impl Session {
    // Reserve the bottom of the ruler for cue ticks. Above them a click
    // still seeks on the original frame grid. Points in XYZ select keys.
    pub(super) fn ruler_action(&self, x: f32, y: f32, width: f32) -> Option<Action> {
        let regular = hit(&self.frame, self.duration, x, y, width)?;
        if (10.0..RULER).contains(&y) {
            let distance = |cue: &cues::Cue| (x - key_x(cue.local, self.duration, width)).abs();
            if let Some((i, cue)) = self
                .cues
                .iter()
                .enumerate()
                .filter(|(_, c)| distance(c) <= 4.)
                .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
            {
                let next = self
                    .current_cue()
                    .filter(|&at| self.cues[at].local == cue.local)
                    .map(|at| at + 1)
                    .filter(|&at| self.cues.get(at).is_some_and(|c| c.local == cue.local));
                return Some(Action::Cue(next.unwrap_or(i)));
            }
        }
        Some(regular)
    }

    #[cfg(debug_assertions)]
    pub(super) fn drag_lab_point(
        &self,
        axis: usize,
        index: usize,
    ) -> Option<(gpui::Point<Pixels>, f32)> {
        let b = self.ruler.get()?;
        let key = self.frame.keys.get(index)?;
        let width = f32::from(b.size.width);
        if axis >= 3 || width < 160. {
            return None;
        }
        let x = key_x(key.t, self.duration, width);
        let y = channel_y(&self.frame, axis, &[])(key.offset[axis]);
        if !matches!(hit(&self.frame, self.duration, x, y, width), Some(Action::Select(at)) if at == index)
        {
            return None;
        }
        Some((point(b.left() + px(x), b.top() + px(y)), width - 2. * INSET))
    }

    fn plot(
        &self,
        frame: &Frame,
        enabled: bool,
        inspect: bool,
        cx: &mut Context<StudioApp>,
    ) -> impl IntoElement {
        let duration = self.duration;
        let bounds = self.ruler.clone();
        let motion = self.ruler.clone();
        let release = self.ruler.clone();
        let outside = self.ruler.clone();
        #[cfg(debug_assertions)]
        let drag_paint = self.drag.as_ref().and_then(|d| {
            (d.preview.as_ref()?.frame.keys == frame.keys).then(|| d.painted.clone())
        });
        let origin = self
            .drag
            .as_ref()
            .and_then(|d| d.preview.as_ref())
            .map(|_| self.frame.keys[self.frame.selected].clone());
        // Auto-ranging just the translated keys makes an unchanged shape
        // look stationary. Compare both paths on the same scale while typing.
        let prior = self
            .exact
            .as_ref()
            .filter(|f| (f.whole_path || f.retiming()) && frame.keys != self.frame.keys)
            .map(|_| self.frame.clone());
        let changes = self.graph_changes();
        let pose = frame.sample(frame.cursor);
        let frame = frame.clone();
        let cues = self.cues.clone();
        let selected_cue = self.current_cue();
        let show_cues = enabled || self.exact.as_ref().is_some_and(|f| f.retiming());
        let revision = self.revision.clone();
        div()
            .id("camera-ruler")
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(HEIGHT))
            .rounded_sm()
            .bg(rgb(0x121925))
            .overflow_hidden()
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |b: Bounds<Pixels>, _, w, _| {
                        bounds.set(Some(b));
                        let width = f32::from(b.size.width);
                        if width <= INSET * 2. {
                            return;
                        }
                        let x = |t: f64| key_x(t, duration, width);
                        let at = |x: f32, y: f32| point(b.origin.x + px(x), b.origin.y + px(y));
                        let rect = |x: f32, y: f32, dx: f32, dy: f32, color| {
                            fill(Bounds::new(at(x, y), size(px(dx), px(dy))), rgb(color))
                        };
                        for (time, major) in ruler_ticks(duration, width) {
                            let x = x(time);
                            w.paint_quad(rect(
                                x,
                                if major { 4. } else { 10. },
                                1.,
                                if major { HEIGHT - 4. } else { 7. },
                                0x394760,
                            ));
                        }
                        for (axis, (_, color)) in AXES.into_iter().enumerate() {
                            let top = RULER + ROW * axis as f32;
                            let prior = prior.as_ref().filter(|old| {
                                old.keys
                                    .iter()
                                    .zip(&frame.keys)
                                    .any(|(a, b)| a.t != b.t || a.offset[axis] != b.offset[axis])
                            });
                            let origins =
                                prior.map_or(origin.as_slice(), |old| old.keys.as_slice());
                            let y = scaled_y(&frame, axis, &changes, origins);
                            w.paint_quad(rect(0., top, width, 1., 0x2c3647));
                            for (curve, tint, stroke) in prior
                                .into_iter()
                                .map(|old| (old, MUTED, 1.))
                                .chain(std::iter::once((&frame, color, 1.5)))
                            {
                                let mut path = PathBuilder::stroke(px(stroke));
                                path.move_to(at(x(0.), y(curve.keys[0].offset[axis])));
                                if curve.eased() {
                                    // Two zero endpoint slopes and a linear time coordinate.
                                    let first = y(curve.keys[0].offset[axis]);
                                    let last = y(curve.keys[1].offset[axis]);
                                    path.cubic_bezier_to(
                                        at(x(duration), last),
                                        at(x(duration / 3.), first),
                                        at(x(duration * 2. / 3.), last),
                                    );
                                } else {
                                    let mut previous = curve.keys[0].offset[axis];
                                    for k in &curve.keys {
                                        if curve.interpolation == CameraInterpolation::Hold {
                                            path.line_to(at(x(k.t), y(previous)));
                                        }
                                        previous = k.offset[axis];
                                        path.line_to(at(x(k.t), y(previous)));
                                    }
                                    path.line_to(at(x(duration), y(previous)));
                                }
                                if let Ok(path) = path.build() {
                                    w.paint_path(path, rgb(tint));
                                }
                            }
                            // The gold cursor marker is never a draggable key. Leave
                            // nearby key squares and comparison marks unobstructed.
                            let sx = x(frame.cursor);
                            if frame.keys.iter().all(|k| (x(k.t) - sx).abs() > 7.) {
                                w.paint_quad(rect(sx - 3., y(pose[axis]) - 3., 6., 6., 0x121925));
                                w.paint_quad(rect(sx - 2., y(pose[axis]) - 2., 4., 4., 0xffcb75));
                            }
                            // Rings mark script points and crosses mark saved Unity
                            // points. Never infer a Unity tangent between samples.
                            for m in &changes {
                                let sx = x(m.script.t);
                                let sy = y(m.script.offset[axis]);
                                for side in [-5., 4.] {
                                    w.paint_quad(rect(sx + side, sy - 5., 1., 10., MUTED));
                                    w.paint_quad(rect(sx - 5., sy + side, 10., 1., MUTED));
                                }
                                let ux = x(m.unity.t);
                                let uy = y(m.unity.offset[axis]);
                                w.paint_quad(rect(ux - 5.5, uy - 0.75, 11., 1.5, LILAC));
                                w.paint_quad(rect(ux - 0.75, uy - 5.5, 1.5, 11., LILAC));
                            }
                            for k in origins {
                                let sx = x(k.t);
                                let sy = y(k.offset[axis]);
                                for v in [-4., 3.] {
                                    w.paint_quad(rect(sx + v, sy - 4., 1., 8., MUTED));
                                    w.paint_quad(rect(sx - 4., sy + v, 8., 1., MUTED));
                                }
                            }
                            for (i, k) in frame.keys.iter().enumerate() {
                                let hot = i == frame.selected;
                                let r = if hot && changes.is_empty() {
                                    4.
                                } else if hot {
                                    3.25
                                } else {
                                    2.5
                                };
                                w.paint_quad(rect(
                                    x(k.t) - r,
                                    y(k.offset[axis]) - r,
                                    r * 2.,
                                    r * 2.,
                                    if hot { TEXT } else { color },
                                ));
                                if changes
                                    .binary_search_by_key(&i, |m| m.index)
                                    .is_ok_and(|pos| changes[pos].skipped)
                                {
                                    let radius = r - 1.25;
                                    w.paint_quad(rect(
                                        x(k.t) - radius,
                                        y(k.offset[axis]) - radius,
                                        radius * 2.,
                                        radius * 2.,
                                        0x121925,
                                    ));
                                }
                            }
                        }
                        if show_cues {
                            for cue in cues.iter() {
                                w.paint_quad(rect(x(cue.local) - 1.5, 11., 3., 7., cue.color));
                            }
                            if let Some(i) = selected_cue {
                                let cue = cues[i];
                                w.paint_quad(rect(x(cue.local) - 3., 10., 6., 9., cue.color));
                            }
                        }
                        let pos = x(frame.cursor);
                        w.paint_quad(rect(pos - 0.5, 4., 1., HEIGHT - 4., 0xffcb75));
                        w.paint_quad(rect(pos - 4., 2., 8., 5., 0xffcb75));
                        #[cfg(debug_assertions)]
                        if let Some(mark) = &drag_paint {
                            mark.set(true);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .when(enabled || inspect, |d| {
                d.cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, ev: &MouseDownEvent, w, cx| {
                            let t = &s.cutscene_ui.transport;
                            if !t.current_camera(&revision) {
                                return;
                            }
                            let Some(c) = t.draft.as_ref().and_then(Draft::camera) else {
                                return;
                            };
                            let Some(b) = c.ruler.get() else { return };
                            let x = (ev.position.x - b.origin.x).into();
                            let y = (ev.position.y - b.origin.y).into();
                            let width = b.size.width.into();
                            if inspect {
                                if let Some(index) = c.review_hit(x, y, width) {
                                    cx.stop_propagation();
                                    s.timeline_read_click(
                                        &revision,
                                        Act::CameraInspect(index),
                                        w,
                                        cx,
                                    );
                                }
                                return;
                            }
                            let Some(action) = c.ruler_action(x, y, width) else {
                                return;
                            };
                            w.focus(&s.focus, cx);
                            cx.stop_propagation();
                            s.cue_action(Act::Key(action), cx);
                            if let Action::Select(index) = action {
                                let axis = ((y - RULER) / ROW) as usize;
                                s.begin_key_drag(
                                    &revision,
                                    index,
                                    axis,
                                    width - 2. * INSET,
                                    ev.position,
                                    w,
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, w, cx| {
                        let held = ev.pressed_button == Some(MouseButton::Left);
                        s.drag_key(&motion, held.then_some(ev.position), false, w, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |s, ev: &MouseUpEvent, w, cx| {
                            s.drag_key(&release, Some(ev.position), true, w, cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |s, _: &MouseUpEvent, w, cx| {
                            s.drag_key(&outside, None, true, w, cx);
                        }),
                    )
            })
    }
}
