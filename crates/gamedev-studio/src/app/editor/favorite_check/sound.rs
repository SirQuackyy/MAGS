//! Disconnected, device-free sound-effect form replay. All input is confined
//! to the marked main window. No tool dispatch or clipboard path is used.
use super::*;
use gpui::{
    AnyWindowHandle, AsyncApp, Bounds, Div, Pixels, ScrollDelta, ScrollEvent, Stateful, WeakEntity,
};
use std::path::Path;

pub(in crate::app::editor) fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("favorite-tools")
        && std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("sound")
}

pub(in crate::app::editor) fn target(
    name: &'static str,
    control: Stateful<Div>,
    cx: &mut Context<StudioApp>,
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
                    || mask.size.height < px(36.)
                {
                    return;
                }
                let mut marks = s.editor.lab_targets.borrow_mut();
                marks.insert("fx-viewport", mask);
                if mask.contains(&bounds.center())
                    && bounds.size.width > px(5.)
                    && bounds.size.height > px(5.)
                {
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

const TOOL: &str = "sfx_generate";
const STEPS: &[(&str, &str)] = &[
    ("palette", ""),
    ("query", ""),
    ("locate", ""),
    ("prepare", "form-open"),
    ("coin", "fx-coin"),
    ("render", "form-view"),
    ("next", "fx-next"),
    ("pin", "fx-pin"),
    ("wave", ""),
    ("prev", "fx-prev"),
    ("again", "fx-next"),
    ("edit", "fx-laser"),
    ("invalidated", ""),
    ("rebuild", "form-view"),
    ("finish", ""),
    ("compare", "fx-master"),
    ("review", ""),
    ("source", "fx-raw"),
    ("restored", ""),
];

pub(super) fn clean(root: &Path) -> bool {
    let marker = if enabled() {
        ".mags-sound-lab"
    } else if super::access::enabled() {
        ".mags-access-lab"
    } else if super::catalog::enabled() {
        ".mags-catalog-lab"
    } else {
        return false;
    };
    std::env::var_os("HOME").is_some_and(|home| PathBuf::from(home).join("Project") == root)
        && root.canonicalize().is_ok_and(|p| p == root)
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
        && [
            "ProjectSettings",
            ".git",
            "Library/AgentBridge/heartbeat.json",
            "Library/AgentBridge/inbox",
        ]
        .iter()
        .all(|p| {
            root.join(p)
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
        && [".mags-disposable", marker].iter().all(|m| {
            root.join(m)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        })
        && root
            .join("Assets")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
        && root
            .join("Assets")
            .read_dir()
            .is_ok_and(|mut it| it.next().is_none())
}

pub(super) fn owns(app: &StudioApp, root: &Path) -> bool {
    let e = &app.editor;
    clean(root)
        && app.backend.studio().is_none()
        && app.editor_visible()
        && e.lab.as_deref() == Some(root)
        && !e.connected
        && !e.busy
        && !e.capture
        && e.peer.is_none()
        && e.picture.is_none()
        && e.game.is_none()
        && !e.dock.scene_focus
        && !e.maximized
        && !e.detached(Group::Inspector)
}

pub(super) async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

pub(super) async fn start(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
) -> Result<AnyWindowHandle> {
    let start = Instant::now();
    let mut requested = false;
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "offline Scene unavailable"
        );
        wait(cx, 120).await;
        let window = this.update(cx, |s, cx| -> Result<_> {
            ensure!(
                owns(s, root) && !s.palette_open && s.tab == Tab::Lighting,
                "unsafe initial owner"
            );
            if s.editor.link.as_ref().is_none_or(|l| l.root != root) {
                return Ok(None);
            }
            if !requested && s.editor.cached.is_none() && s.editor.cache_request.is_none() {
                requested = true;
                s.editor_command(Command::Still, cx);
            }
            Ok(s.editor.windows.main.filter(|_| s.editor.cached.is_some()))
        })??;
        if let Some(window) = window {
            cx.update_window(window, |_, w, cx| {
                cx.activate(true);
                w.activate_window();
            })?;
            return Ok(window);
        }
    }
}

pub(super) fn click(b: Bounds<Pixels>, w: &mut gpui::Window, cx: &mut gpui::App) {
    let position = b.center();
    let button = MouseButton::Left;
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
            button,
            click_count: 1,
            first_mouse: false,
            modifiers: Default::default(),
        }),
        cx,
    );
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position,
            button,
            click_count: 1,
            modifiers: Default::default(),
        }),
        cx,
    );
}

