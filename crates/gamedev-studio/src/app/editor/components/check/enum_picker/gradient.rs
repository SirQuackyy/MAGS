//! Isolated synthetic read. Use the real component foldout, then move across
//! the painted ramp and require the malformed second row to stay text only.
use super::*;

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);

fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-gradient-fixture");
    std::env::var("MAGS_GRADIENT_VIEW").as_deref() == Ok("1")
        && std::env::var_os("MAGS_ATTACHED_FILTERS").is_none()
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
    for (i, step) in ["ctrl-3", "open", "left", "right", "middle", "finish"]
        .into_iter()
        .enumerate()
    {
        let started = Instant::now();
        let (at, report) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(8),
                "No current gradient paint at {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 170).await;
            let ready=this.update(cx,|s,cx| -> Result<Option<_>> {
                let e=&s.editor;
                let c=&e.components;
                ensure!(session(s,root,nonce) && marked(root,nonce) &&
                    s.active_inspector_window(cx)==Some(window) && e.windows.main==Some(window) &&
                    channel.upgrade().is_some_and(|tx|e.link.as_ref().is_some_and(|l|tx.same_channel(&l.send)))
                    && s.editor_unobstructed() && e.state["gradientFixture"]==true &&
                    e.state["revision"]==1 && e.state["dirty"]==false && e.state["inspectorStamp"]=="fixture"
                    && c.field.is_none() && c.confirm.is_none() && c.catalog.is_null() &&
                    (i==0 || e.panel==Panel::Inspector),"Foreign session or edit at {step}");
                if e.busy || c.pending {return Ok(None);}
                let detail=&c.data["detail"];
                let hits=e.lab_targets.borrow();
                ensure!(!hits.contains_key("gradient-unexpected") && !hits.contains_key("property-edit")
                    && !hits.contains_key("property-toggle"),"Malformed or editable gradient at {step}");
                let mut painted=0;
                let at=if i<2 {
                    ensure!(detail.is_null());
                    if i==0 {None} else {
                        let Some(bounds)=hits.get("component-read") else {return Ok(None)};
                        if !c.scroll.bounds().contains(&bounds.center()) { c.scroll.scroll_to_top_of_item(1); return Ok(None); }
                        Some(bounds.center())
                    }
                } else {
                    let fields=&detail["properties"];
                    ensure!(detail["key"]==KEY && fields.as_array().is_some_and(|v|v.len()==2)
                        && fields[0]["path"]=="sky" && fields[1]["path"]=="broken"
                        && fields[0]["editable"]==false && fields[1]["editable"]==false);
                    let (Some(a),Some(b),Some(corner))=(hits.get("gradient-left"),hits.get("gradient-middle"),hits.get("gradient-right")) else {
                        c.scroll.scroll_to_top_of_item(1);
                        return Ok(None);
                    };
                    let [left,middle,right]=[a.center(),b.center(),corner.center()];
                    ensure!(left.x<middle.x && middle.x<right.x && left.y==middle.y && middle.y==right.y
                        && a.size.width>=px(2.) && b.size.height>=px(12.) && corner.size.width>=px(2.)
                        && [left,middle,right].into_iter().all(|at|c.scroll.bounds().contains(&at)),"Clipped or disordered gradient");
                    painted=3;
                    match step {"left"=>Some(left),"middle"=>Some(middle),"right"=>Some(right),_=>None}
                };
                let report=json!({"step":step,"revision":e.state["revision"],"dirty":e.state["dirty"],
                    "click":i==1,"painted":painted,"hover":matches!(step,"left"|"right"|"middle")});
                Ok(Some((at,report)))
            })??;
            if let Some(ready) = ready {
                break ready;
            }
        };
        let hits = this.update(cx, |s, _| s.editor.lab_targets.clone())?;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && pane.is_focused(w)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Focus lost before {step}"
            );
            println!("MAGS_GRADIENT {report}");
            std::io::stdout().flush()?;
            if let Some(position) = at {
                hits.borrow_mut().remove("gradient-hover");
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                if step != "open" {
                    ensure!(
                        hits.borrow()
                            .get("gradient-hover")
                            .is_some_and(|hit| hit.center() == position),
                        "Mouse move missed the painted {step} swatch"
                    );
                } else {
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
                }
            } else if step == "ctrl-3" {
                w.dispatch_keystroke(Keystroke::parse("ctrl-3").unwrap(), cx);
            }
            Ok(())
        })??;
        if step == "middle" {
            wait(cx, hold.max(650)).await;
        }
    }
    println!("MAGS_GRADIENT_DONE");
    Ok(())
}
