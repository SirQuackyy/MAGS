//! Disconnected caption lab only. The exerciser never dispatches Save, Build,
//! bridge requests, gameplay input, clipboard actions or system-wide input.
use super::*;
use gpui::{AppContext, Keystroke};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Input {
    Marker(tracks::Lane, usize),
    Control(usize),
    Arm,
    Key(&'static str),
    Observe,
}
type Sample = (
    gpui::AnyWindowHandle,
    Option<gpui::Point<Pixels>>,
    serde_json::Value,
);

fn observe(app: &StudioApp, name: &str, input: Input) -> Option<Sample> {
    let (window, scene) = app.trim_lab_window()?;
    let t = &app.cutscene_ui.transport;
    let (root, path, p) = t.source.as_ref()?;
    if !scene
        || app.palette_open
        || app.cutscene_ui.busy.is_some()
        || t.mix.open
        || t.started.is_some()
        || t.dragging
        || t.shot() != 0
        || t.notice.is_some()
        || root != &PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB")?)
        || root.file_name()? != "Project"
        || root.join(".git").exists()
        || path != "Design/cutscenes/MagsCameraImport.toml"
        || p.name != "MagsCameraImport"
        || p.shots.len() != 1
        || p.shots[0].id != "pier"
        || p.duration != 2.
        || p.signals.len() != 2
        || p.audio.len() != 1
        || p.animations.len() != 1
        || p.animations[0].clip != "Assets/MagsCameraAction.anim"
        || p.audio[0].path != "Assets/Cue.wav"
        || app
            .cutscene_ui
            .revision
            .as_ref()
            .is_none_or(|r| !r.matches_disk())
        || t.trim_active()
            != matches!(
                name,
                "move" | "draft-language" | "undo" | "redo" | "discard"
            )
        || t.captions.open == matches!(name, "voice" | "captions" | "finish")
        || t.captions.open && t.captions.catalog.as_ref().is_none_or(|v| v.is_err())
    {
        return None;
    }
    for marker in [".mags-disposable", ".mags-trim-test", ".mags-subtitle-test"] {
        let m = root.join(marker).symlink_metadata().ok()?;
        if !m.is_file() || m.len() != 0 {
            return None;
        }
    }
    let pos = match input {
        Input::Marker(lane, index) => {
            let b = t.ruler.get()?;
            let m = t
                .tracks
                .events
                .iter()
                .find(|m| m.lane == lane && m.index == index)?;
            Some(point(
                b.left() + b.size.width * (m.time / p.duration) as f32,
                b.top() + px(t.tracks.row(lane) + 8.),
            ))
        }
        Input::Control(slot) => Some(t.caption_targets.get(slot)?.get()?.center()),
        Input::Arm => Some(t.targets[0].get()?.center()),
        Input::Key(_) | Input::Observe => None,
    };
    let caption = if t.captions.open {
        let line = t.active_caption(p).ok()?;
        if t.captions.drawn.borrow().as_ref() != Some(&line) {
            return None;
        }
        Some(
            serde_json::json!({"heading":line.heading,"source":line.source,"text":line.text,"warning":line.warning}),
        )
    } else {
        None
    };
    let state = serde_json::json!({
        "before":name,"scene":scene,"frame":t.frame,"time":t.position(),
        "lane":t.selected_event().map(|m|format!("{:?}",m.lane)),
        "voice":p.audio[0].time,"line":p.signals[0].time,"other":p.signals[1].time,
        "motion":p.animations[0].time,"duration":p.animations[0].duration,
        "locale":t.captions.locale,"caption":caption,"draft":t.trim_active(),
        "position":pos.map(|p|[f32::from(p.x),f32::from(p.y)])
    });
    Some((window, pos, state))
}

pub(in crate::app::cutscenes::transport) async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) {
    use tracks::Lane::{Dialogue, Voice};
    use Input::*;
    let hold = std::env::var("MAGS_SUBTITLE_HOLD")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| (1..=12).contains(n))
        .unwrap_or(3);
    let mut owner = None;
    for (name, input) in [
        ("voice", Marker(Voice, 0)),
        ("captions", Control(TOGGLE)),
        ("english", Control(NEXT)),
        ("french", Control(NEXT)),
        ("preview", Observe),
        ("second", Marker(Dialogue, 1)),
        ("fallback", Control(NEXT)),
        ("reload", Control(REFRESH)),
        ("previous", Control(PREVIOUS)),
        ("first", Marker(Voice, 0)),
        ("arm", Arm),
        ("move", Key("right")),
        ("draft-language", Control(PREVIOUS)),
        ("undo", Key("ctrl-z")),
        ("redo", Key("ctrl-shift-z")),
        ("discard", Key("escape")),
        ("return", Control(PREVIOUS)),
        ("close", Control(TOGGLE)),
        ("finish", Observe),
    ] {
        let delay = match name {
            "voice" => 2600,
            "second" => hold * 1000,
            "english" | "previous" | "return" => 1050,
            _ => 530,
        };
        cx.background_executor()
            .timer(Duration::from_millis(delay))
            .await;
        let Ok(Some((window, pos, mut state))) = this.update(cx, |s, _| observe(s, name, input))
        else {
            eprintln!("MAGS_STORY_CC_ABORT {name} state or paint");
            return;
        };
        if *owner.get_or_insert(window) != window {
            eprintln!("MAGS_STORY_CC_ABORT {name} window");
            return;
        }
        let sent = cx.update_window(window, |_, w, cx| {
            let size = w.viewport_size();
            if !w.is_window_active()
                || cx.active_window() != Some(window)
                || w.modifiers().modified()
                || w.pending_input().is_some()
                || pos.is_some_and(|p| {
                    p.x < px(8.)
                        || p.y < px(12.)
                        || p.x > size.width - px(8.)
                        || p.y > size.height - px(40.)
                })
            {
                return false;
            }
            state["viewport"] = serde_json::json!([f32::from(size.width), f32::from(size.height)]);
            if let Some(pos) = pos {
                trim::check::click(pos, w, cx);
            } else if let Key(k) = input {
                w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
            }
            true
        });
        if !matches!(sent, Ok(true)) {
            eprintln!("MAGS_STORY_CC_ABORT {name} focus or target");
            return;
        }
        println!("MAGS_STORY_CC {state}");
    }
    println!("MAGS_STORY_CC_DONE");
}
