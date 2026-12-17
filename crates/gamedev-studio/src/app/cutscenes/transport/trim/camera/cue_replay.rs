//! Debug-only GPUI clicks on the waveform, camera ruler and rendered buttons.
//! No save, text injection, live Editor, system input or clipboard access.
use super::*;
use gpui::{AppContext, Keystroke};
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) enum Input {
    Voice,
    Control(usize),
    Frame(bool),
    Ruler(f32),
    Key(&'static str),
    Observe,
}

pub(super) fn observe(
    app: &StudioApp,
    step: &str,
    input: Input,
    palette: bool,
) -> Option<(
    gpui::AnyWindowHandle,
    gpui::Point<Pixels>,
    serde_json::Value,
)> {
    let (window, scene) = app.trim_lab_window()?;
    app.story_lab_window(".mags-camera-test")?;
    app.story_lab_window(".mags-camera-cues")?;
    let t = &app.cutscene_ui.transport;
    let (root, rel, plan) = t.source.as_ref()?;
    let shot = plan.shots.get(1)?;
    if !scene
        || app.palette_open != palette
        || app.cutscene_ui.busy.is_some()
        || t.mix.open
        || t.started.is_some()
        || t.dragging
        || root != &PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB")?)
        || root.file_name()?.to_str()? != "Project"
        || root.join("ProjectSettings").exists()
        || root.join(".git").exists()
        || [
            ".mags-disposable",
            ".mags-camera-test",
            ".mags-trim-test",
            ".mags-camera-cues",
        ]
        .iter()
        .any(|m| !root.join(m).is_file() || root.join(m).is_symlink())
        || rel != "Design/cutscenes/pier-lights.toml"
        || shot.id != "beacon"
        || shot.start != 2.4
        || shot.clip_start != 2.0
        || plan.name != "pier-lights"
        || plan.shots.len() != 3
        || t.shot() != usize::from(step != "voice")
    {
        return None;
    }
    let draft = t.draft.as_ref();
    let c = draft.and_then(Draft::camera);
    if draft.is_some_and(|d| d.stale)
        || c.is_some_and(|c| {
            c.index != 1 || c.review.is_some() || c.exact.is_some() || c.frame.imported.is_some()
        })
        || c.is_some() != !matches!(step, "voice" | "open" | "finish")
        || c.is_some() != draft.is_some()
    {
        return None;
    }
    let frames = std::env::var_os("MAGS_CAMERA_FRAME_CHECK").is_some();
    if frames {
        app.story_lab_window(".mags-camera-frames")?;
        let mark = root.join(".mags-camera-frames").symlink_metadata().ok()?;
        if !mark.is_file()
            || mark.len() != 0
            || std::env::var("MAGS_CAMERA_FRAME_CHECK").as_deref() != Ok("1")
        {
            return None;
        }
    }
    let mut frame_hit = serde_json::Value::Null;
    let pos = match input {
        Input::Voice => {
            let b = t.ruler.get()?;
            let m = t.tracks.events.iter().find(|m| m.lane == Lane::Voice)?;
            point(
                b.origin.x + b.size.width * (m.time / plan.duration) as f32,
                b.origin.y + px(t.tracks.row(Lane::Voice) + 8.),
            )
        }
        Input::Control(slot) => t.targets.get(slot)?.get()?.center(),
        Input::Frame(forward) => {
            if !frames {
                return None;
            }
            // No extra targets in the product. On the fixed Beacon shot the
            // 52 px axis column fits all three labels. The first arrow begins
            // 60 px before the ruler. The next arrow ends just before ‹ Cue.
            let ruler = c?.ruler.get()?;
            let cue = t.targets[4].get()?;
            let y = cue.center().y;
            let back = ruler.left() - px(50.);
            let next = cue.left() - px(15.);
            if next - back < px(115.)
                || next - back > px(155.)
                || next >= ruler.right()
                || !(px(17.)..px(38.)).contains(&(ruler.top() - y))
            {
                return None;
            }
            let x = if forward { next } else { back };
            frame_hit = serde_json::json!({
                "forward":forward, "xy":[f32::from(x),f32::from(y)],
                "rulerLeft":f32::from(ruler.left()), "cueLeft":f32::from(cue.left()),
                "rulerTop":f32::from(ruler.top())
            });
            point(x, y)
        }
        Input::Ruler(y) => {
            let b = c?.ruler.get()?;
            let width = f32::from(b.size.width);
            if !width.is_finite() || width <= 48. {
                return None;
            }
            // Independent of the production hit test, at the 117 ms cue.
            point(
                b.origin.x + px(6. + 0.117 / 5. * (width - 12.)),
                b.origin.y + px(y),
            )
        }
        Input::Key(_) | Input::Observe => point(px(0.), px(0.)),
    };
    let cue = c.and_then(|s| {
        let index = s.current_cue()?;
        let m = s.cues[index].marker;
        Some((index, m.style().0, m.title(plan), m.time))
    });
    let mut state = serde_json::json!({
        "before":step, "scene":scene, "shot":t.shot(), "source":t.selected_event().map(|m| (m.style().0,m.time)),
        "active":c.is_some(), "cue":cue, "count":c.map(|c|c.cues.len()), "waveforms":app.storyboard_event().2,
        "cursor":c.map(|c|c.frame.cursor), "selected":c.map(|c|c.frame.selected),
        "dirty":c.map(|c|c.modified(&c.frame)), "keys":c.map(|c| &c.frame.keys),
        "undo":c.map(|c|c.undo.len()), "redo":c.map(|c|c.redo.len()),
        "planKeys":shot.camera.keys, "notice":t.notice, "busy":app.cutscene_ui.busy.is_some(),
        "playing":t.started.is_some(), "palette":app.palette_open, "stale":draft.is_some_and(|d|d.stale)
    });
    if frames {
        state["frameHit"] = frame_hit;
        state["badge"] = serde_json::json!(c.map(|c| panel::frame_badge(c.frame.cursor)));
    }
    Some((window, pos, state))
}

pub(in crate::app::cutscenes::transport::trim) async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) {
    use Input::*;
    let hold = std::env::var("MAGS_CAMERA_PREVIEW_SECONDS")
        .ok()
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(3)
        .clamp(1, 15);
    let frames = std::env::var_os("MAGS_CAMERA_FRAME_CHECK").is_some();
    let steps = if frames {
        &[
            ("voice", Voice),
            ("open", Control(8)),
            ("subframe-back", Frame(false)),
            ("insert", Control(9)),
            ("draft-next", Frame(true)),
            ("move", Control(10)),
            ("undo", Key("ctrl-z")),
            ("undo-back", Frame(false)),
            ("undo-next", Frame(true)),
            ("frame-preview", Observe),
            ("redo-back", Frame(false)),
            ("redo", Key("ctrl-shift-z")),
            ("discard", Key("escape")),
            ("finish", Observe),
        ][..]
    } else {
        &[
            ("voice", Voice),
            ("open", Control(8)),
            ("signal", Control(5)),
            ("tick-dialogue", Ruler(15.)),
            ("prev-disabled", Control(4)),
            ("tick-voice", Ruler(15.)),
            ("frame-grid", Ruler(7.)),
            ("previous", Control(4)),
            ("animation", Control(5)),
            ("trigger", Control(5)),
            ("trigger-preview", Observe),
            ("insert", Control(9)),
            ("occupied", Control(9)),
            ("dialogue", Control(5)),
            ("missing-audio", Control(5)),
            ("next-disabled", Control(5)),
            ("back", Control(4)),
            ("move", Control(10)),
            ("undo", Key("ctrl-z")),
            ("redo", Key("ctrl-shift-z")),
            ("discard", Key("escape")),
            ("finish", Observe),
        ][..]
    };
    let mut owner = None;
    for &(step, input) in steps {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "voice" => 2450,
                "open" => 1200,
                "insert" if !frames => hold * 1000,
                "redo-back" if frames => hold * 1000,
                _ => 630,
            }))
            .await;
        let Ok(Some((window, pos, mut state))) =
            this.update(cx, |app, _| observe(app, step, input, false))
        else {
            eprintln!("MAGS_CAMERA_CUES_ABORT {step}");
            return;
        };
        if frames && *owner.get_or_insert(window) != window {
            eprintln!("MAGS_CAMERA_CUES_ABORT changed window");
            return;
        }
        let delivered = cx.update_window(window, |_, w, cx| {
            if frames {
                let size = w.viewport_size();
                if !w.is_window_active()
                    || cx.active_window() != Some(window)
                    || w.modifiers().modified()
                    || w.pending_input().is_some()
                    || (matches!(input, Frame(_))
                        && (pos.x < px(10.)
                            || pos.y < px(14.)
                            || pos.x > size.width - px(10.)
                            || pos.y > size.height - px(44.)))
                {
                    return false;
                }
                state["viewport"] =
                    serde_json::json!([f32::from(size.width), f32::from(size.height)]);
                state["windowActive"] = true.into();
            }
            match input {
                Key(k) => {
                    w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
                }
                Observe => {}
                _ => super::super::check::click(pos, w, cx),
            }
            true
        });
        if !matches!(delivered, Ok(true)) {
            eprintln!("MAGS_CAMERA_CUES_ABORT {step}");
            return;
        }
        println!("MAGS_CAMERA_CUES {state}");
    }
    println!("MAGS_CAMERA_CUES_DONE");
}
