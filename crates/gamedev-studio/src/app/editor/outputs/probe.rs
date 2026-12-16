//! Read the displayed preview buffer. Sampling never reopens an asset, changes a
//! review, or mistakes a downscaled thumbnail for the original file.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sample {
    side: &'static str,
    x: usize,
    y: usize,
    kind: &'static str,
    rgb: u32,
    alpha: u8,
}

impl Sample {
    pub(super) fn label(self) -> String {
        let kind = self.kind;
        format!(
            "{}{}  ·  {}, {}  ·  #{:06X}  ·  A {}",
            self.side, kind, self.x, self.y, self.rgb, self.alpha
        )
    }
    pub(super) fn compact(self) -> String {
        format!(
            "{}{} #{:06X} A{}",
            self.side, self.kind, self.rgb, self.alpha
        )
    }
    pub(super) fn swatch(self) -> Div {
        div()
            .size(px(14.))
            .flex_none()
            .bg(rgb(self.rgb))
            .border_1()
            .border_color(rgb(0xbac2d0))
            .rounded_sm()
    }
}

impl Browser {
    pub(super) fn reference_photo(&self, p: &Photo) -> Option<&Photo> {
        match self.loaded.as_ref().and_then(|l| l.comparison.as_ref()) {
            Some(c) => c.current.as_ref(),
            None => self.reference.as_ref().filter(|r| {
                // A pinned animation frame remains the left side even when
                // playback loops back to that same image allocation.
                self.loaded.as_ref().is_some_and(|l| l.sequence.len() > 1)
                    || !Arc::ptr_eq(&r.image, &p.image)
            }),
        }
    }

    // 1:1 uses decoded pixels on the visible side. In a wipe it follows
    // the proposed image. Different resolutions must not share a percentage.
    pub(super) fn image_scale(&self, p: &Photo, (w, h): (f32, f32)) -> (f32, String) {
        let mode = self.repeat_for(p);
        let ratio = |photo: &Photo| mode.scale(photo, (w, h));
        let mut shown = ratio(p);
        let percent = |r: f32| (r * self.zoom * 100.).round() as u32;
        if let Some(r) = self.reference_photo(p).filter(|_| self.split > 0.) {
            let other = ratio(r);
            if self.split >= 1. {
                shown = other;
            } else if percent(other) != percent(shown) {
                return (shown, format!("{}% / {}%", percent(other), percent(shown)));
            }
        }
        (shown, format!("{}%", percent(shown)))
    }

    pub(super) fn pixel(&self, area: (f32, f32)) -> Option<Sample> {
        let (u, v) = self.probe?;
        let (left, top) = self.origin.get();
        let cursor = (u - left, v - top);
        let loaded = self.loaded.as_ref()?;
        let photo = loaded.photo.as_ref()?;
        let reference = self.reference_photo(photo);
        let review = loaded.comparison.is_some();
        let (shown, side) = match reference {
            Some(r) if cursor.0 < self.split * area.0 => (r, if review { "Current" } else { "A" }),
            Some(_) => (photo, if review { "Proposed" } else { "B" }),
            None => (photo, if review { "Proposed" } else { "Pixel" }),
        };
        pixel_at(
            shown,
            side,
            area,
            self.zoom,
            self.offset,
            self.repeat_for(photo),
            cursor,
        )
    }
}

fn pixel_at(
    p: &Photo,
    side: &'static str,
    (w, h): (f32, f32),
    zoom: f32,
    offset: (f32, f32),
    mode: repeat::Repeat,
    cursor: (f32, f32),
) -> Option<Sample> {
    let (x, y) = repeat::Grid::new(p, (w, h), zoom, offset, mode)?.pixel(cursor)?;
    let size = p.image.size(0);
    let (width, height) = (usize::from(size.width), usize::from(size.height));
    let i = (y * width + x) * 4;
    let bgra = p.image.as_bytes(0)?.get(i..i + 4)?;
    Some(Sample {
        side,
        x,
        y,
        kind: match p.source {
            PixelSource::UnityThumbnail => " thumbnail",
            PixelSource::Animation => " frame",
            // The movie sampler supplies premultiplied BGRA. Never label a
            // translucent sample as an unmodified RGB value.
            #[cfg(target_os = "macos")]
            PixelSource::MovieSample if bgra[3] < 255 => return None,
            #[cfg(target_os = "macos")]
            PixelSource::MovieSample => " sample",
            PixelSource::Image if (width, height) != (p.width as usize, p.height as usize) => {
                " preview"
            }
            PixelSource::Image => "",
        },
        rgb: u32::from_be_bytes([0, bgra[2], bgra[1], bgra[0]]),
        alpha: bgra[3],
    })
}

