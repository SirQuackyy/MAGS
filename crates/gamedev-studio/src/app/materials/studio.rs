//! Material editing in the opt-in desktop. The existing library, paid
//! generator and Unity handoff are shared with the original panel.
use super::*;
use crate::app::{editor::{routes::measure_tool, OutputScope, PreviewScope}, perf::tip};
use std::sync::Arc;
use gpui::{FontWeight, ObjectFit};

const CHANNELS: [&str; 7] = [
    "Lit sphere",
    "Base color",
    "Normal",
    "Metal + gloss",
    "Occlusion",
    "Height",
    "Roughness",
];

fn caption(text: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(MUTED)).child(text.into())
}

impl StudioApp {
    pub(in crate::app) fn material_dock_preview(&self, scope: &PreviewScope, cx: &mut Context<Self>) -> Div {
        if self.materials.draft.root != self.output_root() {
            return caption("Open Materials to make a local preview.");
        }
        self.material_stage(Some(scope), cx)
    }

    fn material_stage(&self, dock: Option<&PreviewScope>, cx: &mut Context<Self>) -> Div {
        let m = &self.materials;
        let mut stage = div().flex().flex_col().flex_1().min_w(px(214.)).gap_1();
        let field = div()
            .flex()
            .items_center()
            .justify_center()
            .flex_col()
            .gap_2()
            .h(px(211.))
            .rounded_md()
            .bg(rgb(0x11151d))
            .overflow_hidden();
        let Some(set) = &m.draft.set else {
            return stage
                .child(
                    field
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if m.draft.working {
                                    "Building maps…"
                                } else {
                                    "Material preview"
                                }),
                        )
                        .child(caption(if m.draft.working {
                            "Local CPU render"
                        } else {
                            "Pick an image or try the sample."
                        })),
                )
                .child(caption("Six texture maps and a lit sphere"));
        };
        let paths = std::iter::once(set.built.preview.clone())
            .chain(set.built.files.iter().map(|(_, f)| f.clone()))
            .collect::<Vec<_>>();
        let selected = m.draft.channel.min(paths.len() - 1);
        let displayed = Arc::downgrade(set);
        let origin = dock.is_none().then(|| OutputScope::capture(self)).flatten();
        let mut strip = div().flex().gap_1().h(px(37.)).min_w_0();
        for (i, path) in paths.iter().enumerate() {
            let painted = displayed.clone();
            let scope = origin.clone();
            let dock = dock.cloned();
            let tile = div()
                    .id(("material-channel", i))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded_sm()
                    .overflow_hidden()
                    .border_2()
                    .border_color(rgb(if i == selected { ACCENT } else { BORDER }))
                    .tooltip(tip(CHANNELS[i]))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(ACCENT)))
                    .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        let current = if let Some(dock) = &dock {
                            dock.current(app, w, cx)
                        } else {
                            scope.as_ref().is_some_and(|scope| scope.current(app))
                        };
                        if current && app.materials.draft.set.as_ref().is_some_and(|current|
                                painted.ptr_eq(&Arc::downgrade(current)))
                        {
                            app.materials.draft.channel = i;
                            cx.notify();
                        }
                    }));
            strip = strip.child(measure_tool("material-normal", i == 2, tile, cx));
        }
        stage = stage
            .child(
                field.child(
                    img(paths[selected].clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                ),
            )
            .child(strip)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(caption(CHANNELS[selected]))
                    .child(div().flex_1())
                    .child(caption(format!(
                        "{} × {} maps",
                        set.resolution.0, set.resolution.1
                    ))),
            )
            .when(dock.is_none(), |d| d.child(
                measure_tool("material-inspect", true,
                    button("inspect-draft", "Inspect all 7 files  ↗", ACCENT).on_click(cx.listener(
                        move |app, _, _, cx| {
                            let draft = &app.materials.draft;
                            if app.tab == crate::app::Tab::Materials
                                && origin.as_ref().is_some_and(|scope| scope.current(app))
                                && draft.channel == selected
                                && draft.set.as_ref().is_some_and(|current|
                                    displayed.ptr_eq(&Arc::downgrade(current)))
                            {
                                app.inspect_tool_files_at(paths.clone(), Some(selected), "Material maps", cx);
                            }
                        },
                    )),
                    cx,
                ),
            ));
        stage
    }

    fn surface_controls(&self, cx: &mut Context<Self>) -> Div {
        let mut items = div().flex().flex_col().flex_1().min_w(px(241.)).gap_2();
        for (j, (k, label, lo, hi, step, help)) in KNOBS.iter().copied().enumerate() {
            let v = knob_get(&self.materials.params, self.materials.tiling, k);
            let frac = (v - lo) / (hi - lo);
            let mut bar = div().flex().flex_1().min_w_0().gap_px().h(px(13.));
            let set = move |next: f32| {
                move |app: &mut StudioApp,
                      _: &gpui::ClickEvent,
                      _: &mut gpui::Window,
                      cx: &mut Context<StudioApp>| {
                    let m = &mut app.materials;
                    knob_set(&mut m.params, &mut m.tiling, k, next);
                    app.mat_render(cx);
                    cx.notify();
                }
            };
            for i in 0..CELLS {
                let on = (i as f32 + 0.5) / CELLS as f32 <= frac;
                let next = lo + (hi - lo) * i as f32 / (CELLS - 1) as f32;
                let next = lo + ((next - lo) / step).round() * step;
                bar = bar.child(
                    div()
                        .id(("surface-step", j * CELLS + i))
                        .flex_1()
                        .h_full()
                        .bg(rgb(if on { 0x588eff } else { BORDER }))
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(0xafd0ff)))
                        .on_click(cx.listener(set(next))),
                );
            }
            let arrow = |up: bool| {
                div()
                    .id(("surface-delta", j * 2 + up as usize))
                    .rounded_sm()
                    .flex_none()
                    .w(px(23.))
                    .text_center()
                    .cursor_pointer()
                    .bg(rgb(PANEL2))
                    .hover(|d| d.bg(rgb(0x2858c9)))
                    .child(if up { "+" } else { "−" })
                    .on_click(cx.listener(set(if up { v + step } else { v - step })))
            };
            items = items.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_px()
                    .child(
                        div()
                            .id(("knob-title", j))
                            .flex()
                            .gap_2()
                            .tooltip(tip(help))
                            .child(caption(label))
                            .child(div().flex_1())
                            .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(
                                if step >= 1. {
                                    format!("{v:.0}")
                                } else {
                                    format!("{v:.2}")
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(arrow(false))
                            .child(bar)
                            .child(arrow(true)),
                    ),
            );
        }
        items.child(caption(
            "Preview lighting is approximate. Check the final material in Unity.",
        ))
    }

    pub(super) fn studio_materials(
        &mut self,
        grid: Div,
        tags: Div,
        duplicates: Option<Div>,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let sections = self.nav.sections.clone();
        let studio = self.backend.studio().is_some();
        let m = &self.materials;
        let source_name = m
            .draft
            .set
            .as_ref()
            .map(|set| set.source.clone())
            .or_else(|| {
                m.albedo
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|v| v.to_string_lossy().to_string())
            })
            .unwrap_or_else(|| "Choose a base color".into());
        let source = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(
                button("mt-pick", "Open image…", ACCENT)
                    .on_click(cx.listener(|app, _, _, cx| app.mat_pick(cx))),
            )
            .child(
                measure_tool("material-sample", true, button(
                    "material-sample",
                    "Local sample",
                    if m.draft.sample { ACCENT } else { MUTED },
                )
                .on_click(cx.listener(|app, _, _, cx| {
                    let ui = &mut app.materials;
                    ui.albedo = None;
                    ui.draft.sample = true;
                    ui.draft.channel = 0;
                    ui.draft.recipe = None;
                    app.mat_render(cx);
                })), cx),
            )
            .child(caption(source_name).min_w_0().truncate().ml_1());
        let mut presets = div().flex().flex_wrap().items_center().gap_1();
        for t in MATERIAL_TYPES.iter().copied() {
            let on = m.params.material == t;
            presets = presets.child(
                button(
                    SharedString::from(format!("mat-type-{}", t.name())),
                    t.name(),
                    if on { ACCENT } else { MUTED },
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.materials.params = PbrParams::for_material(t);
                    app.mat_render(cx);
                    cx.notify();
                })),
            );
        }
        let stage = self.material_stage(None, cx);
        let controls = self.surface_controls(cx);
        let preview = sections
            .panel("Preview")
            .child(source)
            .child(presets)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_3()
                    .min_w_0()
                    .child(stage)
                    .child(controls),
            );
        let ready = studio && m.draft.set.is_some() && !m.draft.working && m.busy.is_none();
        let name = self.mat_name(cx);
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(div().min_w(px(150.)).flex_1().child(m.name.clone()));
        if ready {
            actions = actions.child(
                button("save-material", "Save verified maps", OK)
                    .on_click(cx.listener(|app, _, _, cx| app.save_draft(cx))),
            );
        } else {
            actions = actions.child(caption(if !studio {
                "Lab · preview only"
            } else if m.busy.is_some() || m.draft.working {
                "Working…"
            } else {
                "Preview first"
            }));
        }
        if let Some((_, spec)) = m.saved.clone().filter(|(_, s)| s.name == name && ready) {
            let mat = spec.material_path.clone().unwrap_or_default();
            actions = actions
                .child(button("mt-create", "Create in Unity", ACCENT).on_click(
                    cx.listener(move |app, _, _, cx| app.mat_create_in_unity(spec.clone(), cx)),
                ))
                .child(button("mt-apply", "Apply to selection", ACCENT).on_click(
                    cx.listener(move |app, _, _, cx| app.mat_apply_selection(mat.clone(), cx)),
                ));
        }
        let mut result = div().flex().flex_col().gap_2().min_w_0().child(preview);
        if let Some(msg) = &m.busy {
            result = result.child(caption(msg.clone()))
        } else if let Some((message, color)) = &m.status {
            result = result.child(
                div()
                    .text_xs()
                    .text_color(rgb(*color))
                    .child(message.clone()),
            )
        }
        let save = sections
            .panel("Save and apply")
            .child(actions)
            .when(studio, |d| {
                d.child(caption(materials::project_material_dir(&name)))
            });
        let mut ai = sections
            .panel("Generate")
            .child(caption(
                "Optional · Generate one paid 1024 × 1024 base color image with OpenAI Images.",
            ))
            .child(m.prompt.clone());
        if studio && m.busy.is_none() && !m.draft.working {
            ai = ai.child(
                button("mt-ai", "Generate one image · paid", WARN)
                    .on_click(cx.listener(|app, _, _, cx| app.mat_generate_albedo(cx))),
            )
        } else if !studio {
            ai = ai.child(caption(
                "Paid generation is unavailable in the disposable lab.",
            ))
        }
        result
            .child(save)
            .child(ai)
            .child(
                sections
                    .panel("Material library")
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(div().flex_1().min_w(px(130.)).child(m.search.clone()))
                            .when(studio, |d| {
                                d.child(button("mt-refresh", "Refresh", MUTED).on_click(
                                    cx.listener(|app, _, _, cx| app.mat_refresh_library(cx)),
                                ))
                            })
                            .child(caption(format!("{} materials", m.library.len()))),
                    )
                    .child(tags)
                    .children(duplicates)
                    .child(if empty {
                        caption(if studio {
                            "No matching materials."
                        } else {
                            "The project library is unavailable in the disposable lab."
                        })
                    } else {
                        grid
                    }),
            )
            .child(sections.panel("Upscaling").child(self.upscale_section(cx)))
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    // The marked, offline MediaLab fixture can never save to a game or use
    // a generation account. All interactions go through its own GPUI window.
    pub(in crate::app) fn check_materials(&mut self, cx: &mut Context<Self>) {
        use gpui::{
            point, AppContext, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent,
            MouseUpEvent, PlatformInput,
        };
        if self.backend.studio().is_some()
            || !self
                .output_root()
                .is_some_and(|p| p.ends_with("MediaLab") && p.join(".mags-disposable").is_file())
        {
            return;
        }
        self.tab = crate::app::Tab::Materials;
        if std::env::var_os("MAGS_CHECK_MANUAL_UPSCALE").is_some() {
            self._tasks.push(cx.spawn(upscale_check::run));
            return;
        }
        if std::env::var_os("MAGS_CHECK_MATERIAL_OUTPUTS").is_some() {
            self._tasks.push(cx.spawn(review_check::run));
            return;
        }
        self._tasks.push(cx.spawn(async move |this,cx|{
            for (step,x,y) in [("sample",396.,305.),("normal",353.,605.),("adjust",828.,449.),("inspect",356.,664.),("return",0.,0.),("finish",0.,0.)] {
                cx.background_executor().timer(Duration::from_millis(1550)).await;
                for _ in 0..80{
                    if !this.update(cx,|app,_|app.materials.draft.working).unwrap_or(false){break}
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                }
                let ok=this.update(cx,|app,_|{
                    let m=&app.materials;
                    println!("MAGS_MATERIAL before={step} tab={:?} sample={} working={} ready={} channel={} serial={} roughness={:.2} saved={}",app.tab,m.draft.sample,m.draft.working,m.draft.set.is_some(),m.draft.channel,m.draft.serial,m.params.roughness,m.saved.is_some());
                    app.backend.studio().is_none() && m.saved.is_none() && !m.draft.working
                }).unwrap_or(false);
                if !ok || step=="finish" {break}
                let handle=cx.update(|app|app.windows()[0]);
                let _=cx.update_window(handle,|_,w,cx|{
                    if step=="return" {w.dispatch_keystroke(Keystroke::parse("escape").unwrap(),cx);return}
                    let position=point(px(x),px(y));
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position,pressed_button:None,modifiers:Default::default()}),cx);
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{button:MouseButton::Left,position,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{button:MouseButton::Left,position,click_count:1,modifiers:Default::default()}),cx);
                });
            }
            cx.update(|app|app.quit());
        }));
    }
}

#[cfg(debug_assertions)]
mod review_check;
#[cfg(debug_assertions)]
mod upscale_check;
