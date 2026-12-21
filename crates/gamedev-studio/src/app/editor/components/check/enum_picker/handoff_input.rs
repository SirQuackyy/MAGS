//! A private protocol fixture with two copies of the same component. Exercise
//! the real listeners and target guards, stopping before the OS pasteboard or Unity.
use super::*;

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);

const KEY_OTHER: &str = "enum-fixture.other";
const LOCATION: &str = "Edit Mode  ·  Revision 1\nEnum Fixture.unity  /  Signal\n#2  ·  Fixture.Movement  /  trajectory  ·  Read-only field";

pub(in crate::app::editor::components) fn marked(e: &Editor) -> bool {
    let Some(root) = e.lab.as_deref() else {
        return false;
    };
    let Some(nonce) = e.state["fixtureNonce"].as_str() else {
        return false;
    };
    let marker = root.join(".mags-handoff-fixture");
    std::env::var("MAGS_HANDOFF_VIEW").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum")
        && std::env::var("MAGS_ENUM_NONCE").as_deref() == Ok(nonce)
        && [
            "MAGS_GRADIENT_VIEW",
            "MAGS_CURVE_VIEW",
            "MAGS_RENDERING_VIEW",
            "MAGS_ATTACHED_FILTERS",
            "MAGS_LAYER_MASK",
        ]
        .iter()
        .all(|v| std::env::var_os(v).is_none())
        && e.state["handoffFixture"] == true
        && isolated(root, nonce)
        && marker.is_file()
        && !marker.is_symlink()
        && std::fs::read_to_string(marker).as_deref().ok() == Some(nonce)
}

// In the opt-in lab even a lost marker must never fall through to external I/O.
// Print only verified fixture constants. Any unexpected payload fails the trace.
pub(in crate::app::editor::components) fn observe(
    e: &Editor,
    action: &Value,
    refused: bool,
    location: Option<&str>,
) -> bool {
    if e.lab.is_none() || std::env::var_os("MAGS_HANDOFF_VIEW").is_none() {
        return false;
    }
    let shown = &action["handoff"];
    let expected = json!({"kind":"field","index":0,"slot":2,"path":"trajectory","type":"Fixture.Movement",
        "route":null,"key":KEY,"signature":"1".repeat(64),"stamp":"fixture","page":0,"propertyPage":0,
        "revision":1,"treeRevision":1,"playing":false});
    let copy = action["op"] == "copyLocation";
    if !marked(e) || (!copy && action["op"] != "unity") || shown != &expected {
        println!("MAGS_HANDOFF_INVALID");
        return true;
    }
    if location != (copy && !refused).then_some(LOCATION) {
        println!("MAGS_HANDOFF_INVALID");
        return true;
    }
    let receipt = json!({"op":action["op"],"accepted":!refused,"slot":shown["slot"],"key":shown["key"],
        "path":shown["path"],"type":shown["type"],"location":location});
    println!("MAGS_HANDOFF_RESULT {receipt}");
    true
}

