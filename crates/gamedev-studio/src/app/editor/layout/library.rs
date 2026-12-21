//! Named snapshots live beside the v1 presets. Older installations can still
//! read the presets and cannot overwrite the user's named copies.
use super::*;
#[cfg(test)]
mod durability;
#[cfg(test)]
mod migration;
mod moves;
#[cfg(debug_assertions)]
mod replay;
mod thumbnail;
use super::storage::Source;
use crate::app::editor::dock_id::{self, DockId};
use tool_dock::tabs::TabGroup;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, WARN},
    InputEvent, TextInput,
};
use std::path::Path;

const MAX_SAVES: usize = 24;
const GROUPS: usize = TabGroup::ALL.len();
const LEGACY_GROUPS: usize = TabGroup::BASE.len() + DockId::LEGACY_COUNT;

#[derive(Clone, PartialEq, Eq, Debug)]
struct SavedFrontTabs([Option<String>; GROUPS]);

impl Default for SavedFrontTabs {
    fn default() -> Self {
        Self(std::array::from_fn(|_| None))
    }
}

impl SavedFrontTabs {
    fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }
}

impl Serialize for SavedFrontTabs {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let len = self.0.iter().rposition(Option::is_some).map_or(LEGACY_GROUPS, |i| {
            (i + 1).max(LEGACY_GROUPS)
        });
        self.0[..len].serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SavedFrontTabs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        dock_id::read_slots(deserializer, LEGACY_GROUPS).map(Self)
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct Snapshot {
    name: String,
    mode: Mode,
    ratios: Ratios,
    tool: tool_dock::Placement,
    #[serde(default, rename = "activeTool", skip_serializing_if = "Option::is_none")]
    active_tool: Option<String>,
    #[serde(default, rename = "frontTabs", skip_serializing_if = "SavedFrontTabs::is_empty")]
    front_tabs: SavedFrontTabs,
    #[serde(default, rename = "consoleFront", skip_serializing_if = "is_centered")]
    console_front: bool,
    #[serde(default)]
    swapped: bool,
    #[serde(default)]
    stacked: bool,
    #[serde(default, rename = "wideAssets", skip_serializing_if = "is_centered")]
    wide_assets: bool,
    #[serde(default, rename = "toolAssets", skip_serializing_if = "is_centered")]
    tool_assets: bool,
    #[serde(default, rename = "projectUnderTool", skip_serializing_if = "is_centered")]
    project_under_tool: bool,
    windows: [Option<floating::Placement>; 3],
    #[serde(default, skip_serializing_if = "empty_previews")]
    previews: PreviewPlaces,
}
impl Snapshot {
    fn new(name: String, prefs: Layouts) -> Self {
        let i = prefs.active as usize;
        Self {
            name,
            mode: prefs.active,
            ratios: prefs.current(),
            tool: prefs.tools[i],
            active_tool: None,
            front_tabs: Default::default(),
            console_front: prefs.console_front[i],
            swapped: prefs.swapped[i],
            stacked: prefs.stacked[i],
            wide_assets: prefs.active == Mode::Studio && prefs.wide_assets,
            tool_assets: prefs.active == Mode::Studio && prefs.tool_assets,
            project_under_tool: prefs.active == Mode::Studio && prefs.project_under_tool,
            windows: prefs.windows[i],
            previews: prefs.previews[i],
        }
    }
    fn with_lower_panel(mut self, panel: Panel) -> Self {
        self.console_front = panel == Panel::Console;
        self
    }
    fn with_active_tool(mut self, tab: Tab) -> Self {
        if self.tool.has_tab(tab) {
            self.active_tool = Some(crate::app::nav::meta(tab).id.to_owned());
        }
        self
    }
    fn active_tool(&self) -> Option<Tab> {
        self.active_tool.as_deref().and_then(crate::app::nav::parse)
            .filter(|tab| self.tool.has_tab(*tab))
    }
    fn with_dock_pages(mut self, dock: &tool_dock::Dock) -> Self {
        self.front_tabs = SavedFrontTabs(dock.remembered_pages(self.mode, self.tool)
            .map(|tab| tab.map(|tab| crate::app::nav::meta(tab).id.to_owned())));
        self
    }
    fn restore_dock_pages(&self, dock: &mut tool_dock::Dock) {
        let pages = std::array::from_fn(|index| {
            self.front_tabs.0[index].as_deref().and_then(crate::app::nav::parse)
        });
        dock.restore_pages(self.mode, self.tool, pages);
    }
    fn apply(&self, prefs: &mut Layouts) {
        let i = self.mode as usize;
        prefs.ratios[i] = self.ratios;
        prefs.tools[i] = self.tool;
        prefs.swapped[i] = self.swapped;
        prefs.stacked[i] = self.stacked;
        prefs.console_front[i] = self.console_front;
        if self.mode == Mode::Studio {
            prefs.wide_assets = self.wide_assets;
            prefs.tool_assets = self.tool_assets;
            prefs.project_under_tool = self.project_under_tool;
        }
        prefs.windows[i] = self.windows;
        prefs.previews[i] = self.previews;
        prefs.active = self.mode;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shelf {
    #[serde(skip)]
    source: Source,
    version: u8,
    rows: Vec<Snapshot>,
}
impl Default for Shelf {
    fn default() -> Self {
        Self {
            source: Source::New,
            version: 1,
            rows: vec![],
        }
    }
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= 40
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '/' | '\\' | ':' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !matches!(
            name.to_lowercase().as_str(),
            "studio" | "playtest" | "review" | "." | ".."
        )
}
impl Shelf {
    fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "Unsupported saved layout version");
        ensure!(self.rows.len() <= MAX_SAVES, "Saved layout limit reached");
        let mut names = std::collections::HashSet::new();
        for r in &self.rows {
            ensure!(
                valid_name(&r.name),
                "Use a new name of 1–40 characters without path separators"
            );
            ensure!(
                names.insert(r.name.to_lowercase()),
                "A layout with that name already exists"
            );
            ensure!(
                r.ratios.valid() && r.tool.valid() && (!(r.wide_assets || r.tool_assets || r.project_under_tool) || r.mode == Mode::Studio),
                "Layout proportions out of range"
            );
        }
        Ok(())
    }
    fn load(path: &Path) -> Result<Self> {
        let (mut value, source) = storage::read::<Self>(path)?;
        value.source = source;
        Ok(value)
    }
    fn commit(&self, path: &Path, next: &Self) -> Result<()> {
        storage::commit(path, self.source, next, false)?;
        Ok(())
    }
}
impl storage::Preference for Shelf {
    const LIMIT: usize = 524_288;
    fn validate(&self) -> Result<()> {
        Shelf::validate(self)
    }
}

#[derive(Default)]
pub(in crate::app::editor) struct Library {
    form: Option<Form>,
    previous: Option<Snapshot>,
    pub(super) unsaved: bool,
    pub(super) rail: rail::Rail,
}
struct Form {
    input: Entity<TextInput>,
    moves: Option<moves::Menu>,
    shelf: Option<Shelf>,
    selected: usize,
    rename: Option<usize>,
    remove: Option<usize>,
    scroll: gpui::ScrollHandle,
    error: Option<String>,
    focus: bool,
}
impl Library {
    pub(super) fn remember(&mut self, old: Layouts, new: Layouts, dock: &tool_dock::Dock) {
        let prior = Snapshot::new(String::new(), old);
        if prior != Snapshot::new(String::new(), new) {
            self.previous = Some(prior.with_dock_pages(dock));
        }
    }
    pub(in crate::app::editor) fn open(&self) -> bool {
        self.form.is_some()
    }
    fn path(editor: &Editor) -> Option<PathBuf> {
        editor.layout_path().map(|p| p.with_file_name("editor-named-layouts.json"))
    }

