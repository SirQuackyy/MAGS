//! A panel is valid only for the exact selection that supplied its signature.
//! Poll responses carry only the first component page. Property and catalog
//! pages are requested explicitly. A late click cannot target a new panel.
use super::*;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, WARN},
    InputEvent, TextInput,
};
mod added;
#[cfg(debug_assertions)]
mod check;
#[cfg(debug_assertions)]
pub(super) use check::drain::Owner as LabDrain;
mod choices;
mod color;
mod element;
mod field;
mod field_find;
mod flags;
mod handoff;
mod layers;
mod nested;
mod reference;
mod render_mask;
mod reply;
mod rotation;
mod runtime;
pub(super) mod scrub;
mod toggle;
mod ui;
mod ui_child;
mod pair;

fn scoped_offer(q: &Value) -> bool {
    matches!(q["op"].as_str(), Some(pair::URP | pair::AUDIO | pair::PARTICLES | ui_child::OP))
}

fn offered(catalog: &Value, item: &Value) -> Option<Value> {
    pair::request(catalog, item).or_else(|| ui_child::request(catalog, item))
}

fn owns_offer(state: &Value, q: &Value) -> bool {
    match q["op"].as_str() {
        Some(pair::URP | pair::AUDIO | pair::PARTICLES) => pair::owner(state, q),
        Some(ui_child::OP) => ui_child::owner(state, q),
        _ => false,
    }
}

fn matches_offer(catalog: &Value, q: &Value) -> bool {
    match q["op"].as_str() {
        Some(pair::URP | pair::AUDIO | pair::PARTICLES) => pair::reviewed(catalog, q),
        Some(ui_child::OP) => ui_child::reviewed(catalog, q),
        _ => false,
    }
}

/// Group comparisons use the same stored-channel, clipped preview as a single Light.
pub(super) fn color_sample(value: &Value, size: f32) -> Option<(gpui::Div, String)> {
    let sample = color::display(value)?;
    Some((color::chip(sample, size), sample.help()))
}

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
    // Revision of the *displayed* edit card, independent of the latest poll.
    edit_revision: Option<u64>,
    protection: Value,
    stamp: Value,
    field: Option<field::Draft>,
    picker: ui::catalog::Picker,
    attached_back: Option<ui::attached::Back>,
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
// Runtime reads are snapshots. Moving objects advance the Editor revision
// continuously in Play Mode. Their read receipts check revision separately.
fn edit_revision(state: &Value) -> Option<u64> {
    if state["playing"] == false {
        state["revision"].as_u64().filter(|revision| *revision != 0)
    } else {
        None
    }
}

