//! Historical full-preset captures. All analysis runs with the background
//! snapshot work. Switching, dragging and heatmaps never contact the Editor.
#[cfg(debug_assertions)]
mod check;
use super::*;
use crate::app::Tab;
use gpui::{Div, ObjectFit};
use studio_media::exposure::{analyze, Exposure};

struct Pair {
    frames: (Arc<RenderImage>, Arc<RenderImage>),
    exposure: [Exposure; 2],
    changes: Arc<RenderImage>,
    percentage: f32,
}

impl Pair {
    fn new((a, b): (image::RgbaImage, image::RgbaImage)) -> Self {
        let diff = studio_media::image_diff::compare(&a, &b, 8);
        Self {
            exposure: [analyze(&a), analyze(&b)],
            percentage: diff.stats.changed_pct(),
            changes: to_render_image(diff.heatmap),
            frames: (to_render_image(a), to_render_image(b)),
        }
    }

    fn discard(self, cx: &mut Context<StudioApp>) {
        cx.defer(move |cx| {
            cx.drop_image(self.frames.0, None);
            cx.drop_image(self.frames.1, None);
            cx.drop_image(self.changes, None);
        });
    }
}

struct Fixed {
    pair: Pair,
    camera: String,
    source_post: [bool; 2],
    renderer_post: [review::RendererPost; 2],
}

impl Fixed {
    fn camera_caption(&self, fixed: bool) -> (String, bool) {
        use review::RendererPost::*;
        let flag = |on| if on { "on" } else { "off" };
        let data = |state| match state {
            Assigned => "assigned",
            Missing => "missing",
            TileOnly => "Tile-Only",
            Unknown => "unverified",
        };
        let [a, b] = self.renderer_post;
        let warning = [a, b].iter().any(|s| matches!(s, Missing | TileOnly));
        let mode = if fixed {
            "Post effects off on both sides".to_owned()
        } else {
            let [before, after] = self.source_post.map(flag);
            format!("Camera post switch {before} → {after}")
        };
        let mut label = format!("{} · {mode}", self.camera);
        if !fixed || warning {
            label.push_str(" · URP post data ");
            label.push_str(data(a));
            if a != b {
                label.push_str(" → ");
                label.push_str(data(b));
            }
        }
        (label, warning)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Exposure(bool),
    Before,
    Wipe,
    After,
    Heat,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    fixed: bool,
    heat: bool,
}
impl View {
    fn select(&mut self, action: Action, available: bool, split: &mut f32) {
        match action {
            Action::Exposure(wanted) => self.fixed = wanted && available,
            Action::Heat => self.heat = true,
            position => {
                self.heat = false;
                *split = match position {
                    Action::Before => 1.,
                    Action::After => 0.,
                    _ => 0.5,
                };
            }
        }
    }
}

pub(super) struct Comparison {
    raw: Pair,
    fixed: Option<Fixed>,
    mode: View,
}

impl Comparison {
    pub(super) fn new(
        frames: (image::RgbaImage, image::RgbaImage),
        matched: Option<review::Matched>,
    ) -> Self {
        Self {
            raw: Pair::new(frames),
            mode: View {
                fixed: matched.is_some(),
                heat: false,
            },
            fixed: matched.map(|m| Fixed {
                pair: Pair::new(m.frames),
                camera: format!(
                    "{} · {}",
                    if m.selected {
                        "Selected camera"
                    } else {
                        "Main camera"
                    },
                    m.view
                ),
                source_post: m.source_post,
                renderer_post: m.renderer_post,
            }),
        }
    }

    pub(super) fn discard(self, cx: &mut Context<StudioApp>) {
        self.raw.discard(cx);
        if let Some(m) = self.fixed {
            m.pair.discard(cx);
        }
    }
}

impl StudioApp {
    fn current_comparison(&mut self, token: &Arc<()>) -> Option<&mut Comparison> {
        #[cfg(debug_assertions)]
        if self.lighting.comparison_sample.is_some() {
            if !Arc::ptr_eq(token, &self.lighting.owner) || !check::offline(self) {
                return None;
            }
            return self.lighting.comparison_sample.as_mut();
        }
        if !self.owns_lighting(token) || !self.sun_current(&self.lighting.outcome.as_ref()?.project)
        {
            return None;
        }
        self.lighting.outcome.as_mut()?.comparison.as_mut()
    }

