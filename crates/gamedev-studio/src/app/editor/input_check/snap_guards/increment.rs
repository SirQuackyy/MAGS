//! The existing disposable, no-displacement guard owns the real Move token.
//! Alternate on/off before each guard so a stuck toggle cannot pass.
use super::*;

fn enabled(step: &str) -> bool {
    matches!(step, "v" | "ctrl-shift")
}

pub(super) async fn click(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    lab: &Lab,
    window: gpui::AnyWindowHandle,
    pane: &gpui::FocusHandle,
    step: &str,
) -> Result<()> {
    let on = enabled(step);
    let target = |active| if active { "snap-on" } else { "snap-off" };
    let start = Instant::now();
    let (at, revision, values) = loop {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "No measured Snap button"
        );
        cx.background_executor()
            .timer(Duration::from_millis(45))
            .await;
        if let Some(ready) = this.update(cx, |s, _| -> Result<_> {
            let e = lab.editor(s)?;
            ensure!(
                e.windows.main == Some(window)
                    && e.panel == Panel::Scene
                    && e.tool == 1
                    && e.drag.is_none()
                    && e.dock.snap.is_some() != on
            );
            if e.busy || e.align_request(now()).is_err() {
                return Ok(None);
            }
            let selected = &e.state["selection"];
            ensure!(selected["id"] == lab.id && position(selected));
            let Some(b) = e.lab_targets.borrow().get(target(!on)).copied() else {
                return Ok(None);
            };
            let view = e
                .camera_bounds
                .get()
                .ok_or_else(|| anyhow::anyhow!("No camera"))?;
            let at = b.center();
            ensure!(
                b.size.width > px(16.)
                    && b.size.height > px(8.)
                    && at.x >= view.origin.x
                    && at.x < view.origin.x + view.size.width
                    && at.y < view.origin.y
                    && view.origin.y - at.y <= px(75.)
            );
            Ok(Some((
                at,
                e.state["revision"].clone(),
                e.state["moveSnap"].clone(),
            )))
        })?? {
            break ready;
        }
    };
    cx.update_window(window, |_, w, cx| -> Result<()> {
        focused(w, pane)?;
        ensure!(
            at.x > px(0.)
                && at.y > px(0.)
                && at.x < w.viewport_size().width
                && at.y < w.viewport_size().height
        );
        let button = MouseButton::Left;
        w.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers: Default::default(),
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: at,
                click_count: 1,
                first_mouse: false,
                modifiers: Default::default(),
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: at,
                click_count: 1,
                modifiers: Default::default(),
            }),
            cx,
        );
        Ok(())
    })??;
    // Poll paint state only. Never repeat the click on a delayed update.
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(7),
            "Missing updated Snap label"
        );
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        cx.update_window(window, |_, w, _| focused(w, pane))??;
        if this.update(cx, |s, _| -> Result<bool> {
            let e = lab.editor(s)?;
            ensure!(
                e.windows.main == Some(window)
                    && e.panel == Panel::Scene
                    && e.tool == 1
                    && !e.busy
                    && e.drag.is_none()
                    && e.state["revision"] == revision
                    && e.state["selection"]["id"] == lab.id
                    && e.state["moveSnap"] == values
                    && e.snap_steps(1).is_some() == on
                    && e.dock.snap.is_some() == on
            );
            Ok(e.lab_targets.borrow().contains_key(target(on)))
        })?? {
            break;
        }
    }
    println!(
        "MAGS_INCREMENT_CLICK {}",
        json!({"step":step,"on":on,"revision":revision,"move":values})
    );
    Ok(())
}

pub(super) fn grip(e: &Editor, step: &str) -> Result<()> {
    let grip = e
        .drag
        .as_ref()
        .and_then(|d| d.handle)
        .ok_or_else(|| anyhow::anyhow!("No Scene grip"))?;
    let amount = e.state["moveSnap"][0]
        .as_f64()
        .filter(|n| n.is_finite() && *n > 0.)
        .ok_or_else(|| anyhow::anyhow!("No Unity increment"))?;
    ensure!(
        grip.field == "position"
            && grip.axis == 0
            && grip.increment == enabled(step).then_some(amount)
    );
    println!(
        "MAGS_INCREMENT_GRIP {}",
        json!({"step":step,"axis":grip.axis,"increment":grip.increment})
    );
    Ok(())
}