impl Components {
    fn matches_edit_revision(&self, state: &Value) -> bool {
        self.edit_revision.is_some() && self.edit_revision == edit_revision(state)
    }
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
                edit_revision: edit_revision(state),
                ..Default::default()
            };
            if !self.origin.is_null() {
                self.renew();
            }
        }
        if self.origin.is_null() {
            return;
        }
        let issue = &state["selection"]["hierarchyIssue"];
        let revision = edit_revision(state);
        if self.protection != *issue || self.edit_revision != revision {
            // Undo on a different object can advance the Editor revision
            // without changing the selected component's dirty stamp. Retire
            // even a same-value draft, keeping its text available to copy.
            let reviewing =
                self.confirm.is_some() || self.field.is_some() || !self.catalog.is_null();
            self.edit_revision = revision;
            self.protection = issue.clone();
            self.confirm = None;
            self.picker = Default::default();
            self.attached_back = None;
            self.catalog = Value::Null;
            self.data = Value::Null;
            self.notice.clear();
            if reviewing {
                self.notice = "Unity changed. Reopen the component to review it again.".into();
            }
            self.renew();
        }
        if self.pending {
            return;
        }
        let stamp = &state["inspectorStamp"];
        if let Some(reason) = state["inspectorError"].as_str() {
            self.notice = reason.to_owned();
            self.attached_back = None;
            self.data = Value::Null;
            self.catalog = Value::Null;
            self.confirm = None;
            self.renew();
        } else if !stamp.is_null()
            && (self.data.is_null() || *stamp != self.stamp)
            && state["inspector"]["components"].is_array()
        {
            let stale = !self.data.is_null();
            self.attached_back = None;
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
        let previous = self.attached_back.take();
        self.pending = false;
        self.confirm = None;
        self.renew();
        if args["op"] == ui_child::OP {
            if let Ok(state) = result {
                // checked_inspector_reply established that the new selection
                // is exactly the newly created RectTransform, with no add.
                *self = Self::default();
                self.update(state, true);
                self.catalog = state["catalog"].clone();
                self.notice = if self.catalog.is_null() {
                    "UI child created · Undo in Unity".into()
                } else {
                    "UI child created · Review the next component separately".into()
                };
            } else {
                self.data = Value::Null;
                self.catalog = Value::Null;
                self.notice = "UI child unconfirmed. Check Unity before trying again.".into();
            }
            return;
        }
        let Ok(state) = result else {
            self.notice = if result
                .as_ref()
                .is_err_and(|error| error.is::<reply::ChangedRead>())
            {
                reply::CHANGED.into()
            } else if args["op"] == "read" && self.origin[3] == true {
                reply::RUNTIME_FAILURE.into()
            } else if args["op"] == "read" && args["fieldFind"].is_object() {
                "The field search changed. Refresh this component and search again.".into()
            } else if args["op"] == "read" && args["nested"].is_object() {
                "This field group could not be verified. Refresh the component and browse again."
                    .into()
            } else if args["op"] == "read" && args.get("expectedSlots").is_some() {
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
        if args["op"] == "catalog"
            && (state["inspectorStamp"] != self.stamp || edit_revision(state) != self.edit_revision)
        {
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
        // A successful mutation returns the new revision and its own fresh
        // expanded page together. Preserve that page on the following poll.
        if state["componentEdited"] == true {
            self.edit_revision = edit_revision(state);
        }
        self.attached_back = self.after_attached_read(args, state, previous);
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
            let browsing = self.data["detail"]["nested"].is_object() || args["nested"].is_object()
                || self.data["detail"]["fieldFind"].is_object() || args["fieldFind"].is_object();
            self.data = state["inspector"].clone();
            if matches!(args["op"].as_str(),Some("add" | pair::URP | pair::AUDIO | pair::PARTICLES)) && state["componentEdited"] == true {
                // Only checked_inspector_reply can admit an added slot. An
                // older bridge may return just the old page without a slot.
                self.reveal_slot.set(self.data["added"]["slot"].as_u64());
            } else if args["op"] == "read"
                && browsing
                && args["key"].is_string()
                && self.data["detail"]["key"] == args["key"]
            {
                let slot = self.data["components"]
                    .as_array()
                    .and_then(|rows| rows.iter().position(|item| item["key"] == args["key"]))
                    .and_then(|index| ui::slot_number(&self.data, index));
                self.reveal_slot.set(slot);
            } else if args["op"] == "read" && args["focusSlot"] == self.data["focusSlot"] {
                self.reveal_slot.set(args["focusSlot"].as_u64());
            }
        }
        self.notice = if let Some(reason) = state["inspectorError"].as_str() {
            reason.to_owned()
        } else if state["componentEdited"] == true {
            if args["op"] == pair::PARTICLES {
                "Added Particle System and Renderer · Undo in Unity".into()
            } else if args["op"] == pair::AUDIO {
                format!("Added Audio Source and {} · Undo in Unity", args["label"].as_str().unwrap_or("filter"))
            } else if args["op"] == pair::URP {
                format!("Added {} and URP data · Undo in Unity", args["label"].as_str().unwrap_or("component"))
            } else if args["op"] == "add" {
                match self.data["added"]["slot"].as_u64() {
                    Some(slot) if self.data["detail"].is_null() => {
                        format!("Added #{slot} · Hidden in Unity · Undo available")
                    }
                    Some(slot) => format!("Added component #{slot} · Undo available"),
                    None => "Added in Unity · Refresh to locate it · Undo available".into(),
                }
            } else if args["op"] == "revert" {
                "Reverted to prefab · Undo in Unity".into()
            } else {
                "Applied in Unity · Undo available".into()
            }
        } else {
            String::new()
        };
    }
    fn prepare(&self, mut q: Value) -> Result<Value> {
        let action = q["op"].as_str().unwrap_or_default().to_owned();
        ensure!(self.valid_field_request(&q), "Refresh the component and search again.");
        if matches!(action.as_str(), "read" | "catalog") {
            return Ok(q);
        }
        ensure!(
            self.protection.is_null(),
            "Show and unlock the object and its parents in Unity."
        );
        if action == element::OP {
            ensure!(element::valid(&self.data, &q), "This item changed. Reopen the collection.");
            return Ok(q);
        }
        ensure!(q.get("elementEdit").is_none() && q.get("elementIndex").is_none(),
            "Reopen the collection to edit this item.");
        if matches!(action.as_str(), pair::URP | pair::AUDIO | pair::PARTICLES) {
            let Some(pair)=pair::grant(&q) else {
                anyhow::bail!("Reopen the review for both components.");
            };
            ensure!(pair::reviewed(&self.catalog,&q)
                && pair["owner"]==self.origin[1] && pair["scene"]==self.origin[2]
                && self.origin[3]==false && pair["count"]==self.data["count"],
                "Object or paired component changed. Reopen Add Component.");
            return Ok(q);
        }
        ensure!(q.get("urpPair").is_none() && q.get("audioPair").is_none() && q.get("particlePair").is_none(), "Review both components together.");
        if action == ui_child::OP {
            ensure!(ui_child::reviewed(&self.catalog, &q)
                && self.origin[1] == q["uiChild"]["parent"] && self.origin[2] == q["uiChild"]["scene"]
                && self.origin[3] == false, "Parent or UI prerequisite changed. Reopen Add Component.");
            return Ok(q);
        }
        let detail = &self.data["detail"];
        if matches!(action.as_str(), "set" | "revert") && detail["fieldFind"].is_object() {
            ensure!(detail["fieldFind"]["index"].as_u64().is_some_and(|i| i < 12
                && q["path"].is_string() && detail["properties"][i as usize]["path"] == q["path"]),
                "Show the field on its component page before editing it.");
        }
        if action == "revert" {
            ensure!(
                ui::revert_request(&self.data, q["path"].as_str().unwrap_or_default()).as_ref()
                    == Some(&q),
                "Prefab or instance changed. Refresh and review the override again."
            );
            return Ok(q);
        }
        if action == "add" {
            let ty = q["type"].as_str().filter(|x| !x.is_empty());
            ensure!(
                ty.is_some()
                    && self.catalog["items"].as_array().is_some_and(|items| items
                        .iter()
                        .any(|i| i["type"].as_str() == ty && pair::ordinary(i))),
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
                detail["nested"].is_null(),
                "Return to the component before changing it."
            );
            ensure!(
                q["key"]
                    .as_str()
                    .is_some_and(|k| !k.is_empty() && detail["key"] == k),
                "Component changed. Reopen it."
            );
            if action == "toggle" {
                ensure!(
                    toggle::valid(&self.data, &q),
                    "Component or enabled state changed. Refresh the Inspector."
                );
            }
            if action == "set" {
                let mut matches = detail["properties"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["path"] == q["path"]);
                let row = matches.next();
                ensure!(
                    q["path"].as_str().is_some_and(|s| !s.is_empty())
                        && matches.next().is_none()
                        && row.is_some_and(|v| {
                            if v["unityDrawer"] == true {
                                false
                            } else if q["kind"] == render_mask::KIND
                                || q.get("renderingReview").is_some()
                                || v.get("renderingMaskEdit").is_some()
                                || v.get("renderingMaskPreview").is_some()
                            {
                                render_mask::valid_set(v, &q)
                                    && self.data["page"].is_u64()
                                    && detail["page"].is_u64()
                            } else if q["kind"] == rotation::KIND
                                || q.get("previousRotation").is_some()
                                || v["coordinateEdit"] == rotation::KIND
                                || (v["kind"] == "summary" && v["value"] == rotation::KIND)
                            {
                                rotation::valid_set(v, &q)
                                    && self.data["page"].is_u64()
                                    && detail["page"].is_u64()
                            } else if q["kind"] == flags::KIND
                                || q.get("flagEdit").is_some()
                                || v.get("flagEdit").is_some()
                            {
                                flags::valid_set(v, &q)
                                    && self.data["page"].is_u64()
                                    && detail["page"].is_u64()
                            } else if q["kind"] == "color"
                                || v["kind"] == "color"
                                || q.get("previousColor").is_some()
                            {
                                color::valid_set(v, &q)
                                    && self.data["page"].is_u64()
                                    && detail["page"].is_u64()
                            } else if q["kind"] == layers::KIND
                                || q.get("layerTable").is_some()
                                || q.get("previousMask").is_some()
                                || q.get("physicsOverride").is_some()
                                || (v["kind"] == "summary" && v["value"] == layers::KIND)
                            {
                                layers::valid_set(v, &q) && layers::matching_pair(&self.data,v)
                                    && self.data["page"].is_u64()
                                    && detail["page"].is_u64()
                            } else if v["kind"] == "enum" {
                                v["editable"] == true && choices::valid_set(v, &q)
                            } else if v["kind"] == "summary" {
                                ui::summary_edit(v).is_some_and(|kind| q["kind"] == kind)
                            } else {
                                v["editable"] == true
                            }
                        }),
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

    fn confirmed(&self, reviewed: Value) -> Result<Value> {
        // Check the exact card and signature shown in the confirmation. A fresh
        // call to prepare alone would silently substitute a newer signature.
        let mut request = self.prepare(reviewed.clone())?;
        ensure!(
            request == reviewed
                && ui::review_target(&reviewed, &self.data, &self.catalog).is_some(),
            "Component changed. Reopen it before confirming."
        );
        if request["op"] == "revert" {
            // Keep the comparison text local. Unity obtains both values from
            // SerializedProperty and checks the proof before changing anything.
            let mut command = json!({"op":"revert", "key":request["key"], "path":request["path"],
                "proof":request["proof"], "signature":request["signature"],
                "page":request["page"], "propertyPage":request["propertyPage"]});
            if let Some(layers) = request.get("layerReview") {
                command["layerReview"] = layers.clone();
            }
            return Ok(command);
        }
        // Unity removes exactly one slot and uses page only for readback.
        // If the reviewed card was alone on the last page, that page will no
        // longer exist. Keep the original ordinal visible until confirmation.
        if request["op"] == "remove"
            && self.data["components"]
                .as_array()
                .is_some_and(|rows| rows.len() == 1)
        {
            let page = request["page"].as_u64().unwrap_or(0);
            request["page"] = page.saturating_sub(1).into();
        }
        Ok(request)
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
            // Field-specific handoffs are scoped and handled in the card
            // listener. Only the generic project action is valid here.
            if q != json!({"op":"unity"}) {
                return;
            }
            self.open_editor_project(cx);
            return;
        }
        let e = &mut self.editor;
        if !e.components.accepts(ticket) || identity(&e.state) != e.components.origin {
            return;
        }
        let browsing = e.runtime_inspector_browse(&op);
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
            || e.camera_drag.is_some()
            || e.capture
            || e.resizing.is_some()
            || c.pending
            || c.field.is_some()
            || e.save_unconfirmed
            || e.keyboard.is_some()
            || e.rename.is_some()
        {
            return;
        }
        if e.state["playing"] == false
            && !matches!(op.as_str(), "read" | "findAttached" | "findField" | "jumpToChild")
            && !c.matches_edit_revision(&e.state)
        {
            c.notice = "Refresh the Inspector to verify the Editor revision.".into();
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
        if e.state["playing"] != false && !browsing {
            c.notice = "Components are read-only in Play Mode.".into();
            return;
        }
        if !matches!(
            q["op"].as_str(),
            Some("read" | "findAttached" | "findField" | "jumpToChild" | "findReference")
        ) && !e.state["selection"]["hierarchyIssue"].is_null()
        {
            c.notice = "Show and unlock the object and its parents in Unity.".into();
            return;
        }
        if op == "findReference" {
            e.find_component_reference(q);
            return;
        }
        if matches!(
            op.as_str(),
            "edit" | "search" | "findAttached" | "findField" | "jumpToChild"
        ) {
            self.edit_component_field(q, cx);
            return;
        }
        let prepared = if op == "confirm" {
            c.confirmed(q)
        } else {
            c.prepare(q)
        };
        let request = match prepared {
            Ok(v) => v,
            Err(err) => {
                c.notice = err.to_string();
                return;
            }
        };
        if scoped_offer(&request) && !owns_offer(&e.state, &request) {
            c.notice = "Object or scene changed. Reopen Add Component.".into();
            c.catalog = Value::Null;
            c.renew();
            return;
        }
        if matches!(op.as_str(), "catalog" | "add" | ui_child::OP | pair::URP | pair::AUDIO | pair::PARTICLES) {
            c.picker_request(cx.active_window(), &request);
        }
        if matches!(op.as_str(), "remove" | "add" | "revert" | ui_child::OP | pair::URP | pair::AUDIO | pair::PARTICLES) {
            // A prior success message must not describe this pending review.
            c.notice.clear();
            c.confirm = Some(request);
            c.renew();
            return;
        }
        e.send_inspector_request(ticket, request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn prefab_panel() -> Components {
        let data = json!({"page":0,"count":1,"pages":1,"signature":"instance-A",
            "components":[{"name":"Light","type":"UnityEngine.Light","key":"A.42","prefabOrigin":"source",
                "missing":false,"hidden":false,"override":true,"removable":false}],
            "detail":{"key":"A.42","page":2,"pages":3,"properties":[
                {"label":"Intensity","kind":"float","path":"m_Intensity","value":2.75,"editable":true,
                "depth":0,"prefabOrigin":"override","override":true,
                "revert":{"value":2.0,"source":"Lantern.prefab","proof":"a".repeat(64)}}]}});
        Components {
            data,
            ..Default::default()
        }
    }

    #[test]
    fn prefab_mask_confirmation_pins_the_full_table_and_only_sends_the_verified_pair() {
        let mut c = prefab_panel();
        let mut table = vec![""; 32];
        table[0] = "Default";
        table[5] = "UI";
        let grant = json!({"version":1,"previousMask":-1,"sourceMask":32,"layerTable":table});
        c.data["detail"]["properties"][0] = json!({"label":"Culling Mask","path":"m_CullingMask",
            "kind":"summary","editable":false,"value":"LayerMask","displayValues":[-1],"layerMaskEdit":1,
            "layerTable":table,"depth":0,"prefabOrigin":"override","override":true,
            "revert":{"value":[32],"source":"Lantern.prefab","proof":"a".repeat(64),"layerReview":grant}});
        let review = ui::revert_request(&c.data, "m_CullingMask").unwrap();
        assert_eq!(review["before"], "0xFFFFFFFF · All");
        assert_eq!(review["after"], "0x00000020 · 5 UI");
        assert_eq!(
            c.confirmed(review.clone()).unwrap(),
            json!({"op":"revert","key":"A.42","path":"m_CullingMask","page":0,"propertyPage":2,
                "proof":"a".repeat(64),"signature":"instance-A","layerReview":grant})
        );
        let row = &mut c.data["detail"]["properties"][0];
        row["layerTable"][15] = json!("World");
        row["revert"]["layerReview"]["layerTable"][15] = json!("World");
        assert!(c.confirmed(review).is_err());
        c.data["detail"]["properties"][0]["revert"]
            .as_object_mut()
            .unwrap()
            .remove("layerReview");
        assert!(ui::revert_request(&c.data, "m_CullingMask").is_none());
        let mut plain = prefab_panel();
        plain.data["detail"]["properties"][0]["revert"]["layerReview"] = grant;
        assert!(ui::revert_request(&plain.data, "m_Intensity").is_none());
    }

    #[test]
    fn script_number_prefab_comparisons_distinguish_adjacent_ids_above_f64_precision() {
        let mut c = prefab_panel();
        c.data["detail"]["properties"][0] = json!({"label":"ID","path":"identifier","kind":"summary",
            "value":"9007199254740993","numberEdit":"UInt64","editable":false,
            "override":true,"depth":0,"prefabOrigin":"override","revert":{"value":"9007199254740992",
            "source":"Lantern.prefab","proof":"a".repeat(64)}});
        let review = ui::revert_request(&c.data, "identifier").unwrap();
        assert_eq!(review["before"], "9007199254740993");
        assert_eq!(review["after"], "9007199254740992");
        assert!(c.confirmed(review.clone()).is_ok());
        c.data["detail"]["properties"][0]["value"] = json!("9007199254740992");
        assert!(c.confirmed(review).is_err());
        c.data["detail"]["properties"][0]["revert"]["value"] = json!(9007199254740992_u64);
        assert!(ui::revert_request(&c.data, "identifier").is_none());
    }

    #[test]
    fn renderer_mask_requires_reviewed_sparse_names_and_member_page() {
        let mut c = prefab_panel();
        let mut slots = vec![""; 32];
        slots[0] = "Main";
        slots[5] = "Glow";
        let row = json!({"path":"m_RenderingLayerMask","depth":0,"kind":"summary","value":"2147483649",
            "editable":false,"renderingMaskEdit":1,"renderingMaskPreview":{
            "version":1,"mask":0x80000001u32,"slots":slots}});
        c.data["components"][0]["type"] = json!("UnityEngine.MeshRenderer");
        c.data["detail"]["properties"][0] = row.clone();
        let d = render_mask::draft("A.42",&row).unwrap();
        let set = render_mask::finish(&c.data,&d,"5").unwrap();
        let sent = c.prepare(set.clone()).unwrap();
        assert_eq!(sent["value"], 0x80000020u32);
        assert_eq!(sent["propertyPage"], 2);
        assert_eq!(sent["signature"], "instance-A");
        assert_eq!(sent["page"], 0);
        c.data["detail"]["properties"][0]["renderingMaskPreview"]["slots"][5] = json!("Changed");
        assert!(c.prepare(set.clone()).is_err());
        c.data["detail"]["properties"][0] = row;
        c.data["detail"]["page"] = Value::Null;
        assert!(c.prepare(set).is_err());
    }

    #[test]
    fn script_rotation_proof_is_bound_to_page_and_prefab_values() {
        let mut c = prefab_panel();
        c.data["detail"]["properties"][0] = json!({"path":"facing","label":"Facing","depth":0,
            "kind":"summary","value":"Quaternion","coordinateEdit":"Quaternion","editable":false,
            "displayValues":[0,1,0,0],"prefabOrigin":"override","override":true,
            "revert":{"value":[0,0,0,1],"source":"Lantern.prefab","proof":"a".repeat(64)}});
        let draft = json!({"op":"edit","kind":"Quaternion","path":"facing","key":"A.42","value":[0,1,0,0]});
        let q = rotation::finish(&c.data, &draft, "Z 90").unwrap();
        let checked = c.prepare(q.clone()).unwrap();
        assert_eq!(checked["page"], 0);
        assert_eq!(checked["propertyPage"], 2);
        assert_eq!(checked["signature"], "instance-A");
        let review = ui::revert_request(&c.data, "facing").unwrap();
        assert_eq!(review["before"], "Rotation  X 0   Y 1   Z 0   W 0");
        assert_eq!(review["after"], "Rotation  X 0   Y 0   Z 0   W 1");
        assert!(c.confirmed(review.clone()).is_ok());
        c.data["detail"]["properties"][0]["revert"]["value"] = json!([0,0,0,0]);
        assert!(c.confirmed(review).is_err());
        c.data["detail"]["properties"][0]["displayValues"] = json!([0,-1,0,0]);
        assert!(c.prepare(q.clone()).is_err());
        c.data["detail"]["properties"][0]["displayValues"] = draft["value"].clone();
        c.data["detail"]["properties"][0]["coordinateEdit"] = Value::Null;
        assert!(c.prepare(q.clone()).is_err());
        c.data["detail"]["properties"][0] = json!({"path":"facing","kind":"vector4","editable":true,
            "value":[0,1,0,0]});
        assert!(c.prepare(q).is_err());
    }

    #[test]
    fn color_set_is_bound_to_original_channels_and_the_exact_field_page() {
        let mut c = prefab_panel();
        let draft = json!({"op":"edit","kind":"color","path":"m_Color","key":"A.42","value":[0.2,0.4,0.2,0.75]});
        c.data["detail"]["properties"][0] = json!({"path":"m_Color","editable":true,
            "kind":"color","value":draft["value"]});
        let q = color::finish(&c.data, &draft, "#2C55AA").unwrap();
        let prepared = c.prepare(q.clone()).unwrap();
        assert_eq!(prepared["propertyPage"], 2);
        assert_eq!(prepared["page"], 0);
        assert_eq!(prepared["signature"], "instance-A");
        assert_eq!(prepared["value"][3], 0.75);
        for (key, raw) in [
            ("kind", json!("vector4")),
            ("previousColor", json!([0.2, 0.4, 0.2, 0.5])),
            ("value", json!([0, 1, 0])),
            ("layerTable", json!([])),
        ] {
            let mut wrong = q.clone();
            wrong[key] = raw;
            assert!(c.prepare(wrong).is_err());
        }
        c.data["detail"]["properties"][0]["kind"] = json!("vector4");
        assert!(c.prepare(q).is_err());
    }

    #[test]
    fn layer_request_keeps_both_page_coordinates_and_cannot_be_retyped_as_an_integer() {
        let mut c = prefab_panel();
        let mask = json!({"kind":"summary","value":"LayerMask","depth":0,"editable":false,
            "path":"m_CullingMask","displayValues":[-1],"layerMaskEdit":1,
            "layerTable":vec!["";32]});
        c.data["detail"]["properties"][0] = mask.clone();
        let draft = layers::draft("A.42", &mask).unwrap();
        let q = layers::finish(&c.data, &draft, "0, 31").unwrap();
        let prepared = c.prepare(q.clone()).unwrap();
        assert_eq!(prepared["signature"], "instance-A");
        assert_eq!(prepared["previousMask"], -1);
        assert_eq!(prepared["value"], i32::MIN | 1);
        assert_eq!(prepared["page"], 0);
        assert_eq!(prepared["propertyPage"], 2);
        c.data["detail"]["page"] = Value::Null;
        assert!(c.prepare(q.clone()).is_err());
        c.data["detail"]["page"] = json!(2);
        c.data["page"] = Value::Null;
        assert!(c.prepare(q.clone()).is_err());
        c.data["page"] = json!(0);
        c.data["detail"]["properties"][0]["layerMaskEdit"] = Value::Null;
        assert!(c.prepare(q.clone()).is_err());
        c.data["detail"]["properties"][0] =
            json!({"kind":"int","path":"m_CullingMask","value":-1,"editable":true});
        assert!(c.prepare(q).is_err());
    }

    #[test]
    fn coordinate_review_compares_numbers_and_refuses_replaced_or_ambiguous_controls() {
        let mut c = prefab_panel();
        c.data["detail"]["properties"][0] = json!({"label":"Area","path":"area","kind":"summary",
            "value":"RectInt","coordinateEdit":"RectInt","displayValues":[-5,2,3,4],"editable":false,
            "override":true,"depth":0,"prefabOrigin":"override","revert":{"value":[1,0,2,3],
            "source":"Lantern.prefab","proof":"a".repeat(64)}});
        let edit =
            json!({"op":"set","key":"A.42","path":"area","kind":"RectInt","value":[1,2,3,4]});
        assert_eq!(c.prepare(edit.clone()).unwrap()["propertyPage"], 2);
        let review = ui::revert_request(&c.data, "area").unwrap();
        assert_eq!(review["kind"], "RectInt");
        assert_eq!(review["before"], "Origin  X -5   Y 2  ·  Size  W 3   H 4");
        assert_eq!(review["after"], "Origin  X 1   Y 0  ·  Size  W 2   H 3");
        assert!(c.confirmed(review.clone()).is_ok());
        c.data["detail"]["properties"][0]["displayValues"][0] = json!(1);
        assert!(c.confirmed(review).is_err());
        c.data["detail"]["properties"][0]["revert"]["value"] = json!([1, 2]);
        assert!(ui::revert_request(&c.data, "area").is_none());
        let mut wrong_kind = edit.clone();
        wrong_kind["kind"] = json!("Rect");
        assert!(c.prepare(wrong_kind).is_err());
        let duplicate = c.data["detail"]["properties"][0].clone();
        c.data["detail"]["properties"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(c.prepare(edit).is_err());
    }

    #[test]
    fn prefab_review_compares_exact_values_then_sends_only_identity_and_proof() {
        let c = prefab_panel();
        let q = ui::revert_request(&c.data, "m_Intensity").unwrap();
        assert_eq!(q["before"], "2.75");
        assert_eq!(q["after"], "2.0");
        assert_eq!(q["source"], "Lantern.prefab");
        assert_eq!(
            ui::review_target(&q, &c.data, &c.catalog),
            Some((Some(1), "UnityEngine.Light"))
        );
        assert_eq!(c.prepare(q.clone()).unwrap(), q);
        assert_eq!(
            c.confirmed(q.clone()).unwrap(),
            json!({"op":"revert","key":"A.42","path":"m_Intensity",
            "signature":"instance-A","page":0,"propertyPage":2,"proof":"a".repeat(64)})
        );
        for (path, changed) in [
            ("/signature", json!("instance-B")),
            ("/detail/page", json!(1)),
            ("/detail/properties/0/value", json!(4.125)),
            ("/detail/properties/0/revert/value", json!(3.0)),
            ("/detail/properties/0/revert/proof", json!("b".repeat(64))),
            ("/detail/properties/0/revert/source", json!("Light.prefab")),
            ("/components/0/type", json!("Custom.Light")),
            ("/detail/properties/0/label", json!("Energy")),
        ] {
            let mut fresh = prefab_panel();
            *fresh.data.pointer_mut(path).unwrap() = changed;
            assert!(fresh.confirmed(q.clone()).is_err(), "stale {path}");
            assert!(
                ui::review_target(&q, &fresh.data, &fresh.catalog).is_none(),
                "stale {path}"
            );
        }
        let mut tampered = q;
        tampered["after"] = json!("9.00");
        assert!(c.prepare(tampered).is_err());
    }

    #[test]
    fn prefab_review_refuses_legacy_ambiguous_read_only_and_unverified_fields() {
        let mut c = prefab_panel();
        let q = ui::revert_request(&c.data, "m_Intensity").unwrap();
        let field = &mut c.data["detail"]["properties"][0];
        field["kind"] = json!("string");
        field["value"] = json!(" ");
        field["revert"]["value"] = json!("");
        let text = ui::revert_request(&c.data, "m_Intensity").unwrap();
        assert_eq!(text["before"], r#"" ""#);
        assert_eq!(text["after"], r#""""#);
        let bad = |data: &Value| {
            assert!(ui::revert_request(data, "m_Intensity").is_none());
            assert!(Components {
                data: data.clone(),
                ..Default::default()
            }
            .confirmed(q.clone())
            .is_err());
        };
        for (path, changed) in [
            ("/detail/properties/0/revert", Value::Null),
            ("/detail/properties/0/revert/proof", json!("x".repeat(64))),
            ("/detail/properties/0/revert/value", json!("2")),
            (
                "/detail/properties/0/revert/source",
                json!("../Lantern.prefab"),
            ),
            ("/detail/properties/0/override", json!(false)),
            ("/detail/properties/0/prefabOrigin", json!("inherited")),
            ("/detail/properties/0/editable", json!(false)),
            ("/detail/properties/0/depth", json!(1)),
            ("/components/0/hidden", json!(true)),
            ("/components/0/prefabOrigin", json!("addedComponent")),
            ("/components/0/missing", json!(true)),
            ("/components/0/key", json!("A.43")),
            ("/detail/key", json!("A.43")),
            ("/detail/properties/0/path", json!("m_Range")),
        ] {
            let mut data = prefab_panel().data;
            *data.pointer_mut(path).unwrap() = changed;
            bad(&data);
        }
        let mut data = prefab_panel().data;
        data["detail"]["nested"] = json!({});
        bad(&data);
        data["detail"]["nested"] = Value::Null;
        data["detail"]["properties"][0]["defaultOverride"] = json!(true);
        bad(&data);
        let mut data = prefab_panel().data;
        let duplicate = data["detail"]["properties"][0].clone();
        data["detail"]["properties"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        bad(&data);
        let mut data = prefab_panel().data;
        data["count"] = json!(2);
        let duplicate = data["components"][0].clone();
        data["components"].as_array_mut().unwrap().push(duplicate);
        bad(&data);
    }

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
    fn hidden_ancestor_retires_the_review_even_without_a_new_component_page() {
        let mut state = json!({"epoch":"A","componentInspector":1,"playing":false,
            "selection":{"id":"lamp","scene":"pier"},"inspectorStamp":"s","inspector":prefab_panel().data});
        let mut c = Components::default();
        c.update(&state, true);
        let ticket = c.token.clone();
        c.confirm = Some(ui::revert_request(&c.data, "m_Intensity").unwrap());
        c.catalog = json!({"items":[]});
        state["selection"]["hierarchyIssue"] =
            json!("Show this object and its parents in Unity to edit.");
        state["inspector"] = Value::Null;
        c.update(&state, true);
        assert!(!c.accepts(&ticket));
        assert!(c.confirm.is_none() && c.catalog.is_null() && c.data.is_null());
        let protected = c.token.clone();
        state["inspector"] = prefab_panel().data;
        c.update(&state, true);
        let stale = ui::revert_request(&c.data, "m_Intensity").unwrap();
        assert!(c.prepare(stale.clone()).is_err());
        assert!(c.prepare(json!({"op":"read","page":0})).is_ok());
        state["selection"]["hierarchyIssue"] = Value::Null;
        c.update(&state, true);
        assert!(!c.accepts(&ticket) && !c.accepts(&protected));
        assert!(c.confirm.is_none() && c.prepare(stale).is_ok());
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
    fn removal_page(page: u64, count: u64) -> (Components, Value) {
        let rows = (page * 8..count.min(page * 8 + 8))
            .map(|i| {
                json!({"key":format!("key-{i}"),"name":"Box Collider",
                "type":"UnityEngine.BoxCollider","removable":true,"missing":false,"hidden":false})
            })
            .collect::<Vec<_>>();
        let key = rows[0]["key"].clone();
        let mut c = Components::default();
        c.data = json!({"signature":"before","count":count,"page":page,"pages":count.div_ceil(8),
            "components":rows,"detail":{"key":key,"page":1,"properties":[]}});
        let review = c
            .prepare(json!({"op":"remove","key":key,"label":"Box Collider"}))
            .unwrap();
        (c, review)
    }

    #[test]
    fn confirmed_removal_reads_the_last_surviving_page_without_retargeting() {
        for (page, count, after) in [
            (1, 9, 0u64),
            (2, 17, 1),
            (3, 25, 2),
            (2, 18, 2),
            (1, 17, 1),
            (0, 8, 0),
        ] {
            let (c, mut reviewed) = removal_page(page, count);
            assert_eq!(reviewed["page"], page);
            let request = c.confirmed(reviewed.clone()).unwrap();
            reviewed["page"] = after.into();
            assert_eq!(request, reviewed);
        }
    }

    #[test]
    fn final_confirmation_cannot_adopt_a_new_signature_or_a_different_slot() {
        let (mut c, reviewed) = removal_page(2, 17);
        c.data["signature"] = json!("after");
        assert!(c.confirmed(reviewed.clone()).is_err());
        c.data["signature"] = json!("before");
        c.data["count"] = json!(18);
        assert!(c.confirmed(reviewed.clone()).is_err());
        c.data["count"] = json!(17);
        c.data["components"][0]["key"] = json!("same-label");
        assert!(c.confirmed(reviewed).is_err());

        c.catalog = json!({"signature":"list","items":[{"name":"Light","type":"Light, Unity","reason":""}]});
        let add = c
            .prepare(json!({"op":"add","type":"Light, Unity","label":"Light"}))
            .unwrap();
        assert_eq!(c.confirmed(add.clone()).unwrap(), add);
        c.catalog["signature"] = json!("new-list");
        assert!(c.confirmed(add).is_err());
    }

    #[test]
    fn ambiguous_removal_retires_the_review_and_pending_reveal() {
        let (mut c, reviewed) = removal_page(2, 17);
        c.renew();
        let ticket = c.token.clone();
        c.pending = true;
        c.reveal_slot.set(Some(17));
        let request = c.confirmed(reviewed.clone()).unwrap();
        c.receipt(&request, &Err(anyhow::anyhow!("lost receipt")));
        assert!(!c.pending && !c.accepts(&ticket));
        assert!(c.data.is_null() && c.catalog.is_null() && c.confirm.is_none());
        assert!(c.reveal_slot.get().is_none());
        assert!(c.confirmed(reviewed).is_err());
        assert!(c.notice.contains("not confirmed"));
    }

    #[test]
    fn undo_with_identical_stamp_retires_all_review_tickets_and_refreshes_just_once() {
        for op in ["remove", "revert", "add"] {
            let mut state = json!({"componentInspector":1,"epoch":"one","playing":false,
                "selection":{"id":"lamp","scene":"A"},"inspectorStamp":"same",
                "revision":7,"inspector":prefab_panel().data});
            let mut c = Components::default();
            c.update(&state, true);
            let draft = c.token.clone();
            c.confirm = Some(json!({"op":op}));
            c.catalog = json!({"items":[]});
            c.renew();
            let confirmation = c.token.clone();
            state["revision"] = json!(8);
            state["inspector"] = Value::Null;
            c.update(&state, true);
            assert!(c.confirm.is_none() && c.data.is_null() && c.catalog.is_null());
            assert!(!c.accepts(&confirmation) && !c.accepts(&draft));
            let retired = c.token.clone();
            c.update(&state, true);
            assert!(c.accepts(&retired));
            state["inspector"] = prefab_panel().data;
            c.update(&state, true);
            assert!(!c.accepts(&retired) && c.matches_edit_revision(&state));
            let fresh = c.token.clone();
            c.update(&state, true);
            assert!(c.accepts(&fresh) && !c.accepts(&confirmation));
            assert!(c
                .prepare(ui::revert_request(&c.data, "m_Intensity").unwrap())
                .is_ok());
        }
    }

    #[test]
    fn unchanged_catalog_stamp_cannot_revive_a_review_from_before_undo() {
        let mut state = json!({"componentInspector":1,"epoch":"one","playing":false,
            "selection":{"id":"lamp","scene":"A"},"inspectorStamp":"same",
            "revision":7,"inspector":prefab_panel().data});
        let mut c = Components::default();
        c.update(&state, true);
        let old = c.token.clone();
        state["revision"] = json!(8);
        state["catalog"] = json!({"items":[],"signature":"new"});
        c.receipt(&json!({"op":"catalog","id":"lamp"}), &Ok(state.clone()));
        assert!(c.catalog.is_null() && c.data.is_null() && !c.accepts(&old));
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
