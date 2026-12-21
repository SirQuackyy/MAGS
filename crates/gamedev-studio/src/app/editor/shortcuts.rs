use super::*;
mod documents;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Palette,
    Keyboard,
    ProjectPicker,
    PinScene,
    PinAsset,
    PinDiagnostics,
    OpenUnity,
    RunBuild,
    BuildPreview,
    BuildProfiles,
    UseBuildTarget,
    Undo,
    Redo,
    Save,
    SaveAs,
    NewScene,
    OpenScene,
    Play,
    Pause,
    PreviewPlayback,
    OpenAsset,
    SelectAllAssets,
    MusicMute,
    MusicSolo,
    MusicLayer(bool),
    CameraFrame(bool),
    CameraCue(bool),
    InsertCameraKey,
    MoveCameraKey,
    Step,
    Tool(usize),
    Panel(Panel),
    Page(Tab),
    Locate(Tab, &'static str),
    Refresh,
    Frame,
    Follow,
    HandleCenter,
    HandleGlobal,
    VertexHold,
    VertexLatch,
    AlignSelection,
    Duplicate,
    ReviewDelete,
    Rename,
    Copy,
    Paste,
    CreateChild,
    FocusGame,
    Row(bool),
    Branch(bool),
    Find,
    FindBelow,
    VerifyLocalLfs,
    ReviewLfs,
    FetchLfs,
    CompareConflict,
    WorkspaceSection(bool),
    ToolRowPlacement,
    MoveToolTab(bool),
    SwitchToolTab(bool),
    Still,
    Console,
    Playtests,
    Tests,
    Retry,
    Layout,
    ManageLayouts,
    Preset(Mode),
    ResetLayout,
    Maximize,
    Float(Group),
    ToggleWindow,
    Cycle(bool),
    Traverse(bool),
    Legacy,
    Cancel,
}

impl Command {
    pub(in crate::app) fn camera_timeline(self) -> bool {
        matches!(self, Self::CameraFrame(_) | Self::CameraCue(_) | Self::InsertCameraKey | Self::MoveCameraKey)
    }

    pub(in crate::app) fn tool_tab_command(self) -> bool {
        matches!(self, Self::MoveToolTab(_) | Self::SwitchToolTab(_))
    }
}

use Command::{Page, Tool};
pub const REGISTRY: &[(Command, &str, &str)] = &[
    (Command::Palette, "Find tool or command", "ctrl-k"),
    (Command::Keyboard, "Keyboard shortcuts", ""),
    (Command::ProjectPicker, "Recent projects and current scene", ""),
    (Command::PinScene, "Add the current scene revision to the draft", ""),
    (Command::PinAsset, "Add the selected asset and import revision to the draft", ""),
    (Command::PinDiagnostics, "Add Console counts and fingerprint to the draft", ""),
    (Command::OpenUnity, "Open project in Unity", "ctrl-shift-u"),
    (Command::RunBuild, "Run last build", "f5"),
    (
        Command::BuildPreview,
        "Review Build and Run settings",
        "ctrl-b",
    ),
    (Command::Undo, "Unity Undo", "ctrl-z"),
    (Command::Redo, "Unity Redo", "ctrl-shift-z"),
    (Command::Save, "Save scene", "ctrl-s"),
    (Command::SaveAs, "Save scene as…", "ctrl-shift-s"),
    (Command::NewScene, "New scene…", "ctrl-n"),
    (Command::OpenScene, "Open scene…", "ctrl-o"),
    (Command::Play, "Play / Stop", "ctrl-p"),
    (Command::Playtests, "Playtest events", ""),
    (Command::Pause, "Pause / Resume", "ctrl-shift-p"),
    (Command::MusicMute, "Mute selected layer", "m"),
    (Command::MusicSolo, "Solo selected layer", "s"),
    (Command::MusicLayer(false), "Previous Music layer", "shift-up"),
    (Command::MusicLayer(true), "Next Music layer", "shift-down"),
    (Command::CameraFrame(false), "Preview previous camera frame", "shift-left"),
    (Command::CameraFrame(true), "Preview next camera frame", "shift-right"),
    (Command::CameraCue(false), "Previous cue in camera shot", "alt-left"),
    (Command::CameraCue(true), "Next cue in camera shot", "alt-right"),
    (Command::InsertCameraKey, "Insert camera key at playhead", "k"),
    (Command::MoveCameraKey, "Move selected camera key to playhead", "shift-k"),
    (Command::Step, "Step", "ctrl-alt-p"),
    (
        Command::PreviewPlayback,
        "Play / pause media preview",
        "space",
    ),
    (Command::Panel(Panel::Scene), "Scene", "ctrl-1"),
    (Command::Panel(Panel::Game), "Game", "ctrl-2"),
    (Command::Panel(Panel::Inspector), "Inspector", "ctrl-3"),
    (Command::Panel(Panel::Hierarchy), "Hierarchy", "ctrl-4"),
    (Command::Panel(Panel::Project), "Project", "ctrl-5"),
    (Command::OpenAsset, "Review selected Project asset", "enter"),
    (Page(Tab::Cutscenes), "Cutscenes", "ctrl-6"),
    (Page(Tab::Performance), "Performance", "ctrl-7"),
    (
        Page(Tab::Review),
        "Preview outputs and review submissions",
        "ctrl-shift-i",
    ),
    (Page(Tab::Workspace), "Workspace", "ctrl-0"),
    (Command::WorkspaceSection(false), "Previous Workspace section", "ctrl-alt-left"),
    (Command::WorkspaceSection(true), "Next Workspace section", "ctrl-alt-right"),
    (
        Command::VerifyLocalLfs,
        "Verify local LFS object",
        "ctrl-alt-l",
    ),
    (Command::ReviewLfs, "Review LFS download", "ctrl-shift-alt-l"),
    (Command::FetchLfs, "Download reviewed object", ""),
    (Command::CompareConflict, "Compare Git versions", "ctrl-alt-i"),
    (Command::Console, "Unity Console", "ctrl-shift-c"),
    (Command::BuildProfiles, "Build Profiles", "ctrl-shift-b"),
    (Command::UseBuildTarget, "Use previewed build target", ""),
    (Tool(0), "View", "q"),
    (Tool(1), "Move", "w"),
    (Tool(2), "Rotate", "e"),
    (Tool(3), "Scale", "r"),
    (Tool(4), "Rect", "t"),
    (Tool(5), "Transform", "y"),
    (Command::Refresh, "Refresh hierarchy", ""),
    (Command::Frame, "Frame selection", "f"),
    (Command::Follow, "Follow selection in Scene", "shift-f"),
    (Command::HandleCenter, "Toggle Center / Pivot", "z"),
    (Command::HandleGlobal, "Toggle Global / Local", "x"),
    (Command::AlignSelection, "Align selected object to Scene view", "ctrl-shift-f"),
    (Command::Copy, "Copy object reference", "ctrl-c"),
    (Command::Paste, "Paste beside original", "ctrl-v"),
    (Command::CreateChild, "Create empty child", "ctrl-shift-n"),
    (Command::Rename, "Rename selected object or asset", "f2"),
    (Command::Duplicate, "Duplicate GameObject", "ctrl-d"),
    (Command::ReviewDelete, "Review GameObject deletion…", if cfg!(target_os = "macos") { "ctrl-delete" } else { "delete" }),
    (Command::SelectAllAssets, "Select all filtered Project assets", "ctrl-a"),
    (Command::Find, "Find in focused panel", "ctrl-f"),
    (Command::FindBelow, "Find in Project or Console", ""),
    (
        Command::Branch(false),
        "Collapse, select parent, current version, previous frame or event",
        "left",
    ),
    (
        Command::Branch(true),
        "Expand, select child, proposed version, next frame or event",
        "right",
    ),
    (Command::Row(false), "Next hierarchy row", "down"),
    (Command::Row(true), "Previous hierarchy row", "up"),
    (Command::FocusGame, "Focus Unity Game", ""),
    (Command::Still, "Camera still", ""),
    (Command::Tests, "Run EditMode tests", ""),
    (Command::Retry, "Reconnect Unity", ""),
    (Command::Layout, "Cycle layout", ""),
    (Command::ManageLayouts, "Manage layouts", ""),
    (Command::Preset(Mode::Studio), "Studio layout", ""),
    (Command::Preset(Mode::Playtest), "Playtest layout", ""),
    (Command::Preset(Mode::Review), "Review layout", ""),
    (Command::ResetLayout, "Reset current layout", ""),
    (
        Command::Maximize,
        "Maximize or restore panel",
        "shift-space",
    ),
    (Command::Traverse(false), "Focus next control", "tab"),
    (Command::Traverse(true), "Focus previous control", "shift-tab"),
    (Command::Cycle(false), "Next panel", "ctrl-tab"),
    (Command::Cycle(true), "Previous panel", "ctrl-shift-tab"),
    (
        Command::ToggleWindow,
        "Detach or dock focused group",
        "ctrl-shift-d",
    ),
    (
        Command::Float(Group::Hierarchy),
        "Detach or dock Hierarchy",
        "",
    ),
    (
        Command::Float(Group::Inspector),
        "Detach or dock Inspector",
        "",
    ),
    (
        Command::Float(Group::Assets),
        "Detach or dock Project and Console",
        "",
    ),
    (Command::Legacy, "Switch desktop shell", ""),
    (Command::VertexHold, "Hold to snap a vertex", "v"),
    (Command::VertexLatch, "Toggle vertex snapping", "shift-v"),
    (Command::Cancel, "Cancel gesture", "escape"),
    (Command::SwitchToolTab(false), "Previous saved tool tab", "ctrl-pageup"),
    (Command::SwitchToolTab(true), "Next saved tool tab", "ctrl-pagedown"),
    (Command::ToolRowPlacement, "Switch Project and Console between full row and under tool", "ctrl-shift-alt-j"),
    (Command::MoveToolTab(false), "Move active tool tab left", "ctrl-shift-alt-left"),
    (Command::MoveToolTab(true), "Move active tool tab right", "ctrl-shift-alt-right"),
];

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace=studio, no_json)]
pub struct EditorAction(pub Command);

pub fn label(command: Command) -> String {
    let name = REGISTRY.iter().find(|e| e.0 == command).map_or("", |e| e.1);
    let chord = key(command);
    if chord.is_empty() {
        name.into()
    } else {
        format!("{name}    {chord}")
    }
}

