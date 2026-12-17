//! Only built for the explicit debug lab. The same executable produces the
//! checked target, paints it and uses the normal Apply or Discard controls.
use super::*;
use crate::app::palette::Cmd;
use anyhow::{ensure, Context as _, Result};
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, WeakEntity,
};
use serde_json::json;
use std::time::Duration;
use studio_core::engine::{start_active_quick_review, ActiveQuickReview};

#[derive(Default)]
pub(in crate::app::diff_view) struct Probe {
    pub(super) hits: sample::Hits,
    pub(super) painted: sample::Labels,
}

impl StudioApp {
    pub(in crate::app) fn start_active_quick_replay(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(start_active_quick_review());
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            match rx.await {
                Ok(Ok(active)) => {
                    let active = Arc::new(active);
                    if let Err(error) = replay(this.clone(), cx, &active).await {
                        // Never print repository details, raw errors, paths or ticket material.
                        let code = error
                            .downcast_ref::<ReplayStop>()
                            .map_or("runtime", |v| v.0);
                        eprintln!("MAGS_QUICK_REVIEW_STOP {code}");
                        eprintln!("MAGS_CHECK_FAILED active Quick Edit replay");
                    }
                    if let Ok(end) = this.update(cx, |app, _| {
                        let studio = active.studio.clone();
                        app.backend.rt.spawn(async move {
                            studio.shutdown().await;
                        })
                    }) {
                        let _ = end.await;
                    }
                }
                Ok(Err(_)) => eprintln!("MAGS_CHECK_FAILED active Quick Edit producer"),
                Err(_) => eprintln!("MAGS_CHECK_FAILED active Quick Edit interrupted"),
            }
            cx.update(|app| app.quit());
        }));
    }
}

#[derive(Debug)]
struct ReplayStop(&'static str);
impl std::fmt::Display for ReplayStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for ReplayStop {}

fn owned(app: &StudioApp, active: &ActiveQuickReview, window: AnyWindowHandle) -> bool {
    app.receipt_lab_window(&active.lab) == Some(window)
        && app
            .backend
            .studio()
            .is_some_and(|s| Arc::ptr_eq(&s, &active.studio))
        && app.model.selected_idea.as_ref() == Some(&active.id)
}

fn state<'a>(
    app: &'a StudioApp,
    active: &ActiveQuickReview,
    window: AnyWindowHandle,
    generation: u64,
    expanded: bool,
    confirm: bool,
) -> Result<&'a Probe> {
    ensure!(owned(app, active, window), ReplayStop("owner"));
    let r = app.diff_review.as_ref().context(ReplayStop("closed"))?;
    ensure!(
        r.idea == active.id
            && r.owner.ptr_eq(&Arc::downgrade(&active.studio))
            && r.quick
            && !r.busy
            && !r.rechecking
            && r.generation == generation
            && r.confirm_revert.is_none()
            && r.receipt_sample.is_none()
            && r.archived_receipt.is_none()
            && r.range.is_none()
            && r.confirm_discard == confirm
            && r.discard_error.is_none()
            && r.inspected_run.is_some() == expanded
            && r.inspected_run
                .as_ref()
                .is_none_or(|s| s.index == 0 && s.available(r)),
        ReplayStop("panel")
    );
    ensure!(
        matches!(&r.diff, Load::Ready(d) if **d == active.diff),
        ReplayStop("diff")
    );
    ensure!(
        !r.retryable && matches!(&r.target, Some(Ok(t)) if *t == active.target),
        ReplayStop("target")
    );
    ensure!(
        r.previous_compile.as_ref() == Some(&active.previous),
        ReplayStop("history")
    );
    r.active_probe.as_ref().context("Missing paint evidence")
}

fn click(
    cx: &mut AsyncApp,
    window: AnyWindowHandle,
    position: gpui::Point<Pixels>,
    step: &str,
) -> Result<()> {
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
                && position.y < size.height,
            ReplayStop("focus")
        );
        let button = MouseButton::Left;
        println!("MAGS_ACTIVE_CLICK {step}");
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
    })?
}

