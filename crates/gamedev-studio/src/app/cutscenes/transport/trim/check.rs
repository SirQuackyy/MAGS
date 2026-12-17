//! Replay actual GPUI input against a designated, disconnected write lab.
use super::*;
use gpui::{AppContext, Keystroke, PlatformInput};
use std::time::Duration;

impl StudioApp {
    pub(in crate::app) fn check_story_trim(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let camera_mode = std::env::var("MAGS_CAMERA_KEYS").as_deref() == Ok("1");
    if let Some(mode) = std::env::var_os("MAGS_SHOT_REPLAY") {
        // A malformed filmstrip trial must never enter a script-saving driver.
        if mode == "1" && ["MAGS_CUE_ALIGN", "MAGS_CUE_LANE", "MAGS_CAMERA_KEYS", "MAGS_STORY_SUBTITLES",
            "MAGS_CAMERA_CUES", "MAGS_CAMERA_CURVES", "MAGS_CAMERA_EXACT", "MAGS_CAMERA_DUPLICATE",
            "MAGS_CAMERA_FRAME_CHECK"].iter().all(|key| std::env::var_os(key).is_none())
        {
            filmstrip::check::run(this, cx).await;
        }
        cx.update(|app| app.quit());
        return;
    }
    if std::env::var_os("MAGS_CUE_ALIGN").is_some() || std::env::var_os("MAGS_CUE_LANE").is_some() {
        // Unknown or conflicting flags must never enter the script-saving fixture.
        if std::env::var("MAGS_CUE_ALIGN").as_deref() == Ok("1") && ["MAGS_STORY_SUBTITLES", "MAGS_CAMERA_KEYS", "MAGS_CAMERA_CUES",
            "MAGS_CAMERA_CURVES", "MAGS_CAMERA_EXACT", "MAGS_CAMERA_DUPLICATE", "MAGS_CAMERA_FRAME_CHECK"]
            .iter().all(|key| std::env::var_os(key).is_none())
        {
            align::replay::run(this, cx).await;
        }
        cx.update(|app| app.quit());
        return;
    }
    if let Some(mode) = std::env::var_os("MAGS_STORY_SUBTITLES") {
        // Isolate this read-only transport trial from the script-saving modes.
        if mode == "1" && !camera_mode && ["MAGS_CAMERA_CUES", "MAGS_CAMERA_CURVES",
            "MAGS_CAMERA_EXACT", "MAGS_CAMERA_DUPLICATE", "MAGS_CAMERA_FRAME_CHECK"]
            .iter().all(|key| std::env::var_os(key).is_none())
        {
            captions::check::run(this, cx).await;
        }
        cx.update(|app| app.quit());
        return;
    }
    if let Some(mode) = std::env::var_os("MAGS_CAMERA_CUES") {
        // Never fall through to the script-saving replay on a malformed flag.
        if camera_mode && std::env::var_os("MAGS_CAMERA_EXACT").is_none()
            && std::env::var_os("MAGS_CAMERA_CURVES").is_none()
        {
            if mode == "1" {
                camera::cue_replay::run(this, cx).await;
            } else if mode == "shortcuts" && ["MAGS_CAMERA_DUPLICATE", "MAGS_CAMERA_FRAME_CHECK",
                "MAGS_CAMERA_KEY_FILTER", "MAGS_CAMERA_GRAPH"].iter().all(|k| std::env::var_os(k).is_none())
            {
                camera::shortcut_replay::run(this, cx).await;
            } else if mode == "drag" && std::env::var_os("MAGS_CAMERA_DUPLICATE").is_none()
                && std::env::var_os("MAGS_CAMERA_FRAME_CHECK").is_none()
            {
                camera::drag_replay::run(this, cx).await;
            } else if mode == "easing" && ["MAGS_CAMERA_DUPLICATE", "MAGS_CAMERA_FRAME_CHECK",
                "MAGS_CAMERA_KEY_FILTER", "MAGS_CAMERA_GRAPH"].iter().all(|k| std::env::var_os(k).is_none())
            {
                camera::ease_replay::run(this, cx).await;
            } else if mode == "channels" {
                camera::readback::channel_replay::run(this, cx).await;
            }
        }
        cx.update(|app| app.quit());
        return;
    }
    let duplicate = std::env::var_os("MAGS_CAMERA_DUPLICATE");
    if std::env::var_os("MAGS_CAMERA_EXACT").is_some() || duplicate.is_some() {
        if matches!(std::env::var("MAGS_CAMERA_EXACT").as_deref(), Ok("path" | "retime" | "distance")) {
            if camera_mode && ["MAGS_CAMERA_CURVES", "MAGS_CAMERA_DUPLICATE",
                "MAGS_CAMERA_FRAME_CHECK", "MAGS_CAMERA_KEY_FILTER", "MAGS_CAMERA_GRAPH"]
                .iter().all(|key| std::env::var_os(key).is_none())
            {
                camera::exact_replay::run(this, cx, false, true).await;
            }
            cx.update(|app| app.quit());
            return;
        }
        // Keep EXACT=1 for older peers. A malformed pose replay must never
        // fall through to the normal script-saving camera driver.
        if camera_mode && std::env::var_os("MAGS_CAMERA_CURVES").is_none()
            && std::env::var("MAGS_CAMERA_EXACT").as_deref() == Ok("1")
            && duplicate.as_ref().is_none_or(|mode| mode == "1")
        {
            camera::exact_replay::run(this, cx, duplicate.is_some(), false).await;
        }
        cx.update(|app| app.quit());
        return;
    }
    let curves = camera_mode && std::env::var("MAGS_CAMERA_CURVES").as_deref() == Ok("1");
    let curve_steps;
    let steps = if curves {
        let mut replay = camera::check::STEPS.to_vec();
        let pos = replay.iter().position(|s| s.0 == "preview").unwrap();
        replay.splice(pos..pos, [
            ("linear", "", 29),
            ("linear-preview", "-", 0),
            ("hold", "", 30),
            ("hold-preview", "-", 0),
            ("again", "", 30),
            ("undo-mode", "ctrl-z", 0),
            ("redo-mode", "ctrl-shift-z", 0),
        ]);
        curve_steps = replay;
        curve_steps.as_slice()
    } else if camera_mode {
        camera::check::STEPS
    } else {
        &[
            ("voice", "", 8),
            ("arm", "", 0),
            ("right", "right", 0),
            ("undo", "ctrl-z", 0),
            ("redo", "ctrl-shift-z", 0),
            ("stay", "down", 0),
            ("palette", "ctrl-k", 0),
            ("palette-right", "right", 0),
            ("dismiss", "escape", 0),
            ("discard", "escape", 0),
            ("edit-again", "", 0),
            ("left", "left", 0),
            ("save", "", 7),
            ("motion", "", 9),
            ("edit-motion", "", 0),
            ("length", "", 1),
            ("shorten", "left", 0),
            ("race", "-", 0),
            ("stale-save", "ctrl-s", 0),
            ("cancel", "", 6),
            ("finish", "-", 0),
        ]
    };
    for &(step, key, hit) in steps {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "voice" | "open" => 2450,
                "hold" | "again" if curves => 2100,
                "save" if camera_mode => 2100,
                "reopen" => 1400,
                "stale-save" => 1600,
                "undo" | "race" => 1100,
                _ => 580,
            }))
            .await;
        let Ok(Some((handle,where_)))=this.update(cx,|app,_|{
            let (window, scene)=app.trim_lab_window()?;
            if camera_mode {
                app.story_lab_window(".mags-camera-test")?;
                if curves { app.story_lab_window(".mags-camera-curves")?; }
                return Some((window, camera::check::observe(app, scene, step, key, hit)?));
            }
            let t=&app.cutscene_ui.transport;
            let (_,_,p)=t.source.as_ref()?;
            let d=t.draft.as_ref();
            let target=if key!=""{point(px(0.),px(0.))}
                else if hit<8 {t.targets[hit].get()?.center()}
                else{
                    let lane=if hit==8{Lane::Voice}else{Lane::Animation};
                    let b=t.ruler.get()?;
                    let m=t.tracks.events.iter().find(|m|m.lane==lane)?;
                    point(b.origin.x+b.size.width*(m.time / p.duration) as f32,
                        b.origin.y+px(t.tracks.row(lane)+8.))
                };
            println!("MAGS_TRIM {}",serde_json::json!({
                "before":step,"cue":t.selected_event().map(|m|m.title(p)),
                "voice":p.audio.first()?.time, "line":p.signals.iter().find(|s|s.name=="Line.beacon_lit")?.time,
                "light":p.signals.iter().find(|s|s.name=="Light")?.time,
                "motion":p.animations.first()?.time,"duration":p.animations.first()?.duration,
                "active":d.is_some(),"length":d.and_then(Draft::timing).is_some_and(|d|d.length),
                "stale":d.is_some_and(|d|d.stale),"palette":app.palette_open,
                "scene":scene,"busy":app.cutscene_ui.busy.is_some(),"notice":t.notice
            }));
            Some((window,target))
        })else{break;};
        if key == "-" {
            continue;
        }
        let _ = cx.update_window(handle, |_, w, cx| {
            if !key.is_empty() {
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                return;
            }
            click(where_, w, cx);
        });
    }
    cx.update(|app| app.quit());
}

pub(in crate::app::cutscenes::transport) fn click(position: gpui::Point<Pixels>, w: &mut gpui::Window, cx: &mut gpui::App) {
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
            first_mouse: false,
            click_count: 1,
            modifiers: Default::default(),
        }),
        cx,
    );
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position,
            button,
            click_count: 1,
            modifiers: Default::default(),
        }),
        cx,
    );
}
