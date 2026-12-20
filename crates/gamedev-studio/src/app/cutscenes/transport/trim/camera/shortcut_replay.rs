//! Foreground, window-local input only. The only edits are reversible draft
//! operations in a purpose-built offline storyboard. There is no Save step.
use super::*;
use crate::app::editor::shortcuts::{label, EditorAction};
use gpui::{AppContext, EntityInputHandler, KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput};
use std::time::Duration;

const STEPS: &[(&str, &str)] = &[
    ("voice", "click-voice"),
    ("open", "click-camera"),
    ("previous", "alt-left"),
    ("first", "alt-left"),
    ("next", "alt-right"),
    ("held-cue", "alt-right"),
    ("ime-cue", "alt-right"),
    ("palette", "ctrl-k"),
    ("field-frame", "shift-right"),
    ("query", "type"),
    ("choose", "enter"),
    ("menu", "menu-previous"),
    ("back", "shift-left"),
    ("held-insert", "k"),
    ("insert", "k"),
    ("occupied", "k"),
    ("stationary", "shift-k"),
    ("forward", "shift-right"),
    ("move", "shift-k"),
    ("undo", "ctrl-z"),
    ("animation", "alt-right"),
    ("signal", "alt-left"),
    ("capture", "observe"),
    ("redo", "ctrl-shift-z"),
    ("discard", "escape"),
    ("finish", "observe"),
];

const QUERY: &str = "Next cue in camera shot";

fn menu_previous(cx: &gpui::App) -> Option<(String, Box<dyn gpui::Action>)> {
    let command = Command::CameraCue(false);
    let mut items = cx
        .get_menus()?
        .into_iter()
        .flat_map(|m| m.items)
        .filter_map(|item| {
            let gpui::OwnedMenuItem::Action {
                name,
                action,
                disabled: false,
                ..
            } = item
            else {
                return None;
            };
            if action.as_any().downcast_ref::<EditorAction>()?.0 != command
                || name != label(command)
            {
                return None;
            }
            Some((name, action))
        });
    let selected = items.next()?;
    items.next().is_none().then_some(selected)
}

pub(in crate::app::cutscenes::transport::trim) async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) {
    let hold = std::env::var("MAGS_CAMERA_PREVIEW_SECONDS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(3)
        .clamp(1, 15);
    let mut owner = None;
    for &(step, chord) in STEPS {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "voice" => 2450,
                "open" => 1200,
                "redo" => hold * 1000,
                _ => 510,
            }))
            .await;
        let palette = matches!(step, "field-frame" | "query" | "choose");
        let Ok(Some((window, pos, mut state, focus, search))) = this.update(cx, |app, cx| {
            use cue_replay::Input;
            let input = match step {
                "voice" => Input::Voice,
                "open" => Input::Control(8),
                _ => Input::Observe,
            };
            let (window, pos, mut state) = cue_replay::observe(app, step, input, palette)?;
            app.story_lab_window(".mags-camera-shortcuts")?;
            let (root, _, _) = app.cutscene_ui.transport.source.as_ref()?;
            let marker = root
                .join(".mags-camera-shortcuts")
                .symlink_metadata()
                .ok()?;
            if !marker.is_file()
                || marker.len() != 0
                || root.canonicalize().ok().as_ref() != Some(root)
                || studio_core::config::studio_config_dir()
                    != Some(root.parent()?.join("preferences/gamedev-studio"))
                || app.palette_input.read(cx).composition_pending()
            {
                return None;
            }
            let hit = if step == "choose" {
                let matches = app.palette_matches(cx);
                let item = &matches.get(app.palette_sel?)?.item;
                if item.cmd != crate::app::palette::Cmd::Editor(Command::CameraCue(true))
                    || item.label != QUERY
                {
                    return None;
                }
                Some(item.keys.clone())
            } else {
                None
            };
            state["input"] = chord.into();
            state["paletteKeys"] = serde_json::json!(hit);
            state["held"] = step.starts_with("held-").into();
            state["preferText"] = (step == "ime-cue").into();
            state["menu"] = serde_json::Value::Null;
            Some((
                window,
                pos,
                state,
                app.focus.clone(),
                app.palette_input.clone(),
            ))
        }) else {
            eprintln!("MAGS_CAMERA_CUES_ABORT shortcut scope {step}");
            return;
        };
        if *owner.get_or_insert(window) != window {
            eprintln!("MAGS_CAMERA_CUES_ABORT replaced shortcut window");
            return;
        }
        let routed = cx.update_window(window, |_, w, cx| {
            let field = search.read(cx).focus_handle().is_focused(w);
            let root = focus.is_focused(w);
            if !w.is_window_active()
                || cx.active_window() != Some(window)
                || w.modifiers().modified()
                || w.pending_input().is_some()
                || field != palette
                || root && field
                || (!matches!(step, "voice" | "open") && !palette && !root)
            {
                return false;
            }
            state["windowActive"] = true.into();
            state["root"] = root.into();
            state["field"] = field.into();
            match chord {
                "click-voice" | "click-camera" => {
                    let size = w.viewport_size();
                    if pos.x < px(8.)
                        || pos.y < px(12.)
                        || pos.x > size.width - px(8.)
                        || pos.y > size.height - px(40.)
                    {
                        return false;
                    }
                    super::super::check::click(pos, w, cx);
                }
                "menu-previous" => {
                    let Some((title, action)) = menu_previous(cx) else {
                        return false;
                    };
                    state["menu"] = title.into();
                    w.dispatch_action(action, cx);
                }
                "type" => search.update(cx, |input, cx| {
                    input.replace_text_in_range(None, QUERY, w, cx)
                }),
                "observe" => (),
                _ => {
                    let Ok(keystroke) = Keystroke::parse(chord) else {
                        return false;
                    };
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: keystroke.clone(),
                            is_held: step.starts_with("held-"),
                            prefer_character_input: step == "ime-cue",
                        }),
                        cx,
                    );
                    w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                }
            }
            true
        });
        if !matches!(routed, Ok(true)) {
            eprintln!("MAGS_CAMERA_CUES_ABORT shortcut input {step}");
            return;
        }
        println!("MAGS_CAMERA_CUES {state}");
    }
    println!("MAGS_CAMERA_CUES_DONE");
}
