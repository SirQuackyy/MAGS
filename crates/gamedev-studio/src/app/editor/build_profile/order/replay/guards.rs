//! The screenshot peer can report completion. It never grants foreground ownership.
use std::{io, path::Path};

pub(super) struct WindowState {
    pub active: bool,
    pub primary: bool,
    pub blurred: bool,
    pub modified: bool,
    pub composing: bool,
}

impl WindowState {
    pub fn block(&self, point: Option<(f32, f32)>, viewport: (f32, f32)) -> Option<&'static str> {
        if !self.active {
            return Some("inactive-window");
        }
        if !self.primary {
            return Some("foreign-active-window");
        }
        if self.blurred {
            return Some("interrupted-activation");
        }
        if self.modified {
            return Some("held-modifier");
        }
        if self.composing {
            return Some("pending-input");
        }
        if let Some((x, y)) = point {
            let (w, h) = viewport;
            if !(x > 4. && x < w - 4. && y > 8. && y < h - 24.) {
                return Some("clipped-control");
            }
        }
        None
    }
}

pub(super) fn captured(path: &Path, expected: &[u8]) -> io::Result<bool> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
        Ok(meta) => {
            if !meta.is_file()
                || meta.len() != expected.len() as u64
                || std::fs::read(path)? != expected
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "foreign capture receipt",
                ));
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screening_keeps_focus_loss_distinct_from_geometry() {
        let mut state = WindowState {
            active: true,
            primary: true,
            blurred: false,
            modified: false,
            composing: false,
        };
        let point = Some((650., 587.));
        let dims = (1180., 772.);
        assert_eq!(state.block(point, dims), None);
        for bad in [
            (4., 587.),
            (1176., 587.),
            (650., 8.),
            (650., 748.),
            (f32::NAN, 0.),
        ] {
            assert_eq!(state.block(Some(bad), dims), Some("clipped-control"));
        }
        state.composing = true;
        assert_eq!(state.block(point, dims), Some("pending-input"));
        state.modified = true;
        assert_eq!(state.block(point, dims), Some("held-modifier"));
        state.blurred = true;
        assert_eq!(state.block(point, dims), Some("interrupted-activation"));
        state.primary = false;
        assert_eq!(state.block(point, dims), Some("foreign-active-window"));
        state.active = false;
        assert_eq!(state.block(point, dims), Some("inactive-window"));
    }

    #[test]
    fn acknowledgement_is_for_this_capture_only() {
        let path = std::env::temp_dir().join(format!("mags-order-ack-{}", std::process::id()));
        assert!(!captured(&path, b"old").unwrap());
        std::fs::File::create_new(&path).unwrap();
        assert!(captured(&path, b"new").is_err());
        std::fs::write(&path, b"new").unwrap();
        assert!(captured(&path, b"old").is_err());
        assert!(captured(&path, b"new").unwrap());
        std::fs::remove_file(path).unwrap();
    }
}
