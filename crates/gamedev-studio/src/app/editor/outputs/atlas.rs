//! Inspect the frame rectangles in the exact recorded atlas and Review revision.
use super::*;
use gpui::Point;
use studio_core::tool_preview::AtlasLayout;
use studio_media::sprite_ops::Rect;

#[derive(Default)]
pub(super) struct State {
    layout: Option<Arc<AtlasLayout>>,
    unavailable: bool,
    selected: usize,
    pub(super) press: Option<Point<Pixels>>,
}

impl State {
    pub(super) fn new(layout: Option<AtlasLayout>) -> Self {
        Self {
            unavailable: layout.is_none(),
            layout: layout.map(Arc::new),
            ..Self::default()
        }
    }

    pub(super) fn inspector(
        &self,
        scope: &Option<OutputScope>,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if self.unavailable {
            return Some(
                col()
                    .gap_1()
                    .child(section("ATLAS FRAMES"))
                    .child(label("Verified rectangle manifest unavailable.")),
            );
        }
        let layout = self.layout.as_ref()?;
        let frame = &layout.frames[self.selected];
        let count = layout.frames.len();
        let rect = &frame.unity_rect;
        let heading = if layout.animation_sheet.is_some() { "ANIMATION FRAMES" } else { "ATLAS FRAMES" };
        let mut panel = col()
            .gap_2()
            .child(section(heading))
            .child(label(format!(
                "{} × {} px · {} sprites",
                layout.meta.size.w, layout.meta.size.h, count
            )))
            .child(div().truncate().child(frame.filename.clone()))
            .child(label(format!(
                "Unity (bottom-left) · x {} · y {} · {} × {} px",
                rect.x, rect.y, rect.w, rect.h
            )));
        if let Some(sheet) = &layout.animation_sheet {
            let [x, y] = sheet.frames[self.selected].pivot;
            panel = panel.child(label(format!("Pivot · x {x:.3} · y {y:.3}")));
            if let Some((clip, start)) = sheet.animations.iter().find_map(|clip| {
                clip.frames.iter().position(|name| name == &frame.filename).map(|index| (clip, index))
            }) {
                let ticks = clip.frames.iter().filter(|name| *name == &frame.filename).count();
                let looping = if clip.looping { "Loop" } else { "Once" };
                panel = panel
                    .child(label(format!("{} · {} fps · {looping}", clip.name, clip.fps)))
                    .child(label(format!(
                        "First at {:.3} s · {ticks} {} · Clip {:.3} s",
                        start as f32 / clip.fps,
                        if ticks == 1 { "tick" } else { "ticks" },
                        clip.frames.len() as f32 / clip.fps,
                    )));
            }
        }
        if count > 1 {
            let mut nav = row().gap_1();
            for (id, title, index) in [
                ("atlas-previous", "Previous", self.selected.checked_sub(1)),
                (
                    "atlas-next",
                    "Next",
                    (self.selected + 1 < count).then_some(self.selected + 1),
                ),
            ] {
                if let Some(index) = index {
                    let shown = Arc::downgrade(layout);
                    nav = nav.child(tool(id, title, false).on_click(OutputScope::click(
                        scope,
                        cx,
                        move |app, _, cx| {
                            let state = &mut app.editor.outputs.atlas;
                            if state
                                .layout
                                .as_ref()
                                .is_some_and(|current| shown.ptr_eq(&Arc::downgrade(current)))
                            {
                                state.selected = index;
                                cx.notify();
                            }
                        },
                    )));
                }
            }
            panel = panel
                .child(label(format!("Frame {} of {count}", self.selected + 1)))
                .child(nav)
                .child(label("Click a rectangle to inspect that sprite."));
        }
        Some(panel)
    }
}

pub(super) struct Region {
    layout: Arc<AtlasLayout>,
    grid: repeat::Grid,
    area: (f32, f32),
    proposed_left: f32,
}