pub(super) async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
    (window, pane, channel): Owner,
    hold: u64,
) -> Result<()> {
    for (i, step) in [
        "ctrl-3",
        "open",
        "copy-project",
        "unity-project",
        "copy-replaced",
        "unity-replaced",
        "copy-disconnected",
        "unity-disconnected",
        "copy",
        "unity",
        "finish",
    ]
    .into_iter()
    .enumerate()
    {
        let tag = match step {
            "ctrl-3" | "finish" => None,
            "open" => Some("component-read-handoff"),
            t if t.starts_with("copy") => Some("property-preview-path"),
            _ => Some("property-preview-unity"),
        };
        let started = Instant::now();
        let at = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(8),
                "No fresh handoff target at {step}"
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
                        && marked(e)
                        && s.active_inspector_window(cx) == Some(window)
                        && e.windows.main == Some(window)
                        && channel.upgrade().is_some_and(|tx| e
                            .link
                            .as_ref()
                            .is_some_and(|l| tx.same_channel(&l.send)))
                        && s.editor_unobstructed()
                        && e.state["revision"] == 1
                        && e.state["treeRevision"] == 1
                        && e.state["dirty"] == false
                        && e.state["inspectorStamp"] == "fixture"
                        && c.field.is_none()
                        && c.confirm.is_none()
                        && c.catalog.is_null()
                        && (i == 0 || e.panel == Panel::Inspector),
                    "Unexpected handoff session at {step}"
                );
                if e.busy || c.pending {
                    return Ok(None);
                }
                let d = &c.data["detail"];
                let items = &c.data["components"];
                ensure!(
                    items.as_array().is_some_and(|v| v.len() == 2)
                        && items[0]["key"] == KEY_OTHER
                        && items[1]["key"] == KEY
                        && items[0]["type"] == "Fixture.Movement"
                        && items[1]["type"] == items[0]["type"]
                        && c.notice.is_empty()
                        && (if i < 2 {
                            d.is_null()
                        } else {
                            d["key"] == KEY
                                && e.field_handoff("field", 0).is_some_and(|h| h["slot"] == 2)
                        }),
                    "Unexpected handoff selection at {step}"
                );
                let hits = e.lab_targets.borrow();
                ensure!(
                    !hits.contains_key("property-edit") && !hits.contains_key("property-toggle")
                );
                if i >= 2
                    && (!hits.contains_key("property-preview-path")
                        || !hits.contains_key("property-preview-unity"))
                {
                    c.scroll.scroll_to_top_of_item(1);
                    return Ok(None);
                }
                let Some(tag) = tag else {
                    return Ok(Some(None));
                };
                let Some(hit) = hits.get(tag) else {
                    c.scroll.scroll_to_top_of_item(1);
                    return Ok(None);
                };
                let bounds = c.scroll.bounds();
                if !bounds.contains(&hit.center()) {
                    let offset = c.scroll.offset();
                    c.scroll.set_offset(point(
                        offset.x,
                        offset.y + bounds.center().y - hit.center().y,
                    ));
                    cx.notify();
                    return Ok(None);
                }
                Ok(Some(Some(hit.center())))
            })??;
            if let Some(at) = ready {
                break at;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && pane.is_focused(w)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Lost handoff focus at {step}"
            );
            let report = json!({"step":step,"revision":1,"dirty":false,"click":at.is_some(),
                "painted":if i>=2 {2} else {0},"hover":false});
            println!("MAGS_HANDOFF {report}");
            std::io::stdout().flush()?;
            if step == "ctrl-3" {
                w.dispatch_keystroke(Keystroke::parse("ctrl-3").unwrap(), cx);
            }
            if let Some(position) = at {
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
                // No await, repaint, bridge message or change to the lab root.
                // Replace only synthetic in-memory data across this mouse-up.
                let swap = |s: &mut StudioApp, restore: bool| -> Result<()> {
                    let e = &mut s.editor;
                    if step.ends_with("-project") {
                        let link = e
                            .link
                            .as_mut()
                            .ok_or_else(|| anyhow::anyhow!("Lost fixture"))?;
                        link.root = if restore {
                            root.to_owned()
                        } else {
                            root.join("other-project")
                        };
                    } else if step.ends_with("-replaced") {
                        let key = if restore {
                            KEY
                        } else {
                            "enum-fixture.replacement"
                        };
                        e.components.data["components"][1]["key"] = json!(key);
                        e.components.data["detail"]["key"] = json!(key);
                    } else if step.ends_with("-disconnected") {
                        e.connected = restore;
                    }
                    Ok(())
                };
                this.update(cx, |s, _| swap(s, false))??;
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                this.update(cx, |s, _| swap(s, true))??;
            }
            Ok(())
        })??;
        if step == "copy" {
            wait(cx, hold.max(600)).await;
        }
    }
    println!("MAGS_HANDOFF_DONE");
    Ok(())
}
