//! Locate individual edge pairs without changing source, draft, wipe or approvals.
use super::*;
mod measure;
pub(super) use measure::{measure, Edge};

#[derive(Clone, Copy)]
struct Target {
    images: (gpui::ImageId, Option<gpui::ImageId>),
    tile: repeat::Repeat,
    side: usize,
    axis: usize,
    edge: Edge,
}

impl Target {
    fn focus(self, browser: &mut Browser, area: (f32, f32)) -> bool {
        if browser.pick_sources() != Some(self.images) || browser.drag.is_some() || browser.loading
        {
            return false;
        }
        let Some(current) = browser.loaded.as_ref().and_then(|l| l.photo.as_ref()) else {
            return false;
        };
        if browser.repeat_for(current) != self.tile {
            return false;
        }
        let split = if self.images.1.is_some() {
            browser.split
        } else {
            0.
        };
        let (photo, left, right) = if self.side == 0 {
            let Some(reference) = browser.reference_photo(current) else {
                return false;
            };
            (reference, 0., split)
        } else {
            (current, split, 1.)
        };
        if (right - left) * area.0 < 40.
            || area.1 < 40.
            || photo.edges.map(|e| e[self.axis]) != Some(self.edge)
        {
            return false;
        }
        let size = photo.image.size(0);
        let Some([x, y]) = measure::location(
            self.tile.count(),
            [usize::from(size.width), usize::from(size.height)],
            self.axis,
            self.edge.at,
        ) else {
            return false;
        };
        let scale = self.tile.scale(photo, area);
        if !scale.is_finite() || scale <= 0. {
            return false;
        }
        let pitch = (area.0.max(area.1) / 50.).clamp(10., 40.);
        let zoom = (pitch / scale).clamp(1., texels::MAX_ZOOM);
        // Center the pair on its own half of the existing comparison.
        let pan = (
            (left + right - 1.) * 0.5 * area.0 - x * scale * zoom,
            -y * scale * zoom,
        );
        if !pan.0.is_finite() || !pan.1.is_finite() {
            return false;
        }
        browser.zoom = zoom;
        browser.offset = pan;
        browser.crisp = true;
        browser.probe = None;
        true
    }
}