impl Region {
    pub(super) fn for_photo(
        browser: &Browser,
        photo: &Photo,
        area: (f32, f32),
        repeat: repeat::Repeat,
        compare: bool,
    ) -> Option<Self> {
        let layout = browser.atlas.layout.as_ref()?;
        let proposed_left = if compare { browser.split * area.0 } else { 0. };
        if browser.media_current
            || proposed_left >= area.0
            || (photo.width, photo.height) != (layout.meta.size.w, layout.meta.size.h)
        {
            return None;
        }
        let grid = repeat::Grid::new(photo, area, browser.zoom, browser.offset, repeat)?;
        Some(Self {
            layout: layout.clone(),
            grid,
            area,
            proposed_left,
        })
    }

    pub(super) fn select(&self, state: &mut State, point: (f32, f32)) {
        if point.0 < self.proposed_left
            || !state
                .layout
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &self.layout))
        {
            return;
        }
        let (xs, ys) = self.grid.edges();
        let coordinate = |value: f32, edges: &[f32], size: u32| {
            edges.windows(2).find_map(|pair| {
                let (a, b) = (pair[0], pair[1]);
                (a..b)
                    .contains(&value)
                    .then(|| ((value - a) * size as f32 / (b - a)) as u32)
            })
        };
        let (Some(x), Some(y)) = (
            coordinate(point.0, xs, self.layout.meta.size.w),
            coordinate(point.1, ys, self.layout.meta.size.h),
        ) else {
            return;
        };
        if let Some(index) = self.layout.frames.iter().position(|frame| {
            let Rect {
                x: left,
                y: top,
                w,
                h,
            } = frame.frame;
            (left..left + w).contains(&x) && (top..top + h).contains(&y)
        }) {
            state.selected = index;
        }
    }

    pub(super) fn overlay(&self, state: &State) -> Div {
        let (xs, ys) = self.grid.edges();
        let mut outlines = Vec::new();
        let (w, h) = (
            self.layout.meta.size.w as f32,
            self.layout.meta.size.h as f32,
        );
        for x in xs.windows(2) {
            for y in ys.windows(2) {
                if x[1] <= self.proposed_left
                    || x[0] >= self.area.0
                    || y[1] <= 0.
                    || y[0] >= self.area.1
                {
                    continue;
                }
                let sx = (x[1] - x[0]) / w;
                let sy = (y[1] - y[0]) / h;
                for (index, frame) in self.layout.frames.iter().enumerate() {
                    let r = &frame.frame;
                    let selected = index == state.selected;
                    outlines.push((
                        x[0] + r.x as f32 * sx,
                        y[0] + r.y as f32 * sy,
                        r.w as f32 * sx,
                        r.h as f32 * sy,
                        selected,
                        self.layout.animation_sheet.as_ref().filter(|_| selected)
                            .map(|sheet| sheet.frames[index].pivot),
                    ));
                }
            }
        }
        div().absolute().top_0().left_0().size_full().child(
            canvas(
                |_, _, _| {},
                move |bounds: Bounds<Pixels>, _, window, _| {
                    for &(x, y, w, h, selected, pivot) in &outlines {
                        let color = rgb(if selected { 0xffdf85 } else { 0x68b6ff });
                        let border = if selected { 2_f32 } else { 1_f32 }.min(w).min(h);
                        for (x, y, w, h) in [
                            (x, y, w, border),
                            (x, y + h - border, w, border),
                            (x, y, border, h),
                            (x + w - border, y, border, h),
                        ] {
                            window.paint_quad(gpui::fill(
                                Bounds::new(
                                    bounds.origin + point(px(x), px(y)),
                                    gpui::size(px(w), px(h)),
                                ),
                                color,
                            ));
                        }
                        if let Some([pivot_x, pivot_y]) = pivot {
                            let x = x + pivot_x * w;
                            let y = y + (1.0 - pivot_y) * h;
                            for (x, y, w, h) in [(x - 5., y - 0.5, 10., 1.), (x - 0.5, y - 5., 1., 10.)] {
                                window.paint_quad(gpui::fill(
                                    Bounds::new(bounds.origin + point(px(x), px(y)), gpui::size(px(w), px(h))),
                                    color,
                                ));
                            }
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}
