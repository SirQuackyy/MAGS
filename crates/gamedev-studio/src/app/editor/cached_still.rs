//! Read-only fallback when offline or the attached peer has no screenshot command.
//! Stored captures are never frame receipts and have no picking surface.
use super::*;
use std::io::Read;
use std::path::Path;

pub(super) struct Capture {
    pub image: Arc<RenderImage>,
    modified: SystemTime,
}
impl Capture {
    pub(super) fn label(&self, connected: bool) -> String {
        let age = match self.modified.elapsed().map(|d| d.as_secs()) {
            Ok(t) if t < 60 => "less than a minute ago".to_string(),
            Ok(t) if t < 3600 => format!("{} min ago", t / 60),
            Ok(t) if t < 86400 => format!("{} h ago", t / 3600),
            Ok(t) => format!("{} d ago", t / 86400),
            Err(_) => "time unknown".into(),
        };
        if connected {
            format!("Saved still · Read-only · {age} · Screenshot unavailable")
        } else {
            format!("Saved capture   ·   {age}   ·   Offline   ·   Read-only")
        }
    }
}

// The bridge also stores Camera Rig, Cutscene and VFX frame sets here.
fn is_still_file(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        && !path.file_stem().and_then(|stem| stem.to_str()).is_some_and(|stem| {
            stem.rsplit_once('_').is_some_and(|(_, sample)| {
                sample.len() == 2 && sample.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app) fn lab_cached_scene_bytes(&self) -> Option<&[u8]> {
        self.editor.cached.as_ref()?.image.as_bytes(0)
    }
}

fn latest(root: &Path) -> Option<Capture> {
    let root = root.canonicalize().ok()?;
    let relative = Path::new("Library/AgentBridge/shots");
    let folder = root.join(relative);
    if folder.canonicalize().ok()? != folder {
        return None;
    }
    let mut entries = Vec::new();
    for item in folder.read_dir().ok()?.take(4096).flatten() {
        if !item.file_type().is_ok_and(|f| f.is_file()) || !is_still_file(&item.path()) {
            continue;
        }
        let Ok(time) = item.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        entries.push((time, item.file_name()));
    }
    entries.sort_unstable_by(|a, b| b.cmp(a));
    entries.into_iter().take(6).find_map(|(modified, name)| {
        let path = outputs::project_path(&root, &relative.join(name)).ok()?;
        let f = std::fs::File::open(path).ok()?;
        let meta = f.metadata().ok()?;
        if meta.len() > 16 * 1024 * 1024 || meta.modified().ok()? != modified {
            return None;
        }
        let mut bytes = Vec::new();
        f.take(meta.len() + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != meta.len() {
            return None;
        }
        let mut decoder =
            image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(64 * 1024 * 1024);
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        decoder.limits(limits);
        let decoded = decoder.decode().ok()?;
        let mut rgba = if decoded.width() > 1920 || decoded.height() > 1080 {
            decoded.thumbnail(1920, 1080).into_rgba8()
        } else {
            decoded.into_rgba8()
        };
        for p in rgba.pixels_mut() {
            p.0.swap(0, 2);
        }
        Some(Capture {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
            modified,
        })
    })
}

impl Editor {
    pub(super) fn can_capture_still(&self) -> bool {
        self.connected && self.peer.as_ref().is_some_and(|peer| peer.screenshot)
    }

    pub(super) fn showing_reference(&self) -> bool {
        self.still.is_some() || self.cached.is_some() || self.cache_request.is_some()
    }

    pub(super) fn still_label(&self) -> &'static str {
        if self.still.is_some() {
            if self.picture.is_some() {
                "Stream"
            } else {
                "Hide still"
            }
        } else if self.cached.is_some() || self.cache_request.is_some() {
            "Hide still"
        } else if !self.can_capture_still() {
            "Saved still"
        } else {
            "Still"
        }
    }
    pub(super) fn dismiss_cached(&mut self, cx: &mut Context<StudioApp>) {
        self.cache_request = None;
        self.missing_capture = false;
        if let Some(capture) = self.cached.take() {
            cx.drop_image(capture.image, None);
        }
    }
    pub(super) fn show_cached(&mut self, cx: &mut Context<StudioApp>) {
        let Some(link) = &self.link else {
            return;
        };
        if self.can_capture_still() || self.showing_reference() {
            return;
        }
        let root = link.root.clone();
        let requested_root = root.clone();
        let connected = self.connected;
        let project = self.peer.as_ref().map(|peer| peer.project.clone());
        self.cancel_camera();
        self.align_paint.set(None);
        self.camera_bounds.set(None);
        let key = Arc::new(());
        let token = Arc::downgrade(&key);
        self.cache_request = Some(key);
        self.missing_capture = false;
        self.message = "Looking for a saved capture…".into();
        cx.spawn(async move |app, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let canonical = root.canonicalize().ok()?;
                    if connected && project.as_ref() != Some(&canonical) {
                        return None;
                    }
                    latest(&canonical)
                })
                .await;
            let _ = app.update(cx, |app, cx| {
                if app.output_root().as_ref() != Some(&requested_root) {
                    return;
                }
                let e = &mut app.editor;
                if e.connected != connected
                    || e.can_capture_still()
                    || !e
                        .cache_request
                        .as_ref()
                        .is_some_and(|v| token.ptr_eq(&Arc::downgrade(v)))
                {
                    return;
                }
                e.cache_request = None;
                e.missing_capture = result.is_none();
                e.cached = result;
                e.message = if e.cached.is_some() && connected {
                    "Screenshot unavailable · displaying a saved, read-only still"
                } else if e.cached.is_some() {
                    "Unity offline · displaying a saved capture"
                } else if connected {
                    "No readable saved still · open this project in Unity"
                } else {
                    "No saved capture found · open Unity and reconnect"
                }
                .into();
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_capture_is_bounded_project_local_and_explicitly_labeled() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let folder = root.join("Library/AgentBridge/shots");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("broken.png"), b"not a PNG").unwrap();
        image::RgbaImage::new(4, 4)
            .save(root.join("external.png"))
            .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("external.png"), folder.join("linked.png")).unwrap();
        assert!(latest(root).is_none());
        image::RgbaImage::new(8, 4)
            .save(folder.join("saved.png"))
            .unwrap();
        let shot = latest(root).unwrap();
        assert!(shot.label(false).contains("Read-only"));
        assert!(shot.label(false).contains("Offline"));
        assert!(shot.label(true).starts_with("Saved still · Read-only"));
        assert!(!shot.label(true).contains("Offline"));
    }

    #[test]
    fn offline_capture_excludes_tool_renders_and_newer_frame_sets() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Library/AgentBridge/shots");
        std::fs::create_dir_all(&folder).unwrap();
        let shot = folder.join("req-saved.png");
        image::RgbaImage::from_pixel(16, 8, image::Rgba([1, 2, 3, 255]))
            .save(&shot).unwrap();
        std::fs::File::options().write(true).open(shot).unwrap().set_times(
            std::fs::FileTimes::new().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(3600))
        ).unwrap();
        for i in 0..10 {
            image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 8, 7, 255]))
                .save(folder.join(format!("sample_{i:02}.png"))).unwrap();
        }
        let shader_renders = root.path().join("Library/AgentBridge/shader-previews");
        std::fs::create_dir_all(&shader_renders).unwrap();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([4, 5, 6, 255]))
            .save(shader_renders.join("preview.png")).unwrap();
        let scene = latest(root.path()).unwrap();
        assert_eq!(&scene.image.as_bytes(0).unwrap()[..4], &[3, 2, 1, 255]);
    }

    fn peer_editor(
        screenshot: bool,
        modern: bool,
    ) -> (Editor, async_channel::Receiver<(Operation, Instant)>) {
        let (send, requests) = async_channel::bounded(2);
        let mut e = Editor {
            link: Some(Connection {
                root: PathBuf::new(),
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            ..Default::default()
        };
        e.received(Reply::Connected(Peer {
            version: "fixture".into(),
            pid: 42,
            project: PathBuf::new(),
            epoch: modern.then(|| "epoch".into()),
            screenshot,
            shader_preview: false,
            shader_scene_mesh: false,
        }));
        if modern {
            e.received(Reply::Snapshot(
                json!({"epoch":"epoch","playing":false,"rows":[]}),
            ));
        } else {
            e.received(Reply::Legacy(
                json!({"roots":[]}),
                json!({"isPlaying":false}),
            ));
        }
        (e, requests)
    }

    #[test]
    fn only_explicit_screenshot_capability_can_capture_even_for_a_legacy_peer() {
        for modern in [false, true] {
            for screenshot in [false, true] {
                let (mut e, requests) = peer_editor(screenshot, modern);
                assert_eq!(e.modern, modern);
                assert_eq!(
                    e.still_label(),
                    if screenshot { "Still" } else { "Saved still" }
                );
                e.send(Operation::Still);
                assert_eq!(e.busy, screenshot);
                if screenshot {
                    assert!(matches!(requests.try_recv(), Ok((Operation::Still, _))));
                }
                e.received(Reply::Lost("disconnected".into()));
                assert!(!e.can_capture_still());
                assert_eq!(e.still_label(), "Saved still");
                assert!(requests.try_recv().is_err());
            }
        }
        let unknown = Editor {
            connected: true,
            ..Default::default()
        };
        assert!(!unknown.can_capture_still());
    }

    #[test]
    fn pending_and_loaded_stills_block_live_reference_actions_but_leave_game_independent() {
        let (mut e, requests) = peer_editor(false, true);
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]));
        let frame = || Picture {
            size: PreviewSize::Full,
            image: image.clone(),
            input: true,
            camera_ack: Some(77),
            transform_preview: true,
            axes: None,
            stream: 7,
            seq: 5,
            capture: now(),
            drops: 0,
        };
        e.picture = Some(frame());
        assert!(e.navigable(7));
        for loading in [true, false] {
            e.cache_request = loading.then(|| Arc::new(()));
            e.cached = (!loading).then(|| Capture {
                image: image.clone(),
                modified: SystemTime::now(),
            });
            assert!(e.showing_reference());
            assert_eq!(e.still_label(), "Hide still");
            assert!(!e.navigable(7));
            for action in [
                "pick",
                "frame",
                "alignToView",
                "handleMode",
                "snapQuery",
                "snapCommit",
                "begin",
            ] {
                e.object(action, json!({"stream":7,"sequence":5}));
                assert!(!e.busy, "{action}");
                assert!(requests.try_recv().is_err(), "{action}");
            }
        }
        e.mode = Mode::Playtest;
        e.state = json!({"playing":true,"paused":false});
        e.game = Some(frame());
        assert!(e.game_ready());
        e.game = None;
        assert!(!e.game_ready());
        e.state["playing"] = json!(false);
        e.cached = None;
        e.picture = Some(frame());
        assert!(e.navigable(7));
        e.object("pick", json!({"stream":7,"sequence":5}));
        assert!(matches!(
            requests.try_recv(),
            Ok((Operation::Objects(_), _))
        ));
    }
}
