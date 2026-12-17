use super::*;
use anyhow::{Result, ensure};
use gpui::{AppContext, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

const ASSET: &str = "Assets/Amber.mat";

fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("shader-status")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
}

pub(super) fn measured<E: gpui::IntoElement>(
    id: &'static str,
    element: E,
    cx: &mut Context<StudioApp>,
) -> Div {
    let mut d = div().child(element);
    if enabled() {
        let view = cx.entity();
        d = d.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, app| {
                    if fixture(view.read(app)) {
                        view.read(app)
                            .editor
                            .lab_targets
                            .borrow_mut()
                            .insert(id, bounds);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    d
}

fn marked(app: &StudioApp) -> Option<&PathBuf> {
    app.editor.lab.as_ref().filter(|p| {
        app.backend.studio().is_none()
            && p.join(".mags-disposable").is_file()
            && p.join(".mags-local-material-status").is_file()
            && p.join(ASSET).is_file()
            && !p.join(".git").exists()
    })
}

fn fixture(app: &StudioApp) -> bool {
    marked(app).is_some_and(|p| app.editor.link.as_ref().is_some_and(|link| link.root == *p))
}

impl StudioApp {
    pub(in crate::app::editor) fn check_shader_status(&mut self, cx: &mut Context<Self>) {
        if !enabled() || marked(self).is_none() {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            match exercise(&this, cx).await {
                Ok(()) => println!("MAGS_SHADER_STATUS_PASS"),
                Err(error) => eprintln!("MAGS_SHADER_STATUS_FAILED {error:#}"),
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

async fn exercise(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let start = Instant::now();
    let window = loop {
        cx.background_executor()
            .timer(Duration::from_millis(120))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(14),
            "no fixture preview"
        );
        if let Some(window) = this.update(cx, |s, cx| {
            if !fixture(s) {
                return None;
            }
            let e = &mut s.editor;
            if !e.connected
                || e.state["playing"] != false
                || e.state["dirty"] != false
                || !e.files.iter().any(|p| p == Path::new(ASSET))
            {
                return None;
            }
            s.tab = Tab::Home;
            e.lower = Panel::Project;
            e.inspect_asset(PathBuf::from(ASSET), cx);
            e.windows.main
        })? {
            break window;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
    })?;
    let ready = Instant::now();
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(120))
            .await;
        ensure!(
            ready.elapsed() < Duration::from_secs(12),
            "shader status did not paint"
        );
        let point = this.update(cx, |s, _| {
            let e = &s.editor;
            if !fixture(s)
                || e.state["dirty"] != false
                || e.project.selected() != Some(Path::new(ASSET))
            {
                return None;
            }
            let p = e.project.peek.as_ref()?;
            if !p.shader.as_ref()?.current(e.connected, &e.state) {
                return None;
            }
            Some(
                e.lab_targets
                    .borrow()
                    .get("project-shader-status")?
                    .center(),
            )
        })?;
        let Some(point) = point else {
            continue;
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active());
            let mods = Default::default();
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point,
                    pressed_button: None,
                    modifiers: mods,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: point,
                    click_count: 1,
                    button: MouseButton::Left,
                    modifiers: mods,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: point,
                    click_count: 1,
                    button: MouseButton::Left,
                    modifiers: mods,
                }),
                cx,
            );
            Ok(())
        })??;
        break;
    }
    cx.background_executor()
        .timer(Duration::from_millis(350))
        .await;
    ensure!(
        this.update(cx, |s, _| {
            let e = &s.editor;
            fixture(s)
                && e.state["dirty"] == false
                && e.project.peek.as_ref().is_some_and(|p| {
                    p.show_shader
                        && p.shader
                            .as_ref()
                            .is_some_and(|r| r.current(e.connected, &e.state))
                        && e.lab_targets
                            .borrow()
                            .contains_key("project-shader-messages")
                })
        })?,
        "compiler details did not open in Project"
    );
    println!("MAGS_SHADER_STATUS_PREVIEW");
    cx.background_executor().timer(Duration::from_secs(3)).await;
    Ok(())
}
