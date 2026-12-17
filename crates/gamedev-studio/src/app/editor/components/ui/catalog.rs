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
    prerequisite: Option<Prerequisite>,
}

// A link can only request a fresh catalog page. The disabled source item
// remains disabled and the user must explicitly review and add each type.
pub(super) fn find_required(item: &Value) -> Option<Value> {
    let target = item["prerequisite"].as_str()?;
    let (name, assembly) = target.split_once(',')?;
    if pair::audio_base(&item["prerequisite"])
        || item.get("audioPair").is_some()
        || item.get("particlePair").is_some()
        || text(item, "reason").is_empty()
        || text(item, "type").is_empty()
        || text(item, "name").is_empty()
        || target == item["type"]
        || target.encode_utf16().count() > 1024
        || target.chars().any(char::is_control)
        || assembly.split(',').next()?.trim().is_empty()
        || name.is_empty()
        || name.encode_utf16().count() > 96
        || !name
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '+'))
    {
        return None;
    }
    Some(json!({"op":"catalog","query":name,"page":0}))
}

struct Prerequisite {
    signature: String,
    target: String,
    previous: Value,
}

impl Prerequisite {
    fn from_page(catalog: &Value, request: &Value) -> Option<Self> {
        let row = rows(catalog)
            .iter()
            .find(|v| find_required(v).as_ref() == Some(request))?;
        let query = catalog["query"].as_str()?;
        let page = catalog["page"].as_u64()?;
        if query.encode_utf16().count() > 96
            || page >= catalog["pages"].as_u64()?
            || catalog["query"] == request["query"]
        {
            return None;
        }
        Some(Self {
            signature: catalog["signature"]
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_string(),
            target: row["prerequisite"].as_str()?.to_string(),
            previous: json!({"op":"catalog","query":query,"page":page}),
        })
    }

