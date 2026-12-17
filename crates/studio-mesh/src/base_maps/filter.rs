//! One mip chain per decoded source, shared across primitives and both renderers.
//! RGB is sRGB on disk. Downsample in linear light and leave alpha linear.
use super::{linear, Surface};
use glam::{Vec2, Vec4};
use gltf::texture::MinFilter;
use image::{Rgba, RgbaImage};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Filter {
    pub(crate) nearest: bool,
    pub(crate) blend_levels: bool,
    pub(super) mips: bool,
}

impl Filter {
    pub(super) fn from_sampler(min: Option<MinFilter>) -> Self {
        use MinFilter::*;
        let mode = min.unwrap_or(Linear);
        Self {
            nearest: matches!(mode, Nearest | NearestMipmapNearest | NearestMipmapLinear),
            blend_levels: matches!(mode, NearestMipmapLinear | LinearMipmapLinear),
            mips: !matches!(mode, Nearest | Linear),
        }
    }
}

fn encode(c: f32) -> u8 {
    let x = if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    };
    (x * 255.).round() as u8
}

fn half(image: &RgbaImage) -> RgbaImage {
    let (w, h) = image.dimensions();
    let (nx, ny) = ((w / 2).max(1), (h / 2).max(1));
    RgbaImage::from_fn(nx, ny, |x, y| {
        // Integrate each footprint including fractional edge pixels for odd sizes.
        let (l, r) = (x * w, (x + 1) * w);
        let (t, b) = (y * h, (y + 1) * h);
        let mut sum = Vec4::ZERO;
        for row in t / ny..b.div_ceil(ny) {
            let dy = b.min((row + 1) * ny) - t.max(row * ny);
            for col in l / nx..r.div_ceil(nx) {
                let dx = r.min((col + 1) * nx) - l.max(col * nx);
                let [r, g, b, a] = image.get_pixel(col, row).0;
                sum += Vec4::new(linear(r), linear(g), linear(b), a as f32) * (dx * dy) as f32;
            }
        }
        sum /= (w * h) as f32;
        Rgba([
            encode(sum.x),
            encode(sum.y),
            encode(sum.z),
            sum.w.round() as u8,
        ])
    })
}

// The decoder bounds each dimension at 4096 and all originals at 16M pixels.
// Successive levels contain at most half the pixels of the previous level.
pub(super) fn chain(source: &RgbaImage) -> Vec<RgbaImage> {
    let mut out = Vec::new();
    loop {
        let last = out.last().unwrap_or(source);
        if last.dimensions() == (1, 1) {
            return out;
        }
        out.push(half(last));
    }
}

impl Surface {
    pub(crate) fn needs_footprint(&self) -> bool {
        self.nearest != self.min.nearest || !self.mips.is_empty()
    }

    pub(crate) fn sample_grad(&self, st: Vec2, dx: Vec2, dy: Vec2) -> Vec4 {
        let size = Vec2::new(self.pixels.width() as f32, self.pixels.height() as f32);
        let rho2 = (dx * size)
            .length_squared()
            .max((dy * size).length_squared());
        if rho2 <= 1. || !rho2.is_finite() {
            return self.sample(st);
        }
        let get = |level: usize| {
            let pixels = if level == 0 {
                &*self.pixels
            } else {
                &self.mips[level - 1]
            };
            self.sample_at(pixels, st, self.min.nearest)
        };
        if self.mips.is_empty() {
            return get(0);
        }
        let lod = (0.5 * rho2.log2()).min(self.mips.len() as f32);
        if !self.min.blend_levels || lod.fract() == 0. {
            return get(lod.round() as usize);
        }
        let level = lod as usize;
        get(level).lerp(get(level + 1), lod.fract())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mip_edges_contribute_in_linear_light_and_alpha_stays_linear() {
        let image = RgbaImage::from_fn(3, 1, |x, _| {
            Rgba([if x == 2 { 255 } else { 0 }, 0, 255, (x * 90) as u8])
        });
        let levels = chain(&image);
        assert_eq!(levels.len(), 1);
        assert_eq!(levels[0].get_pixel(0, 0).0, [156, 0, 255, 90]);
        let odd = RgbaImage::from_pixel(5, 3, Rgba([31, 62, 255, 192]));
        let levels = chain(&odd);
        assert_eq!(
            levels.iter().map(|x| x.dimensions()).collect::<Vec<_>>(),
            [(2, 1), (1, 1)]
        );
        assert_eq!(levels[1].get_pixel(0, 0), odd.get_pixel(0, 0));
        assert!(chain(&levels[1]).is_empty());
    }
}
