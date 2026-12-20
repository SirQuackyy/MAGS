//! Offline Studio-only probe. Existing input and window guards own every
//! event. The Project tree and Console contain no user data.
use super::*;
use guard::Target;
use moves::Move;
use Group::{GamePreview, Hierarchy, ScenePreview};

pub(super) const SAVE: &[&str] = &[
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "up",
    "up",
    "escape",
    "escape",
    "asset-row-span",
    "ctrl-shift-c",
    "resize-assets",
    "ctrl-k",
    "layouts",
    "enter",
    "draft",
    "enter",
    "finish",
];
pub(super) const REOPEN: &[&str] = &[
    "ctrl-5",
    "asset-row-span",
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "up",
    "up",
    "up",
    "enter",
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "enter",
    "ctrl-k",
    "layouts",
    "enter",
    "enter",
    "finish",
];

pub(super) fn expected(phase: &str, i: usize) -> Option<Target> {
    use Target::*;
    Some(match (phase, i) {
        ("assets-save", 0 | 9..=12 | 17) | ("assets-reopen", 0..=2 | 11 | 17 | 21) => Main,
        ("assets-save", 1 | 2 | 13 | 14) | ("assets-reopen", 3 | 4 | 12 | 13 | 18 | 19) => Palette,
        ("assets-save", 3 | 8 | 15 | 16) | ("assets-reopen", 5 | 14 | 20) => Name,
        ("assets-save", 4) | ("assets-reopen", 6 | 15) => Menu(Move::Window(Hierarchy, true)),
        ("assets-save", 5) | ("assets-reopen", 8) => Menu(Move::Window(GamePreview, true)),
        ("assets-save", 6) | ("assets-reopen", 9) => Menu(Move::Window(ScenePreview, true)),
        ("assets-save", 7) | ("assets-reopen", 10) => Menu(Move::WideAssets(true)),
        ("assets-reopen", 7 | 16) => Menu(Move::Undo),
        _ => return None,
    })
}

fn lab(s: &StudioApp) -> bool {
    let e = &s.editor;
    let Some(root) = e.lab.as_deref() else {
        return false;
    };
    let absent = |p: &Path| {
        p.symlink_metadata()
            .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
    };
    let file = |p: &Path| {
        p.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 65536)
    };
    let local = |p: &Path| p.canonicalize().as_deref().ok() == Some(p);
    let prefs = root.join("Library/Preferences/gamedev-studio");
    s.backend.studio().is_none()
        && match std::env::var("MAGS_LAYOUT_PHASE").as_deref() {
            Ok("tools-save" | "tools-column-save") => s.tab == Tab::Lighting,
            Ok("tools-reopen" | "tools-column-reopen") => s.tab == Tab::Materials,
            _ => s.tab == Tab::Home,
        }
        && e.mode == Mode::Studio
        && e.layouts.active == Mode::Studio
        && !e.connected
        && e.peer.is_none()
        && !e.busy
        && !e.maximized
        && e.windows.panes.iter().all(Option::is_none)
        && local(root)
        && local(&prefs)
        && root.parent() == std::env::var_os("HOME").as_deref().map(Path::new)
        && root.file_name().is_some_and(|p| p == "Project")
        && [
            "ProjectSettings",
            ".git",
            "Library/AgentBridge/heartbeat.json",
        ]
        .iter()
        .all(|k| absent(&root.join(k)))
        && [".mags-disposable", ".mags-asset-row"].iter().all(|k| {
            root.join(k)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        })
        && [
            "editor-layouts.json",
            "editor-layouts.json.bak",
            "editor-named-layouts.json",
            "editor-named-layouts.json.bak",
        ]
        .iter()
        .all(|k| {
            let path = prefs.join(k);
            absent(&path) || file(&path)
        })
        && local(&root.join("Library/AgentBridge/shots/saved.png"))
        && e.link.as_ref().is_none_or(|link| link.root == root)
        && e.game.is_none()
        && e.picture.is_none()
        && e.still.is_none()
}

