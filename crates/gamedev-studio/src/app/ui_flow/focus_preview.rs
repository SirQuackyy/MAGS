use super::{Screen, StudioApp, GRID_H, GRID_W};
use crate::widgets::{button, theme::*};
use gpui::{
    div, prelude::*, px, relative, rgb, Context, Div, FocusHandle, KeyDownEvent, MouseButton,
    SharedString,
};
use studio_core::ui_flow::nav::{self, NavDir};

pub(super) struct FocusPreview {
    handle: FocusHandle,
    current: Option<String>,
}

impl FocusPreview {
    pub(super) fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            handle: cx.focus_handle().tab_stop(true),
            current: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.current = None;
    }

    fn index(&self, elements: &[&studio_core::ui_flow::Element]) -> Option<usize> {
        self.current
            .as_deref()
            .and_then(|id| elements.iter().position(|element| element.id == id))
            .or_else(|| nav::default_focus(elements))
    }
}

impl StudioApp {
    fn ui_flow_move_preview_focus(&mut self, direction: NavDir, cx: &mut Context<Self>) {
        let Some(screen) = self.ui_flow.selected_screen() else {
            return;
        };
        let elements = nav::focusables(screen);
        let Some(current) = self.ui_flow.focus_preview.index(&elements) else {
            return;
        };
        if let Some(next) = nav::next(&elements, current, direction) {
            self.ui_flow.focus_preview.current = Some(elements[next].id.clone());
            cx.notify();
        }
    }

    pub(super) fn ui_flow_focus_preview(&self, screen: &Screen, cx: &mut Context<Self>) -> Div {
        let panel = self.nav.sections.panel("Focus preview");
        let state = &self.ui_flow.focus_preview;
        let elements = nav::focusables(screen);
        let Some(current) = state.index(&elements) else {
            return panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("This screen has no focusable controls."),
            );
        };
        let element = elements[current];
        let mut directions = div().flex().flex_wrap().gap_1();
        for (index, (direction, label)) in [
            (NavDir::Up, "Up"),
            (NavDir::Down, "Down"),
            (NavDir::Left, "Left"),
            (NavDir::Right, "Right"),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(next) = nav::next(&elements, current, direction) {
                directions = directions.child(
                    button(
                        ("uf-nav-direction", index as u64),
                        format!("{label} · {}", elements[next].id),
                        ACCENT,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.ui_flow_move_preview_focus(direction, cx)
                    })),
                );
            } else {
                directions = directions.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{label} · no target")),
                );
            }
        }
        let handle = state.handle.clone();
        let map = div()
            .id("uf-focus-map")
            .track_focus(&state.handle)
            .focus(|style| style.border_color(rgb(ACCENT)))
            .relative()
            .overflow_hidden()
            .w_full()
            .h(px(124.))
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL2))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&handle, cx)
            })
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                if !app.ui_flow.focus_preview.handle.is_focused(window)
                    || event.keystroke.modifiers != Default::default()
                    || event.prefer_character_input
                    || window.pending_input().is_some()
                {
                    return;
                }
                let direction = match event.keystroke.key.as_str() {
                    "up" => NavDir::Up,
                    "down" => NavDir::Down,
                    "left" => NavDir::Left,
                    "right" => NavDir::Right,
                    _ => return,
                };
                cx.stop_propagation();
                app.ui_flow_move_preview_focus(direction, cx);
            }))
            .children(
                elements
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != current)
                    .map(|(_, e)| control_rect(e, false)),
            )
            .child(control_rect(element, true));
        panel
            .child(
                div()
                    .flex()
                    .gap_1()
                    .flex_wrap()
                    .items_center()
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "Focus · {} ({})",
                        if element.text.is_empty() { element.id.as_str() } else { element.text.as_str() },
                        element.id,
                    )))
                    .child(
                        button("uf-focus-reset", "Reset focus", MUTED)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.ui_flow.focus_preview.reset();
                                cx.notify();
                            })),
                    ),
            )
            .child(map)
            .child(directions)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Focus the map to try the arrow keys. This previews the generated router without activating controls."),
            )
    }
}

fn control_rect(element: &studio_core::ui_flow::Element, current: bool) -> Div {
    let [x, y, w, h] = element.rect;
    div()
        .absolute()
        .left(relative(f32::from(x) / f32::from(GRID_W)))
        .top(relative(f32::from(y) / f32::from(GRID_H)))
        .w(relative(f32::from(w) / f32::from(GRID_W)))
        .h(relative(f32::from(h) / f32::from(GRID_H)))
        .bg(rgb(if current { ACCENT } else { PANEL }))
        .rounded_sm()
        .border_1()
        .border_color(rgb(if current { TEXT } else { MUTED }))
        .overflow_hidden()
        .px_1()
        .text_xs()
        .text_color(rgb(TEXT))
        .child(SharedString::from(element.id.clone()))
}