async fn replay(
    this: WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    active: &Arc<ActiveQuickReview>,
) -> Result<()> {
    let studio = &active.studio;
    let id = &active.id;
    let (window, generation) = this.update(cx, |app, cx| -> Result<_> {
        let window = app
            .receipt_lab_window(&active.lab)
            .context("Inactive lab")?;
        ensure!(
            app.backend.studio().is_none()
                && app.diff_review.is_none()
                && app.model.ideas.is_empty()
        );
        *app.backend.studio.lock().unwrap() = Some(studio.clone());
        let model = app.model.ideas.entry(id.clone()).or_default();
        model.quick = true;
        model.blueprint = studio.db.idea(id)?.context("Missing task")?.blueprint;
        app.model.selected_idea = Some(id.clone());
        app.run_cmd(Cmd::MergeFeature, cx);
        let r = app.diff_review.as_mut().context("No review")?;
        r.active_probe = Some(Probe::default());
        Ok((window, r.generation))
    })??;
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
    })?;
    let QuickCompileHistory::Rejected {
        head: failed,
        log_sha256: failed_log,
        diagnostic,
    } = &active.previous
    else {
        anyhow::bail!("No failure evidence")
    };
    ensure!(diagnostic == "CS0103" && active.target.checks.len() == 1);
    let run = &active.target.checks[0];
    let mut steps = vec![
        "rv-previous",
        "rv-receipt-hide",
        "rv-receipt",
        "rv-receipt-hide",
        "rv-discard",
        "rv-discard-no",
    ];
    if active.discard {
        steps.extend(["rv-discard", "rv-discard-yes"]);
    } else {
        steps.push("rv-merge");
    }
    let base = &active.target.base;
    let head = &active.target.head;
    let digest = &active.digest;
    println!(
        "MAGS_ACTIVE_OPEN {}",
        json!({"ticket":digest,"base":base,"head":head,"id":id,
        "generation":generation,"checked":active.target.checked_ms,"diff":active.diff,
        "editor":run.editor_sha256,"log":run.log_sha256,"failed":failed,"failedLog":failed_log})
    );
    // The normal worker verifies the Editor and compiler logs against both
    // sides of the diff. Its I/O deadline is separate from a missing GPUI hit.
    // Observe the original generation only. Never refresh or restart a check.
    let started = std::time::Instant::now();
    loop {
        let loaded = this.update(cx, |app, _| -> Result<bool> {
            ensure!(owned(app, active, window), ReplayStop("owner"));
            let r = app.diff_review.as_ref().context(ReplayStop("closed"))?;
            ensure!(
                r.generation == generation
                    && r.idea == *id
                    && r.owner.ptr_eq(&Arc::downgrade(studio)),
                ReplayStop("panel")
            );
            match r.diff {
                Load::Loading => Ok(false),
                Load::Ready(_) if r.previewing => Ok(false),
                Load::Failed(_) => Err(ReplayStop("diff").into()),
                Load::Ready(_) => {
                    state(app, active, window, generation, false, false)?;
                    Ok(true)
                }
            }
        })??;
        if loaded {
            break;
        }
        ensure!(
            started.elapsed() < Duration::from_secs(240),
            ReplayStop("loading")
        );
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
    }
    eprintln!(
        "MAGS_QUICK_REVIEW_LOAD_MS {}",
        started.elapsed().as_millis()
    );
    for (i, step) in steps.into_iter().enumerate() {
        println!("MAGS_ACTIVE_EXPECT {step}");
        let expanded = matches!(i, 1 | 3);
        let confirm = matches!(i, 5 | 7);
        let mut found = None;
        for _ in 0..90 {
            this.update(cx, |app, cx| -> Result<()> {
                ensure!(owned(app, active, window), ReplayStop("owner"));
                let p = app
                    .diff_review
                    .as_ref()
                    .and_then(|r| r.active_probe.as_ref())
                    .context("Missing active panel")?;
                p.painted.borrow_mut().clear();
                p.hits.borrow_mut().clear();
                app.editor.lab_targets.borrow_mut().clear();
                cx.notify();
                Ok(())
            })??;
            cx.background_executor()
                .timer(Duration::from_millis(175))
                .await;
            found = this.update(cx, |app, _| -> Result<_> {
                let r = app.diff_review.as_ref().context("Missing review")?;
                if matches!(&r.diff, Load::Loading) {
                    return Ok(None);
                }
                let p = state(app, active, window, generation, expanded, confirm)?;
                let buttons = app.editor.lab_targets.borrow();
                let paint = p.hits.borrow();
                let Some(hit) = buttons.get(step).or_else(|| paint.get(step)).copied() else {
                    return Ok(None);
                };
                let labels = p.painted.borrow();
                ensure!(
                    !buttons.contains_key("rv-recheck")
                        && buttons.contains_key("rv-merge") != confirm
                        && buttons.contains_key("rv-discard") != confirm
                        && buttons.contains_key("rv-discard-no") == confirm
                        && buttons.contains_key("rv-discard-yes") == confirm,
                    ReplayStop("buttons")
                );
                if confirm {
                    ensure!(
                        labels.is_empty() && paint.is_empty(),
                        ReplayStop("confirmation")
                    );
                } else {
                    ensure!(
                        labels.get("rv-previous").map(String::as_str)
                            == Some("Earlier failure · CS0103")
                            && labels.get("rv-receipt").map(String::as_str)
                                == Some("Compile passed")
                            && labels.len() == if expanded { 8 } else { 2 },
                        ReplayStop("badges")
                    );
                    if expanded {
                        for (k, value) in [
                            ("receipt-project", base),
                            ("receipt-head", head),
                            ("receipt-editor", &run.editor_sha256),
                            ("receipt-log", &run.log_sha256),
                            ("receipt-failed", failed),
                            ("receipt-failed-log", failed_log),
                        ] {
                            ensure!(labels.get(k) == Some(value), ReplayStop("details"));
                        }
                    }
                }
                Ok(Some((hit.center(), labels.clone())))
            })??;
            if found.is_some() {
                break;
            }
        }
        let (position, labels) = found.context(ReplayStop("paint"))?;
        println!(
            "MAGS_ACTIVE_REVIEW {}",
            json!({"i":i,"step":step,"generation":generation,
                "ticket":digest,"selected":expanded,"confirm":confirm,"painted":labels})
        );
        if i == 1 {
            cx.background_executor()
                .timer(Duration::from_millis(1900))
                .await;
        }
        if matches!(step, "rv-merge" | "rv-discard-yes") {
            ensure!((step == "rv-discard-yes") == active.discard);
            // Hashing the signed executable and verification archive can be
            // expensive. Recheck the exact paint and ownership again on return.
            let guard = Arc::clone(active);
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let _ = tx.send(guard.spend_once());
            });
            rx.await
                .context(ReplayStop("spend"))?
                .context(ReplayStop("spend"))?;
        }
        this.update(cx, |app, _| -> Result<()> {
            let p = state(app, active, window, generation, expanded, confirm)?;
            let buttons = app.editor.lab_targets.borrow();
            let paint = p.hits.borrow();
            ensure!(
                buttons
                    .get(step)
                    .or_else(|| paint.get(step))
                    .is_some_and(|h| h.center() == position)
                    && *p.painted.borrow() == labels,
                ReplayStop("moved")
            );
            Ok(())
        })??;
        click(cx, window, position, step)?;
        cx.background_executor()
            .timer(Duration::from_millis(130))
            .await;
    }
    let started = std::time::Instant::now();
    loop {
        let finished = this.update(cx, |app, _| -> Result<bool> {
            ensure!(owned(app, active, window), ReplayStop("owner"));
            let Some(r) = &app.diff_review else {
                return Ok(true);
            };
            ensure!(
                !active.discard
                    && r.idea == *id
                    && r.generation == generation
                    && r.applying
                    && r.busy,
                ReplayStop("decision")
            );
            Ok(false)
        })??;
        if finished {
            break;
        }
        ensure!(
            started.elapsed() < Duration::from_secs(360),
            ReplayStop("decision")
        );
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
    }
    let merge = studio.main_merge_commit(id);
    let discarded = studio.db.meta_get(&format!("discarded:{id}"))?.is_some();
    ensure!(merge.is_some() != active.discard && discarded == active.discard);
    println!(
        "MAGS_ACTIVE_RESULT {}",
        json!({"ticket":digest,"id":id,"base":base,"head":head,
        "merge":merge,"discarded":discarded,"decisions":1})
    );
    Ok(())
}
