//! Native GPUI dispatch in the marked lab only. These events stay in this
//! window. The harness never injects a key into macOS or the user's Editor.
use super::*;
pub(super) mod fallback;
mod save_as;
mod home;
pub(super) mod journal_root;
mod documents;
mod follow;
mod handles;
pub(super) mod foreground;
mod fly_guards;
mod game_chords;
pub(super) mod snap_guards;
#[cfg(target_os = "macos")]
mod open_editor;
mod alignment;
mod music_sources;
use super::playtest::evidence::replay as frame_review;
use gpui::{AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

pub(super) fn bake_review() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("lighting-bake")
}

pub(super) fn music_navigation() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("music-navigation")
}

impl StudioApp {
    pub(in crate::app) fn offline_lab_window(&self, root: &std::path::Path) -> Option<gpui::AnyWindowHandle> {
        let e=&self.editor;
        (e.lab.as_deref()==Some(root) && !e.connected && !e.busy && e.picture.is_none()
            && self.editor_visible() && self.editor_unobstructed()).then_some(e.windows.main?)
    }

    // The offline harness normally pins one lab root even as it swaps its two
    // Studios. This opt-in receipt replay must pass the real output-root check.
    pub(in crate::app) fn journal_lab_root(&mut self, previous: &std::path::Path) -> bool {
        let Some(owner) = self.backend.studio() else { return false; };
        let root = &owner.paths.root;
        if self.offline_lab_window(previous).is_none()
            || !self.workspace_ui.owns_draft(&owner)
            || !journal_root::accepts(lab().as_deref(), root, Some(&owner.paths.root))
        {return false;}
        self.editor.lab=Some(root.clone());
        true
    }

    pub(in crate::app) fn journal_lab_bound(&self, root: &std::path::Path) -> bool {
        let e = &self.editor;
        e.lab.as_deref() == Some(root)
            && e.link.as_ref().is_some_and(|link| link.root == root)
            && e.journal.belongs_to(e.lab.as_deref(), self.backend.studio().as_ref())
    }