pub fn install(cx: &mut gpui::App) {
    use gpui::{Menu, MenuItem};
    let mut groups: [Vec<MenuItem>; 5] = Default::default();
    for &(cmd, _, _) in REGISTRY {
        if cmd == Command::VertexHold {
            continue;
        }
        let group = match cmd {
            Command::Palette | Command::ProjectPicker | Command::Keyboard | Command::Legacy | Command::Retry | Command::OpenUnity => 0,
            Command::Save
            | Command::SaveAs
            | Command::NewScene
            | Command::OpenScene
            | Command::Undo
            | Command::Redo
            | Command::Copy
            | Command::Paste
            | Command::CreateChild
            | Command::Rename
            | Command::SelectAllAssets
            | Command::ReviewDelete
            | Command::Duplicate => 1,
            Command::Play
            | Command::Pause
            | Command::Step
            | Command::PreviewPlayback
            | Command::MusicMute
            | Command::MusicSolo
            | Command::MusicLayer(_)
            | Command::CameraFrame(_)
            | Command::CameraCue(_)
            | Command::InsertCameraKey
            | Command::MoveCameraKey
            | Command::FocusGame
            | Command::Tests
            | Command::RunBuild
            | Command::BuildProfiles
            | Command::UseBuildTarget
            | Command::BuildPreview => 2,
            Command::Panel(_)
            | Page(_)
            | Command::Preset(_)
            | Command::Layout
            | Command::ManageLayouts
            | Command::ResetLayout
            | Command::Float(_)
            | Command::ToggleWindow
            | Command::Maximize
            | Command::Cycle(_)
            | Command::Traverse(_)
            | Command::Console
            | Command::VerifyLocalLfs
            | Command::ReviewLfs
            | Command::FetchLfs
            | Command::CompareConflict
            | Command::WorkspaceSection(_)
            | Command::ToolRowPlacement
            | Command::MoveToolTab(_)
            | Command::SwitchToolTab(_)
            | Command::OpenAsset
            | Command::Playtests => 3,
            _ => 4,
        };
        groups[group].push(MenuItem::action(label(cmd), EditorAction(cmd)));
    }
    cx.set_menus(
        ["MAGS", "Edit", "Play", "Window", "Scene"]
            .into_iter()
            .zip(groups)
            .map(|(name, items)| Menu::new(name).items(items)),
    );
}

pub fn key(command: Command) -> String {
    let raw = REGISTRY.iter().find(|e| e.0 == command).map_or("", |e| e.2);
    format_key(command, &profile::current(raw))
}

