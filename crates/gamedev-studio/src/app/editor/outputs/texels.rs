//! At high magnification paint the decoded BGRA cells directly. GPUI's
//! image atlas filters across neighboring texels and transparent edges.
//! Resolve both visible layers before painting so a wipe never silently
//! mixes two sampling methods. No asset reads, resized textures or caches.
use super::*;
use repeat::Grid;

const MIN_PITCH: f32 = 6.;
const MAX_CELLS: usize = 4096;
// A 4096-pixel square in the smallest 64-point canvas and 3×3 repeat
// still reaches a 12-point pitch without exceeding this bound.
pub(super) const MAX_ZOOM: f32 = 4096.;

#[derive(Debug)]
struct Span {
    index: usize,
    lo: f32,
    hi: f32,
}

// A cell crossing a clip or a wipe keeps its source index. Use the exact
// per-tile endpoints of the hover sampler, even on fractional seams.
fn spans(edges: &[f32], pixels: usize, clip: (f32, f32)) -> Option<Vec<Span>> {
    let (lo, hi) = clip;
    if pixels == 0 || !lo.is_finite() || !hi.is_finite() || hi < lo {
        return None;
    }
    let mut out = Vec::new();
    for tile in edges.windows(2) {
        let (a, b) = (tile[0], tile[1]);
        let length = b - a;
        if !length.is_finite() || length / (pixels as f32) < MIN_PITCH {
            return None;
        }
        if b <= lo || a >= hi {
            continue;
        }
        let at = |point: f32| ((point - a) / length).clamp(0., 1.) * pixels as f32;
        let first = at(lo).floor() as usize;
        let end = (at(hi).ceil() as usize).min(pixels);
        if end.checked_sub(first)?.checked_add(out.len())? > MAX_CELLS {
            return None;
        }
        let edge = |i| {
            if i == pixels {
                b
            } else {
                a + length * (i as f32 / pixels as f32)
            }
        };
        for index in first..end {
            let (lo, hi) = (lo.max(edge(index)), hi.min(edge(index + 1)));
            if hi > lo {
                out.push(Span { index, lo, hi });
            }
        }
    }
    Some(out)
}

struct Layer {
    image: Arc<RenderImage>,
    x: Vec<Span>,
    y: Vec<Span>,
    stride: usize,
    plane: channels::Plane,
}

impl Layer {
    fn new(
        image: Arc<RenderImage>,
        grid: Grid,
        clip: (f32, f32),
        height: f32,
        budget: &mut usize,
        plane: channels::Plane,
    ) -> Option<Self> {
        let size = image.size(0);
        let (w, h) = (usize::from(size.width), usize::from(size.height));
        let stride = w.checked_mul(4)?;
        if image.as_bytes(0)?.len() != stride.checked_mul(h)? {
            return None;
        }
        let (xs, ys) = grid.edges();
        let x = spans(xs, w, clip)?;
        let y = spans(ys, h, (0., height))?;
        *budget = budget.checked_sub(x.len().checked_mul(y.len())?)?;
        Some(Self {
            image,
            x,
            y,
            stride,
            plane,
        })
    }

    fn visit(&self, mut draw: impl FnMut(&Span, &Span, u32)) {
        let Some(data) = self.image.as_bytes(0) else {
            return;
        };
        for y in &self.y {
            for x in &self.x {
                // Validated dimensions and immutable selected buffer. No
                // premultiplication, even for a nearly transparent swatch.
                let i = y.index * self.stride + 4 * x.index;
                let rgba = self.plane.texel(&data[i..i + 4]);
                if rgba & 255 != 0 {
                    draw(x, y, rgba);
                }
            }
        }
    }
}

pub(super) struct View([Option<Layer>; 2]);

impl View {
    pub(super) fn prepare(b: &Browser, p: &Photo, area: (f32, f32)) -> Option<Self> {
        #[cfg(debug_assertions)]
        b.cell_counts.set([0; 2]);
        if !b.crisp {
            return None;
        }
        Self::at(b, p, area, b.zoom, b.offset)
    }

