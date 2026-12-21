//! A local crop of the decoded frame. No change to the capture camera, preview
//! rate, selected object, Unity input or workspace layout.
use super::*;
use gpui::{AnyElement, Div, MouseDownEvent, MouseMoveEvent, ScrollEvent};
use std::{cell::Cell, rc::Rc, sync::Weak};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Crop {
    pub zoom: f32,
    pub offset: [f32; 2],
    drag: Option<[f32; 2]>,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            zoom: 1.,
            offset: [0.; 2],
            drag: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    area: [f32; 2],
    fit: [f32; 2],
}

impl Geometry {
    fn new(area: [f32; 2], size: [f32; 2]) -> Option<Self> {
        if !area
            .into_iter()
            .chain(size)
            .all(|v| v.is_finite() && v > 0.)
        {
            return None;
        }
        let scale = (area[0] / size[0]).min(area[1] / size[1]);
        Some(Self {
            area,
            fit: size.map(|d| d * scale),
        })
    }
    fn constrain(self, mut c: Crop) -> Crop {
        if !c.zoom.is_finite() || !c.offset.iter().all(|v| v.is_finite()) || c.zoom <= 1. {
            return Crop::default();
        }
        c.zoom = c.zoom.min(8.);
        for i in 0..2 {
            let max = ((self.fit[i] * c.zoom - self.area[i]) * 0.5).max(0.);
            c.offset[i] = c.offset[i].clamp(-max, max);
        }
        c
    }
    fn zoom(self, mut c: Crop, factor: f32, anchor: [f32; 2]) -> Crop {
        c.drag = None;
        let old = c.zoom;
        c.zoom = (old * factor).clamp(1., 8.);
        for (i, anchor) in anchor.into_iter().enumerate() {
            c.offset[i] = anchor + (c.offset[i] - anchor) * c.zoom / old;
        }
        self.constrain(c)
    }
    fn pan(self, mut c: Crop, pt: [f32; 2]) -> Crop {
        if let Some(last) = c.drag.replace(pt) {
            for i in 0..2 {
                c.offset[i] += pt[i] - last[i];
            }
        }
        self.constrain(c)
    }
}

#[derive(Default)]
pub(super) struct Lens {
    session: Weak<AtomicU8>,
    key: Option<(u64, [f32; 2])>,
    crop: Rc<Cell<Crop>>,
    geometry: Option<Geometry>,
}

impl Lens {
    pub(super) fn cancel(&self) {
        self.crop.set(Crop {
            drag: None,
            ..self.crop.get()
        });
    }
    pub(super) fn bind(
        &mut self,
        owner: &Arc<AtomicU8>,
        key: Option<(u64, [f32; 2])>,
        area: [f32; 2],
    ) {
        let session = Arc::downgrade(owner);
        if self.key != key || !Weak::ptr_eq(&self.session, &session) {
            // Old callbacks hold a different cell, even on immediate reconnect.
            self.crop = Rc::default();
            self.session = session;
            self.key = key;
        }
        let next = key.and_then(|(_, size)| Geometry::new(area, size));
        if next != self.geometry {
            self.cancel();
            self.geometry = next;
        }
        if let Some(g) = next {
            self.crop.set(g.constrain(self.crop.get()));
        }
    }
    pub(super) fn value(&self) -> Crop {
        self.crop.get()
    }

    pub(super) fn controls(&self, mut bar: Div) -> Div {
        let Some(g) = self.geometry else { return bar };
        let zoom = self.value().zoom;
        for (id, title, factor) in [
            ("preview-fit", "Fit".to_string(), 0.),
            ("preview-less", "−".to_string(), 0.5),
            ("preview-more", "+".to_string(), 2.),
        ] {
            let state = self.crop.clone();
            let available = if factor > 1. { zoom < 8. } else { zoom > 1. };
            bar = bar.child(
                div()
                    .id(id)
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .child(title)
                    .when(!available, |d| d.text_color(rgb(0x8390a0)))
                    .when(available, |d| {
                        d.cursor_pointer().hover(|s| s.bg(rgb(0x3156a0))).on_click(
                            move |_, w, cx| {
                                cx.stop_propagation();
                                if w.is_window_active() {
                                    state.set(g.zoom(state.get(), factor, [0.; 2]));
                                    w.refresh();
                                }
                            },
                        )
                    }),
            );
        }
        bar.child(
            div()
                .w(px(45.))
                .text_center()
                .text_color(rgb(0x92baff))
                .child(format!("{:.0}%", zoom * 100.)),
        )
    }

