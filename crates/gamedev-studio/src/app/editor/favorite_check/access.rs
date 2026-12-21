//! Read-only exercise of role selection on the built-in ability example.
//! Pointer input is sent only to controls measured in this marked window.
use super::sound::{clean, click, owns, start, wait};
use super::*;
use gpui::{AsyncApp, Bounds, Div, Pixels, ScrollDelta, ScrollEvent, Stateful, WeakEntity};

pub(in crate::app::editor) fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("favorite-tools")
        && std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("access")
}

pub(in crate::app::editor) fn target(
    name: &'static str,
    control: Stateful<Div>,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    if !enabled() {
        return control;
    }
    let app = cx.weak_entity();
    control.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, w, cx| {
                let Some(app) = app.upgrade() else { return };
                let s = app.read(cx);
                let mask = w.content_mask().bounds;
                if s.backend.studio().is_some()
                    || s.editor.windows.main != Some(w.window_handle())
                    || s.editor.connected
                    || s.editor.lab.is_none()
                    || if name == "access-back" {
                        s.tab != Tab::Toolchain || s.editor.tool_detail.is_some()
                    } else {
                        s.editor.tool_detail != Some((Tab::Abilities, TOOL))
                    }
                    || mask.size.height < px(40.)
                    || bounds.size.height < px(6.)
                    || bounds.size.width < px(8.)
                {
                    return;
                }
                let mut marks = s.editor.lab_targets.borrow_mut();
                // Each nested column can have its own clipping mask. Never
                // validate one control against the mask of another.
                if marks
                    .get("access-viewport")
                    .is_none_or(|b| b.size.height < mask.size.height)
                {
                    marks.insert("access-viewport", mask);
                }
                if inside(bounds, mask) {
                    marks.insert(name, bounds);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

const TOOL: &str = "ability_design";
const REQUEST: &str = "Keep the combat request.";
const STEPS: &[(&str, &str)] = &[
    ("palette", ""),
    ("query", ""),
    ("locate", ""),
    ("example", "combat-example"),
    ("level", "combat-level"),
    ("inspect", "access-toggle"),
    ("deny", "audio-sound"),
    ("allow", "unity-systems"),
    ("idea", "ideation-generalist"),
    ("choose-save", "access-save"),
    ("blocked", "Restricted"),
    ("switch", "unity-systems"),
    ("switch-back", "ideation-generalist"),
    ("restore", "access-template"),
    ("refresh", "form-view"),
    ("fold", "access-toggle"),
    ("finish", ""),
];

fn inside(hit: Bounds<Pixels>, mask: Bounds<Pixels>) -> bool {
    mask.contains(&hit.center())
        && hit.top() >= mask.top()
        && hit.bottom() <= mask.bottom()
        && hit.left() >= mask.left()
        && hit.right() <= mask.right()
}

pub(super) async fn run(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let root = PathBuf::from(
        std::env::var_os("MAGS_EDITOR_LAB").ok_or_else(|| anyhow::anyhow!("missing lab"))?,
    );
    let hold = std::env::var("MAGS_ACCESS_HOLD_MS")?.parse::<u64>()?;
    ensure!(
        enabled() && (500..=10000).contains(&hold) && clean(&root),
        "invalid access lab or hold"
    );
    let window = start(this, cx, &root).await?;
    this.update(cx, |s, cx| -> Result<()> {
        ensure!(
            owns(s, &root)
                && s.prompt.read(cx).text.is_empty()
                && !s.prompt.read(cx).composition_pending(),
            "existing request"
        );
        s.prompt.update(cx, |draft, cx| {
            draft.text = REQUEST.into();
            cx.notify();
        });
        Ok(())
    })??;
    let mut owner = None;
    let mut viewport = None;
    let mut steps = STEPS.to_vec();
    if std::env::var("MAGS_ACCESS_SETTINGS").as_deref() == Ok("1") {
        steps.splice(
            6..6,
            [("settings", "access-settings"), ("return", "access-back")],
        );
    }
    for (i, &(step, id)) in steps.iter().enumerate() {
        let began = Instant::now();
        let mut tries = 0;
        loop {
            ensure!(
                began.elapsed() < Duration::from_secs(7),
                "no measured control before {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, if tries == 0 { 360 } else { 140 }).await;
            tries += 1;
            let (input, row, hit) = this.update(cx, |s, cx| -> Result<_> {
                let e = &s.editor;
                ensure!(
                    enabled()
                        && owns(s, &root)
                        && e.windows.main == Some(window)
                        && e.cached.is_some()
                        && e.link.as_ref().is_some_and(|l| l.root == root)
                        && s.prompt.read(cx).text == REQUEST
                        && !s.prompt.read(cx).composition_pending(),
                    "owner, Scene or prior request changed before {step}"
                );
                let palette = matches!(step, "query" | "locate");
                ensure!(
                    s.palette_open == palette && (palette || s.editor_unobstructed()),
                    "unexpected overlay before {step}"
                );
                ensure!(
                    if i < 3 {
                        s.tab == Tab::Lighting && e.tool_detail.is_none()
                    } else if step == "return" {
                        s.tab == Tab::Toolchain
                            && e.tool_detail.is_none()
                            && s.nav.page_key.as_deref() == Some("content-toolchain-")
                            && s.nav.sections.anchor("Installed tools").is_some()
                    } else {
                        s.tab == Tab::Abilities && e.tool_detail == Some((Tab::Abilities, TOOL))
                    },
                    "wrong destination before {step}"
                );
                if step == "locate" {
                    ensure!(
                        s.palette_matches(cx)
                            .first()
                            .is_some_and(|r| r.item.label == TOOL),
                        "unverified palette result"
                    );
                }
                let form = if i >= 4 {
                    e.tool_form
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("missing form"))?
                        .access_receipt(&mut owner, s, step == "return", cx)?
                } else {
                    ensure!(e.tool_form.is_none(), "unexpected form");
                    Value::Null
                };
                let marks = e.lab_targets.borrow();
                if let Some(mask) = marks.get("access-viewport") {
                    viewport = Some(*mask);
                }
                let hit = marks.get(id).copied();
                let row = json!({"step":step, "tab":format!("{:?}",s.tab),"palette":palette,
                    "detail":e.tool_detail.map(|p|p.1),"still":e.cached.is_some(),
                    "draftIntact":s.prompt.read(cx).text==REQUEST,"control":id,"form":form,
                    "hit":hit.map(|b| [f32::from(b.center().x), f32::from(b.center().y)]),
                    "click":!id.is_empty() && step!="blocked"});
                Ok((s.palette_input.clone(), row, hit))
            })??;
            let done = cx.update_window(window, |_, w, cx| -> Result<bool> {
                if step == "palette"
                    && (!w.is_window_active() || cx.active_window() != Some(window))
                {
                    return Ok(false);
                }
                ensure!(
                    w.is_window_active()
                        && cx.active_window() == Some(window)
                        && !w.modifiers().modified()
                        && w.pending_input().is_none(),
                    "window lost focus or has input before {step}"
                );
                let size = w.viewport_size();
                if !id.is_empty() && hit.is_none() {
                    if let Some(mask) = viewport.filter(|_| tries >= 2 && tries <= 28) {
                        ensure!(step != "return", "missing settings return control");
                        let position = mask.center();
                        ensure!(
                            position.x > px(0.)
                                && position.x < size.width
                                && position.y > px(0.)
                                && position.y < size.height,
                            "clipped inspector"
                        );
                        let prefer_down = matches!(
                            step,
                            "example"
                                | "inspect"
                                | "settings"
                                | "deny"
                                | "choose-save"
                                | "restore"
                                | "refresh"
                                | "fold"
                        );
                        let down = prefer_down == (tries < 13);
                        w.dispatch_event(
                            PlatformInput::Scroll(ScrollEvent {
                                position,
                                delta: ScrollDelta::Pixels(gpui::point(
                                    px(0.),
                                    px(if down { -82. } else { 82. }),
                                )),
                                ..Default::default()
                            }),
                            cx,
                        );
                    }
                    w.refresh();
                    return Ok(false);
                }
                if let Some(b) = hit {
                    ensure!(
                        b.top() >= px(0.)
                            && b.left() >= px(0.)
                            && b.bottom() <= size.height
                            && b.right() <= size.width,
                        "clipped control before {step}"
                    );
                }
                if matches!(step, "query" | "locate") {
                    ensure!(
                        input.read(cx).focus_handle().is_focused(w)
                            && !input.read(cx).composition_pending(),
                        "palette lost text focus"
                    );
                }
                println!("MAGS_ACCESS {row}");
                match step {
                    "palette" | "locate" => {
                        w.dispatch_keystroke(
                            Keystroke::parse(if step == "palette" { "ctrl-k" } else { "enter" })
                                .unwrap(),
                            cx,
                        );
                    }
                    "query" => input.update(cx, |q, cx| q.replace_text_in_range(None, TOOL, w, cx)),
                    "blocked" | "finish" => {}
                    _ => click(hit.ok_or_else(|| anyhow::anyhow!("missing hit"))?, w, cx),
                }
                Ok(true)
            })??;
            if done {
                break;
            }
        }
        if step == "blocked" {
            println!("MAGS_ACCESS_VISIBLE");
            wait(cx, hold).await;
        }
    }
    println!("MAGS_ACCESS_DONE");
    Ok(())
}
