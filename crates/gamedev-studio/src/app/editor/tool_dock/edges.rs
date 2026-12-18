//! Local panel drags never carry a tool request, asset path or command.
//! The current Studio, tab visit, window and saved geometry must still match.
use super::*;
use gpui::{AppContext, Div, Stateful};
use super::splits::{Edge, Pane};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;

struct Drag {
    window: gpui::AnyWindowHandle,
    visit: Weak<()>,
    owner: Option<Weak<Studio>>,
    mode: Mode,
    tab: Tab,
    from: Placement,
    expanded: bool,
    size: gpui::Size<gpui::Pixels>,
}

impl Drag {
    fn current(&self, app: &StudioApp, w: &Window) -> bool {
        let e = &app.editor;
        w.is_window_active()
            && self.window == w.window_handle()
            && w.viewport_size() == self.size
            && app.editor_unobstructed()
            && !e.dock.scene_focus
            && app.tab == self.tab
            && self.mode == e.mode
            && self.from == e.layouts.tools[e.mode as usize]
            && self.expanded == e.dock.expanded
            && self.visit.ptr_eq(&Arc::downgrade(&e.dock.visit_token))
            && match (&self.owner, app.backend.studio()) {
                (None, None) => true,
                (Some(old), Some(now)) => old.ptr_eq(&Arc::downgrade(&now)),
                _ => false,
            }
    }
}

// GPUI needs a drag view for its typed drop lifecycle. The grip and the
// destination already identify the move, so the pointer needs no title badge.
pub(super) struct Preview;
impl gpui::Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size(px(0.))
    }
}

fn destination_label(title: &'static str) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(0x192a43))
        .text_color(rgb(0xe4eeff))
        .text_xs()
        .whitespace_nowrap()
        .child(title)
}

pub(in crate::app::editor) fn mark(_e: &Editor, _key: &'static str) -> Option<gpui::AnyElement> {
    #[cfg(debug_assertions)]
    if _e.lab.is_some() && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("tool-drag") {
        let hits = _e.lab_targets.clone();
        return Some(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    hits.borrow_mut().insert(_key, bounds);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        );
    }
    None
}

