//! Private, per-checkout browser preferences. An entry is a bookmark, never
//! authority to open a path. Only the current local index supplies files.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Scale {
    Small,
    #[default]
    Medium,
    Large,
}

impl Scale {
    pub(super) fn size(self) -> (f32, f32) {
        match self {
            Self::Small => (84., 64.),
            Self::Medium => (108., 75.),
            Self::Large => (152., 118.),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Settings {
    pub(super) favorites: BTreeSet<PathBuf>,
    pub(super) scale: Scale,
}
const MAX: usize = 512;
const MAX_BYTES: u64 = 256 * 1024;
fn allowed(path: &Path) -> bool {
    path.starts_with("Assets") && path.components().count()>1 && path.to_str().is_some()
        && path.components().all(|p| matches!(p, std::path::Component::Normal(n) if !n.to_string_lossy().starts_with('.')))
}

impl Settings {
    pub(super) fn path(root: &Path) -> Option<PathBuf> {
        let key: String = Sha256::digest(root.as_os_str().as_encoded_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Some(studio_core::config::studio_config_dir()?.join(format!("assets-{key}.json")))
    }
    pub(super) fn read(path: &Path) -> Option<Self> {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let mut data: Self =
            serde_json::from_reader(std::fs::File::open(path).ok()?.take(MAX_BYTES + 1)).ok()?;
        data.favorites.retain(|p| allowed(p));
        (data.favorites.len() <= MAX).then_some(data)
    }
    pub(super) fn toggle(&mut self, rel: &Path) -> bool {
        if self.favorites.remove(rel) {
            return true;
        }
        if self.favorites.len() >= MAX || !allowed(rel) {
            return false;
        }
        self.favorites.insert(rel.to_owned())
    }
    pub(super) fn save(&self, path: &Path) -> Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("No preferences directory"))?;
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "Favorites file too large");
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        std::io::Write::write_all(tmp.as_file_mut(), &bytes)?;
        tmp.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_favorites_are_scoped_bounded_and_relative() {
        let root = tempfile::tempdir().unwrap();
        assert_ne!(
            Settings::path(&root.path().join("a")),
            Settings::path(&root.path().join("b"))
        );
        let prefs = root.path().join("prefs/test.json");
        let mut data = Settings::default();
        for path in [
            "Assets",
            "/Users/test.png",
            "../Assets/x",
            "Assets/../hidden",
            "Library/x",
            "Assets/.hidden",
        ] {
            assert!(!data.toggle(Path::new(path)));
        }
        for path in ["Assets/a/one.png", "Assets/b/one.png"] {
            assert!(data.toggle(Path::new(path)));
        }
        data.scale = Scale::Large;
        data.save(&prefs).unwrap();
        assert_eq!(Some(&data), Settings::read(&prefs).as_ref());
        assert!(data.toggle(Path::new("Assets/b/one.png")));
        assert_eq!(data.favorites.len(), 1);
        for i in 1..MAX {
            assert!(data.toggle(&PathBuf::from(format!("Assets/{i}"))));
        }
        assert!(!data.toggle(Path::new("Assets/overflow")));
        std::fs::write(
            &prefs,
            br#"{"favorites":["../bad","Assets/one.png"],"scale":"Medium"}"#,
        )
        .unwrap();
        assert_eq!(Settings::read(&prefs).unwrap().favorites.len(), 1);
        std::fs::write(&prefs, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(Settings::read(&prefs).is_none());
    }
}
