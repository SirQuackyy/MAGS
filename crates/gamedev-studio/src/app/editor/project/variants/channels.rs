//! Read-only grayscale inspection. Create small, opaque channel views on the
//! same worker as the ordinary preview. Never route these bytes to staging.
use super::*;
use image::{Rgba, RgbaImage};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Plane {
    #[default]
    Color,
    Red,
    Green,
    Blue,
    Alpha,
}

const PLANES: [(Plane, &str, &str, &str); 5] = [
    (Plane::Color, "rgba", "RGBA", "Full color and transparency"),
    (Plane::Red, "red", "R", "Red channel"),
    (Plane::Green, "green", "G", "Green channel"),
    (Plane::Blue, "blue", "B", "Blue channel"),
    (
        Plane::Alpha,
        "alpha",
        "A",
        "Alpha · black is transparent, white is opaque",
    ),
];

impl Plane {
    fn index(self) -> Option<usize> {
        match self {
            Self::Color => None,
            Self::Red => Some(0),
            Self::Green => Some(1),
            Self::Blue => Some(2),
            Self::Alpha => Some(3),
        }
    }
}

pub(super) struct Channels([Arc<RenderImage>; 4]);

fn intensity(source: &RgbaImage, i: usize) -> RgbaImage {
    RgbaImage::from_fn(source.width(), source.height(), |x, y| {
        let v = source.get_pixel(x, y)[i];
        Rgba([v, v, v, 255])
    })
}

impl Channels {
    pub(super) fn prepare(preview: &RgbaImage) -> Self {
        // At most 4 × 384 × 288 × 4 bytes per variant. Preserve aspect ratio.
        let (width, height) = preview.dimensions();
        let scale = (384. / width as f64).min(288. / height as f64).min(1.);
        let small = image::imageops::thumbnail(
            preview,
            ((width as f64 * scale).round() as u32).max(1),
            ((height as f64 * scale).round() as u32).max(1),
        );
        Self(std::array::from_fn(|i| recipe::image(intensity(&small, i))))
    }

    pub(super) fn image(&self, plane: Plane) -> Option<Arc<RenderImage>> {
        plane.index().map(|index| self.0[index].clone())
    }

    pub(super) fn release(&self, cx: &mut Context<StudioApp>) {
        for image in &self.0 {
            cx.drop_image(image.clone(), None);
        }
    }
}

impl StudioApp {
    pub(super) fn channel_controls(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.editor.variants;
        let mut rail = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .p_1()
            .rounded_md()
            .bg(rgb(0x161c26));
        for (plane, id, title, tip) in PLANES {
            let control = measure(
                self,
                id,
                button(id, title, if v.plane == plane { ACCENT } else { MUTED }),
            )
            .py_1()
            .tooltip(crate::app::perf::tip(tip))
            .on_click(cx.listener(move |s, _, _, cx| {
                let v = &mut s.editor.variants;
                if v.busy.is_none()
                    && v.set
                        .as_ref()
                        .is_some_and(|set| set.kind == AssetKind::Sprite)
                {
                    v.plane = plane;
                    cx.notify();
                }
            }));
            rail = rail.child(control);
        }
        let hint = match v.plane {
            Plane::Color => "Color and transparency",
            Plane::Red => "Red preview · Output stays RGBA",
            Plane::Green => "Green preview · Output stays RGBA",
            Plane::Blue => "Blue preview · Output stays RGBA",
            Plane::Alpha => "Alpha · White is opaque, black is transparent",
        };
        rail.child(div().flex_1().min_w_0()).child(
            label(hint)
                .id("channel-hint")
                .text_xs()
                .truncate()
                .text_color(rgb(0xa5c3ff))
                .tooltip(crate::app::perf::tip(hint)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channels_are_opaque_grayscale_even_for_hidden_rgb() {
        let input = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([11, 33, 77, 0])
            } else {
                Rgba([255, 0, 64, 129])
            }
        });
        let original = input.clone();
        assert_eq!(Plane::Color.index(), None);
        for (i, (mode, _, _, _)) in PLANES[1..].iter().enumerate() {
            assert_eq!(mode.index(), Some(i));
            let out = intensity(&input, i);
            for x in 0..2 {
                let v = original.get_pixel(x, 0)[i];
                assert_eq!(*out.get_pixel(x, 0), Rgba([v, v, v, 255]));
            }
        }
        assert_eq!(input, original);
    }
}
