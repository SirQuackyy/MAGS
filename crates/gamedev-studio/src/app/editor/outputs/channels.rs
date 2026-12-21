//! Read-only views of the decoded stills. Keep the source textures for 1:1,
//! pinned RGBA samples, and approval. Both sides change channels together.
use super::*;
use gpui::ImageId;
use std::sync::Weak;

mod mip;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Plane {
    #[default]
    Color,
    Red,
    Green,
    Blue,
    Alpha,
}

impl Plane {
    fn offset(self) -> Option<usize> {
        match self {
            Self::Color => None,
            Self::Red => Some(2),
            Self::Green => Some(1),
            Self::Blue => Some(0),
            Self::Alpha => Some(3),
        }
    }

    pub(super) fn texel(self, bgra: &[u8]) -> u32 {
        if let Some(offset) = self.offset() {
            let value = bgra[offset];
            u32::from_be_bytes([value, value, value, 255])
        } else {
            u32::from_be_bytes([bgra[2], bgra[1], bgra[0], bgra[3]])
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Display {
    plane: Plane,
    mip: u8,
}

type Pair = (ImageId, Option<ImageId>);

#[derive(Default)]
pub(super) struct Channels {
    ready: Option<View>,
    pending: Option<Arc<()>>,
    failed: bool,
}

struct View {
    pair: Pair,
    display: Display,
    layers: [Option<Arc<RenderImage>>; 2],
}

impl Channels {
    fn view(&self, pair: Option<Pair>) -> Option<&View> {
        self.ready.as_ref().filter(|view| Some(view.pair) == pair)
    }

    fn display(&self, pair: Option<Pair>) -> Display {
        self.view(pair)
            .map_or_else(Display::default, |view| view.display)
    }

    pub(super) fn point_image(
        &self,
        pair: Option<Pair>,
        p: &Photo,
        side: usize,
    ) -> (Arc<RenderImage>, Plane) {
        let display = self.display(pair);
        if display.mip > 0 {
            (self.image(pair, p, side), Plane::Color)
        } else {
            (p.image.clone(), display.plane)
        }
    }

    pub(super) fn image(&self, pair: Option<Pair>, p: &Photo, side: usize) -> Arc<RenderImage> {
        self.view(pair)
            .and_then(|view| view.layers[side].clone())
            .unwrap_or_else(|| p.image.clone())
    }

    pub(super) fn clear(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(view) = self.ready.take() {
            for image in view.layers.into_iter().flatten() {
                cx.drop_image(image, None);
            }
        }
        self.pending = None;
        self.failed = false;
    }
}

pub(super) fn available(b: &Browser, p: &Photo) -> bool {
    matches!(p.source, PixelSource::Image)
        && b.reference_photo(p)
            .is_none_or(|r| matches!(r.source, PixelSource::Image))
}

// A smooth overview owns at most 4 MiB per side. Sample before composition so
// very low alpha and RGB in fully transparent source pixels remain inspectable.
fn layer(image: &RenderImage, offset: usize, ticket: &Weak<()>) -> Option<Arc<RenderImage>> {
    let size = image.size(0);
    let (width, height) = (u32::from(size.width), u32::from(size.height));
    let data = image.as_bytes(0)?;
    if width == 0 || height == 0 || data.len() != width as usize * height as usize * 4 {
        return None;
    }
    let edge = width.max(height).max(1024);
    let (w, h) = ((width * 1024 / edge).max(1), (height * 1024 / edge).max(1));
    let mut result = image::RgbaImage::new(w, h);
    for (y, row) in result.rows_mut().enumerate() {
        if ticket.strong_count() == 0 {
            return None;
        }
        let start = y * height as usize / h as usize * width as usize * 4;
        for (x, target) in row.enumerate() {
            let value = data[start + (x * width as usize / w as usize) * 4 + offset];
            *target = image::Rgba([value, value, value, 255]);
        }
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(result)])))
}

