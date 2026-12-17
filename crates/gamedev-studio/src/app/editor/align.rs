//! Align the selected Transform to the image that GPUI actually painted.
//! The frame is a reference only. Unity supplies and verifies the world pose.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct PaintedView {
    pub(super) stream: u64,
    pub(super) sequence: u64,
    pub(super) captured: u64,
    pub(super) ack: u64,
    pub(super) projection: u64,
}

impl PaintedView {
    pub(super) fn from_scene(e: &Editor, frame: &Picture) -> Option<Self> {
        if e.state["handleModes"]["alignToView"] != 1 || e.drag.is_some() || e.camera_drag.is_some()
        {
            return None;
        }
        let projection = e.handle_projection()?;
        // An off-screen camera object has no visible grip. Unity still binds
        // that frame to the current projection stamp in its bounded pose list.
        if frame.axes.is_some_and(|a| a.revision != projection) {
            return None;
        }
        Some(Self {
            stream: frame.stream,
            sequence: frame.seq,
            captured: frame.capture,
            ack: frame.camera_ack?,
            projection,
        })
    }
}

impl Editor {
    pub(super) fn align_request(&self, at: u64) -> Result<PaintedView, &'static str> {
        let state = &self.state;
        let modes = &state["handleModes"];
        if !self.modern || modes["alignToView"] != 1 {
            return Err("Align needs a compatible Unity bridge with a live Scene preview.");
        }
        if self.panel != Panel::Scene {
            return Err("Focus Scene to align the selected object to this view.");
        }
        if self.busy || self.drag.is_some() || self.camera_drag.is_some() || self.capture {
            return Err("Finish the current Scene or Game gesture before aligning.");
        }
        let selected = &state["selection"];
        if !selected["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("GlobalObjectId_"))
            || !selected["scene"]
                .as_str()
                .is_some_and(|path| path.starts_with("Assets/") && path.ends_with(".unity"))
        {
            return Err("Select one saved scene object. Save the scene first if needed.");
        }
        match modes["alignIssue"].as_str() {
            Some("") => {}
            Some("multiple") => return Err("Align needs a single selection in Unity."),
            Some("shear") => return Err("Uneven or mirrored parent scale prevents alignment."),
            Some("readonly") => return Err("Align needs an editable 3D Transform."),
            _ => return Err("Wait for Unity to confirm a saved, editable selection."),
        }
        if self.follow_state() == Some(true) {
            return Err("Turn off Follow before aligning the selected object.");
        }
        let stale = "Wait for a fresh, stationary Scene image before aligning.";
        let view = self.align_paint.get().ok_or(stale)?;
        let current = self.picture.as_ref().ok_or(stale)?;
        if !self.navigable(view.stream)
            || self.follow_state() != Some(false)
            || state["cameraFollow"]["ack"] != view.ack
            || current.camera_ack != Some(view.ack)
            || self.handle_projection() != Some(view.projection)
            || view.sequence == 0
            || current.seq < view.sequence
            || at.checked_sub(view.captured).is_none_or(|age| age > 250)
            || self.last_scene_motion.is_some_and(|(stream, sent)| {
                // A dropped motion expires at the bridge. Only a later
                // capture can recover without an acknowledgement.
                stream == view.stream && view.ack < sent && view.captured < sent.saturating_add(300)
            })
        {
            return Err(stale);
        }
        Ok(view)
    }

