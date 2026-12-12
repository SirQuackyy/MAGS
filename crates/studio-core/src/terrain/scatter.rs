//! Poisson-disk sampling (Bridson 2007) — evenly spaced, never closer than `min_distance`.
//! Deterministic for a seed; bounded by `max_points`.

use crate::levelgen::rng::Rng;

/// Points in `[0, width) × [0, height)` (metres), each at least `r` from every other.
pub fn poisson_disk(width: f32, height: f32, r: f32, seed: u64, max_points: usize) -> Vec<[f32; 2]> {
    if width <= 0.0 || height <= 0.0 || r <= 0.0 || max_points == 0 {
        return vec![];
    }
    const K: usize = 30;
    let cell = r / std::f32::consts::SQRT_2;
    let gw = (width / cell).ceil() as usize + 1;
    let gh = (height / cell).ceil() as usize + 1;
    // guard against absurd grids (tiny r on a huge area): the caller caps r first
    if gw.saturating_mul(gh) > 50_000_000 {
        return vec![];
    }
    let mut grid: Vec<u32> = vec![u32::MAX; gw * gh];
    let mut pts: Vec<[f32; 2]> = vec![];
    let mut active: Vec<usize> = vec![];
    let mut rng = Rng::new(seed ^ 0x5851_F42D_4C95_7F2D);
    let r2 = r * r;
    let gidx = |p: [f32; 2]| ((p[1] / cell) as usize).min(gh - 1) * gw + ((p[0] / cell) as usize).min(gw - 1);
    let first = [rng.f32() * width, rng.f32() * height];
    grid[gidx(first)] = 0;
    pts.push(first);
    active.push(0);
    while !active.is_empty() && pts.len() < max_points {
        let ai = rng.range(0, active.len());
        let base = pts[active[ai]];
        let mut placed = false;
        for _ in 0..K {
            let a = rng.f32() * std::f32::consts::TAU;
            let d = r * (1.0 + rng.f32());
            let c = [base[0] + a.cos() * d, base[1] + a.sin() * d];
            if c[0] < 0.0 || c[1] < 0.0 || c[0] >= width || c[1] >= height {
                continue;
            }
            let (cx, cy) = ((c[0] / cell) as isize, (c[1] / cell) as isize);
            let mut ok = true;
            'n: for y in (cy - 2).max(0)..=(cy + 2).min(gh as isize - 1) {
                for x in (cx - 2).max(0)..=(cx + 2).min(gw as isize - 1) {
                    let g = grid[y as usize * gw + x as usize];
                    if g != u32::MAX {
                        let q = pts[g as usize];
                        let (dx, dy) = (q[0] - c[0], q[1] - c[1]);
                        if dx * dx + dy * dy < r2 {
                            ok = false;
                            break 'n;
                        }
                    }
                }
            }
            if ok {
                grid[gidx(c)] = pts.len() as u32;
                active.push(pts.len());
                pts.push(c);
                placed = true;
                break;
            }
        }
        if !placed {
            active.swap_remove(ai);
        }
    }
    pts
}

/// Distance from `p` to the segment `a`–`b`, plus the segment parameter of the closest point.
pub fn segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
    let len2 = abx * abx + aby * aby;
    let t = if len2 <= 0.0 { 0.0 } else { (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0) };
    let (cx, cy) = (a[0] + abx * t, a[1] + aby * t);
    (((p[0] - cx).powi(2) + (p[1] - cy).powi(2)).sqrt(), t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_min_distance_and_fills_area() {
        let (w, h, r) = (60.0, 40.0, 2.5);
        let pts = poisson_disk(w, h, r, 3, 100_000);
        for (i, a) in pts.iter().enumerate() {
            assert!(a[0] >= 0.0 && a[0] < w && a[1] >= 0.0 && a[1] < h);
            for b in &pts[i + 1..] {
                let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                assert!(d >= r - 1e-4, "{d} < {r}");
            }
        }
        // Bridson fills at roughly 0.6–0.7 of hexagonal packing; demand a reasonable lower bound
        let hex = w * h / (r * r * 0.866);
        assert!(pts.len() as f32 > hex * 0.45, "{} points (hex packing {hex})", pts.len());
        assert_eq!(pts, poisson_disk(w, h, r, 3, 100_000), "deterministic");
        assert_ne!(pts, poisson_disk(w, h, r, 4, 100_000));
        assert_eq!(poisson_disk(w, h, r, 3, 10).len(), 10, "capped");
        assert!(poisson_disk(0.0, h, r, 3, 10).is_empty());
    }

    #[test]
    fn segment_distances() {
        let (d, t) = segment_distance([1.0, 1.0], [0.0, 0.0], [2.0, 0.0]);
        assert!((d - 1.0).abs() < 1e-6 && (t - 0.5).abs() < 1e-6);
        let (d, t) = segment_distance([-3.0, 4.0], [0.0, 0.0], [2.0, 0.0]);
        assert!((d - 5.0).abs() < 1e-6 && t == 0.0);
    }
}
