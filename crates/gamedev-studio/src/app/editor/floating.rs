//! Window-local focus and screen coordinates. The views borrow one StudioApp
//! and never construct a second backend, session or image stream.
use super::{tool_dock::tabs::TabGroup, *};
use gpui::{
    AnyWindowHandle, AppContext, FocusHandle, Subscription, TitlebarOptions, WeakEntity,
    WindowBounds, WindowOptions,
};
use super::dock_id::DockId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Group {
    Hierarchy,
    Inspector,
    Assets,
    ScenePreview,
    GamePreview,
    Tool(DockId),
}
use Group::*;
mod lens;
mod preview;
impl Group {
    pub(super) const TOOLS: [Self; DockId::CAPACITY] = {
        let mut tools = [Hierarchy; DockId::CAPACITY];
        let mut i = 0;
        while i < tools.len() {
            tools[i] = Tool(DockId::at(i));
            i += 1;
        }
        tools
    };
    pub(super) const ALL: [Self; 5 + DockId::CAPACITY] = {
        let mut all = [Hierarchy; 5 + DockId::CAPACITY];
        all[1] = Inspector;
        all[2] = Assets;
        all[3] = ScenePreview;
        all[4] = GamePreview;
        let mut i = 0;
        while i < Self::TOOLS.len() {
            all[5 + i] = Self::TOOLS[i];
            i += 1;
        }
        all
    };

    pub(super) const fn index(self) -> usize {
        match self {
            Hierarchy => 0,
            Inspector => 1,
            Assets => 2,
            ScenePreview => 3,
            GamePreview => 4,
            Tool(id) => 5 + id.index(),
        }
    }

    pub(super) fn tool_index(self) -> Option<usize> {
        match self {
            Tool(id) => Some(id.index()),
            _ => None,
        }
    }

    pub(super) fn tool(tab_group: TabGroup) -> Option<Self> {
        match tab_group {
            TabGroup::Extra(id) => Some(Tool(id)),
            _ => None,
        }
    }
    pub(super) fn preview_index(self) -> Option<usize> {
        match self {
            ScenePreview => Some(0),
            GamePreview => Some(1),
            _ => None,
        }
    }
    pub(super) fn of(panel: Panel) -> Option<Self> {
        match panel {
            Panel::Hierarchy => Some(Hierarchy),
            Panel::Inspector => Some(Inspector),
            Panel::Project | Panel::Console => Some(Assets),
            _ => None,
        }
    }
    pub(super) fn title(self) -> &'static str {
        match self {
            Hierarchy => "MAGS · Hierarchy",
            Inspector => "MAGS · Inspector",
            Assets => "MAGS · Project and Console",
            ScenePreview => "MAGS · Scene preview",
            GamePreview => "MAGS · Game preview",
            Tool(id) => &id.names().window,
        }
    }
    fn fallback(self, centered: Bounds<Pixels>, display: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
        let (Some(index), Some(display)) = (self.preview_index(), display) else {
            return centered;
        };
        // Keep both title bars reachable when two previews open on one
        // display. Valid saved positions still take precedence.
        let direction = if index == 0 { -1. } else { 1. };
        let offset = |screen: Pixels, window: Pixels| {
            ((f32::from(screen) - f32::from(window)) * 0.5).clamp(0., 36.)
        };
        Bounds::new(
            point(
                centered.origin.x + px(direction * offset(display.size.width, centered.size.width)),
                centered.origin.y
                    + px(direction * offset(display.size.height, centered.size.height)),
            ),
            centered.size,
        )
    }
    fn size(self) -> (f32, f32) {
        match self {
            Hierarchy => (330., 570.),
            Inspector => (390., 660.),
            Assets => (660., 330.),
            ScenePreview | GamePreview => (850., 530.),
            Tool(_) => (520., 620.),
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
        // A reachable title bar is required. Prefer the display containing
        // most of the saved window, independent of enumeration order.
        let candidate = screens
            .iter()
            .filter_map(|bounds| {
                let [left, top, right, bottom] = [
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.right()),
                    f32::from(bounds.bottom()),
                ];
                if ![left, top, right, bottom].into_iter().all(f32::is_finite)
                    || right - left < 260.
                    || bottom - top < 180.
                    || y < top - 1.
                    || y + 32. > bottom
                {
                    return None;
                }
                let overlap = right.min(x + w) - left.max(x);
                if overlap < 100. {
                    return None;
                }
                let area = overlap * (bottom.min(y + h) - top.max(y)).max(0.);
                Some((area, left, top, right, bottom))
            })
            .max_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then_with(|| b.1.total_cmp(&a.1))
                    .then_with(|| b.2.total_cmp(&a.2))
                    .then_with(|| a.3.total_cmp(&b.3))
                    .then_with(|| a.4.total_cmp(&b.4))
            });
        let Some((_, left, top, right, bottom)) = candidate else {
            return fallback;
        };
        let w = w.min(right - left);
        let h = h.min(bottom - top);
        Bounds::new(
            point(
                px(x.clamp(left, (right - w).max(left))),
                px(y.clamp(top, (bottom - h).max(top))),
            ),
            gpui::size(px(w), px(h)),
        )
    }
}

