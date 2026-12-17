//! A Camera culling mask on the isolated protocol peer. Keep both component
//! identity and its signature fixed while a project layer is renamed.
use super::*;

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);
const FIELD: &str = "m_CullingMask";
const BEFORE: i32 = i32::MIN | 1;
const SOURCE: i32 = 33;
const ON: &str = "confirm-layers-on";
const OFF: &str = "confirm-layers-off";

fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-prefab-mask-fixture");
    std::env::var("MAGS_PREFAB_MASK").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum")
        && [
            "MAGS_GRADIENT_VIEW",
            "MAGS_CURVE_VIEW",
            "MAGS_RENDERING_VIEW",
            "MAGS_ATTACHED_FILTERS",
            "MAGS_HANDOFF_VIEW",
            "MAGS_COLOR_VIEW",
            "MAGS_ROTATION_VIEW",
            "MAGS_LAYER_MASK",
            "MAGS_PHYSICS_EDIT",
            "MAGS_RENDERING_EDIT",
            "MAGS_SCRIPT_FLAGS",
            "MAGS_COMPONENT_WRITE",
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && marker.is_file()
        && !marker.is_symlink()
        && std::fs::read_to_string(marker).as_deref().ok() == Some(nonce)
}

pub(super) async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
    (window, pane, channel): Owner,
    hold: u64,
) -> Result<()> {
    let mut old = None;
    let mut old_review = Value::Null;
    for (i, step) in [
        "ctrl-3",
        "open",
        "compare",
        "cancel",
        "reopen-review",
        "race",
        "retired",
        "reopen-component",
        "fresh-compare",
        "preview",
        "confirm",
        "finish",
    ]
    .into_iter()
    .enumerate()
    {
        let tag = match i {
            1 | 7 => Some("component-read"),
            2 | 4 | 8 => Some("property-revert"),
            3 => Some("component-cancel"),
            10 => Some("component-confirm"),
            _ => None,
        };
        let started = Instant::now();
        let (position, report) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(7),
                "No current mask review paint at {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 180).await;
            let ready = this.update(cx, |s, cx| -> Result<Option<_>> {
                let e = &s.editor;
                let c = &e.components;
                ensure!(
                    session(s, root, nonce)
                        && marked(root, nonce)
                        && e.state["prefabMaskFixture"] == true
                        && e.windows.main == Some(window)
                        && s.active_inspector_window(cx) == Some(window)
                        && channel.upgrade().is_some_and(|tx| e
                            .link
                            .as_ref()
                            .is_some_and(|link| tx.same_channel(&link.send)))
                        && s.editor_unobstructed()
                        && c.field.is_none()
                        && c.catalog.is_null(),
                    "Changed prefab mask owner or focus at {step}"
                );
                if e.busy || c.pending || (i == 6 && e.state["revision"] == 1) {
                    return Ok(None);
                }
                let revision = if i < 6 {
                    1
                } else if i == 11 {
                    3
                } else {
                    2
                };
                let expanded = matches!(i, 2..=5 | 8..=11);
                let reviewing = matches!(i, 3 | 5 | 9 | 10);
                let retired = matches!(i, 6 | 7);
                let data = &c.data;
                let detail = &data["detail"];
                let slot = &data["components"][0];
                ensure!(
                    e.state["revision"] == revision
                        && e.state["dirty"] == (i == 11)
                        && (i == 0 || e.panel == Panel::Inspector)
                        && c.matches_edit_revision(&e.state)
                        && c.confirm.is_some() == reviewing
                        && detail.is_object() == expanded
                        && slot["key"] == KEY
                        && slot["type"] == "UnityEngine.Camera"
                        && slot["prefabOrigin"] == "source"
                        && slot["override"] == true
                        && data["signature"]
                            == if i == 11 {
                                "3".repeat(64)
                            } else {
                                "1".repeat(64)
                            }
                        && (c.notice == "Unity changed. Reopen the component to review it again.")
                            == retired
                        && (c.notice == "Reverted to prefab · Undo in Unity") == (i == 11),
                    "Unexpected owner, revision or card at {step}"
                );
                let fields = &detail["properties"];
                let mask = layers::current(&fields[0]);
                let comparison = ui::revert_request(data, FIELD);
                if expanded {
                    ensure!(
                        detail["key"] == KEY
                            && detail["page"] == 0
                            && fields.as_array().is_some_and(|r| r.len() == 2)
                            && fields[0]["path"] == FIELD
                            && mask == Some(if i == 11 { SOURCE } else { BEFORE })
                            && fields[0]["prefabOrigin"]
                                == if i == 11 { "inherited" } else { "override" }
                            && comparison.is_some() == (i != 11)
                            && fields[1]["path"] == "legacyMask"
                            && fields[1]["displayValues"] == json!([-1])
                            && fields[1]["override"] == true
                            && ui::revert_request(data, "legacyMask").is_none(),
                        "Incorrect prefab reading at {step}"
                    );
                }
                if i >= 6 {
                    ensure!(
                        old.is_some()
                            && !c.accepts(&old)
                            && c.confirmed(old_review.clone()).is_err(),
                        "Retired prefab review became usable at {step}"
                    );
                }
                let hits = e.lab_targets.borrow();
                let bounds = c.scroll.bounds();
                let mut paint = Value::Null;
                if let Some(review) = &c.confirm {
                    ensure!(
                        comparison.as_ref() == Some(review) && c.confirmed(review.clone()).is_ok(),
                        "Unbound prefab review at {step}"
                    );
                    let (Some(before), Some(after), Some(on), Some(off), Some(ok)) = (
                        hits.get("confirm-override-before"),
                        hits.get("confirm-override-after"),
                        hits.get(ON),
                        hits.get(OFF),
                        hits.get("component-confirm"),
                    ) else {
                        c.scroll.scroll_to_bottom();
                        cx.notify();
                        return Ok(None);
                    };
                    if !bounds.contains(&ok.center()) {
                        c.scroll.scroll_to_bottom();
                        cx.notify();
                        return Ok(None);
                    }
                    ensure!(
                        [before, after].iter().all(|r| {
                            r.size.width >= px(90.)
                                && r.size.height >= px(24.)
                                && bounds.contains(&r.center())
                        }) && before.bottom() <= after.top()
                            && after.bottom() <= on.top()
                            && [on, off].iter().all(|r| {
                                r.size.width >= px(90.)
                                    && r.size.height >= px(9.)
                                    && bounds.contains(&r.center())
                            })
                            && on.center().y < off.center().y
                            && off.center().y < ok.center().y,
                        "Clipped or unordered change labels at {step}"
                    );
                    let Some([Some(enable), Some(disable)]) =
                        layers::change_lines(&review["layerReview"])
                    else {
                        anyhow::bail!("Missing layer deltas at {step}")
                    };
                    paint = json!({
                        "before": review["before"], "after": review["after"],
                        "enable": enable, "disable": disable, "field": review["path"],
                        "source": review["source"], "slot": review["slot"]
                    });
                    if i == 5 {
                        old = c.token.clone();
                        old_review = review.clone();
                    }
                } else {
                    // The changed revision can arrive between the last paint
                    // and this observation. Wait for a fresh, empty review.
                    if i == 6 && hits.contains_key("component-confirm") {
                        return Ok(None);
                    }
                    ensure!(
                        !hits.contains_key("component-confirm")
                            && !hits.contains_key("confirm-override-before")
                            && !hits.contains_key("confirm-override-after")
                            && !hits.contains_key(ON)
                            && !hits.contains_key(OFF),
                        "Retained confirmation controls at {step}"
                    );
                }
                let at = if let Some(tag) = tag {
                    let Some(hit) = hits.get(tag) else {
                        if reviewing {
                            c.scroll.scroll_to_bottom();
                        } else {
                            c.scroll.scroll_to_top_of_item(1);
                        }
                        cx.notify();
                        return Ok(None);
                    };
                    if !bounds.contains(&hit.center()) {
                        let offset = c.scroll.offset();
                        c.scroll.set_offset(point(
                            offset.x,
                            offset.y + bounds.center().y - hit.center().y,
                        ));
                        cx.notify();
                        return Ok(None);
                    }
                    Some(hit.center())
                } else {
                    None
                };
                Ok(Some((
                    at,
                    json!({
                        "step": step, "revision": revision, "dirty": e.state["dirty"],
                        "expanded": expanded, "mask": mask, "paint": paint,
                        "retired": retired, "click": at.is_some(), "focus": "pane",
                        "confirmed": i == 11
                    }),
                )))
            })??;
            if let Some(ready) = ready {
                break ready;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && pane.is_focused(w)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Wrong focus at {step}"
            );
            println!("MAGS_ENUM {report}");
            std::io::stdout().flush()?;
            if let Some(position) = position {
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
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers: Default::default(),
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            } else if i == 0 {
                w.dispatch_keystroke(Keystroke::parse("ctrl-3").unwrap(), cx);
            }
            Ok(())
        })??;
        if i == 9 {
            wait(cx, hold.max(550)).await;
        }
    }
    println!("MAGS_ENUM_DONE");
    Ok(())
}