pub(super) async fn prepare(
    app: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    owner: &guard::Owner,
) -> bool {
    let start = Instant::now();
    let mut available = false;
    while start.elapsed() < Duration::from_secs(7) {
        let ready = app.update(cx, |s, cx| {
            if owner.current(s).is_err() || !lab(s) || s.editor.missing_capture {
                return None;
            };
            let e = &mut s.editor;
            if e.link.is_none() {
                return Some(false);
            }
            if e.cached.is_some() {
                return Some(true);
            }
            if e.cache_request.is_none() {
                e.show_cached(cx)
            }
            Some(false)
        });
        match ready {
            Ok(Some(true)) => {
                available = true;
                break;
            }
            Ok(Some(false)) => {
                cx.background_executor()
                    .timer(Duration::from_millis(90))
                    .await
            }
            _ => return false,
        }
    }
    if !available {
        return false;
    }
    if !cx
        .update_window(owner.window, |_, w, cx| {
            if w.is_window_active() && cx.active_window() == Some(owner.window) {
                w.resize(gpui::size(px(1310.), px(860.)));
                w.refresh();
                true
            } else {
                false
            }
        })
        .unwrap_or(false)
    {
        return false;
    }
    cx.background_executor()
        .timer(Duration::from_millis(900))
        .await;
    true
}

// The replay can see multiple GPUI frames between two inputs. Clearing hits
// only when dispatching an event leaves the old lower pane in the map if the
// next layout omits it. Each row is built once per main-window render and
// all these canvas callbacks run after the element tree has been constructed.
fn begin_row_render<T>(marks: &mut std::collections::HashMap<&'static str, T>) {
    for key in [
        "tool-row-page",
        "tool-row-camera",
        "tool-row-lower",
        "tool-row-context",
        "tool-assets-toggle",
        "tool-column-toggle",
        "asset-row-span",
        "asset-row-scene",
        "asset-row-pane",
    ] {
        marks.remove(key);
    }
}

