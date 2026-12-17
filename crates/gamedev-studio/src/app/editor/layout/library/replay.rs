//! Input only in a marked, offline project with a private preferences folder.
use super::*;
use gpui::{
    AppContext, EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput,
};

impl Editor {
    pub(in crate::app::editor) fn measure_layout_rails(
        &self,
        left: gpui::Div,
        right: gpui::Div,
    ) -> (gpui::Div, gpui::Div) {
        if self.lab.is_none()
            || std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("layout-library")
        {
            return (left, right);
        }
        let measure = |panel: gpui::Div, name: &'static str| {
            let hit = self.lab_targets.clone();
            panel.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        hit.borrow_mut().insert(name, bounds);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        };
        (
            measure(left, "layout-tree"),
            measure(right, "layout-details"),
        )
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn check_layout_library(&mut self, cx: &mut Context<Self>) {
        let Some(lab) = self.editor.lab.as_ref() else {
            return;
        };
        if self.backend.studio().is_some()
            || !lab.join(".mags-disposable").is_file()
            || lab.join("ProjectSettings").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            || studio_core::config::studio_config_dir()
                != Some(lab.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let steps: &[&str] = match std::env::var("MAGS_LAYOUT_PHASE").as_deref() {
        Ok("rail") => &[
            "rail-toggle",
            "rail-browse",
            "end",
            "home",
            "left",
            "down",
            "right",
            "down",
            "down",
            "down",
            "down",
            "down",
            "enter",
            "rail-browse",
            "escape",
            "ctrl-k",
            "layouts",
            "enter",
            "draft",
            "enter",
            "rail-toggle",
            "ctrl-k",
            "layouts",
            "enter",
            "tab",
            "down",
            "down",
            "down",
            "down",
            "enter",
            "finish",
        ],
        Ok("move") => &[
            "ctrl-k",
            "layouts",
            "enter",
            "draft",
            "tab",
            "down",
            "down",
            "down",
            "escape",
            "tab",
            "down",
            "down",
            "down",
            "enter",
            "enter",
            "resize-rail",
            "ctrl-k",
            "layouts",
            "enter",
            "tab",
            "up",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "move-panel",
            "down",
            "down",
            "down",
            "down",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "second",
            "enter",
            "finish",
        ],
        Ok("repair") => &[
            "ctrl-k",
            "layouts",
            "enter",
            "repair-presets",
            "ctrl-k",
            "layouts",
            "enter",
            "repair-shelf",
            "finish",
        ],
        Ok("check") => &["ctrl-k", "layouts", "enter", "escape", "finish"],
        Ok("float") => &["ctrl-k", "layouts", "enter", "tab", "enter", "finish"],
        Ok("dock") => &[
            "focus-main",
            "ctrl-k",
            "layouts",
            "enter",
            "tab",
            "enter",
            "finish",
        ],
        Ok("save") => &[
            "ctrl-1",
            "ctrl-k",
            "layouts",
            "enter",
            "new",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "duplicate",
            "enter",
            "escape",
            "ctrl-k",
            "layouts",
            "enter",
            "layout-playtest",
            "ctrl-k",
            "layouts",
            "enter",
            "second",
            "save-layout",
            "finish",
        ],
        Ok("restore") => &[
            "ctrl-k",
            "layouts",
            "enter",
            "rename-first",
            "ctrl-a",
            "renamed",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "down",
            "up",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "undo-layout",
            "ctrl-k",
            "layouts",
            "enter",
            "reset-layout",
            "finish",
        ],
        Ok("remove") => &[
            "ctrl-k",
            "layouts",
            "enter",
            "remove-layout",
            "enter",
            "cancel-removal",
            "ctrl-k",
            "layouts",
            "enter",
            "down",
            "remove-layout",
            "confirm-removal",
            "ctrl-k",
            "layouts",
            "enter",
            "escape",
            "finish",
        ],
        _ => return,
    };
    let rail = std::env::var("MAGS_LAYOUT_PHASE").as_deref() == Ok("rail");
    let mut rail_owner: Option<(gpui::AnyWindowHandle, Arc<AtomicU8>)> = None;
    let mut activation_used = false;
    for (i, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1400 } else { 330 }))
            .await;
        // A separate native test application can own the active display
        // while GPUI still remembers keyboard focus on the tool navigator.
        // Wait before dispatch, never reissue a key after delivery.
        let mut requested = false;
        if rail {
            let Ok(Some((window, owner))) = this.update(cx, |app, _| {
                let e = &app.editor;
                let root = e.lab.as_ref()?;
                if app.backend.studio().is_some()
                    || e.connected
                    || !root.join(".mags-disposable").is_file()
                    || root.join("ProjectSettings").exists()
                {
                    return None;
                }
                Some((e.windows.main?, e.keys.clone()))
            }) else {
                break;
            };
            if let Some((initial, keys)) = &rail_owner {
                if *initial != window || !Arc::ptr_eq(keys, &owner) {
                    eprintln!("MAGS_RAIL_GUARD changed owner before {i}");
                    break;
                }
            } else {
                rail_owner = Some((window, owner));
            }
            let start = Instant::now();
            let mut active = false;
            while start.elapsed() < Duration::from_secs(3) {
                active = cx
                    .update_window(window, |_, w, cx| {
                        if w.is_window_active() {
                            return true;
                        }
                        if !activation_used && start.elapsed() >= Duration::from_millis(240) {
                            activation_used = true;
                            requested = true;
                            cx.activate(true);
                            w.activate_window();
                        }
                        false
                    })
                    .unwrap_or(false);
                if active {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
            }
            if !active {
                eprintln!("MAGS_RAIL_GUARD inactive window before {i}");
                break;
            }
        }
        let Ok(Some((handle, hit, input))) = this.update(cx, |app, cx| {
            let e = &app.editor;
            if app.backend.studio().is_some() || e.connected {
                return None;
            }
            let form = e.library.form.as_ref();
            let input = form
                .map(|f| f.input.clone())
                .unwrap_or_else(|| app.palette_input.clone());
            let menu=form.and_then(|f|f.moves.as_ref());
            let tree=e.lab_targets.borrow().get("layout-tree").copied();
            let details=e.lab_targets.borrow().get("layout-details").copied();
            let mut state = json!({"step":step,"panel":form.is_some(),"mode":format!("{:?}",e.mode),
                "move":menu.map(|m|format!("{:?}",m.entries[m.selected])),
                "swap":e.layouts.reversed(app.tab), "below":e.layouts.tools[e.mode as usize].below,
                "split":e.split,"right":e.right,
                "treeX":tree.map(|v|f32::from(v.origin.x)), "inspectorX":details.map(|v|f32::from(v.origin.x)),
                "unsaved":e.library.unsaved, "floating":e.windows.panes.iter().flatten().count(),
                "presetsRecovery":e.layouts.source.repairable(),
                "namedRecovery":form.and_then(|f|f.shelf.as_ref()).is_some_and(|v|v.source.repairable()),
                "error":form.and_then(|f|f.error.as_deref()),"palette":app.palette_open,
                "selected":form.map(|f|f.selected),"renaming":form.and_then(|f|f.rename),
                "name":input.read(cx).text, "previous":e.library.previous.is_some(),
                "remove":form.and_then(|f|f.remove),
                "n":form.and_then(|f|f.shelf.as_ref()).map(|s|s.rows.len())});
            if rail {
                state["rail"] = e.rail_trace(app.tab);
                state["rail"]["activationRequested"] = json!(requested);
            }
            println!("MAGS_LAYOUT {state}");
            if rail {
                // Never drive subsequent controls against an unexpected page
                // or menu ordering. A Home-only swap would shift all indices.
                if (i >= 13 && app.tab != Tab::Lighting)
                    || (i == 29 && menu.is_none_or(|m| m.entries[m.selected] != moves::Move::Stack(true))) {
                    eprintln!("MAGS_RAIL_GUARD wrong page or move before {i}");
                    return None;
                }
            }
            let hit = match step {
                "resize-rail" => tree,
                "rail-toggle" | "rail-browse" => e.lab_targets.borrow_mut().remove(step),
                _ if rail => None,
                _ => e.lab_targets.borrow_mut().remove(step),
            };
            Some((e.windows.main?, hit, input))
        }) else {
            break;
        };
        if step == "finish" {
            break;
        }
        if matches!(
            step,
            "move-panel"
                | "rail-toggle"
                | "rail-browse"
                | "resize-rail"
                | "repair-shelf"
                | "repair-presets"
                | "remove-layout"
                | "cancel-removal"
                | "confirm-removal"
                | "layout-playtest"
                | "save-layout"
                | "rename-first"
                | "undo-layout"
                | "reset-layout"
        ) && hit.is_none()
        {
            break;
        }
        let delivered = cx.update_window(handle, |_, w, cx| {
            if let Some((window, owner)) = &rail_owner {
                if !w.is_window_active()
                    || w.window_handle() != *window
                    || !this
                        .update(cx, |s, _| {
                            Arc::ptr_eq(owner, &s.editor.keys)
                                && s.editor.windows.main == Some(handle)
                                && !s.editor.connected
                                && s.backend.studio().is_none()
                                && (!(2..=12).contains(&i) && i != 14 || s.editor.rail_has_focus(w))
                        })
                        .unwrap_or(false)
                {
                    return false;
                }
            }
            let text = match step {
                "draft" => Some("Panorama"),
                "layouts" => Some("Manage layouts"),
                "new" => Some("Lighting"),
                "duplicate" => Some("LIGHTING"),
                "second" => Some("Movement"),
                "renamed" => Some("Daylight"),
                _ => None,
            };
            if step == "focus-main" {
                w.activate_window();
            } else if let Some(s) = text {
                if input.read(cx).focus_handle().is_focused(w) {
                    input.update(cx, |v, cx| v.replace_text_in_range(None, s, w, cx));
                }
            } else if let Some(bounds) = hit {
                let mut position = bounds.center();
                if step == "resize-rail" {
                    position.x = bounds.origin.x - px(2.5);
                }
                let button = MouseButton::Left;
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button,
                        click_count: 1,
                        first_mouse: false,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                if step == "resize-rail" {
                    position.x -= px(29.);
                    w.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button: Some(button),
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                }
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            } else {
                w.dispatch_keystroke(Keystroke::parse(step).unwrap(), cx);
            }
            true
        });
        if !delivered.unwrap_or(false) {
            eprintln!("MAGS_LAYOUT_GUARD lost pre-dispatch focus before {i}");
            break;
        }
    }
    cx.update(|app| app.quit());
}
