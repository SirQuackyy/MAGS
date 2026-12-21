//! Optional, fixed-size extension for a selected mesh hierarchy. Unity
//! projects front faces in the captured Scene image. Only 2D coordinates
//! cross the socket. Keep their union boundary for paint, never for input.
const LIMIT: usize = 96;
pub(super) const PACKET: usize = 12 + 12 * LIMIT;
type Point = [u16; 2];
type Triangle = [Point; 3];

#[derive(Clone, Copy, Debug)]
pub struct SelectionOutline {
    lines: [[Point; 2]; LIMIT],
    count: u8,
}

fn area(a: Point, b: Point, c: Point) -> i64 {
    let delta = |p: Point, i: usize| i64::from(p[i]) - i64::from(a[i]);
    delta(b, 0) * delta(c, 1) - delta(b, 1) * delta(c, 0)
}

// Clip a directed edge to the other triangle's interior half-planes.
// Opposite shared edges disappear. Coincident exterior edges survive once.
fn covered(a: Point, b: Point, triangle: Triangle, earlier: bool) -> Option<[f64; 2]> {
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for k in 0..3 {
        let (p, q) = (triangle[k], triangle[(k + 1) % 3]);
        let (start, end) = (area(p, q, a), area(p, q, b));
        if start == 0 && end == 0 {
            let axis = usize::from(a[0] == b[0]);
            if !earlier && (a[axis] < b[axis]) == (p[axis] < q[axis]) {
                return None;
            }
        } else if start <= 0 && end <= 0 {
            return None;
        } else if start < 0 {
            lo = lo.max(start as f64 / (start - end) as f64);
        } else if end < 0 {
            hi = hi.min(start as f64 / (start - end) as f64);
        }
        if lo >= hi {
            return None;
        }
    }
    Some([lo, hi])
}

impl SelectionOutline {
    pub fn segments(&self) -> impl Iterator<Item = [[f32; 2]; 2]> + '_ {
        self.lines[..usize::from(self.count)]
            .iter()
            .map(|line| line.map(|point| point.map(|v| f32::from(v) / f32::from(u16::MAX))))
    }

    // Consume the complete block even on a stale stamp. Rejection never
    // shifts the pixels, handles or next frame header.
    pub(super) fn decode(bytes: &[u8; PACKET], projection: u64) -> Option<Self> {
        if projection == 0 || bytes[..8] != projection.to_le_bytes() || bytes[10..12] != [0, 0] {
            return None;
        }
        let count = usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        if !(1..=LIMIT).contains(&count) || bytes[12 + count * 12..].iter().any(|&b| b != 0) {
            return None;
        }
        let mut tris = [[[0; 2]; 3]; LIMIT];
        for (tri, data) in tris[..count].iter_mut().zip(bytes[12..].chunks_exact(12)) {
            for (point, xy) in tri.iter_mut().zip(data.chunks_exact(4)) {
                *point = [
                    u16::from_le_bytes([xy[0], xy[1]]),
                    u16::from_le_bytes([xy[2], xy[3]]),
                ];
            }
            if area(tri[0], tri[1], tri[2]) <= 0 {
                return None;
            }
        }
        Self::boundary(&tris[..count])
    }

    fn boundary(tris: &[Triangle]) -> Option<Self> {
        let mut result = Self {
            lines: [[[0; 2]; 2]; LIMIT],
            count: 0,
        };
        let mut intervals = [[0.0; 2]; LIMIT];
        for (i, tri) in tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                let mut n = 0;
                for (j, other) in tris.iter().enumerate() {
                    if i != j {
                        if let Some(interval) = covered(a, b, *other, j < i) {
                            intervals[n] = interval;
                            n += 1;
                            if interval == [0., 1.] {
                                break;
                            }
                        }
                    }
                }
                let point = |t: f64| -> Point {
                    std::array::from_fn(|axis| {
                        (f64::from(a[axis]) * (1. - t) + f64::from(b[axis]) * t).round() as u16
                    })
                };
                intervals[..n].sort_unstable_by(|x, y| x[0].total_cmp(&y[0]));
                let mut start = 0.;
                for [from, to] in intervals[..n].iter().copied().chain([[1., 1.]]) {
                    if start < from {
                        let line = [point(start), point(from)];
                        if line[0] != line[1] {
                            *result.lines.get_mut(usize::from(result.count))? = line;
                            result.count += 1;
                        }
                    }
                    start = f64::max(start, to);
                }
            }
        }
        (result.count > 0).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Triangle = [[10, 10], [50, 10], [50, 50]];
    const B: Triangle = [[10, 10], [50, 50], [10, 50]];

    fn packet(tris: &[Triangle]) -> [u8; PACKET] {
        let mut bytes = [0; PACKET];
        bytes[..8].copy_from_slice(&17u64.to_le_bytes());
        bytes[8..10].copy_from_slice(&(tris.len() as u16).to_le_bytes());
        for (target, value) in bytes[12..]
            .chunks_exact_mut(2)
            .zip(tris.iter().flatten().flatten())
        {
            target.copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn selection_outline_removes_diagonals_overlap_and_coincident_geometry() {
        let inner = [[30, 14], [40, 14], [40, 25]];
        let shape = SelectionOutline::decode(&packet(&[A, B, A, inner]), 17).unwrap();
        assert_eq!(shape.count, 4);
        for [p, q] in shape.segments() {
            assert!(p[0] == q[0] || p[1] == q[1]);
        }
    }

    #[test]
    fn selection_outline_preserves_concavities_and_disjoint_parts() {
        let other = [[30, 30], [70, 30], [70, 70]];
        let rest = [[30, 30], [70, 70], [30, 70]];
        let separate = [[90, 30], [95, 30], [90, 40]];
        let shape = SelectionOutline::decode(&packet(&[A, B, other, rest, separate]), 17).unwrap();
        let lines = &shape.lines[..usize::from(shape.count)];
        assert_eq!(lines.len(), 11);
        assert!(lines.contains(&[[50, 10], [50, 30]]));
        assert!(lines.contains(&[[50, 30], [70, 30]]));
        assert!(lines.contains(&[[30, 50], [10, 50]]));
        assert!(lines.contains(&[[95, 30], [90, 40]]));
    }

    #[test]
    fn selection_outline_rejects_wrong_stamp_padding_winding_and_over_budget() {
        let mut bytes = packet(&[A, B]);
        assert!(SelectionOutline::decode(&bytes, 18).is_none());
        assert!(SelectionOutline::decode(&bytes, 0).is_none());
        bytes[PACKET - 1] = 1;
        assert!(SelectionOutline::decode(&bytes, 17).is_none());
        bytes[8] = 255;
        assert!(SelectionOutline::decode(&bytes, 17).is_none());
        assert!(SelectionOutline::decode(&packet(&[]), 17).is_none());
        for bad in [[A[0], A[2], A[1]], [A[0], A[0], A[2]]] {
            assert!(SelectionOutline::decode(&packet(&[A, bad]), 17).is_none());
        }
        let many = (0..33)
            .map(|i| [[i * 10, 0], [i * 10 + 4, 0], [i * 10, 4]])
            .collect::<Vec<_>>();
        assert!(SelectionOutline::decode(&packet(&many), 17).is_none());
    }

    #[test]
    fn selection_outline_handles_full_scale_and_unsigned_screen_coordinates() {
        let shape =
            SelectionOutline::decode(&packet(&[[[0, 0], [65535, 0], [65535, 65535]]]), 17).unwrap();
        assert_eq!(shape.segments().next().unwrap(), [[0., 0.], [1., 0.]]);
        assert_eq!(shape.count, 3);
    }
}