    pub(super) fn viewport(&self, area: Div, image: AnyElement) -> Div {
        let Some(g) = self.geometry else {
            return area.child(image);
        };
        let c = self.crop.get();
        let (dx, dy) = (g.fit[0] * c.zoom, g.fit[1] * c.zoom);
        let scroll = self.crop.clone();
        let press = self.crop.clone();
        let drag = self.crop.clone();
        let release = self.crop.clone();
        let outside = self.crop.clone();
        area.relative()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .w(px(dx))
                    .h(px(dy))
                    .left(px((g.area[0] - dx) * 0.5 + c.offset[0]))
                    .top(px((g.area[1] - dy) * 0.5 + c.offset[1]))
                    .child(image),
            )
            .when(c.zoom > 1., |d| d.cursor_grab())
            .on_scroll(move |ev: &ScrollEvent, w, cx| {
                cx.stop_propagation();
                if !w.is_window_active() || ev.modifiers != gpui::Modifiers::default() {
                    return;
                }
                let dy = f32::from(ev.delta.pixel_delta(px(20.)).y);
                if dy.is_finite() && dy != 0. {
                    let anchor = [
                        f32::from(ev.position.x) - g.area[0] * 0.5,
                        f32::from(ev.position.y) - super::preview::HEADER - g.area[1] * 0.5,
                    ];
                    scroll.set(g.zoom(scroll.get(), (dy / 180.).clamp(-2., 2.).exp2(), anchor));
                    w.refresh();
                }
            })
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                if !w.is_window_active() {
                    return;
                }
                let mut c = press.get();
                if ev.click_count == 2 {
                    c = g.zoom(c, if c.zoom > 1. { 0. } else { 2. }, [0.; 2]);
                } else if c.zoom > 1. {
                    c.drag = Some([f32::from(ev.position.x), f32::from(ev.position.y)]);
                }
                press.set(c);
                w.refresh();
            })
            .on_mouse_move(move |ev: &MouseMoveEvent, w, cx| {
                let mut c = drag.get();
                if c.drag.is_none() {
                    return;
                }
                if w.is_window_active() && ev.pressed_button == Some(MouseButton::Left) {
                    c = g.pan(c, [f32::from(ev.position.x), f32::from(ev.position.y)]);
                } else {
                    c.drag = None;
                }
                drag.set(c);
                w.refresh();
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| {
                release.set(Crop {
                    drag: None,
                    ..release.get()
                })
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| {
                outside.set(Crop {
                    drag: None,
                    ..outside.get()
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_and_bounds_follow_the_image_not_the_black_bars() {
        let g = Geometry::new([800., 600.], [1600., 600.]).unwrap();
        let c = g.zoom(Crop::default(), 2., [75., 99.]);
        assert_eq!(c.offset, [-75., 0.]);
        let d = g.pan(
            Crop {
                drag: Some([0., 0.]),
                ..c
            },
            [5000., 400.],
        );
        assert_eq!(d.offset, [400., 0.]);
        assert_eq!(g.zoom(d, 0., [12., 50.]), Crop::default());
        assert_eq!(g.zoom(c, 1000., [0., 0.]).zoom, 8.);
        assert!(Geometry::new([0., 120.], [200., 200.]).is_none());
        assert!(Geometry::new([120., 120.], [200., f32::NAN]).is_none());
    }

    #[test]
    fn releases_drag_on_blur_and_never_carries_a_crop_into_another_session() {
        let mut lens = Lens::default();
        let first = Arc::new(AtomicU8::new(0));
        let key = Some((3, [640., 360.]));
        let area = [800., 600.];
        lens.bind(&first, key, area);
        let old = lens.crop.clone();
        old.set(Crop {
            zoom: 2.,
            drag: Some([5., 1.]),
            offset: [10., 0.],
        });
        lens.bind(&first, key, area);
        assert!(lens.value().drag.is_some());
        lens.cancel();
        assert!(lens.value().drag.is_none());
        assert_eq!(lens.value().zoom, 2.);
        lens.bind(&Arc::new(AtomicU8::new(0)), key, area);
        old.set(Crop {
            zoom: 7.,
            ..Crop::default()
        });
        assert_eq!(lens.value(), Crop::default());
    }
}
