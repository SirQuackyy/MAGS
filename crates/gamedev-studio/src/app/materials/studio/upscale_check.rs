//! Native replay of direct Texture Upscale using two disposable local images.
use super::*;
use crate::app::editor::shortcuts::Command;
use anyhow::{Context as _, Result, ensure};
use gpui::{AppContext, AsyncApp, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, WeakEntity, point};
use std::time::{Duration, Instant};
use studio_core::review::forge;

pub(super) async fn run(app: WeakEntity<StudioApp>, cx: &mut AsyncApp) {
    if let Err(error) = replay(&app, cx).await {
        eprintln!("MAGS_DIRECT_UPSCALE_FAILED {error:#}");
    }
    cx.update(|app| app.quit());
}

async fn replay(app: &WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let root = app.update(cx, |app, _| app.output_root())?.context("Missing MediaLab")?;
    let sources = ["Assets/Beacon/Texture.png", "Assets/Lantern/Texture.png"]
        .map(|name| root.join(name));
    ensure!(sources.iter().all(|path| path.canonicalize().ok().as_ref() == Some(path)
        && path.metadata().is_ok_and(|m| m.len() < 1024 * 1024)));
    app.update(cx, |app, cx| {
        app.attachments.extend(sources.iter().cloned());
        cx.notify();
    })?;
    let mut selected = None;
    for step in ["manual-upscale-sources", "manual-upscale-nearest", "manual-upscale-run",
        "manual-upscale-review", "view", "return"] {
        let start = Instant::now();
        let mut pass = 0;
        loop {
            ensure!(start.elapsed() < Duration::from_secs(12), "Missing native state for {step}");
            app.update(cx, |app, cx| {
                if step.starts_with("manual-upscale-") {
                    let scroll = &app.nav.sections.scroll;
                    let y = (-scroll.max_offset().y + px(110.) * (pass % 18) as f32).min(px(0.));
                    scroll.set_offset(point(px(0.), y));
                    app.editor.lab_targets.borrow_mut().clear();
                    cx.notify();
                }
            })?;
            cx.background_executor().timer(Duration::from_millis(125)).await;
            pass += 1;
            let Some((window, position)) = app.update(cx, |app, _| -> Result<_> {
                ensure!(app.backend.studio().is_none() && app.output_root().as_ref() == Some(&root));
                let hit = app.editor.lab_targets.borrow().get(step).map(|b| b.center());
                let ready = match step {
                    "manual-upscale-sources" | "manual-upscale-nearest" | "manual-upscale-run" => hit.is_some(),
                    "manual-upscale-review" => {
                        if let (Some(first), Some(second)) = (app.lab_upscale_result(0), app.lab_upscale_result(1)) {
                            ensure!(first[0] != second[0]);
                            ensure!(first[1] != second[1]);
                            ensure!(std::fs::read(&first[0])? != std::fs::read(&second[0])?);
                            let mut hashes = Vec::new();
                            for (source, take) in sources.iter().zip([&first, &second]) {
                                let output = &take[1];
                                ensure!(output.starts_with(root.join(".gamedev-studio")));
                                ensure!(!source.with_file_name("Texture@2x.png").exists());
                                let (w, h) = image::image_dimensions(source)?;
                                ensure!(image::image_dimensions(output)? == (w * 2, h * 2));
                                let metadata: serde_json::Value = serde_json::from_slice(
                                    &std::fs::read(output.with_extension("provenance.json"))?,
                                )?;
                                ensure!(metadata["generator"] == "studio-upscale"
                                    && metadata["derivedFrom"] == "Texture.png");
                                hashes.push(forge::digest(&std::fs::read(output)?));
                            }
                            ensure!(hashes[0] != hashes[1]);
                            if selected.is_none() {
                                println!("MAGS_DIRECT_UPSCALE_HASHES {} {}", hashes[0], hashes[1]);
                            }
                            selected = Some(second);
                        }
                        hit.is_some() && selected.is_some()
                    }
                    "view" => selected.as_ref().is_some_and(|paths|
                        app.lab_tool_set(paths, 0, "Texture upscale").is_some()),
                    "return" => app.tab == crate::app::Tab::Review,
                    _ => false,
                };
                Ok(app.offline_lab_window(&root).filter(|_| ready).map(|window| (window, hit)))
            })?? else { continue };
            cx.update_window(window, |_, window, cx| -> Result<()> {
                ensure!(window.is_window_active() && cx.active_window() == Some(window.window_handle()));
                if let Some(position) = position {
                    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                        position, pressed_button: None, modifiers: Default::default(),
                    }), cx);
                    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position, button: MouseButton::Left, click_count: 1,
                        first_mouse: false, modifiers: Default::default(),
                    }), cx);
                    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position, button: MouseButton::Left, click_count: 1, modifiers: Default::default(),
                    }), cx);
                } else if step == "return" {
                    window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
                }
                Ok(())
            })??;
            println!("MAGS_DIRECT_UPSCALE {step}");
            if step == "manual-upscale-sources" {
                app.update(cx, |app, cx| app.editor_command(Command::Still, cx))?;
            }
            if step == "view" {
                cx.background_executor().timer(Duration::from_millis(3500)).await;
            }
            break;
        }
    }
    ensure!(app.update(cx, |app, _| app.tab == crate::app::Tab::Materials
        && app.lab_upscale_result(1) == selected)?);
    println!("MAGS_DIRECT_UPSCALE complete");
    Ok(())
}
