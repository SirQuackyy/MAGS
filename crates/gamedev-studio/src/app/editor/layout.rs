//! Local display preferences. Never store a project path, a selection, a
//! pending gesture or the user's Play state in a layout.
use super::*;
pub(super) mod library;
pub(super) mod rail;
mod storage;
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
    // Keep the original v1 envelope readable by old desktops. This marker
    // prevents reapplying the Playtest migration to a custom current preset.
    #[serde(default, rename = "presetRevision")]
    preset_revision: u8,
    #[serde(skip)]
    source: storage::Source,
    pub active: Mode,
    ratios: [Ratios; 3],
    #[serde(default)]
    pub(super) tools: [tool_dock::Placement; 3],
    #[serde(default)]
    swapped: [bool; 3],
    #[serde(default)]
    stacked: [bool; 3],
    // The full-width lower row belongs only to the Studio preset. Omitted on
    // legacy layouts and reset without changing other presets.
    #[serde(default, rename = "wideAssets", skip_serializing_if = "is_centered")]
    wide_assets: bool,
    #[serde(default, rename = "toolAssets", skip_serializing_if = "is_centered")]
    tool_assets: bool,
    #[serde(default, rename = "projectUnderTool", skip_serializing_if = "is_centered")]
    project_under_tool: bool,
    #[serde(default)]
    pub(super) windows: [[Option<floating::Placement>; 3]; 3],
    // Keep the original three-pane payload readable on older desktops.
    #[serde(default, skip_serializing_if = "no_previews")]
    pub(super) previews: [PreviewPlaces; 3],
}

pub(super) type PreviewPlaces = [Option<floating::Placement>; 2];
fn is_centered(wide: &bool) -> bool {
    !*wide
}
fn no_previews(places: &[PreviewPlaces; 3]) -> bool {
    places.iter().all(empty_previews)
}
fn empty_previews(places: &PreviewPlaces) -> bool {
    places.iter().all(Option::is_none)
}
impl Layouts {
    pub(super) fn placement(&self, mode: Mode, group: Group) -> Option<floating::Placement> {
        let i = mode as usize;
        match group.preview_index() {
            Some(n) => self.previews[i][n],
            None => self.windows[i][group as usize],
        }
    }
    pub(super) fn place(&mut self, mode: Mode, group: Group, value: Option<floating::Placement>) {
        let i = mode as usize;
        match group.preview_index() {
            Some(n) => self.previews[i][n] = value,
            None => self.windows[i][group as usize] = value,
        }
    }
}
impl Default for Layouts {
    fn default() -> Self {
        Self {
            version: 1,
            preset_revision: 2,
            source: storage::Source::New,
            windows: Default::default(),
            previews: Default::default(),
            tools: Default::default(),
            swapped: [false; 3],
            stacked: [false; 3],
            wide_assets: false,
            tool_assets: false,
            project_under_tool: false,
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
    fn load(path: &std::path::Path) -> Self {
        let (mut value, source) =
            storage::read::<Self>(path).unwrap_or((Self::default(), storage::Source::Blocked));
        value.source = source;
        value
    }
    pub fn read() -> Self {
        Self::path().map(|p| Self::load(&p)).unwrap_or(Self {
            source: storage::Source::Blocked,
            ..Default::default()
        })
    }

    fn write(&mut self, path: &std::path::Path, repair: bool) -> Result<Self> {
        let (previous, source) = storage::commit(path, self.source, self, repair)?;
        self.source = source;
        Ok(previous)
    }
    // Widths belong to panels, not to screen edges. Tool and split Playtest
    // views have separate rail arrangements and keep their original splitters.
    pub(super) fn reversed(&self, tab: Tab) -> bool {
        tab == Tab::Home && self.active != Mode::Playtest && self.swapped[self.active as usize]
    }
    pub(super) fn rail_x(&self, tab: Tab, x: f32, width: f32) -> f32 {
        if self.reversed(tab) {
            width - x
        } else {
            x
        }
    }
    pub fn current(&self) -> Ratios {
        self.ratios[self.active as usize]
    }
}

impl storage::Preference for Layouts {
    const LIMIT: usize = 16_384;
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.preset_revision == 2,
            "Unsupported layout version"
        );
        ensure!(
            self.ratios.iter().all(Ratios::valid) && self.tools.iter().all(|p| p.valid()),
            "Invalid layout proportions"
        );
        Ok(())
    }
    fn migrate(&mut self) {
        if self.preset_revision >= 2 {
            return;
        }
        for p in &mut self.tools {
            p.recover_legacy_splitters();
        }
        let slot = Mode::Playtest as usize;
        if self.ratios[slot]
            == (Ratios {
                left: 0.15,
                right: 0.21,
                bottom: 0.19,
            })
            && self.windows[slot].iter().all(Option::is_none)
            && empty_previews(&self.previews[slot])
            && self.tools[slot] == tool_dock::Placement::default()
        {
            self.ratios[slot] = Self::default().ratios[slot];
        }
        self.preset_revision = 2;
    }
}

impl Editor {
    pub(super) fn save_layout(&mut self) {
        self.persist_layout(true);
    }
    pub(super) fn persist_layout(&mut self, remember: bool) {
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
        match Layouts::path().and_then(|p| self.layouts.write(&p, false).ok()) {
            Some(previous) => {
                if remember {
                    self.library.remember(previous, self.layouts);
                }
                self.library.unsaved = false;
            }
            None => {
                self.library.unsaved = true;
                if !self.save_unconfirmed {
                    self.message =
                        "Layout changed for this session only · Open Manage layouts to recover"
                            .into();
                }
            }
        }
    }
    pub(super) fn switch_layout(&mut self, mode: Mode, reset: bool) {
        if reset {
            self.layouts.windows[mode as usize] = Default::default();
            self.layouts.previews[mode as usize] = Default::default();
            self.layouts.tools[mode as usize] = Default::default();
            self.layouts.swapped[mode as usize] = false;
            self.layouts.stacked[mode as usize] = false;
            if mode == Mode::Studio {
                self.layouts.wide_assets = false;
                self.layouts.tool_assets = false;
                self.layouts.project_under_tool = false;
            }
            self.layouts.ratios[mode as usize] = Layouts::default().ratios[mode as usize];
        }
        self.install_layout(mode);
        self.save_layout();
    }
    fn install_layout(&mut self, mode: Mode) {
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
    }
}

#[cfg(test)]
mod tests;
