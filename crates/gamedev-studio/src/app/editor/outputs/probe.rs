//! Read the displayed preview buffer. Sampling never reopens an asset, changes a
//! review, or mistakes a downscaled thumbnail for the original file.
use super::*;
#[cfg(debug_assertions)]
mod pin_input;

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
    fn rgba(self) -> String {
        format!("#{:06X}{:02X}", self.rgb, self.alpha)
    }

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
            None => self.loaded.as_ref().and_then(|l| l.shader_reference.as_ref()).or_else(|| self.reference.as_ref().filter(|r| {
                // A pinned animation frame remains the left side even when
                // playback loops back to that same image allocation.
                self.loaded.as_ref().is_some_and(|l| l.sequence.len() > 1)
                    || !Arc::ptr_eq(&r.image, &p.image)
            })),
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
        self.samples(area, false).map(|(shown, _)| shown)
    }

    fn samples(&self, area: (f32, f32), paired: bool) -> Option<(Sample, Option<Sample>)> {
        let (u, v) = self.probe?;
        let (left, top) = self.origin.get();
        let cursor = (u - left, v - top);
        let loaded = self.loaded.as_ref()?;
        let photo = loaded.photo.as_ref()?;
        let reference = self.reference_photo(photo);
        let review = loaded.comparison.is_some();
        let first = if review { "Current" } else { "A" };
        let last = if review { "Proposed" } else { "B" };
        let (shown, side, other) = match reference {
            Some(r) if cursor.0 < self.split * area.0 => (r, first, Some((photo, last))),
            Some(r) => (photo, last, Some((r, first))),
            None => (photo, if review { last } else { "Pixel" }, None),
        };
        let mode = self.repeat_for(photo);
        let read = |p, name| pixel_at(p, name, area, self.zoom, self.offset, mode, cursor);
        let visible = read(shown, side)?;
        // Compare the same point on matching still images, even when their
        // resolutions differ. Each buffer supplies its own decoded coordinates.
        let opposite = other
            .filter(|_| paired && self.tile_issue(photo).is_none())
            .and_then(|(p, name)| read(p, name));
        Some((visible, opposite))
    }

    pub(super) fn pick_sources(&self) -> Option<(gpui::ImageId, Option<gpui::ImageId>)> {
        let photo = self.loaded.as_ref()?.photo.as_ref()?;
        matches!(photo.source, PixelSource::Image).then(|| {
            (
                photo.image.id,
                self.reference_photo(photo).map(|r| r.image.id),
            )
        })
    }

    pub(super) fn pick_pixel(
        &mut self,
        painted: (gpui::ImageId, Option<gpui::ImageId>),
        area: (f32, f32),
        position: (f32, f32),
    ) {
        if self.pick_sources() != Some(painted) {
            return;
        }
        self.drag = None;
        self.probe = Some(position);
        self.picked = self.samples(area, true).map(|(shown, other)| Pick {
            ticket: Arc::new(()),
            samples: [Some(shown), other],
            copied: None,
        });
    }

    fn pick_action(&mut self, ticket: &Arc<()>, index: Option<usize>) -> Option<String> {
        let pick = self.picked.as_mut()?;
        if !Arc::ptr_eq(ticket, &pick.ticket) {
            return None;
        }
        let Some(i) = index else {
            self.picked = None;
            return None;
        };
        let sample = pick.samples.get(i).copied().flatten()?;
        pick.copied = Some(i);
        Some(sample.rgba())
    }
}

// A pin holds at most two colors. It never keeps a decoded image alive.
pub(super) struct Pick {
    ticket: Arc<()>,
    samples: [Option<Sample>; 2],
    copied: Option<usize>,
}

