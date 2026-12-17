//! Read-only search replay. It shares the enum peer's disposable owner and
//! requires its own challenge, with no Unity Editor or project accepted.
use super::*;

fn isolated_search(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-attached-fixture");
    std::env::var("MAGS_ATTACHED_FILTERS").as_deref() == Ok("1")
        && marker.is_file()
        && !marker.is_symlink()
        && std::fs::read_to_string(marker).as_deref().ok() == Some(nonce)
}

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);

pub(super) async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
    (window, pane, channel): Owner,
    hold: u64,
) -> Result<()> {
    let mut input_owner = None;
    for (i, (step, tag)) in [
        ("ctrl-3", None),
        ("off", Some("attached-off")),
        ("search", Some("attached-search")),
        ("type", None),
        ("submit", None),
        ("next", Some("attached-next")),
        ("target", Some("attached-slot-18")),
        ("back", Some("attached-back")),
        ("clear", Some("attached-off")),
        ("missing", Some("attached-missing")),
        ("close", Some("attached-close")),
        ("finish", None),
    ]
    .into_iter()
    .enumerate()
    {
        let started = Instant::now();
        let mut capture = hold > 0 && matches!(step, "back" | "clear");
        let (field, hit, mut row) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(9),
                "No fresh attached control at {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 200).await;
            let ready = this.update(cx, |s, cx| -> Result<Option<_>> {
                let e = &s.editor;
                let c = &e.components;
                ensure!(session(s, root, nonce) && isolated_search(root, nonce)
                    && e.windows.main == Some(window) && s.active_inspector_window(cx) == Some(window)
                    && channel.upgrade().is_some_and(|tx| e.link.as_ref().is_some_and(|l| tx.same_channel(&l.send)))
                    && clear_for_picker(s) && e.state["attachedFixture"] == true
                    && e.state["revision"] == 1 && e.state["dirty"] == false
                    && e.state["inspectorStamp"] == "fixture" && e.state["componentEdited"].is_null()
                    && (i == 0 || e.panel == Panel::Inspector), "Attached fixture owner changed at {step}");
                if e.busy || c.pending {
                    return Ok(None);
                }
                let draft = c.field.as_ref();
                ensure!(draft.is_some() == matches!(step, "type" | "submit") &&
                    draft.is_none_or(|d| d.command["op"] == "findAttached" && d.command["filter"] == "disabled"
                        && c.accepts(&d.ticket) && d.error.is_none() && d.enum_hit.is_none()),
                    "Unexpected field at {step}");
                let panel = &c.data;
                let view = &panel["browse"];
                let detail = &panel["detail"];
                let slots = view["items"].as_array().map(|items|
                    items.iter().map(|row| row["slot"].clone()).collect::<Vec<_>>());
                ensure!(c.notice.is_empty() && c.catalog.is_null() && c.confirm.is_none() &&
                    c.stamp == "fixture" && panel["count"] == 18 && c.attached_back.is_some() == (step == "back")
                    && (if step == "back" { detail["key"] == "lamp.18" && panel["focusSlot"] == 18 }
                        else { detail.is_null() && panel["focusSlot"].is_null() }),
                    "Unexpected component page at {step}");
                let at = if let Some(tag) = tag {
                    let Some(hit) = e.lab_targets.borrow().get(tag).copied() else {
                        c.scroll.scroll_to_top_of_item(1);
                        return Ok(None);
                    };
                    let bounds = c.scroll.bounds();
                    if !bounds.contains(&hit.center()) {
                        let offset = c.scroll.offset();
                        c.scroll.set_offset(point(offset.x, offset.y + bounds.center().y - hit.center().y));
                        cx.notify();
                        return Ok(None);
                    }
                    Some(hit.center())
                } else { None };
                let text = draft.map(|d| d.input.read(cx).text.clone());
                let row = json!({"i":i,"step":step,"click":at.is_some(),"revision":e.state["revision"],
                    "dirty":e.state["dirty"],"text":text,"page":panel["page"],"key":detail["key"],
                    "slot":panel["focusSlot"],"back":c.attached_back.is_some(),"slots":slots,
                    "filter":view["filter"],"query":view["query"],"resultsPage":view["page"],"count":view["count"]});
                Ok(Some((draft.map(|d| d.input.clone()), at, row)))
            })??;
            if let Some(ready) = ready {
                if capture {
                    capture = false;
                    println!("MAGS_ATTACHED_CAPTURE {step}");
                    std::io::stdout().flush()?;
                    wait(cx, hold).await;
                    continue;
                }
                break ready;
            }
        };
        if step == "type" {
            input_owner = field.clone();
        } else if step == "submit" {
            ensure!(field == input_owner, "Search field changed");
        }
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let focused = field.as_ref().map_or_else(
                || pane.is_focused(w),
                |f| f.read(cx).focus_handle().is_focused(w) && !f.read(cx).composition_pending(),
            );
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && focused
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Unexpected attached focus at {step}"
            );
            row["focus"] = json!(if field.is_some() { "field" } else { "pane" });
            println!("MAGS_ATTACHED {row}");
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
            } else if step == "type" {
                let input = field
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Missing search field"))?;
                ensure!(input.read(cx).text.is_empty());
                input.update(cx, |f, cx| f.replace_text_in_range(None, "Lamp", w, cx));
            } else if step != "finish" {
                let key = if step == "submit" {
                    ensure!(row["text"] == "Lamp");
                    "enter"
                } else {
                    ensure!(step == "ctrl-3");
                    "ctrl-3"
                };
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
            Ok(())
        })??;
    }
    println!("MAGS_ATTACHED_DONE");
    Ok(())
}
