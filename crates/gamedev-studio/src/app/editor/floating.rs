//! Window-local focus and screen coordinates. The views borrow one StudioApp
//! and never construct a second backend, session or image stream.
use super::*;
use gpui::{
    AnyWindowHandle, AppContext, FocusHandle, Subscription, TitlebarOptions, WeakEntity,
    WindowBounds, WindowOptions,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Group {
    Hierarchy,
    Inspector,
    Assets,
}
use Group::*;
impl Group {
    pub(super) fn of(panel: Panel) -> Option<Self> {
        match panel {
            Panel::Hierarchy => Some(Hierarchy),
            Panel::Inspector => Some(Inspector),
            Panel::Project | Panel::Console => Some(Assets),
            _ => None,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Hierarchy => "MAGS · Hierarchy",
            Inspector => "MAGS · Inspector",
            Assets => "MAGS · Project and Console",
        }
    }
    fn size(self) -> (f32, f32) {
        match self {
            Hierarchy => (330., 570.),
            Inspector => (390., 660.),
            Assets => (660., 330.),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Placement([f32; 4]);
impl Placement {
    pub(super) fn centered() -> Self {
        Self([0.; 4])
    }
    fn from_bounds(b: Bounds<Pixels>) -> Self {
        Self([
            b.origin.x.into(),
            b.origin.y.into(),
            b.size.width.into(),
            b.size.height.into(),
        ])
    }
    fn recover(self, screens: &[Bounds<Pixels>], fallback: Bounds<Pixels>) -> Bounds<Pixels> {
        let [x, y, w, h] = self.0;
        if !self.0.into_iter().all(f32::is_finite) || w < 260. || h < 180. {
            return fallback;
        }
        // Require the title bar to be reachable. Negative origins on secondary
        // displays are valid. Clamp the entire window in logical pixels.
        for b in screens {
            let left = f32::from(b.origin.x);
            let top = f32::from(b.origin.y);
            let right = left + f32::from(b.size.width);
            let bottom = top + f32::from(b.size.height);
            if y >= top - 1. && y + 32. <= bottom && x + w >= left + 100. && x <= right - 100. {
                let w = w.min(right - left);
                let h = h.min(bottom - top);
                return Bounds::new(
                    point(
                        px(x.max(left).min(right - w)),
                        px(y.max(top).min(bottom - h)),
                    ),
                    gpui::size(px(w), px(h)),
                );
            }
        }
        fallback
    }
}

#[derive(Default)]
pub(super) struct Windows {
    pub main: Option<AnyWindowHandle>,
    pub panes: [Option<Pane>; 3],
    opening: [bool; 3],
    changed: Option<Instant>,
}
impl Windows {
    pub(super) fn retire_pending_bounds(&mut self) {
        self.changed = None;
    }
}
pub(super) struct Pane {
    pub handle: AnyWindowHandle,
    pub focus: FocusHandle,
    pub mode: Mode,
}

struct Floating {
    owner: WeakEntity<StudioApp>,
    group: Group,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}
impl Render for Floating {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let group = self.group;
        let focus = self.focus.clone();
        self.owner
            .update(cx, |s, cx| {
                if !s.editor_visible() {
                    return div();
                }
                div().size_full().child(
                    div()
                        .id("detached-root")
                        .size_full()
                        .flex()
                        .flex_col()
                        .bg(rgb(0x202329))
                        .text_color(rgb(0xe1e5ed))
                        .text_xs()
                        .track_focus(&focus)
                        .on_action(cx.listener(StudioApp::editor_action))
                        .on_key_down(cx.listener(StudioApp::editor_key))
                        .relative()
                        .child(s.editor_content(w, cx, Some(group)))
                        .when_some(s.component_overlay(w, cx), |d, overlay| d.child(overlay))
                        .into_any_element(),
                )
            })
            .unwrap_or_else(|_| div())
    }
}

impl Editor {
    pub(super) fn detached(&self, g: Group) -> bool {
        self.windows.panes[g as usize]
            .as_ref()
            .is_some_and(|p| p.mode == self.mode)
    }
    pub(super) fn toggle_window(&mut self, g: Group) {
        let slot = &mut self.layouts.windows[self.mode as usize][g as usize];
        *slot = slot.is_none().then(Placement::centered);
        self.maximized = false;
        self.save_layout();
    }
    pub(super) fn reconcile(&mut self, visible: bool, cx: &mut Context<StudioApp>) {
        if self
            .windows
            .changed
            .is_some_and(|t| t.elapsed() > Duration::from_millis(350))
        {
            self.windows.changed = None;
            // Automatic clamping (or an initial OS-reported size) must not
            // replace the one-step undo for the action that opened the window.
            self.persist_layout(false);
        }
        for group in [Hierarchy, Inspector, Assets] {
            let i = group as usize;
            let mode = self.mode;
            let placement = self.layouts.windows[mode as usize][i].filter(|_| visible);
            if let Some(p) = &self.windows.panes[i] {
                if p.mode == mode && placement.is_some() {
                    continue;
                }
                let handle = p.handle;
                self.components.retire_window(handle);
                self.windows.panes[i] = None;
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, w, _| w.remove_window());
                });
                cx.notify();
            }
            let Some(placement) = placement else { continue };
            if self.windows.opening[i] {
                continue;
            }
            self.windows.opening[i] = true;
            let (width, height) = group.size();
            let fallback = Bounds::centered(None, gpui::size(px(width), px(height)), cx);
            let displays = cx
                .displays()
                .iter()
                .map(|d| d.visible_bounds())
                .collect::<Vec<_>>();
            let bounds = placement.recover(&displays, fallback);
            let owner = cx.weak_entity();
            let task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(group.title().into()),
                        ..Default::default()
                    }),
                    window_min_size: Some(gpui::size(px(260.), px(180.))),
                    ..Default::default()
                },
                move |w, cx| {
                    let focus = cx.focus_handle().tab_stop(true);
                    let handle = w.window_handle();
                    w.focus(&focus, cx);
                    let _ = owner.update(cx, |s, cx| {
                        // A late window-open callback can race an edit that began
                        // in the dock while the new Inspector was being created.
                        if group == Inspector {
                            if let Some(main) = s.editor.windows.main {
                                s.editor.components.retire_window(main);
                            }
                        }
                        s.editor.windows.panes[i] = Some(Pane {
                            handle,
                            focus: focus.clone(),
                            mode,
                        });
                        s.editor.release();
                        cx.notify();
                    });
                    cx.new(|cx: &mut Context<Floating>| {
                        let mut subscriptions = Vec::new();
                        if let Some(parent) = owner.upgrade() {
                            subscriptions.push(cx.observe(&parent, |_, _, cx| cx.notify()));
                            subscriptions.push(cx.observe_release(&parent, move |_, _, cx| {
                                cx.defer(move |cx| {
                                    let _ = handle.update(cx, |_, w, _| w.remove_window());
                                });
                            }));
                        }
                        subscriptions.push(cx.observe_window_bounds(w, move |this, w, cx| {
                            let bounds = Placement::from_bounds(Bounds::new(
                                w.bounds().origin,
                                w.viewport_size(),
                            ));
                            let _ = this.owner.update(cx, |s, _| {
                                let e = &mut s.editor;
                                if e.windows.panes[i]
                                    .as_ref()
                                    .is_some_and(|pane| pane.handle == handle)
                                    && e.layouts.windows[mode as usize][i].is_some()
                                {
                                    e.layouts.windows[mode as usize][i] = Some(bounds);
                                    e.windows.changed = Some(Instant::now());
                                }
                            });
                        }));
                        subscriptions.push(cx.observe_window_activation(w, move |this, w, cx| {
                            let active = w.is_window_active();
                            let _ = this.owner.update(cx, |s, cx| {
                                let e = &mut s.editor;
                                if active {
                                    e.release();
                                    e.panel = match group {
                                        Hierarchy => Panel::Hierarchy,
                                        Inspector => Panel::Inspector,
                                        Assets => e.lower,
                                    };
                                } else if group == Inspector {
                                    e.finish(false)
                                }
                                cx.notify();
                            });
                        }));
                        subscriptions.push(cx.on_release(move |this, cx| {
                            let _ = this.owner.update(cx, |s, cx| {
                                let e = &mut s.editor;
                                if e.windows.panes[i]
                                    .as_ref()
                                    .is_some_and(|p| p.handle == handle)
                                {
                                    e.components.retire_window(handle);
                                    e.windows.panes[i] = None;
                                    e.layouts.windows[mode as usize][i] = None;
                                    if group == Inspector {
                                        e.finish(false);
                                    }
                                    e.save_layout();
                                    cx.notify();
                                }
                            });
                        }));
                        Floating {
                            owner,
                            group,
                            focus,
                            _subscriptions: subscriptions,
                        }
                    })
                },
            );
            cx.spawn(async move |this, cx| {
                let opened = task.await;
                let _ = this.update(cx, |s, cx| {
                    let e = &mut s.editor;
                    e.windows.opening[i] = false;
                    if opened.is_err() {
                        e.layouts.windows[mode as usize][i] = None;
                        e.message = "Window unavailable · restored to dock".into();
                        e.save_layout();
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}
impl StudioApp {
    pub(super) fn pane_focus(&self, w: &Window) -> FocusHandle {
        self.editor
            .windows
            .panes
            .iter()
            .flatten()
            .find(|p| p.handle == w.window_handle())
            .map_or_else(|| self.focus.clone(), |p| p.focus.clone())
    }
}
#[test]
fn disconnected_displays_and_negative_origins() {
    let screen = Placement([-1200., 25., 1200., 750.]);
    let b = Bounds::new(point(px(-1200.), px(25.)), gpui::size(px(1200.), px(750.)));
    let default = Bounds::new(point(px(100.), px(100.)), gpui::size(px(400.), px(400.)));
    assert_eq!(screen.recover(&[b], default), b);
    assert_eq!(screen.recover(&[default], default), default);
    assert_eq!(
        Placement([10., -500., 600., 400.]).recover(&[default], default),
        default
    );
    assert_eq!(
        Placement([-400., 80., 900., 400.])
            .recover(&[b], default)
            .origin
            .x,
        px(-900.)
    );
}
