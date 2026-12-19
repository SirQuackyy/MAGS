//! Review tiles borrow the original texture. One grid controls both GPUI
//! placement and point sampling, including the clipped half of a wipe.
use super::*;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Repeat {
    #[default]
    Single,
    Two,
    Three,
}

impl Repeat {
    pub(super) fn count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Two => 2,
            Self::Three => 3,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Single => Self::Two,
            Self::Two => Self::Three,
            Self::Three => Self::Single,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Single => "1×1",
            Self::Two => "2×2",
            Self::Three => "3×3",
        }
    }

    // As in the single-image viewer, contain the decoded pixels inside
    // the source rectangle. Large thumbnails can round one side down.
    pub(super) fn scale(self, p: &Photo, (w, h): (f32, f32)) -> f32 {
        let size = p.image.size(0);
        let scale = (w / p.width as f32).min(h / p.height as f32);
        (scale * p.width as f32 / size.width.0 as f32)
            .min(scale * p.height as f32 / size.height.0 as f32)
            / self.count() as f32
    }
}

impl Browser {
    pub(super) fn tile_issue(&self, p: &Photo) -> Option<&'static str> {
        if !matches!(p.source, PixelSource::Image) {
            return Some("Only still images can be tiled.");
        }
        let other = self.reference_photo(p)?;
        if !matches!(other.source, PixelSource::Image) {
            return Some("Clear the pinned frame to repeat this image.");
        }
        let (a, b) = (p.image.size(0), other.image.size(0));
        if u64::from(p.width) * u64::from(other.height)
            != u64::from(p.height) * u64::from(other.width)
            || a.width.0 as u64 * b.height.0 as u64 != a.height.0 as u64 * b.width.0 as u64
        {
            return Some("Tiling needs matching aspect ratios on both sides of the wipe.");
        }
        None
    }

    pub(super) fn repeat_for(&self, photo: &Photo) -> Repeat {
        if self.tile_issue(photo).is_none() {
            self.repeat
        } else {
            Repeat::Single
        }
    }

    pub(super) fn select_repeat(&mut self, mode: Repeat) {
        let Some(p) = self.loaded.as_ref().and_then(|l| l.photo.as_ref()) else {
            return;
        };
        if self.tile_issue(p).is_some() {
            return;
        }
        self.repeat = mode;
        self.drag = None;
        self.probe = None;
    }
}

// Half-open adjacent edges make an exact seam the first pixel of the
// next tile. There is no bounding-box hit in the letterbox or off-canvas.
pub(super) struct Grid {
    viewport: (f32, f32),
    x: [f32; 4],
    y: [f32; 4],
    count: usize,
    width: usize,
    height: usize,
}

impl Grid {
    pub(super) fn new(
        p: &Photo,
        area: (f32, f32),
        zoom: f32,
        offset: (f32, f32),
        mode: Repeat,
    ) -> Option<Self> {
        let size = p.image.size(0);
        let (width, height) = (usize::from(size.width), usize::from(size.height));
        let scale = mode.scale(p, area) * zoom;
        if !scale.is_finite() || scale <= 0. || width == 0 || height == 0 {
            return None;
        }
        let count = mode.count();
        let edges = |extent: f32, pan: f32, pixels: usize| {
            let tile = pixels as f32 * scale;
            std::array::from_fn(|i| extent * 0.5 + pan + (i as f32 - count as f32 * 0.5) * tile)
        };
        Some(Self {
            viewport: area,
            x: edges(area.0, offset.0, width),
            y: edges(area.1, offset.1, height),
            count,
            width,
            height,
        })
    }

    pub(super) fn edges(&self) -> (&[f32], &[f32]) {
        (&self.x[..=self.count], &self.y[..=self.count])
    }

    pub(super) fn pixel(&self, (u, v): (f32, f32)) -> Option<(usize, usize)> {
        if !(0. ..self.viewport.0).contains(&u) || !(0. ..self.viewport.1).contains(&v) {
            return None;
        }
        let index = |point: f32, edges: &[f32; 4], pixels: usize| {
            let i = (0..self.count).find(|&i| (edges[i]..edges[i + 1]).contains(&point))?;
            let local = (point - edges[i]) / (edges[i + 1] - edges[i]);
            Some(((local * pixels as f32) as usize).min(pixels - 1))
        };
        Some((
            index(u, &self.x, self.width)?,
            index(v, &self.y, self.height)?,
        ))
    }

    pub(super) fn display(
        b: &Browser, p: &Photo, area: (f32, f32), mode: Repeat, image: Arc<RenderImage>,
    ) -> Div {
        // Keep the full canvas width even when the left side is clipped.
        let mut layer = div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(area.0))
            .h(px(area.1));
        if let Some(grid) = Self::new(p, area, b.zoom, b.offset, mode) {
            for row in 0..grid.count {
                for col in 0..grid.count {
                    let (left, top) = (grid.x[col], grid.y[row]);
                    let (right, bottom) = (grid.x[col + 1], grid.y[row + 1]);
                    if right <= 0. || left >= area.0 || bottom <= 0. || top >= area.1 {
                        continue;
                    }
                    layer = layer.child(
                        img(image.clone())
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(right - left))
                            .h(px(bottom - top))
                            .object_fit(ObjectFit::Fill),
                    );
                }
            }
        }
        layer
    }
}

pub(super) fn controls(b: &Browser, p: &Photo, w: f32, cx: &mut Context<StudioApp>) -> Div {
    let mut bar = row().flex_none().gap(px(2.));
    if let Some(why) = b.tile_issue(p) {
        return bar.child(
            label("Tile unavailable")
                .id("repeat-issue")
                .tooltip(crate::app::perf::tip(why)),
        );
    }
    let active = b.repeat;
    if w < 600. {
        let next = active.next();
        return bar.child(measure(
            "repeat-cycle",
            tool(
                "repeat-cycle",
                format!("Tile {}", active.label()),
                active != Repeat::Single,
            )
            .tooltip(crate::app::perf::tip(format!(
                "Switch to {} · preview only",
                next.label()
            )))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.editor.outputs.select_repeat(next);
                cx.notify();
            })),
            cx,
        ));
    }
    bar = bar.child(label("Tile").mr_1());
    for (id, mode) in [
        ("repeat-1", Repeat::Single),
        ("repeat-2", Repeat::Two),
        ("repeat-3", Repeat::Three),
    ] {
        bar = bar.child(measure(
            id,
            tool(id, mode.label(), active == mode)
                .tooltip(crate::app::perf::tip(if mode == Repeat::Single {
                    "Show one copy"
                } else {
                    "Check seams at matching UVs · preview only"
                }))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.editor.outputs.select_repeat(mode);
                    cx.notify();
                })),
            cx,
        ));
    }
    bar
}

pub(super) fn measure(
    _name: &'static str,
    button: gpui::Stateful<Div>,
    _cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    #[cfg(debug_assertions)]
    if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("repeat") {
        return super::repeat_input::measure(_name, button, _cx);
    }
    button
}