pub(super) async fn run(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let root = PathBuf::from(
        std::env::var_os("MAGS_EDITOR_LAB").ok_or_else(|| anyhow::anyhow!("missing lab"))?,
    );
    let hold = std::env::var("MAGS_SOUND_HOLD_MS")?.parse::<u64>()?;
    ensure!(
        (500..=10000).contains(&hold) && clean(&root),
        "invalid lab or hold"
    );
    let window = start(this, cx, &root).await?;
    let mut viewport = None;
    for (i, &(step, id)) in STEPS.iter().enumerate() {
        let began = Instant::now();
        this.update(cx, |s, cx| {
            s.editor.lab_targets.borrow_mut().clear();
            cx.notify();
        })?;
        let mut tries = 0;
        loop {
            ensure!(
                began.elapsed() < Duration::from_secs(5),
                "no fresh control or waveform before {step}"
            );
            wait(cx, if tries == 0 { 360 } else { 130 }).await;
            tries += 1;
            let snapshot=this.update(cx,|s,cx|->Result<_>{
                let e=&s.editor;
                ensure!(owns(s,&root) && e.windows.main==Some(window) && e.cached.is_some()
                    && e.link.as_ref().is_some_and(|l|l.root==root)
                    && s.prompt.read(cx).text.is_empty() && !s.prompt.read(cx).composition_pending(),
                    "owner, Scene or request changed before {step}");
                let palette=matches!(step,"query"|"locate");
                ensure!(s.palette_open==palette && (palette||s.editor_unobstructed()),
                    "unexpected overlay before {step}");
                ensure!(if i<3 { s.tab==Tab::Lighting } else {
                    s.tab==Tab::SurfaceAudio && e.tool_detail==Some((Tab::SurfaceAudio, TOOL))
                }, "wrong destination before {step}");
                if step=="locate" {
                    ensure!(s.palette_matches(cx).first().is_some_and(|r|r.item.label==TOOL),
                        "unverified palette result");
                }
                cx.notify();
                let form=if i>=4 {
                    let f=e.tool_form.as_ref().ok_or_else(||anyhow::anyhow!("missing form"))?;
                    let require_wave=matches!(step,"next"|"pin"|"wave"|"prev"|"again"|"finish"|"compare"|"review"|"source"|"restored");
                    let Some(v)=f.sound_receipt(s,cx,require_wave)? else { return Ok(None) };
                    v
                } else {
                    ensure!(e.tool_form.is_none(),"stale form");
                    Value::Null
                };
                let mut marks=e.lab_targets.borrow_mut();
                if let Some(b)=marks.get("fx-viewport") {viewport=Some(*b);}
                let hit=marks.get(id).copied();
                let row=json!({"step":step, "tab":format!("{:?}",s.tab),"palette":palette,
                    "detail":e.tool_detail.map(|p|p.1),"still":e.cached.is_some(),
                    "requestEmpty":s.prompt.read(cx).text.is_empty(),"active":true,
                    "control":id,"form":form,"hit":hit.map(|b|[f32::from(b.center().x),f32::from(b.center().y)])});
                marks.clear();
                Ok(Some((s.palette_input.clone(),hit,row)))
            })??;
            let Some((input, hit, row)) = snapshot else {
                continue;
            };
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
                    // Only scroll the previously measured inspector surface.
                    if let Some(mask) = viewport.filter(|_| tries >= 3 && tries <= 10) {
                        let position = mask.center();
                        let delta = if matches!(step, "render" | "edit" | "rebuild") {
                            -100.
                        } else {
                            100.
                        };
                        w.dispatch_event(
                            PlatformInput::Scroll(ScrollEvent {
                                position,
                                delta: ScrollDelta::Pixels(gpui::point(px(0.), px(delta))),
                                ..Default::default()
                            }),
                            cx,
                        );
                    }
                    w.refresh();
                    return Ok(false);
                }
                if let Some(b) = hit {
                    let p = b.center();
                    ensure!(
                        !id.is_empty()
                            && p.x > px(0.)
                            && p.x < size.width
                            && p.y > px(0.)
                            && p.y < size.height,
                        "clipped control"
                    );
                }
                if matches!(step, "query" | "locate") {
                    ensure!(
                        input.read(cx).focus_handle().is_focused(w)
                            && !input.read(cx).composition_pending(),
                        "palette lost text focus"
                    );
                }
                println!("MAGS_SOUND {row}");
                match step {
                    "palette" | "locate" => {
                        w.dispatch_keystroke(
                            Keystroke::parse(if step == "palette" { "ctrl-k" } else { "enter" })
                                .unwrap(),
                            cx,
                        );
                    }
                    "query" => input.update(cx, |q, cx| q.replace_text_in_range(None, TOOL, w, cx)),
                    "wave" | "invalidated" | "finish" | "review" | "restored" => {}
                    _ => click(hit.unwrap(), w, cx),
                }
                Ok(true)
            })??;
            if done {
                break;
            }
        }
        if step == "review" {
            wait(cx, hold).await;
        }
        if step == "wave" {
            println!("MAGS_SOUND_WAVE");
            wait(cx, hold).await;
        }
    }
    println!("MAGS_SOUND_DONE");
    Ok(())
}