#[cfg(test)]
mod tests {
    use super::repeat::Repeat;
    use super::*;
    fn image() -> Photo {
        let buffer =
            image::RgbaImage::from_raw(2, 1, vec![0x56, 0x34, 0x12, 0, 7, 8, 9, 144]).unwrap();
        Photo {
            source: PixelSource::Image,
            image: Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
            name: "2x1".into(),
            width: 2,
            height: 1,
            alpha: true,
        }
    }
    #[test]
    fn sample_uses_bgra_and_preserves_hidden_color_and_translucency() {
        let p = image();
        let at = |x, y| pixel_at(&p, "A", (100., 100.), 1., (0., 0.), Repeat::Single, (x, y));
        assert_eq!(
            at(0., 25.).unwrap().label(),
            "A  ·  0, 0  ·  #123456  ·  A 0"
        );
        assert_eq!(
            at(50., 74.99).unwrap().label(),
            "A  ·  1, 0  ·  #090807  ·  A 144"
        );
        for (x, y) in [
            (100., 50.),
            (0., 75.),
            (15., 24.),
            (-1., 50.),
            (f32::NAN, 48.),
        ] {
            assert_eq!(at(x, y), None);
        }
    }
    #[test]
    fn pan_zoom_thumbnail_and_outside_canvas_use_preview_coordinates() {
        let mut p = image();
        p.width = 8192;
        p.height = 4096;
        let at = |x, y| {
            pixel_at(
                &p,
                "B",
                (120., 100.),
                2.,
                (10., 20.),
                Repeat::Single,
                (x, y),
            )
        };
        assert_eq!(
            at(69., 60.).unwrap().label(),
            "B preview  ·  0, 0  ·  #123456  ·  A 0"
        );
        assert_eq!(at(70., 60.).unwrap().x, 1);
        assert!(at(2., 9.).is_none() && at(125., 55.).is_none());
    }

    #[test]
    fn sampled_frames_and_pinned_thumbnails_keep_their_provenance() {
        let mut p = image();
        let read = |p: &Photo| pixel_at(p, "A", (20., 10.), 1., (0., 0.), Repeat::Single, (2., 3.));
        p.source = PixelSource::UnityThumbnail;
        assert_eq!(read(&p).unwrap().compact(), "A thumbnail #123456 A0");
        p.source = PixelSource::Animation;
        assert_eq!(read(&p).unwrap().compact(), "A frame #123456 A0");
        #[cfg(target_os = "macos")]
        {
            p.source = PixelSource::MovieSample;
            assert!(read(&p).is_none());
        }
    }