    fn read(editor: &Editor) -> Option<Shelf> {
        let local = Self::path(editor)?;
        let mut shelf = Shelf::load(&local).ok()?;
        if editor.layout_root.is_some() && shelf.source == Source::New {
            if let Some(template) = Layouts::path().map(|p| p.with_file_name("editor-named-layouts.json"))
                .and_then(|p| Shelf::load(&p).ok())
            {
                shelf.rows = template.rows;
            }
        }
        Some(shelf)
    }
}
#[derive(Clone, Copy)]
enum Action {
    Save,
    Rename(usize),
    ReviewRemoval(usize),
    ConfirmRemoval(usize),
    Apply(usize),
    Preset(Mode),
    Revert,
    RepairShelf,
    RepairPresets,
    Reload,
    Reset,
    Cancel,
}
impl StudioApp {
    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn tab_lab_name(
        &self,
        name: &str,
        restore: bool,
        w: &Window,
        cx: &gpui::App,
    ) -> Option<Entity<TextInput>> {
        let f = self.editor.library.form.as_ref()?;
        let rows = &f.shelf.as_ref()?.rows;
        let field = f.input.read(cx);
        (f.moves.is_none() && f.error.is_none() && f.rename.is_none() && f.remove.is_none()
            && !field.composition_pending() && field.focus_handle().is_focused(w)
            && if restore {
                rows.len() == 1 && f.selected == 0 && rows[0].name == name
                    && rows[0].tool.tabs.iter().eq([Tab::Lighting, Tab::Materials])
            } else {
                rows.is_empty()
            })
            .then(|| f.input.clone())
    }

