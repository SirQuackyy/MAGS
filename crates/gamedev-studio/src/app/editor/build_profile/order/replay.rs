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
fn inclusion_snapshot(app: &StudioApp, index: usize, uncertain: bool) -> bool {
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
        || p.page != 0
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
    let case = std::env::var("MAGS_ORDER_CASE").unwrap_or_default();
    let inclusion = matches!(case.as_str(), "inclusion" | "inclusion-stale");
    let uncertain = case == "inclusion-stale";
    ensure!(case.is_empty() || inclusion, "unknown scene order scenario");
    let steps: &[&str] = if uncertain {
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
    for (index, &step) in steps.iter().enumerate() {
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
                if inclusion {
                    if !inclusion_snapshot(app, index, uncertain) {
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
                    Some(e.lab_targets.borrow().get(step)?.center())
                };
                Some((e.windows.main?, hit))
            })?
            else {
                continue;
            };
            if inclusion {
                if !cx.update_window(handle, |_, w, cx| {
                    w.is_window_active() && cx.active_window() == Some(handle)
                })? {
                    ensure!(!active, "lost active window");
                    continue;
                }
                active = true;
            } else if !active {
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
        if step == "order-cancel" && std::env::var("MAGS_ORDER_CAPTURE").as_deref() == Ok("1") {
            cx.background_executor().timer(Duration::from_secs(3)).await;
        }
        if inclusion {
            ensure!(
                this.update(cx, |s, _| inclusion_snapshot(s, index, uncertain)
                    && s.editor.windows.main == Some(handle)
                    && position
                        == s.editor.lab_targets.borrow().get(step).map(|r| r.center()))?,
                "stale scene inclusion control"
            );
            ensure!(
                cx.update_window(handle, |_, w, cx| {
                    let dim = w.viewport_size();
                    w.is_window_active()
                        && cx.active_window() == Some(handle)
                        && !w.modifiers().modified()
                        && w.pending_input().is_none()
                        && position.is_none_or(|p| {
                            p.x > px(4.)
                                && p.x < dim.width - px(4.)
                                && p.y > px(8.)
                                && p.y < dim.height - px(24.)
                        })
                })?,
                "inactive or clipped scene inclusion control"
            );
            if step == "finish" {
                println!("MAGS_INCLUSION verified={}", !uncertain);
            }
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
