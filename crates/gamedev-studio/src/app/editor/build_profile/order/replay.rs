//! Mouse input only, against a synthetic protocol peer with no Unity project.
mod guards;
mod locate;
use super::*;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
use std::{cell::Cell, rc::Rc};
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
fn inclusion_snapshot(app: &StudioApp, index: usize, uncertain: bool, reveal: bool) -> bool {
    let e = &app.editor;
    let p = &e.profile_check;
    if !fixture(app)
        || e.busy
        || e.profile_pending()
        || e.state["dirty"] != false
        || app.tab != Tab::Ship
        || e.state["activeScene"] != "Assets/North Pier.unity"
        || e.capture
        || e.save_unconfirmed
        || p.chooser.is_some()
    {
        return false;
    }
    if reveal {
        return (index == 0 || (p.scope.is_some() && p.scope == app.current_profile_scope()))
            && locate::snapshot(p, index);
    }
    if p.page != 0
        || p.all_slots != (3..=9).contains(&index)
        || p.detail
            != if index < 2 {
                Detail::Summary
            } else {
                Detail::Scenes
            }
        || p.review.is_some() != matches!(index, 4 | 6 | 8)
    {
        return false;
    }
    if index == 0 {
        return p.report.is_none() && p.issue.is_none();
    }
    if p.scope.is_none() || p.scope != app.current_profile_scope() {
        return false;
    }
    if index == 7 && uncertain {
        return p.report.is_none()
            && p.notice.is_none()
            && matches!(p.issue, Some(preflight::Issue::Unconfirmed));
    }
    let Some(report) = &p.report else {
        return false;
    };
    let Some(inventory) = &report.inventory else {
        return false;
    };
    let included = matches!(index, 7 | 8);
    let paths = [
        "Assets/North Pier.unity",
        "Assets/MagsDisabled.unity",
        "Assets/Harbour.unity",
    ];
    if !inventory.slots.iter().map(|s| s.path.as_str()).eq(paths)
        || p.issue.is_some()
        || report.disabled != usize::from(!included)
        || inventory.slots[1].enabled != included
        || inventory.slots[1].guid != format!("{:032x}", 2)
        || inventory.stamp != Some((if included { "d" } else { "c" }).repeat(64))
        || (matches!(index, 7 | 9 | 10) && p.notice != Some("Scene inclusion verified in Unity."))
    {
        return false;
    }
    p.review.as_ref().is_none_or(|order| {
        order.current(p) && matches!(&order.change,Change::Inclusion(edit) if edit.slot==1)
    })
}

