//! Deterministic 2D gradient noise (Perlin-style, seeded permutation) and fractal sums.
//!
//! Every function is pure: the same seed and coordinates always give the same value on every
//! platform (only `f32` arithmetic, no platform intrinsics).

use crate::levelgen::rng::Rng;
use serde::{Deserialize, Serialize};

/// Seeded permutation table for gradient noise.
#[derive(Clone)]
pub struct Perlin {
    perm: [u8; 512],
}

/// 8 unit gradients (axes + diagonals).
const GRAD: [(f32, f32); 8] = [
    (1.0, 0.0),
    (-1.0, 0.0),
    (0.0, 1.0),
    (0.0, -1.0),
    (std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2),
    (-std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2),
    (std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2),
    (-std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2),
];

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Perlin {
    pub fn new(seed: u64) -> Self {
        let mut p: Vec<u8> = (0..=255u8).collect();
        Rng::new(seed ^ 0x9E37_79B9_7F4A_7C15).shuffle(&mut p);
        let mut perm = [0u8; 512];
        for i in 0..512 {
            perm[i] = p[i & 255];
        }
        Self { perm }
    }

    fn grad(&self, ix: i32, iy: i32, dx: f32, dy: f32) -> f32 {
        let h = self.perm[(self.perm[(ix & 255) as usize] as usize + (iy & 255) as usize) & 511] & 7;
        let (gx, gy) = GRAD[h as usize];
        gx * dx + gy * dy
    }

    /// Gradient noise in roughly `[-1, 1]` (scaled so the extremes are reachable).
    pub fn noise(&self, x: f32, y: f32) -> f32 {
        let x0 = x.floor();
        let y0 = y.floor();
        let (ix, iy) = (x0 as i32, y0 as i32);
        let (fx, fy) = (x - x0, y - y0);
        let n00 = self.grad(ix, iy, fx, fy);
        let n10 = self.grad(ix + 1, iy, fx - 1.0, fy);
        let n01 = self.grad(ix, iy + 1, fx, fy - 1.0);
        let n11 = self.grad(ix + 1, iy + 1, fx - 1.0, fy - 1.0);
        let (u, v) = (fade(fx), fade(fy));
        let n = lerp(lerp(n00, n10, u), lerp(n01, n11, u), v);
        (n * std::f32::consts::SQRT_2).clamp(-1.0, 1.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NoiseKind {
    /// Smooth rolling fractal noise.
    #[default]
    Fbm,
    /// Sharp mountain ridges (1 − |n|, weighted).
    Ridged,
    /// Puffy hills (|n|).
    Billow,
}

impl NoiseKind {
    pub const ALL: [NoiseKind; 3] = [NoiseKind::Fbm, NoiseKind::Ridged, NoiseKind::Billow];
    pub fn title(self) -> &'static str {
        match self {
            NoiseKind::Fbm => "Rolling (fBm)",
            NoiseKind::Ridged => "Ridged mountains",
            NoiseKind::Billow => "Billow hills",
        }
    }
}

/// Fractal sum of `octaves` noise layers, normalised to `[0, 1]`.
pub fn fractal(p: &Perlin, kind: NoiseKind, x: f32, y: f32, octaves: u32, lacunarity: f32, gain: f32) -> f32 {
    let mut amp = 1.0f32;
    let mut freq = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    let mut weight = 1.0f32;
    for o in 0..octaves.max(1) {
        // per-octave offset so octaves are decorrelated
        let ox = o as f32 * 17.13;
        let oy = o as f32 * 31.71;
        let n = p.noise(x * freq + ox, y * freq + oy);
        let v = match kind {
            NoiseKind::Fbm => n * 0.5 + 0.5,
            NoiseKind::Billow => n.abs(),
            NoiseKind::Ridged => {
                let r = 1.0 - n.abs();
                let r = r * r * weight;
                weight = (r * 2.0).clamp(0.0, 1.0);
                r
            }
        };
        sum += v * amp;
        norm += amp;
        amp *= gain;
        freq *= lacunarity;
    }
    if norm <= 0.0 {
        0.0
    } else {
        (sum / norm).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_bounded() {
        let a = Perlin::new(42);
        let b = Perlin::new(42);
        let c = Perlin::new(43);
        let mut differs = false;
        for i in 0..400 {
            let (x, y) = (i as f32 * 0.137, i as f32 * 0.291 + 3.0);
            let va = a.noise(x, y);
            assert_eq!(va, b.noise(x, y));
            assert!((-1.0..=1.0).contains(&va));
            if (va - c.noise(x, y)).abs() > 1e-4 {
                differs = true;
            }
            for k in NoiseKind::ALL {
                let f = fractal(&a, k, x, y, 5, 2.0, 0.5);
                assert!((0.0..=1.0).contains(&f), "{k:?} {f}");
            }
        }
        assert!(differs, "different seeds give different noise");
        // integer lattice points are zero for gradient noise
        assert_eq!(a.noise(3.0, 7.0), 0.0);
    }
}
