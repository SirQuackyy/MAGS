//! Read-only views into the exact decoded motion sheet beside Scene.
use super::*;
use studio_core::tool_preview::MotionLayout;

#[derive(Default)]
pub(super) struct State {
    pub layouts: Vec<MotionLayout>,
    pub(super) selection: Option<(usize, usize)>,
}

impl State {
    pub(super) fn reset(&mut self) {
        self.selection = None;
    }
}

pub(super) fn view(
    browser: &Browser,
    photo: &Photo,
    scope: &Option<OutputScope>,
    cx: &mut Context<StudioApp>,
) -> Option<(Div, Option<Div>, f32)> {
    let chosen = browser.chosen.as_ref()?;
    let index = browser.files.iter().position(|item| item.same(chosen))?;
    let layout = browser.motion.layouts.get(index)?;
    if layout.extent()? != (photo.width, photo.height) {
        return None;
    }
    let selected = browser.motion.selection;
    let (angle, sample) = selected.unwrap_or_default();
    let button = |id: &'static str, name: String, next, active, cx: &mut Context<StudioApp>| {
        let visit = Arc::downgrade(&browser.decision_visit);
        let action = tool(id, name, active)
            .flex_none()
            .tab_index(0)
            .focus(|d| d.bg(rgb(PANEL2)).border_color(rgb(ACCENT)))
            .on_click(OutputScope::click(scope, cx, move |app, _, cx| {
                let browser = &mut app.editor.outputs;
                if visit.ptr_eq(&Arc::downgrade(&browser.decision_visit)) {
                    browser.motion.selection = next;
                    cx.notify();
                }
            }));
        routes::measure_tool(id, true, action, cx)
    };
    let mut angles = row().gap_1().p_1().child(button(
        "motion-full-sheet",
        "Full sheet".into(),
        None,
        selected.is_none(),
        cx,
    ));
    for (index, name) in layout.angles.iter().enumerate() {
        angles = angles.child(div().id(("motion-angle", index)).child(button(
            if index == 1 {
                "motion-angle-second"
            } else {
                "angle"
            },
            name.clone(),
            Some((index, sample)),
            selected.is_some() && index == angle,
            cx,
        )));
    }
    let mut controls = col()
        .flex_none()
        .bg(rgb(PANEL2))
        .child(div().id("motion-angles").overflow_x_scroll().child(angles));
    if layout.clip.is_some() {
        let mut samples = row().gap_1().px_1().pb_1();
        for (index, time) in layout.times_s.iter().enumerate() {
            samples = samples.child(div().id(("motion-sample", index)).child(button(
                if index == 3 {
                    "motion-sample-fourth"
                } else {
                    "sample"
                },
                format!("{time:.3} s"),
                Some((angle, index)),
                selected.is_some() && index == sample,
                cx,
            )));
        }
        controls = controls.child(
            div()
                .id("motion-samples")
                .overflow_x_scroll()
                .child(samples),
        );
    }
    let crop = selected.and_then(|(angle, sample)| {
        let source = layout.cell(angle, sample)?;
        let title = match &layout.clip {
            Some(clip) => format!(
                "{clip} · {} · {:.3} s",
                layout.angles[angle], layout.times_s[sample]
            ),
            None => format!("Turntable · {}", layout.angles[angle]),
        };
        Some(
            col()
                .flex_1()
                .min_h_0()
                .bg(rgb(BG))
                .child(label(title).px_2().py_1().truncate())
                .child(crop_view(photo, source)),
        )
    });
    // The angle row is 25 px with 8 px of padding. The sample row
    // adds 25 px with 4 px of bottom padding.
    let height = if layout.clip.is_some() { 62. } else { 33. };
    Some((controls, crop, height))
}

fn crop_view(photo: &Photo, [x, y, width, height]: [u32; 4]) -> impl IntoElement {
    let image = photo.image.clone();
    let sheet = (photo.width as f32, photo.height as f32);
    let (x, y, width, height) = (x as f32, y as f32, width as f32, height as f32);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let scale =
                (f32::from(bounds.size.width) / width).min(f32::from(bounds.size.height) / height);
            let extent = gpui::size(px(width * scale), px(height * scale));
            let crop = Bounds::new(
                bounds.origin
                    + point(
                        (bounds.size.width - extent.width) / 2.,
                        (bounds.size.height - extent.height) / 2.,
                    ),
                extent,
            );
            let image_bounds = Bounds::new(
                crop.origin - point(px(x * scale), px(y * scale)),
                gpui::size(px(sheet.0 * scale), px(sheet.1 * scale)),
            );
            let _ = window.paint_image(crop, image_bounds, Default::default(), image, 0, false);
        },
    )
    .flex_1()
    .w_full()
    .min_h_0()
}