pub(super) fn format_key(command: Command, raw: &str) -> String {
    let s = raw.replace(
        "ctrl",
        if cfg!(target_os = "macos") && !matches!(command, Command::Cycle(_)) {
            "Cmd"
        } else {
            "Ctrl"
        },
    );
    s.split('-')
        .map(|k| {
            if matches!(k, "left" | "right" | "space" | "up" | "down") {
                match k {
                    "left" => "←",
                    "right" => "→",
                    "up" => "↑",
                    "down" => "↓",
                    _ => "Space",
                }
                .to_owned()
            } else if k == "alt" {
                if cfg!(target_os = "macos") { "Option" } else { "Alt" }.to_owned()
            } else if k == "pageup" {
                "Page Up".to_owned()
            } else if k == "pagedown" {
                "Page Down".to_owned()
            } else if k == "delete" {
                "Delete".to_owned()
            } else if k == "tab" {
                "Tab".to_owned()
            } else if k == "shift" {
                "Shift".to_owned()
            } else if k.len() == 1 || k.starts_with('f') {
                k.to_uppercase()
            } else {
                k.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

// The active project can change between the last editor tick and this key.
fn attached_project(
    project: Option<&std::path::Path>,
    lab: Option<&std::path::Path>,
    attached: Option<&std::path::Path>,
) -> bool {
    project.xor(lab).is_some_and(|root| Some(root) == attached)
}

fn resolve(k: &gpui::Keystroke) -> Option<Command> {
    profile::resolve(k)
}

// Captured gameplay owns unmodified movement even if a user swaps
// a transport shortcut onto that physical key in the editor.
fn game_transport(k: &gpui::Keystroke, cmd: Option<Command>) -> bool {
    game_movement(k).is_none()
        && matches!(cmd, Some(Command::Play | Command::Pause | Command::Step))
}

// The Game protocol carries four direction bits and no modifier information.
// Never turn a suppressed shortcut (e.g. Save or Select All) into walking.
// Key-up still clears by physical key, even if a modifier arrived mid-hold.
fn game_movement(k: &gpui::Keystroke) -> Option<u8> {
    let m = k.modifiers;
    if m.control || m.platform || m.alt || m.function {
        return None;
    }
    movement(&k.key)
}

fn object_command_panel(cmd: Command, panel: Panel) -> bool {
    match panel {
        Panel::Scene | Panel::Hierarchy => true,
        Panel::Inspector => cmd != Command::CreateChild,
        _ => false,
    }
}

impl Editor {
    // Only show a lock acknowledged on this exact stream and selection.
    // A quick reconnect can reuse frame numbers, selection IDs and revisions.
    pub(super) fn follow_state(&self) -> Option<bool> {
        let picture = self.picture.as_ref()?;
        let state = &self.state;
        let id = state["selection"]["id"].as_str()?;
        let status = &state["cameraFollow"];
        let session = status["session"].as_str()?;
        if !self.modern
            || !self.connected
            || self.showing_reference()
            || self.capture
            || picture.camera_ack.is_none()
            || now().saturating_sub(picture.capture) >= 500
            || state["playing"] != false
            || state["revision"].as_u64()? == 0
            || id.is_empty()
            || status["version"] != 1
            || session.len() != 32
            || !session.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        // Discard a queued pre-pan reply. If motion was dropped, a new
        // status sampled after its 250 ms lifetime can confirm state again.
        if let Some((stream, sent)) = self.follow_motion {
            if picture.stream == stream && status["ack"].as_u64()? < sent
                && status["checkedMs"].as_u64()? < sent.saturating_add(300)
            {
                return None;
            }
        }
        match status["target"].as_str()? {
            "" if status["stream"] == -1 => Some(false),
            selected if selected == id && status["stream"] == picture.stream => Some(true),
            _ => None,
        }
    }

    fn scene_handle_context(&self, tab: Tab) -> bool {
        (tab == Tab::Home || self.dock.scene_focus)
            && self.panel == Panel::Scene
            && !self.capture
            && !self.busy
            && self.drag.is_none()
            && self.camera_drag.is_none()
    }

    fn toggle_follow(&mut self) {
        let Some((locked, stream)) = self
            .follow_state()
            .zip(self.picture.as_ref().map(|p| p.stream))
        else {
            self.message = if self.state["selection"]["id"].is_string() {
                "Follow needs a fresh Scene preview and a compatible Unity bridge.".into()
            } else {
                "Select a scene object to follow it.".into()
            };
            return;
        };
        self.object(
            "frame",
            json!({
                "follow": !locked, "stream": stream,
                "followSession": self.state["cameraFollow"]["session"],
            }),
        );
    }
}

impl Editor {
    // Captured Game transmits a held bit until key-up. Require a new press
    // to start movement in a new capture, even if the OS is still repeating.
    fn press_game_key(&mut self, key: &gpui::Keystroke, repeat: bool) -> bool {
        let Some(bit) = game_movement(key) else { return false };
        if !self.capture || repeat || self.keys.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
            return false;
        }
        self.record_play(playtest::Event::Input(bit, true));
        true
    }

    fn release_game_key(&mut self, key: &gpui::Keystroke) -> Option<bool> {
        if !self.capture {
            return None;
        }
        let bit = movement(&key.key)?;
        let released = self.keys.fetch_and(!bit, Ordering::AcqRel) & bit != 0;
        if released {
            self.record_play(playtest::Event::Input(bit, false));
        }
        Some(released)
    }
}

fn movement(key: &str) -> Option<u8> {
    match key {
        "w" => Some(1),
        "a" => Some(2),
        "s" => Some(4),
        "d" => Some(8),
        _ => None,
    }
}
impl StudioApp {
    pub(super) fn movement_focused(&self, w: &Window) -> bool {
        self.editor.windows.main == Some(w.window_handle())
            && w.is_window_active()
            && self.focus.is_focused(w)
            && self.editor_unobstructed()
    }

    pub(in crate::app) fn game_key_up(
        &mut self,
        ev: &gpui::KeyUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.mesh_snap.vertex_key.as_deref() == Some(ev.keystroke.key.as_str()) {
            self.editor.release_vertex_key();
            cx.notify();
        }
        if self
            .editor
            .fly_key(&ev.keystroke.key, false, ev.keystroke.modifiers.shift, false)
        {
            cx.stop_propagation();
            return;
        }
        if let Some(released) = self.editor.release_game_key(&ev.keystroke) {
            if released {
                cx.notify();
            }
            cx.stop_propagation();
        }
    }

    fn editor_focus(&self, w: &Window) -> bool {
        self.editor_unobstructed()
            && (self.pane_focus(w).is_focused(w)
                || (self.tab == Tab::Music && self.music_ui.focus.is_focused(w)))
    }

    pub(in crate::app) fn editor_unobstructed(&self) -> bool {
        self.editor.enabled
            && !self.keyboard_open()
            && !self.rename_open()
            && !self.layout_picker_open()
            && !self.palette_open
            && !self.onboarding.open
            && self.diff_review.is_none()
            && self.nav.repair_preview.is_none()
            && self.scene_merge.open.is_none()
            && !self.balance_sheet_modal_open()
    }

    // Palette results are filtered while its search field has focus. Check the
    // foreground window, focus and modal state again on actual dispatch.
    pub(in crate::app) fn camera_tools_ready(&self, command: Command, cx: &gpui::App) -> bool {
        let e = &self.editor;
        self.tab == Tab::Cutscenes
            && self.editor_visible()
            && !e.dock.scene_focus
            && !e.tool_row_focused(self.tab)
            && e.dock.moving.is_none()
            && !e.capture && e.camera_drag.is_none() && e.drag.is_none()
            && e.resizing.is_none() && e.delete_review.is_none()
            && !e.components.field_open() && !e.library.open()
            && self.camera_shortcut_available(command, cx)
    }

    fn camera_tools_focused(&self, w: &Window, command: Command, cx: &gpui::App) -> bool {
        w.is_window_active() && self.editor.windows.main == Some(w.window_handle())
            && self.focus.is_focused(w) && self.editor_unobstructed()
            && self.camera_tools_ready(command, cx)
    }

    fn music_shortcuts_ready(&self) -> bool {
        self.tab == Tab::Music
            && self.editor_visible()
            && self.editor_unobstructed()
            && !self.editor.dock.scene_focus
            && !self.editor.capture
            && self.editor.drag.is_none()
            && self.editor.camera_drag.is_none()
            && self.editor.delete_review.is_none()
            && !self.editor.library.open()
            && !self.editor.components.field_open()
    }

    fn vertex_scene_ready(&self) -> bool {
        self.editor_visible()
            && (self.tab == Tab::Home || self.editor.dock.scene_focus)
            && self.editor.panel == Panel::Scene
            && self.editor.camera_drag.is_none()
            && !self.editor.capture
            && self.editor.state["playing"] != true
    }

    pub(in crate::app) fn vertex_available(&self) -> bool {
        self.vertex_scene_ready()
            && self.editor.tool == 1
            && self.editor.state["snapFreeVertex"] == 1
            && self.editor.mesh_snap_capable()
    }

    pub(in crate::app) fn editor_action(
        &mut self,
        action: &EditorAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_input_owner(w, cx, "action") {
            return;
        }
        if action.0 == Command::VertexLatch {
            if self.movement_focused(w) {
                self.editor_command(action.0, cx);
            }
            return;
        }
        if action.0.camera_timeline() {
            if self.camera_tools_focused(w, action.0, cx) {
                self.editor_command(action.0, cx);
            }
            return;
        }
        if action.0 == Command::ToolRowPlacement {
            if self.tool_column_focused(w) {
                self.editor_command(action.0, cx);
            }
            return;
        }
        if action.0.tool_tab_command() {
            if self.tool_tab_focused(w, action.0) {
                self.editor_command(action.0, cx);
            }
            return;
        }
        if let Command::Traverse(reverse) = action.0 {
            self.traverse_controls(reverse, w, cx);
            return;
        }
        if !self.editor_focus(w) {
            return;
        }
        if self.editor.capture
            && !matches!(
                action.0,
                Command::Play | Command::Pause | Command::Step | Command::Cancel
            )
        {
            return;
        }
        if self.editor.tool_row_command(self.tab, action.0) {
            if self.editor.windows.main == Some(w.window_handle()) && self.focus.is_focused(w)
                && w.is_window_active()
            {
                self.editor_command(action.0, cx);
            }
            return;
        }
        if self.tab == Tab::Music && self.editor_visible() && self.music_ui.focus.is_focused(w)
            && matches!(action.0, Command::MusicMute | Command::MusicSolo | Command::MusicLayer(_)
                | Command::PreviewPlayback | Command::Row(_) | Command::Branch(_) | Command::Cancel)
        {
            if self.editor.windows.main == Some(w.window_handle())
                && w.is_window_active()
                && self.music_shortcuts_ready()
            {
                self.music_preview_command(action.0, cx);
                cx.notify();
            }
            return;
        }
        if self.build_picker_command(action.0) {
            if self.editor.windows.main == Some(w.window_handle()) && self.focus.is_focused(w) {
                self.navigate_build_picker(action.0, cx);
            }
            return;
        }
        if matches!(action.0, Command::AlignSelection | Command::NewScene | Command::OpenScene) && !w.is_window_active() {
            return;
        }
        if matches!(action.0, Command::Follow | Command::HandleCenter | Command::HandleGlobal | Command::AlignSelection)
            && (!self.focus.is_focused(w) || self.editor.windows.main != Some(w.window_handle()))
        {
            return;
        }
        if action.0 == Command::Maximize && self.tab == Tab::Review && self.editor_visible()
            && self.editor.windows.main != Some(w.window_handle())
        {
            // A detached window owns its zoom. It must not reflow Review in the main window.
            if self.editor.windows.panes.iter().flatten().any(|p| p.handle == w.window_handle()) {
                w.zoom_window();
            }
            return;
        }
        if action.0 == Command::SelectAllAssets && !self.project_owns_window(w) {
            return;
        }
        if action.0 == Command::Cancel && self.tab == Tab::Home
            && self.editor.project_focused() && self.editor.drag.is_none()
        {
            if !self.project_owns_window(w) {
                return;
            }
            if self.editor.dismiss_project_move(w.window_handle()) {
                cx.notify();
                return;
            }
        }
        if action.0 == Command::ReviewDelete {
            let hierarchy = self.focus.is_focused(w) && self.editor.windows.main == Some(w.window_handle())
                && self.editor.panel == Panel::Hierarchy;
            let project = self.tab == Tab::Home && self.editor.project_focused() && self.project_owns_window(w);
            if !w.is_window_active() || !(hierarchy || project) { return; }
        }
        if action.0 == Command::Rename && self.editor.panel == Panel::Project {
            if self.tab==Tab::Home && self.editor.can_rename_asset() && self.project_owns_window(w) {
                self.start_asset_move(w,cx);
            } else {
                self.editor.message="Select one supported Project asset with a GUID in a ready Unity Editor.".into();
                cx.notify();
            }
            return;
        }
        if matches!(action.0,Command::Keyboard | Command::Rename | Command::BuildProfiles | Command::BuildPreview) {
            if let Some(main) = self.editor.windows.main.filter(|h| *h != w.window_handle()) {
                let command = action.0;
                let owner = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = main.update(cx, |_, w, cx| {
                        let _ = owner.update(cx, |s, cx| {
                            if !s.editor_unobstructed() || s.editor.windows.main != Some(main) {
                                return;
                            }
                            w.activate_window();
                            w.focus(&s.focus, cx);
                            s.editor_command(command, cx);
                        });
                    });
                });
                return;
            }
        }
        if action.0 == Command::Palette {
            if let Some(main) = self.editor.windows.main.filter(|h| *h != w.window_handle()) {
                let owner = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = main.update(cx, |_, w, cx| {
                        w.activate_window();
                        let _ = owner.update(cx, |s, cx| s.open_palette(w, cx));
                    });
                });
            } else {
                self.open_palette(w, cx)
            }
        } else {
            self.editor_command(action.0, cx)
        }
    }

    fn traverse_controls(&mut self, reverse: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editor_visible()
            || !self.editor_input_owner(w, cx, "tab")
            || (self.tab == Tab::Music && self.music_ui.editing.is_some()
                && self.music_ui.text.read(cx).composition_pending())
            || !self.editor_unobstructed()
            || self.editor.capture
            || self.editor.camera_drag.is_some()
            || self.editor.drag.is_some()
        {
            return;
        }
        if reverse {
            w.focus_prev(cx);
        } else {
            w.focus_next(cx);
        }
        if self.tab == Tab::Music && self.music_ui.focus.is_focused(w)
            && self.editor.windows.main == Some(w.window_handle())
        {
            self.editor.dock.scene_focus = false;
            self.editor.dock.leave_asset_row();
        }
        cx.notify();
    }

    pub(super) fn project_owns_window(&self, w: &Window) -> bool {
        if self.editor.detached(Group::Assets) {
            self.editor.windows.panes[Group::Assets.index()].as_ref().is_some_and(|a|a.handle==w.window_handle())
        } else {
            self.editor.windows.main==Some(w.window_handle())
        }
    }

    pub(super) fn detached_tool_tab_action(
        &mut self, action: &EditorAction, w: &mut Window, cx: &mut Context<Self>,
    ) {
        if action.0.tool_tab_command() && self.tool_tab_focused(w, action.0) {
            self.apply_tool_tab_command(action.0, cx);
        }
    }

    pub(super) fn detached_tool_tab_key(
        &mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(cmd) = resolve(&ev.keystroke) else { return };
        if ev.prefer_character_input || !cmd.tool_tab_command() || !self.tool_tab_focused(w, cmd) {
            return;
        }
        cx.stop_propagation();
        if !ev.is_held {
            self.apply_tool_tab_command(cmd, cx);
        }
    }

    // A control can retain focus across the asynchronous handoff into Review.
    // Route the owned transport before individual controls handle navigation.
    pub(in crate::app) fn review_key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.tab != Tab::Review {
            return;
        }
        let Some(cmd @ (Command::Cancel | Command::PreviewPlayback | Command::Branch(_))) =
            resolve(&ev.keystroke)
        else {
            return;
        };
        let prompt = self.prompt.read(cx);
        let text_focused = self.editor.outputs.text_focused(w, cx)
            || prompt.focus_handle().is_focused(w);
        let modal = !self.editor_unobstructed() || self.editor.delete_review.is_some()
            || self.editor.library.open() || self.editor.components.field_open();
        let main_window = self.editor.windows.main == Some(w.window_handle())
            && self.editor_input_owner(w, cx, "review key");
        let inspecting = self.editor_visible() && main_window && !modal && !text_focused;
        let scene_owns_cancel = self.editor.camera_drag.is_some() || self.editor.capture;
        if cmd == Command::Cancel {
            tracing::debug!(inspecting, main_window, text_focused, modal, scene_owns_cancel, held = ev.is_held, "Review Cancel");
        }
        if !inspecting || scene_owns_cancel {
            return;
        }
        if cmd != Command::Cancel {
            let e = &mut self.editor;
            if ev.prefer_character_input || !w.is_window_active() || !self.focus.is_focused(w)
                || e.dock.scene_focus || e.tool_row_focused(self.tab) || e.drag.is_some()
                || !e.outputs.motion_transport_ready()
            {
                return;
            }
            cx.stop_propagation();
            if !ev.is_held && e.outputs.motion_command(cmd, w.window_handle(), std::time::Instant::now()) {
                cx.notify();
            }
            return;
        }
        cx.stop_propagation();
        if !ev.is_held {
            self.editor_command(Command::Cancel, cx);
        }
    }

    pub(in crate::app) fn editor_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_input_owner(w, cx, "key") {
            return;
        }
        if self.editor.delete_review.is_some() {
            self.delete_review_key(ev, w, cx);
            return;
        }
        // Plain Tab bubbles from focused text fields. GPUI only traverses
        // stops painted in this window, including a detached Inspector.
        if ev.keystroke.key == "tab" && self.editor_visible() {
            if let Some(Command::Traverse(reverse)) = resolve(&ev.keystroke) {
                if !ev.is_held && !ev.prefer_character_input && self.editor_unobstructed() {
                    self.traverse_controls(reverse, w, cx);
                }
                // A modal, IME or held Tab cannot insert a stray tab character.
                cx.stop_propagation();
                return;
            }
        }
        if (self.editor.camera_drag.is_some() || self.editor.capture) && !self.movement_focused(w) {
            self.editor.release_movement();
            cx.notify();
        }
        if !self.editor_focus(w)
            || ev.prefer_character_input
                && (ev.keystroke.modifiers.alt || ev.keystroke.modifiers.control)
        {
            return;
        }
        if self.editor.camera_drag.is_some() {
            if ev.keystroke.key == "escape" {
                self.editor.cancel_camera();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let mods = ev.keystroke.modifiers;
            if !mods.control
                && !mods.platform
                && !mods.alt
                && self.editor.fly_key(&ev.keystroke.key, true, mods.shift, ev.is_held)
            {
                cx.stop_propagation();
                return;
            }
        }
        if self.editor.capture {
            if ev.keystroke.key == "escape" {
                self.editor.release();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !game_transport(&ev.keystroke, resolve(&ev.keystroke)) {
                if self.editor.press_game_key(&ev.keystroke, ev.is_held) {
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }
        }
        let Some(cmd) = resolve(&ev.keystroke) else {
            return;
        };
        if matches!(cmd, Command::VertexHold | Command::VertexLatch) {
            if !ev.prefer_character_input && self.movement_focused(w) && self.vertex_scene_ready() {
                cx.stop_propagation();
                if !ev.is_held {
                    if cmd == Command::VertexHold || !self.vertex_available() {
                        let e = &mut self.editor;
                        e.vertex_held = true;
                        e.mesh_snap.vertex_key = Some(ev.keystroke.key.clone());
                        if e.moving_handle() {
                            e.finish(false);
                        }
                        e.message = if e.mesh_snap_capable() && e.state["snapFreeVertex"] == 1 {
                            "Vertex snap · drag from a selected mesh vertex"
                        } else {
                            "Vertex snap requires Unity. Use Open in Unity to snap vertices."
                        }.into();
                        cx.notify();
                    } else {
                        self.editor_action(&EditorAction(cmd), w, cx);
                    }
                }
            }
            return;
        }
        if !self.editor_visible()
            && !matches!(
                cmd,
                Command::Panel(_)
                    | Page(_)
                    | Command::Console
                    | Command::Palette
                    | Command::OpenUnity
                    | Command::RunBuild
                    | Command::BuildPreview
            )
        {
            return;
        }
        if self.editor.tool_row_command(self.tab, cmd) {
            if !ev.prefer_character_input && self.focus.is_focused(w) && w.is_window_active()
                && self.editor.windows.main == Some(w.window_handle())
            {
                cx.stop_propagation();
                if !ev.is_held || matches!(cmd, Command::Row(_) | Command::Branch(_)) {
                    self.editor_action(&EditorAction(cmd), w, cx);
                }
            }
            return;
        }
        if self.tab == Tab::Workspace && !self.workspace_ui.browsing_repository()
            && matches!(cmd, Command::VerifyLocalLfs | Command::ReviewLfs | Command::FetchLfs
                | Command::CompareConflict | Command::Row(_) | Command::Branch(_)) {
            return;
        }
        if self.build_picker_command(cmd) {
            cx.stop_propagation();
            if !ev.is_held {
                self.editor_action(&EditorAction(cmd), w, cx);
            }
            return;
        }
        if matches!(cmd, Command::AlignSelection | Command::NewScene | Command::OpenScene) && (ev.prefer_character_input || !w.is_window_active()) {
            return;
        }
        if matches!(cmd, Command::Follow | Command::HandleCenter | Command::HandleGlobal | Command::AlignSelection)
            && (!self.focus.is_focused(w)
                || !self.editor.scene_handle_context(self.tab)
                || self.editor.windows.main != Some(w.window_handle()))
        {
            return;
        }
        let music =
            self.tab == Tab::Music && self.editor_visible() && self.music_ui.focus.is_focused(w);
        if music && (ev.prefer_character_input || !w.is_window_active()
            || self.editor.windows.main != Some(w.window_handle())) {
            return;
        }
        if matches!(cmd, Command::MusicMute | Command::MusicSolo | Command::MusicLayer(_)) && !music {
            return;
        }
        let preview = matches!(self.tab, Tab::Cutscenes | Tab::Review)
            && self.editor_visible()
            && self.focus.is_focused(w);
        let project=self.tab==Tab::Home && self.editor.project_focused() && self.project_owns_window(w);
        // Preserve Return for asset review outside an eligible Mac rename context.
        // User remaps on either command take priority over the contextual alias.
        let hierarchy=self.editor.panel==Panel::Hierarchy && (self.tab==Tab::Home || self.editor.dock.scene_focus);
        let cmd=if cfg!(target_os="macos") && cmd==Command::OpenAsset && ev.keystroke.key=="enter"
            && (hierarchy || project && self.editor.can_rename_asset()) && profile::current("f2")=="f2" {
                Command::Rename
            } else { cmd };
        if cmd==Command::ReviewDelete && (!(hierarchy || project) || ev.prefer_character_input || ev.is_held) { return; }
        if cmd==Command::Rename && !hierarchy && !project {return;}
        if (matches!(cmd, Command::OpenAsset | Command::SelectAllAssets)
            || (self.editor.panel==Panel::Project && self.tab==Tab::Home
            && matches!(cmd,Command::Row(_)|Command::Branch(_)))) && !project{return;}
        if cmd == Command::PreviewPlayback && !preview && !music && !(project && self.editor.project.has_transport()) {
            return;
        }
        if cmd.camera_timeline() {
            if !ev.prefer_character_input && self.camera_tools_focused(w, cmd, cx) {
                cx.stop_propagation();
                // One physical press makes one local edit. Repeats never
                // insert more keys or cross a cue after a focus change.
                if !ev.is_held {
                    self.editor_action(&EditorAction(cmd), w, cx);
                }
            }
            return;
        }
        if cmd == Command::ToolRowPlacement {
            if !ev.prefer_character_input && self.tool_column_focused(w) {
                cx.stop_propagation();
                if !ev.is_held {
                    self.editor_action(&EditorAction(cmd), w, cx);
                }
            }
            return;
        }
        if cmd.tool_tab_command() {
            if ev.prefer_character_input || !self.tool_tab_focused(w, cmd) {
                return;
            }
            cx.stop_propagation();
            if !ev.is_held {
                self.editor_action(&EditorAction(cmd), w, cx);
            }
            return;
        }
        if matches!(cmd, Command::WorkspaceSection(_))
            && (self.tab != Tab::Workspace || !self.focus.is_focused(w) || self.editor.dock.scene_focus
                || ev.prefer_character_input || !w.is_window_active()) {
            return;
        }
        let repository = self.tab == Tab::Workspace
            && self.workspace_ui.browsing_repository()
            && self.editor_visible()
            && self.focus.is_focused(w)
            && self
                .editor
                .repo
                .as_ref()
                .is_some_and(|r| r.details.is_some());
        if cmd == Command::CompareConflict
            && (!repository || self.editor.dock.scene_focus || !matches!(self.editor.repo_browser.view, 2 | 4))
        {
            return;
        }
        if matches!(cmd,Command::VerifyLocalLfs | Command::ReviewLfs | Command::FetchLfs)
            && (!repository || self.editor.dock.scene_focus || self.editor.repo_browser.view != 3)
        {
            return;
        }
        if self.tab != Tab::Home
            && !self.editor.dock.scene_focus
            && !(repository && matches!(cmd, Command::Branch(_) | Command::Row(_)))
            && !(preview && self.tab == Tab::Cutscenes && self.storyboard_trim_armed()
                 && matches!(cmd, Command::Undo | Command::Redo | Command::Save))
            && !(matches!(cmd, Command::Undo | Command::Redo)
                 && self.editor.sprite_pivot_history(Some(w.window_handle())))
            && !(preview && matches!(cmd, Command::Branch(_)))
            && !(preview && self.tab == Tab::Cutscenes && matches!(cmd, Command::Row(_)))
            && !(music && matches!(cmd, Command::Branch(_) | Command::Row(_)))
            && matches!(
                cmd,
                Tool(_)
                    | Command::Save
                    | Command::SaveAs
                    | Command::NewScene
                    | Command::OpenScene
                    | Command::Undo
                    | Command::Redo
                    | Command::Copy
                    | Command::Paste
                    | Command::CreateChild
                    | Command::Duplicate
                    | Command::Rename
                    | Command::Find
                    | Command::Branch(_)
                    | Command::Row(_)
                    | Command::Frame
            )
        {
            return;
        }
        cx.stop_propagation();
        if !ev.is_held || ((music || project) && matches!(cmd, Command::Branch(_) | Command::Row(_)))
            || (music && matches!(cmd, Command::MusicLayer(_))) {
            self.editor_action(&EditorAction(cmd), w, cx);
        }
    }

    pub(in crate::app) fn editor_command(&mut self, cmd: Command, cx: &mut Context<Self>) {
        if cmd == Command::VertexLatch {
            if self.editor_unobstructed() && self.editor.windows.main.is_some()
                && self.editor.windows.main == cx.active_window() && self.vertex_available()
            {
                let e = &mut self.editor;
                e.mesh_snap.vertex_latched = !e.mesh_snap.vertex_latched;
                if !e.mesh_snap.vertex_latched {
                    e.snap_pointer_end(None);
                }
                if e.moving_handle() {
                    e.finish(false);
                }
                e.message = if e.mesh_snap.vertex_latched {
                    "Vertex snap · drag from a selected mesh vertex"
                } else {
                    "Vertex snap off"
                }.into();
                cx.notify();
            }
            return;
        }
        if cmd.camera_timeline() {
            if self.editor_unobstructed() && self.editor.windows.main.is_some()
                && self.editor.windows.main == cx.active_window() && self.camera_tools_ready(cmd, cx)
            {
                self.camera_shortcut(cmd, cx);
            }
            return;
        }
        if cmd == Command::ToolRowPlacement {
            self.apply_tool_column(cx);
            return;
        }
        if cmd.tool_tab_command() {
            self.apply_tool_tab_command(cmd, cx);
            return;
        }
        if self.editor.tool_row_command(self.tab, cmd) {
            if self.editor_unobstructed() && self.editor.delete_review.is_none()
                && !self.editor.components.field_open() && !self.build_picker_open()
            {
                self.tool_row_input(cmd, cx);
            }
            return;
        }
        if self.tab == Tab::Workspace && !self.workspace_ui.browsing_repository()
            && matches!(cmd, Command::VerifyLocalLfs | Command::ReviewLfs | Command::FetchLfs
                | Command::CompareConflict | Command::Row(_) | Command::Branch(_)) {
            return;
        }
        if self.build_picker_command(cmd) {
            self.navigate_build_picker(cmd, cx);
            return;
        }
        if cmd == Command::Maximize && self.tab == Tab::Review && self.editor_visible()
            && !self.editor.dock.scene_focus
        {
            self.resize_review(cx);
            return;
        }
        if matches!(cmd, Command::NewScene | Command::OpenScene)
            || (cmd == Command::SaveAs && self.editor.state["saveAsScope"] == 1)
        {
            self.scene_document(cmd, cx);
            return;
        }
        // Palette and menu actions share the keyboard's Scene ownership guards.
        if matches!(cmd, Command::Follow | Command::HandleCenter | Command::HandleGlobal | Command::AlignSelection) {
            if !self.editor_visible()
                || !self.editor_unobstructed()
                || !self.editor.scene_handle_context(self.tab)
            {
                return;
            }
            let project = self.backend.studio();
            let e = &mut self.editor;
            if attached_project(
                project.as_ref().map(|s| s.paths.root.as_path()),
                e.lab.as_deref(),
                e.link.as_ref().map(|l| l.root.as_path()),
            ) {
                if cmd == Command::AlignSelection {
                    e.align_selection();
                } else if cmd == Command::Follow {
                    e.toggle_follow();
                } else {
                    e.toggle_handle(cmd);
                }
            } else {
                e.message = "Reconnect the Scene preview to this project.".into();
            }
            cx.notify();
            return;
        }
        if self.editor.delete_review.is_some() { return; }
        if cmd == Command::ReviewDelete {
            self.review_object_delete(cx);
            return;
        }
        // The palette dispatches directly here. Music commands never release a
        // captured Game or cancel a gesture in a different tool.
        if matches!(cmd, Command::MusicMute | Command::MusicSolo | Command::MusicLayer(_))
            || self.tab == Tab::Music && !self.editor.dock.scene_focus
                && matches!(cmd, Command::PreviewPlayback | Command::Row(_) | Command::Branch(_))
        {
            if self.music_shortcuts_ready() {
                self.music_preview_command(cmd, cx);
                cx.notify();
            }
            return;
        }
        // The palette also dispatches here. Never release captured Game input
        // or cancel a camera/transform gesture for a Project-only selection.
        if cmd == Command::SelectAllAssets {
            if self.tab == Tab::Home && self.editor_unobstructed() && self.editor.project_focused()
                && self.editor.drag.is_none() && self.editor.camera_drag.is_none()
            {
                self.editor.navigate_asset(cmd, cx);
                cx.notify();
            }
            return;
        }
        let e = &mut self.editor;
        if !e.enabled || e.keyboard.is_some() || e.library.open() || e.rename.is_some() || e.components.field_open() {
            return;
        }
        #[cfg(debug_assertions)]
        if e.lab.is_some() && (matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("keyboard-acceptance" | "keyboard-guards"))
            || profile::replay_ownership()) {
            println!("MAGS_CONTROL_ROUTE {cmd:?}");
        }
        #[cfg(debug_assertions)]
        if e.lab.is_some() && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-keys")
            && matches!(cmd, Command::OpenUnity | Command::RunBuild | Command::BuildPreview)
        {
            println!("MAGS_BUILD_KEY_DISPATCH {cmd:?}");
        }
        if cmd==Command::Rename {
            if e.panel == Panel::Project && !e.can_rename_asset() {
                e.message = "Select one supported Project asset with a GUID in a ready Unity Editor.".into();
                cx.notify();
                return;
            }
            if e.panel == Panel::Project && self.tab == Tab::Home && e.can_rename_asset() {
                let window=if e.detached(Group::Assets) {
                    e.windows.panes[Group::Assets.index()].as_ref().map(|p|p.handle)
                } else {e.windows.main};
                if let (Some(handle),Some(path))=(window,e.project.selected().map(std::path::Path::to_path_buf)){
                    let owner=cx.weak_entity();
                    let epoch=e.asset_epoch();
                    let root=e.link.as_ref().map(|l|l.root.clone());
                    cx.defer(move |cx|{
                        let _=handle.update(cx,|_,w,cx|{
                            let _=owner.update(cx,|s,cx|{
                                if s.editor_unobstructed() && s.project_owns_window(w) && s.tab==Tab::Home
                                    && s.editor.can_rename_asset() && s.editor.asset_epoch()==epoch
                                    && s.editor.link.as_ref().map(|l|&l.root)==root.as_ref()
                                    && s.editor.project.selected()==Some(path.as_path()){
                                    w.activate_window();
                                    s.start_asset_move(w,cx);
                                }
                            });
                        });
                    });
                }
                return;
            }
            self.open_object_rename(cx);
            return;
        }
        // Check the resolved command so remaps and menu actions cannot switch
        // tools or cancel an active fly gesture. Physical movement owns Q/W/E.
        if e.camera_drag.as_ref().is_some_and(|drag| drag.blocks_tool_switch(cmd)) {
            return;
        }
        if e.camera_drag.is_some()
            || matches!(
                cmd,
                Command::Frame
                    | Command::Still
                    | Command::Play
                    | Command::Retry
                    | Command::Legacy
                    | Command::Cancel
                    | Command::Panel(_)
                    | Page(_)
            )
        {
            e.cancel_camera();
        }
        if e.drag.is_some() && cmd != Command::Cancel {
            return;
        }
        if e.mesh_snap.owns_input() && !e.can_leave_mesh_snap_for_panel(cmd) {
            if cmd == Command::Cancel {
                e.cancel_mesh_snap();
                cx.notify();
            }
            return;
        }
        if self.tab == Tab::Cutscenes && !e.legacy && !e.dock.scene_focus
            && !self.palette_open && !e.capture && e.drag.is_none()
            && self.cutscene_ui.transport_trim_armed()
            && matches!(cmd, Command::Branch(_) | Command::Row(_) | Command::PreviewPlayback
                | Command::Undo | Command::Redo | Command::Save | Command::Cancel)
        {
            self.storyboard_trim_command(cmd, cx);
            return;
        }
        e.release();
        let playing = e.state["playing"] == true;
        let paused = e.state["paused"] == true;
        match cmd {
            Command::Palette => {}
            Command::Keyboard => {
                e.keyboard=Some(Box::new(profile::Panel::new()));
            }
            Command::ProjectPicker => self.show_project_picker(cx),
            Command::PinScene | Command::PinAsset | Command::PinDiagnostics => self.add_draft_pin(cmd,cx),
            Command::ManageLayouts => self.open_layouts(cx),
            Command::OpenUnity if !e.legacy => self.open_editor_project(cx),
            Command::OpenUnity if e.lab.is_none() => self.run_cmd(palette::Cmd::OpenUnity, cx),
            #[cfg(debug_assertions)]
            Command::RunBuild if e.run_last_lab_enabled() => self.run_cmd(palette::Cmd::RunGame, cx),
            Command::RunBuild if e.lab.is_none() => self.run_cmd(palette::Cmd::RunGame, cx),
            Command::BuildPreview | Command::BuildProfiles => {
                if self.editor_visible() {
                    self.open_build_picker(cmd == Command::BuildPreview, cx)
                } else {
                    self.editor_command(Page(Tab::Ship), cx);
                    return;
                }
            }
            Command::Locate(t, id) => {
                if routes::route(t)
                    .is_some_and(|r| r.tools.split_ascii_whitespace().any(|name| name == id))
                {
                    self.editor_command(Page(t), cx);
                    self.editor.tool_detail = Some((t, id));
                    self.editor.remember_tool(id, false);
                    self.editor.open_family = None;
                }
            }
            Command::WorkspaceSection(next) => {
                if self.tab == Tab::Workspace && !e.legacy && !e.dock.scene_focus {
                    self.cycle_workspace_section(next, cx);
                }
            }
            Page(t) => {
                e.dock.leave_asset_row();
                e.leave_build_picker();
                e.dock.scene_focus = false;
                e.dock.tree = false;
                e.dock.context = tool_dock::ContextTab::Inputs;
                e.tool_detail = None;
                if t == Tab::Review && self.tab != Tab::Review {
                    e.outputs.previous = Some(self.tab);
                }
                e.maximized = false;
                self.go_tab(t);
                let e = &mut self.editor;
                if e.layouts.tools[e.mode as usize].remember_floating_tab(t) {
                    e.persist_layout(false);
                }
            }
            Command::Legacy => {
                e.legacy = !e.legacy;
                self.tab = Tab::Home;
            }
            Command::Panel(p) => {
                if !matches!(p, Panel::Project | Panel::Console) || !e.focus_tool_row(self.tab) {
                    e.tool_detail = None;
                    self.tab = Tab::Home;
                }
                e.legacy = false;
                e.panel = p;
                e.refresh_mesh_snap();
                if matches!(p, Panel::Project | Panel::Console) {
                    if p != e.lower {
                        e.dock.asset_visit = std::sync::Arc::new(());
                        e.search.clear();
                    }
                    e.lower = p;
                    e.journal.browsing = true;
                }
                e.maximized = false;
                if p == Panel::Game && e.mode != Mode::Playtest {
                    e.switch_layout(Mode::Playtest, false)
                }
                if p == Panel::Scene && e.mode != Mode::Studio {
                    e.switch_layout(Mode::Studio, false)
                }
            }
            Command::Playtests => {
                self.tab = Tab::Home;
                e.legacy = false;
                e.maximized = false;
                e.tool_detail = None;
                if e.mode != Mode::Playtest {
                    e.switch_layout(Mode::Playtest, false);
                }
                e.journal.browsing = false;
                e.panel = Panel::Game;
            }
            Command::Console => {
                if !e.focus_tool_row(self.tab) {
                    self.tab = Tab::Home;
                }
                e.journal.browsing = true;
                e.maximized = false;
                e.panel = Panel::Console;
                if e.lower != Panel::Console {
                    e.dock.asset_visit = std::sync::Arc::new(());
                    e.search.clear();
                }
                e.lower = Panel::Console;
                if e.mesh_snap.owns_input() {
                    e.mesh_snap.console_after_cancel = true;
                    e.refresh_mesh_snap();
                    e.refresh_console_after_mesh_snap();
                } else {
                    e.send(Operation::Console);
                }
            }
            Command::Traverse(reverse) => {
                // Palette submission first returns focus to the root. Wait
                // until its text field has left the window's tab order.
                if let Some(main) = e.windows.main {
                    let owner = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = main.update(cx, |_, w, _| {
                            w.on_next_frame(move |w, cx| {
                                let _ = owner.update(cx, |s, cx| s.traverse_controls(reverse, w, cx));
                            });
                        });
                    });
                }
            }
            Command::Cycle(reverse) => {
                let panels = [
                    Panel::Scene,
                    Panel::Game,
                    Panel::Inspector,
                    Panel::Hierarchy,
                    Panel::Project,
                    Panel::Console,
                ];
                let i = panels
                    .iter()
                    .position(|p| *p == e.panel)
                    .unwrap_or_default();
                let panel = panels[(i + if reverse { panels.len() - 1 } else { 1 }) % panels.len()];
                self.editor_command(
                    if panel == Panel::Console {
                        Command::Console
                    } else {
                        Command::Panel(panel)
                    },
                    cx,
                );
            }
            Command::Float(group) => e.toggle_window(group),
            Command::ToggleWindow => {
                if let Some(g) = Group::of(e.panel) {
                    e.toggle_window(g)
                } else {
                    e.message = "Select Hierarchy, Inspector, Project or Console first".into();
                }
            }
            Command::Maximize => {
                if let Some(p) =
                    Group::of(e.panel).and_then(|g| e.windows.panes[g.index()].as_ref())
                {
                    let handle = p.handle;
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, w, _| w.zoom_window());
                    });
                } else {
                    e.maximized = !e.maximized;
                }
            }
            Command::Layout | Command::Preset(_) | Command::ResetLayout => {
                let mode = match cmd {
                    Command::Preset(m) => m,
                    Command::ResetLayout => e.mode,
                    _ => match e.mode {
                        Mode::Studio => Mode::Playtest,
                        Mode::Playtest => Mode::Review,
                        Mode::Review => Mode::Studio,
                    },
                };
                e.switch_layout(mode, cmd == Command::ResetLayout);
                e.panel = if mode == Mode::Playtest {
                    Panel::Game
                } else {
                    Panel::Scene
                };
                self.go_tab(if mode == Mode::Review {
                    Tab::Review
                } else {
                    Tab::Home
                });
            }
            Command::Cancel if e.panel == Panel::Hierarchy && e.tree.cancel_move_review() => {}
            Command::Cancel if self.tab == Tab::Workspace && self.workspace_ui.browsing_repository() && !e.dock.scene_focus
                && e.drag.is_none() && e.repo_browser.cancel_save_point() => {}
            Command::Cancel if self.tab == Tab::Review && e.drag.is_none() => {
                if e.outputs.confirm {
                    e.outputs.confirm = false;
                } else {
                    self.tab = e.outputs.return_tab();
                }
            }
            Command::Cancel
                if e.drag.is_none() && e.search.field.is_some() && e.panel == e.lower =>
            {
                e.search.clear()
            }
            Command::Cancel if e.drag.is_none() && e.panel==Panel::Project && e.project.selected().is_some() => e.project.close_preview(cx),
            Command::Cancel if e.drag.is_none() && e.tree.search.is_some() => e.tree.close_search(),
            Command::Cancel => e.finish(false),
            Command::Retry if !e.busy => {
                e.retry_pid = None;
                e.retry_at = Some(Instant::now());
            }
            Command::Refresh => e.object("snapshot", json!({})),
            Command::FocusGame if playing => e.object("focusGame", json!({})),
            Command::Find | Command::FindBelow
                if (self.tab == Tab::Home || e.tool_row_visible(self.tab))
                    && (cmd == Command::FindBelow || e.panel == e.lower) =>
            {
                e.focus_tool_row(self.tab);
                e.journal.browsing = true;
                e.panel = e.lower;
                e.find_below(cx);
            }
            Command::Find
                if (self.tab == Tab::Home || e.dock.scene_focus)
                    && matches!(e.panel, Panel::Scene | Panel::Hierarchy) =>
            {
                e.maximized = false;
                e.dock.tree = true;
                e.find_object(cx);
            }
            Command::OpenAsset if self.tab==Tab::Home && e.project_focused()=>{
                if e.project.has_pointer() {
                    self.open_project_pointer(cx);
                    return;
                }
                if let Some(path)=e.project.selected().map(|p|p.to_owned()){
                    e.search.to_review=true;
                    self.show_outputs(Some(path),cx);
                }
            }
            Command::Row(_) | Command::Branch(_) if self.tab==Tab::Home && e.project_focused()=>{
                e.navigate_asset(cmd,cx);
            }
            Command::PreviewPlayback if self.tab==Tab::Home && e.project_focused()=>e.project.play(cx),
            Command::PreviewPlayback | Command::Branch(_) | Command::Row(_)
                if self.tab == Tab::Cutscenes && !e.legacy && !e.dock.scene_focus =>
            {
                self.storyboard_command(cmd);
            }
            Command::PreviewPlayback | Command::Branch(_)
                if self.tab == Tab::Review && !e.legacy && !e.dock.scene_focus =>
            {
                self.review_preview_command(cmd, cx);
            }
            Command::CompareConflict
                if self.tab == Tab::Workspace && !e.legacy && !e.dock.scene_focus =>
            {
                self.compare_git_versions(cx);
            }
            Command::ReviewLfs | Command::FetchLfs
                if self.tab == Tab::Workspace && !e.legacy && !e.dock.scene_focus =>
            {
                self.lfs_transfer(cmd, cx);
            }
            Command::VerifyLocalLfs
                if self.tab == Tab::Workspace && !e.legacy && !e.dock.scene_focus =>
            {
                self.verify_local_lfs(cx);
            }
            Command::Row(_) | Command::Branch(_)
                if self.tab == Tab::Workspace && !e.legacy && !e.dock.scene_focus =>
            {
                e.repository_command(cmd);
            }
            Command::Branch(later)
                if self.tab == Tab::Home && !e.legacy && e.mode == Mode::Playtest
                    && !e.maximized && e.panel == Panel::Game && !e.journal.browsing
                    && e.journal.selected_id().is_some() =>
            {
                e.journal.advance(later);
            }
            Command::Row(_) | Command::Branch(_)
                if (self.tab == Tab::Home || e.dock.scene_focus) && e.panel == Panel::Hierarchy =>
            {
                e.tree_nav(cmd, cx);
            }
            Command::Frame
            | Command::Duplicate
            | Command::Copy
            | Command::Paste
            | Command::CreateChild
                if !playing
                    && (self.tab == Tab::Home || e.dock.scene_focus)
                    && object_command_panel(cmd, e.panel)
                    && e.state["selection"]["id"].is_string() =>
            {
                if cmd == Command::Frame {
                    e.still = None;
                    e.object("frame", json!({}))
                } else if cmd == Command::Duplicate {
                    e.object("duplicate", json!({}))
                } else if !e.modern || e.busy || !e.connected || e.state["propertyEditing"] != true
                {
                    e.message = "Requires ready Editor with property editing".into();
                } else if cmd == Command::Copy {
                    let selected = &e.state["selection"];
                    e.reference = Some(
                        json!({"source":selected["id"],"parent":selected["parent"],"scene":selected["scene"]}),
                    );
                    e.message = "Copied Unity reference · paste beside original".into();
                } else if cmd == Command::Paste {
                    if let Some(clip) = e.reference.clone() {
                        e.object("paste", clip)
                    } else {
                        e.message = "Copy a Unity reference first".into();
                    }
                } else {
                    e.object("createChild", json!({}))
                }
            }
            Command::Still => {
                if e.still.is_some() {
                    e.still = None
                } else if e.cached.is_some() || e.cache_request.is_some(){
                    e.dismiss_cached(cx);
                    e.message=if e.connected { "Saved still hidden" } else { "Unity offline" }.into();
                } else if !e.can_capture_still() {
                    e.show_cached(cx);
                } else {
                    e.send(Operation::Still)
                }
            }
            Command::Tests if !playing => e.send(Operation::Tests),
            Command::Play => e.send(Operation::Play(if playing { "exit" } else { "enter" })),
            Command::Pause if playing => {
                e.send(Operation::Play(if paused { "resume" } else { "pause" }))
            }
            Command::Step if playing && paused => e.send(Operation::Play("step")),
            Tool(n) if !playing && e.panel == Panel::Scene => {
                if e.tool != n {
                    e.release_vertex_key();
                    e.mesh_snap.vertex_latched = false;
                }
                e.tool = n;
                e.message = match n {
                    0 => "View · camera preview",
                    1 if e.picture.as_ref().is_some_and(|p| e.gizmo(p).is_some()) => {
                        "Move · drag an arrow · hold Ctrl or Cmd to snap"
                    }
                    2 if e.picture.as_ref().is_some_and(|p| e.gizmo(p).is_some()) => {
                        "Rotate · drag along a ring · Esc cancels"
                    }
                    3 if e.picture.as_ref().is_some_and(|p| e.gizmo(p).is_some()) => {
                        "Scale · drag a square · Esc cancels"
                    }
                    1 => "Move · drag Position in Inspector",
                    2 if e.rotation_needs_local() => "Global rotation would shear this object. Switch to Local to rotate.",
                    2 => "Rotate · drag Rotation in Inspector",
                    3 => "Scale · drag Scale in Inspector",
                    4 => "Rect editing requires Unity",
                    _ => "Transform · drag any Inspector axis",
                }
                .into();
            }
            Command::Undo | Command::Redo | Command::Save | Command::SaveAs
                if !playing
                    && e.modern
                    && (((self.tab == Tab::Home || e.dock.scene_focus)
                        && matches!(e.panel, Panel::Hierarchy | Panel::Scene | Panel::Inspector))
                        || (matches!(cmd, Command::Undo | Command::Redo)
                            && e.sprite_pivot_history(cx.active_window()))) =>
            {
                let args = if cmd == Command::SaveAs {
                    let active = self.backend.studio();
                    if !attached_project(
                        active.as_ref().map(|s| s.paths.root.as_path()),
                        e.lab.as_deref(),
                        e.link.as_ref().map(|l| l.root.as_path()),
                    ) || e.state["playing"] != false || e.drag.is_some() || !e.connected || e.busy {
                        e.message = "Save As needs the active project's idle Unity Editor.".into();
                        cx.notify();
                        return;
                    }
                    json!({"expectedEpoch":e.state["epoch"]})
                } else {
                    json!({})
                };
                e.object(
                    match cmd {
                        Command::Undo => "undo",
                        Command::Redo => "redo",
                        Command::Save => "save",
                        _ => "saveAs",
                    },
                    args,
                );
            }
            _ => e.message = "Unavailable in this context".into(),
        }
        if matches!(
            cmd,
            Command::Panel(_) | Command::Console | Command::Playtests | Page(_) | Command::BuildProfiles | Command::BuildPreview
        ) {
            let e = &self.editor;
            let route = match cmd {
                Page(tab) if self.tab == tab => Some(tab),
                _ => None,
            };
            let group = if let Some(tab) = route {
                Group::tool(e.layouts.tools[e.mode as usize].tab_group(tab))
            } else if matches!(cmd, Page(_) | Command::BuildProfiles | Command::BuildPreview) {
                None
            } else {
                Group::of(e.panel)
            };
            let destination = group.and_then(|g| e.windows.panes[g.index()].as_ref())
                .filter(|p| p.mode == e.mode);
            let target = destination
                .map(|p| (p.handle, p.focus.clone()))
                .or_else(|| e.windows.main.map(|h| (h, self.focus.clone())));
            if let Some((h, f)) = target {
                let owner = cx.weak_entity();
                cx.defer(move |cx| {
                    let current = owner.update(cx, |s, _| {
                        route.is_none_or(|tab| s.tab == tab)
                            && (s.editor.windows.main == Some(h)
                                || group.is_some_and(|g| s.editor.owns_pane(g, h)))
                    }).unwrap_or(false);
                    if current {
                        let _ = h.update(cx, |_, w, cx| {
                            w.activate_window();
                            w.focus(&f, cx);
                        });
                    }
                });
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn create_child_requires_scene_or_hierarchy_even_with_an_inspected_object() {
        for panel in [Panel::Scene, Panel::Hierarchy] {
            assert!(object_command_panel(Command::CreateChild, panel));
        }
        for panel in [Panel::Inspector, Panel::Project, Panel::Game, Panel::Console] {
            assert!(!object_command_panel(Command::CreateChild, panel));
        }
        for cmd in [Command::Frame, Command::Copy, Command::Paste, Command::Duplicate] {
            assert!(object_command_panel(cmd, Panel::Inspector));
        }
    }

    fn follow_editor() -> (Editor, async_channel::Receiver<(Operation, Instant)>) {
        let (send, ops) = async_channel::bounded(1);
        let e = Editor {
            connected: true,
            modern: true,
            panel: Panel::Scene,
            state: json!({"playing":false, "revision":5, "selection":{"id":"A"},
                "cameraFollow":{"version":1,"session":"0123456789abcdef0123456789abcdef",
                                "stream":-1,"target":""}}),
            link: Some(Connection {
                root: PathBuf::new(),
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            picture: Some(Picture {
                size: PreviewSize::Compact,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(
                    image::RgbaImage::new(1, 1),
                )])),
                input: false,
                camera_ack: Some(1),
                transform_preview: false,
                axes: None,
                stream: 4,
                seq: 65,
                capture: now(),
                drops: 0,
            }),
            ..Default::default()
        };
        (e, ops)
    }

    fn handle_editor() -> (Editor, async_channel::Receiver<(Operation, Instant)>) {
        let (mut e, ops) = follow_editor();
        e.tool = 1;
        e.state["selection"]["position"] = json!([0.25, 2.0, 3.0]);
        e.state["handleModes"] = json!({
            "version":1, "projection":401, "revision":5, "target":"A",
            "center":false, "global":false, "blocked":"", "centerIssue":"", "rotationIssue":""
        });
        e.picture.as_mut().unwrap().axes = Some(studio_core::editor_session::SelectionAxes {
            outline: None,
            revision: 401,
            pivot: [0.5, 0.5],
            position: [[0.2, 0., 0.], [0., 0.2, 0.], [0., 0., 0.]],
            local: [[0., 0.2], [0.2, 0.], [0., 0.]],
        });
        (e, ops)
    }

    #[test]
    fn handle_modes_wait_for_unity_then_require_the_matching_projection() {
        let (mut e, ops) = handle_editor();
        assert!(e.gizmo(e.picture.as_ref().unwrap()).is_some());
        e.toggle_handle(Command::HandleCenter);
        assert!(!e.handle_active(Command::HandleCenter));
        e.toggle_handle(Command::HandleGlobal);
        let (op, start) = ops.try_recv().unwrap();
        let Operation::Objects(args) = &op else {
            panic!("unexpected operation")
        };
        assert_eq!(
            args,
            &json!({"action":"handleMode","id":"A","revision":5,
            "stream":4,"projection":401,"enabled":true,"mode":"center","tool":1})
        );
        assert!(ops.is_empty());
        let mut next = e.state.clone();
        next["handleModes"]["center"] = json!(true);
        next["handleModes"]["projection"] = json!(402);
        e.received(Reply::Result(op, Ok(next), start));
        assert!(e.handle_active(Command::HandleCenter));
        assert!(e.gizmo(e.picture.as_ref().unwrap()).is_none());
        let grip = gizmo::Grip::guard_fixture();
        assert!(!e.start_handle(grip, 401, 4));
        e.picture.as_mut().unwrap().axes.as_mut().unwrap().revision = 402;
        assert!(!e.start_handle(grip, 402, 3));
        assert!(!e.start_handle(grip, 401, 4));
        e.tool = 2;
        assert!(!e.start_handle(grip, 402, 4));
        e.tool = 1;
        assert!(e.start_handle(grip, 402, 4));
        assert_eq!(e.drag.as_ref().unwrap().initial, 0.25);
        let (Operation::Objects(args), _) = ops.try_recv().unwrap() else {
            panic!("unexpected operation")
        };
        assert_eq!(
            args,
            json!({"action":"begin","id":"A","revision":5,
            "stream":4,"projection":402,"tool":1,"axis":0})
        );
    }

    #[test]
    fn legacy_projection_keeps_the_original_begin_contract_and_never_sends_modes() {
        let (mut e, ops) = handle_editor();
        e.state.as_object_mut().unwrap().remove("handleModes");
        e.toggle_handle(Command::HandleGlobal);
        assert!(ops.is_empty());
        assert!(e.gizmo(e.picture.as_ref().unwrap()).is_none());
        e.picture.as_mut().unwrap().axes.as_mut().unwrap().revision = 5;
        assert!(e.start_handle(gizmo::Grip::guard_fixture(), 5, 4));
        let (Operation::Objects(args), _) = ops.try_recv().unwrap() else {
            panic!("unexpected operation")
        };
        assert_eq!(
            args,
            json!({"action":"begin","id":"A","revision":5,"stream":4})
        );
    }

    #[test]
    fn handle_modes_reject_unsupported_stale_and_malformed_selection_state() {
        for (key, value) in [
            ("revision", json!(6)),
            ("version", json!(2)),
            ("target", json!("B")),
            ("projection", json!(0)),
            ("global", Value::Null),
            ("center", json!("yes")),
            ("blocked", json!("readonly")),
            ("blocked", json!("singular")),
        ] {
            let (mut e, ops) = handle_editor();
            e.state["handleModes"][key] = value;
            e.toggle_handle(Command::HandleCenter);
            e.toggle_handle(Command::HandleGlobal);
            assert!(ops.is_empty(), "{key}");
            assert!(e.gizmo(e.picture.as_ref().unwrap()).is_none(), "{key}");
        }
        let (mut e, ops) = handle_editor();
        e.state["handleModes"]["centerIssue"] = json!("bounds");
        e.toggle_handle(Command::HandleCenter);
        e.tool = 3;
        e.toggle_handle(Command::HandleGlobal);
        e.tool = 2;
        e.state["handleModes"]["rotationIssue"] = json!("shear");
        e.toggle_handle(Command::HandleGlobal);
        assert!(ops.is_empty());
        // Switching from a valid Global Move to unsupported Rotate must
        // leave a way to recover, without offering a misleading ring.
        e.state["handleModes"]["global"] = json!(true);
        assert!(e.rotation_needs_local());
        assert!(e.gizmo(e.picture.as_ref().unwrap()).is_none());
        e.toggle_handle(Command::HandleGlobal);
        let (Operation::Objects(args), _) = ops.try_recv().unwrap() else {
            panic!("unexpected operation")
        };
        assert_eq!(args["mode"], "global");
        assert_eq!(args["enabled"], false);
    }

    #[test]
    fn handle_shortcuts_do_not_mask_history_and_obey_scene_ownership() {
        for (raw, expected) in [
            ("z", Some(Command::HandleCenter)),
            ("x", Some(Command::HandleGlobal)),
            ("ctrl-z", Some(Command::Undo)),
            ("ctrl-shift-z", Some(Command::Redo)),
            ("ctrl-x", None),
        ] {
            assert_eq!(resolve(&gpui::Keystroke::parse(raw).unwrap()), expected);
        }
        let (mut e, ops) = handle_editor();
        e.panel = Panel::Inspector;
        assert!(!e.scene_handle_context(Tab::Home));
        e.panel = Panel::Scene;
        assert!(!e.scene_handle_context(Tab::Lighting));
        e.dock.scene_focus = true;
        assert!(e.scene_handle_context(Tab::Lighting));
        e.capture = true;
        assert!(!e.scene_handle_context(Tab::Lighting));
        e.toggle_handle(Command::HandleGlobal);
        e.capture = false;
        e.picture.as_mut().unwrap().capture = now().saturating_sub(501);
        e.toggle_handle(Command::HandleGlobal);
        assert!(ops.is_empty());
    }

    #[test]
    fn follow_is_confirmed_by_unity_and_never_retargets_another_selection_or_stream() {
        let (mut e, ops) = follow_editor();
        assert!(e.scene_handle_context(Tab::Home));
        assert_eq!(e.follow_state(), Some(false));
        e.toggle_follow();
        let (op, start) = ops.try_recv().unwrap();
        let Operation::Objects(args) = &op else {
            panic!("unexpected operation")
        };
        assert_eq!(
            args,
            &json!({"action":"frame","id":"A","revision":5,"follow":true,
            "stream":4,"followSession":"0123456789abcdef0123456789abcdef"})
        );
        assert_eq!(e.follow_state(), Some(false));
        assert!(!e.scene_handle_context(Tab::Home));
        let mut response = e.state.clone();
        response["cameraFollow"]["stream"] = json!(4);
        response["cameraFollow"]["target"] = json!("A");
        e.received(Reply::Result(op, Ok(response.clone()), start));
        assert_eq!(e.follow_state(), Some(true));
        for (key, value) in [
            ("target", json!("B")),
            ("stream", json!(5)),
            ("version", json!(2)),
            ("session", json!("invalid")),
            ("target", Value::Null),
        ] {
            e.state = response.clone();
            e.state["cameraFollow"][key] = value;
            e.toggle_follow();
            assert!(e.follow_state().is_none() && ops.is_empty());
        }
        e.state = response;
        e.toggle_follow();
        assert!(matches!(ops.try_recv().unwrap().0, Operation::Objects(v)
            if v["action"] == "frame" && v["follow"] == false && v["stream"] == 4));
    }

    #[test]
    fn a_queued_follow_status_cannot_restore_the_lock_after_a_reset() {
        let (mut e, _) = follow_editor();
        e.state["cameraFollow"]["stream"] = json!(4);
        e.state["cameraFollow"]["target"] = json!("A");
        e.state["cameraFollow"]["ack"] = json!(1);
        e.state["cameraFollow"]["checkedMs"] = json!(1);
        let mut delayed = e.state.clone();
        e.reset_camera();
        let (_, sent) = e.follow_motion.unwrap();
        e.received(Reply::Poll(delayed.clone()));
        assert_eq!(e.follow_state(), None);
        delayed["cameraFollow"]["checkedMs"] = json!(sent + 301);
        e.received(Reply::Poll(delayed.clone()));
        assert_eq!(e.follow_state(), Some(true));
        delayed["cameraFollow"]["checkedMs"] = json!(sent);
        delayed["cameraFollow"]["ack"] = json!(sent);
        delayed["cameraFollow"]["stream"] = json!(-1);
        delayed["cameraFollow"]["target"] = json!("");
        e.received(Reply::Poll(delayed));
        assert_eq!(e.follow_state(), Some(false));
    }

    #[test]
    fn follow_cannot_escape_scene_or_fall_back_to_an_ordinary_frame() {
        let (mut e, ops) = follow_editor();
        assert!(!e.scene_handle_context(Tab::Lighting));
        e.dock.select_scene();
        assert!(e.scene_handle_context(Tab::Lighting));
        for panel in [
            Panel::Project,
            Panel::Console,
            Panel::Game,
            Panel::Inspector,
            Panel::Hierarchy,
        ] {
            e.panel = panel;
            assert!(!e.scene_handle_context(Tab::Home));
        }
        e.panel = Panel::Scene;
        e.state["cameraFollow"]["stream"] = json!(4);
        e.state["cameraFollow"]["target"] = json!("A");
        assert_eq!(e.follow_state(), Some(true));
        e.reset_camera();
        assert!(e.follow_state().is_none());
        e.toggle_follow();
        assert!(!e.busy && ops.is_empty());
        e.state["cameraFollow"] = Value::Null;
        e.toggle_follow();
        assert!(!e.busy && ops.is_empty());
        let (mut e, ops) = follow_editor();
        e.picture.as_mut().unwrap().capture = now().saturating_sub(501);
        e.toggle_follow();
        assert!(!e.busy && ops.is_empty());
        e.picture.as_mut().unwrap().capture = now();
        e.state["playing"] = json!(true);
        e.toggle_follow();
        assert!(!e.busy && ops.is_empty());
    }

    fn right_look(e: &mut Editor) {
        let right = gpui::MouseDownEvent {
            button: gpui::MouseButton::Right,
            position: gpui::point(gpui::px(10.), gpui::px(10.)),
            click_count: 1,
            first_mouse: false,
            modifiers: Default::default(),
        };
        assert!(e.start_camera(4, &right, (0.5, 0.5)));
        assert_eq!(e.fly_axes(), Some(0));
    }

    #[test]
    fn shift_alone_updates_held_flight_and_queued_axes_without_a_mouse_event() {
        let (mut e, _) = follow_editor();
        assert!(!e.fly_boost(true));
        right_look(&mut e);
        assert!(e.fly_key("w", true, false, false));
        for (shift, axes) in [(true, 65), (false, 1)] {
            assert!(e.fly_boost(shift));
            assert!(!e.fly_boost(shift));
            assert_eq!(e.fly_axes(), Some(axes));
            assert_eq!(e.activity.motion.take(4, now()).unwrap().fly, axes);
            e.fly_tick();
        }
        assert!(e.fly_key("w", false, false, false));
        assert_eq!(e.fly_axes(), Some(0));
        assert!(e.activity.motion.take(4, now()).is_none());
        assert!(e.fly_boost(true));
        e.fly_tick();
        assert!(e.activity.motion.take(4, now()).is_none());
    }

    #[test]
    fn focus_loss_clears_flight_and_reacquiring_rmb_needs_a_new_press() {
        let (mut e, _) = follow_editor();
        right_look(&mut e);
        assert!(e.fly_key("w", true, false, false));
        assert!(e.fly_key("d", true, true, false));
        assert_eq!(e.fly_axes(), Some(73));
        e.release_movement();
        assert!(!e.fly_boost(true));
        assert_eq!(e.fly_axes(), None);
        e.fly_tick();
        assert!(e.activity.motion.take(4, now()).is_none());
        right_look(&mut e);
        for key in ["w", "a", "s", "d", "q", "e"] {
            assert!(e.fly_key(key, true, true, true));
        }
        assert_eq!(e.fly_axes(), Some(0));
        e.fly_tick();
        assert!(e.activity.motion.take(4, now()).is_none());
        assert!(e.fly_key("w", false, false, false));
        assert!(e.fly_key("w", true, false, false));
        assert!(e.fly_key("w", true, true, true));
        assert_eq!(e.fly_axes(), Some(1));
        assert_eq!(e.activity.motion.take(4, now()).unwrap().fly, 1);
    }

    #[test]
    fn captured_game_rejects_repeats_after_focus_loss_or_new_capture() {
        let mut e = Editor { mode: Mode::Playtest, capture: true, ..Default::default() };
        assert!(e.press_game_key(&gpui::Keystroke::parse("w").unwrap(), false));
        assert!(!e.press_game_key(&gpui::Keystroke::parse("w").unwrap(), true));
        assert!(e.press_game_key(&gpui::Keystroke::parse("d").unwrap(), false));
        assert_eq!(e.keys.load(Ordering::Acquire) & 15, 9);
        e.release_movement();
        assert!(!e.press_game_key(&gpui::Keystroke::parse("w").unwrap(), false));
        assert_eq!(e.keys.load(Ordering::Acquire), 64);
        e.capture = true;
        for key in ["w", "a", "s", "d"] {
            assert!(!e.press_game_key(&gpui::Keystroke::parse(key).unwrap(), true));
        }
        assert_eq!(e.keys.load(Ordering::Acquire), 64);
        assert!(e.press_game_key(&gpui::Keystroke::parse("w").unwrap(), false));
        assert_eq!(e.keys.load(Ordering::Acquire), 65);
    }

    #[test]
    fn captured_game_does_not_turn_suppressed_chords_into_wasd() {
        let mut e = Editor { mode: Mode::Playtest, capture: true, ..Default::default() };
        e.keys.store(192, Ordering::Release);
        for (key, bit) in [("w", 1), ("a", 2), ("s", 4), ("d", 8)] {
            let mut stroke = gpui::Keystroke::parse(key).unwrap();
            for mask in 1..16 {
                stroke.modifiers.control = mask & 1 != 0;
                stroke.modifiers.platform = mask & 2 != 0;
                stroke.modifiers.alt = mask & 4 != 0;
                stroke.modifiers.function = mask & 8 != 0;
                for shift in [false, true] {
                    stroke.modifiers.shift = shift;
                    assert!(!e.press_game_key(&stroke, false));
                    assert!(!e.press_game_key(&stroke, true));
                    assert_eq!(e.keys.load(Ordering::Acquire), 192);
                }
            }
            stroke.modifiers = gpui::Modifiers { shift: true, ..Default::default() };
            assert!(e.press_game_key(&stroke, false));
            assert_eq!(e.keys.load(Ordering::Acquire), 192 | bit);
            stroke.modifiers.control = true;
            assert!(!e.press_game_key(&stroke, false));
            assert_eq!(e.release_game_key(&stroke), Some(true));
            assert_eq!(e.release_game_key(&stroke), Some(false));
            assert_eq!(e.keys.load(Ordering::Acquire), 192);
            assert!(game_transport(&stroke, Some(Command::Step)));
            assert!(!game_transport(&stroke, Some(Command::Save)));
        }
    }

    #[test]
    fn captured_game_keeps_physical_movement_after_remapping() {
        for key in ["w", "a", "s", "d", "shift-w"] {
            assert!(!game_transport(&gpui::Keystroke::parse(key).unwrap(), Some(Command::Play)));
        }
        assert!(game_transport(&gpui::Keystroke::parse("ctrl-p").unwrap(), Some(Command::Play)));
        assert!(!game_transport(&gpui::Keystroke::parse("ctrl-z").unwrap(), Some(Command::Undo)));
    }

    #[test]
    fn distinct_history_transport_and_tools() {
        for (cmd, _, chord) in REGISTRY.iter().filter(|e| !e.2.is_empty()) {
            assert_eq!(
                resolve(&gpui::Keystroke::parse(chord).unwrap()),
                Some(*cmd),
                "{chord}"
            );
        }
        assert_eq!(
            resolve(&gpui::Keystroke::parse("ctrl-y").unwrap()),
            if cfg!(target_os = "macos") {
                None
            } else {
                Some(Command::Redo)
            }
        );
        assert_eq!(
            resolve(&gpui::Keystroke::parse("ctrl-shift-p").unwrap()),
            Some(Command::Pause)
        );
        assert_eq!(
            resolve(&gpui::Keystroke::parse("ctrl-shift-s").unwrap()),
            Some(Command::SaveAs)
        );
    }
}

#[test]
fn save_as_never_routes_to_another_project_or_ambiguous_lab() {
    let first = Some(std::path::Path::new("project-a"));
    let second = Some(std::path::Path::new("project-b"));
    assert!(attached_project(first, None, first));
    assert!(attached_project(None, first, first));
    assert!(!attached_project(first, None, second));
    assert!(!attached_project(first, second, first));
    assert!(!attached_project(None, None, None));
    assert!(!attached_project(first, None, None));
}
