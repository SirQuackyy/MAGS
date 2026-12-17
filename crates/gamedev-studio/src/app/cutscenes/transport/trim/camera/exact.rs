//! Four native text fields stage a single shot-local key edit. The graph reads
//! their valid values directly. Only Apply goes through the cutscene planner.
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

pub(super) struct Form {
    pub(super) fields: [Entity<TextInput>; 4],
    document: Arc<Revision>,
    selected: usize,
    original: CameraKey,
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
        ensure!(
            time.is_finite() && (0.0..=self.duration).contains(&time),
            "Time must be between 0 and {} seconds.",
            self.duration
        );
        let i = self.frame.selected;
        let keys = &self.frame.keys;
        let after =
            |a: f64, b: f64| b - a >= 0.001 - 1e-12 && (b * 1000.).round() > (a * 1000.).round();
        ensure!(i == 0 || after(keys[i - 1].t, time), NEIGHBOR);
        ensure!(
            keys.get(i + 1).is_none_or(|next| after(time, next.t)),
            NEIGHBOR
        );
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
        Ok(CameraKey { t: time, offset })
    }
}

impl Form {
    pub(super) fn can_apply(stale: bool, marked: bool, error: Option<&str>) -> bool {
        !stale && !marked && error.is_none()
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.fields.iter().any(|f| f.read(cx).composition_pending())
    }

    fn values(&self, c: &Session, cx: &App) -> Result<CameraKey> {
        ensure!(
            !self.composing(cx),
            "Finish composing text before applying."
        );
        ensure!(
            self.selected == c.frame.selected
                && c.frame.keys.get(self.selected) == Some(&self.original),
            "Selection changed. Cancel and reopen exact values."
        );
        let n = |i: usize| number(LABELS[i].0, &self.fields[i].read(cx).text);
        c.validate_exact(n(0)?, [n(1)?, n(2)?, n(3)?])
    }

    pub(super) fn preview(&self, c: &Session, cx: &App) -> Result<Preview> {
        c.preview_exact(self.values(c, cx)?)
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
        cx: &Context<StudioApp>,
    ) -> impl IntoElement {
        let ticket = c.revision.clone();
        button("camera-exact", "Exact values", ACCENT)
            .relative()
            .child(self.target(0))
            .when(enabled, |b| {
                b.on_click(cx.listener(move |s, _, w, cx| s.open_camera_values(&ticket, w, cx)))
            })
            .when(!enabled, |b| b.opacity(0.45).cursor_default())
    }

    pub(super) fn exact_fields(
        &self,
        c: &Session,
        form: &Form,
        stale: bool,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let error = form.error(self, c, cx);
        let marked = form.composing(cx);
        let can_apply = Form::can_apply(stale, marked, error.as_deref());
        let mut fields = div().flex().flex_col().gap_1();
        for pair in 0..2 {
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
                                .text_color(rgb(LABELS[i].1))
                                .child(LABELS[i].0),
                        )
                        .child(div().flex_1().min_w_0().child(form.fields[i].clone())),
                );
            }
            fields = fields.child(row);
        }
        let mut footer = div().flex().gap_2().items_center().flex_wrap().child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(if error.is_some() { WARN } else { MUTED }))
                .child(error.unwrap_or_else(|| {
                    if marked {
                        "Finish composing to preview.".into()
                    } else {
                        "Apply updates this draft only.".into()
                    }
                })),
        );
        for (apply, id, label, slot) in [
            (false, "cancel-camera-values", "Cancel", 2),
            (true, "apply-camera-values", "Apply", 1),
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
                            s.finish_camera_values(&ticket, apply, w, cx)
                        }))
                    })
                    .when(!enabled, |b| b.opacity(0.45).cursor_default()),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_color(rgb(TEXT)).child(format!(
                "Exact values   ·   Key {} / {}   ·   Time from shot start",
                form.selected + 1,
                c.frame.keys.len()
            )))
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

    fn open_camera_values(&mut self, ticket: &Arc<()>, w: &mut Window, cx: &mut Context<Self>) {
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
        if c.exact.is_some() || *stale {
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
        let fields = [original.t, x, y, z].map(|value| {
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
            window: w.window_handle(),
        });
        t.notice = None;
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
            let key = &preview.frame.keys[preview.frame.selected];
            match c.apply(Action::Exact(key.t, key.offset)) {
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
