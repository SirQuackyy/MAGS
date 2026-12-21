//! Storage estimates are computed from the original dimensions. Pixel counts
//! are only valid for two full-resolution RGBA8 decodes of identical size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Size(pub u32, pub u32);

impl Size {
    pub(super) fn bytes(self, mipmaps: bool) -> u128 {
        let Size(mut w, mut h) = self;
        if w == 0 || h == 0 {
            return 0;
        }
        let mut bytes = 0;
        loop {
            bytes += u128::from(w) * u128::from(h) * 4;
            if !mipmaps || (w == 1 && h == 1) {
                return bytes;
            }
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    pub pixels: u64,
    pub opacity: u64,
    pub bounds: Option<[u32; 4]>,
}

pub(super) fn measure(
    size: Size,
    old: &[u8],
    new: &[u8],
    active: &impl Fn() -> bool,
) -> Option<Changes> {
    if size.0 == 0
        || size.1 == 0
        || old.len() != new.len()
        || size.bytes(false) != old.len() as u128
    {
        return None;
    }
    let mut delta = Changes::default();
    let stride = size.0 as usize * 4;
    for (y, (a, b)) in old
        .chunks_exact(stride)
        .zip(new.chunks_exact(stride))
        .enumerate()
    {
        if !active() {
            return None;
        }
        if a == b {
            continue;
        }
        for (x, (l, r)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
            if l == r || (l[3] == 0 && r[3] == 0) {
                continue;
            }
            let (x, y) = (x as u32, y as u32);
            delta.pixels += 1;
            delta.opacity += u64::from(l[3] != r[3]);
            let b = delta.bounds.get_or_insert([x, y, x + 1, y + 1]);
            b[0] = b[0].min(x);
            b[1] = b[1].min(y);
            b[2] = b[2].max(x + 1);
            b[3] = b[3].max(y + 1);
        }
    }
    Some(delta)
}

pub(super) fn frame(
    size: Size,
    [x0, y0, x1, y1]: [u32; 4],
    (w, h): (f32, f32),
    max: f32,
) -> Option<(f32, (f32, f32))> {
    if !(w.is_finite() && h.is_finite() && w >= 48. && h >= 48. && max.is_finite() && max >= 1.)
        || x0 >= x1
        || y0 >= y1
        || x1 > size.0
        || y1 > size.1
    {
        return None;
    }
    let fit = (w / size.0 as f32).min(h / size.1 as f32);
    let pitch = (w / (x1 - x0) as f32).min(h / (y1 - y0) as f32);
    let zoom = (0.8 * pitch / fit).clamp(1., max);
    let shift = |len: u32, start: u32, end: u32| {
        0.5 * (len as f32 - start as f32 - end as f32) * fit * zoom
    };
    Some((zoom, (shift(size.0, x0, x1), shift(size.1, y0, y1))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn odd_sizes_include_the_one_pixel_tail_exactly_once() {
        assert_eq!(Size(7, 3).bytes(false), 84);
        assert_eq!(Size(7, 3).bytes(true), 100);
        assert_eq!(Size(1, 5).bytes(true), 32);
        assert_eq!(Size(1, 1).bytes(true), 4);
        assert!(Size(u32::MAX, u32::MAX).bytes(true) > u128::from(u64::MAX));
    }
    #[test]
    fn opacity_and_visible_color_have_separate_counts() {
        let mut before = [0; 48];
        before[7] = 1;
        let mut after = before;
        after[0] = 250; // hidden RGB
        after[6] = 145; // near transparent, still significant
        after[47] = 255;
        assert_eq!(
            measure(Size(4, 3), &before, &after, &|| true),
            Some(Changes {
                pixels: 2,
                opacity: 1,
                bounds: Some([1, 0, 4, 3])
            })
        );
        after = before;
        after[4 * 8] = 80;
        assert_eq!(
            measure(Size(4, 3), &before, &after, &|| true),
            Some(Changes::default())
        );
    }
    #[test]
    fn stale_or_malformed_rows_never_produce_partial_results() {
        let count = std::cell::Cell::new(0);
        assert_eq!(
            measure(Size(2, 3), &[1; 24], &[0; 24], &|| {
                count.set(count.get() + 1);
                count.get() < 2
            }),
            None
        );
        assert_eq!(count.get(), 2);
        assert_eq!(measure(Size(2, 2), &[0; 16], &[0; 12], &|| true), None);
        assert_eq!(measure(Size(0, 1), &[], &[], &|| true), None);
    }
    #[test]
    fn changed_pixel_is_centered_even_at_the_very_last_corner() {
        let (zoom, pan) = frame(Size(400, 200), [399, 199, 400, 200], (800., 600.), 64.).unwrap();
        assert_eq!(zoom, 64.);
        assert_eq!(pan, (-199.5 * 2. * zoom, -99.5 * 2. * zoom));
        assert_eq!(
            frame(Size(3, 2), [0, 0, 3, 2], (640., 480.), 16.),
            Some((1., (0., 0.)))
        );
        assert!(frame(Size(3, 2), [0, 0, 4, 2], (640., 480.), 16.).is_none());
        assert!(frame(Size(3, 2), [0, 0, 1, 1], (f32::NAN, 480.), 16.).is_none());
    }
}