    pub(in crate::app) fn layout_picker_open(&self) -> bool {
        self.editor.library.open()
    }
    pub(in crate::app::editor) fn open_layouts(&mut self, cx: &mut Context<Self>) {
        if !self.editor_visible()
            || self.editor.capture
            || self.editor.resizing.is_some()
            || self.editor.drag.is_some()
            || self.layout_picker_open()
        {
            return;
        }
        let input = cx.new(|cx| TextInput::new(cx, "Name this layout…", false));
        cx.subscribe(&input, |app, field, ev: &InputEvent, cx| {
            let Some(form) = app
                .editor
                .library
                .form
                .as_mut()
                .filter(|f| f.input == field && f.moves.is_none())
            else {
                return;
            };
            // Confirmation is pointer-explicit. A repeated Enter from the name
            // field must never commit a removal or load another snapshot.
            if form.remove.is_some() && !matches!(ev, InputEvent::Cancel) {
                return;
            }
            let action = match ev {
                InputEvent::Cancel => Action::Cancel,
                InputEvent::Nav(delta) => {
                    let n = form.shelf.as_ref().map_or(0, |s| s.rows.len());
                    if form.rename.is_some() {
                        return;
                    }
                    if n > 0 {
                        form.selected =
                            (form.selected as i32 + delta).rem_euclid(n as i32) as usize;
                        form.scroll.scroll_to_item(form.selected);
                    }
                    cx.notify();
                    return;
                }
                InputEvent::Submit(_)
                    if field.read(cx).text.trim().is_empty() && form.rename.is_none() =>
                {
                    Action::Apply(form.selected)
                }
                InputEvent::Submit(_) => Action::Save,
                _ => return,
            };
            app.layout_action(action, cx);
        })
        .detach();
        let shelf = Library::read(&self.editor);
        let error = shelf
            .is_none()
            .then(|| "Cannot read saved layouts. Your file is untouched.".into());
        self.editor.library.form = Some(Form {
            input,
            moves: None,
            shelf,
            selected: 0,
            rename: None,
            remove: None,
            scroll: gpui::ScrollHandle::new(),
            error,
            focus: true,
        });
        cx.notify();
    }

