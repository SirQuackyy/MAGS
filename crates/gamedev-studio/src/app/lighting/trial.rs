//! Local, disposable comparison. A is pinned and B is the actual draft used by
//! the existing save/apply controls. No bridge calls are made from this module.
#[cfg(debug_assertions)]
mod check;
use super::*;
use crate::app::{Tab, editor::PreviewScope};
use crate::widgets::InputEvent;
use gpui::{
    canvas, fill, point, size, Bounds, Div, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels,
};
use std::{cell::Cell, rc::Rc};

#[derive(PartialEq, Clone)]
struct Pair {
    a: LightingPreset,
    b: LightingPreset,
    lock: bool,
}

struct Painted {
    pair: Pair,
    a: Arc<RenderImage>,
    b: Arc<RenderImage>,
}

type Hit = Rc<Cell<Option<Bounds<Pixels>>>>;

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Wipe {
    Rig,
    Sun,
    Preset,
}

pub(super) struct Trial {
    origin: Option<(usize, LightingPreset)>,
    pub(super) locked: bool,
    pub(super) split: f32,
    pub(super) dragging: bool,
    activation: Option<gpui::Subscription>,
    pending: Option<Rc<()>>,
    painted: Option<Painted>,
    angle: Option<Entity<TextInput>>,
    pub(super) invalid: bool,
    pub(super) wipe: Hit,
    #[cfg(debug_assertions)]
    pub(super) buttons: [Hit; 7],
}
impl Default for Trial {
    fn default() -> Self {
        Self {
            origin: None,
            locked: true,
            split: 0.5,
            dragging: false,
            activation: None,
            pending: None,
            painted: None,
            angle: None,
            invalid: false,
            wipe: Default::default(),
            #[cfg(debug_assertions)]
            buttons: Default::default(),
        }
    }
}

impl Trial {
    pub(super) fn discard(&mut self, cx: &mut Context<StudioApp>) {
        let old = std::mem::take(self);
        if let Some(pair) = old.painted {
            cx.defer(move |cx| {
                if !Arc::ptr_eq(&pair.a, &pair.b) {
                    cx.drop_image(pair.b, None);
                }
                cx.drop_image(pair.a, None);
            });
        }
    }

    pub(super) fn reset_input(&mut self) {
        self.angle = None;
        self.invalid = false;
        self.dragging = false;
    }

    fn pin(&mut self, index: usize, draft: &LightingPreset) {
        self.origin = Some((index, draft.clone()));
        self.split = 0.5;
        self.dragging = false;
    }

    fn key(&self, draft: &LightingPreset) -> Pair {
        Pair {
            a: self.origin.as_ref().map_or(draft, |(_, p)| p).clone(),
            b: draft.clone(),
            lock: self.locked,
        }
    }

    pub(super) fn ready(&self, draft: &LightingPreset) -> bool {
        self.painted.as_ref().is_some_and(|v| {
            v.pair.lock == self.locked
                && &v.pair.b == draft
                && self.origin.as_ref().is_some_and(|(_, p)| p == &v.pair.a)
        })
    }

