//! Exercise the real field input and two painted swatches against one
//! synthetic owner, including an alpha replacement while a draft is open.
//! The rotation variant uses the same sequence with a different challenge,
//! input, two real axis charts, and a sign change in the reviewed rotation.
mod rotation_input;
use super::*;

type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);

fn marked(root: &Path, nonce: &str, rotation: bool) -> bool {
    let (env, other, kind, cross) = if rotation {
        ("MAGS_ROTATION_VIEW", "MAGS_COLOR_VIEW", "rotation", "color")
    } else {
        ("MAGS_COLOR_VIEW", "MAGS_ROTATION_VIEW", "color", "rotation")
    };
    let marker = root.join(format!(".mags-{kind}-fixture"));
    let other_marker = root.join(format!(".mags-{cross}-fixture"));
    std::env::var(env).as_deref() == Ok("1")
        && std::env::var_os(other).is_none()
        && !other_marker.exists()
        && !other_marker.is_symlink()
        && [
            "MAGS_HANDOFF_VIEW",
            "MAGS_GRADIENT_VIEW",
            "MAGS_CURVE_VIEW",
            "MAGS_RENDERING_VIEW",
            "MAGS_ATTACHED_FILTERS",
            "MAGS_LAYER_MASK",
            "MAGS_SCRIPT_FLAGS",
        ]
        .iter()
        .all(|v| std::env::var_os(v).is_none())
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
    let rotation = std::env::var_os("MAGS_ROTATION_VIEW").is_some();
    let (signal, flag, edit_tag) = if rotation {
        ("MAGS_ROTATION", "rotationFixture", "property-edit-rotation")
    } else {
        ("MAGS_COLOR", "colorFixture", "property-edit-color")
    };
    for (i, step) in [
        "ctrl-3",
        "open",
        "edit",
        "invalid",
        "invalid-enter",
        if rotation { "correct" } else { "rgba" },
        if rotation { "raw" } else { "transparent" },
        "race",
        "stale-apply",
        "reject",
        "reopen-component",
        "fresh-edit",
        if rotation { "axis" } else { "rgb" },
        "preview",
        "apply",
        "finish",
    ]
    .into_iter()
    .enumerate()
    {
        let started = Instant::now();
        let (field, at, report) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(8),
                "No fresh {signal} paint before {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                if let Some(hits) = s
                    .editor
                    .components
                    .field
                    .as_ref()
                    .and_then(|d| d.rotation_hits.as_ref())
                {
                    hits.set([None; 2]);
                }
                if let Some(hits) = s
                    .editor
                    .components
                    .field
                    .as_ref()
                    .and_then(|d| d.color_hits.as_ref())
                {
                    hits.set([None; 2]);
                }
                cx.notify();
            })?;
            wait(cx, 180).await;
            let ready=this.update(cx,|s,cx|->Result<Option<_>>{
                let e=&s.editor;
                let c=&e.components;
                ensure!(session(s,root,nonce) && marked(root,nonce,rotation) && e.state[flag]==true &&
                    e.windows.main==Some(window) && s.active_inspector_window(cx)==Some(window)
                    && channel.upgrade().is_some_and(|tx|e.link.as_ref().is_some_and(|l|tx.same_channel(&l.send)))
                    && clear_for_picker(s),"Wrong {signal} owner at {step}");
                if e.busy || c.pending || (i==8 && e.state["revision"]==1) {return Ok(None);}
                let revision=if i<8 {1} else if i==15 {3} else {2};
                let expanded=matches!(i,2..=7|11..=15);
                let drafting=matches!(i,3..=9|12..=14);
                let stale=matches!(i,8|9);
                ensure!(e.state["revision"]==revision && e.state["dirty"]==(i==15) && (i==0 || e.panel==Panel::Inspector)
                    && c.field.is_some()==drafting && c.field.as_ref().is_some_and(|d|!c.accepts(&d.ticket))==stale
                    && (c.notice=="Applied in Unity · Undo available")==(i==15),"Unexpected {signal} state at {step}");
                let paint = if rotation {
                    let Some(painted) = rotation_input::check(c,i,revision,expanded,cx)? else { return Ok(None) };
                    painted
                } else {
                    let before=json!([0.25,0.5,1,0.75]);
                    let fresh=json!([1.25,0.25,0,0.375]);
                    let detail=&c.data["detail"];
                    let rows=&detail["properties"];
                    if expanded {
                        let wanted=match revision {1=>before.clone(),2=>fresh.clone(),_=>json!([0.0,1.0,1.0,0.375])};
                        ensure!(detail["key"]==KEY && rows.as_array().is_some_and(|r|r.len()==2)
                            && rows[0]["kind"]=="vector4" && rows[0]["path"]=="bias" && rows[0]["value"]==before
                            && rows[1]["kind"]=="color" && rows[1]["path"]=="m_Color" && rows[1]["value"]==wanted
                            && rows[1]["editable"]==true,"Unexpected color or sibling at {step}");
                    } else {ensure!(detail.is_null(),"Stale color page at {step}");}
                    let mut paint=Value::Null;
                    if let Some(d)=&c.field {
                        let expected=match i {
                            3=>"0.25, 0.5, 1, 0.75",4|5=>"#AAA",6..=9=>"#FF804000",
                            12=>"1.25, 0.25, 0, 0.375",13|14=>"#00FFFF",_=>anyhow::bail!("Unexpected color input"),
                        };
                        let error=match i {
                            5=>Some("Use #RRGGBB or #RRGGBBAA."),
                            9=>Some("The selection changed. Cancel and reopen this field."),
                            _=>None,
                        };
                        ensure!(d.command["key"]==KEY && d.command["kind"]=="color" && d.command["path"]=="m_Color"
                            && d.command["value"]==(if i<12 {before}else{fresh})
                            && d.input.read(cx).text==expected && d.error.as_deref()==error,
                            "Unexpected draft, target or error at {step}");
                        let [original,next]=d.color_hits.as_ref().ok_or_else(||anyhow::anyhow!("Missing color probe"))?.get();
                        let Some((a,rgba,clipped))=original else{return Ok(None)};
                        ensure!((rgba,clipped)==(if i<12 {(0x4080ffbf,false)}else{(0xff400060,true)}),"Wrong original paint");
                        if !matches!(i,4|5) && next.is_none(){return Ok(None);}
                        if let Some((b,_,_))=next {
                            ensure!(a.center().x==b.center().x && a.center().y<b.center().y,"Overlapping swatches");
                        }
                        paint=json!({"original":format!("{rgba:08X}"),"clipped":clipped,
                            "draft":next.map(|(_,n,_)|format!("{n:08X}")),"draftClipped":next.map(|(_,_,hdr)|hdr)});
                    }
                    paint
                };
                let control=match i {1|10=>Some("component-read"),2|11=>Some(edit_tag),_=>None};
                let at=if let Some(tag)=control {
                    let Some(hit)=e.lab_targets.borrow().get(tag).copied() else {c.scroll.scroll_to_top_of_item(1);return Ok(None)};
                    let bounds=c.scroll.bounds();
                    if !bounds.contains(&hit.center()) {
                        let offset=c.scroll.offset();
                        c.scroll.set_offset(point(offset.x,offset.y+bounds.center().y-hit.center().y));
                        cx.notify();
                        return Ok(None);
                    }
                    Some(hit.center())
                } else {None};
                let draft=c.field.as_ref();
                let report=json!({"step":step,"revision":revision,"dirty":e.state["dirty"],"expanded":expanded,
                    "stale":stale,"click":at.is_some(),"text":draft.map(|d|d.input.read(cx).text.clone()),
                    "error":draft.and_then(|d|d.error.as_deref()),"paint":paint,"confirmed":i==15,
                    "focus":if drafting {"field"}else{"pane"}});
                Ok(Some((draft.map(|d|d.input.clone()),at,report)))
            })??;
            if let Some(ready) = ready {
                break ready;
            }
        };
        if matches!(i, 3 | 12) {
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
            println!("{signal} {report}");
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
            } else if matches!(i, 3 | 5 | 12) {
                let input = field
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Missing color field"))?;
                let text = match (rotation, i) {
                    (true, 3) => "1,0,0,1",
                    (true, 5) => "0.5,-0.5,0.5,0.5",
                    (true, _) => "Y 180",
                    (false, 3) => "#AAA",
                    (false, 5) => "#FF804000",
                    (false, _) => "#00FFFF",
                };
                input.update(cx, |f, cx| {
                    f.replace_text_in_range(Some(0..f.text.encode_utf16().count()), text, w, cx)
                });
            } else if !matches!(i, 6 | 7 | 13 | 15) {
                let key = match i {
                    0 => "ctrl-3",
                    4 | 8 | 14 => "enter",
                    9 => "escape",
                    _ => anyhow::bail!("Missing color action"),
                };
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
            Ok(())
        })??;
        if matches!(i, 6 | 13) {
            wait(cx, hold.max(550)).await;
        }
    }
    println!("{signal}_DONE");
    Ok(())
}
