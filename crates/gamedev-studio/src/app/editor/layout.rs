//! Local display preferences. Never store a project path, a selection, a
//! pending gesture or the user's Play state in a layout.
use super::*;
pub(super) mod library;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Ratios {
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Ratios {
    fn valid(&self) -> bool {
        (0.12..=0.34).contains(&self.left)
            && (0.17..=0.38).contains(&self.right)
            && (0.14..=0.55).contains(&self.bottom)
            && self.left + self.right <= 0.68
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Layouts {
    version: u8,
    pub active: Mode,
    ratios: [Ratios; 3],
    #[serde(default)]
    pub(super) tools: [tool_dock::Placement; 3],
    #[serde(default)]
    pub(super) windows: [[Option<floating::Placement>; 3]; 3],
}

impl Default for Layouts {
    fn default() -> Self {
        Self {
            version: 1,
            windows: Default::default(),
            tools: Default::default(),
            active: Mode::Studio,
            ratios: [
                Ratios {
                    left: 0.19,
                    right: 0.265,
                    bottom: 0.30,
                },
                Ratios {
                    left: 0.205,
                    right: 0.21,
                    bottom: 0.31,
                },
                Ratios {
                    left: 0.16,
                    right: 0.29,
                    bottom: 0.36,
                },
            ],
        }
    }
}

impl Layouts {
    fn path() -> Option<PathBuf> {
        studio_core::config::studio_config_dir().map(|d| d.join("editor-layouts.json"))
    }
    fn load(path: &std::path::Path) -> Option<Self> {
        if std::fs::metadata(path).ok()?.len() > 16384 {
            return None;
        }
        let mut file: Self = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        if file.version != 1 || !file.ratios.iter().all(Ratios::valid) {
            return None;
        }
        for setting in &mut file.tools {
            if !setting.valid() {
                *setting = Default::default();
            }
        }
        // Only the original, untouched Playtest preset reserved a right Inspector.
        // Keep custom pane sizes and placements, including offscreen recovery data.
        let slot = Mode::Playtest as usize;
        if file.ratios[slot]
            == (Ratios {
                left: 0.15,
                right: 0.21,
                bottom: 0.19,
            })
            && file.windows[slot].iter().all(Option::is_none)
        {
            file.ratios[slot] = Self::default().ratios[slot];
        }
        Some(file)
    }
    pub fn read() -> Self {
        Self::path()
            .and_then(|p| Self::load(&p))
            .unwrap_or_default()
    }
    fn write(&self, path: &std::path::Path) -> Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Missing preferences directory"))?;
        std::fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), self)?;
        temp.persist(path)?;
        Ok(())
    }
    pub fn current(&self) -> Ratios {
        self.ratios[self.active as usize]
    }
}

impl Editor {
    pub(super) fn save_layout(&mut self) {
        let ratios = Ratios {
            left: self.split,
            right: self.right,
            bottom: self.bottom,
        };
        if !ratios.valid() {
            self.message = "Layout out of range".into();
            return;
        }
        self.layouts.ratios[self.mode as usize] = ratios;
        self.layouts.active = self.mode;
        if !Layouts::path().is_some_and(|p| self.layouts.write(&p).is_ok()) {
            self.message = "Layout changed for this session only".into();
        }
    }
    pub(super) fn switch_layout(&mut self, mode: Mode, reset: bool) {
        if reset {
            self.layouts.windows[mode as usize] = Default::default();
            self.layouts.tools[mode as usize] = Default::default();
            self.layouts.ratios[mode as usize] = Layouts::default().ratios[mode as usize];
        }
        self.mode = mode;
        self.journal.browsing = false;
        self.layouts.active = mode;
        let r = self.layouts.current();
        self.split = r.left;
        self.bottom = r.bottom;
        self.right = r.right;
        self.maximized = false;
        self.outputs.restore_presentation();
        self.release();
        self.save_layout();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_untouched_playtest_preset_is_reflowed_without_writing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("layouts.json");
        let mut previous = Layouts::default();
        previous.ratios[1] = Ratios {
            left: 0.15,
            right: 0.21,
            bottom: 0.19,
        };
        previous.write(&p).unwrap();
        let before = std::fs::read(&p).unwrap();
        assert_eq!(Layouts::load(&p).unwrap(), Layouts::default());
        assert_eq!(before, std::fs::read(&p).unwrap());
        previous.ratios[1].bottom = 0.26;
        previous.write(&p).unwrap();
        assert_eq!(Layouts::load(&p).unwrap(), previous);
    }
    #[test]
    fn layout_round_trip_and_corrupt_preference_recovery() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("layouts.json");
        let mut prefs = Layouts::default();
        for m in [Mode::Studio, Mode::Playtest, Mode::Review] {
            prefs.active = m;
            prefs.ratios[m as usize].left += 0.01;
            prefs.write(&p).unwrap();
            assert_eq!(Layouts::load(&p), Some(prefs));
        }
        prefs.ratios[1].bottom = 1.2;
        prefs.write(&p).unwrap();
        assert!(Layouts::load(&p).is_none());
        std::fs::write(&p, b"{").unwrap();
        assert_eq!(Layouts::load(&p).unwrap_or_default(), Layouts::default());
    }
}