    pub(super) fn preset_comparison(
        &self,
        shown: &Comparison,
        summary: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = &self.lighting;
        let view = shown.mode;
        let split = ui.result_wipe.split;
        #[cfg(debug_assertions)]
        if ui.comparison_sample.is_some() {
            for hit in &ui.result_wipe.buttons {
                hit.set(None);
            }
            ui.result_wipe.wipe.set(None);
        }
        let control = |id: &'static str,
                       label: &'static str,
                       active: bool,
                       action: Action,
                       cx: &mut Context<Self>| {
            let token = ui.owner.clone();
            let control = button(id, label, if active { ACCENT } else { MUTED });
            #[cfg(debug_assertions)]
            let control = control.when(ui.comparison_sample.is_some(), |b| {
                b.relative().child(ui.result_wipe.mark(match action {
                    Action::Exposure(true) => 0,
                    Action::Exposure(false) => 1,
                    Action::Before => 2,
                    Action::Wipe => 3,
                    Action::After => 4,
                    Action::Heat => 5,
                }))
            });
            control.on_click(cx.listener(move |s, _, _, cx| {
                if s.tab != Tab::Lighting || s.palette_open {
                    return;
                }
                let mut split = s.lighting.result_wipe.split;
                let Some(current) = s.current_comparison(&token) else {
                    return;
                };
                if current.mode != view {
                    return;
                }
                current
                    .mode
                    .select(action, current.fixed.is_some(), &mut split);
                s.lighting.result_wipe.dragging = false;
                s.lighting.result_wipe.split = split;
                cx.notify();
            }))
        };
        let caption = |s: String| div().text_xs().text_color(rgb(MUTED)).child(s);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(caption(format!("Captured at save · {summary}")));
        let pair = if let Some(fixed) = &shown.fixed {
            let (camera, warning) = fixed.camera_caption(view.fixed);
            panel = panel
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(control(
                            "lt-result-fixed",
                            "Matched · 0 EV",
                            view.fixed,
                            Action::Exposure(true),
                            cx,
                        ))
                        .child(control(
                            "lt-result-raw",
                            "As applied",
                            !view.fixed,
                            Action::Exposure(false),
                            cx,
                        )),
                )
                .child(caption(camera).when(warning, |d| d.text_color(rgb(WARN))));
            if view.fixed {
                &fixed.pair
            } else {
                &shown.raw
            }
        } else {
            panel = panel.child(caption(
                "As applied · Matched exposure unavailable. Renderer post effects unverified."
                    .into(),
            ));
            &shown.raw
        };
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(control(
                    "lt-result-a",
                    "Before",
                    !view.heat && split == 1.,
                    Action::Before,
                    cx,
                ))
                .child(control(
                    "lt-result-wipe",
                    "Wipe",
                    !view.heat && split > 0. && split < 1.,
                    Action::Wipe,
                    cx,
                ))
                .child(control(
                    "lt-result-b",
                    "After",
                    !view.heat && split == 0.,
                    Action::After,
                    cx,
                ))
                .child(control(
                    "lt-result-heat",
                    "Changes",
                    view.heat,
                    Action::Heat,
                    cx,
                )),
        );
        if view.heat {
            let heat = img(pair.changes.clone())
                .object_fit(ObjectFit::Contain)
                .w_full()
                .h(px(244.))
                .flex_none();
            #[cfg(debug_assertions)]
            let heat = if ui.comparison_sample.is_some() {
                div()
                    .relative()
                    .w_full()
                    .h(px(244.))
                    .flex_none()
                    .child(heat)
                    .child(ui.result_wipe.mark(6))
                    .into_any_element()
            } else {
                heat.into_any_element()
            };
            panel = panel.child(heat);
        } else {
            panel = panel.child(ui.result_wipe.wipe_picture(
                Some(pair.frames.clone()),
                trial::Wipe::Preset,
                cx,
            ));
        }
        let legend = if view.heat {
            "Pixel differences"
        } else if split == 1. {
            "Before"
        } else if split == 0. {
            "After"
        } else {
            "Before on left · Drag to compare"
        };
        panel = panel.child(caption(format!(
            "{legend} · {:.1}% changed",
            pair.percentage
        )));
        for (label, ex) in ["Before", "After"].into_iter().zip(&pair.exposure) {
            let good = ex.verdict == "balanced";
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(caption(label.into()))
                    .child(chip(ex.verdict.clone(), if good { OK } else { WARN }))
                    .child(caption(format!(
                        "Brightness {:.0}/255 · Highlights clipped {:.1}% · Blacks crushed {:.1}%",
                        ex.mean, ex.over_pct, ex.under_pct
                    )))
                    .when(!good, |d| d.child(caption(ex.advice.clone()))),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_exposure_keeps_the_wipe_and_heat_view_and_requires_valid_frames() {
        let mut view = View {
            fixed: false,
            heat: false,
        };
        let mut split = 0.31;
        view.select(Action::Exposure(true), false, &mut split);
        assert!(!view.fixed);
        view.select(Action::Heat, true, &mut split);
        view.select(Action::Exposure(true), true, &mut split);
        assert!(view.fixed && view.heat);
        assert_eq!(split, 0.31);
        for (action, position) in [
            (Action::After, 0.),
            (Action::Before, 1.),
            (Action::Wipe, 0.5),
        ] {
            view.select(action, true, &mut split);
            assert_eq!(split, position);
            assert!(view.fixed && !view.heat);
        }
    }

    #[test]
    fn metrics_use_the_current_two_frames_and_keep_post_changes_separate() {
        let gray = |v| image::RgbaImage::from_pixel(2, 2, image::Rgba([v, v, v, 255]));
        let comparison = Comparison::new(
            (gray(40), gray(230)),
            Some(review::Matched {
                frames: (gray(40), gray(43)),
                view: "Harbor".into(),
                selected: true,
                source_post: [false, true],
                renderer_post: [review::RendererPost::Unknown; 2],
            }),
        );
        assert!(comparison.mode.fixed);
        let mut fixed = comparison.fixed.unwrap();
        use review::RendererPost::*;
        let (label, warning) = fixed.camera_caption(false);
        assert!(label.contains("Camera post switch off → on") && label.contains("unverified"));
        assert!(!warning);
        fixed.renderer_post = [Assigned, Missing];
        for selected in [true, false] {
            let (label, warning) = fixed.camera_caption(selected);
            assert!(warning && label.contains("assigned → missing"));
        }
        fixed.renderer_post = [TileOnly; 2];
        let (label, warning) = fixed.camera_caption(false);
        assert!(warning && label.contains("Tile-Only"));
        fixed.renderer_post = [Assigned; 2];
        let (label, warning) = fixed.camera_caption(false);
        assert!(label.contains("data assigned") && !warning);
        assert_eq!(fixed.pair.percentage, 0.);
        assert_eq!(fixed.pair.exposure[1].mean, 43.);
        assert_eq!(comparison.raw.percentage, 100.);
        assert_eq!(comparison.raw.exposure[1].mean, 230.);
        assert!(!Comparison::new((gray(40), gray(230)), None).mode.fixed);
    }
}