    fn at(b: &Browser, p: &Photo, area: (f32, f32), zoom: f32, offset: (f32, f32)) -> Option<Self> {
        let mode = b.repeat_for(p);
        let other = b.reference_photo(p);
        let split = if other.is_some() {
            area.0 * b.split
        } else {
            0.
        };
        if !matches!(p.source, PixelSource::Image)
            || !(0. ..=area.0).contains(&split)
            || !(area.0 > 0. && area.1 > 0.)
            || !area.0.is_finite()
            || !area.1.is_finite()
        {
            return None;
        }
        let pair = b.pick_sources();
        let mut budget = MAX_CELLS;
        let mut layers = [None, None];
        for (side, photo, clip) in [(0, other, (0., split)), (1, Some(p), (split, area.0))] {
            if clip.1 > clip.0 {
                let photo = photo?;
                if !matches!(photo.source, PixelSource::Image) {
                    return None;
                }
                let grid = Grid::new(photo, area, zoom, offset, mode)?;
                let (image, plane) = b.channels.point_image(pair, photo, side);
                layers[side] = Some(Layer::new(image, grid, clip, area.1, &mut budget, plane)?);
            }
        }
        let visible = layers
            .iter()
            .flatten()
            .any(|layer| !layer.x.is_empty() && !layer.y.is_empty());
        visible.then_some(Self(layers))
    }