// Windows live across project reconnects, but an in-flight open belongs to
// exactly one editor session, layout mode, placement and request.
struct Opening {
    owner: Arc<AtomicU8>,
    mode: Mode,
    placement: Placement,
}
impl Opening {
    fn wanted(&self, owner: &Arc<AtomicU8>, mode: Mode, placement: Option<Placement>) -> bool {
        Arc::ptr_eq(&self.owner, owner) && self.mode == mode && placement == Some(self.placement)
    }
    fn clear_failed_placement(
        &self,
        owner: &Arc<AtomicU8>,
        mode: Mode,
        group: Group,
        layouts: &mut layout::Layouts,
    ) -> bool {
        // The two preview placements live outside the original three docks.
        if !self.wanted(owner, mode, layouts.placement(mode, group)) {
            return false;
        }
        layouts.place(mode, group, None);
        true
    }

    fn current(
        self: &Arc<Self>,
        pending: &Option<Arc<Self>>,
        owner: &Arc<AtomicU8>,
        mode: Mode,
        placement: Option<Placement>,
    ) -> bool {
        pending.as_ref().is_some_and(|p| Arc::ptr_eq(self, p))
            && self.wanted(owner, mode, placement)
    }
}

pub(super) struct Windows {
    pub main: Option<AnyWindowHandle>,
    pub restored_tool_route: bool,
    pub panes: [Option<Pane>; Group::ALL.len()],
    opening: [Option<Arc<Opening>>; Group::ALL.len()],
    changed: Option<Instant>,
}
impl Default for Windows {
    fn default() -> Self {
        Self {
            main: None,
            restored_tool_route: false,
            panes: std::array::from_fn(|_| None),
            opening: std::array::from_fn(|_| None),
            changed: None,
        }
    }
}
impl Windows {
    pub(super) fn retire_pending_bounds(&mut self) {
        self.changed = None;
    }

    pub(super) fn change_layout_owner(&mut self, cx: &mut Context<StudioApp>) {
        self.changed = None;
        self.opening.fill(None);
        for pane in self.panes.iter_mut().filter_map(Option::take) {
            let handle = pane.handle;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, w, _| w.remove_window());
            });
        }
    }
}
pub(super) struct Pane {
    pub handle: AnyWindowHandle,
    pub focus: FocusHandle,
    pub mode: Mode,
}

