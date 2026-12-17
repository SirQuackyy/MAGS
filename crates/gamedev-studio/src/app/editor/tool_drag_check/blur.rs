//! Release over a previously valid target after a real GPUI focus change.
//! Never switch the foreground app. External deactivation still aborts the run.
use super::*;

pub(super) async fn check(
    owner: &Owner,
    app: &gpui::WeakEntity<StudioApp>,
    typed: &Cell<bool>,
    cx: &mut gpui::AsyncApp,
) -> Result<()> {
    let mut g = Gesture {
        edge: "left",
        tool: Tab::Lighting,
        start: None,
        hover: None,
    };
    let mut previous = None;
    let mut hover = None;
    let mut visit = None;
    let mut token = None;
    for step in [
        "down",
        "grip",
        "activate",
        "hover",
        "blur",
        "return",
        "late-up",
        "unchanged",
    ] {
        cx.background_executor()
            .timer(Duration::from_millis(410))
            .await;
        cx.update_window(owner.window, |_, w, cx| -> Result<()> {
            owner
                .input_state(w, cx)
                .idle()
                .map_err(anyhow::Error::msg)?;
            ensure!(!typed.get(), "keyboard input during pane focus replay");
            let measure = match step {
                "blur" => "release",
                "return" | "late-up" | "unchanged" => "placed",
                _ => step,
            };
            let (mut row, pos, focus) = app.update(cx, |s, _| -> Result<_> {
                let (row, pos) = owner.sample(s, w, &mut g, measure)?;
                let d = &s.editor.dock;
                ensure!(
                    Arc::ptr_eq(
                        visit.get_or_insert_with(|| d.visit_token.clone()),
                        &d.visit_token
                    ),
                    "tool visit changed"
                );
                ensure!(
                    s.focus.is_focused(w) == (step != "return"),
                    "wrong pane focus at {step}"
                );
                if matches!(step, "activate" | "hover" | "blur") {
                    let current = d
                        .moving
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("no held panel"))?;
                    ensure!(
                        Arc::ptr_eq(token.get_or_insert_with(|| current.clone()), current),
                        "drag replaced"
                    );
                } else {
                    ensure!(d.moving.is_none(), "stale drag after focus change");
                }
                Ok((row, pos, s.focus.clone()))
            })??;
            let layout = json!([row["layout"], row["saved"], row["modified"]]);
            ensure!(
                previous.get_or_insert_with(|| layout.clone()) == &layout,
                "unexpected preference write"
            );
            row["focusStep"] = json!(step);
            row["focused"] = json!(focus.is_focused(w));
            match step {
                "blur" => {
                    hover = Some(pos.ok_or_else(|| anyhow::anyhow!("lost hover"))?);
                    w.blur(cx);
                    ensure!(w.focused(cx).is_none(), "blur refused");
                }
                "return" => {
                    ensure!(w.focused(cx).is_none(), "another control took focus");
                    w.focus(&focus, cx);
                    ensure!(focus.is_focused(w), "pane focus return refused");
                }
                "late-up" => {
                    let at = hover
                        .take()
                        .ok_or_else(|| anyhow::anyhow!("missing release"))?;
                    ensure!(valid(at, w), "late release outside window");
                    row["lateAt"] = json!([f32::from(at.x), f32::from(at.y)]);
                    deliver("release", at, w, cx);
                }
                "unchanged" => {}
                _ => deliver(
                    step,
                    pos.ok_or_else(|| anyhow::anyhow!("missing drag point"))?,
                    w,
                    cx,
                ),
            }
            w.refresh();
            println!("MAGS_DOCK_FOCUS {row}");
            Ok(())
        })??;
    }
    Ok(())
}
