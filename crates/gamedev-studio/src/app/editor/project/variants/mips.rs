//! Reference PNG mips for visual inspection. The import uses the original
//! variant bytes and the project's actual texture settings.
use super::*;
use image::{Rgba, RgbaImage};
use std::sync::LazyLock;

pub(super) struct Mips {
    base: (u32, u32),
    levels: Vec<Level>,
}

struct Level {
    size: (u32, u32),
    color: Arc<RenderImage>,
    channels: channels::Channels,
}

static SRGB: LazyLock<[u16; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let x = i as f64 / 255.;
        let linear = if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        };
        (linear * 65535.).round() as u16
    })
});

fn encode(value: u16) -> u8 {
    let i = SRGB.partition_point(|sample| *sample < value);
    if i > 0 && (value - SRGB[i - 1]) < (SRGB[i] - value) {
        (i - 1) as u8
    } else {
        i as u8
    }
}

fn halve(source: &RgbaImage) -> RgbaImage {
    let (w, h) = source.dimensions();
    let size = ((w / 2).max(1), (h / 2).max(1));
    RgbaImage::from_fn(size.0, size.1, |x, y| {
        // Partition odd edges over the destination so no texels disappear.
        let (left, right) = (x * w / size.0, (x + 1) * w / size.0);
        let (top, bottom) = (y * h / size.1, (y + 1) * h / size.1);
        let mut weighted = [0u64; 3];
        let mut alpha = 0u64;
        for sy in top..bottom {
            for sx in left..right {
                let pixel = source.get_pixel(sx, sy);
                let opacity = u64::from(pixel[3]);
                for (accumulator, sample) in weighted.iter_mut().zip(pixel.0) {
                    *accumulator += u64::from(SRGB[sample as usize]) * opacity;
                }
                alpha += opacity;
            }
        }
        if alpha == 0 {
            return Rgba([0; 4]);
        }
        let samples = u64::from((right - left) * (bottom - top));
        let [r, g, b] = weighted.map(|value| encode(((value + alpha / 2) / alpha) as u16));
        Rgba([r, g, b, ((alpha + samples / 2) / samples) as u8])
    })
}

impl Mips {
    pub(super) fn prepare(mut pixels: RgbaImage) -> Option<Self> {
        let base = pixels.dimensions();
        let mut levels = Vec::new();
        while pixels.dimensions() != (1, 1) {
            pixels = halve(&pixels);
            let (w, h) = pixels.dimensions();
            let scale = (320. / f64::from(w)).min(240. / f64::from(h)).min(1.);
            let preview = image::imageops::thumbnail(
                &pixels,
                ((f64::from(w) * scale).round() as u32).max(1),
                ((f64::from(h) * scale).round() as u32).max(1),
            );
            levels.push(Level {
                size: (w, h),
                channels: channels::Channels::prepare(&preview),
                color: recipe::image(preview),
            });
        }
        (!levels.is_empty()).then_some(Self { base, levels })
    }

    pub(super) fn level(&self, preferred: usize) -> usize {
        preferred.min(self.levels.len())
    }

    pub(super) fn image(
        &self,
        selected: usize,
        plane: channels::Plane,
    ) -> Option<Arc<RenderImage>> {
        let level = self.levels.get(self.level(selected).checked_sub(1)?)?;
        Some(
            level
                .channels
                .image(plane)
                .unwrap_or_else(|| level.color.clone()),
        )
    }

    pub(super) fn release(&self, cx: &mut Context<StudioApp>) {
        for level in &self.levels {
            level.channels.release(cx);
            cx.drop_image(level.color.clone(), None);
        }
    }

    pub(super) fn size(&self, selected: usize) -> (u32, u32) {
        selected
            .checked_sub(1)
            .map_or(self.base, |i| self.levels[i].size)
    }
}

impl StudioApp {
    pub(super) fn mip_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let v = &self.editor.variants;
        let set = v.set.as_ref()?;
        let mips = set.takes[v.selected].mips.as_ref()?;
        let selection = v.selected;
        let level = mips.level(v.mip);
        let (w, h) = mips.size(level);
        let mut rail = row().gap_1().child(label(format!("Mip {level} · {w} × {h} px"))
            .id("mip-caption")
            .tooltip(crate::app::perf::tip(
                "Reference PNG mip · sRGB color and alpha averaged · Unity import uses its texture settings."
            )));
        for (id, title, step) in [
            ("mip-finer", "Finer", level.checked_sub(1)),
            (
                "mip-coarser",
                "Coarser",
                (level < mips.levels.len()).then_some(level + 1),
            ),
        ] {
            let witness = Arc::downgrade(set);
            let control = measure(
                self,
                id,
                button(id, title, if step.is_some() { ACCENT } else { MUTED }),
            )
            .py_1()
            .when_some(step, |control, next| {
                control.on_click(cx.listener(move |s, _, _, cx| {
                    let v = &mut s.editor.variants;
                    if v.selected == selection
                        && v.busy.is_none()
                        && v.decision.pending.is_none()
                        && v.set
                            .as_ref()
                            .is_some_and(|set| witness.ptr_eq(&Arc::downgrade(set)))
                        && v.set
                            .as_ref()
                            .and_then(|s| s.takes[v.selected].mips.as_ref())
                            .is_some_and(|m| m.level(v.mip) == level && m.level(next) == next)
                    {
                        v.mip = next;
                        cx.notify();
                    }
                }))
            });
            rail = rail.child(control);
        }
        Some(rail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_mips_preserve_odd_edges_and_do_not_bleed_invisible_rgb() {
        let pixels =
            RgbaImage::from_raw(3, 1, vec![0, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 255]).unwrap();
        assert_eq!(*halve(&pixels).get_pixel(0, 0), Rgba([255, 0, 0, 170]));
        let pixels = RgbaImage::from_raw(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]).unwrap();
        assert_eq!(*halve(&pixels).get_pixel(0, 0), Rgba([188, 188, 188, 255]));
    }

    #[test]
    fn preparing_nonsquare_mips_keeps_real_dimensions_under_the_display_limit() {
        let mips = Mips::prepare(RgbaImage::new(9, 4)).unwrap();
        assert_eq!(mips.size(0), (9, 4));
        assert_eq!(
            (1..=3).map(|i| mips.size(i)).collect::<Vec<_>>(),
            [(4, 2), (2, 1), (1, 1)]
        );
        assert_eq!(mips.level(20), 3);
        assert!(mips.image(0, channels::Plane::Color).is_none());
        assert!(mips.image(3, channels::Plane::Alpha).is_some());
        assert!(Mips::prepare(RgbaImage::new(1, 1)).is_none());
        let strip = Mips::prepare(RgbaImage::new(1, 4096)).unwrap();
        assert_eq!(strip.size(1), (1, 2048));
        assert!(strip.image(1, channels::Plane::Color).is_some());
    }
}
