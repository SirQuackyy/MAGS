//! A panel is valid only for the exact selection that supplied its signature.
//! Poll responses carry only the first component page. Property and catalog
//! pages are requested explicitly. A late click cannot target a new panel.
use super::*;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, WARN},
    InputEvent, TextInput,
};
#[cfg(debug_assertions)]
mod check;
mod field;
mod reference;
mod ui;

#[derive(Default)]
pub(super) struct Components {
    pub(super) scroll: gpui::ScrollHandle,
    data: Value,
    catalog: Value,
    pending: bool,
    notice: String,
    confirm: Option<Value>,
    token: Option<Arc<()>>,
    origin: Value,
    stamp: Value,
    field: Option<field::Draft>,
    picker: ui::catalog::Picker,
    reveal_slot: std::rc::Rc<std::cell::Cell<Option<u64>>>,
}
fn identity(state: &Value) -> Value {
    if state["componentInspector"] != 1
        || state["selection"]["id"].as_str().is_none_or(str::is_empty)
    {
        return Value::Null;
    }
    json!([
        state["epoch"],
        state["selection"]["id"],
        state["selection"]["scene"],
        state["playing"]
    ])
}
impl Components {
    fn renew(&mut self) {
        self.reveal_slot.set(None);
        self.token = Some(Arc::new(()));
    }
    fn accepts(&self, ticket: &Option<Arc<()>>) -> bool {
        matches!((&self.token,ticket),(Some(a),Some(b)) if Arc::ptr_eq(a,b))
    }
    pub(super) fn field_open(&self) -> bool {
        self.field.is_some()
    }
    pub(super) fn update(&mut self, state: &Value, connected: bool) {
        let next = if connected {
            identity(state)
        } else {
            Value::Null
        };
        if next != self.origin {
            *self = Self {
                origin: next,
                ..Default::default()
            };
            if !self.origin.is_null() {
                self.renew();
            }
        }
        if self.pending || self.origin.is_null() {
            return;
        }
        let stamp = &state["inspectorStamp"];
        if let Some(reason) = state["inspectorError"].as_str() {
            self.notice = reason.to_owned();
            self.data = Value::Null;
            self.catalog = Value::Null;
            self.confirm = None;
            self.renew();
        } else if !stamp.is_null()
            && (self.data.is_null() || *stamp != self.stamp)
            && state["inspector"]["components"].is_array()
        {
            let stale = !self.data.is_null();
            self.data = state["inspector"].clone();
            self.stamp = stamp.clone();
            self.catalog = Value::Null;
            self.confirm = None;
            self.renew();
            if stale {
                self.notice = "Unity changed this object. The component list was refreshed.".into();
            }
        }
    }
    pub(super) fn receipt(&mut self, args: &Value, result: &Result<Value>) {
        self.pending = false;
        self.confirm = None;
        self.renew();
        let Ok(state) = result else {
            self.notice = if args["op"] == "read" && args.get("expectedSlots").is_some() {
                "The component list could not be verified. Refresh and search again.".into()
            } else {
                "Change or read not confirmed. Refresh before trying again.".into()
            };
            self.data = Value::Null;
            self.catalog = Value::Null;
            return;
        };
        if self.origin != identity(state) || state["selection"]["id"] != args["id"] {
            *self = Self::default();
            return;
        }
        if args["op"] == "catalog" && state["inspectorStamp"] != self.stamp {
            // The catalog snapshot is newer than the card that opened it.
            // Never relabel old property values with that fresh stamp.
            self.data = Value::Null;
            self.catalog = Value::Null;
            self.notice = "Unity changed this object. Refresh and search again.".into();
            return;
        }
        if args["op"] == "catalog" && self.dismissed_catalog() {
            return;
        }
        self.stamp = state["inspectorStamp"].clone();
        self.catalog = state["catalog"].clone();
        if args["op"] == "catalog"
            || (args["op"] == "read"
                && (self.data["detail"]["key"] != args["key"]
                    || self.data["browse"].is_object()
                    || args["browse"].is_object()))
        {
            self.scroll.scroll_to_top_of_item(1);
        }
        if args["op"] != "catalog" {
            self.data = state["inspector"].clone();
            if args["op"] == "read" && args["focusSlot"] == self.data["focusSlot"] {
                self.reveal_slot.set(args["focusSlot"].as_u64());
            }
        }
        self.notice = if let Some(reason) = state["inspectorError"].as_str() {
            reason.to_owned()
        } else if state["componentEdited"] == true {
            "Applied in Unity · Undo available".into()
        } else {
            String::new()
        };
    }
    fn prepare(&self, mut q: Value) -> Result<Value> {
        let action = q["op"].as_str().unwrap_or_default().to_owned();
        if matches!(action.as_str(), "read" | "catalog") {
            return Ok(q);
        }
        if action == "add" {
            let ty = q["type"].as_str().filter(|x| !x.is_empty());
            ensure!(
                ty.is_some()
                    && self.catalog["items"].as_array().is_some_and(|items| items
                        .iter()
                        .any(|i| i["type"].as_str() == ty && i["reason"] == "")),
                "Choose an available component from this page."
            );
            q["signature"] = self.catalog["signature"].clone();
            q["key"] = json!("");
        } else {
            ensure!(
                matches!(action.as_str(), "toggle" | "remove" | "set"),
                "Unsupported Inspector action."
            );
            let detail = &self.data["detail"];
            ensure!(
                q["key"]
                    .as_str()
                    .is_some_and(|k| !k.is_empty() && detail["key"] == k),
                "Component changed. Reopen it."
            );
            if action == "set" {
                ensure!(
                    q["path"].is_string()
                        && detail["properties"].as_array().is_some_and(|p| p
                            .iter()
                            .any(|v| v["path"] == q["path"] && v["editable"] == true)),
                    "Field changed. Refresh the component."
                );
            }
            q["signature"] = self.data["signature"].clone();
            q["propertyPage"] = detail["page"].clone();
        }
        ensure!(
            q["signature"].as_str().is_some_and(|s| !s.is_empty()),
            "Missing component revision. Refresh."
        );
        q["page"] = self.data["page"].as_u64().unwrap_or(0).into();
        Ok(q)
    }
}

