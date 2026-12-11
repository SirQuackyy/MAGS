//! Roads / paths: a Catmull-Rom spline through control points, flattened into the heightmap
//! (smoothed height along the road, soft shoulders) and kept as a polyline so painting and
//! scattering can stay clear of it.

use super::scatter::segment_distance;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoadSpec {
    /// Control points, normalised `[x, z]` in 0..1 of the terrain.
    pub points: Vec<[f32; 2]>,
    /// Flat road width (metres).
    pub width: f32,
    /// Blend distance from the road edge back to the natural terrain (metres).
    pub falloff: f32,
    /// Layer painted on the road surface (by name); none keeps the biome paint.
    pub layer: Option<String>,
}

impl Default for RoadSpec {
    fn default() -> Self {
        Self { points: vec![], width: 6.0, falloff: 8.0, layer: None }
    }
}

/// A sampled road in terrain-local metres.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadLine {
    pub points: Vec<[f32; 2]>,
    pub width: f32,
    pub falloff: f32,
    pub layer: Option<String>,
}

impl RoadLine {
    /// Distance (metres) from `p` to the road centre line.
    pub fn distance(&self, p: [f32; 2]) -> f32 {
        self.points.windows(2).map(|w| segment_distance(p, w[0], w[1]).0).fold(f32::MAX, f32::min)
    }
}

fn catmull(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let t2 = t * t;
    let t3 = t2 * t;
    let f = |a: f32, b: f32, c: f32, d: f32| 0.5 * (2.0 * b + (-a + c) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (-a + 3.0 * b - 3.0 * c + d) * t3);
    [f(p0[0], p1[0], p2[0], p3[0]), f(p0[1], p1[1], p2[1], p3[1])]
}

/// Sample a Catmull-Rom spline through `pts` (end points duplicated), `per_segment` samples each.
pub fn spline(pts: &[[f32; 2]], per_segment: usize) -> Vec<[f32; 2]> {
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let n = per_segment.max(1);
    let mut out = Vec::with_capacity((pts.len() - 1) * n + 1);
    for i in 0..pts.len() - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        for s in 0..n {
            out.push(catmull(p0, p1, p2, p3, s as f32 / n as f32));
        }
    }
    out.push(*pts.last().unwrap());
    out
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Flatten every road into `h` (`res × res`, row-major, z rows) for a terrain of `size_x × size_z`
/// metres. Returns the roads in local metres.
pub fn apply(h: &mut [f32], res: usize, size_x: f32, size_z: f32, roads: &[RoadSpec]) -> Vec<RoadLine> {
    let cell_x = size_x / (res - 1) as f32;
    let cell_z = size_z / (res - 1) as f32;
    let sample = |h: &[f32], p: [f32; 2]| {
        let x = (p[0] / cell_x).clamp(0.0, (res - 1) as f32);
        let z = (p[1] / cell_z).clamp(0.0, (res - 1) as f32);
        h[z.round() as usize * res + x.round() as usize]
    };
    let mut lines = vec![];
    for road in roads {
        if road.points.len() < 2 {
            continue;
        }
        let ctrl: Vec<[f32; 2]> = road.points.iter().map(|p| [p[0].clamp(0.0, 1.0) * size_x, p[1].clamp(0.0, 1.0) * size_z]).collect();
        let pts = spline(&ctrl, 16);
        // road height = natural height along the line, smoothed with a moving average
        let raw: Vec<f32> = pts.iter().map(|p| sample(h, *p)).collect();
        let k = 6usize;
        let target: Vec<f32> = (0..raw.len())
            .map(|i| {
                let (a, b) = (i.saturating_sub(k), (i + k).min(raw.len() - 1));
                raw[a..=b].iter().sum::<f32>() / (b - a + 1) as f32
            })
            .collect();
        let half = road.width.max(0.1) * 0.5;
        let reach = half + road.falloff.max(0.0);
        // per cell: closest segment → blend toward its interpolated target height
        let (mut minx, mut minz, mut maxx, mut maxz) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in &pts {
            minx = minx.min(p[0]);
            minz = minz.min(p[1]);
            maxx = maxx.max(p[0]);
            maxz = maxz.max(p[1]);
        }
        let x0 = (((minx - reach) / cell_x).floor().max(0.0)) as usize;
        let x1 = ((((maxx + reach) / cell_x).ceil()) as usize).min(res - 1);
        let z0 = (((minz - reach) / cell_z).floor().max(0.0)) as usize;
        let z1 = ((((maxz + reach) / cell_z).ceil()) as usize).min(res - 1);
        for z in z0..=z1 {
            for x in x0..=x1 {
                let p = [x as f32 * cell_x, z as f32 * cell_z];
                let mut best = (f32::MAX, 0.0f32);
                for (i, w) in pts.windows(2).enumerate() {
                    let (d, t) = segment_distance(p, w[0], w[1]);
                    if d < best.0 {
                        best = (d, target[i] + (target[i + 1] - target[i]) * t);
                    }
                }
                if best.0 > reach {
                    continue;
                }
                let blend = 1.0 - smoothstep(half, reach, best.0);
                let i = z * res + x;
                h[i] += (best.1 - h[i]) * blend;
            }
        }
        lines.push(RoadLine { points: pts, width: road.width, falloff: road.falloff, layer: road.layer.clone() });
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spline_passes_through_control_points() {
        let pts = [[0.0, 0.0], [10.0, 5.0], [20.0, 0.0]];
        let s = spline(&pts, 8);
        assert_eq!(s.len(), 17);
        assert_eq!(s[0], pts[0]);
        assert!((s[8][0] - 10.0).abs() < 1e-4 && (s[8][1] - 5.0).abs() < 1e-4);
        assert_eq!(*s.last().unwrap(), pts[2]);
    }

    #[test]
    fn road_is_flat_across_its_width() {
        let res = 65;
        // a ramp rising along x with bumps across z
        let mut h: Vec<f32> = (0..res * res).map(|i| (i % res) as f32 / res as f32 * 0.5 + ((i / res) as f32 * 0.9).sin() * 0.05 + 0.2).collect();
        let road = RoadSpec { points: vec![[0.1, 0.5], [0.9, 0.5]], width: 8.0, falloff: 6.0, layer: None };
        let lines = apply(&mut h, res, 128.0, 128.0, &[road]);
        assert_eq!(lines.len(), 1);
        // across the road (z ± 2 m at fixed x) the height barely changes
        let cell = 128.0 / 64.0;
        let x = 32usize;
        let zc = (0.5 * 128.0 / cell) as usize;
        let spread = (zc - 1..=zc + 1).map(|z| h[z * res + x]).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
        assert!(spread.1 - spread.0 < 0.01, "{spread:?}");
        assert!(lines[0].distance([64.0, 64.0]) < 0.5);
        assert!((lines[0].distance([64.0, 84.0]) - 20.0).abs() < 0.5);
    }
}
