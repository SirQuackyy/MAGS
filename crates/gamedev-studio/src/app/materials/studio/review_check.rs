//! Exercise the real material sample and its read-only Review entry points.
use super::*;
use crate::app::editor::shortcuts::Command;
use anyhow::{Context as _, Result, ensure};
use gpui::{
    AppContext, AsyncApp, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    WeakEntity,
};
use std::time::{Duration, Instant};

pub(super) async fn run(app: WeakEntity<StudioApp>, cx: &mut AsyncApp) {
    if let Err(error) = replay(&app, cx).await {
        eprintln!("MAGS_MATERIAL_REVIEW_FAILED {error:#}");
    }
    cx.update(|app| app.quit());
}

async fn replay(app: &WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let root = app.update(cx, |app, _| app.output_root())?.context("Missing disposable MediaLab")?;
    let mut original = None;
    let mut paths = Vec::new();
    for step in ["material-sample", "material-normal", "material-inspect", "refresh-output", "project-outputs", "return", "finish"] {
        if step == "project-outputs" {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
        }
        let start = Instant::now();
        loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            ensure!(start.elapsed() < Duration::from_secs(12), "Missing native state for {step}");
            let Some((window, position)) = app.update(cx, |app, _| -> Result<_> {
                let m = &app.materials;
                ensure!(app.backend.studio().is_none() && app.output_root().as_ref() == Some(&root)
                    && m.saved.is_none());
                let hit = app.editor.lab_targets.borrow().get(step).map(|b| b.center());
                let ready = match step {
                    "material-sample" => app.tab == crate::app::Tab::Materials && hit.is_some(),
                    "material-normal" => m.draft.set.is_some() && !m.draft.working && hit.is_some(),
                    "material-inspect" => m.draft.channel == 2 && hit.is_some(),
                    "refresh-output" => {
                        let set = m.draft.set.as_ref().context("Lost generated material")?;
                        paths = std::iter::once(set.built.preview.clone())
                            .chain(set.built.files.iter().map(|(_, path)| path.clone())).collect();
                        original = app.lab_tool_set(&paths, 2, "Material maps");
                        original.is_some() && hit.is_some()
                    }
                    "project-outputs" => hit.is_some() && app.lab_tool_set(&paths, 2, "Material maps")
                        .is_some_and(|(now, hash)| original.as_ref().is_some_and(|(old, before)|
                            !old.ptr_eq(&now) && hash == *before)),
                    "return" => app.lab_project_output_catalog(),
                    "finish" => app.tab == crate::app::Tab::Materials && m.draft.channel == 2
                        && m.draft.set.is_some(),
                    _ => false,
                };
                Ok(app.offline_lab_window(&root).filter(|_| ready).map(|window| (window, hit)))
            })?? else { continue };
            cx.update_window(window, |_, w, cx| -> Result<()> {
                ensure!(w.is_window_active() && cx.active_window() == Some(window), "Inactive material fixture");
                println!("MAGS_MATERIAL_REVIEW {step}");
                if step == "return" {
                    w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
                } else if let Some(position) = position {
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                        position, pressed_button: None, modifiers: Default::default(),
                    }), cx);
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position, button: MouseButton::Left, click_count: 1, first_mouse: false,
                        modifiers: Default::default(),
                    }), cx);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position, button: MouseButton::Left, click_count: 1, modifiers: Default::default(),
                    }), cx);
                }
                Ok(())
            })??;
            if step == "material-sample" {
                // Run the same saved-still action offered by the offline Scene.
                // The material render gives the initial offline link time to bind.
                cx.background_executor().timer(Duration::from_millis(450)).await;
                app.update(cx, |app, cx| -> Result<()> {
                    ensure!(app.backend.studio().is_none() && app.offline_lab_window(&root).is_some());
                    if app.lighting_lab_window().is_some_and(|(_, cached)| !cached) {
                        app.editor_command(Command::Still, cx);
                    }
                    Ok(())
                })??;
            }
            break;
        }
    }
    Ok(())
}