    fn sync(&mut self, index: usize, draft: &LightingPreset, cx: &mut Context<StudioApp>) {
        if self.origin.is_none() {
            self.pin(index, draft);
        }
        if self.angle.is_none() {
            let input = cx.new(|cx| TextInput::new(cx, "Degrees", false));
            cx.subscribe(&input, |app, field, ev: &InputEvent, cx| {
                if app.tab != Tab::Lighting || app.lighting.trial.angle.as_ref() != Some(&field) {
                    return;
                }
                let InputEvent::Submit(raw) = ev else {
                    return;
                };
                let ui = &mut app.lighting;
                let degree = raw
                    .trim()
                    .trim_end_matches('°')
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|d| (-10.0..=90.0).contains(d));
                ui.trial.invalid = degree.is_none();
                if let Some(d) = degree {
                    let _ = ui.edit.set("sun.pitch", d);
                    field.update(cx, |e, cx| {
                        e.take();
                        cx.notify();
                    });
                }
                cx.notify();
            })
            .detach();
            self.angle = Some(input);
        }
        if self.pending.is_some() || self.ready(draft) {
            return;
        }
        let pair = self.key(draft);
        // Camera and the pinned exposure stay fixed when adjusting B.
        let pinned = self
            .painted
            .as_ref()
            .filter(|old| old.pair.a == pair.a)
            .map(|old| old.a.clone());
        let token = Rc::new(());
        self.pending = Some(token.clone());
        // One render in flight. Rapid changes collapse to the current draft
        // on the next draw. Never show the old result under another label.
        cx.spawn(async move |app, cx| {
            let (pair, a, b) = cx
                .background_executor()
                .spawn(async move {
                    let ev = rig::exposure(&pair.a);
                    let a = pinned.unwrap_or_else(|| to_render_image(rig::render(&pair.a, ev)));
                    let b = if pair.a == pair.b {
                        a.clone()
                    } else {
                        to_render_image(rig::render(
                            &pair.b,
                            if pair.lock {
                                ev
                            } else {
                                rig::exposure(&pair.b)
                            },
                        ))
                    };
                    (pair, a, b)
                })
                .await;
            let _ = app.update(cx, |s, cx| {
                let ui = &mut s.lighting;
                let trial = &mut ui.trial;
                if !trial
                    .pending
                    .as_ref()
                    .is_some_and(|p| Rc::ptr_eq(p, &token))
                {
                    return;
                }
                trial.pending = None;
                if trial.key(&ui.edit) == pair {
                    let next = Painted {
                        pair,
                        a: a.clone(),
                        b,
                    };
                    if let Some(old) = trial.painted.replace(next) {
                        cx.defer(move |cx| {
                            if !Arc::ptr_eq(&old.a, &old.b) {
                                cx.drop_image(old.b, None);
                            }
                            if !Arc::ptr_eq(&old.a, &a) {
                                cx.drop_image(old.a, None);
                            }
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn move_to(&mut self, x: Pixels) {
        let Some(b) = self.wipe.get() else {
            return;
        };
        let width = f32::from(b.size.width);
        let dx = f32::from(x - b.origin.x);
        if width > 0. && width.is_finite() && dx.is_finite() {
            self.split = (dx / width).clamp(0., 1.);
        }
    }

    fn picture(&self, draft: &LightingPreset, cx: &mut Context<StudioApp>) -> impl IntoElement {
        let ready = self.ready(draft);
        let frames = self
            .painted
            .as_ref()
            .filter(|_| ready)
            .map(|p| (p.a.clone(), p.b.clone()));
        self.wipe_picture(frames, Wipe::Rig, cx)
    }

    pub(super) fn wipe_picture(
        &self,
        frames: Option<(Arc<RenderImage>, Arc<RenderImage>)>,
        target: Wipe,
        cx: &mut Context<StudioApp>,
    ) -> impl IntoElement {
        self.wipe_surface(frames, target, true)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, ev: &MouseDownEvent, w, cx| {
                    if s.tab != Tab::Lighting
                        || s.palette_open
                        || s.lighting.wipe_mut(target).wipe.get().is_none()
                    {
                        return;
                    }
                    w.focus(&s.focus, cx);
                    let t = s.lighting.wipe_mut(target);
                    t.activation = Some(cx.observe_window_activation(w, move |s, w, _| {
                        if !w.is_window_active() {
                            s.lighting.wipe_mut(target).dragging = false;
                        }
                    }));
                    t.dragging = true;
                    t.move_to(ev.position.x);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                let t = s.lighting.wipe_mut(target);
                if !t.dragging {
                    return;
                }
                if s.palette_open || e.pressed_button != Some(MouseButton::Left) {
                    t.dragging = false;
                    return;
                }
                t.move_to(e.position.x);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, _, cx| s.finish_light_wipe(e, target, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, _, cx| s.finish_light_wipe(e, target, cx)),
            )
    }

    fn wipe_surface(
        &self,
        frames: Option<(Arc<RenderImage>, Arc<RenderImage>)>,
        target: Wipe,
        interactive: bool,
    ) -> gpui::Stateful<Div> {
        let ready = frames.is_some();
        let matched = target != Wipe::Rig;
        let (width_px, height_px) = if matched {
            study::SIZE
        } else {
            (rig::WIDTH, rig::HEIGHT)
        };
        let hit = interactive.then(|| self.wipe.clone());
        let split = self.split;
        div()
            .id(match target {
                Wipe::Rig => "lighting-wipe",
                Wipe::Sun => "lighting-sun-wipe",
                Wipe::Preset => "lighting-preset-wipe",
            })
            .relative()
            .w_full()
            .h(px(if matched { 244. } else { 174. }))
            .flex_none()
            .bg(rgb(BG))
            .overflow_hidden()
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .when(interactive, |d| d.cursor_ew_resize())
            .when(!ready, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("Rendering material study…"),
                )
            })
            .child(
                canvas(
                    |_, _, _| {},
                    move |b: Bounds<Pixels>, _, w, _| {
                        let Some((a, c)) = frames else {
                            if let Some(hit) = &hit { hit.set(None); }
                            return;
                        };
                        let scale = (f32::from(b.size.width) / width_px as f32)
                            .min(f32::from(b.size.height) / height_px as f32);
                        if scale <= 0. {
                            if let Some(hit) = &hit { hit.set(None); }
                            return;
                        }
                        let width = px(width_px as f32 * scale);
                        let height = px(height_px as f32 * scale);
                        let origin = point(b.center().x - width * 0.5, b.center().y - height * 0.5);
                        let full = Bounds::new(origin, size(width, height));
                        if let Some(hit) = &hit { hit.set(Some(full)); }
                        let left = Bounds::new(origin, size(width * split, height));
                        let _ = w.paint_image(full, full, Default::default(), c, 0, false);
                        if split > 0. {
                            let _ = w.paint_image(left, full, Default::default(), a, 0, false);
                        }
                        if matched && (split == 0. || split == 1.) {
                            return;
                        }
                        let x = origin.x + width * split;
                        w.paint_quad(fill(
                            Bounds::new(point(x - px(1.), origin.y), size(px(2.), height)),
                            rgb(0xf0f5ff),
                        ));
                        w.paint_quad(fill(
                            Bounds::new(
                                point(x - px(6.), b.center().y - px(10.)),
                                size(px(12.), px(20.)),
                            ),
                            rgb(0x215cdc),
                        ));
                        for dx in [-2., 1.] {
                            w.paint_quad(fill(
                                Bounds::new(
                                    point(x + px(dx), b.center().y - px(5.)),
                                    size(px(1.), px(10.)),
                                ),
                                rgb(TEXT),
                            ));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }

    #[cfg(not(debug_assertions))]
    pub(super) fn mark(&self, _i: usize) -> impl IntoElement {
        gpui::Empty
    }

    #[cfg(debug_assertions)]
    pub(super) fn mark(&self, i: usize) -> impl IntoElement {
        let hit = self.buttons[i].clone();
        canvas(
            |_, _, _| {},
            move |b, _, _, _| {
                hit.set(Some(b));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

impl LightingUi {
    fn wipe_mut(&mut self, target: Wipe) -> &mut Trial {
        match target {
            Wipe::Rig => &mut self.trial,
            Wipe::Sun => &mut self.sun_wipe,
            Wipe::Preset => &mut self.result_wipe,
        }
    }
}

impl StudioApp {
    fn finish_light_wipe(&mut self, ev: &MouseUpEvent, target: Wipe, cx: &mut Context<Self>) {
        let t = self.lighting.wipe_mut(target);
        if t.dragging {
            if self.tab == Tab::Lighting && !self.palette_open {
                t.move_to(ev.position.x);
            }
            t.dragging = false;
            cx.notify();
        }
    }

    pub(in crate::app) fn lighting_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> Div {
        let ui = &self.lighting;
        let trial = &ui.trial;
        let ready = ui.loaded_for == self.output_root() && trial.ready(&ui.edit);
        let Some(painted) = trial.painted.as_ref().filter(|_| ready) else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open Lighting to render the comparison.");
        };
        let frames = Some((painted.a.clone(), painted.b.clone()));
        let mut controls = div().flex().flex_wrap().gap_1();
        for (id, name, split) in [("dock-light-a", "A", 1.), ("dock-light-wipe", "Compare", 0.5), ("dock-light-b", "B", 0.)] {
            let scope = scope.clone();
            let painted = Arc::downgrade(&painted.b);
            controls = controls.child(button(id, name, if trial.split == split { ACCENT } else { MUTED })
                .on_click(cx.listener(move |app, _, w, cx| {
                    if scope.current(app, w, cx)
                        && app.lighting.trial.ready(&app.lighting.edit)
                        && app.lighting.trial.painted.as_ref().is_some_and(|frame| {
                            painted.ptr_eq(&Arc::downgrade(&frame.b))
                        })
                    {
                        app.lighting.trial.split = split;
                        cx.notify();
                    }
                })));
        }
        div().flex().flex_col().gap_1().min_w_0()
            .child(div().text_xs().text_color(rgb(MUTED)).truncate()
                .child(format!("A · {}   B · {}", painted.pair.a.name, painted.pair.b.name)))
            .child(trial.wipe_surface(frames, Wipe::Rig, false))
            .child(controls)
    }

    pub(super) fn lighting_trial(&mut self, cx: &mut Context<Self>) -> Div {
        let ui = &mut self.lighting;
        ui.trial.sync(ui.selected, &ui.edit, cx);
        let t = &ui.trial;
        let (pinned, a) = t.origin.as_ref().unwrap();
        let b = &ui.edit;
        let mut controls = div().flex().flex_wrap().gap_1().items_center();
        for (idx, (id, label)) in [
            ("light-prev", "‹ Previous"),
            ("light-next", "Next ›"),
            ("light-pin", "Pin B as A"),
            ("light-cancel", "Reset B to A"),
            (
                "light-ev",
                if t.locked {
                    "EV locked to A"
                } else {
                    "Preset EV"
                },
            ),
        ]
        .into_iter()
        .enumerate()
        {
            controls = controls.child(
                button(id, label, if idx == 4 && t.locked { ACCENT } else { MUTED })
                    .relative()
                    .child(t.mark(idx))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.focus, cx);
                        let ui = &mut s.lighting;
                        let n = ui.presets.len();
                        match idx {
                            0 | 1 if n > 0 => {
                                let index = (ui.selected + if idx == 0 { n - 1 } else { 1 }) % n;
                                s.lighting_select(index);
                            }
                            2 => ui.trial.pin(ui.selected, &ui.edit),
                            3 => {
                                if let Some((i, p)) = ui.trial.origin.clone() {
                                    ui.selected = i;
                                    ui.edit = p;
                                    ui.trial.split = 0.5;
                                }
                            }
                            4 => ui.trial.locked = !ui.trial.locked,
                            _ => {}
                        }
                        s.lighting.trial.dragging = false;
                        if idx == 3 {
                            s.lighting.trial.reset_input();
                        }
                        cx.notify();
                    })),
            );
        }
        let mut line = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .text_xs()
            .text_color(rgb(MUTED))
            .child(format!("Sun {:.1}°", b.sun.pitch))
            .child(
                div()
                    .relative()
                    .w(px(86.))
                    .child(t.angle.as_ref().unwrap().clone())
                    .child(t.mark(5)),
            )
            .child(if t.invalid {
                "Enter −10 to 90°"
            } else {
                "Enter to set"
            })
            .child(div().flex_1())
            .child(
                button("light-center", "Center wipe", MUTED)
                    .relative()
                    .child(t.mark(6))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.lighting.trial.split = 0.5;
                        s.lighting.trial.dragging = false;
                        cx.notify();
                    })),
            );
        if t.invalid {
            line = line.text_color(rgb(WARN));
        }
        let source = |index: usize, p: &LightingPreset| match ui.presets.get(index) {
            Some((saved, _)) if saved != p => "Edited",
            Some((_, Some(_))) => "Project",
            Some((_, None)) => "Built-in",
            None => "Draft",
        };
        let left = source(*pinned, a);
        let right = source(ui.selected, b);
        let sky = matches!(a.ambient.mode, AmbientMode::Skybox)
            || matches!(b.ambient.mode, AmbientMode::Skybox);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(chip("Local material study", ACCENT))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Fixed camera · Drag to compare · No scene changes"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "A · {left} · {}   {:+.2} EV",
                                a.name,
                                rig::exposure(a)
                            )),
                    )
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("{:.0}%", t.split * 100.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .text_color(rgb(ACCENT))
                            .child(format!(
                                "B · {right} · {}   {:+.2} EV",
                                b.name,
                                if t.locked {
                                    rig::exposure(a)
                                } else {
                                    rig::exposure(b)
                                }
                            )),
                    ),
            )
            .child(t.picture(b, cx))
            .child(controls)
            .child(line)
            .child(div().text_xs().text_color(rgb(MUTED)).child(if sky {
                "Neutral skybox substitute · Sun, ambient, fog and EV only"
            } else {
                "Approximate sun, ambient, fog and exposure · Unity renders appear after Apply"
            }))
    }
}
