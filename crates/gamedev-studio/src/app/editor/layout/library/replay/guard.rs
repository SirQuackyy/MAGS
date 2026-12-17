//! Only the initial window may settle. Once a step has been sent, even a
//! transient blur invalidates the remaining sequence, including pointer clicks.
use super::*;
use moves::Move;
use std::{cell::Cell, path::PathBuf, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    Main,
    Rail,
    Filter,
    Palette,
    Name,
    Remove(usize),
    Menu(Move),
}

impl Target {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Rail => "rail",
            Self::Filter => "filter",
            Self::Palette => "palette",
            Self::Name => "name",
            Self::Remove(_) => "remove",
            Self::Menu(_) => "menu",
        }
    }
}

// Derive the intended target from the script, never from whichever control
// happens to be focused. A missed Tab must abort before the first Down/Enter.
pub(super) fn expected(phase: &str, steps: &[&str], i: usize) -> Target {
    use Group::{Assets, Hierarchy, Inspector};
    use Target::*;
    match (phase, i) {
        ("rail", 2..=12 | 14) => Rail,
        ("move", 5 | 10 | 20 | 26) | ("rail", 25) | ("float", 4) => {
            Menu(Move::Window(Hierarchy, true))
        }
        ("move", 6 | 11 | 27) | ("rail", 26) => Menu(Move::Window(Inspector, true)),
        ("move", 7 | 12 | 28) | ("rail", 27) => Menu(Move::Window(Assets, true)),
        ("move", 8 | 13) => Menu(Move::Rails(true)),
        ("move", 21) => Menu(Move::Undo),
        ("move", 29) => Menu(Move::Rails(false)),
        ("move", 30) | ("rail", 28) => Menu(Move::Tool(true)),
        ("rail", 29) => Menu(Move::Stack(true)),
        ("dock", 5) => Menu(Move::Window(Hierarchy, false)),
        ("remove", 4 | 5) => Remove(0),
        ("remove", 11) => Remove(1),
        _ if i > 0 && matches!(steps[i - 1], "ctrl-k" | "layouts") => Palette,
        _ if matches!(
            steps[i],
            "observe-main"
                | "ctrl-1"
                | "ctrl-k"
                | "rail-toggle"
                | "rail-browse"
                | "resize-rail"
                | "finish"
        ) =>
        {
            Main
        }
        _ => Name,
    }
}

pub(super) fn report(phase: &str, i: usize, step: &str, reason: &str, target: Target) {
    let detail = json!({"phase":phase,"index":i,"step":step,"reason":reason,
        "expected":format!("{target:?}")});
    eprintln!("MAGS_LAYOUT_GUARD {detail}");
}

pub(super) struct Owner {
    pub(super) window: gpui::AnyWindowHandle,
    keys: Arc<AtomicU8>,
    lab: PathBuf,
    blurred: Rc<Cell<bool>>,
    _watch: gpui::Subscription,
}

