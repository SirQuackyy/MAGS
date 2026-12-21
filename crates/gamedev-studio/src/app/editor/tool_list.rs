//! Personal navigation only. No arguments, grants, file names or jobs are saved.
use super::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Default, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Tools {
    #[serde(default)]
    pub(super) favorites: Vec<String>,
    #[serde(default)]
    pub(super) recent: Vec<String>,
}

impl Tools {
    fn path() -> Option<PathBuf> {
        studio_core::config::studio_config_dir().map(|d| d.join("editor-tools.json"))
    }
    pub(super) fn read() -> Self {
        Self::path()
            .and_then(|p| Self::load(&p))
            .unwrap_or_default()
    }
    fn load(path: &Path) -> Option<Self> {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > 32768 {
            return None;
        }
        let mut data: Self = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        for list in [&mut data.favorites, &mut data.recent] {
            let mut seen = std::collections::HashSet::new();
            list.retain(|name| routes::lookup(name).is_some() && seen.insert(name.clone()));
        }
        data.recent.truncate(5);
        Some(data)
    }
    fn write(&self, path: &Path) -> Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("No preferences directory"))?;
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(file.as_file_mut(), self)?;
        file.persist(path)?;
        Ok(())
    }
    pub(super) fn pinned(&self, id: &str) -> bool {
        self.favorites.iter().any(|v| v == id)
    }
    fn change(&mut self, id: &str, pin: bool) -> bool {
        if routes::lookup(id).is_none() {
            return false;
        }
        if pin {
            if self.pinned(id) {
                self.favorites.retain(|n| n != id)
            } else {
                self.favorites.insert(0, id.to_owned());
            }
        } else {
            if self.recent.first().is_some_and(|n| n == id) {
                return false;
            }
            self.recent.retain(|n| n != id);
            self.recent.insert(0, id.to_owned());
            self.recent.truncate(5);
        }
        true
    }
}
impl Editor {
    pub(super) fn remember_tool(&mut self, id: &str, pin: bool) {
        if self.tool_list.change(id, pin)
            && !Tools::path().is_some_and(|p| self.tool_list.write(&p).is_ok())
        {
            self.message = "Tool list changed for this session only".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn favorites_and_recent_tools_round_trip_without_intrusive_state() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("prefs/tools.json");
        let mut data = Tools::default();
        for id in [
            "lighting_apply",
            "unity_console",
            "unity_compile",
            "lighting_bake",
            "vfx_build",
            "vfx_preview",
            "unity_console",
        ] {
            assert!(data.change(id, false));
        }
        assert!(!data.change("unity_console", false));
        assert!(!data.change("old_tool", true));
        assert_eq!(data.recent.len(), 5);
        assert_eq!(data.recent[0], "unity_console");
        data.change("lighting_apply", true);
        data.write(&file).unwrap();
        let mut reopened = Tools::load(&file).unwrap();
        assert_eq!(data, reopened);
        reopened.change("lighting_apply", true);
        assert!(!reopened.pinned("lighting_apply"));
        std::fs::write(&file,br#"{"favorites":["old","vfx_build","vfx_build"],"recent":["../path","unity_compile"]}"#).unwrap();
        let clean = Tools::load(&file).unwrap();
        assert_eq!(clean.favorites, ["vfx_build"]);
        assert_eq!(clean.recent, ["unity_compile"]);
        std::fs::write(&file, "x".repeat(32769)).unwrap();
        assert!(Tools::load(&file).is_none());
    }
}
