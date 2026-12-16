//! Picker navigation belongs to actual GPUI focus nodes in the Inspector.
//! The catalog handles keys only while one of those nodes owns focus.
use super::*;
use gpui::{AnyWindowHandle, FocusHandle};
use std::cell::{Cell, OnceCell};
use std::rc::Rc;

const PAGE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::editor::components) enum Spot {
    Search,
    Row(usize),
    Review,
}

#[derive(Default)]
pub(in crate::app::editor::components) struct Picker {
    search: OnceCell<FocusHandle>,
    rows: [OnceCell<FocusHandle>; PAGE],
    review: OnceCell<FocusHandle>,
    landing: Option<(AnyWindowHandle, Spot)>,
    reveal: Rc<Cell<Option<Spot>>>,
    dismissed_read: bool,
}

impl Picker {
    fn control(&self, spot: Spot) -> &OnceCell<FocusHandle> {
        match spot {
            Spot::Search => &self.search,
            Spot::Row(i) => &self.rows[i],
            Spot::Review => &self.review,
        }
    }

    #[cfg(debug_assertions)]
    pub(in crate::app::editor::components) fn mounted(&self, spot: Spot) -> Option<FocusHandle> {
        self.control(spot).get().cloned()
    }

    fn handle(&self, spot: Spot, cx: &gpui::App) -> FocusHandle {
        self.control(spot)
            .get_or_init(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn focus(&self, spot: Spot, w: &mut Window, cx: &mut gpui::App) {
        self.reveal.set(Some(spot));
        w.focus(&self.handle(spot, cx), cx);
    }
}

pub(super) fn rows(catalog: &Value) -> &[Value] {
    catalog["items"]
        .as_array()
        .map(Vec::as_slice)
        .filter(|a| a.len() <= PAGE)
        .unwrap_or_default()
}

impl Components {
    // The window that asked for a page may have lost focus before the reply.
    // Carry a one-shot intent, not a global keyboard mode.
    pub(in crate::app::editor::components) fn picker_request(
        &mut self,
        w: Option<AnyWindowHandle>,
        action: &Value,
    ) {
        let spot = match text(action, "op") {
            "catalog" => {
                self.picker.dismissed_read = false;
                Spot::Row(0)
            }
            "add" => Spot::Review,
            "cancel" => {
                let Some(add) = self.confirm.as_ref().filter(|c| c["op"] == "add") else {
                    return;
                };
                let Some(i) = rows(&self.catalog)
                    .iter()
                    .position(|v| v["type"] == add["type"])
                else {
                    return;
                };
                Spot::Row(i)
            }
            "closeCatalog" => {
                self.picker = Picker {
                    dismissed_read: self.pending,
                    ..Picker::default()
                };
                return;
            }
            _ => return,
        };
        self.picker.landing = w.map(|owner| (owner, spot));
    }

    pub(in crate::app::editor::components) fn retire_picker(&mut self, window: AnyWindowHandle) {
        if self
            .picker
            .landing
            .is_some_and(|(owner, _)| owner == window)
        {
            self.picker.landing = None;
        }
    }

    pub(in crate::app::editor::components) fn dismissed_catalog(&mut self) -> bool {
        std::mem::take(&mut self.picker.dismissed_read)
    }

    pub(in crate::app::editor::components) fn picker_return(
        &self,
        cx: &gpui::App,
    ) -> Option<FocusHandle> {
        (!self.catalog.is_null() && self.confirm.is_none())
            .then(|| self.picker.handle(Spot::Search, cx))
    }
}

#[derive(Debug, PartialEq)]
enum Action {
    Move(Spot),
    Request(Value),
    Stay,
}

fn navigate(spot: Spot, key: &str, catalog: &Value) -> Option<Action> {
    use Action::*;
    use Spot::*;
    let items = rows(catalog);
    let n = items.len();
    let previous = || catalog["page"].as_u64()?.checked_sub(1);
    let next = || {
        let page = catalog["page"].as_u64()?.checked_add(1)?;
        (page < catalog["pages"].as_u64()?).then_some(page)
    };
    let page = |p: Option<u64>| match p {
        Some(p) => Request(json!({"op":"catalog","query":catalog["query"],"page":p})),
        None => Stay,
    };
    Some(match (spot, key) {
        (Review, "escape") => Request(json!({"op":"cancel"})),
        (Review, "enter" | "space") => Stay, // Confirm stays pointer-explicit.
        (Review, _) => return None,
        (_, "escape") if !catalog.is_null() => Request(json!({"op":"closeCatalog"})),
        (Search, "enter" | "space") | (_, "/") => Request(json!({"op":"search"})),
        (Search, "down") if n > 0 => Move(Row(0)),
        (Row(i), _) if i >= n => Stay,
        (Row(i), "enter") => {
            let item = &items[i];
            if item["reason"] != ""
                || text(item, "type").is_empty()
                || text(item, "name").is_empty()
            {
                Stay
            } else {
                Request(json!({"op":"add","type":item["type"],"label":item["name"]}))
            }
        }
        (Row(0), "up") if previous().is_none() => Move(Search),
        (Row(0), "up") | (Row(_), "pageup" | "left") => page(previous()),
        (Row(i), "up") => Move(Row(i - 1)),
        (Row(i), "down") if i + 1 < n => Move(Row(i + 1)),
        (Row(_), "down" | "pagedown" | "right") => page(next()),
        (Row(_), "home") => Move(Row(0)),
        (Row(_), "end") => Move(Row(n - 1)),
        _ => return None,
    })
}

impl StudioApp {
    fn owns_picker(&self, w: &Window, cx: &gpui::App) -> bool {
        w.is_window_active()
            && self.active_inspector_window(cx) == Some(w.window_handle())
            && self.editor_visible()
            && self.editor_unobstructed()
            && !self.editor.capture
            && self.editor.drag.is_none()
            && self.editor.camera_drag.is_none()
    }

    pub(in crate::app::editor::components) fn land_picker(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let c = &self.editor.components;
        let Some((owner, spot)) = c.picker.landing else {
            return;
        };
        if owner != w.window_handle() {
            return;
        }
        if !self.owns_picker(w, cx)
            || self.editor.panel != Panel::Inspector
            || !c.pending && !self.pane_focus(w).is_focused(w)
        {
            self.editor.components.picker.landing = None;
            return;
        }
        if c.pending {
            return;
        }
        let c = &mut self.editor.components;
        c.picker.landing = None;
        if c.catalog.is_null() {
            return;
        }
        let target = match spot {
            Spot::Review if c.confirm.as_ref().is_some_and(|q| q["op"] == "add") => Spot::Review,
            Spot::Row(i) if c.confirm.is_none() => {
                let n = rows(&c.catalog).len();
                if n == 0 {
                    Spot::Search
                } else {
                    Spot::Row(i.min(n - 1))
                }
            }
            _ => return,
        };
        c.picker.focus(target, w, cx);
    }
}

impl Cards<'_> {
    pub(super) fn picker_control(
        &self,
        row: Stateful<Div>,
        spot: Spot,
        cx: &mut Context<StudioApp>,
    ) -> Stateful<Div> {
        let c = &self.app.editor.components;
        let focus = c.picker.handle(spot, cx);
        let owner = focus.clone();
        let token = c.token.clone();
        let row = row
            .track_focus(&focus)
            .focus(|d| d.bg(rgb(SELECTED)).border_1().border_color(rgb(ACCENT)))
            .on_key_down(cx.listener(move |s, ev: &KeyDownEvent, w, cx| {
                if !owner.is_focused(w)
                    || !s.owns_picker(w, cx)
                    || !s.editor.components.accepts(&token)
                    || ev.keystroke.modifiers != Default::default()
                    || ev.prefer_character_input
                {
                    return;
                }
                let Some(action) = navigate(spot, &ev.keystroke.key, &s.editor.components.catalog)
                else {
                    return;
                };
                // Prevent a second activation by GPUI's key-up-to-click mapping.
                w.prevent_default();
                cx.stop_propagation();
                if ev.is_held || (s.editor.components.pending && ev.keystroke.key != "escape") {
                    return;
                }
                if available(&s.editor).is_some() && ev.keystroke.key != "escape" {
                    return;
                }
                match action {
                    Action::Move(target) => s.editor.components.picker.focus(target, w, cx),
                    Action::Request(q) => {
                        w.focus(&s.pane_focus(w), cx);
                        s.editor.dock.select_scene();
                        s.editor.panel = Panel::Inspector;
                        let previous = q["op"] == "catalog"
                            && q["page"].as_u64() < s.editor.components.catalog["page"].as_u64();
                        s.component_action(&token, q, cx);
                        if previous && s.editor.components.pending {
                            s.editor.components.picker.landing =
                                Some((w.window_handle(), Spot::Row(PAGE - 1)));
                        }
                    }
                    Action::Stay => {}
                }
            }));
        let row = if let Spot::Row(_) = spot {
            let ticket = c.token.clone();
            row.cursor_pointer()
                .hover(|d| d.bg(rgb(0x334462)))
                .on_click(cx.listener(move |s, ev, w, cx| {
                    if matches!(ev, gpui::ClickEvent::Keyboard(_))
                        || !s.owns_picker(w, cx)
                        || !s.editor.components.accepts(&ticket)
                        || s.editor.components.pending
                    {
                        return;
                    }
                    s.editor.panel = Panel::Inspector;
                    s.editor.components.picker.focus(spot, w, cx);
                    cx.notify();
                }))
        } else {
            row
        };
        let scroll = c.scroll.clone();
        let reveal = c.picker.reveal.clone();
        // Reveal once at the final row geometry. Free scrolling afterwards
        // must not pull users back to the highlighted row.
        row.relative().child(
            canvas(
                move |bounds, w, _| {
                    if reveal.get() != Some(spot) || !focus.is_focused(w) {
                        return;
                    }
                    reveal.set(None);
                    let view = scroll.bounds();
                    let dy = if bounds.top() < view.top() {
                        view.top() - bounds.top()
                    } else if bounds.bottom() > view.bottom() {
                        view.bottom() - bounds.bottom()
                    } else {
                        return;
                    };
                    let before = scroll.offset();
                    w.on_next_frame(move |w, _| {
                        if w.is_window_active() && focus.is_focused(w) && before == scroll.offset()
                        {
                            scroll.set_offset(point(before.x, before.y + dy));
                            w.refresh();
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Action::{Move, Request, Stay};
    use super::*;
    use Spot::*;

    fn catalog() -> Value {
        json!({"query":"Bell","page":0,"pages":2,"items":[
            {"type":"Bell, First","name":"Bell","reason":"Already attached"},
            {"type":"Bell, Second","name":"Bell","reason":""}]})
    }

    #[test]
    fn component_picker_moves_between_rows_and_requests_only_adjacent_valid_pages() {
        let mut data = catalog();
        assert_eq!(navigate(Search, "down", &data), Some(Move(Row(0))));
        assert_eq!(navigate(Row(0), "up", &data), Some(Move(Search)));
        assert_eq!(navigate(Row(0), "down", &data), Some(Move(Row(1))));
        assert_eq!(
            navigate(Row(1), "down", &data),
            Some(Request(json!({"op":"catalog","query":"Bell","page":1})))
        );
        data["page"] = json!(1);
        assert_eq!(
            navigate(Row(0), "up", &data),
            Some(Request(json!({"op":"catalog","query":"Bell","page":0})))
        );
        assert_eq!(navigate(Row(1), "down", &data), Some(Stay));
        assert_eq!(
            navigate(Row(1), "/", &data),
            Some(Request(json!({"op":"search"})))
        );
        assert!(navigate(Row(1), "tab", &data).is_none());
        assert!(navigate(Row(1), "z", &data).is_none());
    }

    #[test]
    fn component_picker_never_confirms_by_key_or_guesses_a_selection() {
        let mut data = catalog();
        assert_eq!(navigate(Row(0), "enter", &data), Some(Stay));
        assert_eq!(
            navigate(Row(1), "enter", &data),
            Some(Request(
                json!({"op":"add","type":"Bell, Second","label":"Bell"})
            ))
        );
        for key in ["enter", "space"] {
            assert_eq!(navigate(Review, key, &data), Some(Stay));
        }
        assert_eq!(
            navigate(Review, "escape", &data),
            Some(Request(json!({"op":"cancel"})))
        );
        assert_eq!(
            navigate(Row(1), "escape", &data),
            Some(Request(json!({"op":"closeCatalog"})))
        );
        data["items"] = json!([]);
        assert_eq!(navigate(Row(1), "enter", &data), Some(Stay));
        assert_eq!(
            navigate(Search, "enter", &data),
            Some(Request(json!({"op":"search"})))
        );
        data["items"] = json!(vec![Value::Null; PAGE + 1]);
        assert!(rows(&data).is_empty());
    }

    #[test]
    fn component_picker_dismissed_page_cannot_reopen_over_another_panel() {
        let mut c = Components::default();
        let state = json!({"epoch":"s","selection":{"id":"bell","scene":"pier"},"playing":false,
            "componentInspector":1,"inspectorStamp":"v","catalog":catalog()});
        c.update(&state, true);
        c.stamp = json!("v");
        c.pending = true;
        c.picker_request(None, &json!({"op":"closeCatalog"}));
        let args = json!({"op":"catalog","id":"bell"});
        c.receipt(&args, &Ok(state.clone()));
        assert!(c.catalog.is_null() && !c.pending);
        c.picker_request(None, &args);
        c.receipt(&args, &Ok(state));
        assert_eq!(c.catalog, catalog());
    }
}
