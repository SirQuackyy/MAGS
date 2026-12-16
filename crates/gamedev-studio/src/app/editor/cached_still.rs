//! Read-only fallback when no Editor can respond to a new camera request.
//! Stored captures are never frame receipts and have no picking surface.
use super::*;
use std::io::Read;
use std::path::Path;

pub(super) struct Capture {
    pub image: Arc<RenderImage>,
    modified: SystemTime,
}
impl Capture {
    pub(super) fn label(&self) -> String {
        let age = match self.modified.elapsed().map(|d| d.as_secs()) {
            Ok(t) if t < 60 => "less than a minute ago".to_string(),
            Ok(t) if t < 3600 => format!("{} min ago", t / 60),
            Ok(t) if t < 86400 => format!("{} h ago", t / 3600),
            Ok(t) => format!("{} d ago", t / 86400),
            Err(_) => "time unknown".into(),
        };
        format!("Saved capture   ·   {age}   ·   Offline   ·   Read-only")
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
        if !item.file_type().is_ok_and(|f| f.is_file())
            || item
                .path()
                .extension()
                .is_none_or(|s| !s.eq_ignore_ascii_case("png"))
        {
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
    pub(super) fn still_label(&self) -> &'static str {
        if self.still.is_some() {
            "Stream"
        } else if self.cached.is_some() || self.cache_request.is_some() {
            "Hide still"
        } else if !self.connected {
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
        let root = link.root.clone();
        let key = Arc::new(());
        let token = Arc::downgrade(&key);
        self.cache_request = Some(key);
        self.missing_capture = false;
        self.message = "Looking for a saved capture…".into();
        cx.spawn(async move |app, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { latest(&root) })
                .await;
            let _ = app.update(cx, |app, cx| {
                let e = &mut app.editor;
                if e.connected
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
                e.message = if e.cached.is_some() {
                    "Unity offline · displaying a saved capture"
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
        assert!(shot.label().contains("Read-only"));
        assert!(shot.label().contains("Offline"));
    }
}
