//! Optional extension of the disposable, disconnected Animator input replay.
use super::*;

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_ANIMATOR_TIMING").as_deref() == Ok("1")
}

impl Replay<'_> {
    pub(super) async fn align_trigger(&self, cx: &mut AsyncApp) -> Result<()> {
        let field = self.inspect(cx, |s, _| {
            let d = s
                .cutscene_ui
                .animator_link
                .as_ref()
                .context("missing trigger")?;
            ensure!(d.timing.is_none() && !d.picker.running());
            Ok(d.fields[2].clone())
        })?;
        for (step, action, shot, tick, key) in [
            ("open", "cs-trigger-timing", 0.625, 2625, 0),
            ("forward", "cs-trigger-frame-next", 19.75 / 30., 2658, 0),
            ("undo", "ctrl-z", 0.625, 2625, 0),
            ("redo", "ctrl-shift-z", 19.75 / 30., 2658, 0),
            ("back", "cs-trigger-frame-prev", 0.625, 2625, 0),
            ("first", "cs-trigger-key-prev", 0., 2000, 1),
            ("last", "cs-trigger-key-next", 3., 5000, 2),
        ] {
            if action.starts_with("ctrl-") {
                self.key(cx, &field, action, None)?;
            } else {
                self.click(cx, action).await?;
            }
            // A hit from the previous paint must not count as a live control.
            self.app.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            let mut painted = false;
            for _ in 0..20 {
                wait(cx, 100).await;
                painted=self.inspect(cx, |s,cx| {
                    let d=s.cutscene_ui.animator_link.as_ref().context("missing trigger")?;
                    ensure!(d.source.current(s,cx) && d.timing.is_some() && d.error.is_none()
                        && d.index==1 && d.fields[2]==field && !d.picker.running()
                        && d.review.is_none() && !d.composing(cx)
                        && d.fields[0].read(cx).text==VALUES[0] && d.fields[1].read(cx).text==VALUES[1]
                        && self.field.read(cx).text==SCRIPT, "unexpected script or trigger change");
                    let actual=d.timing.as_ref().unwrap().check_timing(
                        &d.source.script,d.index,&field.read(cx).text
                    ).context("invalid trigger timing")?;
                    ensure!(actual==(shot,tick,key), "wrong preview after {step}");
                    let hits=s.editor.lab_targets.borrow();
                    let enabled=["cs-trigger-frame-prev","cs-trigger-frame-next",
                        "cs-trigger-key-prev","cs-trigger-key-next"].map(|id|hits.contains_key(id));
                    if enabled!=[key!=1,key!=2,key!=1,key!=2] {return Ok(false)}
                    let (controller,warning,running)=d.picker.lab_state();
                    ensure!(controller.is_none() && warning.is_none() && !running, "unexpected Animator lookup");
                    let receipt=json!({"step":step,"shot":actual.0,"timelineMs":actual.1,"key":actual.2,
                        "enabled":enabled,"dirty":self.field.read(cx).text!=SCRIPT,
                        "controllerChecked":controller.is_some()});
                    println!("MAGS_ANIMATOR_TIMING {receipt}");
                    Ok(true)
                })?;
                if painted {
                    break;
                }
            }
            ensure!(painted, "missing timing controls after {step}");
        }
        Ok(())
    }
}
