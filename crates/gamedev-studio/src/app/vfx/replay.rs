//! Replay real GPUI frame selection against a marked, offline capture fixture.
use super::*;
use crate::app::{editor::shortcuts::Command, Tab};
use anyhow::{ensure, Context as _, Result};
use gpui::{
    AppContext, AsyncApp, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, WeakEntity,
};
use serde_json::json;
use std::time::{Duration, Instant};

const SOURCE: &str = "Fixture VFX preview";
const FRAME: usize = 3; // The contact sheet occupies slot zero.

impl StudioApp {
    pub(in crate::app) fn check_vfx_preview(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.output_root().filter(|root| {
            root.ends_with("VfxLab")
                && root.join(".mags-disposable").is_file()
                && !root.join("ProjectSettings").exists()
                && !root.join("Library/AgentBridge/heartbeat.json").exists()
        }) else {
            return;
        };
        let input = std::env::var("MAGS_CHECK_INPUT");
        if self.backend.studio().is_some()
            || !matches!(input.as_deref(), Ok("vfx-preview" | "vfx-dock"))
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
        {
            return;
        }
        match sample(&root) {
            Ok(mut preview) => {
                preview.source = SOURCE;
                self.vfx_ui.replace_capture(Some(Arc::new(preview)));
            }
            Err(error) => {
                eprintln!("MAGS_VFX_FAILED {error:#}");
                cx.quit();
                return;
            }
        }
        if input.as_deref() == Ok("vfx-dock") {
            self.tab = Tab::Lighting;
            return;
        }
        self.tab = Tab::Vfx;
        self._tasks.push(cx.spawn(async move |app, cx| {
            if let Err(error) = run(&app, cx, &root).await {
                eprintln!("MAGS_VFX_FAILED {error:#}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn sample(root: &Path) -> Result<preview::Preview> {
    let shots = root.join("Library/AgentBridge/shots").canonicalize()?;
    ensure!(shots.starts_with(root.canonicalize()?));
    let plan = vfx::plan(&vfx::spec_from_preset("SampleEmbers", "fire"))?;
    let times = vfx::preview_times(&plan, preview::SAMPLES);
    let frames: Vec<_> = times
        .iter()
        .enumerate()
        .map(|(index, &t)| -> Result<_> {
            let sprites = vfx::sketch(&plan, t, 7);
            let bounds = vfx::sketch_bounds(&sprites).map(|v| v as f32);
            let frame = shots.join(format!("fixture_{index:02}.png"));
            ensure!(!frame.exists());
            vfx_textures::render_sketch(&to_media(&sprites), bounds, true, preview::SIZE, &frame)?;
            Ok(json!({ "path": frame, "t": t, "particles": sprites.len() }))
        })
        .collect::<Result<_>>()?;
    let prefab = "Offline sample · Ember particles".to_string();
    preview::Preview::compose(
        root,
        prefab.clone(),
        &times,
        json!({
            "prefab": prefab, "size": preview::SIZE, "frames": frames,
            "bounds": { "size": [1.25, 2.5, 0.75] },
        }),
        false,
    )
}

async fn run(app: &WeakEntity<StudioApp>, cx: &mut AsyncApp, root: &Path) -> Result<()> {
    let still = image::open(root.join("Library/AgentBridge/shots/saved.png"))?;
    let mut still = if still.width() > 1920 || still.height() > 1080 {
        still.thumbnail(1920, 1080).into_rgba8()
    } else {
        still.into_rgba8()
    };
    for pixel in still.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let paths = app.update(cx, |app, _| app.vfx_ui.preview_files().collect::<Vec<_>>())?;
    let mut original = None;
    let mut requested_still = false;
    cx.background_executor()
        .timer(Duration::from_millis(700))
        .await;
    for (step, control) in [
        ("play", "vfx-playback"),
        ("speed", "vfx-double-speed"),
        ("pause", "vfx-playback"),
        ("sample", "vfx-sample"),
        ("held", ""),
        ("vfx-frame", "vfx-frame"),
        ("refresh-output", "refresh-output"),
        ("return", ""),
        ("finish", ""),
    ] {
        if step == "return" {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
        }
        if step == "held" {
            cx.background_executor().timer(Duration::from_millis(450)).await;
        }
        let started = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Missing native VFX state for {step}"
            );
            let Some((window, position)) = app.update(cx, |app, cx| -> Result<_> {
                ensure!(
                    app.backend.studio().is_none() && app.output_root().as_deref() == Some(root)
                );
                let Some(window) = app.offline_lab_window(root) else {
                    return Ok(None);
                };
                let Some((_, still_ready)) = app.lighting_lab_window() else {
                    return Ok(None);
                };
                if !still_ready {
                    if !requested_still {
                        app.editor_command(Command::Still, cx);
                        requested_still = true;
                    }
                    return Ok(None);
                }
                ensure!(
                    app.lab_cached_scene_bytes() == Some(still.as_raw().as_slice()),
                    "Scene fallback showed an output frame instead of the supplied Scene"
                );
                let hit = app
                    .editor
                    .lab_targets
                    .borrow()
                    .get(control)
                    .map(|b| b.center());
                let player = app.vfx_ui.player;
                let sample = app.vfx_ui.preview_sample;
                let ready = match step {
                    "play" => hit.is_some() && !player.playing() && sample == 0,
                    "speed" => hit.is_some() && player.playing() && sample > 1,
                    "pause" => hit.is_some() && player.playing() && player.rate() == 2.,
                    "sample" => hit.is_some() && !player.playing(),
                    "held" => {
                        ensure!(sample == FRAME && !player.playing() && player.rate() == 2.,
                            "Manual sample did not stay selected");
                        true
                    }
                    "vfx-frame" => app.tab == Tab::Vfx && hit.is_some(),
                    "refresh-output" => {
                        original = app.lab_tool_set(&paths, FRAME, SOURCE);
                        original.is_some() && hit.is_some()
                    }
                    "return" => {
                        app.lab_tool_set(&paths, FRAME, SOURCE)
                            .is_some_and(|(visit, sha)| {
                                original.as_ref().is_some_and(|(before, hash)| {
                                    !before.ptr_eq(&visit) && *hash == sha
                                })
                            })
                    }
                    "finish" => {
                        app.tab == Tab::Vfx && app.vfx_ui.preview_files().eq(paths.iter().cloned())
                    }
                    _ => false,
                };
                Ok(ready.then_some((window, hit)))
            })??
            else {
                continue;
            };
            cx.update_window(window, |_, w, cx| -> Result<()> {
                ensure!(
                    w.is_window_active() && cx.active_window() == Some(window),
                    "Inactive VFX fixture"
                );
                println!("MAGS_VFX_REPLAY {step}");
                if step == "return" {
                    w.dispatch_keystroke(
                        Keystroke::parse("escape").context("Escape keystroke")?,
                        cx,
                    );
                } else if let Some(position) = position {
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
                            button: MouseButton::Left,
                            click_count: 1,
                            first_mouse: false,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button: MouseButton::Left,
                            click_count: 1,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                }
                Ok(())
            })??;
            break;
        }
    }
    Ok(())
}