struct Floating {
    lens: lens::Lens,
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
                if !s.editor_visible() || !s.editor.owns_pane(group, w.window_handle()) {
                    return div();
                }
                if group.preview_index().is_some() {
                    // The active Studio can change between editor ticks. Keep
                    // the window and decoded images until the owner settles.
                    let e = &s.editor;
                    if !e.journal.can_paint_monitor(
                        e.link.as_ref().map(|link| link.root.as_path()),
                        e.lab.as_deref(),
                        s.backend.studio().as_ref(),
                        s.backend.engines.active().as_ref(),
                    ) {
                        self.lens.cancel();
                        return preview::waiting(group, e, &focus);
                    }
                    return preview::monitor(group, e, focus, &mut self.lens, w);
                }
                if let Some(index) = group.tool_index() {
                    return s.floating_tool(group, TabGroup::EXTRA[index], focus, w, cx);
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
    pub(super) fn owns_pane(&self, g: Group, handle: AnyWindowHandle) -> bool {
        self.layouts.placement(self.mode, g).is_some()
            && self.windows.panes[g.index()]
                .as_ref()
                .is_some_and(|p| p.handle == handle && p.mode == self.mode)
    }
    pub(super) fn detached(&self, g: Group) -> bool {
        self.windows.panes[g.index()]
            .as_ref()
            .is_some_and(|p| p.mode == self.mode)
    }
    pub(super) fn toggle_window(&mut self, g: Group) {
        if g.tool_index().is_some_and(|index| {
            self.layouts.tools[self.mode as usize]
                .tab_list(TabGroup::EXTRA[index])
                .is_empty()
        }) {
            return;
        }
        self.windows.opening[g.index()] = None;
        let next = self
            .layouts
            .placement(self.mode, g)
            .is_none()
            .then(Placement::centered);
        self.layouts.place(self.mode, g, next);
        if next.is_some() && g.tool_index().is_some() {
            if let Some(&tab) = self.dock.history.first() {
                self.layouts.tools[self.mode as usize].remember_floating_tab(tab);
            }
        }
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
        for group in Group::ALL {
            let i = group.index();
            let mode = self.mode;
            let placement = self.layouts.placement(mode, group).filter(|_| visible);
            if self.windows.opening[i]
                .as_ref()
                .is_some_and(|p| !p.wanted(&self.keys, mode, placement))
            {
                self.windows.opening[i] = None;
            }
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
            if self.windows.opening[i].is_some()
                || (group == Inspector && self.components.field_open())
            {
                continue;
            }
            let request = Arc::new(Opening {
                owner: self.keys.clone(),
                mode,
                placement,
            });
            let queued = request.clone();
            self.windows.opening[i] = Some(request.clone());
            let (width, height) = group.size();
            let centered = Bounds::centered(None, gpui::size(px(width), px(height)), cx);
            let fallback = group.fallback(
                centered,
                cx.primary_display().map(|display| display.visible_bounds()),
            );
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
                    // The offline replay drives the main window across detach and
                    // restart. Show the real pane without taking the keyboard.
                    #[cfg(debug_assertions)]
                    focus: !(group == Hierarchy
                        && self.lab.as_ref().is_some_and(|root| {
                            root.join(".mags-disposable").is_file()
                                && !root.join("ProjectSettings").exists()
                        })
                        && !self.connected
                        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("layout-library")
                        && matches!(
                            std::env::var("MAGS_LAYOUT_PHASE").as_deref(),
                            Ok("float" | "dock")
                        )),
                    ..Default::default()
                },
                move |w, cx| {
                    let focus = cx.focus_handle().tab_stop(true);
                    let handle = w.window_handle();
                    let accepted = owner
                        .update(cx, |s, cx| {
                            let e = &s.editor;
                            if !s.editor_visible()
                                || e.windows.panes[i].is_some()
                                || !queued.current(
                                    &e.windows.opening[i],
                                    &e.keys,
                                    e.mode,
                                    e.layouts.placement(e.mode, group),
                                )
                                || (group == Inspector && e.components.field_open())
                            {
                                return false;
                            }
                            // A draft opened after dispatch keeps its dock and focus.
                            // Only retire a picker when we really take the Inspector.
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
                            true
                        })
                        .unwrap_or(false);
                    if accepted {
                        w.focus(&focus, cx);
                    } else {
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, w, _| w.remove_window());
                        });
                    }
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
                                if e.owns_pane(group, handle)
                                    && e.layouts.placement(mode, group) != Some(bounds)
                                {
                                    e.layouts.place(mode, group, Some(bounds));
                                    e.windows.changed = Some(Instant::now());
                                }
                            });
                        }));
                        subscriptions.push(cx.observe_window_activation(w, move |this, w, cx| {
                            let active = w.is_window_active();
                            if !active {
                                this.lens.cancel();
                            }
                            let _ = this.owner.update(cx, |s, cx| {
                                let e = &mut s.editor;
                                if !e.owns_pane(group, handle) {
                                    return;
                                }
                                if active {
                                    e.release();
                                    if group.tool_index().is_some() {
                                        e.dock.scene_focus = false;
                                        e.dock.leave_asset_row();
                                    }
                                    e.panel = match group {
                                        Hierarchy => Panel::Hierarchy,
                                        Inspector => Panel::Inspector,
                                        Assets => e.lower,
                                        _ => e.panel,
                                    };
                                } else {
                                    e.dock.cancel_tab_drag_from(handle);
                                    if group == Inspector {
                                        e.finish(false);
                                    }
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
                                    let current = e.owns_pane(group, handle);
                                    e.components.retire_window(handle);
                                    e.windows.panes[i] = None;
                                    if !current {
                                        cx.notify();
                                        return;
                                    }
                                    e.layouts.place(mode, group, None);
                                    if group == Inspector {
                                        e.finish(false);
                                    }
                                    e.save_layout();
                                    cx.notify();
                                }
                            });
                        }));
                        Floating {
                            lens: Default::default(),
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
                    if !e.windows.opening[i]
                        .as_ref()
                        .is_some_and(|pending| Arc::ptr_eq(&request, pending))
                    {
                        return;
                    }
                    e.windows.opening[i] = None;
                    if opened.is_err()
                        && e.windows.panes[i].is_none()
                        && request.clear_failed_placement(&e.keys, e.mode, group, &mut e.layouts)
                    {
                        if !e.save_unconfirmed {
                            e.message = if group.preview_index().is_some() {
                                "Preview window unavailable · main workspace unchanged"
                            } else {
                                "Window unavailable · restored to dock"
                            }
                            .into();
                        }
                        e.persist_layout(false);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}
impl StudioApp {
    fn floating_tool(
        &mut self,
        window: Group,
        group: TabGroup,
        focus: FocusHandle,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let placement = self.editor.layouts.tools[self.editor.mode as usize];
        let active = placement.tab_group(self.tab) == group;
        let tabs = tool_dock::tabs::strip(
            &self.editor,
            self.tab,
            group,
            true,
            w,
            self.backend.studio(),
            cx,
        );
        let return_to_dock = div()
            .id("reattach-tool-dock")
            .cursor_pointer()
            .px_2()
            .py_1()
            .rounded_md()
            .hover(|d| d.bg(rgb(0x354868)))
            .child("Return to dock")
            .on_click(cx.listener(move |app, _, w, cx| {
                if app.editor_unobstructed()
                    && w.is_window_active()
                    && cx.active_window() == Some(w.window_handle())
                    && app.editor.owns_pane(window, w.window_handle())
                {
                    app.editor.toggle_window(window);
                    cx.notify();
                }
            }));
        let page = active
            .then(|| {
                let width = f32::from(w.viewport_size().width);
                let height = f32::from(w.viewport_size().height);
                let saved = (self.nav.window_width, self.nav.window_height);
                (self.nav.window_width, self.nav.window_height) = (width, height);
                let page = if self.tab == Tab::Review {
                    self.output_page(width, height - 64., cx).into_any_element()
                } else {
                    self.workspace_content(cx, Some(height)).into_any_element()
                };
                (self.nav.window_width, self.nav.window_height) = saved;
                page
            })
            .or_else(|| {
                self.dock_preview_panel(placement, group, w, cx)
                    .map(IntoElement::into_any_element)
            });
        let available = self.editor_unobstructed();
        let dock = shell::col()
            .size_full()
            .text_xs()
            .text_color(rgb(0xe1e5ed))
            .id("floating-tool-dock")
            .track_focus(&focus)
            .on_action(cx.listener(StudioApp::detached_tool_tab_action))
            .on_key_down(cx.listener(StudioApp::detached_tool_tab_key))
            .child(
                shell::strip()
                    .child(group.label())
                    .child(div().flex_1())
                    .child(return_to_dock),
            )
            .children(tabs)
            .when_some(page, |d, page| {
                d.child(div().min_h_0().flex_1().overflow_hidden().child(page))
            })
            .when(!available, |d| {
                d.relative().child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::rgba(0x181c23e8))
                        .child("Finish the dialog in the main workspace"),
                )
            });
        div().size_full().child(dock)
    }
}

