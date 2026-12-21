//! Window-local flight replay. Hold RMB and W completely still while Shift
//! changes, then send a genuine repeat event into each new mouse gesture.
use super::*;

impl StudioApp {
    pub(super) fn check_fly_guards(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(err) = replay(&this, cx).await {
                eprintln!("MAGS_FLY_FAILED {err}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn scene(s: &StudioApp) -> Option<&Editor> {
    let e = &s.editor;
    let root = e.lab.as_ref()?;
    (s.backend.studio().is_none()
        && s.tab == Tab::Home
        && s.editor_visible()
        && s.editor_unobstructed()
        && root == &e.link.as_ref()?.root
        && root.join(".mags-disposable").is_file()
        && root.join("Assets/Editor/PierLab.cs").is_file()
        && root.join("Assets/North Pier.unity").is_file()
        && e.connected
        && e.modern
        && !e.busy
        && !e.capture
        && e.state["activeScene"] == "Assets/North Pier.unity"
        && e.state["dirty"] == false
        && e.state["playing"] == false
        && e.navigable(e.picture.as_ref()?.stream))
    .then_some(e)
}

async fn replay(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let start = Instant::now();
    let (window, epoch, stream, tool) = loop {
        ensure!(
            start.elapsed() < Duration::from_secs(18),
            "Need foreground North Pier lab"
        );
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        if let Some(owner) = this.update(cx, |s, _| {
            let e = scene(s)?;
            e.camera_bounds.get()?;
            Some((
                e.windows.main?,
                e.state["epoch"].as_str()?.to_owned(),
                e.picture.as_ref()?.stream,
                e.tool,
            ))
        })? {
            if cx.update_window(owner.0, |_, w, _| w.is_window_active())? {
                break owner;
            }
        }
    };
    let mut seq = 0;
    let combined = std::env::var("MAGS_FLY_COMBINED").as_deref() == Ok("1");
    let steps: &[&str] = if combined {
        &[
            "rmb", "w", "look-ne", "d", "look-sw", "up-w", "look-ne", "s", "look-sw", "up-d",
            "look-ne", "a", "look-sw", "up-s", "look-ne", "w", "look-sw", "up-a", "look-ne",
            "mouse-up", "key-up", "finish",
        ]
    } else {
        &[
            "rmb",
            "w",
            "shift-on",
            "shift-off",
            "repeat-w",
            "escape",
            "mouse-up",
            "rmb",
            "repeat-w",
            "key-up",
            "w",
            "prompt",
            "text-shift-on",
            "text-shift-off",
            "text-mouse-up",
            "text-rmb",
            "repeat-w",
            "key-up",
            "w",
            "mouse-up",
            "key-up",
            "finish",
        ]
    };
    for &step in steps {
        cx.background_executor()
            .timer(Duration::from_millis(300))
            .await;
        let state = this.update(cx, |s, cx| {
            let e = scene(s)?;
            let frame = e.picture.as_ref()?;
            if e.windows.main? != window
                || e.state["epoch"] != epoch
                || frame.stream != stream
                || frame.seq <= seq
                || e.tool != tool
            {
                return None;
            }
            let [x, y, width, height] = shell::image_rect(e.camera_bounds.get()?);
            let at = point(px(x + width * 0.5), px(y + height * 0.5));
            Some((
                s.focus.clone(),
                s.prompt.read(cx).focus_handle(),
                at,
                frame.seq,
                frame.camera_ack?,
                e.fly_axes(),
            ))
        })?;
        let Some((root, prompt, at, current, ack, axes)) = state else {
            anyhow::bail!("Lost fresh frame, owner, clean scene or tool before {step}");
        };
        seq = current;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let text = step.starts_with("text-");
            ensure!(
                w.is_window_active() && root.is_focused(w) != text && prompt.is_focused(w) == text,
                "Unexpected window or text focus before {step} (active={}, root={}, prompt={})",
                w.is_window_active(),
                root.is_focused(w),
                prompt.is_focused(w)
            );
            println!(
                "MAGS_FLY_GUARD {}",
                json!({"step":step, "seq":seq, "ack":ack, "axes":axes,
                "text":text, "stream":stream, "tool":tool})
            );
            let event = match step {
                "rmb" | "text-rmb" => {
                    w.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: at,
                            pressed_button: None,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Right,
                        position: at,
                        click_count: 1,
                        first_mouse: false,
                        modifiers: Default::default(),
                    })
                }
                "mouse-up" | "text-mouse-up" => PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Right,
                    position: at,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                "shift-on" | "shift-off" | "text-shift-on" | "text-shift-off" => {
                    PlatformInput::ModifiersChanged(gpui::ModifiersChangedEvent {
                        modifiers: gpui::Modifiers {
                            shift: step.ends_with("-on"),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                }
                "look-ne" | "look-sw" => {
                    let sign = if step == "look-ne" { 1. } else { -1. };
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: point(at.x + px(12. * sign), at.y - px(6. * sign)),
                        pressed_button: Some(MouseButton::Right),
                        modifiers: Default::default(),
                    })
                }
                "up-w" | "up-d" | "up-s" | "up-a" => PlatformInput::KeyUp(gpui::KeyUpEvent {
                    keystroke: Keystroke::parse(&step[3..]).unwrap(),
                }),
                "a" | "s" | "d" => PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(step).unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                "w" | "repeat-w" | "escape" => PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(if step == "escape" { "escape" } else { "w" })
                        .unwrap(),
                    is_held: step == "repeat-w",
                    prefer_character_input: false,
                }),
                "key-up" => PlatformInput::KeyUp(gpui::KeyUpEvent {
                    keystroke: Keystroke::parse("w").unwrap(),
                }),
                "prompt" => {
                    w.focus(&prompt, cx);
                    return Ok(());
                }
                "finish" => return Ok(()),
                _ => unreachable!(),
            };
            w.dispatch_event(event, cx);
            Ok(())
        })??;
    }
    println!("MAGS_FLY_GUARD_DONE");
    Ok(())
}