    pub(super) fn display(&mut self, side: usize, _b: &Browser) -> Div {
        let base = div().absolute().top_0().left_0().size_full();
        let Some(layer) = self.0[side].take() else {
            return base;
        };
        #[cfg(debug_assertions)]
        let painted = _b.cell_counts.clone();
        base.child(
            canvas(
                |_, _, _| {},
                move |bounds: Bounds<Pixels>, _, window, _| {
                    #[cfg(debug_assertions)]
                    let mut count = 0;
                    layer.visit(|x, y, rgba| {
                        // Snap adjoining edges, not widths, so fractional pan and
                        // fractional DPI cannot open a hairline between cells.
                        let a = window.pixel_snap_point(bounds.origin + point(px(x.lo), px(y.lo)));
                        let b = window.pixel_snap_point(bounds.origin + point(px(x.hi), px(y.hi)));
                        if a.x < b.x && a.y < b.y {
                            window.paint_quad(gpui::fill(
                                Bounds::new(a, gpui::size(b.x - a.x, b.y - a.y)),
                                gpui::rgba(rgba),
                            ));
                            #[cfg(debug_assertions)]
                            {
                                count += 1;
                            }
                        }
                    });
                    #[cfg(debug_assertions)]
                    {
                        let mut counts = painted.get();
                        counts[side] = count;
                        painted.set(counts);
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

fn enlargement(b: &Browser, p: &Photo, area: (f32, f32)) -> Option<(f32, (f32, f32))> {
    // Keep an already useful zoom and pan. Otherwise increase both sides
    // around the view center until even the finer side is safely legible.
    if View::at(b, p, area, b.zoom, b.offset).is_some() {
        return Some((b.zoom, b.offset));
    }
    let mode = b.repeat_for(p);
    let other = b.reference_photo(p);
    let mut scale = mode.scale(p, area);
    if let Some(a) = other.filter(|_| b.split > 0.) {
        let left = mode.scale(a, area);
        scale = if b.split >= 1. { left } else { left.min(scale) };
    }
    let pitch = (area.0 * area.1 / 2400.).sqrt().max(12.);
    let zoom = (pitch / scale).max(b.zoom);
    if !zoom.is_finite() || zoom > MAX_ZOOM || b.zoom <= 0. {
        return None;
    }
    let factor = zoom / b.zoom;
    let offset = (b.offset.0 * factor, b.offset.1 * factor);
    if View::at(b, p, area, zoom, offset).is_some() {
        return Some((zoom, offset));
    }
    // A pan can leave the current viewport entirely outside the source.
    View::at(b, p, area, zoom, (0., 0.))?;
    Some((zoom, (0., 0.)))
}

fn actual(
    b: &Browser,
    ratio: f32,
    left: bool,
    title: &'static str,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let id = if left {
        "repeat-actual-left"
    } else {
        "repeat-actual"
    };
    let pair = b.pick_sources();
    let repeat = b.repeat;
    let split = b.split;
    repeat::measure(
        id,
        tool(
            if left { "pixel-left" } else { "pixel-output" },
            title,
            false,
        )
        .flex_none()
        .tooltip(crate::app::perf::tip(
            "Center at 100% of this side’s decoded pixels. Both sides zoom together.",
        ))
        .on_click(cx.listener(move |s, _, _, cx| {
            let b = &mut s.editor.outputs;
            if pair != b.pick_sources()
                || repeat != b.repeat
                || split != b.split
                || !ratio.is_finite()
                || ratio <= 0.
            {
                return;
            }
            b.offset = (0., 0.);
            b.zoom = 1. / ratio;
            b.drag = None;
            b.probe = None;
            b.crisp = false;
            cx.notify()
        })),
        cx,
    )
}

fn actual_scales(b: &Browser, p: &Photo, area: (f32, f32)) -> (Option<f32>, f32, String) {
    let (ratio, label) = b.image_scale(p, area);
    let reference = b
        .reference_photo(p)
        .filter(|_| b.split > 0. && b.split < 1.)
        .map(|r| b.repeat_for(p).scale(r, area))
        .filter(|&r| r != ratio);
    (reference, ratio, label)
}

pub(super) fn controls(
    b: &Browser,
    p: &Photo,
    area: (f32, f32),
    active: bool,
    cx: &mut Context<StudioApp>,
) -> Div {
    let (reference, ratio, label_text) = actual_scales(b, p, area);
    let other = b
        .reference_photo(p)
        .filter(|_| b.split > 0. && b.split < 1.);
    let reviewed = b.loaded.as_ref().is_some_and(|d| d.comparison.is_some());
    let mut bar = row().flex_none();
    if let Some(left) = reference {
        bar = bar.child(actual(
            b,
            left,
            true,
            if reviewed { "Current 1:1" } else { "A 1:1" },
            cx,
        ));
    }
    let title = if reference.is_none() {
        "1:1"
    } else if reviewed {
        "Proposed 1:1"
    } else {
        "B 1:1"
    };
    bar = bar
        .child(actual(b, ratio, false, title, cx))
        .child(label(label_text).flex_none());
    let Some(pair) = b.pick_sources() else {
        return bar;
    };
    if other.is_some_and(|r| !matches!(r.source, PixelSource::Image)) {
        return bar;
    }
    let reduced = |p: &Photo| {
        let size = p.image.size(0);
        size.width.0 as u32 != p.width || size.height.0 as u32 != p.height
    };
    let reduced = reduced(p) || other.is_some_and(reduced);
    let hint = if active {
        "Return to smooth filtering at this zoom"
    } else {
        "Show sharp pixel edges. Dense images zoom in around the center."
    };
    let title = if reduced { "Preview pixels" } else { "Pixels" };
    let title = if b.crisp && !active {
        format!("{title} +")
    } else {
        title.into()
    };
    let repeat = b.repeat;
    let split = b.split;
    let button = tool("crisp-output", title, active)
        .flex_none()
        .whitespace_nowrap()
        .tooltip(crate::app::perf::tip(hint))
        .on_click(cx.listener(move |s, _, _, cx| {
            let b = &mut s.editor.outputs;
            if b.pick_sources() != Some(pair) || b.split != split || b.repeat != repeat {
                return;
            }
            let Some(p) = b.loaded.as_ref().and_then(|data| data.photo.as_ref()) else {
                return;
            };
            if active {
                b.crisp = false;
            } else if let Some((zoom, offset)) = enlargement(b, p, area) {
                b.zoom = zoom;
                b.offset = offset;
                b.crisp = true;
            }
            b.drag = None;
            b.probe = None;
            cx.notify();
        }));
    bar.child(repeat::measure("crisp-output", button, cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use repeat::Repeat;

    fn photo(width: u32, height: u32) -> Photo {
        let buffer = image::RgbaImage::from_fn(width, height, |x, y| {
            let transparent = width == 16 && (x, y) == (3, 3);
            image::Rgba([211, y as u8, x as u8, if transparent { 0 } else { 181 }])
        });
        Photo {
            edges: None,
            source: PixelSource::Image,
            width,
            height,
            name: "pixels".into(),
            alpha: true,
            image: Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
        }
    }

    fn browser() -> Browser {
        let mut b = Browser::default();
        b.reset();
        b
    }

    #[test]
    fn smooth_default_and_unequal_pair_skip_hidden_texels_and_preserve_alpha() {
        let mut b = browser();
        let p = photo(32, 16);
        b.reference = Some(photo(16, 8));
        let area = (695., 559.);
        assert!(View::prepare(&b, &p, area).is_none());
        b.crisp = true;
        assert_eq!(enlargement(&b, &p, area), Some((1., (0., 0.))));
        for (pan, counts) in [((0., 0.), [63, 256]), ((18., -11.), [63, 272])] {
            b.offset = pan;
            let view = View::prepare(&b, &p, area).unwrap();
            for (side, layer) in view.0.iter().enumerate() {
                let mut n = 0;
                layer.as_ref().unwrap().visit(|x, y, rgba| {
                    n += 1;
                    assert_eq!(rgba.to_be_bytes(), [x.index as u8, y.index as u8, 211, 181]);
                    if side == 0 {
                        assert!(x.hi <= 347.5);
                        assert_ne!((x.index, y.index), (3, 3));
                    } else {
                        assert!(x.lo >= 347.5);
                    }
                });
                assert_eq!(n, counts[side]);
            }
        }
        for split in [0., 1.] {
            b.split = split;
            let view = View::prepare(&b, &p, area).unwrap();
            assert_eq!(view.0[0].is_some(), split == 1.);
            assert_eq!(view.0[1].is_some(), split == 0.);
        }
    }

    #[test]
    fn either_side_can_anchor_one_to_one_without_losing_the_shared_wipe() {
        let mut b = browser();
        let p = photo(32, 16);
        let area = (640., 400.);
        b.reference = Some(photo(16, 8));
        b.repeat = Repeat::Two;
        let (left, right, _) = actual_scales(&b, &p, area);
        b.zoom = 1. / left.unwrap();
        assert_eq!(b.image_scale(&p, area).1, "100% / 50%");
        b.zoom = 1. / right;
        assert_eq!(b.image_scale(&p, area).1, "200% / 100%");
        b.split = 1.;
        assert_eq!(actual_scales(&b, &p, area), (None, 20., "200%".into()));
        b.split = 0.;
        assert_eq!(actual_scales(&b, &p, area), (None, 10., "100%".into()));
    }

    #[test]
    fn clipped_fractional_tiles_align_with_hover_sampling_and_have_no_gaps() {
        let p = photo(16, 8);
        let area = (375.25, 297.5);
        let mut b = browser();
        b.crisp = true;
        b.zoom = 1.55;
        b.offset = (13.375, -22.125);
        for mode in [Repeat::Single, Repeat::Two, Repeat::Three] {
            b.repeat = mode;
            let grid = Grid::new(&p, area, b.zoom, b.offset, mode).unwrap();
            let view = View::prepare(&b, &p, area).unwrap();
            let layer = view.0[1].as_ref().unwrap();
            for (axis, limit) in [(&layer.x, area.0), (&layer.y, area.1)] {
                assert!(!axis.is_empty());
                assert!(axis
                    .iter()
                    .all(|s| s.lo >= 0. && s.lo < s.hi && s.hi <= limit));
                assert!(axis.windows(2).all(|pair| pair[0].hi == pair[1].lo));
            }
            for x in &layer.x {
                for y in &layer.y {
                    let at = ((x.lo + x.hi) * 0.5, (y.lo + y.hi) * 0.5);
                    assert_eq!(grid.pixel(at), Some((x.index, y.index)));
                }
            }
        }
    }

    #[test]
    fn over_budget_or_minified_cells_never_mix_with_an_unfiltered_layer() {
        let mut b = browser();
        b.crisp = true;
        let p = photo(65, 65);
        assert!(View::prepare(&b, &p, (520., 520.)).is_none());
        assert!(View::prepare(&b, &photo(64, 64), (512., 512.)).is_some());
        b.reference = Some(photo(16, 8));
        let area = (303., 201.);
        assert!(View::prepare(&b, &p, area).is_none());
        b.offset = (3., -2.);
        let (zoom, offset) = enlargement(&b, &p, area).unwrap();
        assert!(zoom > 1.);
        assert_eq!(offset, (3. * zoom, -2. * zoom));
        assert!(View::at(&b, &p, area, zoom, offset).is_some());
        b.reference.as_mut().unwrap().source = PixelSource::Animation;
        assert!(View::at(&b, &p, area, zoom, offset).is_none());
        assert!(enlargement(&b, &p, area).is_none());
        b.split = 0.;
        assert!(View::at(&b, &p, area, zoom, offset).is_some());
        for bad in [f32::NAN, f32::INFINITY, -1., 0.] {
            assert!(View::at(&b, &p, (bad, 100.), zoom, offset).is_none());
        }
        assert!(spans(&[0., 32768.], 4097, (0., 32768.)).is_none());
        assert!(spans(&[0., f32::INFINITY], 4, (0., 100.)).is_none());
    }
}
