//! Read-only views into the exact decoded motion sheet beside Scene.
use super::*;
use studio_core::tool_preview::MotionLayout;

#[derive(Default)]
pub(super) struct State {
    pub layouts: Vec<MotionLayout>,
    pub(super) selection: Option<(usize, usize)>,
    pub(super) press: Option<gpui::Point<Pixels>>,
}

impl State {
    pub(super) fn reset(&mut self) {
        self.selection = None;
        self.press = None;
    }
}

fn layout<'a>(browser: &'a Browser, photo: &Photo) -> Option<&'a MotionLayout> {
    let chosen = browser.chosen.as_ref()?;
    let index = browser.files.iter().position(|item| item.same(chosen))?;
    let layout = browser.motion.layouts.get(index)?;
    (layout.extent()? == (photo.width, photo.height)).then_some(layout)
}

pub(super) struct Region {
    grid: repeat::Grid,
    layout: MotionLayout,
}

impl Region {
    pub(super) fn new(browser: &Browser, photo: &Photo, area: (f32, f32)) -> Option<Self> {
        let layout = layout(browser, photo)?;
        let size = photo.image.size(0);
        if browser.motion.selection.is_some()
            || browser.reference_photo(photo).is_some()
            || browser.repeat_for(photo) != repeat::Repeat::Single
            || u32::from(size.width) != photo.width
            || u32::from(size.height) != photo.height
        {
            return None;
        }
        Some(Self {
            grid: repeat::Grid::new(photo, area, browser.zoom, browser.offset, repeat::Repeat::Single)?,
            layout: layout.clone(),
        })
    }

    pub(super) fn sample(&self, point: (f32, f32)) -> Option<(usize, usize)> {
        sample_at(&self.layout, self.grid.pixel(point)?)
    }
}

fn sample_at(layout: &MotionLayout, (x, y): (usize, usize)) -> Option<(usize, usize)> {
    let (width, height) = layout.extent()?;
    if x >= width as usize || y >= height as usize {
        return None;
    }
    let col = x / layout.cell_width as usize;
    let row = y.checked_sub(layout.header_height as usize)? / layout.cell_height as usize;
    Some(if layout.clip.is_some() { (row, col) } else { (col, 0) })
}

pub(super) fn view(
    browser: &Browser,
    photo: &Photo,
    scope: &Option<OutputScope>,
    cx: &mut Context<StudioApp>,
) -> Option<(Div, Option<Div>, f32)> {
    let layout = layout(browser, photo)?;
    let selected = browser.motion.selection;
    let (angle, sample) = selected.unwrap_or_default();
    let button = |id: &'static str, name: String, next, active, cx: &mut Context<StudioApp>| {
        let action = tool(id, name, active)
            .flex_none()
            .tab_index(0)
            .focus(|d| d.bg(rgb(PANEL2)).border_color(rgb(ACCENT)))
            .on_click(OutputScope::inspect(scope, browser, cx, move |app, _, cx| {
                app.editor.outputs.motion.selection = next;
                cx.notify();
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

#[test]
fn sheet_clicks_exclude_headers_and_use_half_open_cells() {
    let mut layout = MotionLayout {
        clip: Some("Run".into()),
        angles: vec!["Side".into(), "Front".into()],
        times_s: vec![0., 0.5, 1.],
        cell_width: 32,
        cell_height: 16,
        header_height: 8,
    };
    assert_eq!(sample_at(&layout, (31, 7)), None);
    assert_eq!(sample_at(&layout, (31, 23)), Some((0, 0)));
    assert_eq!(sample_at(&layout, (32, 24)), Some((1, 1)));
    assert_eq!(sample_at(&layout, (95, 39)), Some((1, 2)));
    assert_eq!(sample_at(&layout, (96, 40)), None);
    layout.clip = None;
    layout.times_s = vec![0.];
    assert_eq!(sample_at(&layout, (32, 8)), Some((1, 0)));
    assert_eq!(sample_at(&layout, (0, 24)), None);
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
