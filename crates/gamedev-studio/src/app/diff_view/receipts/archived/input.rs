use super::*;
use anyhow::Context as _;
use gpui::{
    AppContext, AsyncApp, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    WeakEntity,
};
use serde_json::json;
use std::time::Duration;
use studio_core::engine::Studio;

fn owner(app: &StudioApp, studio: &Arc<Studio>, lab: &Path) -> bool {
    app.receipt_lab_window(lab).is_some()
        && studio.paths.root.parent() == Some(lab)
        && app
            .backend
            .studio()
            .is_some_and(|current| Arc::ptr_eq(&current, studio))
        && !studio.paths.root.join("ProjectSettings").exists()
        && studio.paths.root.join(".mags-disposable").is_file()
}

pub(in crate::app) async fn replay(
    this: WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    studio: &Arc<Studio>,
) -> Result<()> {
    let digest = std::env::var("MAGS_QUICK_RECEIPT_SHA")?;
    let lab = studio
        .paths
        .root
        .parent()
        .context("Missing lab")?
        .to_owned();
    let packet = Packet::read(&lab, &digest)?;
    let window = this.update(cx, |app, cx| -> Result<_> {
        ensure!(
            app.backend.studio().is_none()
                && app.receipt_lab_window(&lab).is_some()
                && app.diff_review.is_none()
        );
        *app.backend.studio.lock().unwrap() = Some(studio.clone());
        ensure!(owner(app, studio, &lab));
        open(app, packet, &digest, cx)?;
        app.receipt_lab_window(&lab).context("No lab window")
    })??;
    let mut frozen: Option<Selection> = None;
    for (i, name) in [
        "rv-receipt",
        "rv-receipt-hide",
        "rv-receipt",
        "rv-close",
        "rv-close",
    ]
    .into_iter()
    .enumerate()
    {
        if i == 4 {
            let packet = Packet::read(&lab, &digest)?;
            this.update(cx, |app, cx| -> Result<()> {
                ensure!(owner(app, studio, &lab) && app.diff_review.is_none());
                open(app, packet, &digest, cx)?;
                let old = frozen
                    .take()
                    .context("Missing previously expanded receipt")?;
                let r = app.diff_review.as_ref().unwrap();
                ensure!(r.generation > old.generation && !old.available(r));
                old.handle(app, false, cx);
                ensure!(app
                    .diff_review
                    .as_ref()
                    .is_some_and(|r| r.inspected_run.is_none()));
                println!("MAGS_ARCHIVE_STALE callback-refused");
                Ok(())
            })??;
        }
        let mut hit = None;
        for _ in 0..30 {
            this.update(cx, |app, cx| -> Result<()> {
                ensure!(owner(app, studio, &lab) && app.receipt_lab_window(&lab) == Some(window));
                let r = app.diff_review.as_ref().context("Closed too soon")?;
                let archive = r.archived_receipt.as_ref().context("Archive missing")?;
                ensure!(archive.display(r).is_some() && archive.digest == digest);
                archive.painted.borrow_mut().clear();
                app.editor.lab_targets.borrow_mut().clear();
                cx.notify();
                Ok(())
            })??;
            cx.background_executor()
                .timer(Duration::from_millis(175))
                .await;
            hit = this.update(cx, |app, _| -> Result<_> {
                let hits = app.editor.lab_targets.borrow();
                ensure!([
                    "rv-merge",
                    "rv-discard",
                    "rv-revert",
                    "rv-recheck",
                    "rv-reload"
                ]
                .iter()
                .all(|k| !hits.contains_key(*k)));
                Ok(hits.get(name).copied())
            })??;
            if hit.is_some() {
                break;
            }
        }
        let position = hit.context("No fresh actionable archive control")?.center();
        this.update(cx, |app, _| -> Result<()> {
            ensure!(owner(app, studio, &lab));
            let r = app.diff_review.as_ref().context("Review changed")?;
            let a = r.archived_receipt.as_ref().context("No receipt")?;
            let expanded = matches!(i, 1 | 3);
            ensure!(
                a.display(r).is_some()
                    && a.digest == digest
                    && r.inspected_run.is_some() == expanded
                    && r.owner.ptr_eq(&Arc::downgrade(studio))
            );
            if i == 3 {
                frozen = r.inspected_run.clone();
            }
            let labels = a.painted.borrow();
            ensure!(labels.len() == if expanded { 5 } else { 1 });
            println!(
                "MAGS_ARCHIVE_REVIEW {}",
                json!({"index":i,"step":name,"generation":r.generation,
                "digest":digest,"base":a.diff.base,"head":a.diff.head,"checked":a.checked,
                "path":a.diff.files[0].path,"blob":a.diff.files[0].new_oid,
                "selected":r.inspected_run.as_ref().map(|s|s.index),"painted":*labels,
                "range":r.range,"target":r.target.is_some(),"synthetic":r.receipt_sample.is_some()})
            );
            Ok(())
        })??;
        if i == 1 {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
        }
        Packet::digest(&lab, &digest)?;
        this.update(cx, |app, _| -> Result<()> {
            ensure!(
                owner(app, studio, &lab)
                    && app.receipt_lab_window(&lab) == Some(window)
                    && app
                        .editor
                        .lab_targets
                        .borrow()
                        .get(name)
                        .is_some_and(|hit| hit.center() == position)
                    && app.diff_review.as_ref().is_some_and(|r| r
                        .archived_receipt
                        .as_ref()
                        .is_some_and(|a| a.digest == digest && a.display(r).is_some()))
            );
            Ok(())
        })??;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let size = w.viewport_size();
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified()
                    && position.x > px(0.)
                    && position.y > px(0.)
                    && position.x < size.width
                    && position.y < size.height
            );
            let button = MouseButton::Left;
            println!("MAGS_ARCHIVE_CLICK {name}");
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
                    button,
                    position,
                    click_count: 1,
                    first_mouse: false,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
            Ok(())
        })??;
        cx.background_executor()
            .timer(Duration::from_millis(130))
            .await;
    }
    Packet::digest(&lab, &digest)?;
    this.update(cx, |app, _| -> Result<()> {
        ensure!(owner(app, studio, &lab) && app.diff_review.is_none());
        Ok(())
    })??;
    println!(
        "MAGS_ARCHIVE_RESULT {}",
        json!({"digest":digest,"closed":true,"decisions":0,"rechecks":0})
    );
    Ok(())
}
