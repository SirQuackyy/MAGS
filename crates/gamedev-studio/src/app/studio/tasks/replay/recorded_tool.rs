//! Read-only route from a recorded tool result to its home and back.
use super::*;
use studio_core::workspace::BackgroundPolicy;

pub(super) fn enabled() -> bool {
    matches!(std::env::var("MAGS_WORKFLOW_RECORDED_TOOL").as_deref(), Ok("1" | "shader-check"))
}

pub(super) fn shader_check() -> bool {
    std::env::var("MAGS_WORKFLOW_RECORDED_TOOL").as_deref() == Ok("shader-check")
}

pub(super) fn route() -> (Tab, &'static str) {
    if shader_check() {
        (Tab::Materials, "shader_check")
    } else {
        (Tab::CodeHealth, "unity_console")
    }
}

pub(super) async fn run(lab: &Lab<'_>, cx: &mut AsyncApp, hold: u64) -> Result<()> {
    let backend = lab.app.update(cx, |s, _| s.backend.clone())?;
    let owner = lab.f.studio.clone();
    let root = owner.paths.root.clone();
    ensure!(backend.engines.loaded().is_empty());
    let slot = backend.clone();
    backend.rt.spawn(async move {
        let (studio, _) = slot.engines.activate(&root, BackgroundPolicy::KeepRunning, 1, |_| async move {
            Ok(owner)
        }).await?;
        ensure!(slot.engines.active().is_some_and(|current| Arc::ptr_eq(&current, &studio)));
        Ok::<_, anyhow::Error>(())
    }).await??;

    lab.click(cx, "row-light").await?;
    lab.click(cx, "timeline").await?;
    let id = lab.app.update(cx, |s, cx| -> Result<i64> {
        lab.check(s)?;
        let id = s.timeline_ui.select_recorded_fixture().context("Missing recorded fixture event")?;
        cx.notify();
        Ok(id)
    })??;
    if shader_check() {
        lab.click(cx, "recorded-details").await?;
        wait(cx, 250).await;
        lab.app.update(cx, |s, _| -> Result<()> {
            lab.check(s)?;
            ensure!(s.lab_shows_saved_shader_check());
            println!("MAGS_FLOW_HISTORY shader-report");
            Ok(())
        })??;
        wait(cx, hold).await;
    }
    lab.click(cx, "recorded-open-tool").await?;
    let (tab, tool) = route();
    lab.app.update(cx, |s, _| -> Result<()> {
        lab.check(s)?;
        ensure!(s.tool_is_open(tab, tool) && s.timeline_ui.shows_recorded_fixture(id));
        println!("MAGS_FLOW_HISTORY opened");
        Ok(())
    })??;
    wait(cx, hold).await;
    lab.click(cx, "tool-back-to-history").await?;
    lab.app.update(cx, |s, _| -> Result<()> {
        lab.check(s)?;
        ensure!(s.tab == Tab::Blueprint && s.timeline_ui.shows_recorded_fixture(id));
        println!("MAGS_FLOW_HISTORY returned");
        Ok(())
    })??;
    ensure!(lab.f.studio.timeline_events("light-thread")?.len() == 1);
    fixture::check(&lab.f.studio.paths.root, false)?;
    Ok(())
}
