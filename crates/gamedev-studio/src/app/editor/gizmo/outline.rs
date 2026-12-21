//! A display-only boundary, independent of handle availability and hit testing.
//! It describes selected geometry, including portions behind other scene objects.
use super::*;
use studio_core::editor_session::SelectionOutline;

#[derive(Clone, Copy)]
pub(in crate::app::editor) struct Outline {
    shape: SelectionOutline,
    #[cfg(debug_assertions)]
    trace: Option<(u64, u64, u64)>,
}

impl Editor {
    fn outline_matches(&self, frame: &Picture, projection: u64, at: u64) -> bool {
        self.connected
            && self.modern
            && self.state["playing"] == false
            && self.state["handleModes"]["version"] == 1
            && self.handle_projection() == Some(projection)
            && !self.capture
            && !self.showing_reference()
            && !self.save_unconfirmed
            && frame.camera_ack.is_some()
            && frame.seq != 0
            && self
                .picture
                .as_ref()
                .is_some_and(|current| std::ptr::eq(frame, current))
            && at.checked_sub(frame.capture).is_some_and(|age| age < 500)
    }

    pub(in crate::app::editor) fn selection_outline(&self, frame: &Picture) -> Option<Outline> {
        let axes = frame.axes.as_ref()?;
        let shape = axes.outline?;
        self.outline_matches(frame, axes.revision, now())
            .then_some(Outline {
                shape,
                #[cfg(debug_assertions)]
                trace: (self.lab.is_some()
                    && std::env::var("MAGS_TRACE_OUTLINE").as_deref() == Ok("1"))
                .then_some((frame.stream, frame.seq, axes.revision)),
            })
    }
}

fn point_in_image([x, y, w, h]: [f32; 4], [u, v]: XY) -> Point<Pixels> {
    pt([x + w * u, y + h * v])
}

impl Outline {
    pub(in crate::app::editor) fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let rect = shell::image_rect(bounds);
        if rect[2] < 32. || rect[3] < 18. {
            return;
        }
        // One batched dark keyline and a cobalt highlight in logical points.
        // Keep the handle strokes above this shape on every tool and DPI.
        for (width, color) in [(3.25, 0x102239), (1.65, 0x65bbff)] {
            let mut path = PathBuilder::stroke(px(width));
            for [a, b] in self.shape.segments() {
                path.move_to(point_in_image(rect, a));
                path.line_to(point_in_image(rect, b));
            }
            let Ok(stroke) = path.build() else { return };
            window.paint_path(stroke, rgb(color));
        }
        #[cfg(debug_assertions)]
        if let Some((stream, seq, projection)) = self.trace {
            println!(
                "MAGS_OUTLINE {stream} {seq} {projection} {}",
                self.shape.segments().count()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Editor {
        Editor {
            connected: true,
            modern: true,
            state: json!({"playing":false,"revision":2,"selection":{"id":"selected"},
                "handleModes":{"version":1,"revision":2,"projection":9,"target":"selected",
                "blocked":"","center":false,"global":true,"centerIssue":"","rotationIssue":""}}),
            picture: Some(Picture {
                size: PreviewSize::Compact,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(
                    image::RgbaImage::new(1, 1),
                )])),
                input: false,
                camera_ack: Some(0),
                transform_preview: true,
                axes: None,
                stream: 0,
                seq: 5,
                capture: 1000,
                drops: 0,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn selection_outline_never_reuses_a_stale_projection_or_another_image() {
        let mut e = editor();
        let current = |e: &Editor| e.outline_matches(e.picture.as_ref().unwrap(), 9, 1499);
        assert!(current(&e));
        let frame = e.picture.as_ref().unwrap();
        assert!(!e.outline_matches(frame, 8, 1099));
        assert!(!e.outline_matches(frame, 9, 1500));
        assert!(!e.outline_matches(frame, 9, 999));
        assert!(!e.outline_matches(editor().picture.as_ref().unwrap(), 9, 1199));
        for (path, other) in [
            ("/selection/id", json!("other")),
            ("/playing", json!(true)),
            ("/revision", json!(3)),
            ("/handleModes/blocked", json!("readonly")),
            ("/handleModes/projection", json!(8)),
            ("/handleModes", Value::Null),
        ] {
            let mut changed = editor();
            *changed.state.pointer_mut(path).unwrap() = other;
            assert!(!current(&changed), "{path}");
        }
        e.picture.as_mut().unwrap().camera_ack = None;
        assert!(!current(&e));
        e.picture.as_mut().unwrap().camera_ack = Some(7);
        e.save_unconfirmed = true;
        assert!(!current(&e));
        e.save_unconfirmed = false;
        e.connected = false;
        assert!(!current(&e));
    }

    #[test]
    fn selection_outline_tracks_the_contained_image_across_resize_and_scale() {
        for scale in [1., 1.5, 2.] {
            let rect = shell::image_rect(Bounds::new(
                point(px(20. * scale), px(40. * scale)),
                gpui::size(px(400. * scale), px(300. * scale)),
            ));
            assert_eq!(
                point_in_image(rect, [0., 0.]),
                pt([20. * scale, 77.5 * scale])
            );
            assert_eq!(
                point_in_image(rect, [1., 1.]),
                pt([420. * scale, 302.5 * scale])
            );
        }
    }
}
