//! Input only in a marked, offline project with a private preferences folder.
use super::*;
mod assets;
mod tool_assets;
type Check<T> = std::result::Result<T, &'static str>;
mod guard;
#[cfg(target_os = "macos")]
mod previews;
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
        let prefs = studio_core::config::studio_config_dir();
        let shared_scope_test = lab.file_name().is_some_and(|name| name == "ProjectA" || name == "ProjectB")
            && lab.join(".mags-layout-scope").is_file()
            && lab.parent().is_some_and(|container| {
                let expected = container.join("preferences/gamedev-studio");
                container.join(".mags-layout-scope-lab").is_file()
                    && prefs.as_ref() == Some(&expected)
                    && expected.canonicalize().ok().as_ref() == Some(&expected)
                    && lab.canonicalize().ok().as_ref() == Some(lab)
            });
        if self.backend.studio().is_some()
            || !lab.join(".mags-disposable").is_file()
            || lab.join("ProjectSettings").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            || !(shared_scope_test || prefs == Some(lab.join("Library/Preferences/gamedev-studio")))
        {
            return;
        }
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let steps: &[&str] = match std::env::var("MAGS_LAYOUT_PHASE").as_deref() {
        Ok("tools-column-save") => tool_assets::COLUMN_SAVE,
        Ok("tools-column-reopen") => tool_assets::COLUMN_REOPEN,
        Ok("tools-save") => tool_assets::SAVE,
        Ok("tools-reopen") => tool_assets::REOPEN,
        Ok("assets-save") => assets::SAVE,
        Ok("assets-reopen") => assets::REOPEN,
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
            "observe-main",
            "ctrl-k",
            "layouts",
            "enter",
            "tab",
            "enter",
            "finish",
        ],
        Ok("stale-backup") => &[
            "ctrl-k", "layouts", "enter", "draft", "wait-backup", "enter", "escape", "finish",
        ],
        Ok("after-backup") => &["ctrl-k", "layouts", "enter", "draft", "enter", "finish"],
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
    let phase = std::env::var("MAGS_LAYOUT_PHASE").unwrap_or_default();
    let rail = phase == "rail";
    cx.background_executor()
        .timer(Duration::from_millis(1400))
        .await;
    let Some(owner) = guard::Owner::observe(&this, cx, &phase).await else {
        cx.update(|app| app.quit());
        return;
    };
    let asset_row = phase.starts_with("assets-") || phase.starts_with("tools-");
    if asset_row && !assets::prepare(&this,cx,&owner).await {
        guard::report(&phase,0,"setup","missing-asset-owner",guard::Target::Main);
        cx.update(|app|app.quit());
        return;
    }
    for (i, &step) in steps.iter().enumerate() {
        if i != 0 {
            cx.background_executor()
                .timer(Duration::from_millis(if matches!(steps[i - 1], "column-narrow" | "column-wide") { 900 } else { 330 }))
                .await;
        }
        let expected = assets::expected(&phase,i)
            .or_else(||tool_assets::expected(&phase,i))
            .unwrap_or_else(||guard::expected(&phase, steps, i));
        let fail = |reason: &str| guard::report(&phase, i, step, reason, expected);
        let observation = this.update(cx, |app, cx| -> Check<_> {
            owner.current(app)?;
            let e = &app.editor;
            let form = e.library.form.as_ref();
            let input = if expected == guard::Target::Filter {
                e.search.field.clone().ok_or("missing-filter")?
            } else {
                form.map(|f| f.input.clone()).unwrap_or_else(|| app.palette_input.clone())
            };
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
                state["rail"]["activationRequested"] = json!(false);
            }
            if asset_row {
                state["assets"] = assets::state(app,cx,&phase,i,step)?;
            }
            let hit = match step {
                "resize-assets" => e.lab_targets.borrow_mut().remove("asset-row-pane"),
                "resize-rail" => tree,
                "rail-toggle" | "rail-browse" => e.lab_targets.borrow_mut().remove(step),
                _ if rail => None,
                _ => e.lab_targets.borrow_mut().remove(step),
            };
            Ok((state, hit, input))
        });
        let (mut state, hit, input) = match observation {
            Ok(Ok(sample)) => sample,
            Ok(Err(reason)) => {
                fail(reason);
                break;
            }
            Err(_) => {
                fail("owner-released");
                break;
            }
        };
        if matches!(
            step,
            "move-panel"
                | "asset-row-span"
                | "tool-assets-toggle"
                | "tool-column-toggle"
                | "resize-assets"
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
            fail("missing-control");
            break;
        }
        let delivered = cx.update_window(owner.window, |_, w, cx| {
            let Ok(ready) = this.update(cx, |s, cx| owner.ready(s, w, cx, expected, &phase, i))
            else {
                return Err("lost-owner");
            };
            ready?;
            if asset_row {
                let dimensions = w.viewport_size();
                state["viewport"] = json!([f32::from(dimensions.width),f32::from(dimensions.height)]);
                if let Some(hit)=hit {
                    let mut point=hit.center();
                    if step=="resize-assets" { point.y=hit.top()-px(2.5); }
                    if point.x<px(5.) || point.y<px(8.) || point.x>=dimensions.width-px(5.) || point.y>=dimensions.height-px(25.) {
                        return Err("clipped-asset-control");
                    }
                    state["hit"] = json!([f32::from(point.x),f32::from(point.y)]);
                }
                let _=this.update(cx,|s,_|s.editor.lab_targets.borrow_mut().clear());
                w.refresh();
            }
            state["phase"] = json!(phase);
            state["index"] = json!(i);
            state["active"] = json!(true);
            state["focus"] = json!(expected.label());
            println!("MAGS_LAYOUT {state}");
            if step == "up-to-keep-tab" {
                let Some(guard::Target::Menu(target @ moves::Move::KeepTab(..))) =
                    tool_assets::expected(&phase, i + 1)
                else {
                    return Err("missing-keep-tab-plan");
                };
                let route = this.update(cx, |s, _| {
                    let menu = s.editor.library.form.as_ref()?.moves.as_ref()?;
                    let earlier = menu.entries.get(..menu.selected)?;
                    let index = earlier.iter().rposition(|choice| *choice == target)?;
                    Some(earlier[index..].iter().rev().copied().collect::<Vec<_>>())
                }).ok().flatten().ok_or("missing-keep-tab-choice")?;
                for choice in route {
                    w.dispatch_keystroke(Keystroke::parse("up").unwrap(), cx);
                    this.update(cx, |s, cx| {
                        owner.ready(s, w, cx, guard::Target::Menu(choice), &phase, i)
                    }).map_err(|_| "lost-owner")??;
                }
                return Ok(());
            }
            if matches!(step, "column-narrow" | "column-wide") {
                let width = if step == "column-narrow" { 1080. } else { 1310. };
                w.resize(gpui::size(px(width), px(860.)));
                w.refresh();
                return Ok(());
            }
            if matches!(step, "finish" | "observe-main" | "wait-backup") {
                return Ok(());
            }
            let text = match step {
                "draft" => Some("Panorama"),
                "asset-query" => Some("Pier"),
                "layouts" => Some("Manage layouts"),
                "new" => Some("Lighting"),
                "duplicate" => Some("LIGHTING"),
                "second" => Some("Movement"),
                "renamed" => Some("Daylight"),
                _ => None,
            };
            if let Some(s) = text {
                input.update(cx, |v, cx| v.replace_text_in_range(None, s, w, cx));
            } else if let Some(bounds) = hit {
                let mut position = bounds.center();
                if step == "resize-rail" {
                    position.x = bounds.origin.x - px(2.5);
                } else if step=="resize-assets" {
                    position.y = bounds.top() - px(2.5);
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
                if matches!(step,"resize-rail"|"resize-assets") {
                    if step=="resize-rail" {position.x -= px(29.);} else {position.y -= px(29.);}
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
            Ok(())
        });
        if let Err(reason) = delivered.unwrap_or(Err("lost-window")) {
            fail(reason);
            break;
        }
        if step == "wait-backup" {
            // Only the external fixture may replace its private sidecar. Wait
            // for a valid change with the primary still exactly as opened.
            // Keep the original form and its ownership ticket for Enter.
            if std::io::Write::flush(&mut std::io::stdout()).is_err() {
                fail("missing-receipt");
                break;
            }
            let start = std::time::Instant::now();
            let changed = loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let Ok(Some(stale)) = this.update(cx, |s, cx| {
                    let form = s.editor.library.form.as_ref()?;
                    let opened = form.shelf.as_ref()?;
                    if owner.current(s).is_err() || form.input.read(cx).text != "Panorama"
                        || form.rename.is_some() || form.remove.is_some() || form.error.is_some()
                        || opened.rows.len() != 2 {
                        return None;
                    }
                    let now = Shelf::load(&Library::path(&s.editor)?).ok()?;
                    match (opened.source, now.source) {
                        (Source::Current(a, Some(old)), Source::Current(b, Some(new)))
                            if a == b && opened.rows == now.rows => Some(old != new),
                        _ => None,
                    }
                }) else { break false; };
                if stale || start.elapsed() > Duration::from_secs(6) { break stale; }
            };
            if !changed {
                fail("changed-owner-or-wrong-sidecar");
                break;
            }
        }
    }
    if asset_row {
        let hold = std::env::var("MAGS_ASSET_ROW_HOLD").ok().and_then(|v|v.parse::<u64>().ok()).unwrap_or_default().min(8);
        cx.background_executor().timer(Duration::from_secs(hold)).await;
    }
    cx.update(|app| app.quit());
}
