//! Source-only reductions for comparing textures before they have an importer.
use super::*;

pub(super) fn max_level(b: &Browser, p: &Photo) -> u8 {
    let levels = |photo: &Photo| {
        let size = photo.image.size(0);
        if !matches!(photo.source, PixelSource::Image)
            || (u32::from(size.width), u32::from(size.height)) != (photo.width, photo.height)
        {
            return 0;
        }
        photo.width.max(photo.height).checked_ilog2().unwrap_or(0) as u8
    };
    let max = levels(p);
    b.reference_photo(p).map_or(max, |r| levels(r).min(max))
}

pub(super) fn layer(
    image: &RenderImage,
    level: u8,
    offset: Option<usize>,
    ticket: &Weak<()>,
) -> Option<Arc<RenderImage>> {
    let size = image.size(0);
    let (width, height) = (u32::from(size.width), u32::from(size.height));
    let data = image.as_bytes(0)?;
    if width == 0 || height == 0 || data.len() != width as usize * height as usize * 4 {
        return None;
    }
    let mip_width = (width >> level).max(1);
    let mip_height = (height >> level).max(1);
    let edge = mip_width.max(mip_height).max(1024);
    let (w, h) = (
        (mip_width * 1024 / edge).max(1),
        (mip_height * 1024 / edge).max(1),
    );
    let mut result = image::RgbaImage::new(w, h);

    // Include odd source dimensions and average in the file's encoded color
    // space. Color is alpha-weighted so transparent borders cannot bleed.
    // Individual channels use the original values, even where alpha is zero.
    for (y, row) in result.rows_mut().enumerate() {
        if ticket.strong_count() == 0 {
            return None;
        }
        let source_y = |v: usize| v * height as usize / h as usize;
        for (x, target) in row.enumerate() {
            let source_x = |u: usize| u * width as usize / w as usize;
            let (x0, x1) = (source_x(x), source_x(x + 1));
            let (y0, y1) = (source_y(y), source_y(y + 1));
            let count = ((x1 - x0) * (y1 - y0)) as u64;
            let mut sum = [0u64; 4];
            for iy in y0..y1 {
                if (iy - y0) % 64 == 63 && ticket.strong_count() == 0 {
                    return None;
                }
                let start = (iy * width as usize + x0) * 4;
                let end = start + (x1 - x0) * 4;
                for pixel in data[start..end].chunks_exact(4) {
                    if let Some(channel) = offset {
                        sum[0] += u64::from(pixel[channel]);
                    } else {
                        let alpha = u64::from(pixel[3]);
                        for (sum, channel) in sum[..3].iter_mut().zip(pixel) {
                            *sum += u64::from(*channel) * alpha;
                        }
                        sum[3] += alpha;
                    }
                }
            }
            let average = |v, n| ((v + n / 2) / n) as u8;
            *target = image::Rgba(if offset.is_some() {
                let shade = average(sum[0], count);
                [shade, shade, shade, 255]
            } else if sum[3] > 0 {
                let alpha = sum[3];
                [
                    average(sum[0], alpha),
                    average(sum[1], alpha),
                    average(sum[2], alpha),
                    average(alpha, count),
                ]
            } else {
                [0; 4]
            });
        }
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(result)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_source_edge_contributes_and_hidden_rgb_only_changes_the_isolated_channel() {
        let data = [21, 0, 100, 255, 21, 0, 100, 0, 21, 0, 250, 0];
        let row = image::RgbaImage::from_raw(3, 1, data.to_vec()).unwrap();
        let source = RenderImage::new(vec![image::Frame::new(row)]);
        let ticket = Arc::new(());
        let weak = Arc::downgrade(&ticket);
        assert_eq!(
            layer(&source, 1, None, &weak).unwrap().as_bytes(0),
            Some(&[21, 0, 100, 85][..])
        );
        assert_eq!(
            layer(&source, 1, Some(2), &weak).unwrap().as_bytes(0),
            Some(&[150, 150, 150, 255][..])
        );
        assert_eq!(source.as_bytes(0), Some(&data[..]));
        drop(ticket);
        assert!(layer(&source, 1, None, &weak).is_none());
    }
}
