//! Exercise full palette routing, including collisions with non-tool actions.
//! Only a verified Locate command can receive Enter. Never submit a form.
use super::sound::{owns, start, wait};
use super::*;
use crate::app::nav;
use gpui::{AsyncApp, WeakEntity};

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("favorite-tools")
        && std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("catalog")
}

pub(super) async fn run(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let root = PathBuf::from(std::env::var("MAGS_EDITOR_LAB")?);
    let window = start(this, cx, &root).await?;
    wait(cx, 600).await;
    for &tab in nav::ALL {
        let route = routes::route(tab).ok_or_else(|| anyhow::anyhow!("missing page"))?;
        for name in route.tools.split_ascii_whitespace() {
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
                                    && s.palette_sel == 0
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
    println!("MAGS_CATALOG_DONE");
    Ok(())
}
