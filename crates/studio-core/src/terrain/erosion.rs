//! Simple, bounded erosion passes on a square heightmap (`res × res`, heights 0..1).
//!
//! * **Thermal**: material above the talus angle slides to lower neighbours. Mass is conserved
//!   exactly (up to float rounding) because every iteration moves material through a delta
//!   buffer.
//! * **Hydraulic**: droplets run downhill, picking up sediment where they speed up and dropping
//!   it where they slow down. Sediment still carried when a droplet dies (or would leave the
//!   map) is deposited where it is, so total mass only changes through the final 0..1 clamp.
//!
//! Both are capped (iterations, droplets, lifetime) so even a 1025² map erodes in seconds.

use crate::levelgen::rng::Rng;

pub const MAX_THERMAL_ITERATIONS: u32 = 200;
pub const MAX_DROPLETS: u32 = 300_000;
pub const MAX_LIFETIME: u32 = 64;

/// Thermal erosion. `talus` is the largest stable height difference between neighbours in
/// normalised height units (see [`talus_from_degrees`]); `rate` (0..1) how much of the excess
/// moves per iteration.
pub fn thermal(h: &mut [f32], res: usize, iterations: u32, talus: f32, rate: f32) {
    if res < 3 || iterations == 0 {
        return;
    }
    let rate = rate.clamp(0.0, 1.0) * 0.5;
    let mut delta = vec![0.0f32; h.len()];
    const N: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    for _ in 0..iterations.min(MAX_THERMAL_ITERATIONS) {
        delta.iter_mut().for_each(|d| *d = 0.0);
        for z in 0..res {
            for x in 0..res {
                let i = z * res + x;
                let hi = h[i];
                let mut total = 0.0f32;
                let mut max_d = 0.0f32;
                let mut excess = [0.0f32; 4];
                for (k, (dx, dz)) in N.iter().enumerate() {
                    let (nx, nz) = (x as i32 + dx, z as i32 + dz);
                    if nx < 0 || nz < 0 || nx >= res as i32 || nz >= res as i32 {
                        continue;
                    }
                    let d = hi - h[nz as usize * res + nx as usize];
                    if d > talus {
                        excess[k] = d - talus;
                        total += excess[k];
                        max_d = max_d.max(d - talus);
                    }
                }
                if total <= 0.0 {
                    continue;
                }
                let moved = rate * max_d;
                delta[i] -= moved;
                for (k, (dx, dz)) in N.iter().enumerate() {
                    if excess[k] > 0.0 {
                        let n = (z as i32 + dz) as usize * res + (x as i32 + dx) as usize;
                        delta[n] += moved * excess[k] / total;
                    }
                }
            }
        }
        for (v, d) in h.iter_mut().zip(&delta) {
            *v += *d;
        }
    }
}

/// Height difference (normalised) between neighbouring samples at `degrees` of slope.
pub fn talus_from_degrees(degrees: f32, cell_size_m: f32, height_scale_m: f32) -> f32 {
    if height_scale_m <= 0.0 {
        return f32::MAX;
    }
    degrees.clamp(0.0, 89.0).to_radians().tan() * cell_size_m / height_scale_m
}

#[derive(Debug, Clone, Copy)]
pub struct HydraulicParams {
    pub droplets: u32,
    pub lifetime: u32,
    pub inertia: f32,
    pub capacity: f32,
    pub min_capacity: f32,
    pub erode_rate: f32,
    pub deposit_rate: f32,
    pub evaporation: f32,
    pub gravity: f32,
}

impl Default for HydraulicParams {
    fn default() -> Self {
        Self { droplets: 0, lifetime: 30, inertia: 0.05, capacity: 4.0, min_capacity: 0.01, erode_rate: 0.3, deposit_rate: 0.3, evaporation: 0.02, gravity: 4.0 }
    }
}

fn sample(h: &[f32], res: usize, x: f32, z: f32) -> (f32, f32, f32) {
    let (ix, iz) = (x.floor() as usize, z.floor() as usize);
    let (ix, iz) = (ix.min(res - 2), iz.min(res - 2));
    let (u, v) = (x - ix as f32, z - iz as f32);
    let i = iz * res + ix;
    let (h00, h10, h01, h11) = (h[i], h[i + 1], h[i + res], h[i + res + 1]);
    let gx = (h10 - h00) * (1.0 - v) + (h11 - h01) * v;
    let gz = (h01 - h00) * (1.0 - u) + (h11 - h10) * u;
    let height = h00 * (1.0 - u) * (1.0 - v) + h10 * u * (1.0 - v) + h01 * (1.0 - u) * v + h11 * u * v;
    (height, gx, gz)
}

fn deposit(h: &mut [f32], res: usize, x: f32, z: f32, amount: f32) {
    let (ix, iz) = ((x.floor() as usize).min(res - 2), (z.floor() as usize).min(res - 2));
    let (u, v) = (x - ix as f32, z - iz as f32);
    let i = iz * res + ix;
    h[i] += amount * (1.0 - u) * (1.0 - v);
    h[i + 1] += amount * u * (1.0 - v);
    h[i + res] += amount * (1.0 - u) * v;
    h[i + res + 1] += amount * u * v;
}