async fn replay(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let mut active = false;
    let mut activation: Option<(gpui::AnyWindowHandle, gpui::Subscription)> = None;
    let blurred = Rc::new(Cell::new(false));
    let case = std::env::var("MAGS_ORDER_CASE").unwrap_or_default();
    let reveal = case == "locate-active";
    let inclusion = reveal || matches!(case.as_str(), "inclusion" | "inclusion-stale");
    let uncertain = case == "inclusion-stale";
    ensure!(case.is_empty() || inclusion, "unknown scene order scenario");
    let steps: &[&str] = if reveal {
        locate::STEPS
    } else if uncertain {
        &[
            "check-player",
            "build-scenes",
            "build-all-scenes",
            "order-second-slot",
            "order-cancel",
            "order-second-slot",
            "order-apply",
            "finish",
        ]
    } else if inclusion {
        &[
            "check-player",
            "build-scenes",
            "build-all-scenes",
            "order-second-slot",
            "order-cancel",
            "order-second-slot",
            "order-apply",
            "order-second-slot",
            "order-apply",
            "build-enabled-only",
            "finish",
        ]
    } else {
        &[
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
    };
    let capture = std::env::var("MAGS_ORDER_CAPTURE").as_deref() == Ok("1");
    let ack = if inclusion && capture {
        let token = std::env::var("MAGS_ORDER_CAPTURE_TOKEN")?;
        ensure!(
            token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid capture owner"
        );
        let lab = this
            .update(cx, |s, _| s.editor.lab.clone())?
            .ok_or_else(|| anyhow::anyhow!("missing order lab"))?;
        let path = lab.join("Library").join("order-review.ack");
        let cancel = steps
            .iter()
            .position(|s| *s == "order-cancel")
            .ok_or_else(|| anyhow::anyhow!("missing review step"))?;
        let expected = format!("{}:{cancel}:{case}:{token}", std::process::id());
        ensure!(
            !guards::captured(&path, expected.as_bytes())?,
            "reused capture"
        );
        Some((path, expected))
    } else {
        None
    };
    for (index, &step) in steps.iter().enumerate() {
        let start = Instant::now();
        let (handle, target, visit) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "timeout at {step}"
            );
            let Some((handle, hit, visit)) = this.update(cx, |app, _| {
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
                if inclusion {
                    if !inclusion_snapshot(app, index, uncertain, reveal) {
                        return None;
                    }
                } else if index > 0 {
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
                    Some(*e.lab_targets.borrow().get(step)?)
                };
                Some((e.windows.main?, hit, profile.visit.clone()))
            })?
            else {
                continue;
            };
            if inclusion {
                if let Some((owner, _)) = &activation {
                    ensure!(
                        *owner == handle && !blurred.get(),
                        "step {index} {step}: interrupted activation or replaced window"
                    );
                } else {
                    // Only startup may wait for activation. Never steal focus or
                    // continue after a blur, even after a successful screenshot.
                    let interrupted = blurred.clone();
                    let Some(watch) = cx.update_window(handle, |_, w, cx| {
                        if !w.is_window_active() || cx.active_window() != Some(handle) {
                            return None;
                        }
                        this.update(cx, |_, cx| {
                            cx.observe_window_activation(w, move |_, w, cx| {
                                if !w.is_window_active() || cx.active_window() != Some(handle) {
                                    interrupted.set(true);
                                }
                            })
                        })
                        .ok()
                    })?
                    else {
                        continue;
                    };
                    activation = Some((handle, watch));
                }
            } else if !active {
                cx.update_window(handle, |_, w, cx| {
                    cx.activate(true);
                    w.activate_window();
                })?;
                active = true;
                continue;
            }
            if !inclusion && !cx.update_window(handle, |_, w, _| w.is_window_active())? {
                continue;
            }
            break (handle, hit, visit);
        };
        let position = target.map(|r| r.center());
        let gate = ack.as_ref().filter(|_| step == "order-cancel");
        let waiting = Instant::now();
        let mut announced = false;
        loop {
            if inclusion {
                cx.update_window(handle, |_, w, cx| -> Result<()> {
                    let dim = w.viewport_size();
                    let viewport = (f32::from(dim.width), f32::from(dim.height));
                    let point = position.map(|p| (f32::from(p.x), f32::from(p.y)));
                    let state = guards::WindowState {
                        active: w.is_window_active(),
                        primary: cx.active_window() == Some(handle),
                        blurred: blurred.get(),
                        modified: w.modifiers().modified(),
                        composing: w.pending_input().is_some(),
                    };
                    if let Some(reason) = state.block(point, viewport) {
                        anyhow::bail!(
                            "step {index} {step}: {reason} center={point:?} viewport={viewport:?}"
                        );
                    }
                    this.update(cx, |s, _| -> Result<()> {
                        ensure!(
                            inclusion_snapshot(s, index, uncertain, reveal)
                                && s.editor.connected
                                && s.editor.modern
                                && s.owns_build_card(s.editor.lab.as_deref(), false, w)
                                && s.editor.profile_check.visit == visit,
                            "step {index} {step}: changed scene review or owner"
                        );
                        ensure!(
                            target == s.editor.lab_targets.borrow().get(step).copied(),
                            "step {index} {step}: stale painted hit"
                        );
                        Ok(())
                    })??;
                    Ok(())
                })??;
            }
            if !announced {
                if reveal {
                    this.update(cx, |s, _| locate::trace(&s.editor.profile_check, index))?;
                }
                println!("MAGS_ORDER {index} {step}");
                announced = true;
            }
            let Some((path, expected)) = gate else { break };
            ensure!(
                waiting.elapsed() < Duration::from_secs(8),
                "step {index}: capture timeout"
            );
            if guards::captured(path, expected.as_bytes())? {
                println!("MAGS_ORDER_CAPTURED {index} {step}");
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(40))
                .await;
        }
        if !inclusion && step == "order-cancel" && capture {
            cx.background_executor().timer(Duration::from_secs(3)).await;
        }
        if inclusion && step == "finish" {
            println!("MAGS_INCLUSION verified={}", !uncertain);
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
