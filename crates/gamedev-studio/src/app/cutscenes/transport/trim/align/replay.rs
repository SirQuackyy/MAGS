//! Opt-in, disconnected cue alignment. All edits go through measured
//! storyboard controls. The final Escape discards the draft without saving.
use super::*;
use gpui::{AppContext, Keystroke};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Input {
    Marker(Lane),
    CameraMark,
    Click(usize),
    Key(&'static str),
    Observe,
}

fn measure(
    app: &StudioApp,
    step: &'static str,
    action: Input,
) -> Option<(
    gpui::AnyWindowHandle,
    gpui::Point<Pixels>,
    serde_json::Value,
)> {
    let (window, scene) = app.trim_lab_window()?;
    app.story_lab_window(".mags-cue-align")?;
    let t = &app.cutscene_ui.transport;
    let (root, rel, plan) = t.source.as_ref()?;
    let shot = plan.shots.get(1)?;
    let doc = app.cutscene_ui.revision.as_ref()?;
    let d = t.draft.as_ref();
    let timing = d.and_then(Draft::timing);
    let camera = d.and_then(Draft::camera);
    let lane = step.starts_with("lane-");
    if std::env::var_os("MAGS_CUE_LANE").is_some() {
        app.story_lab_window(".mags-cue-lane")?;
        let marker = root.join(".mags-cue-lane").symlink_metadata().ok()?;
        if !marker.is_file() || marker.len() != 0 {
            return None;
        }
    }
    if !scene
        || app.palette_open
        || app.cutscene_ui.busy.is_some()
        || t.started.is_some()
        || !app.cutscene_ui.current(doc)
        || !doc.matches_disk()
        || t.mix.open
        || t.dragging
        || t.shot() != usize::from(step != "voice")
        || t.notice.is_some()
        || root != &PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB")?)
        || root.canonicalize().ok()?.as_path() != root.as_path()
        || root.file_name()?.to_str()? != "Project"
        || [
            ".git",
            "ProjectSettings",
            ".mags-camera-test",
            "Library/AgentBridge/heartbeat.json",
        ]
        .iter()
        .any(|name| root.join(name).symlink_metadata().is_ok())
        || [".mags-disposable", ".mags-trim-test", ".mags-cue-align"]
            .iter()
            .any(|name| {
                !root
                    .join(name)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == 0)
            })
        || rel != "Design/cutscenes/pier-lights.toml"
        || plan.name != "pier-lights"
        || plan.shots.len() != 3
        || shot.id != "beacon"
        || shot.start != 2.4
        || shot.clip_start != 2.
        || shot.end != 7.4
        || d.is_some_and(|d| d.stale)
        || camera.is_some() != matches!(step, "lane-editor" | "lane-close")
        || d.is_some() != (camera.is_some() || timing.is_some())
        || timing.is_none()
            != (lane
                || matches!(
                    step,
                    "voice" | "edit-voice" | "animation" | "edit-motion" | "finish"
                ))
        || timing.is_some_and(|d| d.review.is_some() || d.frame.imported.is_some())
        || plan.audio.len() != 2
        || plan.animations.len() != 1
        || plan.animations[0].target != "Lamp"
        || plan.animations[0].clip != "Assets/Pulse.anim"
        || plan.audio[0].line != "beacon_lit"
    {
        return None;
    }
    let mut point = gpui::point(px(0.), px(0.));
    let (input, xy) = match action {
        Input::CameraMark => {
            let b = t.ruler.get()?;
            // Use the independent expected projection (400 ms pre-roll).
            // Deriving the hit from the selection would mask clock errors.
            point = gpui::point(
                b.origin.x + b.size.width * (2.984 / plan.duration) as f32,
                b.origin.y + px(t.tracks.row(Lane::Camera) + 14.),
            );
            (
                serde_json::json!("key-tick"),
                Some([f32::from(point.x), f32::from(point.y)]),
            )
        }
        Input::Marker(lane) => {
            let b = t.ruler.get()?;
            let m = t.tracks.events.iter().find(|m| m.lane == lane)?;
            point = gpui::point(
                b.origin.x + b.size.width * (m.time / plan.duration) as f32,
                b.origin.y + px(t.tracks.row(lane) + 8.),
            );
            (
                serde_json::json!(m.style().0),
                Some([f32::from(point.x), f32::from(point.y)]),
            )
        }
        Input::Click(i) => {
            let bounds = t.targets.get(i)?.get()?;
            point = bounds.center();
            let viewport = app.nav.sections.scroll.bounds();
            if bounds.size.width < px(9.)
                || bounds.size.height < px(9.)
                || point.x <= viewport.left() + px(3.)
                || point.x >= viewport.right() - px(3.)
                || point.y <= viewport.top() + px(3.)
                || point.y >= viewport.bottom() - px(3.)
            {
                return None;
            }
            (
                serde_json::json!(i),
                Some([f32::from(point.x), f32::from(point.y)]),
            )
        }
        Input::Key(k) => (serde_json::json!(k), None),
        Input::Observe => (serde_json::Value::Null, None),
    };
    let draft = if let Some(d) = timing {
        let selected = t.selected_event()?;
        let point = d.boundary(selected);
        let guide = d.source.guide.as_ref()?;
        Some(serde_json::json!({
            "keys":d.aligning,"length":d.length,"at":point,
            "guide":guide.summary(point),"times":d.times(),
            "undo":d.undo.len(),"redo":d.redo.len(),"dirty":d.modified(),
            "previous":d.destination(plan,selected,false).ok().map(|v|v.at),
            "next":d.destination(plan,selected,true).ok().map(|v|v.at)
        }))
    } else {
        None
    };
    let voice = plan.audio.first()?;
    let motion = plan.animations.first()?;
    let line = plan
        .signals
        .iter()
        .find(|s| s.kind == "line" && s.name == "Line.beacon_lit")?;
    let light = plan.signals.iter().find(|s| s.name == "Light")?;
    Some((
        window,
        point,
        serde_json::json!({
            "before":step,"scene":scene,"shot":t.shot(),"action":input,"xy":xy,
            "key":t.key_lane.current().map(|m| serde_json::json!([m.shot,m.index,m.time,m.local,m.offset])),
            "editor":camera.and_then(camera::check::lane_editor),
            "draft":draft,"selected":t.selected_event().map(|m|m.style().0),
            "voice":voice.time,"line":line.time,"light":light.time,"motion":motion.time,
            "duration":motion.duration,"keys":shot.camera.keys,"position":t.position(),
        }),
    ))
}

