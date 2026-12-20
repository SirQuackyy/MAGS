//! Direct keyboard commands, with the same two saved tabs as --tab-order.
//! All pointer hits are from a fresh paint. No OS events or live Editor calls.
use super::*;

const RIGHT: &str = "ctrl-shift-alt-right";
const LEFT: &str = "ctrl-shift-alt-left";
const QUERY: &str = "Move active tool tab";

fn menu(cx: &gpui::App, wanted: Command) -> Option<Box<dyn gpui::Action>> {
    cx.get_menus()?
        .into_iter()
        .flat_map(|m| m.items)
        .find_map(|item| {
            let gpui::OwnedMenuItem::Action {
                name,
                action,
                disabled: false,
                ..
            } = item
            else {
                return None;
            };
            let command = action.as_any().downcast_ref::<shortcuts::EditorAction>()?.0;
            (command == wanted && name == shortcuts::label(command)).then_some(action)
        })
}

impl Session<'_> {
    pub(super) async fn input(&mut self, cx: &mut AsyncApp, step: &'static str) -> Result<()> {
        self.app.update(cx, |s, cx| {
            s.editor.lab_targets.borrow_mut().clear();
            cx.notify();
        })?;
        cx.background_executor()
            .timer(Duration::from_millis(365))
            .await;
        cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
            let cycle = cycle::enabled(self.phase);
            let query = if cycle { "Next saved tool tab" } else { QUERY };
            let expected = if cycle {
                Command::SwitchToolTab(true)
            } else {
                Command::MoveToolTab(true)
            };
            let Some((active, token)) = self.visit.seen.as_ref() else {
                anyhow::bail!("missing visit")
            };
            ensure!(
                cycle || *active == Tab::Lighting,
                "Unexpected tool for direct keys"
            );
            let (field, hit) = self.app.update(cx, |s, cx| -> Result<_> {
                self.current(s, w, cx, *active)?;
                let scene = matches!(step, "scene-right" | "refocus-tab");
                let text = matches!(
                    step,
                    "text-right" | "dismiss-field" | "query-tab" | "invoke-tab"
                );
                let dock = &s.editor.dock;
                ensure!(
                    dock.scene_focus == scene && Arc::ptr_eq(&dock.visit_token, token),
                    "Wrong Scene focus or tab visit at {step}"
                );
                if text {
                    let q = s.palette_input.read(cx);
                    ensure!(
                        s.palette_open
                            && !s.focus.is_focused(w)
                            && !q.composition_pending()
                            && q.focus_handle().is_focused(w)
                            && q.text == if step == "invoke-tab" { query } else { "" },
                        "Wrong text focus or query at {step}"
                    );
                    if step == "invoke-tab" {
                        let items = s.palette_matches(cx);
                        ensure!(
                            s.palette_sel.and_then(|index| items.get(index)).is_some_and(|h| matches!(
                                h.item.cmd,Cmd::Editor(command) if command==expected
                            )) && (cycle
                                || !items.iter().any(|h| matches!(
                                    h.item.cmd,
                                    Cmd::Editor(Command::MoveToolTab(false))
                                ))),
                            "Wrong command or unavailable direction in palette"
                        );
                    }
                } else {
                    ensure!(
                        s.editor_unobstructed() && s.focus.is_focused(w),
                        "Not focused on main tool at {step}"
                    );
                }
                let before = s.editor.layouts.tools[0].tabs;
                if cycle {
                    let order = cycle::order(self.phase);
                    ensure!(
                        before.iter().eq(order)
                            && s.editor.layouts.tools[1]
                                .tabs
                                .iter()
                                .eq([order[1], order[0], order[2]])
                            && s.editor.layouts.tools[2]
                                .tabs
                                .iter()
                                .eq([order[0], order[2], order[1]])
                            && [true, false]
                                .into_iter()
                                .all(|next| s.tool_tab_focused(w, Command::SwitchToolTab(next))
                                    == (!scene && !text)),
                        "Wrong preset or saved tool focus at {step}"
                    );
                } else {
                    let first = before.iter().next() == Some(Tab::Lighting);
                    let pair = before.iter().count() == 2
                        && before.has(Tab::Lighting)
                        && before.has(Tab::Materials);
                    let reversed = matches!(step, "at-end" | "key-left");
                    ensure!(
                        pair && first != reversed
                            && s.tool_tab_focused(w, Command::MoveToolTab(true))
                                == (!scene && !text && first)
                            && s.tool_tab_focused(w, Command::MoveToolTab(false))
                                == (!scene && !text && !first),
                        "Direction incorrectly enabled at {step}"
                    );
                }
                let target = match step {
                    "focus-scene" => Some("tool-key-scene"),
                    "refocus-tab" => Some("layout-open-lighting"),
                    _ => None,
                };
                let hit = if let Some(key) = target {
                    let bounds = s
                        .editor
                        .lab_targets
                        .borrow_mut()
                        .remove(key)
                        .ok_or_else(|| anyhow::anyhow!("Missing fresh {key}"))?;
                    ensure!(
                        valid(bounds.center(), w)
                            && bounds.size.width > px(10.)
                            && bounds.size.height > px(8.),
                        "Clipped {key}"
                    );
                    let p = bounds.center();
                    let focus = json!({"id":key, "bounds":rect(bounds),
                        "position":[f32::from(p.x),f32::from(p.y)]});
                    println!("MAGS_TOOL_TAB_FOCUS {focus}");
                    Some(p)
                } else {
                    None
                };
                Ok((s.palette_input.clone(), hit))
            })??;
            if let Some(at) = hit {
                deliver("down", at, w, cx);
                deliver("release", at, w, cx);
            } else if let Some(key) = if cycle {
                cycle::chord(self.phase, step)?
            } else {
                None
            } {
                if matches!(step, "held-right" | "ime-right") {
                    w.dispatch_event(
                        PlatformInput::KeyDown(gpui::KeyDownEvent {
                            keystroke: key,
                            is_held: step == "held-right",
                            prefer_character_input: step == "ime-right",
                        }),
                        cx,
                    );
                } else {
                    w.dispatch_keystroke(key, cx);
                }
            } else {
                match step {
                    "query-tab" => {
                        field.update(cx, |q, cx| q.replace_text_in_range(None, query, w, cx))
                    }
                    "menu-right" | "menu-previous" => w.dispatch_action(
                        menu(
                            cx,
                            if cycle {
                                Command::SwitchToolTab(false)
                            } else {
                                Command::MoveToolTab(true)
                            },
                        )
                        .ok_or_else(|| anyhow::anyhow!("Missing Window command"))?,
                        cx,
                    ),
                    "held-right" | "ime-right" => {
                        w.dispatch_event(
                            PlatformInput::KeyDown(gpui::KeyDownEvent {
                                keystroke: Keystroke::parse(RIGHT).unwrap(),
                                is_held: step == "held-right",
                                prefer_character_input: step == "ime-right",
                            }),
                            cx,
                        );
                    }
                    _ => {
                        let key = match step {
                            "key-left" if cfg!(target_os = "macos") => "cmd-shift-alt-left",
                            "at-start" | "key-left" => LEFT,
                            "at-end" | "key-right" | "text-right" | "scene-right" => RIGHT,
                            "ctrl-k" => "ctrl-k",
                            "dismiss-field" => "escape",
                            "invoke-tab" => "enter",
                            _ => anyhow::bail!("Unexpected direct-tab key"),
                        };
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                    }
                }
            }
            println!("MAGS_TOOL_TAB_KEY {step}");
            w.refresh();
            Ok(())
        })??;
        Ok(())
    }

    pub(super) async fn direct_keys(&mut self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        use Tab::Lighting;
        if self.phase == "tabs-keys-cold" {
            self.library(cx, Lighting, "restore").await?;
            self.gesture(cx, Tab::Materials, "tabs", "restored", hold).await?;
            return Ok(());
        }
        let checks: &[(&'static str, &[&'static str])] = &[
            ("first-edge", &["at-start"]),
            ("held", &["held-right"]),
            ("ime", &["ime-right"]),
            ("text", &["ctrl-k", "text-right", "dismiss-field"]),
            ("scene", &["focus-scene", "scene-right", "refocus-tab"]),
            ("key-moved", &["key-right"]),
            ("last-edge", &["at-end"]),
            ("key-back", &["key-left"]),
            ("menu-moved", &["menu-right"]),
            ("undone", &[]),
            ("palette-moved", &["ctrl-k", "query-tab", "invoke-tab"]),
        ];
        for &(action, keys) in checks {
            for &key in keys {
                self.input(cx, key).await?;
            }
            if action == "undone" {
                self.library(cx, Lighting, "undone").await?;
            }
            self.gesture(cx, Lighting, "tabs", action, hold).await?;
        }
        Ok(())
    }
}
