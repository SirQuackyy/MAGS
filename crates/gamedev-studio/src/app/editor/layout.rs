//! Local display preferences. Never store a project path, a selection, a
//! pending gesture or the user's Play state in a layout.
use super::*;
pub(super) mod library;
pub(super) mod rail;
mod storage;
mod pages;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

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
    #[serde(default, rename = "frontTabs", skip_serializing_if = "pages::empty")]
    front_tabs: [pages::FrontTabs; 3],
    #[serde(default, rename = "consoleFront", skip_serializing_if = "no_console_front")]
    console_front: [bool; 3],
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
fn no_console_front(front: &[bool; 3]) -> bool {
    front.iter().all(|console| !console)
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
        if let Some(n) = group.tool_index() {
            return self.tools[i].floating_tools[n];
        }
        match group.preview_index() {
            Some(n) => self.previews[i][n],
            None => self.windows[i][group.index()],
        }
    }
    pub(super) fn place(&mut self, mode: Mode, group: Group, value: Option<floating::Placement>) {
        let i = mode as usize;
        if let Some(n) = group.tool_index() {
            if value.is_none() || !self.tools[i].tab_list(tool_dock::tabs::TabGroup::EXTRA[n]).is_empty() {
                self.tools[i].floating_tools[n] = value;
                self.tools[i].forget_closed_floating_tab();
            }
            return;
        }
        match group.preview_index() {
            Some(n) => self.previews[i][n] = value,
            None => self.windows[i][group.index()] = value,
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
            front_tabs: Default::default(),
            console_front: Default::default(),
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

/// Desktop-local preferences address a project by its canonical local root.
/// The root itself is never written to the preference document or filename.
fn project_preferences_path(base: &Path, root: &Path) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(b"mags-project-layout-v1\0");
    hash.update(root.as_os_str().as_encoded_bytes());
    let key: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    base.join("project-layouts").join(key)
}

fn inherited_layout(project: &Path, template: &Path) -> Layouts {
    let local = Layouts::load(project);
    if local.source != storage::Source::New {
        return local;
    }
    // Read the previous global preference as a starting point. Its source
    // stamp belongs to a different file and must never authorize a write here.
    let mut inherited = Layouts::load(template);
    inherited.source = storage::Source::New;
    inherited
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
    pub(super) fn lower_panel(&self) -> Panel {
        if self.console_front[self.active as usize] {
            Panel::Console
        } else {
            Panel::Project
        }
    }
    fn remember_lower_panel(&mut self, mode: Mode, panel: Panel) {
        self.console_front[mode as usize] = panel == Panel::Console;
    }
    pub fn current(&self) -> Ratios {
        self.ratios[self.active as usize]
    }
}

impl storage::Preference for Layouts {
    const LIMIT: usize = 65_536;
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
    pub(super) fn layout_path(&self) -> Option<PathBuf> {
        let template = Layouts::path()?;
        Some(match &self.layout_root {
            None => template,
            Some(root) => project_preferences_path(template.parent()?, root).join("editor-layouts.json"),
        })
    }

    pub(super) fn restore_project_layout(&mut self) {
        self.layouts = match (self.layout_path(), Layouts::path()) {
            (Some(local), Some(template)) if local != template => inherited_layout(&local, &template),
            _ => Layouts::read(),
        };
        self.layouts.restore_dock_pages(&mut self.dock);
        self.install_layout(self.layouts.active);
    }

    pub(super) fn save_layout(&mut self) {
        self.persist_layout(true);
    }
    pub(super) fn persist_layout(&mut self, remember: bool) {
        self.persist_with_front(remember, None);
    }

    // A drop can move the active tool before the next paint. Keep the old
    // live pages intact until layout Undo has captured the outgoing groups.
    pub(super) fn save_tab_drop(&mut self, tab: Tab) {
        self.persist_with_front(true, Some(tab));
        self.dock.remember_page(self.mode, self.layouts.tools[self.mode as usize], tab);
    }

    fn persist_with_front(&mut self, remember: bool, front: Option<Tab>) {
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
        self.layouts.remember_lower_panel(self.mode, self.lower);
        self.layouts.capture_dock_pages(&self.dock, front);
        match self.layout_path().and_then(|p| self.layouts.write(&p, false).ok()) {
            Some(previous) => {
                if remember {
                    self.library.remember(previous, self.layouts, &self.dock);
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
        self.layouts.remember_lower_panel(self.mode, self.lower);
        if reset {
            self.layouts.console_front[mode as usize] = false;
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
        if reset {
            self.dock.restore_pages(mode, Default::default(), pages::FrontTabs::default().0);
        }
    }
    fn install_layout(&mut self, mode: Mode) {
        self.mode = mode;
        self.journal.browsing = false;
        self.layouts.active = mode;
        let lower = self.layouts.lower_panel();
        if self.lower != lower {
            if self.panel == self.lower {
                self.panel = lower;
            }
            self.lower = lower;
            self.dock.asset_visit = std::sync::Arc::new(());
            self.search.clear();
        }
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

#[cfg(test)]
#[test]
fn project_layouts_inherit_once_and_keep_other_projects_and_legacy_bytes_unchanged() {
    use std::fs;
    let d = tempfile::tempdir().unwrap();
    let config = d.path().join("preferences");
    let template = config.join("editor-layouts.json");
    let mut global = Layouts::default();
    global.tools[0].tabs.set(Tab::Materials, true);
    global.write(&template, false).unwrap();
    let template_bytes = fs::read(&template).unwrap();
    let name = "editor-layouts.json";
    let a = project_preferences_path(&config, &d.path().join("ProjectA")).join(name);
    let b = project_preferences_path(&config, &d.path().join("ProjectB")).join(name);
    assert_ne!(a, b);
    assert!(!a.to_string_lossy().contains("ProjectA"));
    let mut first = inherited_layout(&a, &template);
    assert!(first.tools[0].tabs.has(Tab::Materials));
    assert_eq!(first.source, storage::Source::New);
    assert!(!a.exists() && !b.exists());
    first.tools[0].context_tabs.set(Tab::Lighting, true);
    first.remember_lower_panel(Mode::Studio, Panel::Console);
    first.write(&a, false).unwrap();
    let second = inherited_layout(&b, &template);
    assert!(!second.tools[0].context_tabs.has(Tab::Lighting));
    assert!(second.lower_panel() == Panel::Project);
    let saved = inherited_layout(&a, &template);
    assert!(saved.lower_panel() == Panel::Console);
    assert_eq!(saved, first);
    assert_eq!(fs::read(&template).unwrap(), template_bytes);
    assert!(!b.exists());
}