    #[test]
    fn one_to_one_follows_the_visible_buffer_and_wipe_reports_both_scales() {
        let current = image();
        let mut proposed = image();
        proposed.image = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(4, 2),
        )]));
        proposed.width = 4;
        proposed.height = 2;
        let mut b = Browser::default();
        b.reset();
        b.reference = Some(current);
        assert_eq!(
            b.image_scale(&proposed, (8., 8.)),
            (2., "400% / 200%".into())
        );
        b.split = 1.;
        assert_eq!(b.image_scale(&proposed, (8., 8.)), (4., "400%".into()));
        b.split = 0.;
        assert_eq!(b.image_scale(&proposed, (8., 8.)), (2., "200%".into()));
    }

    #[test]
    fn repeated_tiles_share_half_open_seams_and_original_alpha() {
        let p = image();
        for mode in [Repeat::Two, Repeat::Three] {
            let sample = |x, y| pixel_at(&p, "B", (120., 120.), 1., (0., 0.), mode, (x, y));
            let (w, h) = (120. / mode.count() as f32, 60. / mode.count() as f32);
            for row in 0..mode.count() {
                for col in 0..mode.count() {
                    let (x, y) = (col as f32 * w, 30. + row as f32 * h);
                    let first = sample(x, y).unwrap();
                    assert_eq!(
                        (first.x, first.y, first.rgb, first.alpha),
                        (0, 0, 0x123456, 0)
                    );
                    let last = sample(x + w - 0.01, y + h - 0.01).unwrap();
                    assert_eq!(
                        (last.x, last.y, last.rgb, last.alpha),
                        (1, 0, 0x090807, 144)
                    );
                }
            }
            for (x, y) in [(0., 29.99), (120., 50.), (10., 90.), (-0.01, 40.)] {
                assert!(sample(x, y).is_none());
            }
        }
    }

    fn large_image() -> Photo {
        let mut p = image();
        p.width = 4;
        p.height = 2;
        p.image = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_fn(4, 2, |x, y| image::Rgba([11, y as u8, x as u8, 193])),
        )]));
        p
    }

    #[test]
    fn repeated_wipe_samples_matching_uvs_at_each_resolution_even_after_pan_and_zoom() {
        let mut b = Browser::default();
        b.reset();
        b.reference = Some(image());
        let p = large_image();
        b.loaded = Some(Loaded {
            comparison: None,
            path: "image.png".into(),
            sha: "unchanged".into(),
            bytes: 42,
            photo: Some(p.clone()),
            sequence: vec![],
            times: vec![],
            included: vec![],
            text: None,
            caption: None,
        });
        b.origin.set((31., 17.));
        b.zoom = 1.5;
        b.offset = (5., -3.);
        b.split = 0.45;
        b.probe = Some((50., 50.));
        b.drag = Some((22., 18., true));
        b.select_repeat(Repeat::Three);
        assert_eq!(b.split, 0.45);
        assert!(b.probe.is_none() && b.drag.is_none());
        // 180 × 90 total, 60 × 30 tiles, top left (-25, 12).
        // u = 0.8, v = 0.7 in neighboring tiles of the same row.
        b.probe = Some((31. + 23., 17. + 63.));
        assert_eq!(
            b.pixel((120., 120.)).unwrap().label(),
            "A  ·  1, 0  ·  #090807  ·  A 144"
        );
        b.probe = Some((31. + 83., 17. + 63.));
        assert_eq!(
            b.pixel((120., 120.)).unwrap().label(),
            "B  ·  3, 1  ·  #03010B  ·  A 193"
        );
        b.probe = Some((31. + 54., 17. + 42.));
        let seam = b.pixel((120., 120.)).unwrap();
        assert_eq!((seam.side, seam.x, seam.y), ("B", 1, 0));
        assert_eq!(b.loaded.as_ref().unwrap().sha, "unchanged");
        assert!(Arc::ptr_eq(
            &p.image,
            &b.loaded.as_ref().unwrap().photo.as_ref().unwrap().image
        ));
        b.reset();
        assert_eq!(b.repeat_for(&p), Repeat::Three);
        assert_eq!(
            b.image_scale(&p, (120., 120.)),
            (10., "2000% / 1000%".into())
        );
        b.zoom = 1. / b.image_scale(&p, (120., 120.)).0;
        assert_eq!(b.image_scale(&p, (120., 120.)).1, "200% / 100%");
        b.split = 1.;
        b.zoom = 1. / b.image_scale(&p, (120., 120.)).0;
        assert_eq!(b.image_scale(&p, (120., 120.)).1, "100%");
    }

    #[test]
    fn incompatible_or_non_still_pairs_keep_the_single_image_view() {
        let mut b = Browser::default();
        b.reset();
        b.repeat = Repeat::Two;
        let p = large_image();
        let mut a = image();
        a.width = 3;
        b.reference = Some(a);
        assert_eq!(b.repeat_for(&p), Repeat::Single);
        let mut rounded = large_image();
        rounded.image = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(3, 2),
        )]));
        b.reference = Some(rounded);
        assert_eq!(b.repeat_for(&p), Repeat::Single);
        let mut frame = image();
        frame.source = PixelSource::Animation;
        b.reference = Some(frame);
        assert_eq!(b.repeat_for(&p), Repeat::Single);
        b.reference = None;
        assert_eq!(b.repeat_for(&p), Repeat::Two);
        let mut thumbnail = image();
        thumbnail.source = PixelSource::UnityThumbnail;
        assert_eq!(b.repeat_for(&thumbnail), Repeat::Single);
    }
}