pub(in crate::app::cutscenes::transport::trim) async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) {
    use Input::*;
    let preview = std::env::var("MAGS_CAMERA_PREVIEW_SECONDS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(4)
        .clamp(1, 15);
    let mut steps = vec![
        ("voice", Marker(Lane::Voice)),
        ("edit-voice", Click(0)),
        ("show-voice", Click(8)),
        ("blocked", Click(9)),
        ("next-key", Click(10)),
        ("voice-preview", Observe),
        ("undo", Key("ctrl-z")),
        ("redo", Key("ctrl-shift-z")),
        ("return", Click(9)),
        ("discard-voice", Key("escape")),
        ("animation", Marker(Lane::Animation)),
        ("edit-motion", Click(0)),
        ("length", Click(1)),
        ("show-motion", Click(8)),
        ("earlier-end", Click(9)),
        ("motion-preview", Observe),
        ("undo-limit", Key("ctrl-z")),
        ("redo-limit", Key("ctrl-shift-z")),
        ("start", Click(1)),
        ("later-start", Click(10)),
        ("discard-motion", Key("escape")),
        ("finish", Observe),
    ];
    if let Some(value) = std::env::var_os("MAGS_CUE_LANE") {
        if value != "1" {
            eprintln!("MAGS_CUE_ALIGN_ABORT lane flag");
            return;
        }
        steps.extend([
            ("lane-hit", CameraMark),
            ("lane-preview", Observe),
            ("lane-next", Click(29)),
            ("lane-back", Click(28)),
            ("lane-open", Click(8)),
            ("lane-editor", Observe),
            ("lane-close", Key("escape")),
            ("lane-first", Click(28)),
            ("lane-cue", Key("down")),
            ("lane-frame", Key("right")),
            ("lane-finish", Observe),
        ]);
    }
    let mut owner = None;
    for (step, action) in steps {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "voice" => 2650,
                "animation" => 1050,
                "undo" | "undo-limit" | "lane-next" | "lane-close" => 1000 * preview,
                _ => 640,
            }))
            .await;
        if let Click(slot) = action {
            // A previous rendering of a button must never supply the hit.
            let cleared = this.update(cx, |app, cx| {
                app.trim_lab_window()?;
                app.story_lab_window(".mags-cue-align")?;
                app.cutscene_ui.transport.targets.get(slot)?.set(None);
                cx.notify();
                Some(())
            });
            if !matches!(cleared, Ok(Some(()))) {
                eprintln!("MAGS_CUE_ALIGN_ABORT {step} refresh");
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
        }
        let Ok(Some((window, point, mut row))) =
            this.update(cx, |app, _| measure(app, step, action))
        else {
            eprintln!("MAGS_CUE_ALIGN_ABORT {step} target");
            return;
        };
        if *owner.get_or_insert(window) != window {
            eprintln!("MAGS_CUE_ALIGN_ABORT {step} window");
            return;
        }
        let delivered = cx.update_window(window, |_, w, cx| {
            let size = w.viewport_size();
            if !w.is_window_active()
                || cx.active_window() != Some(window)
                || w.modifiers().modified()
                || w.pending_input().is_some()
                || (matches!(action, Click(_) | Marker(_) | CameraMark)
                    && (point.x <= px(10.)
                        || point.x >= size.width - px(10.)
                        || point.y <= px(10.)
                        || point.y >= size.height - px(35.)))
            {
                return false;
            }
            row["viewport"] = serde_json::json!([f32::from(size.width), f32::from(size.height)]);
            row["windowActive"] = true.into();
            match action {
                Key(k) => {
                    w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
                }
                Click(_) | Marker(_) | CameraMark => super::super::check::click(point, w, cx),
                Observe => {}
            }
            true
        });
        if !matches!(delivered, Ok(true)) {
            eprintln!("MAGS_CUE_ALIGN_ABORT {step} focus");
            return;
        }
        println!("MAGS_CUE_ALIGN {row}");
    }
    println!("MAGS_CUE_ALIGN_DONE");
}
