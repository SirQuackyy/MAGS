//! Real input against one disposable protocol peer. The only creation is an
//! in-memory response from this fixture. A Canvas is never added implicitly.
use super::*;

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);

fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-ui-child-fixture");
    std::env::var("MAGS_UI_CHILD").as_deref() == Ok("1")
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
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && !marker.is_symlink()
        && marker.is_file()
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
    let mut prior = Value::Null;
    for (i, step) in [
        "ctrl-3",
        "open",
        "search",
        "pointer",
        "escape",
        "enter",
        "block-enter",
        "race",
        "retired",
        "dismiss",
        "reopen",
        "search-again",
        "fresh",
        "confirm",
        "child",
    ]
    .into_iter()
    .enumerate()
    {
        let started = Instant::now();
        let reviewing = matches!(i, 4 | 6 | 7 | 8 | 13);
        let current = matches!(i, 3 | 5 | 9 | 12);
        let searching = matches!(i, 2 | 11);
        let created = i == 14;
        let mut capture = hold > 0 && matches!(i, 13 | 14);
        let (field, focus, hit, mut row) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Missing UI child paint at {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 190).await;
            let ready=this.update(cx, |s,cx| -> Result<Option<_>> {
                let e=&s.editor;
                let c=&e.components;
                let waiting = created && (c.pending || e.busy) && e.state["selection"]["id"]=="enum-source";
                let who=if created && !waiting {"enum-new-child"} else {"enum-source"};
                ensure!(fixture_session(s,root,nonce,who) && marked(root,nonce)
                    && e.state["uiChildFixture"]==true && e.windows.main==Some(window)
                    && s.active_inspector_window(cx)==Some(window)
                    && channel.upgrade().is_some_and(|tx| e.link.as_ref().is_some_and(|link| tx.same_channel(&link.send)))
                    && (i==0 || e.panel==Panel::Inspector)
                    && clear_for_picker(s), "Unexpected UI child owner at {step}");
                if c.pending || e.busy || (created && e.tree_revision != 2)
                    || (i==8 && e.state["sceneSet"]=="a".repeat(32)) {return Ok(None)}
                let scope=if i<8 {"a"} else if created {"c"} else {"b"};
                ensure!(e.state["sceneSet"]==scope.repeat(32)
                    && e.state["revision"]==if created {3} else {1}
                    && e.state["dirty"]==created && c.matches_edit_revision(&e.state)
                    && c.field.is_some()==searching && c.confirm.is_some()==reviewing
                    && c.catalog.is_object()==(current||reviewing||created)
                    && c.data["count"]==1, "Unexpected Inspector state at {step}");
                let request=c.confirm.as_ref();
                let stale=c.catalog["sceneSet"].is_string() && c.catalog["sceneSet"]!=e.state["sceneSet"];
                if let Some(q)=request {
                    ensure!(q["op"]==ui_child::OP && c.confirmed(q.clone()).is_ok()
                        && ui_child::owner(&e.state,q)!=stale, "Wrong child review at {step}");
                    if i==7 {prior=q.clone();}
                    if i==8 {ensure!(prior==*q && stale, "Review did not expire")}
                    if i==13 {ensure!(prior!=*q && prior["uiChild"]==q["uiChild"]
                        && !ui_child::owner(&e.state,&prior) && !ui_child::reviewed(&c.catalog,&prior),
                        "Retained offer survived refreshed search")}
                }
                if created {
                    ensure!(e.state["selection"]["parent"]=="enum-source"
                        && e.rows.len()==3 && e.rows[2]["id"]==who && e.rows[1]["id"]=="sibling"
                        && c.catalog["query"]=="UnityEngine.Canvas" && c.catalog["items"][0]["reason"]==""
                        && c.catalog["items"][0]["type"]=="UnityEngine.Canvas, UnityEngine.UIModule"
                        && c.notice.starts_with("UI child created"),"No fresh Canvas search on the new child");
                }
                let draft=c.field.as_ref();
                ensure!(draft.is_none_or(|d| d.command["op"]=="search" && c.accepts(&d.ticket)
                    && d.error.is_none() && d.input.read(cx).text.is_empty()),"Invalid search at {step}");
                let tag=match i {
                    1|10 => Some("component-search"),
                    3|5|12 => Some("component-ui-child"),
                    4|6|7|13 => Some("component-confirm"),
                    8 => Some("component-cancel"),
                    9 => Some("component-close"),
                    14 => Some("component-add"),
                    _ => None,
                };
                let hits=e.lab_targets.borrow();
                let mut point_at=None;
                if let Some(tag)=tag {
                    let Some(bounds)=hits.get(tag) else {
                        c.scroll.scroll_to_bottom();
                        cx.notify();
                        return Ok(None)
                    };
                    let visible=c.scroll.bounds();
                    if !visible.contains(&bounds.center()) {
                        let offset=c.scroll.offset();
                        c.scroll.set_offset(point(offset.x,offset.y+visible.center().y-bounds.center().y));
                        cx.notify();
                        return Ok(None);
                    }
                    if matches!(i,1|3|10|13) {point_at=Some(bounds.center());}
                }
                // The status reply can land between the last paint and observation.
                if stale && (hits.contains_key("component-confirm") || hits.contains_key("component-ui-child")) {
                    return Ok(None);
                }
                let focus=if reviewing {c.picker.mounted(Spot::Review)}
                    else if current {c.picker.mounted(Spot::Row(0))}
                    else { Some(pane.clone()) };
                let Some(focus)=focus else{return Ok(None)};
                let row=json!({"step":step,"revision":e.state["revision"],"dirty":e.state["dirty"],
                    "click":point_at.is_some(),"owner":e.state["selection"]["id"],"sceneSet":scope,
                    "target":request.map(|q| &q["uiChild"]["name"]),
                    "confirm":hits.contains_key("component-confirm"),
                    "childControl":hits.contains_key("component-ui-child"),"canvasAdd":hits.contains_key("component-add"),
                    "stale":stale,"rect":c.data["components"][0]["type"]=="UnityEngine.RectTransform","search":null});
                Ok(Some((draft.map(|d|d.input.clone()),focus,point_at,row)))
            })??;
            if let Some(ready) = ready {
                if capture {
                    capture = false;
                    println!("MAGS_UI_CHILD_CAPTURE {step}");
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
                    input.replace_text_in_range(None, "Canvas", w, cx)
                });
                ensure!(f.read(cx).text == "Canvas" && !f.read(cx).composition_pending());
                row["search"] = json!(f.read(cx).text);
            } else {
                ensure!(focus.is_focused(w), "Unexpected picker focus at {step}");
            }
            row["focus"] = json!(if searching {
                "field"
            } else if reviewing {
                "review"
            } else if current {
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
            } else if searching || i == 0 {
                w.dispatch_keystroke(
                    Keystroke::parse(if searching { "enter" } else { "ctrl-3" }).unwrap(),
                    cx,
                );
            } else if !matches!(i, 7 | 14) {
                let key = match i {
                    4 | 8 | 9 => "escape",
                    5 | 6 | 12 => "enter",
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
