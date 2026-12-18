//! An image-space design aid. No importer inference or project writes.
//! A normalized pivot can be copied into a sprite workflow before import.
use super::*;
use gpui::{Bounds, Pixels, point, size};
use std::{cell::Cell, rc::Rc};
mod unity;
pub(super) use unity::UnityPivot;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Pivot(f32, f32);

#[derive(Clone, Copy)]
struct Frame {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Frame {
    fn contain(area: [f32; 4], image: [u32; 2]) -> Option<Self> {
        let [x, y, w, h] = area;
        if !area.into_iter().all(f32::is_finite) || w <= 0. || h <= 0. || image.contains(&0) {
            return None;
        }
        let [a, b] = image.map(|n| n as f32);
        let scale = (w / a).min(h / b);
        let width = a * scale;
        let height = b * scale;
        if width <= 0. || height <= 0. {
            return None;
        }
        Some(Self {
            left: x + (w - width) * 0.5,
            top: y + (h - height) * 0.5,
            width,
            height,
        })
    }
    fn pick(self, x: f32, y: f32) -> Option<Pivot> {
        if !x.is_finite()
            || !y.is_finite()
            || x < self.left
            || x > self.left + self.width
            || y < self.top
            || y > self.top + self.height
        {
            return None;
        }
        Some(Pivot(
            ((x - self.left) / self.width).clamp(0., 1.),
            (1. - (y - self.top) / self.height).clamp(0., 1.),
        ))
    }
    fn position(self, p: Pivot) -> (f32, f32) {
        (
            self.left + p.0 * self.width,
            self.top + (1. - p.1) * self.height,
        )
    }
}
impl Pivot {
    const CENTER: Self = Self(0.5, 0.5);
    const FEET: Self = Self(0.5, 0.);
    fn text(self) -> String {
        format!("[{:.6}, {:.6}]", self.0, self.1)
    }
    fn readout(self, [w, h]: [u32; 2]) -> String {
        format!(
            "X {:.3}  Y {:.3}   ·   {:.1}, {:.1} px",
            self.0,
            self.1,
            self.0 * w as f32,
            self.1 * h as f32
        )
    }
}

#[derive(Clone, Copy)]
enum Action {
    Set(Option<Pivot>),
    Copy,
}

impl Peek {
    fn pivot_action(
        &self,
        id: &'static str,
        text: &'static str,
        tip: &'static str,
        action: Action,
        cx: &mut Context<StudioApp>,
    ) -> gpui::Stateful<Div> {
        let token = Arc::downgrade(&self.request);
        let shown = self.pivot;
        let control = div()
            .id(id)
            .cursor_pointer()
            .px_1()
            .flex_none()
            .text_xs()
            .rounded_sm()
            .text_color(rgb(0x9bc1ff))
            .hover(|d| d.bg(rgb(0x374767)))
            .tooltip(crate::app::perf::tip(tip))
            .child(text)
            .on_click(cx.listener(move |s, _, w, cx| {
                if !w.is_window_active()
                    || !s.editor_unobstructed()
                    || s.editor.capture
                    || s.editor.lower != Panel::Project
                    || s.editor.project.form.is_some()
                {
                    return;
                }
                let Some(p) = s
                    .editor
                    .project
                    .peek
                    .as_mut()
                    .filter(|p| p.current(&token) && p.pivot == shown && !p.unity_pivot.busy())
                else {
                    return;
                };
                match action {
                    Action::Set(new) => {
                        p.pivot = new;
                        p.unity_pivot = UnityPivot::default();
                    }
                    Action::Copy => {
                        if let Some(v) = shown {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(v.text()));
                            s.editor.message = "Pivot copied · image unchanged".into();
                        }
                    }
                }
                cx.notify();
            }));
        #[cfg(debug_assertions)]
        let control = StudioApp::home_lab_target(id, control, cx);
        control
    }
    #[cfg(debug_assertions)]
    pub(in crate::app::editor::project) fn pivot_sample(&self) -> Option<[f32; 2]> {
        self.pivot.map(|p| [p.0, p.1])
    }
    pub(super) fn pivot_start(&self, cx: &mut Context<StudioApp>) -> gpui::Stateful<Div> {
        self.pivot_action(
            "project-pivot",
            "Pivot",
            "Preview a sprite origin on this image. Does not change Unity.",
            Action::Set(Some(Pivot::CENTER)),
            cx,
        )
    }
    pub(super) fn pivot_body(
        &self,
        im: Arc<RenderImage>,
        image: [u32; 2],
        v: Pivot,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let token = Arc::downgrade(&self.request);
        let hit = Rc::new(Cell::new(None));
        let paint = hit.clone();
        let readout = v.readout(image);
        let imported = self.imported_pivot(editor, v);
        #[cfg(debug_assertions)]
        let probe =
            (std::env::var("MAGS_MOVE_PIVOT").as_deref() == Ok("1")).then(|| cx.weak_entity());
        let guides = gpui::canvas(
            |_, _, _| {},
            move |b: Bounds<Pixels>, _, window, _cx| {
                let frame = Frame::contain(
                    [
                        b.origin.x.into(),
                        b.origin.y.into(),
                        b.size.width.into(),
                        b.size.height.into(),
                    ],
                    image,
                );
                paint.set(frame);
                let Some(f) = frame else { return };
                #[cfg(debug_assertions)]
                if let Some(owner) = probe.as_ref().and_then(|w| w.upgrade()) {
                    owner.read(_cx).editor.lab_targets.borrow_mut().insert(
                        "pivot-image",
                        Bounds::new(
                            point(px(f.left), px(f.top)),
                            size(px(f.width), px(f.height)),
                        ),
                    );
                }
                // Paint from the same content bounds that the pointer uses.
                // A flex image can retain its intrinsic height in a short dock.
                let bounds = Bounds::new(
                    point(px(f.left), px(f.top)),
                    size(px(f.width), px(f.height)),
                );
                if window.paint_image(bounds, bounds, Default::default(), im, 0, false).is_err() {
                    paint.set(None);
                    return;
                }
                let (x, y) = f.position(v);
                let mut rect = |x: f32, y: f32, w: f32, h: f32, c| {
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
                        rgb(c),
                    ));
                };
                for (weight, color) in [(3., 0x182230), (1., 0x89c8ff)] {
                    rect(f.left, y - weight * 0.5, f.width, weight, color);
                    rect(x - weight * 0.5, f.top, weight, f.height, color);
                }
                if let Some(prior) = imported.filter(|prior| *prior != v) {
                    let (x, y) = f.position(prior);
                    rect(x - 6., y - 1., 12., 2., 0x83dfb2);
                    rect(x - 1., y - 6., 2., 12., 0x83dfb2);
                }
                rect(x - 5., y - 5., 10., 10., 0x192539);
                rect(x - 3., y - 3., 6., 6., 0xffce75);
            },
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();
        col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("pivot-image")
                    .relative()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .bg(rgb(0x14181e))
                    .child(guides)
                    .on_click(cx.listener(move |s, event: &gpui::ClickEvent, w, cx| {
                        if matches!(event, gpui::ClickEvent::Keyboard(_))
                            || !w.is_window_active()
                            || !s.editor_unobstructed()
                            || s.editor.capture
                            || s.editor.lower != Panel::Project
                            || s.editor.project.form.is_some()
                        {
                            return;
                        }
                        let Some(p) = s
                            .editor
                            .project
                            .peek
                            .as_mut()
                            .filter(|p| p.current(&token) && p.pivot == Some(v) && !p.unity_pivot.busy())
                        else {
                            return;
                        };
                        let at = event.position();
                        if let Some(candidate) = hit
                            .get()
                            .and_then(|frame| frame.pick(at.x.into(), at.y.into()))
                        {
                            p.pivot = Some(candidate);
                            p.unity_pivot = UnityPivot::default();
                            cx.notify();
                        }
                    })),
            )
            .children(self.unity_pivot_controls(editor, v, cx))
            .child(
                div()
                    .id("pivot-coordinates")
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(0xffce75))
                    .truncate()
                    .tooltip(crate::app::perf::tip(format!(
                        "{readout} · From bottom left · {}",
                        v.text()
                    )))
                    .child(readout),
            )
            .child(
                row()
                    .flex_none()
                    .h(px(20.))
                    .justify_between()
                    .child(self.pivot_action(
                        "pivot-center",
                        "Center",
                        "Center the draft pivot",
                        Action::Set(Some(Pivot::CENTER)),
                        cx,
                    ))
                    .child(self.pivot_action(
                        "pivot-feet",
                        "Feet",
                        "Bottom center",
                        Action::Set(Some(Pivot::FEET)),
                        cx,
                    ))
                    .child(self.pivot_action(
                        "pivot-copy",
                        "Copy",
                        "Copy normalized [x, y] for sprite tools",
                        Action::Copy,
                        cx,
                    ))
                    .child(self.pivot_action(
                        "pivot-done",
                        "Done",
                        "Close this guide without editing Unity",
                        Action::Set(None),
                        cx,
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_contained_image_and_flip_y_only_once() {
        let f = Frame::contain([10., 20., 200., 200.], [400, 200]).unwrap();
        assert_eq!(f.pick(10., 70.), Some(Pivot(0., 1.)));
        assert_eq!(f.pick(210., 170.), Some(Pivot(1., 0.)));
        assert_eq!(f.pick(110., 120.), Some(Pivot::CENTER));
        assert_eq!(f.pick(110., 170.), Some(Pivot::FEET));
        assert_eq!(f.pick(75., 65.), None);
        assert_eq!(f.pick(65., 171.), None);
        let tall = Frame::contain([10., 20., 200., 200.], [200, 400]).unwrap();
        assert_eq!(tall.pick(59., 100.), None);
        assert_eq!(tall.pick(160., 20.), Some(Pivot(1., 1.)));
        assert_eq!(tall.pick(85., 170.), Some(Pivot(0.25, 0.25)));
    }
    #[test]
    fn resizes_preserve_normalized_position_and_reject_invalid_geometry() {
        let original = Pivot(0.25, 0.875);
        for area in [
            [0., 0., 80., 171.],
            [31., 250., 370., 90.],
            [1., 5., 77., 77.],
        ] {
            let f = Frame::contain(area, [1234, 901]).unwrap();
            let (x, y) = f.position(original);
            let parsed = f.pick(x, y).unwrap();
            assert!(
                (parsed.0 - original.0).abs() < 0.00001 && (parsed.1 - original.1).abs() < 0.00001
            );
            assert!(f.pick(x, f32::NAN).is_none());
        }
        assert!(Frame::contain([0., 0., 0., 2.], [12, 23]).is_none());
        assert!(Frame::contain([0., 0., 1., 2.], [12, 0]).is_none());
        assert!(Frame::contain([0., 0., 1., f32::INFINITY], [12, 23]).is_none());
        assert_eq!(original.text(), "[0.250000, 0.875000]");
        assert!(original.readout([8, 8]).ends_with("2.0, 7.0 px"));
    }
}