fn select(
    app: &mut StudioApp,
    pair: Pair,
    expected: Display,
    display: Display,
    cx: &mut Context<StudioApp>,
) {
    let Some(scope) = OutputScope::capture(app) else {
        return;
    };
    let b = &mut app.editor.outputs;
    if b.channels.pending.is_some()
        || b.pick_sources() != Some(pair)
        || b.channels.display(Some(pair)) != expected
        || expected == display
    {
        return;
    }
    let Some(p) = b.loaded.as_ref().and_then(|loaded| loaded.photo.as_ref()) else {
        return;
    };
    if !available(b, p) || display.mip > mip::max_level(b, p) {
        return;
    }
    if display == Display::default() {
        b.channels.clear(cx);
        cx.notify();
        return;
    }
    let reference = b.reference_photo(p).map(|r| r.image.clone());
    let proposed = p.image.clone();
    let ticket = Arc::new(());
    let current = Arc::downgrade(&ticket);
    b.channels.pending = Some(ticket);
    b.channels.failed = false;
    cx.notify();
    cx.spawn(async move |app, cx| {
        let worker = current.clone();
        let result = cx
            .background_executor()
            .spawn(async move {
                let prepare = |image: &RenderImage| match (display.mip, display.plane.offset()) {
                    (0, Some(offset)) => layer(image, offset, &worker),
                    (0, None) => None,
                    (level, offset) => mip::layer(image, level, offset, &worker),
                };
                let right = prepare(&proposed)?;
                let left = match reference {
                    Some(reference) => Some(prepare(&reference)?),
                    None => None,
                };
                Some(View {
                    pair,
                    display,
                    layers: [left, Some(right)],
                })
            })
            .await;
        let _ = app.update(cx, |app, cx| {
            if !scope.current(app) {
                return;
            }
            let b = &mut app.editor.outputs;
            if !b
                .channels
                .pending
                .as_ref()
                .is_some_and(|t| current.as_ptr() == Arc::as_ptr(t))
            {
                return;
            }
            b.channels.pending = None;
            if b.pick_sources() != Some(pair) {
                cx.notify();
                return;
            }
            if let Some(view) = result {
                b.channels.clear(cx);
                b.channels.ready = Some(view);
            } else {
                b.channels.failed = true;
            }
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn controls(
    b: &Browser,
    scope: &Option<OutputScope>,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let mut bar = row()
        .id("still-display-controls")
        .gap(px(2.))
        .px_1()
        .overflow_x_scroll();
    let Some(pair) = b.pick_sources() else {
        return bar;
    };
    let active = b.channels.display(Some(pair));
    let busy = b.channels.pending.is_some();
    for (p, id, title, tip, width) in [
        (
            Plane::Color,
            "preview-rgba",
            "RGBA",
            "Color and transparency",
            39.,
        ),
        (Plane::Red, "preview-red", "R", "Red channel", 19.),
        (Plane::Green, "preview-green", "G", "Green channel", 19.),
        (Plane::Blue, "preview-blue", "B", "Blue channel", 19.),
        (
            Plane::Alpha,
            "preview-alpha",
            "A",
            "Alpha channel · Black is transparent, white is opaque",
            19.,
        ),
    ] {
        bar = bar.child(repeat::measure(
            id,
            tool(id, title, p == active.plane)
                .px_0()
                .w(px(width))
                .justify_center()
                .flex_none()
                .opacity(if busy { 0.6 } else { 1. })
                .tooltip(crate::app::perf::tip(tip))
                .on_click(OutputScope::click(scope, cx, move |app, _, cx| {
                    select(app, pair, active, Display { plane: p, ..active }, cx)
                })),
            cx,
        ));
    }
    let max_level = b
        .loaded
        .as_ref()
        .and_then(|d| d.photo.as_ref())
        .map_or(0, |p| mip::max_level(b, p));
    if max_level > 0 {
        let mut step = |id, title, level, allowed| {
            repeat::measure(
                id,
                tool(id, title, false)
                    .w(px(19.))
                    .px_0()
                    .justify_center()
                    .flex_none()
                    .opacity(if allowed && !busy { 1. } else { 0.4 })
                    .tooltip(crate::app::perf::tip(
                        "Source mip estimate · Box-filtered preview before Unity import. The pixel probe and 1:1 refer to the original image.",
                    ))
                    .on_click(OutputScope::click(scope, cx, move |app, _, cx| {
                        if allowed {
                            select(app, pair, active, Display { mip: level, ..active }, cx)
                        }
                    })),
                cx,
            )
        };
        bar = bar
            .child(step(
                "preview-mip-previous",
                "−",
                active.mip.saturating_sub(1),
                active.mip > 0,
            ))
            .child(label(format!("Source mip {}", active.mip)).flex_none())
            .child(step(
                "preview-mip-next",
                "+",
                active.mip + 1,
                active.mip < max_level,
            ));
    }
    if busy {
        bar = bar.child(label("Preparing…").min_w_0().truncate());
    } else if b.channels.failed {
        bar = bar.child(label("Preview unavailable").min_w_0().truncate());
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_rgb_and_alpha_are_separate_and_source_stays_unchanged() {
        let original = [77, 33, 11, 0, 64, 0, 255, 129];
        let frame = image::RgbaImage::from_raw(2, 1, original.to_vec()).unwrap();
        let input = RenderImage::new(vec![image::Frame::new(frame)]);
        let ticket = Arc::new(());
        for (plane, a, b) in [
            (Plane::Red, 11, 255),
            (Plane::Green, 33, 0),
            (Plane::Blue, 77, 64),
            (Plane::Alpha, 0, 129),
        ] {
            let view = layer(&input, plane.offset().unwrap(), &Arc::downgrade(&ticket)).unwrap();
            assert_eq!(view.as_bytes(0).unwrap(), &[a, a, a, 255, b, b, b, 255]);
            assert_eq!(plane.texel(&original[..4]).to_be_bytes(), [a, a, a, 255]);
        }
        assert_eq!(
            Plane::Color.texel(&original[..4]).to_be_bytes(),
            [11, 33, 77, 0]
        );
        assert_eq!(input.as_bytes(0).unwrap(), &original);
        let expired = Arc::downgrade(&ticket);
        drop(ticket);
        assert!(layer(&input, 0, &expired).is_none());
    }

    #[test]
    fn smooth_overview_is_bounded_and_view_requires_the_exact_pair() {
        let image = RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(4096, 256))]);
        let ticket = Arc::new(());
        let reduced = layer(&image, 3, &Arc::downgrade(&ticket)).unwrap();
        assert_eq!(
            (
                u32::from(reduced.size(0).width),
                u32::from(reduced.size(0).height)
            ),
            (1024, 64)
        );
        let pair = (image.id, Some(reduced.id));
        let state = Channels {
            ready: Some(View {
                pair,
                display: Display {
                    plane: Plane::Alpha,
                    mip: 0,
                },
                layers: [Some(reduced), None],
            }),
            ..Default::default()
        };
        assert_eq!(state.display(Some(pair)).plane, Plane::Alpha);
        assert_eq!(state.display(Some((image.id, None))).plane, Plane::Color);
    }
}
