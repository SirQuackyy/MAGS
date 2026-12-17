//! The second same-named script and second collection page must survive an
//! explicit edit. A change on the invisible first page retires the first draft.
use super::*;

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);
const KEY: &str = "enum-offline.mixer-b";
const STEPS: [&str; 23] = [
    "ctrl-3",
    "page",
    "open",
    "browse",
    "next",
    "edit",
    "invalid",
    "invalid-enter",
    "correct",
    "race",
    "stale-apply",
    "dismiss",
    "page-again",
    "open-again",
    "browse-again",
    "next-again",
    "edit-again",
    "replace",
    "preview",
    "apply",
    "finish",
    "back",
    "returned",
];

fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-element-fixture");
    std::env::var("MAGS_ELEMENT_EDIT").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum")
        && [
            "MAGS_AUDIO_PAIR",
            "MAGS_URP_PAIR",
            "MAGS_UI_CHILD",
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
            "MAGS_COMPONENT_WRITE",
        ]
        .iter()
        .all(|key| std::env::var_os(key).is_none())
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
    let mut owner = None;
    let mut retired = Value::Null;
    for (i, step) in STEPS.into_iter().enumerate() {
        let started = Instant::now();
        let mut capture = hold > 0 && matches!(i, 5 | 11 | 18 | 20);
        let rev = if i < 10 {
            1
        } else if i < 20 {
            2
        } else {
            3
        };
        let listed = matches!(i,2..=9|13..=22);
        let open = matches!(i,3..=9|14..=22);
        let nested = matches!(i,4..=9|15..=21);
        let second = matches!(i,5..=9|16..=21);
        let field_open = matches!(i,6..=11|17..=19);
        let stale = matches!(i, 10 | 11);
        let (field, at, report) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(9),
                "Missing collection control at {step}"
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
                        && e.state["elementFixture"] == true
                        && e.windows.main == Some(window)
                        && s.active_inspector_window(cx) == Some(window)
                        && channel.upgrade().is_some_and(|tx| e
                            .link
                            .as_ref()
                            .is_some_and(|link| tx.same_channel(&link.send)))
                        && clear_for_picker(s)
                        && (i == 0 || e.panel == Panel::Inspector),
                    "Changed collection owner at {step}"
                );
                if e.busy || c.pending || (i == 10 && e.state["revision"] == 1) {
                    return Ok(None);
                }
                let data = &c.data;
                let d = &data["detail"];
                let draft = c.field.as_ref();
                ensure!(
                    e.state["revision"] == rev
                        && e.state["dirty"] == (rev == 3)
                        && c.matches_edit_revision(&e.state)
                        && data["page"] == usize::from(listed)
                        && data["count"] == 10
                        && d.is_object() == open
                        && d["nested"].is_object() == nested
                        && draft.is_some() == field_open
                        && draft.is_some_and(|d| !c.accepts(&d.ticket)) == stale,
                    "Wrong collection focus or page at {step}"
                );
                if listed {
                    let twin = &data["components"];
                    ensure!(
                        twin[0]["name"] == "Mixer"
                            && twin[0]["key"] == "enum-offline.mixer-a"
                            && twin[1]["name"] == "Mixer"
                            && twin[1]["key"] == KEY
                            && ui::slot_number(data, 1) == Some(10),
                        "Wrong component pair at {step}"
                    );
                }
                if open {
                    ensure!(
                        d["key"] == KEY
                            && d["page"] == usize::from(second)
                            && data["signature"] == rev.to_string().repeat(64),
                        "Changed active component at {step}"
                    );
                    if !nested {
                        ensure!(
                            d["properties"][1]["path"] == "gains"
                                && d["properties"][1]["browseChildren"] == true
                        );
                    }
                }
                let digest = match rev {
                    1 => "a",
                    2 => "b",
                    _ => "c",
                };
                if nested {
                    ensure!(
                        d["elementEdit"]["digest"] == digest.repeat(64)
                            && d["elementCount"] == 14
                            && d["parentPath"] == "gains"
                            && d["nested"]["index"] == 1
                            && d["nested"]["sourcePage"] == 0
                            && d["elementEdit"]["slot"] == 10,
                        "Wrong collection grant at {step}"
                    );
                    if !second {
                        let first = &d["properties"];
                        ensure!(
                            first[0]["value"] == if rev == 1 { 0.25 } else { 1.25 }
                                && first[1]["value"] == if rev == 1 { 1.25 } else { 0.25 },
                            "Missing earlier-page reorder at {step}"
                        );
                    } else {
                        let Some(q) = element::request(data, 1) else {
                            anyhow::bail!("Missing element edit at {step}")
                        };
                        ensure!(
                            q["key"] == KEY
                                && q["elementIndex"] == 13
                                && q["label"] == "#10 · [13] · gains"
                                && q["path"] == "gains.Array.data[13]"
                                && q["value"] == if rev == 3 { -4.75 } else { 13.25 }
                                && d["properties"][0]["value"] == 12.25
                                && draft.is_none_or(|field| field.command == q),
                            "Wrong property target or value at {step}"
                        );
                        if i == 9 {
                            retired = q;
                        } else if i >= 16 {
                            ensure!(
                                retired != q
                                    && retired["elementEdit"]["digest"] != q["elementEdit"]["digest"]
                            );
                        }
                    }
                }
                if stale {
                    ensure!(
                        draft.is_some_and(|v| v.command == retired),
                        "Stale draft adopted a new card"
                    );
                }
                if i == 20 {
                    ensure!(
                        c.notice == "Applied in Unity · Undo available",
                        "Missing edit receipt"
                    );
                }
                let tag = match i {
                    1 | 12 => Some("inspector-next"),
                    2 | 13 => Some("component-read-mixer-b"),
                    3 | 14 | 22 => Some("property-browse"),
                    4 | 15 => Some("property-next"),
                    5 | 16 | 20 => Some("property-edit-item-13"),
                    21 => Some("property-back"),
                    _ => None,
                };
                let mut at = None;
                if let Some(tag) = tag {
                    let hits = e.lab_targets.borrow();
                    let Some(hit) = hits.get(tag) else {
                        if matches!(i, 2 | 3 | 5 | 13 | 14 | 16 | 20 | 22) {
                            c.scroll.scroll_to_bottom();
                        } else {
                            c.scroll.scroll_to_top_of_item(1);
                        }
                        cx.notify();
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
                    if !matches!(i, 20 | 22) {
                        at = Some(hit.center());
                    }
                }
                let row = json!({"step":step,"revision":e.state["revision"],"dirty":e.state["dirty"],"page":data["page"],
                                "key":d["key"],"index":d["properties"][1]["elementIndex"],"source":d["parentPath"],
                                "items":d["elementCount"],"propertyPage":d["page"],"digest":d["elementEdit"]["digest"],
                                "value":if second{d["properties"][1]["value"].clone()}else{Value::Null},
                                "stale":stale,"focus":if field_open{"field"}else{"pane"},"click":at.is_some(),
                                "error":draft.and_then(|field|field.error.clone()),"text":draft.map(|field|field.input.read(cx).text.clone())});
                Ok(Some((draft.map(|d| d.input.clone()), at, row)))
            })??;
            if let Some(ready) = ready {
                if capture {
                    capture = false;
                    println!("MAGS_ELEMENT_CAPTURE {step}");
                    std::io::stdout().flush()?;
                    wait(cx, hold).await;
                    continue;
                }
                break ready;
            }
        };
        if matches!(i, 6 | 17) {
            owner = field.clone();
        }
        if field.is_some() {
            ensure!(field == owner, "Replaced input at {step}");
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
                "Focus changed at {step}"
            );
            println!("MAGS_ENUM {report}");
            std::io::stdout().flush()?;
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
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            } else if matches!(i, 6 | 8 | 17) {
                let f = field
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Missing collection field"))?;
                let text = if i == 6 {
                    "NaN"
                } else if i == 8 {
                    "27.25"
                } else {
                    "-4.75"
                };
                f.update(cx, |input, cx| {
                    input.replace_text_in_range(
                        Some(0..input.text.encode_utf16().count()),
                        text,
                        w,
                        cx,
                    )
                });
            } else if !matches!(i, 9 | 18 | 20 | 22) {
                let key = match i {
                    0 => "ctrl-3",
                    7 | 10 | 19 => "enter",
                    11 => "escape",
                    _ => anyhow::bail!("Unbound collection step {step}"),
                };
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
            Ok(())
        })??;
    }
    println!("MAGS_ENUM_DONE");
    Ok(())
}
