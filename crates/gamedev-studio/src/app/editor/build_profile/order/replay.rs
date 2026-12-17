//! Mouse input only, against a synthetic protocol peer with no Unity project.
use super::*;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
impl StudioApp {
    pub(in crate::app::editor) fn check_order(&mut self, cx: &mut Context<Self>) {
        if !fixture(self) {
            return;
        }
        self.tab = Tab::Ship;
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(e) = replay(&this, cx).await {
                eprintln!("MAGS_ORDER_FAILED {e}");
            }
            cx.update(|app| app.quit());
        }));
    }
}
async fn replay(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let mut active = false;
    for (index, step) in [
        "check-player",
        "build-scenes",
        "order-first",
        "order-cancel",
        "order-first",
        "order-apply",
        "order-first",
        "order-apply",
        "finish",
    ]
    .into_iter()
    .enumerate()
    {
        let start = Instant::now();
        let (handle, position) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "timeout at {step}"
            );
            let Some((handle, hit)) = this.update(cx, |app, _| {
                let e = &app.editor;
                if !fixture(app)
                    || app.tab != Tab::Ship
                    || e.busy
                    || !e.connected
                    || !e.modern
                    || e.profile_pending()
                {
                    return None;
                }
                let profile = &e.profile_check;
                if index > 0 {
                    let r = profile.report.as_ref()?;
                    let expected = if (6..=7).contains(&index) {
                        "Assets/Harbour.unity"
                    } else {
                        "Assets/North Pier.unity"
                    };
                    if r.scenes.len() != 2
                        || r.scenes[0].path != expected
                        || r.disabled != 1
                        || profile.review.is_some() != matches!(index, 3 | 5 | 7)
                        || (matches!(index, 6 | 8) && profile.notice.is_none())
                    {
                        return None;
                    }
                }
                let hit = if step == "finish" {
                    None
                } else {
                    Some(e.lab_targets.borrow().get(step)?.center())
                };
                Some((e.windows.main?, hit))
            })?
            else {
                continue;
            };
            if !active {
                cx.update_window(handle, |_, w, cx| {
                    cx.activate(true);
                    w.activate_window();
                })?;
                active = true;
                continue;
            }
            if !cx.update_window(handle, |_, w, _| w.is_window_active())? {
                continue;
            }
            break (handle, hit);
        };
        println!("MAGS_ORDER {index} {step}");
        if index == 3 && std::env::var("MAGS_ORDER_CAPTURE").as_deref() == Ok("1") {
            cx.background_executor().timer(Duration::from_secs(3)).await;
        }
        if let Some(position) = position {
            this.update(cx, |app, _| app.editor.lab_targets.borrow_mut().clear())?;
            cx.update_window(handle, |_, w, cx| {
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
                        click_count: 1,
                        first_mouse: false,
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
            })?;
        }
    }
    Ok(())
}
