//! Disconnected, silent board review. The only commands are measured clicks
//! and Right sent through the owning GPUI window. No Save or Unity routes.
use super::*;
use gpui::{AppContext, Keystroke};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Input {
    Click(usize),
    Right,
    Observe,
}
type Sample = (
    gpui::AnyWindowHandle,
    gpui::Point<Pixels>,
    serde_json::Value,
);

fn measure(app: &StudioApp, step: &str, input: Input) -> Option<Sample> {
    let (window, scene) = app.trim_lab_window()?;
    app.story_lab_window(".mags-shot-replay")?;
    let ui = &app.cutscene_ui;
    let t = &ui.transport;
    let (root, rel, p) = t.source.as_ref()?;
    let doc = ui.revision.as_ref()?;
    if !scene
        || app.palette_open
        || ui.busy.is_some()
        || t.trim_active()
        || t.dragging
        || t.mix.open
        || t.notice.is_some()
        || !ui.current(doc)
        || !doc.matches_disk()
        || root != &PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB")?)
        || root.canonicalize().ok()?.as_path() != root
        || root.file_name()? != "Project"
        || [
            ".git",
            "ProjectSettings",
            ".mags-camera-test",
            "Library/AgentBridge/heartbeat.json",
        ]
        .iter()
        .any(|k| root.join(k).symlink_metadata().is_ok())
        || [".mags-disposable", ".mags-trim-test", ".mags-shot-replay"]
            .iter()
            .any(|k| {
                !root
                    .join(k)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == 0)
            })
        || rel != "Design/cutscenes/pier-lights.toml"
        || p.name != "pier-lights"
        || p.shots.len() != 3
        || p.shots[0].id != "approach"
        || p.shots[1].id != "beacon"
        || p.shots[2].id != "return"
        || p.shots[1].start != 2.417
        || p.shots[1].clip_start != 2.017
        || p.shots[1].end != 7.417
        || t.filmstrip != !matches!(step, "show" | "finish")
        || t.repeating() != matches!(step, "start" | "near-end" | "wrapped" | "pause")
        || t.started.is_some() != t.repeating()
    {
        return None;
    }
    let boards: Vec<_> = t.boards.iter().map(Option::is_some).collect();
    if boards != [true, true, false] {
        return None;
    }
    let mut point = point(px(0.), px(0.));
    let (action, xy) = match input {
        Input::Click(slot) => {
            let rect = t.targets.get(slot)?.get()?;
            let viewport = app.nav.sections.scroll.bounds();
            point = rect.center();
            if rect.size.width < px(9.)
                || rect.size.height < px(9.)
                || point.x <= viewport.left() + px(3.)
                || point.x >= viewport.right() - px(3.)
                || point.y <= viewport.top() + px(3.)
                || point.y >= viewport.bottom() - px(3.)
            {
                return None;
            }
            (
                serde_json::json!(slot),
                Some([f32::from(point.x), f32::from(point.y)]),
            )
        }
        Input::Right => (serde_json::json!("right"), None),
        Input::Observe => (serde_json::Value::Null, None),
    };
    Some((
        window,
        point,
        serde_json::json!({
            "before":step,"action":action,"xy":xy,"scene":scene,"boards":boards,"strip":t.filmstrip,
            "shot":t.shot(),"frame":t.frame,"time":t.position(),"lane":t.selected_event().map(|m|m.style().0),
            "repeat":t.repeating(),"elapsedMs":t.started.map(|v|v.since.elapsed().as_millis() as u64),
            "mix":t.mix.open,"draft":t.trim_active()
        }),
    ))
}

pub(in crate::app::cutscenes::transport) async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) {
    use Input::*;
    let mut owner = None;
    for (step, input, wait) in [
        ("show", Click(23), 2600),
        ("second", Click(26), 700),
        ("boards", Observe, 750),
        ("frame", Right, 6000),
        ("back-to-cut", Click(26), 650),
        ("loop", Click(24), 650),
        ("start", Observe, 630),
        ("near-end", Observe, 4300),
        ("wrapped", Observe, 5550),
        ("pause", Click(24), 6100),
        ("settled", Observe, 730),
        ("missing", Click(27), 500),
        ("empty", Observe, 600),
        ("first", Click(25), 6000),
        ("names", Click(23), 600),
        ("finish", Observe, 600),
    ] {
        let mut wait = Duration::from_millis(wait);
        if matches!(step, "start" | "near-end" | "wrapped" | "pause") {
            // Anchor each witness to the loop's actual epoch. Waiting a
            // second time from the previous sample would accumulate jitter.
            let Ok(Some(since)) = this.update(cx, |app, _| {
                app.cutscene_ui.transport.started.map(|clock| clock.since)
            }) else {
                eprintln!("MAGS_SHOTS_ABORT {step} clock");
                return;
            };
            wait = wait.saturating_sub(since.elapsed());
        }
        cx.background_executor().timer(wait).await;
        if let Click(slot) = input {
            let fresh = this.update(cx, |app, cx| {
                app.trim_lab_window()?;
                app.story_lab_window(".mags-shot-replay")?;
                app.cutscene_ui.transport.targets.get(slot)?.set(None);
                cx.notify();
                Some(())
            });
            if !matches!(fresh, Ok(Some(()))) {
                eprintln!("MAGS_SHOTS_ABORT {step} refresh");
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
        }
        let Ok(Some((window, point, mut row))) =
            this.update(cx, |app, _| measure(app, step, input))
        else {
            eprintln!("MAGS_SHOTS_ABORT {step} state");
            return;
        };
        if *owner.get_or_insert(window) != window {
            eprintln!("MAGS_SHOTS_ABORT {step} window");
            return;
        }
        let result = cx.update_window(window, |_, w, cx| {
            let size = w.viewport_size();
            if !w.is_window_active()
                || cx.active_window() != Some(window)
                || w.modifiers().modified()
                || w.pending_input().is_some()
                || (matches!(input, Click(_))
                    && (point.x <= px(10.)
                        || point.x >= size.width - px(10.)
                        || point.y <= px(10.)
                        || point.y >= size.height - px(35.)))
            {
                return false;
            }
            row["viewport"] = serde_json::json!([f32::from(size.width), f32::from(size.height)]);
            row["windowActive"] = true.into();
            match input {
                Click(_) => trim::check::click(point, w, cx),
                Right => {
                    w.dispatch_keystroke(Keystroke::parse("right").unwrap(), cx);
                }
                Observe => {}
            }
            true
        });
        if !matches!(result, Ok(true)) {
            eprintln!("MAGS_SHOTS_ABORT {step} focus");
            return;
        }
        println!("MAGS_SHOTS {row}");
    }
    println!("MAGS_SHOTS_DONE");
}
