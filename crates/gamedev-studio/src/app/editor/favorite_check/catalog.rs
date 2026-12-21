//! Exercise full palette routing, including collisions with non-tool actions.
//! Only a verified Locate command can receive Enter. Never submit a form.
use super::sound::{click, owns, start, wait};
use super::*;
use crate::app::nav;
use gpui::{AsyncApp, WeakEntity};

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("favorite-tools")
        && matches!(std::env::var("MAGS_PIN_PHASE").as_deref(), Ok("catalog" | "catalog-conditional"))
}

pub(in crate::app::editor) fn conditional() -> bool {
    enabled() && std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("catalog-conditional")
}

pub(super) async fn run(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let root = PathBuf::from(std::env::var("MAGS_EDITOR_LAB")?);
    let window = start(this, cx, &root).await?;
    wait(cx, 600).await;
    for &tab in nav::ALL {
        let route = routes::route(tab).ok_or_else(|| anyhow::anyhow!("missing page"))?;
        for name in route.tools.split_ascii_whitespace() {
            if conditional() && name != "ai_tree_check" {
                continue;
            }
            for step in ["open", "type", "enter", "inspect"] {
                wait(cx, 85).await;
                let input = this.update(cx, |s, cx| -> Result<_> {
                    let e = &s.editor;
                    ensure!(
                        owns(s, &root)
                            && e.windows.main == Some(window)
                            && e.cached.is_some()
                            && e.link.as_ref().is_some_and(|l| l.root == root)
                            && s.prompt.read(cx).text.is_empty(),
                        "lost lab before {step} {name}"
                    );
                    ensure!(
                        s.palette_open == matches!(step, "type" | "enter"),
                        "wrong palette state before {step} {name}"
                    );
                    match step {
                        "type" => ensure!(
                            s.palette_input.read(cx).text.is_empty(),
                            "previous query retained"
                        ),
                        "enter" => {
                            ensure!(
                                s.palette_input.read(cx).text == name
                                    && s.palette_sel == Some(0)
                                    && s.palette_matches(cx)
                                        .first()
                                        .is_some_and(|hit| hit.item.cmd
                                            == palette::Cmd::Editor(Command::Locate(tab, name))),
                                "unsafe first match for {name}"
                            );
                            e.lab_targets.borrow_mut().clear();
                        }
                        "inspect" => {
                            ensure!(
                                s.tab == tab && e.tool_detail == Some((tab, name)),
                                "wrong destination for {name}"
                            );
                            let painted = e.lab_targets.borrow().contains_key("pin");
                            println!(
                                "MAGS_CATALOG {}",
                                json!({"id":name,"page":nav::meta(s.tab).id,
                                "pinPainted":painted,"still":e.cached.is_some()})
                            );
                        }
                        _ => {}
                    }
                    Ok(s.palette_input.clone())
                })??;
                cx.update_window(window, |_, w, cx| -> Result<()> {
                    ensure!(
                        w.is_window_active() && cx.active_window() == Some(window),
                        "inactive catalog lab"
                    );
                    if matches!(step, "type" | "enter") {
                        ensure!(
                            input.read(cx).focus_handle().is_focused(w)
                                && !input.read(cx).composition_pending(),
                            "palette lost focus for {name}"
                        );
                    }
                    match step {
                        "open" | "enter" => {
                            w.dispatch_keystroke(
                                Keystroke::parse(if step == "open" { "ctrl-k" } else { "enter" })
                                    .unwrap(),
                                cx,
                            );
                        }
                        "type" => {
                            input.update(cx, |q, cx| q.replace_text_in_range(None, name, w, cx))
                        }
                        _ => {}
                    }
                    Ok(())
                })??;
            }
        }
    }
    if conditional() {
        for (mark, path, can_preview, shown) in [
            ("form-open", false, false, false),
            ("catalog-true", true, false, false),
            ("form-view", false, true, false),
            ("reconnect", false, false, true),
            ("form-view", false, true, false),
            ("catalog-false", false, false, true),
            ("", true, false, false),
        ] {
            wait(cx, 350).await;
            let target = this.update(cx, |s, cx| -> Result<_> {
                let e = &s.editor;
                let marks = e.lab_targets.borrow();
                ensure!(
                    owns(s, &root)
                        && e.windows.main == Some(window)
                        && e.cached.is_some()
                        && e.link.as_ref().is_some_and(|link| link.root == root)
                        && !s.palette_open
                        && s.prompt.read(cx).text.is_empty()
                        && e.tool_detail.is_some_and(|(_, tool)| tool == "ai_tree_check"),
                    "lost exact tool or saved Scene before {mark}"
                );
                let state = e.tool_form.as_ref().map(|form| form.catalog_preview(cx));
                if mark == "form-open" {
                    ensure!(state.is_none(), "unexpected previous draft");
                } else {
                    let expected = if path { Value::Null } else { json!(r#"{"catalog":true}"#) };
                    let state = state.ok_or_else(|| anyhow::anyhow!("input draft missing"))?;
                    ensure!(
                        state["payload"] == expected
                            && state["shown"] == if shown { expected } else { Value::Null }
                            && state["options"] == false,
                        "wrong conditional draft before {mark}: {state}"
                    );
                }
                ensure!(
                    marks.contains_key("catalog-path") == path
                        && marks.contains_key("form-view") == can_preview,
                    "wrong painted requirements before {mark}"
                );
                let target = if matches!(mark, "" | "reconnect") {
                    None
                } else {
                    Some(*marks.get(mark).ok_or_else(|| anyhow::anyhow!("missing {mark}"))?)
                };
                drop(marks);
                e.lab_targets.borrow_mut().clear();
                println!("MAGS_CATALOG_CONDITIONAL {}", json!({
                    "target": mark, "path": path, "canPreview":can_preview, "shown":shown, "still":true
                }));
                Ok(target)
            })??;
            if mark == "reconnect" {
                let keys = this.update(cx, |s, _| {
                    let e = &mut s.editor;
                    e.retry_at = Some(Instant::now());
                    Arc::downgrade(&e.keys)
                })?;
                let began = Instant::now();
                loop {
                    ensure!(began.elapsed() < Duration::from_secs(5), "offline reattach did not settle");
                    wait(cx, 145).await;
                    let ready = this.update(cx, |s, cx| -> Result<_> {
                        let e = &s.editor;
                        ensure!(
                            owns(s, &root) && e.windows.main == Some(window) && !s.palette_open,
                            "reattach left the offline lab"
                        );
                        if keys.ptr_eq(&Arc::downgrade(&e.keys))
                            || e.link.as_ref().is_none_or(|link| link.root != root)
                        {
                            return Ok(false);
                        }
                        if e.cached.is_none() && e.cache_request.is_none() {
                            s.editor_command(Command::Still, cx);
                            return Ok(false);
                        }
                        Ok(e.cached.is_some())
                    })??;
                    if ready {
                        break;
                    }
                }
            } else if let Some(bounds) = target {
                cx.update_window(window, |_, w, cx| -> Result<()> {
                    ensure!(w.is_window_active() && cx.active_window() == Some(window), "inactive conditional draft");
                    click(bounds, w, cx);
                    Ok(())
                })??;
            }
        }
    }
    println!("MAGS_CATALOG_DONE");
    Ok(())
}