    fn layout_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        let presets_path = e.layout_path();
        let shelf_path = Library::path(e);
        let Some(form) = e.library.form.as_mut() else {
            return;
        };
        cx.notify();
        if form.remove.is_some() && !matches!(action, Action::Cancel | Action::ConfirmRemoval(_)) {
            return;
        }
        match action {
            Action::Cancel => (),
            Action::RepairShelf => {
                let Some(shelf) = &form.shelf else { return };
                if !shelf_path.as_ref()
                    .is_some_and(|p| storage::commit(&p, shelf.source, shelf, true).is_ok())
                {
                    form.error =
                        Some("Recovery stopped. Reopen Layouts to review the files.".into());
                    return;
                }
                e.message = "Saved layouts repaired. Original file retained.".into();
            }
            Action::Reload | Action::RepairPresets => {
                let Some(path) = presets_path else { return };
                let mut fresh = if e.layout_root.is_some() {
                    Layouts::path().map_or_else(|| Layouts::load(&path), |template| inherited_layout(&path, &template))
                } else {
                    Layouts::load(&path)
                };
                if fresh.source == Source::Blocked {
                    form.error = Some("The layout file cannot be read safely.".into());
                    return;
                }
                if matches!(action, Action::RepairPresets)
                    && (fresh.source != e.layouts.source || fresh.write(&path, true).is_err())
                {
                    form.error = Some("Repair stopped. Reload to check the saved layout.".into());
                    return;
                }
                let old = e.layouts;
                // Reload and repair must not implicitly resave any stale edits
                // or write defaults into a newer or damaged file.
                e.windows.retire_pending_bounds();
                e.reconcile(false, cx);
                e.layouts = fresh;
                e.install_layout(fresh.active);
                e.library.remember(old, fresh, &e.dock);
                fresh.restore_dock_pages(&mut e.dock);
                e.library.unsaved = false;
                if old.active != fresh.active {
                    e.panel = if fresh.active == Mode::Playtest {
                        Panel::Game
                    } else {
                        Panel::Scene
                    };
                    self.go_tab(if fresh.active == Mode::Review {
                        Tab::Review
                    } else {
                        Tab::Home
                    });
                }
            }
            Action::ReviewRemoval(i) => {
                if form.rename.is_none()
                    && form.shelf.as_ref().is_some_and(|s| s.rows.get(i).is_some())
                {
                    form.remove = Some(i);
                    form.error = None;
                }
                return;
            }
            Action::ConfirmRemoval(i) => {
                let Some(shelf) = form.shelf.as_ref() else {
                    return;
                };
                if form.remove != Some(i) || shelf.rows.get(i).is_none() {
                    return;
                }
                let mut next = shelf.clone();
                next.rows.remove(i);
                if !shelf_path.as_ref().is_some_and(|p| shelf.commit(&p, &next).is_ok()) {
                    form.error = Some("Cannot remove. Reopen Layouts to check for changes.".into());
                    return;
                }
                e.message = "Saved copy removed. Current layout retained.".into();
            }
            Action::Save => {
                let Some(shelf) = &form.shelf else { return };
                if shelf.source.repairable() {
                    form.error =
                        Some("Repair the saved layouts file before editing copies.".into());
                    return;
                }
                let mut next = shelf.clone();
                let name = form.input.read(cx).text.trim().to_owned();
                if let Some(i) = form.rename {
                    let Some(row) = next.rows.get_mut(i) else {
                        return;
                    };
                    row.name = name;
                } else {
                    next.rows.push(Snapshot::new(name, e.layouts)
                        .with_lower_panel(e.lower)
                        .with_active_tool(self.tab)
                        .with_dock_pages(&e.dock));
                }
                if let Err(err) = next.validate() {
                    form.error = Some(err.to_string());
                    return;
                }
                if !shelf_path.as_ref().is_some_and(|path| shelf.commit(&path, &next).is_ok()) {
                    form.error = Some("Cannot save. Reopen Layouts to check for changes.".into());
                    return;
                }
                e.message = if form.rename.is_some() {
                    "Layout renamed"
                } else {
                    "Layout saved"
                }
                .into();
            }
            Action::Rename(i) => {
                let Some(row) = form.shelf.as_ref().and_then(|s| s.rows.get(i)) else {
                    return;
                };
                form.input.update(cx, |f, cx| {
                    f.text = row.name.clone();
                    cx.notify();
                });
                form.rename = Some(i);
                form.focus = true;
                form.selected = i;
                form.error = None;
                return;
            }
            Action::Apply(_) | Action::Revert | Action::Preset(_) | Action::Reset => {
                let old = Snapshot::new(String::new(), e.layouts)
                    .with_lower_panel(e.lower)
                    .with_active_tool(self.tab)
                    .with_dock_pages(&e.dock);
                let target = match action {
                    Action::Apply(i) => form.shelf.as_ref().and_then(|s| s.rows.get(i)).cloned(),
                    Action::Revert => e.library.previous.clone(),
                    Action::Preset(mode) => {
                        let mut presets = e.layouts;
                        presets.remember_lower_panel(e.mode, e.lower);
                        presets.active = mode;
                        Some(Snapshot::new(String::new(), presets))
                    }
                    Action::Reset => Some(Snapshot::new(
                        String::new(),
                        Layouts {
                            active: e.mode,
                            ..Default::default()
                        },
                    )),
                    _ => None,
                };
                let Some(target) = target else {
                    form.error = Some("Enter a name to save this layout".into());
                    return;
                };
                let changed = old.mode != target.mode;
                // Recreate any already-open floating panes at the restored bounds,
                // even when restoring a different snapshot of the same mode.
                e.reconcile(false, cx);
                e.layouts.remember_lower_panel(old.mode, e.lower);
                target.apply(&mut e.layouts);
                if !matches!(action, Action::Preset(_)) {
                    target.restore_dock_pages(&mut e.dock);
                }
                e.install_layout(target.mode);
                e.save_layout();
                e.library.previous = if matches!(action, Action::Revert) {
                    None
                } else {
                    Some(old)
                };
                if changed || matches!(action, Action::Preset(_)) {
                    e.panel = if e.mode == Mode::Playtest {
                        Panel::Game
                    } else {
                        Panel::Scene
                    };
                }
                if let Some(tool) = target.active_tool() {
                    // Restore the panel only. Visiting Setup through its
                    // command also starts tool and account refreshes.
                    self.tab = tool;
                    e.dock.visit(tool);
                } else if changed || matches!(action, Action::Preset(_)) {
                    self.go_tab(if target.mode == Mode::Review {
                        Tab::Review
                    } else {
                        Tab::Home
                    });
                }
            }
        }
        self.editor.library.form = None;
        self.palette_pending_blur = true;
    }
}

