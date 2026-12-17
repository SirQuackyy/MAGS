//! Exercise real GPUI root listeners in two windows. Only the production
//! panel commands may change activation. Never focus or redispatch from here.
use super::{menu_actions, menu_report, shortcuts, Command, StudioApp};
use crate::app::editor::{Group, Mode, Panel};
use anyhow::{anyhow, ensure, Result};
use gpui::{AppContext, AsyncApp, KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput, WeakEntity};
use serde_json::json;
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Owner {
    Main,
    Inspector,
}
use Owner::*;

fn marked(root: &Path, token: &str) -> bool {
    root.file_name().is_some_and(|n| n == "Lab")
        && root.canonicalize().ok().as_deref() == Some(root)
        && root.join(".mags-disposable").is_file()
        && !root.join("ProjectSettings").exists()
        && !root.join(".git").exists()
        && fs::read_dir(root.join("Assets")).is_ok_and(|mut a| a.next().is_none())
        && fs::read_to_string(root.join(".mags-shortcut-owner"))
            .as_deref()
            .ok()
            == Some(token)
        && fs::read_to_string(root.join("Library/Preferences/gamedev-studio/editor-shortcuts.json"))
            .as_deref()
            .ok()
            == Some(r#"{"w":"i","ctrl-3":"ctrl-u"}"#)
}

pub(super) async fn replay(this: WeakEntity<StudioApp>, cx: &mut AsyncApp) {
    if let Err(error) = run(this, cx).await {
        eprintln!("MAGS_OWNER_FAILED {error}");
    }
    cx.update(|app| app.quit());
}

async fn run(this: WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let token = std::env::var("MAGS_SHORTCUT_NONCE")?;
    ensure!(
        token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "missing lab ticket"
    );
    cx.background_executor()
        .timer(Duration::from_millis(1400))
        .await;
    let (lab, lease, main) = this
        .update(cx, |s, _| {
            Some((
                s.editor.lab.clone()?,
                s.editor.keys.clone(),
                s.editor.windows.main?,
            ))
        })?
        .ok_or_else(|| anyhow!("no main window"))?;
    let mut detached = None;
    // (active, dispatch target, event). Send stale events to *both* inactive
    // windows, with their original GPUI root focus still in place.
    let steps = [
        (Main, Main, "ctrl-1"),
        (Main, Main, "w"),
        (Main, Main, "i"),
        (Main, Main, "held-i"),
        (Main, Main, "up-i"),
        (Main, Main, "menu-rotate"),
        (Main, Main, "tab"),
        (Main, Main, "type-i"),
        (Main, Main, "menu-move"),
        (Main, Main, "ctrl-z"),
        (Main, Main, "shift-tab"),
        (Main, Main, "ctrl-3"),
        (Main, Main, "ctrl-u"),
        (Main, Main, "ctrl-shift-d"),
        (Inspector, Main, "ctrl-1"),
        (Inspector, Main, "menu-undo"),
        (Inspector, Main, "tab"),
        (Inspector, Inspector, "held-ctrl-shift-d"),
        (Inspector, Inspector, "ctrl-1"),
        (Main, Inspector, "ctrl-u"),
        (Main, Inspector, "menu-move"),
        (Main, Inspector, "tab"),
        (Main, Main, "i"),
        (Main, Main, "menu-inspector"),
        (Inspector, Inspector, "ctrl-1"),
        (Main, Main, "finish"),
    ];
    for (i, (active, target, step)) in steps.into_iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(220))
            .await;
        let transition = i == 0 || active != steps[i - 1].0;
        let start = Instant::now();
        loop {
            ensure!(marked(&lab, &token), "changed lab at {i}");
            let (foreground, floating, focus, prompt, mut state) = this.update(cx, |s, cx| -> Result<_> {
                let e = &s.editor;
                ensure!(s.backend.studio().is_none() && s.editor_visible() && s.editor_unobstructed()
                    && !e.connected && !e.modern && !e.busy && !e.capture && e.drag.is_none()
                    && e.camera_drag.is_none() && e.delete_review.is_none() && e.mode == Mode::Studio
                    && Arc::ptr_eq(&e.keys,&lease) && e.windows.main == Some(main)
                    && e.lab.as_ref() == Some(&lab) && e.windows.panes[Group::Hierarchy as usize].is_none()
                    && e.windows.panes[Group::Assets as usize].is_none(), "changed editor at {i}");
                let pane = e.windows.panes[Group::Inspector as usize].as_ref();
                let floating = pane.map(|p| p.handle);
                ensure!(detached.is_none() || detached == floating, "replaced pane at {i}");
                let prompt = s.prompt.read(cx);
                ensure!(!prompt.composition_pending() && matches!(prompt.text.as_str(), ""|"i"),
                    "unexpected composer input at {i}");
                let menu = menu_report(cx).ok_or_else(||anyhow!("no platform menus"))?;
                ensure!(menu["exact"] == true, "registry changed at {i}");
                let state = json!({"i":i, "step":step, "active":format!("{active:?}"), "target":format!("{target:?}"),
                    "detached":floating.is_some(), "panel":format!("{:?}",e.panel), "tool":e.tool,
                    "text":prompt.text, "move":shortcuts::key(Command::Tool(1)),
                    "inspect":shortcuts::key(Command::Panel(Panel::Inspector)), "menu":menu["exact"]});
                Ok((cx.active_window(), floating, pane.map(|p|p.focus.clone()), s.prompt.clone(), state))
            })??;
            if floating.is_some() {
                detached = floating;
            }
            let handle = |who| if who == Main { Some(main) } else { floating };
            let ready = if foreground.is_some() && foreground == handle(active) {
                let target_handle =
                    handle(target).ok_or_else(|| anyhow!("missing target at {i}"))?;
                let root = match target {
                    Main => this.update(cx, |s, _| s.focus.clone())?,
                    Inspector => focus.ok_or_else(|| anyhow!("missing pane at {i}"))?,
                };
                cx.update_window(target_handle, |_, w, cx| -> Result<bool> {
                    if w.is_window_active() != (target == active)
                        || cx.active_window() != foreground
                    {
                        return Ok(false);
                    }
                    let field = prompt.read(cx).focus_handle().is_focused(w);
                    let pane = root.is_focused(w);
                    let editing = target == active
                        && matches!(step, "type-i" | "menu-move" | "ctrl-z" | "shift-tab");
                    ensure!(pane != field && field == editing, "wrong focus at {i}");
                    ensure!(
                        !w.modifiers().modified() && w.pending_input().is_none(),
                        "pending input at {i}"
                    );
                    state["field"] = field.into();
                    state["root"] = pane.into();
                    state["targetActive"] = w.is_window_active().into();
                    println!("MAGS_OWNER {state}");
                    if step == "finish" {
                        return Ok(true);
                    }
                    if step.starts_with("menu-") {
                        let command = match step {
                            "menu-move" => Command::Tool(1),
                            "menu-rotate" => Command::Tool(2),
                            "menu-undo" => Command::Undo,
                            _ => Command::Panel(Panel::Inspector),
                        };
                        let (_, label, action) = menu_actions(cx)
                            .and_then(|items| items.into_iter().find(|(cmd, _, _)| *cmd == command))
                            .ok_or_else(|| anyhow!("missing menu at {i}"))?;
                        ensure!(label == shortcuts::label(command), "stale menu at {i}");
                        w.dispatch_action(action, cx);
                    } else {
                        let plain = step
                            .split_once('-')
                            .filter(|(kind, _)| matches!(*kind, "type" | "held" | "up"))
                            .map_or(step, |(_, tail)| tail);
                        let keystroke =
                            Keystroke::parse(plain).map_err(|_| anyhow!("invalid key at {i}"))?;
                        if step == "type-i" {
                            // Only the actual text field gets simulated character input.
                            w.dispatch_keystroke(keystroke.clone(), cx);
                        } else if step != "up-i" {
                            w.dispatch_event(
                                PlatformInput::KeyDown(KeyDownEvent {
                                    keystroke: keystroke.clone(),
                                    is_held: step.starts_with("held-"),
                                    prefer_character_input: false,
                                }),
                                cx,
                            );
                        }
                        w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                    }
                    Ok(true)
                })??
            } else {
                false
            };
            if ready {
                break;
            }
            // Only observe an expected handover, never retry a dispatched event.
            ensure!(
                transition
                    && start.elapsed() < Duration::from_secs(3)
                    && (foreground.is_none() || foreground == Some(main) || foreground == floating),
                "unexpected active window at {i}"
            );
            cx.background_executor()
                .timer(Duration::from_millis(85))
                .await;
        }
    }
    println!("MAGS_OWNER_DONE");
    Ok(())
}
