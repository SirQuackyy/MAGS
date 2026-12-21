//! Offline only. Use genuine GPUI input against a new fixture, never invoke
//! read methods on behalf of an absent, clipped or disabled control.
use super::*;
use gpui::{AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

impl Preview {
    pub(super) fn measure(
        &self,
        button: gpui::Stateful<Div>,
        plan: &OriginReview,
        receipt: Option<&OriginSnapshot>,
        local_only: bool,
    ) -> gpui::Stateful<Div> {
        if std::env::var_os("MAGS_ORIGIN_PREVIEW").is_none() {
            return button;
        }
        let mut observed = json!({"branch":plan.branch,"local":plan.local,"cached":plan.cached,"origin":plan.origin_id,
            "tip":receipt.map(|s|&s.tip),"ahead":receipt.map(|s|s.linear_ahead),
            "recent":receipt.map(|s|&s.recent),"summary":receipt.map(summary)});
        if local_only {
            observed["recover"] = json!(true);
        }
        let painted = self.painted.clone();
        measured(button, move |bounds| {
            *painted.borrow_mut() = Some((bounds, observed))
        })
    }

    pub(super) fn measure_tracking(&self, button:gpui::Stateful<Div>)->gpui::Stateful<Div> {
        if std::env::var("MAGS_ORIGIN_TRACKING").as_deref()!=Ok("1") {return button;}
        let point=self.tracking_bounds.clone();
        measured(button,move |bounds|point.set(Some(bounds)))
    }

    pub(super) fn measure_change(&self, row: Div, evidence: Value) -> Div {
        let proof = self.change_paint.clone();
        let ticket = self.generation.clone();
        row.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mask = window.content_mask().bounds;
                    let size = window.viewport_size();
                    let visible = bounds.size.width > px(48.)
                        && bounds.size.height > px(16.)
                        && bounds.origin.x >= mask.origin.x.max(px(0.))
                        && bounds.origin.y >= mask.origin.y.max(px(0.))
                        && bounds.origin.x + bounds.size.width
                            <= (mask.origin.x + mask.size.width).min(size.width)
                        && bounds.origin.y + bounds.size.height
                            <= (mask.origin.y + mask.size.height).min(size.height);
                    *proof.borrow_mut() = visible.then_some((ticket, evidence));
                },
            )
            .absolute()
            .size_full()
            .top_0()
            .left_0(),
        )
    }

    pub(in crate::app::editor::repository) fn measure_refresh(
        &self,
        button: gpui::Stateful<Div>,
    ) -> gpui::Stateful<Div> {
        if std::env::var("MAGS_ORIGIN_REFRESH").as_deref() != Ok("1") {
            return button;
        }
        let painted = self.refresh_bounds.clone();
        measured(button, move |bounds| painted.set(Some(bounds)))
    }
}

fn measured(
    button: gpui::Stateful<Div>,
    remember: impl FnOnce(gpui::Bounds<gpui::Pixels>) + 'static,
) -> gpui::Stateful<Div> {
    button.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mask = window.content_mask().bounds;
                let at = bounds.center();
                if bounds.size.width > px(16.)
                    && bounds.size.height > px(8.)
                    && at.x > mask.origin.x
                    && at.y > mask.origin.y
                    && at.x < mask.origin.x + mask.size.width
                    && at.y < mask.origin.y + mask.size.height
                {
                    remember(bounds);
                }
            },
        )
        .absolute()
        .size_full()
        .top_0()
        .left_0(),
    )
}