impl StudioApp {
    fn layout_target(
        &self,
        _name: &'static str,
        button: gpui::Stateful<gpui::Div>,
    ) -> gpui::Stateful<gpui::Div> {
        #[cfg(debug_assertions)]
        if self.editor.lab.is_some()
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("layout-library")
        {
            let hit = self.editor.lab_targets.clone();
            return button.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        hit.borrow_mut().insert(_name, bounds);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        }
        button
    }
    pub(in crate::app::editor) fn layout_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        use shell::{label, row};
        if self.editor.library.form.as_ref()?.moves.is_some() {
            return self.move_panel_overlay(w, cx);
        }
        let form = self.editor.library.form.as_mut()?;
        if std::mem::take(&mut form.focus) {
            w.focus(&form.input.read(cx).focus_handle(), cx);
        }
        let selected = form.selected;
        let rename = form.rename;
        let remove = form.remove;
        let scroll = form.scroll.clone();
        let input = form.input.clone();
        let error = form.error.clone();
        let shelf_source = form
            .shelf
            .as_ref()
            .map(|f| f.source)
            .unwrap_or(Source::Blocked);
        let entries = form
            .shelf
            .as_ref()
            .map(|s| s.rows.clone())
            .unwrap_or_default();
        let action_button = |id: &'static str,
                             title: &'static str,
                             tint: u32,
                             act: Action,
                             cx: &mut Context<Self>| {
            self.layout_target(id, button(id, title, tint))
                .on_click(cx.listener(move |s, _, _, cx| s.layout_action(act, cx)))
        };
        let mut items = div()
            .id("named-layout-list")
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .gap_1()
            .min_h_0()
            .overflow_y_scroll();
        if entries.is_empty() {
            items = items.child(label("Save your first layout below.").text_sm().py_2());
        }
        for (i, r) in entries.iter().enumerate() {
            items = items.child(
                row()
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .id(("apply-named-layout", i))
                            .flex()
                            .items_center()
                            .gap_2()
                            .py_2()
                            .px_2()
                            .cursor_pointer()
                            .rounded_md()
                            .when(i == selected, |d| d.bg(rgb(0x244778)))
                            .hover(|d| d.bg(rgb(0x354868)))
                            .tooltip(crate::app::perf::tip(r.description()))
                            .child(r.diagram())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(r.name.clone()))
                                    .child(label(r.summary()).truncate().text_xs())
                                    .when_some(r.active_tool(), |d, tool| {
                                        d.child(label(format!("Opens {}", crate::app::nav::meta(tool).label)).truncate().text_xs())
                                    }),
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.layout_action(Action::Apply(i), cx)
                            })),
                    )
                    .child(
                        self.layout_target(
                            if i == 0 {
                                "rename-first"
                            } else {
                                "rename-other"
                            },
                            button(("rename-layout", i), "Rename", MUTED),
                        )
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.layout_action(Action::Rename(i), cx)),
                        ),
                    ),
            );
        }
        let mut presets = row();
        for (id, mode) in [
            ("layout-studio", Mode::Studio),
            ("layout-playtest", Mode::Playtest),
            ("layout-review", Mode::Review),
        ] {
            let active = self.editor.mode == mode;
            presets = presets.child(
                self.layout_target(
                    id,
                    button(id, format!("{mode:?}"), if active { ACCENT } else { MUTED }),
                )
                .on_click(
                    cx.listener(move |s, _, _, cx| s.layout_action(Action::Preset(mode), cx)),
                ),
            );
        }
        let panel =
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .w(px(466.))
                .max_w_full()
                .max_h(px((f32::from(w.viewport_size().height) - 58.).max(130.)))
                .bg(rgb(0x20242c))
                .border_1()
                .border_color(rgb(0x465269))
                .rounded_lg()
                .shadow_lg()
                .text_sm()
                .child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Layouts"),
                        )
                        .child(action_button(
                            "close-layouts",
                            "Close",
                            MUTED,
                            Action::Cancel,
                            cx,
                        )),
                )
                .child(presets.when(remove.is_none() && rename.is_none(), |d| {
                    d.child(div().flex_1()).child(
                        self.layout_target(
                            "move-panel",
                            button(
                                "move-panel",
                                format!("Move panel · {}", profile::current("tab")),
                                ACCENT,
                            ),
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.open_panel_moves(w, cx))),
                    )
                }))
                .when(remove.is_none() && rename.is_none(), |d| {
                    let source = self.editor.layouts.source;
                    let mut d = d;
                    for (id, title, source, repair) in [
                        (
                            "repair-presets",
                            "Current layout",
                            source,
                            Action::RepairPresets,
                        ),
                        (
                            "repair-shelf",
                            "Saved copies",
                            shelf_source,
                            Action::RepairShelf,
                        ),
                    ] {
                        if let Some(note) = source.note() {
                            d = d.child(
                                row()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(rgb(WARN))
                                            .child(format!("{title} · {note}")),
                                    )
                                    .when(source.repairable(), |d| {
                                        d.child(action_button(
                                            id,
                                            if matches!(source, Source::Damaged(_)) {
                                                "Reset file"
                                            } else {
                                                "Repair"
                                            },
                                            WARN,
                                            repair,
                                            cx,
                                        ))
                                    }),
                            );
                        }
                    }
                    d.when(self.editor.library.unsaved, |d| {
                        d.child(
                            row()
                                .child(
                                    label("Session only · Reload discards unsaved layout changes")
                                        .text_xs()
                                        .flex_1(),
                                )
                                .child(action_button(
                                    "reload-layouts",
                                    "Reload",
                                    ACCENT,
                                    Action::Reload,
                                    cx,
                                )),
                        )
                    })
                })
                .child(
                    row()
                        .child(label("SAVED ON THIS DEVICE").text_xs().flex_1())
                        .child(label(format!("{} / {MAX_SAVES}", entries.len())).text_xs()),
                )
                .child(items)
                .when_some(
                    remove.and_then(|i| entries.get(i).map(|row| (i, row))),
                    |d, (i, row)| {
                        d.child(div().text_sm().text_color(rgb(WARN)).child(format!(
                            "Remove “{}” from this device? Your current layout will stay open.",
                            row.name
                        )))
                        .child(
                            shell::row()
                                .child(action_button(
                                    "cancel-removal",
                                    "Keep layout",
                                    MUTED,
                                    Action::Cancel,
                                    cx,
                                ))
                                .child(action_button(
                                    "confirm-removal",
                                    "Remove saved copy",
                                    WARN,
                                    Action::ConfirmRemoval(i),
                                    cx,
                                )),
                        )
                    },
                )
                .when(remove.is_none(), |d| {
                    d.child(row().child(div().flex_1().min_w_0().child(input)).child(
                        action_button(
                            "save-layout",
                            if rename.is_some() {
                                "Rename"
                            } else {
                                "Save as"
                            },
                            ACCENT,
                            Action::Save,
                            cx,
                        ),
                    ))
                })
                .when_some(error, |d, text| {
                    d.child(div().text_xs().text_color(rgb(WARN)).child(text))
                })
                .when(remove.is_none(), |d| {
                    d.child(
                    label(
                        "↑ ↓ select · Enter opens a saved layout or saves a new name · Esc closes",
                    )
                    .text_xs(),
                )
                .child(
                    row()
                        .child(action_button(
                            "reset-layout",
                            "Reset current",
                            MUTED,
                            Action::Reset,
                            cx,
                        ))
                        .when(self.editor.library.previous.is_some(), |d| {
                            d.child(action_button(
                                "undo-layout",
                                "Undo layout change",
                                ACCENT,
                                Action::Revert,
                                cx,
                            ))
                        })
                        .when(!entries.is_empty() && rename.is_none(), |d| {
                            d.child(div().flex_1()).child(action_button(
                                "remove-layout",
                                "Remove…",
                                WARN,
                                Action::ReviewRemoval(selected),
                                cx,
                            ))
                        }),
                )
                });
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(40.))
                .pr_2()
                .flex()
                .justify_end()
                .items_start()
                .on_key_down(cx.listener(Self::layout_input_key))
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn complete_tool_inventory_survives_a_full_named_shelf() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("named.json");
        let mut prefs = Layouts::default();
        for tab in crate::app::nav::ALL.iter().copied().filter(|&tab| tab != Tab::Home) {
            assert!(prefs.tools[0].tabs.set(tab, true));
        }
        let original = Shelf::load(&path).unwrap();
        let mut full = original.clone();
        for index in 0..MAX_SAVES {
            let name = format!("{}-{index:02}", "🎮".repeat(37));
            full.rows.push(Snapshot::new(name, prefs).with_active_tool(Tab::Lighting));
        }
        original.commit(&path, &full).unwrap();
        assert_eq!(Shelf::load(&path).unwrap().rows, full.rows);
    }

    #[test]
    fn named_layouts_preserve_other_modes_and_never_rewrite_a_stale_shelf() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("layouts.json");
        let empty = Shelf::load(&p).unwrap();
        let mut prefs = Layouts::default();
        prefs.tools[0].below = true;
        prefs.ratios[0].left = 0.24;
        let mut one = empty.clone();
        one.rows.push(Snapshot::new("Lighting".into(), prefs));
        empty.commit(&p, &one).unwrap();
        let read = Shelf::load(&p).unwrap();
        assert_eq!(read.rows, one.rows);
        let one = read.clone();
        let mut other = Layouts::default();
        other.ratios[2].right = 0.22;
        read.rows[0].apply(&mut other);
        assert_eq!(other.tools[0], prefs.tools[0]);
        assert_eq!(other.ratios[0], prefs.ratios[0]);
        assert_eq!(other.ratios[2].right, 0.22);
        let mut renamed = one.clone();
        renamed.rows[0].name = "Lighting study".into();
        one.commit(&p, &renamed).unwrap();
        assert!(one.commit(&p, &empty).is_err());
        let saved = Shelf::load(&p).unwrap();
        assert_eq!(saved.rows, renamed.rows);
        let renamed = saved;
        let mut duplicate = renamed.clone();
        duplicate
            .rows
            .push(Snapshot::new("LIGHTING STUDY".into(), prefs));
        assert!(renamed.commit(&p, &duplicate).is_err());
        assert_eq!(Shelf::load(&p).unwrap(), renamed);
    }
    #[test]
    fn named_layout_never_rotates_an_externally_changed_backup() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("named.json");
        let side = path.with_extension("json.bak");
        let empty = Shelf::load(&path).unwrap();
        let mut next = empty.clone();
        next.rows.push(Snapshot::new("Lighting study".into(), Layouts::default()));
        empty.commit(&path, &next).unwrap();
        let opened = Shelf::load(&path).unwrap();
        let primary = fs::read(&path).unwrap();
        let external = [fs::read(&side).unwrap(), vec![b'\n']].concat();
        fs::write(&side, &external).unwrap();
        next.rows[0].name = "Movement".into();
        assert!(opened.commit(&path, &next).is_err());
        assert_eq!(fs::read(&path).unwrap(), primary);
        assert_eq!(fs::read(&side).unwrap(), external);
        Shelf::load(&path).unwrap().commit(&path, &next).unwrap();
        assert_eq!(Shelf::load(&path).unwrap().rows, next.rows);
    }
    #[test]
    fn named_recovery_retains_exact_original_and_refuses_an_unreviewed_change() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("named.json");
        let empty = Shelf::load(&p).unwrap();
        let mut first = empty.clone();
        first
            .rows
            .push(Snapshot::new("Lighting".into(), Layouts::default()));
        empty.commit(&p, &first).unwrap();
        fs::write(&p, b"truncated").unwrap();
        let restored = Shelf::load(&p).unwrap();
        assert_eq!(restored.rows, first.rows);
        assert!(restored.source.repairable());
        assert!(restored.commit(&p, &empty).is_err());
        fs::write(&p, b"different").unwrap();
        assert!(storage::commit(&p, restored.source, &restored, true).is_err());
        let newer = Shelf::load(&p).unwrap();
        storage::commit(&p, newer.source, &newer, true).unwrap();
        assert_eq!(Shelf::load(&p).unwrap().rows, first.rows);
        assert_eq!(
            fs::read(p.with_extension("json.damaged")).unwrap(),
            b"different"
        );
    }

    #[test]
    fn outside_picker_layout_undo_skips_noop_saves() {
        let mut library = Library::default();
        let old = Layouts::default();
        let mut next = old;
        next.tools[0].below = true;
        library.remember(old, next, &tool_dock::Dock::default());
        library.remember(next, next, &tool_dock::Dock::default());
        let target = library.previous.take().unwrap();
        target.apply(&mut next);
        assert_eq!(next, old);
        assert!(library.previous.is_none());
    }

    #[test]
    fn reject_incompatible_or_corrupt_layouts_without_clobbering_them() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("layouts.json");
        for bad in [
            "",
            "Review",
            "studio",
            "a/b",
            "a\\b",
            "A\nB",
            "..",
            "a:b",
            "\u{202e}name",
        ] {
            assert!(!valid_name(bad));
        }
        assert!(valid_name("3D · 照明"));
        for data in [r#"{"version":2,"rows":[]}"#, "{"] {
            fs::write(&p, data).unwrap();
            if data == "{" {
                let broken = Shelf::load(&p).unwrap();
                assert!(matches!(broken.source, Source::Damaged(_)));
                assert!(broken.commit(&p, &Shelf::default()).is_err());
            } else {
                assert!(Shelf::load(&p).is_err());
            }
            assert!(Shelf::default().commit(&p, &Shelf::default()).is_err());
            assert_eq!(fs::read_to_string(&p).unwrap(), data);
        }
    }
}
