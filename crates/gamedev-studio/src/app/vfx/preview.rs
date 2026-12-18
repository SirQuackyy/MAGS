use anyhow::Result;
use serde_json::Value;
use std::{ops::Deref, path::{Path, PathBuf}};
use studio_media::frame_capture::{Capture, Request};

pub(super) const SAMPLES: usize = 8;
pub(super) const SIZE: u32 = 256;

pub(super) struct Preview {
    capture: Capture,
    pub(super) prefab: String,
    pub(super) root: PathBuf,
    pub(super) source: &'static str,
}

impl Deref for Preview {
    type Target = Capture;

    fn deref(&self) -> &Capture {
        &self.capture
    }
}

impl Preview {
    pub(super) fn compose(
        root: &Path,
        prefab: String,
        times: &[f64],
        reply: Value,
        gif: bool,
    ) -> Result<Self> {
        let capture = Capture::compose(
            root,
            root,
            Path::new(".gamedev-studio/vfx"),
            Request {
                prefab: &prefab,
                size: SIZE,
                times,
                bridge_id: None,
                gif,
            },
            reply,
        )?;
        Ok(Self {
            capture,
            prefab,
            root: root.to_path_buf(),
            source: "Unity VFX preview",
        })
    }
}