    pub(in crate::app) fn lighting_lab_window(&self) -> Option<(gpui::AnyWindowHandle, bool)> {
        let lab = self.editor.lab.as_ref()?;
        if self.backend.studio().is_some() || self.editor.connected
            || !lab.join(".mags-disposable").is_file() || lab.join("ProjectSettings").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1") {
            return None;
        }
        Some((self.editor.windows.main?, self.editor.cached.is_some()))
    }

    pub(in crate::app) fn sun_lab_window(&self, root: &std::path::Path, epoch: &str, sun: &str) -> Option<gpui::AnyWindowHandle> {
        let e = &self.editor;
        (e.lab.as_deref() == Some(root) && self.tab == Tab::Lighting
            && self.editor_visible() && self.editor_unobstructed()
            && e.connected && e.modern && !e.busy && e.picture.is_none()
            && e.state["activeScene"] == "Assets/North Pier.unity" && e.state["epoch"] == epoch
            && e.state["selection"]["id"] == sun && e.state["selection"]["name"] == "Evening sun"
            && e.state["playing"] == false && e.link.as_ref().is_some_and(|link| link.root == root))
            .then_some(e.windows.main?)
    }

    pub(in crate::app) fn camera_read_lab_window(&self, root: &std::path::Path) -> Option<gpui::AnyWindowHandle> {
        let e = &self.editor;
        (e.lab.as_deref() == Some(root) && self.tab == Tab::Cutscenes
            && self.editor_visible() && self.editor_unobstructed()
            && e.connected && e.modern && !e.busy && e.picture.is_none()
            && e.state["activeScene"] == "Assets/MagsCameraImport.unity"
            && e.state["dirty"] == false && e.state["playing"] == false
            && e.link.as_ref().is_some_and(|link| link.root == root))
            .then_some(e.windows.main?)
    }

    pub(in crate::app) fn animator_lab_window(&self, root: &std::path::Path) -> Option<gpui::AnyWindowHandle> {
        let e = &self.editor;
        (e.lab.as_deref() == Some(root) && self.tab == Tab::Cutscenes
            && self.editor_visible() && self.editor_unobstructed()
            && e.connected == std::env::var_os("MAGS_ANIMATOR_ATTACHED").is_some()
            && (!e.connected || (e.modern && e.state["activeScene"] == "Assets/MagsActorFixture/Beacon.unity"
                && e.state["dirty"] == false && e.state["playing"] == false))
            && !e.busy && e.picture.is_none()
            && e.link.as_ref().is_some_and(|link| link.root == root))
            .then_some(e.windows.main?)
    }

    pub(in crate::app) fn music_navigation_lab_window(&self) -> Option<gpui::AnyWindowHandle> {
        let e = &self.editor;
        let root = e.lab.as_ref()?;
        (music_navigation() && self.backend.studio().is_none()
            && self.editor_visible() && self.editor_unobstructed()
            && !e.connected && !e.capture && e.camera_drag.is_none() && e.drag.is_none()
            && e.peer.is_none() && e.link.as_ref().is_some_and(|l| l.root == *root && l.send.is_closed())
            && root.canonicalize().ok().as_ref() == Some(root)
            && root.file_name().is_some_and(|name| name == "Lab")
            && [".mags-music-navigation", ".mags-disposable"].iter().all(|name|
                root.join(name).symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == 0))
            && ["ProjectSettings", "Packages", "Library", ".git"].iter().all(|name|
                root.join(name).symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
            && studio_core::config::studio_config_dir()
                == Some(root.parent()?.join("preferences/gamedev-studio")))
            .then_some(e.windows.main?)
    }

    pub(super) fn check_inputs(&mut self, cx: &mut Context<Self>) {
        if self.editor.lab.is_none() || std::env::var_os("MAGS_CHECK_INPUT").is_none() {
            return;
        }
        // Use the same GPUI layout and paint path as --check-ui when the
        // display link is suspended. This is opt-in for marked input labs only.
        if std::env::var("MAGS_CHECK_DRAW").as_deref() == Ok("1") && self.backend.studio().is_none()
            && self.editor.lab.as_ref().is_some_and(|lab|lab.join(".mags-disposable").is_file()) {
            self._tasks.push(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let Ok(handle) = this.update(cx, |app, _| app.editor.windows.main) else {break};
                if let Some(handle) = handle {
                    if cx.update_window(handle, |_, window, app| {
                        window.refresh();
                        window.draw(app).clear(app);
                    }).is_err(){ break; }
                }
            }));
        }
        #[cfg(target_os = "macos")]
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("preview-windows") {
            self.check_preview_windows(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("group-boolean") {
            self.check_group_boolean(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("group-components") {
            self.check_component_comparison(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("tool-drag") {
            self.check_tool_drag(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("thread-switch") {
            self.check_thread_switch(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("context-pins") {
            self.check_home_pins(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workflow-tasks") {
            self.check_workflow_tasks(cx);
            return;
        }
        if playtest::qa::replay::enabled() {
            self.check_playtest_qa(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("scene-still") {
            self.check_scene_still(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("connection-history") {
            self.check_connection_history(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("scene-documents") {
            self.check_scene_documents(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("foreground-menu") {
            self.check_foreground_menu(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("align") {
            self.check_alignment(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum") {
            self.check_enum_picker(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("components") {
            self.check_components(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("snap-guards") {
            self.check_snap_guards(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("fly-guards") {
            self.check_fly_guards(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("handles") {
            self.check_handles(cx);
            return;
        }
        #[cfg(target_os = "macos")]
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("open-unity") {
            self.check_open_editor(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("follow") {
            self.check_follow(cx);
            return;
        }
        #[cfg(target_os = "macos")]
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("local-player-build") {
            self.check_local_player_build(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("run-last") {
            self.check_run_last(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-log") {
            self.check_build_log(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-settings") {
            self.check_build_settings(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-order") {
            self.check_order(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-picker") {
            self.check_build_picker(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("hierarchy-view") {
            self.check_hierarchy_view(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("hierarchy-selection") {
            self.check_group_selection(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("hierarchy-delete") {
            self.check_delete_review(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("hierarchy-rename") {
            self.check_object_rename(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("review-save") {
            self.check_save_point(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-recheck") {
            self.check_merge_replay(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("favorite-tools") {
            self.check_tool_favorites(cx);
            return;
        }
        if bake_review() {
            self.check_bake_panel(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("lighting-sun") {
            self.check_sun_panel(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("lighting-trial") {
            self.check_light_trial(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("story-camera-read") {
            self.check_story_camera_read(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("story-animator") {
            self.check_story_animator(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("story-scrub") {
            self.check_story_scrub(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("forge-variants") {
            self.check_variants(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-preview") {
            self.check_patch_sample(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("asset-move-offline") {
            self.check_offline_move(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("asset-move") {
            self.check_asset_move(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("project-selection") {
            self.check_project_selection(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("asset-dock") {
            self.check_asset_dock(cx);
            return;
        }
        if matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("lfs-fetch" | "project-lfs")) {
            self.check_lfs_transfer(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("layout-library") {
            self.check_layout_library(cx);
            return;
        }
        if matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("conflict-review" | "conflict-recovery")) {
            self.check_conflict_review(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workspace-sections") {
            self.check_workspace_sections(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workspace") {
            self.check_repository(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("flight") {
            self.check_flight(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("sweep") {
            self.check_sweep(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("keyboard-guards") {
            self.check_keyboard_guards(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("keyboard-acceptance") {
            self.check_keyboard_acceptance(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("shortcut-profile") {
            self.check_shortcut_profile(cx);
            return;
        }
        if music_navigation() {
            self.check_music_navigation(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("music-sources") {
            self.check_music_sources(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("music")
            && self.backend.studio().is_none()
        {
            self.check_music_keys(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("save-as") {
            self.check_save_as(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("materials") {
            self.check_materials(cx);
            return;
        }
        if matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("vfx-preview" | "vfx-dock")) {
            self.check_vfx_preview(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("direct-shader") {
            self.check_direct_shader(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("shader-status") {
            self.check_shader_status(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("thumb") {
            self.check_thumbnail(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("repeat") {
            self.check_repeat(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("outputs") {
            self.check_outputs(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("floating") {
            self.check_floating(cx);
            return;
        }
        self._tasks.push(cx.spawn(async move |this,cx|{
            let mut index=0;
            let mut start=Instant::now();
            let build_keys=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("build-keys");
            let preflight=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("build-profiles");
            if preflight && !this.update(cx,|app,_|app.backend.studio().is_none()
                && app.editor.lab.as_ref().is_some_and(|lab|lab.join(".mags-profile-fixture").is_file()
                    && !lab.join("ProjectSettings").exists())
                && std::env::var("MAGS_DISABLE_STREAM").as_deref()==Ok("1")).unwrap_or(false) {
                cx.update(|app|app.quit());return;
            }
            let play=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("play");
            let frames=play && frame_review::enabled();
            let chords=play && std::env::var_os("MAGS_GAME_CHORDS").is_some();
            if chords && (!frames || std::env::var_os("MAGS_GAME_CHORDS") != std::env::var_os("MAGS_PLAYTEST_FRAMES")) {
                println!("MAGS_INPUT_GUARD Game chord owner");
                cx.update(|app|app.quit());return;
            }
            let text=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("text");
            let panels=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("panels");
            let legacy=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("legacy");
            let observe_menu=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("observe-menu");
            let native_menu=observe_menu || std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("unity-menu");
            let picking=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("pick");
            let clipboard=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("clipboard");
            let fly=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("fly");
            let camera=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("camera");
            let dock=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("dock");
            let routes=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("routes");
            let groups=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("hierarchy-groups");
            if groups && !this.update(cx,|app,_|app.backend.studio().is_none()
                && app.editor.lab.as_ref().is_some_and(|lab| lab.join(".mags-hierarchy-fixture").is_file()
                    && !lab.join("ProjectSettings").exists())
                && std::env::var("MAGS_DISABLE_STREAM").as_deref()==Ok("1")).unwrap_or(false) {
                cx.update(|app|app.quit());return;
            }
            let hierarchy=groups || std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("hierarchy");
            let lower=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("lower");
            let timing=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("timing");
            let child=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("child");
            let steps:&[&str]=if preflight {
                &["ctrl-1","ctrl-shift-b","target-android","target-check-player","target-build-issue",
                    "target-build-signing","target-webgl","target-check-player","target-build-issue",
                    "target-build-prev","target-build-next","target-build-summary","target-ios",
                    "target-check-player","target-build-scenes","target-linux64","target-check-player",
                    "target-windows64","target-check-player","target-macos","target-check-player",
                    "target-build-scenes","ctrl-1","finish"]
            }else if build_keys {
                &["ctrl-1","ctrl-b","target-windows64","target-android","target-ios","target-webgl",
                    "target-linux64","target-macos","ctrl-1","cmd-b","cmd-1","ctrl-shift-u","cmd-shift-u","f5",
                    "prompt","cmd-b","ctrl-b","cmd-shift-u","f5","finish"]
            }else if fly {
                &["ctrl-1","alt-pan-view","dolly-view","fly-down","w","r","t","y","shift-d","up","release-d",
                  "a","release-a","s","release-s","q","release-q","e","release-e","zoom-view",
                  "w","fly-up","wait","up","fly-down","w","escape","fly-up","up",
                  "fly-down","w","prompt","fly-up","up","ctrl-1","finish"]
            }else if camera {
                &["ctrl-1","orbit-view","pan-view","zoom-view","home-view",
                  "orbit-view","pan-view","zoom-view","home-view",
                  "orbit-view","pan-view","zoom-view","home-view",
                  "orbit-view","pan-view","zoom-view","home-view",
                  "orbit-view","pan-view","zoom-view","home-view",
                  "orbit-view","pan-view","zoom-view","home-view",
                  "browse-tools","world","lighting","orbit-view","pan-view","zoom-view","ctrl-1","home-view","finish"]
            }else if dock {
                &["ctrl-1","browse-tools","world","lighting","wait","pick-left","pick-right","e","f","wait","dock-tree","dock-tools","dock-resize","dock-below","wait","dock-beside","dock-expand","wait","dock-restore","ctrl-1","finish"]
            }else if child {
                &["ctrl-1","select","ctrl-shift-n","undo-child","select","cmd-shift-n","undo-child",
                  "select","ctrl-5","cmd-shift-n","ctrl-3","ctrl-shift-n","cmd-shift-n","ctrl-1","finish"]
            }else if timing {
                &["ctrl-1","ctrl-6","left","right","right","left","space","wait","space","right","jump-shot","left","ctrl-k","space","escape","ctrl-1","space","finish"]
            }else if lower {
                &["ctrl-1","ctrl-5","ctrl-f","filter-lantern","next-row","prev-row","enter","wait","escape","escape","ctrl-shift-c","cmd-f","filter-errors","enter","wait","escape","ctrl-1","finish"]
            }else if groups {
                &["ctrl-1","target-group-one","target-group-next","ctrl-f","filter-qualified","next-row",
                    "enter","target-group-one","target-locate","target-parent","left","left","left","right",
                    "right","right","right","next-row","cmd-f","filter-lantern","escape","ctrl-5",
                    "target-search-tree","escape","finish"]
            }else if hierarchy {
                &["ctrl-1","select","left","next-row","prev-row","right","right","left","ctrl-f","filter-lantern","next-row","enter","cmd-f","filter-lantern","escape","ctrl-5","ctrl-f","escape","ctrl-4","select","double-click","wait","finish"]
            } else if routes {
                &["ctrl-1","browse-tools","world","lighting","ctrl-k","tool-query","enter","wait","ctrl-1","finish"]
            } else if clipboard {
                &["ctrl-1","select","ctrl-c","ctrl-v","undo-duplicate","select","cmd-c","cmd-v","undo-duplicate","ctrl-5","ctrl-v","ctrl-1","finish"]
            } else if picking {
                &["ctrl-1","pick-left","pick-right","rotate","ctrl-z","ctrl-0","wait","ctrl-1","finish"]
            } else if legacy {
                &["ctrl-1","select","ctrl-z","ctrl-s","still-click","wait","ctrl-shift-c","finish"]
            } else if panels {
                &["ctrl-1","select","next-row","prev-row","f","wait","ctrl-d","undo-duplicate","select","snap","undo-snap","ctrl-s","ctrl-4","ctrl-3","shift-space","shift-space","ctrl-5","ctrl-tab","ctrl-shift-tab","ctrl-1","ctrl-shift-p","ctrl-k","escape","cmd-k","escape","ctrl-6","ctrl-7","ctrl-0","ctrl-shift-b","ctrl-1","finish"]
            } else if text {
                &["prompt","q","w","e","r","t","y","shift-enter","compose","ctrl-z","ctrl-shift-z","cmd-a","delete","cmd-z","cmd-shift-z","ctrl-z","left","shift-left","z","ctrl-shift-z","finish"]
            } else if play {
                &["ctrl-1","select","ctrl-2","ctrl-p","activate","letterbox","capture","down","up","escape","wait","event-row","ctrl-shift-p","ctrl-alt-p","ctrl-shift-p","ctrl-p","finish"]
            } else if native_menu {
                &["activate","select","scene","e","rotate","menu-undo","menu-redo","ctrl-s","finish"]
            } else if matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(),Ok("edit"|"1")) { &["select","scene","w","e","r","t","y","q","e","cancel","rotate","ctrl-z","ctrl-shift-z","cmd-z","cmd-shift-z","ctrl-z","ctrl-shift-c","tests","finish"] } else {println!("MAGS_INPUT_GUARD unknown input sequence");cx.update(|app|app.quit());return};
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if start.elapsed()>Duration::from_secs(40){println!("MAGS_INPUT_TIMEOUT {index}");cx.update(|app|app.quit());break}
                let ready=this.update(cx,|app,_|{
                    let e=&app.editor;
                    e.connected && (e.modern!=legacy) && !e.busy && e.drag.is_none() && !e.rows.is_empty()
                }).unwrap_or(false);
                if !ready || start.elapsed()<Duration::from_millis(650){continue}
                let step=steps[index];
                if frames && !this.update(cx, |app,_| frame_review::owner(app)).unwrap_or(false) {
                    println!("MAGS_INPUT_GUARD Playtest frame lab identity");
                    cx.update(|app|app.quit());
                    break;
                }
                if frames && step=="ctrl-shift-p" && this.update(cx,|app,_|app.editor.state["paused"]==true).unwrap_or(false) {
                    frame_review::paused(&this,cx).await;
                    if !this.update(cx,|app,_|frame_review::owner(app) && app.editor.state["playing"]==true
                        && app.editor.state["paused"]==true && !app.editor.busy).unwrap_or(false) {
                        println!("MAGS_INPUT_GUARD changed during Pause");
                        cx.update(|app|app.quit());
                        break;
                    }
                }
                if preflight && step!="target-macos" && this.update(cx,|app,_|app.editor.profile_pending()).unwrap_or(true) {continue;}
                if matches!(step,"capture"|"letterbox") && !this.update(cx,|app,_|{
                    let e=&app.editor;
                    if !e.game_ready(){println!("MAGS_WAIT playing={} age={:?} available={:?}",e.state["playing"],e.game.as_ref().map(|f|now().saturating_sub(f.capture)),e.game.as_ref().map(|f|f.input));}
                    e.game_ready()
                }).unwrap_or(false) {continue}
                if step=="up" && start.elapsed()<Duration::from_millis(1750){continue}
                if step=="wait" && start.elapsed()<Duration::from_secs(3){continue}
                if native_menu && !this.update(cx, |app, _| {
                    let e=&app.editor;
                    let Some(lab)=e.lab.as_ref() else { return false };
                    if !lab.join(".mags-disposable").is_file() || !lab.join("Assets/Editor/ReviewEvidence.cs").is_file()
                        || e.state["playing"]!=false || e.state["activeScene"]!="Assets/North Pier.unity"
                        || e.rows.len()<=3 || e.rows[3]["name"]!="Pier Lantern" { return false; }
                    let (angle,dirty)=match step {
                        "activate"|"select"=>return e.state["dirty"]==false,
                        "menu-undo"|"ctrl-s"=>(25.0,true),
                        "finish"=>(25.0,false),
                        _=>(0.0,false),
                    };
                    let obj=&e.state["selection"];
                    if obj["id"]!=e.rows[3]["id"] || obj["prefab"]!=true || e.state["dirty"]!=dirty
                        || !obj["rotation"][1].as_f64().is_some_and(|v|(v-angle).abs()<0.01){return false;}
                    println!("MAGS_MENU {}",json!({"step":step,"id":obj["id"],"angle":obj["rotation"][1],
                        "dirty":e.state["dirty"],"revision":e.state["revision"]}));
                    true
                }).unwrap_or(false){ continue; }
                let info=this.update(cx,|app,cx|{
                    if text { println!("MAGS_TEXT before={step} value={:?} tool={}",app.prompt.read(cx).text,app.editor.tool); }
                    let e=&app.editor;
                    if preflight {e.trace_profile(step,app.tab);}
                    if build_keys && !step.starts_with("target-") {
                        println!("MAGS_BUILD_KEYS before={step} tab={:?} clean={} blocked={}",
                            app.tab,e.state["dirty"]==false,e.message=="Unavailable in this context");
                    }
                    if legacy {println!("MAGS_LEGACY step={step} rows={} modern={} still={} dirty={}",e.rows.len(),e.modern,e.still.is_some(),e.state["dirty"]);}
                    if timing {println!("MAGS_TIMING before={step} tab={:?} state={:?} palette={} dirty={} unityPlay={}",app.tab,app.storyboard_position(),app.palette_open,e.state["dirty"],e.state["playing"]);}
                    if lower {println!("MAGS_LOWER step={step} tab={:?} panel={:?} searching={} count={} thumbnail={} project={:?} detail={} dirty={}",app.tab,e.panel,e.search.field.is_some(),e.lower_matches().len(),e.outputs.has_unity_thumbnail(),e.outputs.selected_project_file(),e.search.has_detail(),e.state["dirty"]);}
                    if groups {e.tree.trace_groups(step,&e.state["selection"]);}
                    if hierarchy {
                        let selected=e.rows.iter().position(|r|r["id"]==e.state["selection"]["id"]);
                        println!("MAGS_HIERARCHY before={step} selected={selected:?} panel={:?} filtering={} clean={} query_len={}",
                            e.panel,e.tree.search.is_some(),e.state["dirty"]==false,
                            e.tree.search.as_ref().map_or(0,|q|q.read(cx).text.len()));
                    }
                    if fly {
                        println!("MAGS_FLY_TEST before={step} tab={:?} drag={} tool={} dirty={} game={} ack={}",app.tab,e.camera_drag.is_some(),e.tool,e.state["dirty"],e.state["playing"],e.picture.as_ref().and_then(|p|p.camera_ack).unwrap_or_default());
                    }
                    if camera {
                        println!("MAGS_CAMERA_TEST before={step} tab={:?} dirty={} game={} selection={} enabled={}",app.tab,e.state["dirty"],e.state["playing"],e.state["selection"]["id"]==e.rows[3]["id"],e.picture.as_ref().is_some_and(|p|e.navigable(p.stream)));
                    }
                    if dock {
                        let r=e.layouts.tools[e.mode as usize];
                        let b=e.camera_bounds.get();
                        println!("MAGS_DOCK_TEST before={step} tab={:?} panel={:?} scene_focus={} tree={} selected={} dirty={} tool={} width={} below={} expanded={} seq={}",app.tab,e.panel,e.dock.scene_focus,e.dock.tree,e.state["selection"]["id"]==e.rows[3]["id"],e.state["dirty"],e.tool,b.map(|v|f32::from(v.size.width)).unwrap_or_default(),r.below,e.dock.expanded,e.picture.as_ref().map(|p|p.seq).unwrap_or_default());
                    }
                    if routes {println!("MAGS_TOOL before={step} tab={:?} family={:?} palette={} text={:?} modified={} detail={:?}",app.tab,e.open_family,app.palette_open,app.palette_input.read(cx).text,e.state["dirty"],e.tool_detail);}
                    if panels || clipboard || child {println!("MAGS_PANEL step={step} tab={:?} panel={:?} max={} palette={} selected={} rows={} dirty={} y={}",app.tab,e.panel,e.maximized,app.palette_open,e.state["selection"]["name"],e.rows.len(),e.state["dirty"],e.state["selection"]["rotation"][1]);}
                    if play { println!("MAGS_JOURNAL step={step} events={} browsing={} detail={}",e.journal.len(),e.journal.browsing,e.journal.has_detail()); println!("MAGS_GAME step={step} playing={} paused={} capture={} game={:?}",e.state["playing"],e.state["paused"],e.capture,e.game.as_ref().map(|f|f.seq)); }
                    println!("MAGS_INPUT before={step} tool={} panel={:?} y={} x={} dirty={} status={}",e.tool,e.panel,e.state["selection"]["rotation"][1],e.state["selection"]["position"][0],e.state["dirty"],e.message);
                    (e.rows.iter().position(|r|r["name"]=="Pier Lantern"),e.state["activeScene"]=="Assets/North Pier.unity")
                }).unwrap();
                if frames && step=="finish" {
                    frame_review::run(&this, cx, true).await;
                }
                if step=="finish" || !info.1 || info.0!=Some(3) {cx.update(|app|app.quit());break}
                if child && matches!(step, "ctrl-shift-n"|"cmd-shift-n") && !this.update(cx,|app,_|{
                    let e=&app.editor;
                    e.rows.len()==47 && e.state["dirty"]==false && e.state["selection"]["id"]==e.rows[3]["id"] && e.state["playing"]==false
                }).unwrap_or(false) {
                    println!("MAGS_INPUT_GUARD unexpected parent");cx.update(|app|app.quit());break
                }
                if (panels || clipboard || child) && matches!(step,"select"|"ctrl-s"|"snap") && !this.update(cx,|app,_|{
                    let e=&app.editor;
                    e.rows.len()==47 && e.state["dirty"]==false
                }).unwrap_or(false) {
                    println!("MAGS_INPUT_GUARD unexpected scene state before {step}");
                    cx.update(|app|app.quit());break
                }
                if (panels || clipboard || child) && step.starts_with("undo-") {
                    let safe=this.update(cx, |app,_|{
                        let e=&app.editor;
                        e.state["dirty"]==true && (if step=="undo-child" {
                            e.rows.len()==48 && e.state["selection"]["name"]=="GameObject" && e.state["selection"]["parent"]==e.rows[3]["id"]
                        }else if step=="undo-duplicate" {
                            e.state["selection"]["name"].as_str().is_some_and(|name| name.starts_with("Pier Lantern ("))
                        } else {
                            e.state["selection"]["name"]=="Pier Lantern" && e.state["selection"]["rotation"][1].as_f64().is_some_and(|n| n>0.)
                        })
                    }).unwrap_or(false);
                    if !safe {println!("MAGS_INPUT_GUARD {step}");cx.update(|app|app.quit());break}
                }
                let profile=step.strip_prefix("target-").and_then(|id|{
                    this.update(cx,|app,_|app.editor.lab_targets.borrow().get(id).copied()).ok().flatten()
                });
                let track=if play && step=="event-row" {
                    this.update(cx,|app,_|app.editor.journal.track.get()).unwrap_or(None)
                } else {None};
                let bounds=this.update(cx,|app,_|app.editor.camera_bounds.get()).unwrap_or(None);
                if (step.starts_with("pick-") || step.ends_with("-view") || step.starts_with("fly-")) && bounds.is_none(){continue}
                if picking && matches!(step,"rotate"|"ctrl-z") {
                    let valid=this.update(cx,|app,_|{
                        let e=&app.editor;
                        let obj=&e.state["selection"];
                        obj["id"]==e.rows[3]["id"] && obj["position"][0].as_f64().is_some_and(|x|x>0.) &&
                            (if step=="rotate" {e.state["dirty"]==false} else {e.state["dirty"]==true && obj["rotation"][1]==25.0})
                    }).unwrap_or(false);
                    if !valid{println!("MAGS_INPUT_GUARD {step}");cx.update(|app|app.quit());break}
                }
                let prompt=this.update(cx, |app,_| if lower {app.editor.search.field.clone().unwrap_or_else(||app.prompt.clone())} else if routes {app.palette_input.clone()} else if hierarchy {app.editor.tree.search.clone().unwrap_or_else(||app.prompt.clone())} else {app.prompt.clone()}).unwrap();
                let handle=cx.update(|app|app.windows()[0]);
                if chords && step == "down" && !cx.update_window(handle,|_,w,cx| {
                    game_chords::check(&this,w,cx)
                }).unwrap_or(false) {
                    println!("MAGS_INPUT_GUARD Game chord capture changed");
                    cx.update(|app|app.quit());break
                }
                cx.update_window(handle,|_,w,cx|{
                    if native_menu {
                        println!("MAGS_ACTIVE {step} {}",w.is_window_active());
                        if observe_menu && matches!(step,"rotate"|"ctrl-s") { return; }
                    }
                    let at=|x,y|point(px(x),px(y));
                    let down=|x,y|PlatformInput::MouseDown(MouseDownEvent{button:MouseButton::Left,position:at(x,y),click_count:1,first_mouse:false,modifiers:Default::default()});
                    let up=|x,y|PlatformInput::MouseUp(MouseUpEvent{button:MouseButton::Left,position:at(x,y),click_count:1,modifiers:Default::default()});
                    let mov=|x,y,button|PlatformInput::MouseMove(MouseMoveEvent{position:at(x,y),pressed_button:button,modifiers:Default::default()});
                    match step {
                        "wait"|"menu-undo"|"menu-redo"=>{},
                        "dock-tree"|"dock-tools"|"dock-below"|"dock-beside"|"dock-expand"|"dock-restore"=>{
                            let (x,y)=match step {"dock-tree"=>(42.,52.),"dock-tools"=>(103.,52.),"dock-expand"=>(334.,52.),"dock-restore"=>(100.,52.),"dock-beside"=>(805.,376.),_=>(1082.,52.)};
                            w.dispatch_event(mov(x,y,None),cx);
                            w.dispatch_event(down(x,y),cx);
                            w.dispatch_event(up(x,y),cx);
                        }
                        "dock-resize"=>{
                            let b=bounds.unwrap();
                            let x=f32::from(b.origin.x+b.size.width)+2.;
                            w.dispatch_event(mov(x,190.,None),cx);
                            w.dispatch_event(down(x,190.),cx);
                            w.dispatch_event(mov(x+85.,190.,Some(MouseButton::Left)),cx);
                            w.dispatch_event(up(x+85.,190.),cx);
                        }
                        "fly-up"|"fly-down"|"alt-pan-view"|"dolly-view"=>{
                            let b=bounds.unwrap();
                            let x=f32::from(b.origin.x+b.size.width*0.5);
                            let y=f32::from(b.origin.y+b.size.height*0.5);
                            let button=if step=="alt-pan-view"{MouseButton::Left}else{MouseButton::Right};
                            let mut press=down(x,y);
                            let mut release=up(x+18.,y-4.);
                            if let PlatformInput::MouseDown(e)=&mut press{
                                e.button=button;
                                e.modifiers.alt=matches!(step,"alt-pan-view"|"dolly-view");
                                e.modifiers.platform=step=="alt-pan-view";
                            }
                            if let PlatformInput::MouseUp(e)=&mut release{e.button=button;}
                            if step!="fly-up" {
                                w.dispatch_event(mov(x,y,None),cx);
                                w.dispatch_event(press,cx);
                                w.dispatch_event(mov(x+18.,y-4.,Some(button)),cx);
                            }
                            if step!="fly-down"{w.dispatch_event(release,cx);}
                        }
                        "release-d"|"release-s"|"release-a"|"release-e"|"release-q"=>{
                            w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent{keystroke:Keystroke::parse(&step[8..]).unwrap()}),cx);
                        }
                        "orbit-view"|"pan-view"|"zoom-view"|"home-view"=>{
                            let b=bounds.unwrap();
                            let x=f32::from(b.origin.x+b.size.width*0.5);
                            let y=f32::from(b.origin.y+b.size.height*0.5);
                            if step=="zoom-view" {
                                w.dispatch_event(PlatformInput::Scroll(gpui::ScrollEvent{position:at(x,y),delta:gpui::ScrollDelta::Pixels(at(0.,38.)),..Default::default()}),cx);
                            }else if step=="home-view"{
                                w.dispatch_event(mov(402.,51.,None),cx);
                                w.dispatch_event(down(402.,51.),cx);
                                w.dispatch_event(up(402.,51.),cx);
                            }else{
                                let button=if step=="orbit-view"{MouseButton::Left}else{MouseButton::Middle};
                                let mut press=down(x,y);
                                let mut release=up(x+36.,y-12.);
                                if let PlatformInput::MouseDown(e)=&mut press{e.button=button;e.modifiers.alt=step=="orbit-view";}
                                if let PlatformInput::MouseUp(e)=&mut release{e.button=button;}
                                w.dispatch_event(mov(x,y,None),cx);
                                w.dispatch_event(press,cx);
                                w.dispatch_event(mov(x+36.,y-12.,Some(button)),cx);
                                w.dispatch_event(release,cx);
                            }
                        }
                        "jump-shot"=>{
                            w.dispatch_event(mov(1100.,477.,None),cx);
                            w.dispatch_event(down(1100.,477.),cx);
                            w.dispatch_event(up(1100.,477.),cx);
                        }
                        "double-click"=>{
                            let mut press=down(74.,183.);let mut release=up(74.,183.);
                            if let PlatformInput::MouseDown(e)=&mut press{e.click_count=2;}
                            if let PlatformInput::MouseUp(e)=&mut release{e.click_count=2;}
                            w.dispatch_event(mov(74.,183.,None),cx);
                            w.dispatch_event(press,cx);
                            w.dispatch_event(release,cx);
                        }
                        "filter-lantern"|"filter-errors"|"filter-qualified"=>{
                            use gpui::EntityInputHandler;
                            if prompt.read(cx).focus_handle().is_focused(w) {
                                prompt.update(cx,|p,cx|p.replace_text_in_range(None,if step=="filter-errors"{"error"}else if step=="filter-qualified"{"Wharf Lantern"}else{"Lantern"},w,cx));
                            }
                        }
                        "tool-query"=>{
                            use gpui::EntityInputHandler;
                            prompt.update(cx,|p,cx|p.replace_text_in_range(None,"material_generate",w,cx));
                        }
                        "browse-tools"|"world"|"lighting"=>{
                            let (x,y)=match step {"browse-tools"=>(99.,52.),"world"=>(68.,148.),_=>(70.,285.)};
                            w.dispatch_event(mov(x,y,None),cx);
                            w.dispatch_event(down(x,y),cx);
                            w.dispatch_event(up(x,y),cx);
                        }
                        "pick-left"|"pick-right"=>{
                            let b=bounds.unwrap();
                            let width=f32::from(b.size.width);
                            let height=f32::from(b.size.height);
                            let scale=(width/640.).min(height/360.);
                            let x=f32::from(b.origin.x)+width*0.5+scale*(if step=="pick-left"{-96.}else{55.});
                            let y=f32::from(b.origin.y)+height*0.5-16.*scale;
                            w.dispatch_event(mov(x,y,None),cx);
                            w.dispatch_event(down(x,y),cx);
                            w.dispatch_event(up(x,y),cx);
                        },
                        "compose"=>{
                            use gpui::EntityInputHandler;
                            prompt.update(cx,|p,cx|{
                                p.replace_and_mark_text_in_range(None,"su",Some(2..2),w,cx);
                                p.replace_and_mark_text_in_range(None,"水",Some(1..1),w,cx);
                                p.replace_text_in_range(None,"水🌱",w,cx);
                            });
                        },
                        "prompt"=>{let focus=prompt.read(cx).focus_handle();w.focus(&focus,cx);},
                        "activate"=>{cx.activate(true);w.activate_window();},
                        "down"=>{w.dispatch_keystroke(Keystroke::parse("w").unwrap(),cx);},
                        "up"=>{w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent{keystroke:Keystroke::parse("w").unwrap()}),cx);},
                        target if target.starts_with("target-")=>{
                            if let Some(b)=profile {
                                let x=f32::from(b.origin.x+b.size.width*0.5);
                                let y=f32::from(b.origin.y+b.size.height*0.5);
                                w.dispatch_event(mov(x,y,None),cx);
                                w.dispatch_event(down(x,y),cx);
                                println!("MAGS_PROFILE_PRESS {target} {x:.1} {y:.1}");
                            }
                        }
                        "event-row"=>{
                            if let Some(b)=track {
                                let x=f32::from(b.origin.x)+2.;
                                let y=f32::from(b.origin.y+b.size.height*0.5);
                                w.dispatch_event(mov(x,y,None),cx);
                                w.dispatch_event(down(x,y),cx);
                                w.dispatch_event(up(x,y),cx);
                            }
                        }
                        "capture"|"letterbox"|"select"|"tests"|"still-click"=>{
                            let (x,y)=if step=="select"{(74.,183.)}else if step=="capture"{(877.,246.)}else if step=="letterbox"{(877.,88.)}else if step=="still-click"{(777.,52.)}else{(823.,507.)};
                            w.dispatch_event(mov(x,y,None),cx);
                            w.dispatch_event(down(x,y),cx);
                            w.dispatch_event(up(x,y),cx);
                        }
                        "rotate"|"cancel"|"snap"=>{
                            w.dispatch_event(mov(1045.,210.,None),cx);
                            w.dispatch_event(down(1045.,210.),cx);
                            for i in 1..=50{
                                let mut event=mov(1045.+i as f32,210.,Some(MouseButton::Left));
                                if step=="snap" {if let PlatformInput::MouseMove(ev)=&mut event {ev.modifiers.control=true;}}
                                w.dispatch_event(event,cx);
                            }
                            if step=="cancel"{w.dispatch_keystroke(Keystroke::parse("escape").unwrap(),cx);}
                            w.dispatch_event(up(1095.,210.),cx);
                        }
                        _=>{w.dispatch_keystroke(Keystroke::parse(match step {"scene"=>"ctrl-1","prev-row"=>"up","next-row"=>"down","undo-duplicate"|"undo-snap"|"undo-child"=>"ctrl-z",_=>step}).unwrap(),cx);}
                    }
                }).unwrap();
                if (build_keys || groups || preflight) && step.starts_with("target-") {
                    // GPUI installs click handling across a pressed-state paint.
                    // Keep separate frames between press, release and observation.
                    if let Some(b)=profile {
                        cx.background_executor().timer(Duration::from_millis(120)).await;
                        cx.update_window(handle,|_,w,cx|{
                            let position=point(b.origin.x+b.size.width*0.5,b.origin.y+b.size.height*0.5);
                            w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{
                                button:MouseButton::Left,position,click_count:1,modifiers:Default::default()
                            }),cx);
                        }).unwrap();
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                    }
                    let actual=this.update(cx,|app,_|app.editor.previewed_build_target().map(|t|t.id())).ok().flatten();
                    println!("MAGS_PROFILE {step} {}",actual.unwrap_or("none"));
                }
                if play && step=="event-row" {
                    // Select the first event with a pointer, then inspect both
                    // directions with real GPUI keystrokes. Never replay a receipt.
                    for key in ["click","right","left","right"] {
                        if key!="click" {
                            cx.update_window(handle,|_,w,cx|{
                                w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);
                            }).unwrap();
                        }
                        let id=this.update(cx,|app,_|app.editor.journal.selected_id()).ok().flatten();
                        println!("MAGS_RULER {key} {}",id.unwrap_or(0));
                    }
                    if frames {
                        frame_review::run(&this, cx, false).await;
                    }
                }
                start=Instant::now();
                index+=1;
            }
        }));
    }
}

impl StudioApp {
    fn check_floating(&mut self, cx: &mut Context<Self>) {
        // Exercise the focused window, including the return to the main one.
        // Runs without a Unity installation when given an empty marked lab.
        self._tasks.push(cx.spawn(async move|this,cx|{
            for (key, expected) in [
                ("ctrl-4",1), ("ctrl-shift-d",1), ("resize",2), ("ctrl-3",2),
                ("ctrl-shift-d",2), ("ctrl-5",3), ("ctrl-shift-d",3), ("check",4),
                ("ctrl-4",4), ("ctrl-shift-d",4), ("ctrl-3",3), ("ctrl-shift-d",3),
                ("ctrl-5",2), ("ctrl-shift-d",2), ("ctrl-1",1), ("finish",1)
            ]{
                cx.background_executor().timer(Duration::from_millis(900)).await;
                let count=cx.update(|cx|cx.windows().len());
                let (panel,prefs,active)=this.update(cx,|s,_|{
                    let e=&s.editor;
                    let target=Group::of(e.panel).and_then(|g|e.windows.panes[g as usize].as_ref()).map(|p|p.handle).or(e.windows.main);
                    (e.panel,e.layouts.windows[e.mode as usize].iter().flatten().count(),target)
                }).unwrap();
                println!("MAGS_FLOAT before={key} windows={count} expected={expected} panel={panel:?} persisted={prefs}");
                if count!=expected || active.is_none() || key=="finish" {
                    cx.update(|app|app.quit());return;
                }
                cx.update_window(active.unwrap(),|_,w,cx|{
                    match key {
                        "resize"=>w.resize(gpui::size(px(413.),px(525.))),
                        "check"=>{},
                        _=>{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}
                    }
                }).unwrap();
            }
        }));
    }
}

impl StudioApp {
    fn check_music_keys(&mut self, cx: &mut Context<Self>) {
        use crate::app::music::Sel;
        use studio_core::music::{template, Template};
        self.tab = Tab::Music;
        self.music_ui.project = Some(template(Template::Action, "Audio lab"));
        self.music_ui.cue = Some("explore".into());
        self.music_ui.sel = Sel::Layer("explore".into(), "pads".into());
        self._tasks.push(cx.spawn(async move|this,cx|{
            for step in ["m","focus","m","s","up","right","down","left","s","m","ctrl-k","m","escape","ctrl-1","s","finish"] {
                cx.background_executor().timer(Duration::from_millis(650)).await;
                let (window,focus)=this.update(cx,|app,_|{
                    let ui=&app.music_ui;
                    let lane=ui.lanes.get("pads").copied().unwrap_or_default();
                    println!("MAGS_MIX before={step} tab={:?} mute={} solo={} intensity={:.2} palette={}",app.tab,lane.mute,lane.solo,ui.intensity,app.palette_open);
                    (app.editor.windows.main.unwrap(),ui.focus.clone())
                }).unwrap();
                if step=="finish"{cx.update(|app|app.quit());break}
                cx.update_window(window,|_,w,cx|{
                    if step=="focus"{w.focus(&focus,cx)}else{w.dispatch_keystroke(Keystroke::parse(step).unwrap(),cx);}
                }).unwrap();
            }
        }));
    }
}

impl StudioApp {
    fn check_patch_sample(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            let mut steps=vec!["Next", "Previous", "Changes only", "Full patch", "Find file", "Type", "Show all files", "Find file", "Type", "Escape"];
            if std::env::var("MAGS_COMPARE_CODE").as_deref() == Ok("1") {
                steps.extend(["Compare code","Swap comparison","Close comparison"]);
            }
            steps.push("Finish");
            for step in steps {
                cx.background_executor().timer(Duration::from_millis(if step == "Next" { 2000 } else { 1200 })).await;
                let Ok(Some((handle, target, field))) = this.update(cx, |app, cx| {
                    let e = &app.editor;
                    if !e.patch_sample || app.backend.studio().is_some() || app.tab != Tab::Workflows {
                        return None;
                    }
                    let (page, changes) = app.nav.patch_pages.sample_position();
                    println!("MAGS_PATCH before={step:?} page={page} changes={changes} scene={} confirm={}",
                        e.cached.is_some(), app.nav.repair_confirm.is_some());
                    let hit = e.lab_targets.borrow_mut().remove(step);
                    let field = app.nav.patch_pages.sample_filter();
                    println!("MAGS_FILTER open={} selected={}",field.is_some(),
                        field.as_ref().is_some_and(|f|f.read(cx).text=="Settings.cs"));
                    println!("MAGS_LENS open={} split={}",app.nav.repair_preview.is_some(),app.nav.repair_preview.as_ref().is_some_and(|p|p.split_view()));
                    if matches!(step, "Next" | "Changes only" | "Find file" | "Compare code") {
                        // Inert marker in a lab without an engine. The next observation
                        // must see the real display handler clear this pending state.
                        app.nav.repair_confirm = Some(("fixture".into(), "offline-example".into()));
                        println!("MAGS_PATCH seeded inert confirmation");
                    }
                    Some((e.windows.main?, hit, field))
                }) else { break };
                if step=="Close comparison" {
                    let _=cx.update_window(handle,|_,w,cx|{w.dispatch_keystroke(Keystroke::parse("escape").unwrap(),cx);});
                    continue;
                }
                if matches!(step, "Type" | "Escape") {
                    let Some(field) = field else { break };
                    let _ = cx.update_window(handle, |_, w, cx| {
                        if !field.read(cx).focus_handle().is_focused(w) { return; }
                        if step=="Escape" {
                            w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
                        } else {
                            use gpui::EntityInputHandler;
                            field.update(cx,|f,cx|f.replace_text_in_range(None,"Settings.cs",w,cx));
                        }
                    });
                    continue;
                }
                let Some(target) = target else { break };
                let _ = cx.update_window(handle, |_, window, cx| {
                    let position = target.center();
                    let button = MouseButton::Left;
                    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                        position, pressed_button: None, modifiers: Default::default(),
                    }), cx);
                    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        button, position, click_count: 1, first_mouse: false, modifiers: Default::default(),
                    }), cx);
                    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        button, position, click_count: 1, modifiers: Default::default(),
                    }), cx);
                });
            }
            cx.update(|app| app.quit());
        }));
    }
}
