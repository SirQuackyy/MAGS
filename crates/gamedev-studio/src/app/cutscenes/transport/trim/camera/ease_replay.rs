//! Opt-in, disconnected interval checks. Every change is via the painted
//! camera controls. The final Escape discards the draft without saving.
use super::*;
use gpui::{AppContext, Keystroke};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Input {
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
    app.story_lab_window(".mags-camera-ease")?;
    let t = &app.cutscene_ui.transport;
    let (root, rel, plan) = t.source.as_ref()?;
    let shot = plan.shots.first()?;
    let doc = app.cutscene_ui.revision.as_ref()?;
    let d = t.draft.as_ref();
    let c = d.and_then(Draft::camera);
    if !scene
        || app.palette_open
        || app.cutscene_ui.busy.is_some()
        || t.started.is_some()
        || !app.cutscene_ui.current(doc)
        || !doc.matches_disk()
        || t.mix.open
        || t.dragging
        || t.shot() != 0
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
        || [".mags-disposable", ".mags-trim-test", ".mags-camera-ease"]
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
        || shot.id != "approach"
        || shot.start != 0.
        || shot.clip_start != 0.
        || shot.end != 2.4
        || d.is_some_and(|d| d.stale)
        || c.is_some() != d.is_some()
        || c.is_none() != matches!(step, "open" | "finish")
        || c.is_some_and(|c| {
            c.index != 0
                || c.review.is_some()
                || c.drag.is_some()
                || c.exact.is_some()
                || c.frame.imported.is_some()
                || c.ruler.get().is_none()
        })
    {
        return None;
    }
    let mut point = gpui::point(px(0.), px(0.));
    let (input, xy) = match action {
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
    let draft = c.map(|s| {
        let f = &s.frame;
        serde_json::json!({
            "cursor":f.cursor,"sample":f.sample(f.cursor),"selected":f.selected,
            "undo":s.undo.len(),"redo":s.redo.len(),"eased":f.eased(),"keys":f.keys,
            "dirty":s.modified(f),"curve":f.interpolation.name(),"pair":f.interval().map(|(i,_)|i)
        })
    });
    Some((
        window,
        point,
        serde_json::json!({
            "before":step, "scene":scene,"shot":shot.id, "active":c.is_some(),"draft":draft,
            "keys":shot.camera.keys,"curve":shot.camera_interpolation.name(),"action":input,"xy":xy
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
    let steps = [
        ("open", Click(8)),
        ("quarter", Click(1)),
        ("ease-preview", Observe),
        ("linear", Click(29)),
        ("hold", Click(30)),
        ("auto", Click(28)),
        ("middle", Click(2)),
        ("late", Click(7)),
        ("return", Click(1)),
        ("insert", Click(9)),
        ("nearby", Click(2)),
        ("undo", Key("ctrl-z")),
        ("probe-redo", Click(7)),
        ("redo", Key("ctrl-shift-z")),
        ("last", Key("down")),
        ("look-back", Click(2)),
        ("discard", Key("escape")),
        ("finish", Observe),
    ];
    let mut owner = None;
    for (step, action) in steps {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "open" => 2650,
                "quarter" => 1050,
                "linear" => 1000 * preview,
                _ => 640,
            }))
            .await;
        if let Click(slot) = action {
            // A previous rendering of a button must never supply the hit.
            let cleared = this.update(cx, |app, cx| {
                app.trim_lab_window()?;
                app.story_lab_window(".mags-camera-ease")?;
                app.cutscene_ui.transport.targets.get(slot)?.set(None);
                cx.notify();
                Some(())
            });
            if !matches!(cleared, Ok(Some(()))) {
                eprintln!("MAGS_CAMERA_EASE_ABORT {step} refresh");
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
        }
        let Ok(Some((window, point, mut row))) =
            this.update(cx, |app, _| measure(app, step, action))
        else {
            eprintln!("MAGS_CAMERA_EASE_ABORT {step} target");
            return;
        };
        if *owner.get_or_insert(window) != window {
            eprintln!("MAGS_CAMERA_EASE_ABORT {step} window");
            return;
        }
        let delivered = cx.update_window(window, |_, w, cx| {
            let size = w.viewport_size();
            if !w.is_window_active()
                || cx.active_window() != Some(window)
                || w.modifiers().modified()
                || w.pending_input().is_some()
                || (matches!(action, Click(_))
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
                Click(_) => super::super::check::click(point, w, cx),
                Observe => {}
            }
            true
        });
        if !matches!(delivered, Ok(true)) {
            eprintln!("MAGS_CAMERA_EASE_ABORT {step} focus");
            return;
        }
        println!("MAGS_CAMERA_EASE {row}");
    }
    println!("MAGS_CAMERA_EASE_DONE");
}