impl Editor {
    pub(in crate::app::editor) fn asset_row_mark(
        &self,
        key: &'static str,
    ) -> Option<gpui::AnyElement> {
        if self.lab.is_none()
            || !matches!(
                std::env::var("MAGS_LAYOUT_PHASE").as_deref(),
                Ok("assets-save"
                    | "assets-reopen"
                    | "tools-save"
                    | "tools-reopen"
                    | "tools-column-save"
                    | "tools-column-reopen")
            )
        {
            return None;
        }
        let marks = self.lab_targets.clone();
        if matches!(key, "tool-row-page" | "asset-row-scene") {
            begin_row_render(&mut marks.borrow_mut());
        }
        Some(
            gpui::canvas(
                |_, _, _| {},
                move |b, _, _, _| {
                    marks.borrow_mut().insert(key, b);
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element(),
        )
    }
}

pub(super) fn state(
    s: &StudioApp,
    cx: &Context<StudioApp>,
    phase: &str,
    i: usize,
    step: &str,
) -> Check<Value> {
    let expected_tab = match phase {
        "tools-save" | "tools-column-save" => Tab::Lighting,
        "tools-reopen" | "tools-column-reopen" => Tab::Materials,
        _ => Tab::Home,
    };
    if s.tab != expected_tab {
        return Err("asset-tab-changed");
    }
    if !lab(s) {
        return Err("unsafe-asset-fixture");
    }
    #[cfg(target_os = "macos")]
    match super::previews::app_focus() {
        Ok(1) => (),
        Ok(_) => return Err("no-application-key-window"),
        Err(_) => return Err("application-lost-foreground"),
    }
    let e = &s.editor;
    let tools = phase.starts_with("tools-");
    let wide = if phase == "assets-save" {
        i >= 10
    } else {
        !tools && matches!(i, 0 | 1 | 11..=16 | 21)
    };
    let console = match phase {
        "tools-save" => (12..=15).contains(&i),
        "tools-column-save" => (4..=8).contains(&i),
        "tools-reopen" | "tools-column-reopen" => i >= 2,
        _ => phase == "assets-save" && i >= 11,
    };
    if wide != e.layouts.wide_assets {
        return Err("asset-width-changed");
    }
    if e.lower
        != if console {
            Panel::Console
        } else {
            Panel::Project
        }
    {
        return Err("lower-tab-changed");
    }
    let map = e.lab_targets.borrow();
    let bounds = |key: &str| {
        map.get(key)
            .map(|r| [r.left(), r.top(), r.right(), r.bottom()].map(f32::from))
    };
    let main = !tools && expected(phase, i).ok_or("unknown-row-step")? == Target::Main;
    if main
        && [
            "asset-row-span",
            "asset-row-pane",
            "asset-row-scene",
            "layout-tree",
            "layout-details",
        ]
        .iter()
        .any(|key| bounds(key).is_none())
    {
        return Err("missing-asset-row-paint");
    }
    let prefs = e
        .lab
        .as_ref()
        .ok_or("lost-lab")?
        .join("Library/Preferences/gamedev-studio/editor-layouts.json");
    let saved = if prefs.exists() {
        Some(
            serde_json::from_slice::<Value>(
                &std::fs::read(&prefs).map_err(|_| "presets-unreadable")?,
            )
            .map_err(|_| "presets-json")?,
        )
    } else {
        None
    };
    let modified = prefs
        .metadata()
        .ok()
        .and_then(|m| {
            m.modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
        })
        .map(|d| d.as_nanos().to_string());
    if let Some(v) = &saved {
        let disk: Layouts = serde_json::from_value(v.clone()).map_err(|_| "presets-schema")?;
        if Snapshot::new(String::new(), disk) != Snapshot::new(String::new(), e.layouts) {
            return Err("presets-do-not-match-ui");
        }
    }
    if s.palette_open
        && step == "enter"
        && !s.palette_sel.is_some_and(|index| {
            s.palette_matches(cx).get(index).is_some_and(|item| {
                matches!(
                    item.item.cmd,
                    crate::app::palette::Cmd::Editor(Command::ManageLayouts)
                )
            })
        })
    {
        return Err("wrong-palette-command");
    }
    if let Some(form) = e.library.form.as_ref() {
        let rows = &form.shelf.as_ref().ok_or("layout-shelf-unavailable")?.rows;
        if form.error.is_some()
            || if phase.ends_with("-save") {
                !rows.is_empty()
            } else {
                rows.len() != 1
                    || rows[0].name != "Panorama"
                    || rows[0].wide_assets == tools
                    || rows[0].tool_assets != tools
                    || rows[0].project_under_tool != phase.starts_with("tools-column-")
            }
        {
            return Err("wrong-named-layout");
        }
        if step == "enter"
            && form.moves.is_none()
            && form.input.read(cx).text
                != if phase.ends_with("-save") {
                    "Panorama"
                } else {
                    ""
                }
        {
            return Err("wrong-name-field");
        }
    }
    if tools {
        return super::tool_assets::state(s, cx, phase, i, step, console, saved, modified);
    }
    Ok(json!({
        "wide":wide,"console":console,"lower":bounds("asset-row-pane"),"button":bounds("asset-row-span"),
        "tree":bounds("layout-tree"),"inspector":bounds("layout-details"),"scene":bounds("asset-row-scene"),
        "still":e.cached.as_ref().ok_or("missing-saved-scene")?.label(false),"bottom":e.bottom,"saved":saved,"modified":modified,
        "step":step
    }))
}

#[cfg(test)]
mod tests {
    use super::begin_row_render;

    #[test]
    fn undo_and_named_restore_only_accept_geometry_painted_in_the_current_layout() {
        let mut marks = std::collections::HashMap::from([
            ("layout-tree", 7),
            ("tool-row-camera", 1),
            ("tool-row-page", 1),
            ("tool-column-toggle", 1),
            ("tool-row-lower", 1),
            ("tool-assets-toggle", 1),
        ]);
        // An intermediate paint captured the original open row. Undo
        // removes it without another input, as in tools-reopen step 19.
        begin_row_render(&mut marks);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks["layout-tree"], 7);
        marks.insert("tool-row-camera", 2);
        marks.insert("tool-row-page", 2);
        marks.insert("tool-assets-toggle", 2);
        assert!(!marks.contains_key("tool-row-lower"));
        assert!(!marks.contains_key("tool-column-toggle"));

        // Applying a named copy opens the row again. The new layout cannot
        // borrow a missing camera or button from the immediately prior paint.
        begin_row_render(&mut marks);
        marks.insert("tool-row-lower", 3);
        assert_eq!(marks["tool-row-lower"], 3);
        assert!(!marks.contains_key("tool-row-camera"));
        assert!(!marks.contains_key("tool-assets-toggle"));
    }
}