impl StudioApp {
    // Focus handles survive deactivation. A deferred menu action can also
    // arrive after a detached pane was retired but before its window closes.
    pub(super) fn editor_input_owner(&self, w: &Window, cx: &gpui::App, _source: &str) -> bool {
        let handle = w.window_handle();
        let active = w.is_window_active() && cx.active_window() == Some(handle);
        let owns = active
            && (self.editor.windows.main == Some(handle)
                // Home and the legacy shell may precede the first editor render.
                || (self.editor.windows.main.is_none() && !self.editor_visible()
                    && self.focus.is_focused(w))
                || (self.editor_visible()
                    && [Hierarchy, Inspector, Assets]
                        .into_iter()
                        .any(|g| self.editor.owns_pane(g, handle))));
        #[cfg(debug_assertions)]
        if !owns && self.editor.lab.is_some() && profile::replay_ownership() {
            println!("MAGS_OWNER_BLOCK {_source}");
        }
        owns
    }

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
fn preview_fallbacks_cascade_within_the_visible_display_and_keep_valid_saved_bounds() {
    let bounds = |x, y, w, h| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
    let display = bounds(-1200., 40., 1000., 550.);
    let centered = bounds(-1125., 50., 850., 530.);
    let scene = ScenePreview.fallback(centered, Some(display));
    let game = GamePreview.fallback(centered, Some(display));
    assert_eq!(scene, bounds(-1161., 40., 850., 530.));
    assert_eq!(game, bounds(-1089., 60., 850., 530.));
    assert_eq!(Inspector.fallback(centered, Some(display)), centered);
    assert_eq!(GamePreview.fallback(centered, None), centered);
    assert_eq!(ScenePreview.fallback(display, Some(display)), display);
    assert_eq!(
        Placement([7000., 7000., 640., 480.]).recover(&[display], game),
        game
    );
    let saved = bounds(-1100., 100., 640., 480.);
    assert_eq!(
        Placement::from_bounds(saved).recover(&[display], scene),
        saved
    );
    assert_eq!(
        Placement::from_bounds(saved).recover(&[display], game),
        saved
    );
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

#[test]
fn straddling_window_restores_to_the_display_with_the_most_visible_area() {
    let screen = |x, y, w, h| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
    let left = screen(-1440., 0., 1440., 900.);
    let right = screen(0., 0., 1920., 1080.);
    let fallback = screen(20., 40., 500., 400.);
    let saved = Placement([-180., 100., 850., 650.]);
    let target = screen(0., 100., 850., 650.);
    assert_eq!(saved.recover(&[left, right], fallback), target);
    assert_eq!(saved.recover(&[right, left], fallback), target);
    assert_eq!(
        saved.recover(&[left], fallback),
        screen(-850., 100., 850., 650.)
    );
    assert_eq!(
        saved.recover(&[screen(4000., 0., 1000., 800.)], fallback),
        fallback
    );
}

#[test]
fn equal_overlap_is_stable_and_unreachable_title_bars_use_fallback() {
    let screen = |x, y, w, h| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
    let left = screen(-1200., 0., 1200., 800.);
    let right = screen(0., 0., 1600., 900.);
    let fallback = screen(20., 40., 500., 400.);
    let saved = Placement([-300., 120., 600., 560.]);
    let expected = screen(-600., 120., 600., 560.);
    assert_eq!(saved.recover(&[left, right], fallback), expected);
    assert_eq!(saved.recover(&[right, left], fallback), expected);
    let hidden_title = Placement([100., -80., 600., 560.]);
    assert_eq!(hidden_title.recover(&[left, right], fallback), fallback);
}

#[test]
fn pending_window_is_scoped_to_the_editor_mode_geometry_and_latest_request() {
    let owner = Arc::new(AtomicU8::new(0));
    let requested = Placement([-600., 35., 380., 620.]);
    let create = || {
        Arc::new(Opening {
            owner: owner.clone(),
            mode: Mode::Studio,
            placement: requested,
        })
    };
    let old = create();
    let pending = Some(old.clone());
    assert!(old.current(&pending, &owner, Mode::Studio, Some(requested)));
    assert!(!old.current(&Some(create()), &owner, Mode::Studio, Some(requested)));
    assert!(!old.current(&None, &owner, Mode::Studio, Some(requested)));
    assert!(!old.current(
        &pending,
        &Arc::new(AtomicU8::new(0)),
        Mode::Studio,
        Some(requested)
    ));
    assert!(!old.current(&pending, &owner, Mode::Playtest, Some(requested)));
    assert!(!old.current(&pending, &owner, Mode::Studio, None));
    assert!(!old.current(&pending, &owner, Mode::Studio, Some(Placement::centered())));
}

#[test]
fn failed_monitor_open_removes_only_the_matching_placement_in_the_original_session() {
    let owner = Arc::new(AtomicU8::new(0));
    let mode = Mode::Studio;
    let requested = Placement([-600., 35., 380., 620.]);
    let request = Opening {
        owner: owner.clone(),
        mode,
        placement: requested,
    };
    let mut layout = layout::Layouts::default();
    for group in Group::ALL {
        layout.place(mode, group, Some(requested));
        layout.place(Mode::Playtest, group, Some(requested));
    }
    for group in [ScenePreview, GamePreview] {
        let mut active = layout;
        let other = Arc::new(AtomicU8::new(0));
        assert!(!request.clear_failed_placement(&other, mode, group, &mut active));
        assert!(!request.clear_failed_placement(&owner, Mode::Playtest, group, &mut active));
        assert_eq!(active, layout);
        active.place(mode, group, Some(Placement::centered()));
        assert!(!request.clear_failed_placement(&owner, mode, group, &mut active));
        assert_eq!(active.placement(mode, group), Some(Placement::centered()));
        active = layout;
        assert!(request.clear_failed_placement(&owner, mode, group, &mut active));
        assert!(!request.clear_failed_placement(&owner, mode, group, &mut active));
        let mut expected = layout;
        expected.place(mode, group, None);
        assert_eq!(active, expected);
    }
}
