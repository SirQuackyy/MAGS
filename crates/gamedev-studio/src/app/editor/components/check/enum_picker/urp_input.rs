//! Native input against one in-memory, explicitly marked URP peer. The grant
//! hash changes without changing the asset name, selection or scene revision.
use super::*;

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);
const STEPS: [&str; 19] = [
    "ctrl-3",
    "open",
    "search",
    "pair",
    "escape",
    "restore",
    "block-enter",
    "swap",
    "stale-click",
    "denied",
    "reopen",
    "search-again",
    "fresh",
    "review",
    "primary",
    "next",
    "companion",
    "previous",
    "returned",
];
const LABELS: [&str; 4] = [
    "confirm-component-object",
    "confirm-component-type",
    "confirm-urp-extra",
    "confirm-urp-pipeline",
];

fn marked(root: &Path, nonce: &str, kind: &str) -> bool {
    let marker = root.join(".mags-urp-pair-fixture");
    matches!(kind, "Light" | "Camera")
        && std::env::var("MAGS_URP_PAIR").as_deref() == Ok(kind)
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum")
        && [
            "MAGS_GRADIENT_VIEW",
            "MAGS_CURVE_VIEW",
            "MAGS_RENDERING_VIEW",
            "MAGS_ATTACHED_FILTERS",
            "MAGS_LAYER_MASK",
            "MAGS_SCRIPT_FLAGS",
            "MAGS_RENDERING_EDIT",
            "MAGS_PHYSICS_EDIT",
            "MAGS_HANDOFF_VIEW",
            "MAGS_COLOR_VIEW",
            "MAGS_ROTATION_VIEW",
            "MAGS_PREFAB_MASK",
            "MAGS_UI_CHILD",
            "MAGS_COMPONENT_WRITE",
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && !marker.is_symlink()
        && marker.is_file()
        && std::fs::read_to_string(marker).ok() == Some(format!("{nonce}:{kind}"))
}

pub(super) async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
    (window, pane, channel): Owner,
    hold: u64,
) -> Result<()> {
    let kind = std::env::var("MAGS_URP_PAIR")?;
    let mut initial = Value::Null;
    let mut cancelled = None;
    let mut denied = None;
    for step in STEPS {
        let started = Instant::now();
        let reviewing = matches!(
            step,
            "escape" | "block-enter" | "swap" | "stale-click" | "review"
        );
        let listed = matches!(step, "pair" | "restore" | "fresh");
        let searching = matches!(step, "search" | "search-again");
        let created = matches!(
            step,
            "primary" | "next" | "companion" | "previous" | "returned"
        );
        let second = matches!(step, "companion" | "previous");
        let expanded = matches!(step, "primary" | "next");
        let changed = matches!(
            step,
            "stale-click" | "denied" | "reopen" | "search-again" | "fresh" | "review"
        ) || created;
        let refused = matches!(step, "denied" | "reopen");
        let mut capture = hold > 0 && matches!(step, "denied" | "review" | "primary" | "companion");
        let (field, focus, hit, mut row) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Missing URP paint at {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 190).await;
            let ready = this.update(cx, |s, cx| -> Result<Option<_>> {
                let e = &s.editor;
                let c = &e.components;
                ensure!(
                    session(s, root, nonce)
                        && marked(root, nonce, &kind)
                        && e.state["urpFixture"] == kind
                        && e.windows.main == Some(window)
                        && s.active_inspector_window(cx) == Some(window)
                        && channel.upgrade().is_some_and(|tx| e
                            .link
                            .as_ref()
                            .is_some_and(|link| tx.same_channel(&link.send)))
                        && (step == "ctrl-3" || e.panel == Panel::Inspector)
                        && clear_for_picker(s),
                    "Unexpected URP owner at {step}"
                );
                if e.busy
                    || c.pending
                    || (step == "stale-click" && e.state["fixturePipeline"] == "a")
                    || (step == "denied" && (e.state["fixtureDenied"] != true || c.data.is_null()))
                {
                    return Ok(None);
                }
                let active = if changed { "b" } else { "a" };
                let data = &c.data;
                ensure!(
                    e.state["revision"] == if created { 3 } else { 1 }
                        && e.state["fixturePipeline"] == active
                        && e.state["fixtureDenied"] == (changed && step != "stale-click")
                        && e.state["selection"]["dirty"] == created
                        && e.state["dirty"] == created
                        && e.state["sceneSet"] == "c".repeat(32)
                        && e.state["treeRevision"] == 1
                        && c.matches_edit_revision(&e.state)
                        && c.field.is_some() == searching
                        && c.confirm.is_some() == reviewing
                        && c.catalog.is_object() == (listed || reviewing)
                        && data["count"] == if created { 9 } else { 7 }
                        && data["page"] == usize::from(second)
                        && data["detail"].is_object() == expanded,
                    "Wrong URP scope or slot page at {step}"
                );
                if refused {
                    ensure!(
                        c.notice == "Change or read not confirmed. Refresh before trying again."
                            && data["signature"] == "1".repeat(64)
                            && data["added"].is_null(),
                        "Missing explicit denial at {step}"
                    );
                }
                let grant = c.confirm.as_ref();
                if let Some(q) = grant {
                    ensure!(
                        q["op"] == pair::URP
                            && q["label"] == kind
                            && pair::owner(&e.state, q)
                            && c.confirmed(q.clone()).is_ok(),
                        "Unbound URP review at {step}"
                    );
                    if step == "escape" {
                        initial = q.clone();
                        cancelled = c.token.clone();
                    }
                    if step == "stale-click" {
                        denied = c.token.clone();
                    }
                    if step == "review" {
                        let mut expected = initial.clone();
                        expected["urpPair"]["pipeline"] = json!("b".repeat(32));
                        ensure!(
                            *q == expected && initial != *q,
                            "Fresh URP review inherited a stale grant"
                        );
                    } else {
                        ensure!(
                            *q == initial,
                            "Unconfirmed change to original review at {step}"
                        );
                    }
                }
                if let Some(old) = &cancelled {
                    if step != "escape" {
                        ensure!(
                            !c.accepts(&Some(old.clone())),
                            "Cancel retained the old grant"
                        );
                    }
                }
                if denied.is_some() && step != "stale-click" {
                    ensure!(
                        !c.accepts(&denied) && c.confirmed(initial.clone()).is_err(),
                        "Denied URP review became valid again at {step}"
                    );
                }
                let (key, slot) = if created {
                    let index = if second { 0 } else { 7 };
                    let part = &data["components"][index];
                    let class = if second {
                        format!("UnityEngine.Rendering.Universal.UniversalAdditional{kind}Data")
                    } else {
                        format!("UnityEngine.{kind}")
                    };
                    let key = if second {
                        "enum-offline.data"
                    } else {
                        "enum-offline.primary"
                    };
                    let slot = ui::slot_number(data, index);
                    ensure!(
                        part["key"] == key
                            && part["type"] == class
                            && part["hidden"] == false
                            && part["missing"] == false
                            && slot == Some(if second { 9 } else { 8 })
                            && data["pages"] == 2,
                        "Wrong URP page member at {step}"
                    );
                    if expanded {
                        ensure!(
                            data["focusSlot"] == 8
                                && data["detail"]["key"] == key
                                && data["added"]["key"] == key
                                && data["added"]["companion"]["key"] == "enum-offline.data"
                                && data["added"]["companion"]["slot"] == 9
                                && c.notice == format!("Added {kind} and URP data · Undo in Unity"),
                            "Pair missing from readback at {step}"
                        );
                    } else {
                        ensure!(data["added"].is_null() && data["focusSlot"].is_null());
                    }
                    (Some(key), slot)
                } else {
                    (None, None)
                };
                let draft = c.field.as_ref();
                ensure!(
                    draft.is_none_or(|d| d.command["op"] == "search"
                        && c.accepts(&d.ticket)
                        && d.error.is_none()
                        && d.input.read(cx).text.is_empty()),
                    "Invalid search at {step}"
                );
                let tag = match step {
                    "open" | "denied" | "reopen" => Some("component-search"),
                    "pair" | "restore" | "fresh" => Some("component-urp"),
                    "primary" => Some("component-fold"),
                    "next" => Some("inspector-next"),
                    "companion" => Some("component-read"),
                    "previous" => Some("inspector-prev"),
                    "returned" if kind == "Light" => Some("component-read-light"),
                    "returned" => Some("component-read-camera"),
                    _ if reviewing => Some("component-confirm"),
                    _ => None,
                };
                let hits = e.lab_targets.borrow();
                let visible = c.scroll.bounds();
                let mut point_at = None;
                if let Some(tag) = tag {
                    let Some(rect) = hits.get(tag) else {
                        if reviewing || matches!(step, "primary" | "returned") {
                            c.scroll.scroll_to_bottom();
                        } else {
                            c.scroll.scroll_to_top_of_item(1);
                        }
                        cx.notify();
                        return Ok(None);
                    };
                    if !visible.contains(&rect.center()) {
                        let offset = c.scroll.offset();
                        c.scroll.set_offset(point(
                            offset.x,
                            offset.y + visible.center().y - rect.center().y,
                        ));
                        cx.notify();
                        return Ok(None);
                    }
                    if matches!(
                        step,
                        "open" | "pair" | "stale-click" | "reopen" | "review" | "next" | "previous"
                    ) {
                        point_at = Some(rect.center());
                    }
                }
                ensure!(
                    !hits.contains_key("component-add") && !hits.contains_key("component-ui-child"),
                    "Unexpected alternative add at {step}"
                );
                if hits.contains_key("component-urp") != listed
                    || hits.contains_key("component-confirm") != reviewing
                {
                    return Ok(None);
                }
                if reviewing {
                    let mut y = visible.top();
                    for label in LABELS {
                        let Some(rect) = hits.get(label) else {
                            return Ok(None);
                        };
                        ensure!(
                            rect.size.width >= px(90.)
                                && rect.size.height >= px(9.)
                                && rect.top() >= y - px(1.)
                                && visible.contains(&rect.center()),
                            "Clipped or unordered {label} at {step}"
                        );
                        y = rect.bottom();
                    }
                    ensure!(
                        hits["component-confirm"].top() >= y
                            && hits.contains_key("component-cancel"),
                        "Incomplete URP action row at {step}"
                    );
                } else if LABELS.iter().any(|tag| hits.contains_key(tag)) {
                    return Ok(None);
                }
                let focus = if reviewing {
                    c.picker.mounted(Spot::Review)
                } else if listed {
                    c.picker.mounted(Spot::Row(0))
                } else {
                    Some(pane.clone())
                };
                let Some(focus) = focus else { return Ok(None) };
                let trace = json!({"step":step,"owner":e.state["selection"]["id"],"kind":kind,
                    "revision":e.state["revision"],"dirty":e.state["dirty"],"pipeline":active,
                    "review":grant.map(|q|&q["urpPair"]),"pair":hits.contains_key("component-urp"),
                    "confirm":hits.contains_key("component-confirm"),"click":point_at.is_some(),
                    "refused":refused,"page":data["page"],"count":data["count"],
                    "key":key,"slot":slot,"expanded":expanded,"search":null});
                Ok(Some((
                    draft.map(|d| d.input.clone()),
                    focus,
                    point_at,
                    trace,
                )))
            })??;
            if let Some(ready) = ready {
                if capture {
                    capture = false;
                    println!("MAGS_URP_CAPTURE {step}");
                    std::io::stdout().flush()?;
                    wait(cx, hold).await;
                    continue;
                }
                break ready;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Unexpected active window at {step}"
            );
            if let Some(f) = &field {
                ensure!(
                    f.read(cx).focus_handle().is_focused(w) && !f.read(cx).composition_pending()
                );
                f.update(cx, |input, cx| {
                    input.replace_text_in_range(None, &kind, w, cx)
                });
                ensure!(f.read(cx).text == kind && !f.read(cx).composition_pending());
                row["search"] = json!(f.read(cx).text);
            } else {
                ensure!(focus.is_focused(w), "Unexpected picker focus at {step}");
            }
            row["focus"] = json!(if searching {
                "field"
            } else if reviewing {
                "review"
            } else if listed {
                "row"
            } else {
                "pane"
            });
            println!("MAGS_ENUM {row}");
            std::io::stdout().flush()?;
            if let Some(position) = hit {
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
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            } else if searching || step == "ctrl-3" {
                w.dispatch_keystroke(
                    Keystroke::parse(if searching { "enter" } else { "ctrl-3" }).unwrap(),
                    cx,
                );
            } else if !matches!(
                step,
                "swap" | "denied" | "primary" | "companion" | "returned"
            ) {
                let key = match step {
                    "escape" => "escape",
                    "restore" | "block-enter" | "fresh" => "enter",
                    _ => anyhow::bail!("Unbound control"),
                };
                let keystroke = Keystroke::parse(key).unwrap();
                w.dispatch_event(
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    cx,
                );
                w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
            }
            Ok(())
        })??;
    }
    println!("MAGS_ENUM_DONE");
    Ok(())
}