impl Pick {
    pub(super) fn controls(&self, cx: &mut Context<StudioApp>) -> Div {
        use crate::app::perf::tip;
        let ticket = self.ticket.clone();
        let clear = tool("pixel-clear", "×", false)
            .flex_none()
            .tooltip(tip("Unpin color and return to hover sampling"))
            .on_click(cx.listener(move |s, _, _, cx| {
                let _ = s.editor.outputs.pick_action(&ticket, None);
                cx.notify();
            }));
        let clear = repeat::measure("pixel-clear", clear, cx);
        let mut chips = row().id("pinned-colors").flex_1().overflow_x_scroll();
        for (i, value) in self.samples.iter().enumerate() {
            let Some(sample) = *value else { continue };
            let ticket = self.ticket.clone();
            let copied = self.copied == Some(i);
            let verb = if copied { "✓" } else { "Copy" };
            let title = format!("{verb} {}{} {}", sample.side, sample.kind, sample.rgba());
            let id = if i == 0 {
                "pixel-visible"
            } else {
                "pixel-paired"
            };
            let chip = tool(id, title, copied)
                .flex_none()
                .whitespace_nowrap()
                .child(sample.swatch())
                .tooltip(tip(format!("{} · Copy as #RRGGBBAA", sample.label())))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if s.tab != Tab::Review || !s.editor_visible() || !s.editor_unobstructed() {
                        return;
                    }
                    if let Some(text) = s.editor.outputs.pick_action(&ticket, Some(i)) {
                        #[cfg(debug_assertions)]
                        if pin_input::intercept(s, &text) {
                            cx.notify();
                            return;
                        }
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        cx.notify();
                    }
                }));
            chips = chips.child(repeat::measure(id, chip, cx));
        }
        row().flex_1().child(clear).child(chips)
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
            edges: None,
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

    fn paired_stills(p: &Photo) -> Browser {
        let mut b = Browser::default();
        b.reset();
        b.reference = Some(image());
        b.loaded = Some(Loaded {
            archive: None,
            recorded_media: None,
            comparison: None,
            path: "image.png".into(),
            sha: "unchanged".into(),
            bytes: 42,
            photo: Some(p.clone()),
            sequence: vec![],
            times: vec![],
            included: vec![],
            text: None,
            json_report: None,
            level: None,
            caption: None,
            shader: None,
            shader_reference: None,
            exact_audio: None,
        });
        b
    }

    #[test]
    fn pin_readout_keeps_both_decoded_coordinates_and_unmodified_alpha_until_replaced() {
        let p = large_image();
        let mut b = paired_stills(&p);
        let painted = b.pick_sources().unwrap();
        b.origin.set((31., 17.));
        b.zoom = 1.5;
        b.offset = (5., -3.);
        b.select_repeat(Repeat::Three);
        b.pick_pixel(painted, (120., 120.), (31. + 23., 17. + 63.));
        b.probe = None; // Move off the preview and onto a copy button.
        let pin = b.picked.as_ref().unwrap();
        assert_eq!(
            pin.samples[0].unwrap().label(),
            "A  ·  1, 0  ·  #090807  ·  A 144"
        );
        assert_eq!(
            pin.samples[1].unwrap().label(),
            "B  ·  3, 1  ·  #03010B  ·  A 193"
        );
        let first = pin.ticket.clone();
        assert_eq!(b.pick_action(&first, Some(0)).as_deref(), Some("#09080790"));
        assert_eq!(b.pick_action(&first, Some(1)).as_deref(), Some("#03010BC1"));
        assert!(b.pick_action(&first, Some(2)).is_none());

        b.pick_pixel(painted, (120., 120.), (31. + 83., 17. + 63.));
        let second = b.picked.as_ref().unwrap().ticket.clone();
        assert!(b.pick_action(&first, Some(0)).is_none());
        assert!(b.pick_action(&first, None).is_none());
        assert_eq!(
            b.pick_action(&second, Some(0)).as_deref(),
            Some("#03010BC1")
        );
        assert!(b.pick_action(&second, None).is_none());
        assert!(b.picked.is_none());
        assert_eq!(b.loaded.as_ref().unwrap().sha, "unchanged");
    }

    #[test]
    fn pinned_review_reads_the_role_destination_and_proposal_without_changing_either() {
        use studio_core::{db::Db, review::sha256_file};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let rel = "_Staging/pier/sprites/coin.png";
        let current = root.join("Assets/_Project/Art/Sprites/pier/coin.png");
        let proposed = root.join(rel);
        for (path, color) in [(&current, [2, 3, 4, 15]), (&proposed, [9, 8, 7, 254])] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            image::RgbaImage::from_pixel(2, 1, image::Rgba(color))
                .save(path)
                .unwrap();
        }
        let hashes = || {
            (
                sha256_file(&current).unwrap(),
                sha256_file(&proposed).unwrap(),
            )
        };
        let before = hashes();
        let db = Db::open_in_memory().unwrap();
        let id = db
            .insert_review_item(
                "pier",
                Some("coin"),
                AssetKind::Sprite,
                Role::UiDesign2d,
                &root,
                rel,
                &json!({}),
                true,
                "",
                &[],
                &before.1,
            )
            .unwrap();
        let item = Item {
            root,
            rel: rel.into(),
            source: "Review",
            review: db.review_item(id).unwrap().map(Box::new),
            expected_sha: None,
        };
        let mut b = Browser::default();
        b.reset();
        b.reference = Some(image()); // An unrelated manual pin must never supply Current.
        b.loaded = Some(inspect(&item).unwrap());
        let painted = b.pick_sources().unwrap();
        b.pick_pixel(painted, (100., 100.), (75., 50.));
        let pin = b.picked.as_ref().unwrap();
        assert_eq!(pin.samples[0].unwrap().compact(), "Proposed #090807 A254");
        assert_eq!(pin.samples[1].unwrap().compact(), "Current #020304 A15");
        let ticket = pin.ticket.clone();
        assert_eq!(
            b.pick_action(&ticket, Some(1)).as_deref(),
            Some("#0203040F")
        );
        assert_eq!(hashes(), before);
        assert_eq!(
            db.review_item(id).unwrap().unwrap().status,
            ReviewStatus::Pending
        );
    }

    #[test]
    fn pin_skips_stale_images_letterboxing_and_unmatched_pair_geometry() {
        let mut p = large_image();
        p.width = 8;
        let mut b = paired_stills(&p);
        let area = (120., 120.);
        let old = b.pick_sources().unwrap();
        b.reference = Some(image()); // Looks identical, but different decoded bytes may be displayed.
        b.pick_pixel(old, area, (30., 60.));
        assert!(b.picked.is_none());
        let current = b.pick_sources().unwrap();
        b.pick_pixel(current, area, (30., 2.));
        assert!(b.picked.is_none());
        b.pick_pixel(current, area, (30., 60.));
        let pin = b.picked.as_ref().unwrap();
        assert_eq!(pin.samples[0].unwrap().rgba(), "#12345600");
        assert!(pin.samples[1].is_none());
        let ticket = pin.ticket.clone();
        b.pick_pixel(current, area, (30., 2.));
        assert!(b.picked.is_none());
        assert!(b.pick_action(&ticket, Some(0)).is_none());
        b.split = 0.;
        b.pick_pixel(current, area, (30., 60.));
        let visible = b.picked.as_ref().unwrap().samples[0].unwrap();
        assert_eq!((visible.side, visible.kind), ("B", " preview"));
        b.reset();
        assert!(b.picked.is_none());
        b.loaded.as_mut().unwrap().photo.as_mut().unwrap().source = PixelSource::Animation;
        assert!(b.pick_sources().is_none());
    }

    #[test]
    fn repeated_wipe_samples_matching_uvs_at_each_resolution_even_after_pan_and_zoom() {
        let p = large_image();
        let mut b = paired_stills(&p);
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
