//! Framing is a projection diagram, never a screenshot or a live Editor view.
use super::*;
use gpui::{Bounds, Pixels};
use studio_core::camera_rig;
mod model;
use model::Change;
pub(super) use model::Report;

fn diagram(report: &Report) -> impl IntoElement {
    let s = &report.plan.rigs[report.to].settings;
    let (aspect, centre, dead, soft) =
        (report.ratio(), s.screen_position, s.dead_zone, s.soft_zone);
    gpui::canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            use gpui::{fill, point, size};
            window.paint_quad(fill(bounds, rgb(0x0b111b)));
            let width = bounds.size.width.min(bounds.size.height * aspect);
            let height = width / aspect;
            if width < px(2.) || height < px(2.) {
                return;
            }
            let left = bounds.origin.x + (bounds.size.width - width) / 2.;
            let top = bounds.origin.y + (bounds.size.height - height) / 2.;
            let x = left + width * centre[0].clamp(0., 1.);
            let y = top + height * (1. - centre[1].clamp(0., 1.));
            let mut rect = |x1: Pixels, y1: Pixels, x2: Pixels, y2: Pixels, color| {
                let a = x1.max(left);
                let b = y1.max(top);
                let c = x2.min(left + width);
                let d = y2.min(top + height);
                if c > a && d > b {
                    window.paint_quad(fill(
                        Bounds::new(point(a, b), size(c - a, d - b)),
                        rgb(color),
                    ));
                }
            };
            rect(left, top, left + width, top + height, 0x1e3049);
            for (zone, tint) in [(soft, 0x28518a), (dead, 0x197769)] {
                let hw = width * zone[0].clamp(0., 1.) / 2.;
                let hh = height * zone[1].clamp(0., 1.) / 2.;
                rect(x - hw, y - hh, x + hw, y + hh, tint);
            }
            for step in [1., 2.] {
                let gx = left + width * (step / 3.);
                let gy = top + height * (step / 3.);
                rect(gx, top, gx + px(1.), top + height, 0x58718a);
                rect(left, gy, left + width, gy + px(1.), 0x58718a);
            }
            rect(x - px(6.), y - px(1.), x + px(6.), y + px(1.), 0xffda87);
            rect(x - px(1.), y - px(6.), x + px(1.), y + px(6.), 0xffda87);
        },
    )
    .w_full()
    .h(px(98.))
    .flex_none()
}

impl Form {
    fn rig_control(
        &self,
        id: usize,
        title: impl Into<String>,
        change: Change,
        active: bool,
        target: &'static str,
        cx: &mut Context<StudioApp>,
    ) -> impl IntoElement {
        let key = Arc::downgrade(&self.key);
        let stamp = Arc::downgrade(&self.preview_key);
        let title: String = title.into();
        let (caption, hint) = match change {
            Change::Preset(index) => {
                let item = &camera_rig::PRESETS[index];
                let short = match item.id {
                    "action-3rd-person" => "Third person",
                    "cozy-isometric" => "Isometric",
                    "tight-platformer" => "Platformer",
                    _ => item.title,
                };
                (
                    short.to_owned(),
                    format!("{} · {}", item.title, item.summary),
                )
            }
            Change::Target(_) => (title.clone(), format!("Frame the {title} state")),
            Change::Aspect(0) => (title, "Use the camera set’s aspect ratio".into()),
            Change::Aspect(_) => (title.clone(), format!("Preview the target at {title}")),
            Change::Quarter(_) => (title.clone(), format!("Sample director timing at {title}")),
            Change::Reverse => (title, "Swap states and use the return transition".into()),
        };
        routes::measure_tool(
            target,
            !target.is_empty(),
            button(
                ("rig-preview", id),
                caption,
                if active { ACCENT } else { MUTED },
            )
            .px(px(5.))
            .py(px(3.))
            .min_h(px(26.))
            .tooltip(crate::app::perf::tip(hint)),
            cx,
        )
        .on_click(cx.listener(move |app, _, w, cx| {
            let Some(current) = Self::current(app, &key) else {
                return;
            };
            if !stamp.ptr_eq(&Arc::downgrade(&current.preview_key))
                || current.shown.is_none()
                || current.payload(cx).ok() != current.shown
            {
                return;
            }
            let Some(form) = app.editor.tool_form.as_mut() else {
                return;
            };
            if let Some(Ok(report)) = form.rig.as_mut() {
                if report.apply(change) {
                    form.preview_key = Arc::new(());
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                }
            }
        }))
    }