    pub(super) fn align_selection(&mut self) {
        let issued = now();
        let view = match self.align_request(issued) {
            Ok(view) => view,
            Err(message) => {
                self.message = message.into();
                return;
            }
        };
        self.align_paint.set(None);
        self.object(
            "alignToView",
            json!({
                "sequence":view.sequence, "capturedMs":view.captured, "issuedMs":issued,
                "ack":view.ack, "projection":view.projection, "stream":view.stream,
                "session":self.state["cameraFollow"]["session"],
                "scene":self.state["selection"]["scene"],
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (Editor, async_channel::Receiver<(Operation, Instant)>) {
        let (send, ops) = async_channel::bounded(2);
        let e = Editor {
            connected: true,
            modern: true,
            panel: Panel::Scene,
            state: json!({
                "playing":false, "revision":42,
                "selection":{"id":"GlobalObjectId_A","scene":"Assets/Dock.unity"},
                "cameraFollow":{"version":1,"session":"0123456789abcdef0123456789abcdef",
                    "target":"","stream":-1,"ack":89},
                "handleModes":{"version":1,"target":"GlobalObjectId_A","revision":42,
                     "center":false,"global":false,"blocked":"","centerIssue":"bounds",
                     "rotationIssue":"","alignIssue":"","alignToView":1,"projection":901}
            }),
            link: Some(Connection {
                root: PathBuf::new(),
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            picture: Some(Picture {
                size: PreviewSize::Compact,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(
                    image::RgbaImage::new(1, 1),
                )])),
                input: false,
                camera_ack: Some(89),
                transform_preview: true,
                axes: None,
                stream: 0,
                seq: 8,
                capture: now(),
                drops: 0,
            }),
            ..Default::default()
        };
        (e, ops)
    }

    fn paint(e: &Editor) {
        e.align_paint
            .set(PaintedView::from_scene(e, e.picture.as_ref().unwrap()));
    }

    #[test]
    fn one_explicit_gesture_uses_the_painted_pose_without_client_coordinates() {
        let (mut e, ops) = app();
        e.align_selection();
        assert!(ops.is_empty());
        paint(&e);
        let capture = e.picture.as_ref().unwrap().capture;
        e.picture.as_mut().unwrap().seq += 1;
        e.align_selection();
        e.align_selection();
        let (Operation::Objects(args), _) = ops.try_recv().unwrap() else {
            panic!()
        };
        assert!(ops.is_empty());
        assert_eq!(args["action"], "alignToView");
        assert_eq!(args["id"], "GlobalObjectId_A");
        assert_eq!(args["scene"], "Assets/Dock.unity");
        assert_eq!(args["stream"], 0);
        assert_eq!(args["sequence"], 8);
        assert_eq!(args["capturedMs"], capture);
        assert_eq!(args["ack"], 89);
        assert_eq!(args["projection"], 901);
        assert_eq!(args["revision"], 42);
        assert!(args.get("position").is_none() && args.get("rotation").is_none());
    }

    #[test]
    fn stale_or_changed_view_and_unsupported_selections_cannot_align() {
        let (mut e, ops) = app();
        paint(&e);
        let captured = e.picture.as_ref().unwrap().capture;
        assert!(e.align_request(captured + 251).is_err());
        assert!(e.align_request(captured - 1).is_err());
        e.last_scene_motion = Some((0, captured));
        e.align_selection();
        e.last_scene_motion = None;
        e.panel = Panel::Inspector;
        e.align_selection();
        e.panel = Panel::Scene;
        e.picture.as_mut().unwrap().stream = 2;
        e.align_selection();
        e.picture.as_mut().unwrap().stream = 0;
        e.picture.as_mut().unwrap().camera_ack = Some(90);
        e.align_selection();
        e.picture.as_mut().unwrap().camera_ack = Some(89);
        let base = e.state.clone();
        for (key, value) in [
            ("alignToView", Value::Null),
            ("target", json!("GlobalObjectId_B")),
            ("revision", json!(43)),
            ("alignIssue", json!("multiple")),
            ("alignIssue", json!("shear")),
            ("blocked", json!("singular")),
            ("projection", json!(902)),
            ("alignIssue", json!("readonly")),
        ] {
            e.state = base.clone();
            e.state["handleModes"][key] = value;
            e.align_selection();
            assert!(ops.is_empty(), "{key}");
        }
        e.state = base;
        e.state["cameraFollow"]["target"] = json!("GlobalObjectId_A");
        e.state["cameraFollow"]["stream"] = json!(0);
        e.align_selection();
        e.state["selection"]["scene"] = json!("");
        e.align_selection();
        assert!(ops.is_empty());
    }
}