pub(in crate::app::editor) fn grip(
    e: &Editor,
    tab: Tab,
    owner: Option<Arc<Studio>>,
    w: &Window,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    let title = routes::title(tab);
    let app = cx.weak_entity();
    let drag = Drag {
        window: w.window_handle(),
        visit: Arc::downgrade(&e.dock.visit_token),
        owner: owner.as_ref().map(Arc::downgrade),
        mode: e.mode,
        tab,
        from: e.layouts.tools[e.mode as usize],
        expanded: e.dock.expanded,
        size: w.viewport_size(),
    };
    div()
        .id("tool-drag-title")
        .relative()
        .flex()
        .items_center()
        .min_w_0()
        .px_2()
        .gap_1()
        .text_color(rgb(0x91b5ff))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(div().text_color(rgb(0x8794a7)).child("⠿"))
        .child(div().truncate().child(title))
        .children(mark(e, "tool-drag-title"))
        .tooltip(crate::app::perf::tip(
            "Drag to an edge to move or to the center to keep a tab",
        ))
        .on_drag(drag, move |source, _, w, cx| {
            let app = app.clone();
            let token = Arc::new(());
            let _ = app.update(cx, |s, cx| {
                if s.tab != tab || !s.editor_unobstructed() {
                    return;
                }
                s.editor.dock.scene_focus = false;
                if source.current(s, w) {
                    let panel = s.pane_focus(w);
                    w.focus(&panel, cx);
                    if !panel.is_focused(w) {
                        return;
                    }
                    s.editor.release();
                    s.editor.dock.moving = Some(token.clone());
                    cx.notify();
                }
            });
            cx.new(move |cx| {
                cx.on_release(move |_, cx| {
                    let _ = app.update(cx, |s, cx| {
                        if s.editor
                            .dock
                            .moving
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &token))
                        {
                            s.editor.dock.moving = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
                Preview
            })
        })
}

/// Other pane edges build a nested split instead of changing the global
/// side/stack preference.
pub(in crate::app::editor) fn pane_overlay(
    e: &Editor,
    tab: Tab,
    anchor: Pane,
    cx: &Context<StudioApp>,
) -> Option<Div> {
    let token = e.dock.moving.clone()?;
    let placement = e.layouts.tools[e.mode as usize];
    let mut pane: Pane = placement.tab_group(tab).into();
    if pane == Pane::Lower && !e.tool_row_visible(tab) {
        pane = Pane::Tool;
    }
    if pane == anchor {
        return None;
    }
    Some(div().absolute().inset_1().flex().flex_wrap().children(
        Edge::ALL.into_iter().enumerate().map(|(i, edge)| {
            let token = token.clone();
            div().id(("dock-split-target", anchor as usize * 4 + i))
                .relative().w(gpui::relative(0.5)).h(gpui::relative(0.5)).p_1()
                .children(mark(e, match (anchor, edge) {
                    (Pane::Context, Edge::Left) => "split-left-of-context",
                    _ => "split-other-pane-edge",
                }))
                .child(div().size_full().rounded_md().border_1().border_color(rgb(0x597dbb))
                    .bg(gpui::rgba(0x193150cc)).flex().items_center().justify_center()
                    .child(shell::label(format!("{} {}", edge.title(), anchor.title()))))
                .drag_over::<Drag>(|style, _, _, _| style.bg(gpui::rgba(0x2858c979)))
                .on_drop(cx.listener(move |app, drag: &Drag, w, cx| {
                    if !app.pane_focus(w).is_focused(w) || !drag.current(app, w)
                        || !app.editor.dock.moving.as_ref().is_some_and(|active| Arc::ptr_eq(active, &token))
                    {
                        return;
                    }
                    let editor = &mut app.editor;
                    editor.dock.moving = None;
                    let slot = &mut editor.layouts.tools[editor.mode as usize];
                    let tree = slot.topology.unwrap_or_else(|| splits::Topology::automatic(
                        *slot, editor.bottom, editor.dock.asset_column,
                    ));
                    if let Some(updated) = tree.move_pane(pane, anchor, edge) {
                        slot.topology = Some(updated);
                        editor.save_layout();
                    }
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                }))
        }),
    ))
}

pub(in crate::app::editor) fn overlay(
    e: &Editor,
    tab: Tab,
    wide: bool,
    cx: &Context<StudioApp>,
) -> Option<Div> {
    // The focus listener can schedule another paint between samples. Keep
    // only the drop rectangles emitted by this frame, including an empty set.
    #[cfg(debug_assertions)]
    if e.lab.is_some() && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("tool-drag") {
        e.lab_targets.borrow_mut().retain(|key, _| !key.starts_with("tool-edge-"));
    }
    let token = e.dock.moving.clone()?;
    let edge = |id: &'static str, title: &'static str, below: bool, leading: bool| {
        let token = token.clone();
        div()
            .id(id)
            .min_h_0()
            .flex_1()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(rgb(0x597dbb))
            .bg(gpui::rgba(0x19315022))
            .child(destination_label(title))
            .children(mark(e, id))
            .drag_over::<Drag>(|style, _, _, _| style.bg(gpui::rgba(0x2858c94d)).border_color(rgb(0x9cc1ff)))
            .on_drop(cx.listener(move |app, source: &Drag, w, cx| {
                if !app.pane_focus(w).is_focused(w) || !source.current(app, w)
                    || !app
                        .editor
                        .dock
                        .moving
                        .as_ref()
                        .is_some_and(|v| Arc::ptr_eq(v, &token))
                {
                    return;
                }
                let editor = &mut app.editor;
                editor.dock.moving = None;
                let slot = &mut editor.layouts.tools[editor.mode as usize];
                if let Some(tree) = slot.topology {
                    let pane: Pane = slot.tab_group(tab).into();
                    let edge = match (below, leading) {
                        (true, true) => Edge::Above,
                        (true, false) => Edge::Below,
                        (false, true) => Edge::Left,
                        (false, false) => Edge::Right,
                    };
                    if let Some(updated) = tree.move_pane(pane, Pane::Scene, edge) {
                        slot.topology = Some(updated);
                        editor.save_layout();
                    }
                } else if (slot.below, slot.leading) != (below, leading) {
                    slot.below = below;
                    slot.leading = leading;
                    editor.save_layout();
                }
                w.focus(&app.pane_focus(w), cx);
                cx.notify();
            }))
    };
    let mut middle = shell::row().items_stretch().flex_1().min_h_0().gap_1();
    if wide {
        middle = middle.child(edge("tool-edge-left", "← Left", false, true));
    }
    let placement = e.layouts.tools[e.mode as usize];
    let center = div()
        .id("tool-edge-center")
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_xs();
    #[cfg(debug_assertions)]
    let center = center.relative().children(mark(
        e,
        if placement.can_keep_tab(tab) {
            "tool-edge-center"
        } else if placement.has_tab(tab) {
            "tool-edge-kept"
        } else {
            "tool-edge-unavailable"
        },
    ));
    middle = if placement.can_keep_tab(tab) {
        let ticket = token.clone();
        middle.child(
            center
                .border_1()
                .border_color(rgb(0x597dbb))
                .bg(gpui::rgba(0x19315022))
                .child(destination_label("Keep as tab"))
                .drag_over::<Drag>(|style, _, _, _| {
                    style.bg(gpui::rgba(0x2858c94d)).border_color(rgb(0x9cc1ff))
                })
                .on_drop(cx.listener(move |app, source: &Drag, w, cx| {
                    if !app.pane_focus(w).is_focused(w) || !source.current(app, w)
                        || source.tab != tab
                        || !app
                            .editor
                            .dock
                            .moving
                            .as_ref()
                            .is_some_and(|v| Arc::ptr_eq(v, &ticket))
                    {
                        return;
                    }
                    let e = &mut app.editor;
                    e.dock.moving = None;
                    if e.layouts.tools[e.mode as usize].can_keep_tab(tab)
                        && e.layouts.tools[e.mode as usize].tabs.set(tab, true) {
                        e.save_layout();
                    }
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                })),
        )
    } else {
        middle.child(center.child(destination_label(if placement.has_tab(tab) {
            "Tab kept"
        } else if matches!(tab, Tab::Home | Tab::Lane(_)) {
            "Keep here"
        } else {
            "Six tabs open"
        })))
    };
    if wide {
        middle = middle.child(edge("tool-edge-right", "Right →", false, false));
    }
    Some(
        shell::col()
            .absolute()
            .inset_0()
            .occlude()
            .gap_1()
            .p_2()
            .bg(gpui::rgba(0x11172218))
            .child(edge("tool-edge-top", "↑ Above Scene", true, true))
            .child(middle)
            .child(edge("tool-edge-bottom", "↓ Below Scene", true, false))
            .when(!wide, |overlay| {
                overlay.child(
                    div()
                        .flex_none()
                        .text_center()
                        .text_xs()
                        .child(destination_label("Widen to dock left or right")),
                )
            }),
    )
}