    fn previous(&self, catalog: &Value) -> Option<Value> {
        let first = rows(catalog).first()?;
        (catalog["signature"] == self.signature
            && catalog["page"] == 0
            && catalog["query"] == self.target.split_once(',')?.0
            && first["type"] == self.target)
            .then(|| self.previous.clone())
    }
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
                self.picker.prerequisite = Prerequisite::from_page(&self.catalog, action);
                self.picker.dismissed_read = false;
                Spot::Row(0)
            }
            "add" | ui_child::OP | pair::URP | pair::AUDIO | pair::PARTICLES => Spot::Review,
            "cancel" => {
                let Some(add) = self.confirm.as_ref().filter(|c| c["op"] == "add" || scoped_offer(c)) else {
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

    pub(super) fn previous_catalog(&self) -> Option<Value> {
        self.picker.prerequisite.as_ref()?.previous(&self.catalog)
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
            if let Some(review) = offered(catalog, item) {
                Request(review)
            } else if let Some(read) = find_required(item) {
                Request(read)
            } else if !pair::ordinary(item)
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
            Spot::Review if c.confirm.as_ref().is_some_and(|q| q["op"] == "add" || scoped_offer(q)) => Spot::Review,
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
                let c = &s.editor.components;
                let action = if ev.keystroke.key == "backspace" && spot != Spot::Review {
                    c.previous_catalog().map(Action::Request)
                } else {
                    navigate(spot, &ev.keystroke.key, &c.catalog)
                };
                let Some(action) = action else {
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
                            && q["query"] == s.editor.components.catalog["query"]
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

    fn blocked_catalog() -> Value {
        json!({"page":2,"pages":3,"query":"Joint","signature":"current","items":[{
            "type":"UnityEngine.FixedJoint, UnityEngine.PhysicsModule","name":"Fixed Joint",
            "reason":"Add Rigidbody first.","prerequisite":"UnityEngine.Rigidbody, UnityEngine.PhysicsModule"
        }]})
    }

    #[test]
    fn particle_keyboard_review_can_cancel_but_never_add_an_unpaired_system() {
        let system = "UnityEngine.ParticleSystem, UnityEngine.ParticleSystemModule";
        let renderer = "UnityEngine.ParticleSystemRenderer, UnityEngine.ParticleSystemModule";
        let mut data = json!({"page":0,"pages":1,"query":"Particle","signature":"a".repeat(64),
            "sceneSet":"b".repeat(32),"treeRevision":5,"items":[{
                "name":"Particle System Renderer","type":renderer,"reason":"Use both.",
                "particlePair":{"version":1,"owner":"parent","ownerName":"Board","scene":"Assets/Board.unity",
                    "primary":renderer,"extra":system,"count":2,"playOnAwake":false,"loop":false}}]});
        let q = offered(&data, &data["items"][0]).unwrap();
        assert_eq!(navigate(Row(0), "enter", &data), Some(Request(q.clone())));
        assert_eq!(navigate(Review, "enter", &data), Some(Stay));
        assert_eq!(
            navigate(Review, "escape", &data),
            Some(Request(json!({"op":"cancel"})))
        );
        let mut c = Components {
            catalog: data.clone(),
            ..Default::default()
        };
        c.origin = json!(["u", "parent", "Assets/Board.unity", false]);
        c.data = json!({"count":2});
        assert_eq!(c.confirmed(q.clone()).unwrap(), q);
        c.catalog["items"][0]["particlePair"]["loop"] = json!(true);
        assert!(c.confirmed(q).is_err());
        assert_eq!(navigate(Row(0), "enter", &c.catalog), Some(Stay));
        data["items"][0]
            .as_object_mut()
            .unwrap()
            .remove("particlePair");
        assert_eq!(navigate(Row(0), "enter", &data), Some(Stay));
        data["items"][0]["reason"] = json!("");
        assert_eq!(navigate(Row(0), "enter", &data), Some(Stay));
    }

    #[test]
    fn audio_pair_is_reviewed_by_keyboard_and_old_peers_cannot_add_a_bare_audio_behaviour() {
        let ty = "UnityEngine.AudioEchoFilter, UnityEngine.AudioModule";
        let endpoint = "UnityEngine.AudioSource, UnityEngine.AudioModule";
        let base = "UnityEngine.AudioBehaviour, UnityEngine.AudioModule";
        let mut data = json!({"page":0,"pages":1,"query":"Echo","signature":"a".repeat(64),
            "sceneSet":"b".repeat(32),"treeRevision":5,"items":[{
                "name":"Audio Echo Filter","type":ty,"reason":"Needs audio.",
                "audioPair":{"version":1,"owner":"parent","ownerName":"Board","scene":"Assets/Board.unity",
                    "primary":ty,"extra":endpoint,"count":2,"playOnAwake":false,"clipAssigned":false}}]});
        let q = offered(&data, &data["items"][0]).unwrap();
        assert_eq!(navigate(Row(0), "enter", &data), Some(Request(q.clone())));
        assert_eq!(navigate(Review, "enter", &data), Some(Stay));
        assert_eq!(navigate(Review, "escape",&data),Some(Request(json!({"op":"cancel"}))));
        let mut c = Components {
            origin:json!(["unity","parent","Assets/Board.unity",false]),
            data:json!({"count":2}), catalog:data.clone(), ..Default::default()
        };
        assert_eq!(c.confirmed(q.clone()).unwrap(),q);
        assert!(c.prepare(json!({"op":"add","type":ty,"label":"Audio Echo Filter"})).is_err());
        c.catalog["items"][0]["audioPair"]["playOnAwake"]=json!(true);
        assert!(c.confirmed(q.clone()).is_err());
        assert!(review_target(&q,&c.data,&c.catalog).is_none());
        data["items"][0]=json!({"name":"Audio Echo Filter","type":ty,"reason":"Add AudioBehaviour first.","prerequisite":base});
        assert_eq!(navigate(Row(0),"enter",&data),Some(Stay));
        data["items"][0]=json!({"name":"Audio Behaviour","type":base,"reason":""});
        c.catalog=data.clone();
        assert_eq!(navigate(Row(0),"enter",&data),Some(Stay));
        assert!(c.prepare(json!({"op":"add","type":base,"label":"Audio Behaviour"})).is_err());
        data["items"][0]=json!({"name":"Audio Echo Filter","type":ty,"reason":""});
        assert_eq!(navigate(Row(0),"enter",&data),
            Some(Request(json!({"op":"add","type":ty,"label":"Audio Echo Filter"}))));
    }

    #[test]
    fn paired_urp_offer_opens_a_review_only_and_never_becomes_an_ordinary_add() {
        let ty = "UnityEngine.Camera, UnityEngine.CoreModule";
        let extra = "UnityEngine.Rendering.Universal.UniversalAdditionalCameraData, Unity.RenderPipelines.Universal.Runtime";
        let mut data = json!({"page":0,"pages":1,"query":"Camera","signature":"a".repeat(64),
            "sceneSet":"b".repeat(32),"treeRevision":5,"items":[{
                "name":"Camera","type":ty,"reason":"Requires URP.",
                "urpPair":{"version":1,"owner":"parent","ownerName":"Board","scene":"Assets/Board.unity",
                    "primary":ty,"extra":extra,"count":2,"pipeline":"c".repeat(32),"pipelineName":"Pier"}}]});
        let q = offered(&data, &data["items"][0]).unwrap();
        assert_eq!(navigate(Row(0), "enter", &data), Some(Request(q.clone())));
        assert_eq!(navigate(Review, "enter", &data), Some(Stay));
        assert_eq!(navigate(Review, "space", &data), Some(Stay));
        assert_eq!(navigate(Review, "escape", &data), Some(Request(json!({"op":"cancel"}))));
        let mut c = Components {
            origin:json!(["unity","parent","Assets/Board.unity",false]),
            data:json!({"count":2}), catalog:data.clone(), ..Default::default()
        };
        assert_eq!(c.confirmed(q.clone()).unwrap(),q);
        assert!(c.prepare(json!({"op":"add","type":ty,"label":"Camera"})).is_err());
        c.data["count"] = json!(3);
        assert!(c.confirmed(q.clone()).is_err());
        c.data["count"] = json!(2);
        c.catalog["items"][0]["urpPair"]["pipeline"] = json!("f".repeat(32));
        assert!(c.confirmed(q.clone()).is_err());
        assert!(review_target(&q,&c.data,&c.catalog).is_none());
        data["items"][0].as_object_mut().unwrap().remove("urpPair");
        assert_eq!(navigate(Row(0), "enter", &data), Some(Stay));
    }

    #[test]
    fn ui_child_enter_opens_only_an_exact_review_and_escape_dismisses_it() {
        let ty = "UnityEngine.Canvas, UnityEngine.UIModule";
        let mut data = json!({"page":0,"pages":1,"query":"Canvas","signature":"a".repeat(64),
            "sceneSet":"b".repeat(32),"treeRevision":5,"items":[{
                "name":"Canvas","type":ty,"reason":"Needs a RectTransform.",
                "uiChild":{"version":1,"parent":"parent","parentName":"Board","scene":"Assets/Board.unity",
                    "name":"UI Element","layer":5,"count":0,"transform":"c".repeat(64),"forType":ty}}]});
        let q = ui_child::request(&data, &data["items"][0]).unwrap();
        assert_eq!(navigate(Row(0), "enter", &data), Some(Request(q.clone())));
        assert_eq!(navigate(Review, "enter", &data), Some(Stay));
        assert_eq!(navigate(Review, "space", &data), Some(Stay));
        assert_eq!(navigate(Review, "escape", &data), Some(Request(json!({"op":"cancel"}))));
        let mut c = Components { origin:json!(["unity","parent","Assets/Board.unity",false]),
            catalog:data.clone(), ..Default::default() };
        assert_eq!(c.prepare(q.clone()).unwrap(),q);
        assert_eq!(c.confirmed(q.clone()).unwrap(),q);
        assert!(c.prepare(json!({"op":"add","type":ty,"label":"Canvas"})).is_err());
        c.catalog["items"][0]["uiChild"]["layer"] = json!(6);
        assert!(c.confirmed(q.clone()).is_err());
        assert!(review_target(&q,&c.data,&c.catalog).is_none());
        data["items"][0].as_object_mut().unwrap().remove("uiChild");
        assert_eq!(navigate(Row(0), "enter", &data), Some(Stay));
    }

    #[test]
    fn prerequisite_opens_only_a_fresh_catalog_and_back_rechecks_the_exact_mapping() {
        let data = blocked_catalog();
        let request = json!({"op":"catalog","query":"UnityEngine.Rigidbody","page":0});
        assert_eq!(find_required(&data["items"][0]), Some(request.clone()));
        assert_eq!(
            navigate(Row(0), "enter", &data),
            Some(Request(request.clone()))
        );
        let trail = Prerequisite::from_page(&data, &request).unwrap();
        let target = json!({"page":0, "pages":1, "signature":"current", "query":"UnityEngine.Rigidbody",
            "items":[{"type":"UnityEngine.Rigidbody, UnityEngine.PhysicsModule",
                "name":"Rigidbody","reason":""}]});
        assert_eq!(
            trail.previous(&target),
            Some(json!({"op":"catalog","query":"Joint","page":2}))
        );
        for (path, value) in [
            ("/query", json!("UnityEngine.Rigidbody2D")),
            ("/page", json!(1)),
            ("/items/0/type", json!("UnityEngine.Rigidbody, OtherModule")),
            ("/signature", json!("changed")),
            ("/items", json!([])),
        ] {
            let mut stale = target.clone();
            *stale.pointer_mut(path).unwrap() = value;
            assert!(trail.previous(&stale).is_none(), "{path}");
        }
        assert_eq!(navigate(Review, "enter", &target), Some(Stay));
    }

    #[test]
    fn blocked_rows_never_infer_a_dependency_from_the_displayed_reason() {
        let mut data = blocked_catalog();
        let source = data["items"][0]["type"].clone();
        for malformed in [
            Value::Null,
            source,
            json!("UnityEngine.Rigidbody"),
            json!("UnityEngine.Rigidbody,  "),
            json!("Unsafe\nCommand, A"),
            json!("Wrong Name, Assembly"),
            json!(format!("{}, Assembly", "x".repeat(97))),
            json!({"op":"add"}),
        ] {
            data["items"][0]["prerequisite"] = malformed;
            assert!(find_required(&data["items"][0]).is_none());
            assert_eq!(navigate(Row(0), "enter", &data), Some(Stay));
        }
        let mut row = blocked_catalog()["items"][0].clone();
        row["reason"] = json!("");
        assert!(find_required(&row).is_none());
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