    pub(super) fn rig_panel(&self, cx: &mut Context<StudioApp>) -> Option<Div> {
        let result = self.rig.as_ref()?;
        let mut p = col()
            .gap_1()
            .flex_none()
            .min_w_0()
            .p_2()
            .rounded_md()
            .bg(rgb(0x101620))
            .child(label("Camera framing  ·  Local preview").text_color(rgb(OK)));
        let report = match result {
            Ok(report) => report,
            Err(why) => return Some(p.child(label(*why).text_color(rgb(WARN)))),
        };
        if let Some(index) = report.preset {
            let mut presets = row().flex_wrap().gap_1();
            for (i, item) in camera_rig::PRESETS.iter().enumerate() {
                presets = presets.child(self.rig_control(
                    i,
                    item.title,
                    Change::Preset(i),
                    i == index,
                    if item.id == "tight-platformer" {
                        "rig-platform"
                    } else {
                        ""
                    },
                    cx,
                ));
            }
            p = p.child(presets);
        }
        let plan = &report.plan;
        let a = &plan.rigs[report.from];
        let b = &plan.rigs[report.to];
        let mut targets = row().flex_wrap().gap_1();
        for (i, r) in plan.rigs.iter().enumerate() {
            targets = targets.child(self.rig_control(
                10 + i,
                r.id.clone(),
                Change::Target(i),
                i == report.to,
                if r.id == "aim" { "rig-aim" } else { "" },
                cx,
            ));
        }
        let mut aspects = row().flex_wrap().gap_1();
        for (i, caption) in ["Set ratio", "16∶9", "1∶1", "9∶16"].into_iter().enumerate() {
            aspects = aspects.child(self.rig_control(
                50 + i,
                caption,
                Change::Aspect(i),
                i == report.aspect,
                ["", "rig-wide", "rig-square", "rig-tall"][i],
                cx,
            ));
        }
        let set = &b.settings;
        let [w, h] = camera_rig::view_size(set, report.ratio());
        let (dead, soft) = camera_rig::zone_world_sizes(set, report.ratio());
        let lens = if set.orthographic {
            format!("Ortho {:.1}", set.ortho_size)
        } else {
            format!("{:.1}° FOV", set.fov)
        };
        // Keep the whole interaction above the diagram and the scrollable
        // measurements. The aspect and blend controls stay put as the lens changes.
        p = p.child(targets).child(aspects);
        if report.from != report.to {
            let (style, seconds, weight) = report.blend();
            let mut controls = row().flex_wrap().gap_1();
            for i in 0..=4 {
                controls = controls.child(self.rig_control(
                    60 + i,
                    format!("{}%", i * 25),
                    Change::Quarter(i),
                    i == report.quarter,
                    if i == 2 { "rig-half" } else { "" },
                    cx,
                ));
            }
            p = p
                .child(label(format!(
                    "{} → {}  ·  {}  ·  {:.2} s  ·  {:.0}%",
                    a.id,
                    b.id,
                    style.name(),
                    seconds,
                    weight * 100.
                )))
                .child(controls.child(self.rig_control(
                    65,
                    "Reverse",
                    Change::Reverse,
                    false,
                    "rig-reverse",
                    cx,
                )))
                .child(
                    div()
                        .h(px(5.))
                        .w_full()
                        .bg(rgb(0x28364a))
                        .child(div().h_full().w(gpui::relative(weight)).bg(rgb(0x66abff))),
                );
        }
        p = p
            .child(diagram(report))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                "{}  ·  {}  ·  {}",
                b.id,
                b.kind.name(),
                lens
            )))
            .child(label(format!(
                "Frame {w:.2} × {h:.2} u  ·  {:.2}∶1",
                report.ratio()
            )))
            .child(
                label(format!("Dead zone {:.2} × {:.2} u", dead[0], dead[1]))
                    .text_color(rgb(0x71dfca)),
            )
            .child(
                label(format!("Soft zone {:.2} × {:.2} u", soft[0], soft[1]))
                    .text_color(rgb(0x90bfff)),
            );
        if let Some(bounds) = set.bounds.as_ref() {
            p = p.child(match camera_rig::camera_travel(bounds, [w, h]) {
                Some(t) => label(format!(
                    "Camera travel {:.2} × {:.2} u",
                    t.size()[0],
                    t.size()[1]
                )),
                None => label("Frame exceeds camera bounds at this ratio").text_color(rgb(WARN)),
            });
        }
        if report.from != report.to {
            let (_, seconds, weight) = report.blend();
            p = p.child(label(format!(
                "Elapsed {:.3} s  ·  {:.0}% toward {}",
                seconds * report.quarter as f32 / 4.,
                weight * 100.,
                b.id
            )));
        }
        Some(p.child(label(
            "Target frame and fallback director timing. The draft stays unchanged.",
        )))
    }
}

#[cfg(debug_assertions)]
impl Form {
    pub(in crate::app::editor) fn rig_receipt(&self, cx: &Context<StudioApp>) -> Option<Value> {
        let r = self.rig.as_ref()?.as_ref().ok()?;
        let target = &r.plan.rigs[r.to];
        let (style, seconds, weight) = r.blend();
        Some(
            json!({"preset":r.preset,"source":r.plan.rigs[r.from].id,"target":target.id,
        "aspect":r.aspect,"ratio":r.ratio(),"view":camera_rig::view_size(&target.settings,r.ratio()),
        "time":r.quarter,"weight":weight,"style":style.name(),"seconds":seconds,
        "intact":self.payload(cx).ok()==self.shown && self.shown.as_deref()==Some(r#"{"action":"presets"}"#)}),
        )
    }
}
