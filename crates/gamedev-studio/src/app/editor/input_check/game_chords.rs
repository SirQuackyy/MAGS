//! Optional addition to the sealed North Pier split replay. Keep the same
//! captured input frame, journal and W-down event. No extra Editor commands.
use super::*;
use gpui::{App, KeyDownEvent, KeyUpEvent, WeakEntity};

const CHORDS: &[&str] = &[
    "ctrl-w",
    "ctrl-a",
    "ctrl-s",
    "ctrl-d",
    "cmd-w",
    "cmd-a",
    "cmd-s",
    "cmd-d",
    "alt-w",
    "alt-a",
    "alt-s",
    "alt-d",
    "ctrl-shift-s",
    "cmd-shift-s",
    "held-w",
    "held-shift-d",
];

fn sample(this: &WeakEntity<StudioApp>, w: &Window, cx: &App) -> Option<(u64, u8, usize)> {
    let owner = this.upgrade()?;
    let app = owner.read(cx);
    let e = &app.editor;
    (app.movement_focused(w)
        && app.editor_visible()
        && cx.active_window() == Some(w.window_handle())
        && !w.modifiers().modified()
        && w.pending_input().is_none()
        && app.tab == Tab::Home
        && e.panel == Panel::Game
        && !e.busy
        && e.capture
        && e.game_ready()
        && !e.journal.browsing
        && e.camera_drag.is_none()
        && e.drag.is_none())
    .then_some((
        e.game.as_ref()?.seq,
        e.keys.load(Ordering::Acquire),
        e.journal.len(),
    ))
}

pub(super) fn check(this: &WeakEntity<StudioApp>, w: &mut Window, cx: &mut App) -> bool {
    let Some(owner) = this.upgrade() else {
        return false;
    };
    let app = owner.read(cx);
    if !frame_review::owner(app) {
        return false;
    }
    let Some((seq, 192, 3)) = sample(this, w, cx) else {
        return false;
    };
    // Disallow a profile remapping one of the probes onto Play/Pause/Step
    // before any event is sent, even in this disposable project.
    let mut probes = Vec::new();
    for &name in CHORDS {
        let held = name.starts_with("held-");
        let Ok(key) = Keystroke::parse(name.trim_start_matches("held-")) else {
            return false;
        };
        if matches!(
            profile::resolve(&key),
            Some(Command::Play | Command::Pause | Command::Step)
        ) {
            return false;
        }
        probes.push((name, key, held));
    }
    for (name, key, held) in probes {
        if sample(this, w, cx) != Some((seq, 192, 3)) {
            return false;
        }
        let down = w.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: key.clone(),
                is_held: held,
                prefer_character_input: false,
            }),
            cx,
        );
        let press = sample(this, w, cx);
        // Balance every press even if its immediate observation failed.
        let up = w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: key }), cx);
        let release = sample(this, w, cx);
        let (Some((a, before, count)), Some((b, after, end))) = (press, release) else {
            return false;
        };
        println!("MAGS_CAPTURE_CHORD {name} game={seq} down={before} up={after} events={count}/{end} consumed={}/{}",
            !down.propagate, !up.propagate);
        if a != seq
            || b != seq
            || before != 192
            || after != 192
            || count != 3
            || end != 3
            || down.propagate
            || up.propagate
        {
            return false;
        }
    }
    frame_review::owner(owner.read(cx))
}