/// Take up to `amount` from the 4 corners around (x, z), never below 0. Returns what was taken.
fn erode(h: &mut [f32], res: usize, x: f32, z: f32, amount: f32) -> f32 {
    let (ix, iz) = ((x.floor() as usize).min(res - 2), (z.floor() as usize).min(res - 2));
    let (u, v) = (x - ix as f32, z - iz as f32);
    let i = iz * res + ix;
    let cells = [(i, (1.0 - u) * (1.0 - v)), (i + 1, u * (1.0 - v)), (i + res, (1.0 - u) * v), (i + res + 1, u * v)];
    let mut taken = 0.0;
    for (c, w) in cells {
        let t = (amount * w).min(h[c].max(0.0));
        h[c] -= t;
        taken += t;
    }
    taken
}

/// Droplet hydraulic erosion. Deterministic for a given `seed`.
pub fn hydraulic(h: &mut [f32], res: usize, p: &HydraulicParams, seed: u64) {
    if res < 4 || p.droplets == 0 {
        return;
    }
    let mut rng = Rng::new(seed ^ 0xD1B5_4A32_D192_ED03);
    let lifetime = p.lifetime.clamp(1, MAX_LIFETIME);
    let max = (res - 1) as f32;
    for _ in 0..p.droplets.min(MAX_DROPLETS) {
        let mut x = rng.f32() * (max - 1.0);
        let mut z = rng.f32() * (max - 1.0);
        let (mut dx, mut dz) = (0.0f32, 0.0f32);
        let mut speed = 1.0f32;
        let mut water = 1.0f32;
        let mut sediment = 0.0f32;
        for _ in 0..lifetime {
            let (height, gx, gz) = sample(h, res, x, z);
            dx = dx * p.inertia - gx * (1.0 - p.inertia);
            dz = dz * p.inertia - gz * (1.0 - p.inertia);
            let len = (dx * dx + dz * dz).sqrt();
            if len < 1e-9 {
                // flat: pick a random direction
                let a = rng.f32() * std::f32::consts::TAU;
                dx = a.cos();
                dz = a.sin();
            } else {
                dx /= len;
                dz /= len;
            }
            let (nx, nz) = (x + dx, z + dz);
            if nx < 0.0 || nz < 0.0 || nx >= max || nz >= max {
                break;
            }
            let (new_h, _, _) = sample(h, res, nx, nz);
            let dh = new_h - height;
            let capacity = (-dh * speed * water * p.capacity).max(p.min_capacity);
            if sediment > capacity || dh > 0.0 {
                let amount = if dh > 0.0 { dh.min(sediment) } else { (sediment - capacity) * p.deposit_rate };
                deposit(h, res, x, z, amount);
                sediment -= amount;
            } else {
                let want = ((capacity - sediment) * p.erode_rate).min(-dh);
                sediment += erode(h, res, x, z, want);
            }
            speed = (speed * speed + dh * p.gravity).max(0.0).sqrt();
            water *= 1.0 - p.evaporation;
            x = nx;
            z = nz;
            if water < 0.01 {
                break;
            }
        }
        if sediment > 0.0 {
            deposit(h, res, x.min(max - 1.0), z.min(max - 1.0), sediment);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::noise::{fractal, NoiseKind, Perlin};

    fn hills(res: usize) -> Vec<f32> {
        let p = Perlin::new(7);
        (0..res * res).map(|i| fractal(&p, NoiseKind::Ridged, (i % res) as f32 / res as f32 * 4.0, (i / res) as f32 / res as f32 * 4.0, 5, 2.0, 0.5)).collect()
    }

    #[test]
    fn thermal_conserves_mass_and_flattens_steep_slopes() {
        let res = 65;
        let mut h = hills(res);
        let before: f64 = h.iter().map(|v| *v as f64).sum();
        let steep = |h: &[f32]| (0..res * (res - 1)).map(|i| (h[i] - h[i + res]).abs()).fold(0.0f32, f32::max);
        let s0 = steep(&h);
        thermal(&mut h, res, 40, 0.01, 0.5);
        let after: f64 = h.iter().map(|v| *v as f64).sum();
        assert!((before - after).abs() < 1e-3 * before, "{before} vs {after}");
        assert!(steep(&h) < s0, "steepest step shrinks");
        assert!(h.iter().all(|v| v.is_finite() && *v >= -1e-6));
    }

    #[test]
    fn hydraulic_mass_bounded_and_deterministic() {
        let res = 65;
        let base = hills(res);
        let p = HydraulicParams { droplets: 4000, ..Default::default() };
        let mut a = base.clone();
        hydraulic(&mut a, res, &p, 11);
        let mut b = base.clone();
        hydraulic(&mut b, res, &p, 11);
        assert_eq!(a, b, "same seed, same erosion");
        let before: f64 = base.iter().map(|v| *v as f64).sum();
        let after: f64 = a.iter().map(|v| *v as f64).sum();
        assert!((before - after).abs() <= 0.01 * before, "mass drift {before} → {after}");
        assert!(a.iter().all(|v| v.is_finite() && *v >= 0.0));
        let changed = a.iter().zip(&base).filter(|(x, y)| (*x - *y).abs() > 1e-5).count();
        assert!(changed > res * res / 20, "erosion actually changed the terrain ({changed} cells)");
        let max_change = a.iter().zip(&base).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
        assert!(max_change < 0.5, "no runaway pits/spikes ({max_change})");
    }

    #[test]
    fn talus_conversion() {
        // 45° over 1 m cells on a 100 m tall terrain → 0.01 per cell
        assert!((talus_from_degrees(45.0, 1.0, 100.0) - 0.01).abs() < 1e-5);
        assert_eq!(talus_from_degrees(30.0, 1.0, 0.0), f32::MAX);
    }
}