impl Owner {
    pub(super) async fn observe(
        app: &gpui::WeakEntity<StudioApp>,
        cx: &mut gpui::AsyncApp,
        phase: &str,
    ) -> Option<Self> {
        let fail = |reason| report(phase, 0, "startup", reason, Target::Main);
        let Ok(Some((window, keys, lab))) = app.update(cx, |s, _| {
            let e = &s.editor;
            Some((e.windows.main?, e.keys.clone(), e.lab.clone()?))
        }) else {
            fail("missing-owner");
            return None;
        };
        let start = Instant::now();
        let blurred = Rc::new(Cell::new(false));
        loop {
            let watch = blurred.clone();
            let observed = cx.update_window(window, |_, w, cx| {
                if !w.is_window_active() || cx.active_window() != Some(window) {
                    return None;
                }
                app.update(cx, |_, cx| {
                    cx.observe_window_activation(w, move |_, w, cx| {
                        if !w.is_window_active() || cx.active_window() != Some(window) {
                            watch.set(true);
                        }
                    })
                })
                .ok()
            });
            match observed {
                Ok(Some(_watch)) => {
                    return Some(Self {
                        window,
                        keys,
                        lab,
                        blurred,
                        _watch,
                    })
                }
                Ok(None) if start.elapsed() < Duration::from_secs(4) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                }
                other => {
                    fail(if other.is_err() {
                        "lost-window"
                    } else {
                        "inactive-display"
                    });
                    return None;
                }
            }
        }
    }

    pub(super) fn current(&self, app: &StudioApp) -> Check<()> {
        let e = &app.editor;
        if !app.editor_visible() {
            return Err("editor-hidden");
        }
        if app.backend.studio().is_some() || e.connected {
            return Err("unexpected-session");
        }
        if e.windows.main != Some(self.window) {
            return Err("main-window-replaced");
        }
        if !Arc::ptr_eq(&e.keys, &self.keys) {
            return Err("editor-session-replaced");
        }
        if e.lab.as_ref() != Some(&self.lab)
            || !self.lab.join(".mags-disposable").is_file()
            || self.lab.join("ProjectSettings").exists()
        {
            return Err("fixture-owner-changed");
        }
        Ok(())
    }

    pub(super) fn ready(
        &self,
        app: &StudioApp,
        w: &Window,
        cx: &Context<StudioApp>,
        target: Target,
        phase: &str,
        i: usize,
    ) -> std::result::Result<(), &'static str> {
        self.current(app)?;
        if w.window_handle() != self.window {
            return Err("secondary-window");
        }
        if !w.is_window_active() || cx.active_window() != Some(self.window) {
            return Err("inactive-window");
        }
        if self.blurred.get() {
            return Err("interrupted");
        }
        let e = &app.editor;
        if w.pending_input().is_some()
            || w.modifiers().modified()
            || e.capture
            || e.drag.is_some()
            || e.camera_drag.is_some()
            || e.resizing.is_some()
            || e.components.field_open()
            || e.keyboard.is_some()
            || e.rename.is_some()
            || e.delete_review.is_some()
        {
            return Err("pending-input");
        }
        if phase == "rail" && app.tab != if i >= 13 { Tab::Lighting } else { Tab::Home } {
            return Err("wrong-page");
        }
        let form = e.library.form.as_ref();
        let field = form
            .map(|f| &f.input)
            .unwrap_or(&app.palette_input)
            .read(cx);
        if field.composition_pending() {
            return Err("composition");
        }
        let focused = match target {
            Target::Main => app.editor_unobstructed() && app.focus.is_focused(w),
            Target::Rail => app.editor_unobstructed() && e.rail_has_focus(w),
            Target::Filter => {
                app.editor_unobstructed()
                    && e.tool_row_focused(app.tab)
                    && e.search.field.as_ref().is_some_and(|input| {
                        let filter = input.read(cx);
                        !filter.composition_pending() && filter.focus_handle().is_focused(w)
                    })
            }
            Target::Palette => {
                app.palette_open && form.is_none() && field.focus_handle().is_focused(w)
            }
            Target::Name | Target::Remove(_) => {
                let removal = match target {
                    Target::Remove(index) => Some(index),
                    _ => None,
                };
                !app.palette_open
                    && form.is_some_and(|f| f.moves.is_none() && f.remove == removal)
                    && field.focus_handle().is_focused(w)
            }
            Target::Menu(choice) => {
                let Some(menu) = form.and_then(|f| f.moves.as_ref()) else {
                    return Err("menu-did-not-open");
                };
                if menu.entries.get(menu.selected) != Some(&choice) {
                    return Err("wrong-menu-choice");
                }
                !app.palette_open && menu.replay_focused(e, app.tab, w)
            }
        };
        if !focused {
            return Err("wrong-focus");
        }
        Ok(())
    }
}
