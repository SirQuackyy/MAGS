use super::*;
use anyhow::{Result, ensure};
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

const MARKER: &str = ".mags-group-boolean-fixture";
const EPOCH: &str = "group-boolean-fixture";

impl StudioApp {
    pub(in crate::app::editor) fn check_group_boolean(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .editor
            .lab
            .as_ref()
            .filter(|p| {
                p.join(MARKER).is_file()
                    && !p.join("ProjectSettings").exists()
                    && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
            })
            .cloned()
        else {
            return;
        };
        self._tasks.push(cx.spawn(async move |this, cx| {
            match run(&this, cx, &root).await {
                Ok(()) => println!("MAGS_GROUP_BOOLEAN_INPUT_PASS"),
                Err(error) => eprintln!("MAGS_GROUP_BOOLEAN_INPUT_FAILED {error:#}"),
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

async fn run(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &std::path::Path,
) -> Result<()> {
    let mut activated = false;
    for (index, tag) in [
        "group-boolean-on",
        "group-boolean-cancel",
        "group-boolean-on",
        "group-boolean-apply",
    ]
    .into_iter()
    .enumerate()
    {
        let start = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "waiting for {tag} at step {index}"
            );
            let scope = this.update(cx, |app, _| {
                let e = &app.editor;
                if e.lab.as_deref() != Some(root)
                    || e.state["epoch"] != EPOCH
                    || app.backend.studio().is_some()
                    || !e.connected
                    || e.busy
                    || e.state["playing"] != false
                    || e.state["dirty"] != false
                {
                    return None;
                }
                Some(e.windows.main?)
            })?;
            let Some(window) = scope else {
                continue;
            };
            if !activated {
                cx.update_window(window, |_, w, cx| {
                    cx.activate(true);
                    w.activate_window();
                })?;
                activated = true;
                continue;
            }
            let target = this.update(cx, |s, cx| {
                let hit = s.editor.lab_targets.borrow();
                if s.active_inspector_window(cx) != Some(window) {
                    return None;
                }
                let review = s
                    .editor
                    .tree
                    .boolean_review
                    .as_ref()
                    .is_some_and(|r| r.current(&s.editor, window));
                if review != (index % 2 == 1) {
                    return None;
                }
                hit.get(tag).copied()
            })?;
            let Some(bounds) = target else {
                continue;
            };
            if tag == "group-boolean-apply" {
                println!("MAGS_GROUP_BOOLEAN_REVIEW_PAINTED");
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
            cx.update_window(window, |_, w, cx| -> Result<()> {
                ensure!(w.is_window_active());
                let at = bounds.center();
                let size = w.viewport_size();
                ensure!(at.x > px(0.) && at.y > px(0.) && at.x < size.width && at.y < size.height);
                let modifiers = Modifiers::default();
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position: at,
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers,
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: at,
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers,
                    }),
                    cx,
                );
                Ok(())
            })??;
            break;
        }
    }
    for _ in 0..60 {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        let applied = this.update(cx, |s, _| {
            let e = &s.editor;
            e.lab.as_deref() == Some(root)
                && e.state["epoch"] == EPOCH
                && e.state["dirty"] == true
                && !e.busy
                && e.message == "Component values updated · One Unity Undo"
        })?;
        if applied {
            return Ok(());
        }
    }
    anyhow::bail!("no confirmed group Apply")
}
