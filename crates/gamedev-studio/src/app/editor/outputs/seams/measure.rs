//! Compare only the two outer rows and columns of the decoded 8-bit view.
//! This is an edge difference, not a pass/fail judgment about a repeating pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edge {
    pub(crate) delta: u8,
    pub(crate) at: usize,
}

fn difference(a: &[u8], b: &[u8]) -> u8 {
    // Include opacity and ignore the hidden RGB in fully transparent texels.
    let premul = |v: u8, alpha: u8| ((v as u16 * alpha as u16 + 127) / 255) as u8;
    (0..3).fold(a[3].abs_diff(b[3]), |d, i| {
        d.max(premul(a[i], a[3]).abs_diff(premul(b[i], b[3])))
    })
}

pub(crate) fn measure(pixels: &[u8], width: usize, height: usize) -> Option<[Edge; 2]> {
    if width == 0 || height == 0 || width.checked_mul(height)?.checked_mul(4)? != pixels.len() {
        return None;
    }
    let pixel = |x: usize, y: usize| {
        let start = (y * width + x) * 4;
        &pixels[start..start + 4]
    };
    let worst = |n: usize, horizontal: bool| {
        let mut worst = Edge { delta: 0, at: 0 };
        for at in 0..n {
            let delta = if horizontal {
                difference(pixel(0, at), pixel(width - 1, at))
            } else {
                difference(pixel(at, 0), pixel(at, height - 1))
            };
            if delta > worst.delta {
                worst = Edge { delta, at };
            }
        }
        worst
    };
    Some([worst(height, true), worst(width, false)])
}

/// Offsets from the center of the repeated grid to the nearest occurrence of
/// this specific pair. The boundary itself lies between two adjacent texels.
pub(crate) fn location(count: usize, size: [usize; 2], axis: usize, at: usize) -> Option<[f32; 2]> {
    if !matches!(count, 2 | 3) || axis > 1 || size.contains(&0) || at >= size[1 - axis] {
        return None;
    }
    let mut p = [0.; 2];
    p[axis] = if count == 2 {
        0.
    } else {
        -(size[axis] as f32) * 0.5
    };
    let n = size[1 - axis] as f32;
    let pos = at as f32 + 0.5;
    p[1 - axis] = if count == 3 {
        pos - n * 0.5
    } else if pos > n * 0.5 {
        pos - n
    } else {
        pos
    };
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_both_axes_and_keeps_the_first_equal_maximum() {
        let mut data = [0u8; 4 * 5 * 4];
        for p in data.chunks_exact_mut(4) {
            p[3] = 255;
        }
        data[(5 + 4) * 4] = 184;
        data[(10 + 4) * 4] = 184;
        data[(15 + 2) * 4 + 2] = 94;
        assert_eq!(
            measure(&data, 5, 4),
            Some([Edge { delta: 184, at: 1 }, Edge { delta: 94, at: 2 }])
        );
    }
    #[test]
    fn transparent_rgb_does_not_mask_an_opacity_seam() {
        assert_eq!(difference(&[0, 255, 0, 0], &[255, 0, 255, 0]), 0);
        assert_eq!(difference(&[0, 0, 0, 75], &[0, 0, 0, 10]), 65);
        assert_eq!(difference(&[255, 0, 0, 128], &[0, 0, 0, 128]), 128);
        assert_eq!(
            measure(&[20, 10, 0, 255], 1, 1),
            Some([Edge { delta: 0, at: 0 }; 2])
        );
        for (w, h) in [(0, 1), (1, 0), (1, 1), (usize::MAX, 2)] {
            assert!(measure(&[], w, h).is_none());
        }
    }
    #[test]
    fn frames_exact_texel_pair_on_either_seam_for_both_grids() {
        for count in [2, 3] {
            for size in [[1, 1], [70, 35], [17, 1024], [4096, 1]] {
                for axis in 0..2 {
                    let cross = 1 - axis;
                    for at in 0..size[cross] {
                        let mut p = location(count, size, axis, at).unwrap();
                        for i in 0..2 {
                            p[i] += size[i] as f32 * count as f32 * 0.5;
                        }
                        assert!(p[axis] > 0. && p[axis] < size[axis] as f32 * count as f32);
                        assert_eq!(p[axis] % size[axis] as f32, 0.);
                        assert_eq!(p[cross] % size[cross] as f32, at as f32 + 0.5);
                    }
                }
            }
        }
        assert!(location(1, [4, 5], 1, 0).is_none());
        assert!(location(3, [4, 5], 1, 4).is_none());
        assert!(location(2, [4, 5], 2, 1).is_none());
    }
}