pub(super) fn controls(
    b: &Browser,
    p: &Photo,
    area: (f32, f32),
    cx: &mut Context<StudioApp>,
) -> Div {
    let mut bar = row().flex_none().gap(px(3.));
    let tile = b.repeat_for(p);
    let Some(images) = b.pick_sources() else {
        return bar;
    };
    let reference = b.reference_photo(p);
    for (side, photo) in [reference, Some(p)].into_iter().enumerate() {
        let Some(photo) = photo else { continue };
        let Some(edges) = photo.edges else { continue };
        let paired = reference.is_some();
        let tag = if !paired {
            ""
        } else if side == 0 {
            "A "
        } else {
            "B "
        };
        let size = photo.image.size(0);
        let reduced = photo.width as usize != usize::from(size.width)
            || photo.height as usize != usize::from(size.height);
        let region = if reduced {
            "Scaled preview"
        } else {
            "Decoded preview"
        };
        let width = if !paired {
            1.
        } else if side == 0 {
            b.split
        } else {
            1. - b.split
        };
        let visible = width * area.0 >= 40. && area.1 >= 40.;
        for (axis, edge) in edges.into_iter().enumerate() {
            let (arrow, where_at) = if axis == 0 {
                ("↔", "Left and right edges at row")
            } else {
                ("↕", "Top and bottom edges at column")
            };
            let id = [["seam-a-x", "seam-a-y"], ["seam-b-x", "seam-b-y"]][side][axis];
            let title = format!(
                "{tag}{arrow} Δ{}{}",
                edge.delta,
                if reduced { "*" } else { "" }
            );
            let action = if visible {
                "Click to magnify"
            } else {
                "Widen this side to inspect"
            };
            let hint=format!("{action} · {region}\n{where_at} {} · Peak difference {}/255 in alpha or premultiplied color",edge.at,edge.delta);
            let target = Target {
                images,
                tile,
                side,
                axis,
                edge,
            };
            let view = tool(id, title, false)
                .tooltip(crate::app::perf::tip(hint))
                .when(!visible, |d| d.opacity(0.5).cursor_default())
                .when(visible, |d| {
                    d.on_click(cx.listener(move |s, _, w, cx| {
                        if w.is_window_active()
                            && cx.active_window() == Some(w.window_handle())
                            && w.pending_input().is_none()
                            && s.tab == Tab::Review
                            && s.editor_unobstructed()
                            && target.focus(&mut s.editor.outputs, area)
                        {
                            cx.notify();
                        }
                    }))
                });
            bar = bar.child(repeat::measure(id, view, cx));
        }
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;
    use repeat::{Grid, Repeat};
    fn image(n: u32) -> Photo {
        let b = image::RgbaImage::from_fn(n, n, |x, y| {
            let peak = (x == 0 && y == 2) || (x == 3 && y == n - 1);
            image::Rgba([if peak { 211 } else { 10 }, 3, 5, 255])
        });
        Photo {
            edges: measure(b.as_raw(), n as usize, n as usize),
            source: PixelSource::Image,
            image: Arc::new(RenderImage::new(vec![image::Frame::new(b)])),
            width: n,
            height: n,
            name: "fixture".into(),
            alpha: false,
        }
    }
    fn compare() -> Browser {
        let mut b = Browser::default();
        b.reset();
        b.loaded = Some(Loaded {
            archive: None,
            recorded_media: None,
            path: PathBuf::from("fixture.png"),
            sha: String::new(),
            bytes: 0,
            photo: Some(image(32)),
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
            comparison: None,
        });
        b.reference = Some(image(16));
        b
    }
    #[test]
    fn jumps_land_on_the_requested_side_and_original_row_or_column() {
        let mut b = compare();
        let area = (720., 448.);
        for tile in [Repeat::Two, Repeat::Three] {
            b.select_repeat(tile);
            for side in [0, 1] {
                for axis in [0, 1] {
                    let edge = Edge {
                        delta: 201,
                        at: if axis == 0 { 2 } else { 3 },
                    };
                    let target = Target {
                        images: b.pick_sources().unwrap(),
                        tile,
                        side,
                        axis,
                        edge,
                    };
                    assert!(target.focus(&mut b, area));
                    assert!(b.crisp);
                    assert_eq!(b.split, 0.5);
                    let p = if side == 0 {
                        b.reference.as_ref().unwrap()
                    } else {
                        b.loaded.as_ref().unwrap().photo.as_ref().unwrap()
                    };
                    let grid = Grid::new(p, area, b.zoom, b.offset, tile).unwrap();
                    let x = if side == 0 { 180. } else { 540. };
                    let last = p.width as usize - 1;
                    if axis == 0 {
                        assert_eq!(grid.pixel((x - 1., 224.)), Some((last, 2)));
                        assert_eq!(grid.pixel((x + 1., 224.)), Some((0, 2)));
                    } else {
                        assert_eq!(grid.pixel((x, 223.)), Some((3, last)));
                        assert_eq!(grid.pixel((x, 225.)), Some((3, 0)));
                    }
                }
            }
        }
    }
    #[test]
    fn stale_reference_hidden_wipe_and_different_grid_do_not_move_the_view() {
        let mut b = compare();
        let tile = Repeat::Two;
        let t = Target {
            images: b.pick_sources().unwrap(),
            tile,
            side: 0,
            axis: 0,
            edge: Edge { delta: 201, at: 2 },
        };
        let area = (640., 360.);
        assert!(!t.focus(&mut b, area));
        b.select_repeat(tile);
        b.split = 0.025;
        assert!(!t.focus(&mut b, area));
        b.split = 0.5;
        b.reference = Some(image(16));
        assert!(!t.focus(&mut b, area));
        assert_eq!((b.zoom, b.offset, b.crisp), (1., (0., 0.), false));
    }
}