impl StudioApp {
    pub(super) fn component_action(
        &mut self,
        ticket: &Option<Arc<()>>,
        mut q: Value,
        cx: &mut Context<Self>,
    ) {
        let op = q["op"].as_str().unwrap_or_default().to_owned();
        if op == "unity" {
            self.open_editor_project(cx);
            return;
        }
        let e = &mut self.editor;
        if !e.components.accepts(ticket) || identity(&e.state) != e.components.origin {
            return;
        }
        let c = &mut e.components;
        cx.notify();
        if op == "cancel" || op == "closeCatalog" {
            c.picker_request(cx.active_window(), &q);
            c.confirm = None;
            if op == "closeCatalog" {
                c.catalog = Value::Null;
            }
            c.renew();
            return;
        }
        if e.busy
            || !e.connected
            || !e.modern
            || e.drag.is_some()
            || c.pending
            || c.field.is_some()
            || e.save_unconfirmed
            || e.keyboard.is_some()
            || e.rename.is_some()
        {
            return;
        }
        if op == "confirm" {
            let Some(saved) = c.confirm.take() else {
                return;
            };
            q = saved;
        } else if c.confirm.is_some() {
            return;
        }
        if !matches!(
            q["op"].as_str(),
            Some("read" | "catalog" | "search" | "findAttached")
        ) && e.state["playing"] != false
        {
            c.notice = "Components are read-only in Play Mode.".into();
            return;
        }
        if op == "findReference" {
            e.find_component_reference(q);
            return;
        }
        if matches!(op.as_str(), "edit" | "search" | "findAttached") {
            self.edit_component_field(q, cx);
            return;
        }
        let request = match c.prepare(q) {
            Ok(v) => v,
            Err(err) => {
                c.notice = err.to_string();
                return;
            }
        };
        if matches!(op.as_str(), "catalog" | "add") {
            c.picker_request(cx.active_window(), &request);
        }
        if matches!(op.as_str(), "remove" | "add") {
            c.confirm = Some(request);
            c.renew();
            return;
        }
        c.notice.clear();
        c.renew();
        e.release();
        e.panel = Panel::Inspector;
        e.object("inspect", request);
        e.components.pending = e.busy;
        if !e.busy {
            e.components.notice = "Editor unavailable. Refresh before trying again.".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receipt_tokens_and_edits_are_bound_to_a_specific_component_and_property_page() {
        let mut state = json!({"epoch":"one","componentInspector":1,"playing":false,"selection":{"id":"twin-a","scene":"A"},
            "inspectorStamp":"s","inspector":{"signature":"first","page":2,"components":[],
            "detail":{"key":"f","page":3,"properties":[{"path":"x","editable":true},{"path":"y","editable":false}]}}});
        let mut c = Components::default();
        c.update(&state, true);
        let first = c.token.clone();
        let edit = |key: &str, path: &str| json!({"op":"set","key":key,"path":path,"value":2});
        let q = c.prepare(edit("f", "x")).unwrap();
        assert_eq!(q["signature"], "first");
        assert_eq!(q["propertyPage"], 3);
        assert!(c.prepare(edit("g", "x")).is_err());
        assert!(c.prepare(edit("f", "y")).is_err());
        c.update(&state, true);
        assert!(c.accepts(&first));
        state["selection"]["id"] = json!("twin-b");
        state["inspector"] = Value::Null;
        c.update(&state, true);
        assert!(!c.accepts(&first));
        assert!(c.data.is_null());
        assert!(c.prepare(edit("f", "x")).is_err());
    }
    #[test]
    fn add_requires_the_reviewed_catalog_page_and_a_fresh_confirmation() {
        let mut c = Components::default();
        c.catalog = json!({"signature":"s","items":[{"type":"enabled","reason":""},{"type":"blocked","reason":"Needs Rigidbody."}]});
        c.renew();
        let first = c.token.clone();
        assert!(c.prepare(json!({"op":"add","type":"blocked"})).is_err());
        assert!(c.prepare(json!({"op":"add","type":"gone"})).is_err());
        let q = c.prepare(json!({"op":"add","type":"enabled"})).unwrap();
        assert_eq!(q["signature"], "s");
        c.confirm = Some(q);
        c.renew();
        assert!(!c.accepts(&first));
        c.update(
            &json!({"componentInspector":1,"selection":{"id":"next"}}),
            true,
        );
        assert!(c.confirm.is_none());
    }
    #[test]
    fn catalog_change_does_not_adopt_new_stamp_for_an_old_expanded_card() {
        let mut state = json!({"componentInspector":1,"epoch":"one","playing":false,
            "selection":{"id":"go","scene":"A"},"inspectorStamp":"before",
            "inspector":{"signature":"old","components":[],"detail":{"key":"m"}}});
        let mut c = Components::default();
        c.update(&state, true);
        let old = c.token.clone();
        state["inspectorStamp"] = json!("after");
        state["catalog"] = json!({"items":[],"signature":"new"});
        c.receipt(&json!({"op":"catalog","id":"go"}), &Ok(state.clone()));
        assert!(!c.accepts(&old));
        assert!(c.catalog.is_null() && c.data.is_null() && c.confirm.is_none());
        state["inspector"] = json!({"signature":"updated","components":[]});
        c.update(&state, true);
        assert_eq!(c.data["signature"], "updated");
        assert_eq!(c.stamp, "after");
    }
}
