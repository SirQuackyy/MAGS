//! Track the native pointer for a tab drag captured by an editor window.
//! GPUI's outbound drag payload is a file export, so tabs stay in process.
use super::*;
use gpui::{AnyWindowHandle, Bounds, Pixels, Point, Size};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSFloatingWindowLevel, NSScreen, NSView, NSWindow};
use objc2_foundation::NSPoint;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak as RcWeak},
};

pub(in crate::app::editor) struct Strips(RefCell<[RcWeak<PaintedStrip>; TabGroup::ALL.len()]>);

impl Default for Strips {
    fn default() -> Self {
        Self(RefCell::new(std::array::from_fn(|_| RcWeak::new())))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Destination {
    window: AnyWindowHandle,
    target: DropTarget,
}

const APPEND: usize = TAB_CAPACITY;

pub(super) struct PaintedStrip {
    window: AnyWindowHandle,
    viewport: Size<Pixels>,
    layout: layout::Layouts,
    visit: Weak<()>,
    accepts_tabs: bool,
    hits: [Cell<Option<Bounds<Pixels>>>; APPEND + 1],
}

impl PaintedStrip {
    pub(super) fn register(
        e: &Editor,
        w: &Window,
        group: TabGroup,
        accepts_tabs: bool,
    ) -> Rc<Self> {
        let strip = Rc::new(Self {
            window: w.window_handle(),
            viewport: w.viewport_size(),
            layout: e.layouts,
            visit: Arc::downgrade(&e.dock.visit_token),
            accepts_tabs,
            hits: std::array::from_fn(|_| Cell::new(None)),
        });
        e.dock.tab_drop_strips.0.borrow_mut()[group.index()] = Rc::downgrade(&strip);
        strip
    }

    pub(super) fn decorate(
        self: &Rc<Self>,
        button: Stateful<Div>,
        target: DropTarget,
        e: &Editor,
    ) -> Stateful<Div> {
        let index = target.index.unwrap_or(APPEND);
        let strip = self.clone();
        let over = e
            .dock
            .moving_tab
            .as_ref()
            .and_then(|moving| moving.cross_target)
            == Some(Destination {
                window: self.window,
                target,
            });
        button
            .relative()
            .when(over, |button| {
                button.bg(rgb(0x2858c9)).text_color(rgb(0xffffff))
            })
            .child(
                gpui::canvas(
                    move |bounds, w, _| {
                        strip.hits[index].set(Some(bounds.intersect(&w.content_mask().bounds)));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

fn native_window(w: &Window) -> Option<objc2::rc::Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(w).ok()?.as_raw() else {
        return None;
    };
    // GPUI returns its retained NSView, valid for the borrowed Window.
    // All callers run in GPUI's main-thread window callbacks.
    unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()
}

// Keep normal GPUI windows for focus and cold restore. Raise open destination
// docks only while a tab drag is captured so the source cannot cover them.
pub(super) fn lift_destinations(
    app: &gpui::WeakEntity<StudioApp>,
    source: &TabDrag,
    cx: &mut gpui::App,
) -> Vec<(AnyWindowHandle, isize)> {
    let Some(app) = app.upgrade() else {
        return Vec::new();
    };
    let e = &app.read(cx).editor;
    let destinations = TabGroup::EXTRA
        .into_iter()
        .filter_map(|group| {
            let pane = e.windows.panes[Group::tool(group)?.index()].as_ref()?;
            (pane.mode == source.mode && pane.handle != source.window).then_some(pane.handle)
        })
        .collect::<Vec<_>>();
    destinations
        .into_iter()
        .filter_map(|handle| {
            handle
                .update(cx, |_, w, _| {
                    let window = native_window(w)?;
                    if !window.isVisible() || window.isMiniaturized() || !window.isOnActiveSpace() {
                        return None;
                    }
                    let previous = window.level();
                    if previous >= NSFloatingWindowLevel {
                        return None;
                    }
                    window.setLevel(NSFloatingWindowLevel);
                    Some((handle, previous))
                })
                .ok()
                .flatten()
        })
        .collect()
}

pub(super) fn restore_levels(lifted: Vec<(AnyWindowHandle, isize)>, cx: &mut gpui::App) {
    for (handle, level) in lifted {
        let _ = handle.update(cx, |_, w, _| {
            if let Some(window) = native_window(w) {
                window.setLevel(level);
            }
        });
    }
}

fn native_point(w: &Window, point: Point<Pixels>) -> Option<(NSPoint, isize)> {
    let mtm = MainThreadMarker::new()?;
    let window = native_window(w)?;
    let native = NSPoint::new(
        f32::from(point.x) as f64,
        f32::from(w.viewport_size().height - point.y) as f64,
    );
    let global = window.convertPointToScreen(native);
    // Window hit testing uses Quartz's top-left desktop origin. View
    // conversion still uses the AppKit point with its bottom-left origin.
    let primary = NSScreen::screens(mtm).firstObject()?.frame();
    let quartz = NSPoint::new(global.x, primary.origin.y + primary.size.height - global.y);
    let top = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(quartz, 0, mtm);
    Some((global, top))
}

pub(super) fn under_pointer(w: &Window, point: Point<Pixels>) -> bool {
    let Some((_, top)) = native_point(w, point) else {
        // GPUI's simulated window has no native view.
        return true;
    };
    native_window(w).is_some_and(|window| window.windowNumber() == top)
}

fn destination(
    app: &StudioApp,
    source: &TabDrag,
    position: Point<Pixels>,
    w: &Window,
    cx: &mut Context<StudioApp>,
) -> Option<Destination> {
    let (global, top) = native_point(w, position)?;
    tracing::trace!(target: "mags_tab_drag", ?position, x = global.x, y = global.y, top, "Resolved pointer window");
    if native_window(w)?.windowNumber() == top {
        return None;
    }
    let strips = app.editor.dock.tab_drop_strips.0.borrow();
    TabGroup::ALL.into_iter().find_map(|group| {
        let strip = strips[group.index()].upgrade()?;
        tracing::trace!(target: "mags_tab_drag", ?group, same_window = strip.window == source.window, same_layout = strip.layout == source.layouts, "Checking painted dock");
        if !strip.accepts_tabs
            || strip.window == source.window
            || strip.layout != source.layouts
            || !strip.visit.ptr_eq(&source.visit)
        {
            return None;
        }
        let detached = Group::tool(group);
        let owns_group = if app.editor.windows.main == Some(strip.window) {
            !detached.is_some_and(|g| app.editor.detached(g))
        } else {
            detached.is_some_and(|g| app.editor.owns_pane(g, strip.window))
        };
        if !owns_group {
            return None;
        }
        let local = strip
            .window
            .update(cx, |_, target, _| {
                let window = native_window(target)?;
                if window.windowNumber() != top || target.viewport_size() != strip.viewport {
                    return None;
                }
                let point = window.convertPointFromScreen(global);
                Some(gpui::point(
                    px(point.x as f32),
                    strip.viewport.height - px(point.y as f32),
                ))
            })
            .ok()??;
        tracing::trace!(target: "mags_tab_drag", ?group, ?local, hits = ?strip.hits, "Checking clipped tab bounds");
        strip.hits.iter().enumerate().find_map(|(index, hit)| {
            let bounds = hit.get()?;
            if bounds.size.width <= px(0.)
                || bounds.size.height <= px(0.)
                || !bounds.contains(&local)
            {
                return None;
            }
            let target = DropTarget {
                group,
                index: (index != APPEND).then_some(index),
            };
            target.apply(source.placement, source.tab, source.group)?;
            Some(Destination {
                window: strip.window,
                target,
            })
        })
    })
}

pub(super) fn capture(
    strip: Stateful<Div>,
    group: TabGroup,
    painted: Rc<PaintedStrip>,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    let release = cx.listener(move |app, event: &gpui::MouseUpEvent, w, cx| {
        let Some(moving) = app
            .editor
            .dock
            .moving_tab
            .as_ref()
            .filter(|m| m.group == group)
        else {
            return;
        };
        let source = moving.source.clone();
        // GPUI retains this handler with the painted frame. Keep the hit
        // boxes alive until this strip is replaced or its window closes.
        if painted.window != Window::window_handle(w) || !source.captured(app, w, cx) {
            tracing::debug!(target: "mags_tab_drag", ?group, "Rejected stale drag release");
            return;
        }
        tracing::debug!(target: "mags_tab_drag", ?group, position = ?event.position, "Resolving cross-window release");
        // Resolve again on release. A window may have moved or become obscured
        // between the last drag event and mouse-up.
        let Some(destination) = destination(app, &source, event.position, w, cx) else {
            return;
        };
        let activate = app.tab == source.tab
            || (source.group.extra() && source.group.list(&source.placement).iter().count() == 1);
        if apply_drop(app, &source, destination.target, cx) {
            tracing::debug!(target: "mags_tab_drag", from = ?group, to = ?destination.target.group, "Moved dock tab");
            cx.stop_active_drag(w);
            cx.stop_propagation();
            if activate {
                let app = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = destination.window.update(cx, |_, w, cx| {
                        let _ = app.update(cx, |app, cx| {
                            if app.editor_unobstructed()
                                && app.editor.mode == source.mode
                                && app.editor.layouts.tools[source.mode as usize]
                                    .tab_group(source.tab)
                                    == destination.target.group
                            {
                                w.activate_window();
                                w.focus(&app.pane_focus(w), cx);
                            }
                        });
                    });
                });
            }
        }
    });
    let release = Rc::new(release);
    strip
        .on_drag_move(
            cx.listener(move |app, event: &gpui::DragMoveEvent<TabDrag>, w, cx| {
                let Some(source) = event.dragged_item().downcast_ref::<TabDrag>() else {
                    return;
                };
                if source.group != group || !source.captured(app, w, cx) {
                    return;
                }
                let destination = destination(app, source, event.event.position, w, cx);
                if let Some(moving) = app
                    .editor
                    .dock
                    .moving_tab
                    .as_mut()
                    .filter(|moving| moving.cross_target != destination)
                {
                    moving.cross_target = destination;
                    cx.notify();
                }
            }),
        )
        .on_mouse_up(gpui::MouseButton::Left, {
            let release = release.clone();
            move |event, w, cx| release(event, w, cx)
        })
        .on_mouse_up_out(gpui::MouseButton::Left, move |event, w, cx| {
            release(event, w, cx)
        })
}