pub(in crate::app::editor::repository) async fn run(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    window: gpui::AnyWindowHandle,
) -> Result<()> {
    let token = std::env::var("MAGS_ORIGIN_PREVIEW")?;
    ensure!(
        token.len() == 32
            && token.bytes().all(|c| c.is_ascii_hexdigit())
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workspace"),
        "Unmarked origin replay"
    );
    let mut owner = None;
    let mut previous = None;
    let mut activated = false;
    let refresh = std::env::var("MAGS_ORIGIN_REFRESH").as_deref() == Ok("1");
    let impact = std::env::var("MAGS_ORIGIN_NET").as_deref() == Ok("1");
    let pull = std::env::var("MAGS_ORIGIN_PULL").as_deref() == Ok("1");
    let push = std::env::var("MAGS_ORIGIN_PUSH").as_deref() == Ok("1");
    let tracking = std::env::var("MAGS_ORIGIN_TRACKING").as_deref() == Ok("1");
    let fork = std::env::var("MAGS_ORIGIN_FORK").as_deref() == Ok("1");
    let stale = std::env::var("MAGS_ORIGIN_STALE").as_deref() == Ok("1");
    ensure!(
        !(push && pull) && (!(push || pull) || impact),
        "Wrong origin proof mode"
    );
    ensure!(
        !stale || (push && !refresh),
        "Recovery needs a distinct Push replay"
    );
    let blocked = match std::env::var("MAGS_ORIGIN_BLOCKED").as_deref() {
        Ok("conflict") => Some(OriginIssue::Conflicts),
        Ok("lock") => Some(OriginIssue::Busy),
        Ok(_) => anyhow::bail!("Unexpected blocked origin fixture"),
        Err(_) => None,
    };
    ensure!(
        blocked.is_none() || (push && !refresh && !stale),
        "Independent refusal replay required"
    );
    ensure!(!fork || (push && !stale && !refresh && blocked.is_none()), "Independent divergence replay required");
    ensure!(!tracking || fork,"Tracking replay needs fork");
    let ahead = if pull {
        (0, 2)
    } else if push {
        (2, 0)
    } else {
        (0, 0)
    };
    let mut previously_checked = None;
    let mut steps = if blocked.is_some() {
        vec!["ctrl-0", "left", "preview", "blocked", "refreshed"]
    } else {
        vec!["ctrl-0", "left", "preview", "recheck", "receipt"]
    };
    if refresh || stale {
        steps.extend([
            if stale { "recover" } else { "refresh" },
            "refreshed",
            "preview",
            "updated",
        ]);
    }
    if tracking { steps.extend(["tracking","back"]); }
    steps.extend(["right", "left", "return"]);
    for (n, key) in steps.into_iter().enumerate() {
        if key == "recover" {
            // Wait out the production freshness interval. Never change a
            // clock, receipt or ref to manufacture an expired state.
            cx.background_executor()
                .timer(Duration::from_secs(16))
                .await;
        }
        this.update(cx, |app, cx| {
            app.editor.repo_browser.origin.painted.borrow_mut().take();
            app.editor.repo_browser.origin.refresh_bounds.take();
            app.editor.repo_browser.origin.tracking_bounds.take();
            app.editor
                .repo_browser
                .origin
                .change_paint
                .borrow_mut()
                .take();
            cx.notify();
        })?;
        let start = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "Origin replay blocked before {key}"
            );
            let sent = cx.update_window(window, |_, w, cx| -> Result<bool> {
                let sample = this.update(cx, |app, _| -> Result<_> {
                    let e = &app.editor;
                    let Some(root) = e.lab.as_ref() else {
                        anyhow::bail!("No origin lab")
                    };
                    let marker = root.join(".git/mags-origin-preview");
                    ensure!(
                        e.windows.main == Some(window)
                            && w.window_handle() == window
                            && app.backend.studio().is_none()
                            && !e.connected
                            && !e.capture
                            && !e.dock.scene_focus
                            && e.drag.is_none()
                            && e.camera_drag.is_none()
                            && root
                                .join(".mags-disposable")
                                .symlink_metadata()
                                .is_ok_and(|m| m.is_file())
                            && !root.join("ProjectSettings").exists()
                            && marker
                                .symlink_metadata()
                                .is_ok_and(|m| m.is_file() && m.len() == 32)
                            && std::fs::read(&marker).is_ok_and(|bytes| bytes == token.as_bytes())
                            && Arc::ptr_eq(owner.get_or_insert_with(|| e.keys.clone()), &e.keys),
                        "Origin fixture owner changed"
                    );
                    if !w.is_window_active()
                        || !app.editor_unobstructed()
                        || !app.focus.is_focused(w)
                    {
                        return Ok(None);
                    }
                    if n == 0 {
                        return Ok(Some(None));
                    }
                    if app.tab != Tab::Workspace
                        || !app.workspace_ui.browsing_repository()
                        || e.repo_pending
                        || e.repo_checked.is_none()
                        || e.repo.as_ref().is_none_or(|r| r.details.is_none())
                    {
                        return Ok(None);
                    }
                    let b = &e.repo_browser;
                    ensure!(
                        current_plan(e).is_some_and(|p| marked_origin(root, p)
                            && p.branch == "pier"
                            && (p.local != p.cached) == (pull || push))
                            && e.repo
                                .as_ref()
                                .is_some_and(|r| r.upstream == Some(ahead))
                            && b.view == if key == "left" { 0 } else { 4 },
                        "Wrong branch or view at {key}"
                    );
                    if matches!(key, "left" | "right") {
                        return Ok(Some(None));
                    }
                    if b.origin.pending.is_some() {
                        return Ok(None);
                    }
                    let Some((bounds, mut data)) = b.origin.painted.borrow_mut().take() else {
                        return Ok(None);
                    };
                    if impact {
                        let painted = b.origin.change_paint.borrow_mut().take();
                        if key == "blocked" {
                            let Some((ticket, reason)) = painted else { return Ok(None) };
                            let expected = blocked.ok_or_else(||anyhow::anyhow!("Missing refusal type"))?;
                            ensure!(
                                Arc::ptr_eq(&ticket, &b.origin.generation)
                                && data["tip"].is_null() && data["recover"] == true
                                && b.origin.last.as_ref().is_some_and(|v| v.3.as_ref().err() == Some(&expected))
                                && e.repo.as_ref().and_then(|r|r.conflicts) == Some(if expected == OriginIssue::Conflicts {1} else {0}),
                                "Expected a fresh visible refusal on the exact checkout"
                            );
                            data["net"] = reason;
                            previously_checked = e.repo_checked;
                            return Ok(Some(Some((bounds, data))));
                        }
                        data["net"] = if data["tip"].is_null() {
                            ensure!(painted.is_none(), "Stale path warning after origin reset");
                            Value::Null
                        } else {
                            let Some((ticket, evidence)) = painted else {
                                return Ok(None);
                            };
                            ensure!(
                                Arc::ptr_eq(&ticket, &b.origin.generation),
                                "Impact rows belong to an earlier origin read"
                            );
                            evidence
                        };
                    }
                    if key == "recover" {
                        ensure!(
                            data["recover"] == true && data["tip"].is_null()
                                && b.origin.last.as_ref().is_some_and(|v|
                                    Some(v.2) == previous && v.2.elapsed() >= Duration::from_secs(15)
                                    && matches!(&v.3, Ok(proof) if matches!(proof.push, PushPreview::FastForward { .. }))),
                            "Missing expired Push or fresh local recovery action"
                        );
                        previously_checked = e.repo_checked;
                        return Ok(Some(Some((bounds, data))));
                    }
                    if tracking && matches!(key,"receipt"|"tracking"|"back") {
                        if b.origin.tracking != (key=="tracking") {return Ok(None);}
                        let Some((_,_,at,Ok(proof))) = &b.origin.last else {anyhow::bail!("Origin disappeared");};
                        ensure!(proof.tracking_files.is_some() && proof.divergence.is_some() &&
                            data["tip"].as_str()==Some(proof.tip.as_str()) && !b.origin.refresh_local(),
                            "Missing independently verified tracking and branch observations");
                        let Some(hit)=b.origin.tracking_bounds.take() else {return Ok(None);};
                        if key=="receipt" {
                            ensure!(previous!=Some(*at),"No fresh recheck");
                            previous=Some(*at);
                        } else {
                            ensure!(previous==Some(*at),"Switching preview read another receipt");
                        }
                        return Ok(Some(Some((hit,data))));
                    }
                    if key == "refresh" {
                        let Some(refresh) = b.origin.refresh_bounds.take() else {
                            return Ok(None);
                        };
                        ensure!(
                            b.origin
                                .last
                                .as_ref()
                                .is_some_and(|v| Some(v.2) == previous)
                                && !data["tip"].is_null(),
                            "Refresh did not follow the reviewed receipt"
                        );
                        previously_checked = e.repo_checked;
                        return Ok(Some(Some((refresh, data))));
                    }
                    if key == "refreshed" {
                        ensure!(
                            previously_checked.is_some() && e.repo_checked > previously_checked,
                            "No new local repository observation after Check again"
                        );
                    }
                    if matches!(key, "preview" | "return" | "refreshed") {
                        ensure!(
                            b.origin.last.is_none() && data["tip"].is_null(),
                            "Inherited prior preview"
                        );
                    } else {
                        let Some((_, _, at, Ok(proof))) = &b.origin.last else {
                            anyhow::bail!("Origin read unavailable")
                        };
                        ensure!(
                            data["tip"].as_str() == Some(proof.tip.as_str())
                                && previous != Some(*at),
                            "Missing fresh visible receipt"
                        );
                        previous = Some(*at);
                    }
                    Ok(Some(Some((bounds, data))))
                })??;
                if !w.is_window_active() {
                    if !activated && start.elapsed() >= Duration::from_millis(420) {
                        activated = true;
                        cx.activate(true);
                        w.activate_window();
                    }
                    return Ok(false);
                }
                let Some(sample) = sample else {
                    return Ok(false);
                };
                if let Some((bounds, data)) = sample {
                    let position = bounds.center();
                    let size = w.viewport_size();
                    ensure!(
                        position.x > px(0.)
                            && position.y > px(0.)
                            && position.x < size.width
                            && position.y < size.height,
                        "Clipped preview"
                    );
                    println!("MAGS_ORIGIN_INPUT {}", json!({"step":key,"proof":data}));
                    if matches!(key, "preview" | "recheck" | "refresh" | "recover" | "blocked") || (tracking && matches!(key,"receipt"|"tracking")) {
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
                    }
                } else {
                    println!("MAGS_ORIGIN_INPUT {}", json!({"step":key,"proof":null}));
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
                Ok(true)
            })??;
            if sent {
                if fork && key == "receipt" {
                    println!("MAGS_FORK_CAPTURE receipt");
                    cx.background_executor().timer(Duration::from_millis(4500)).await;
                }
                break;
            }
        }
    }
    Ok(())
}
