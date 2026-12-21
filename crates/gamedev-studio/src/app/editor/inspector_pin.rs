//! A pinned object is an explicit read from the attached Editor. It has its
//! own view and never routes a selection change or an authoring command.
use super::shell::{col, label, row};
use super::*;
use crate::widgets::button;

#[derive(Clone)]
pub(super) struct Pin {
    id: String,
    scene: String,
    epoch: String,
    name: String,
    path: String,
    data: Value,
    revision: Option<u64>,
}

impl Pin {
    fn selected(e: &Editor) -> Option<Self> {
        let selection = &e.state["selection"];
        let id = selection["id"].as_str().filter(|id| !id.is_empty())?;
        let scene = selection["scene"]
            .as_str()
            .filter(|path| !path.is_empty())?;
        let epoch = e.state["epoch"]
            .as_str()
            .filter(|epoch| !epoch.is_empty())?;
        let path = e.tree.selected_path(Some(id))?;
        (e.state["selectionGroup"].is_null() && ready(e)).then(|| Self {
            id: id.to_owned(),
            scene: scene.to_owned(),
            epoch: epoch.to_owned(),
            name: selection["name"].as_str().unwrap_or("Object").to_owned(),
            path,
            data: Value::Null,
            revision: None,
        })
    }

    fn request(&self, e: &Editor, page: u64) -> Option<Value> {
        (ready(e)
            && e.state["epoch"] == self.epoch
            && e.tree.selected_path(Some(&self.id)).is_some())
        .then(|| {
            json!({"id":self.id,"scene":self.scene,
            "treeRevision":e.tree_revision,"page":page})
        })
    }

    fn belongs(&self, args: &Value) -> bool {
        args["id"] == self.id && args["scene"] == self.scene
    }

    fn accept(&mut self, args: &Value, state: &Value, response: &Value) -> bool {
        let result = &response["pinnedInspectorResult"];
        let components = &result["data"];
        let Some(revision) = args["revision"].as_u64() else {
            return false;
        };
        if !self.belongs(args)
            || state["epoch"] != self.epoch
            || state["revision"] != args["revision"]
            || response["epoch"] != self.epoch
            || response["revision"] != args["revision"]
            || result["id"] != self.id
            || result["scene"] != self.scene
            || components["page"] != args["page"]
            || !components["components"].is_array()
        {
            return false;
        }
        if let Some(name) = result["name"].as_str() {
            self.name = name.to_owned();
        }
        self.data = components.clone();
        self.revision = Some(revision);
        true
    }
}

fn ready(e: &Editor) -> bool {
    e.connected
        && e.modern
        && !e.busy
        && !e.save_unconfirmed
        && !e.capture
        && !e.components.field_open()
        && e.drag.is_none()
        && e.camera_drag.is_none()
        && e.rename.is_none()
        && e.delete_review.is_none()
        && e.keyboard.is_none()
        && e.state["playing"] == false
        && e.state["pinnedInspector"] == 1
        && e.tree_revision.is_u64()
        && e.state["treeRevision"] == e.tree_revision
        && e.state["revision"].is_u64()
}

impl Editor {
    pub(super) fn pinned_inspector_receipt(
        &mut self,
        args: &Value,
        response: anyhow::Result<Value>,
    ) {
        let Some(pin) = &mut self.inspector_pin else {
            return;
        };
        if !pin.belongs(args) {
            return;
        }
        let accepted = response
            .as_ref()
            .is_ok_and(|v| pin.accept(args, &self.state, v));
        self.message = if accepted {
            if let Some(path) = self.tree.selected_path(Some(&pin.id)) {
                pin.path = path;
            }
            "Pinned Inspector refreshed from Unity".into()
        } else {
            pin.revision = None;
            "Pinned object could not be read. Refresh the hierarchy or unpin.".into()
        };
    }
}

impl StudioApp {
    fn owns_pinned_inspector(&self, w: &Window, cx: &Context<Self>, generation: u64) -> bool {
        self.editor_visible()
            && !self.palette_open
            && w.is_window_active()
            && self.backend.project_generation() == generation
            && self.active_inspector_window(cx) == Some(w.window_handle())
    }

    pub(super) fn pin_inspector_control(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.editor.inspector_pin.is_some() {
            return None;
        }
        let pin = Pin::selected(&self.editor)?;
        let generation = self.backend.project_generation();
        Some(
            button("inspector-pin", "Pin object", MUTED)
                .tooltip(crate::app::perf::tip(
                    "Keep this object's components in Inspector",
                ))
                .on_click(cx.listener(move |app, _, w, cx| {
                    if !app.owns_pinned_inspector(w, cx, generation)
                        || app.editor.inspector_pin.is_some()
                        || Pin::selected(&app.editor).is_none_or(|current| {
                            current.id != pin.id
                                || current.scene != pin.scene
                                || current.epoch != pin.epoch
                        })
                    {
                        return;
                    }
                    let e = &mut app.editor;
                    if let Some(request) = pin.request(e, 0) {
                        e.object("inspectPinned", request);
                        if e.busy {
                            e.inspector_pin = Some(pin.clone());
                        }
                        cx.notify();
                    }
                })),
        )
    }

    pub(super) fn pinned_inspector(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let e = &self.editor;
        let pin = e.inspector_pin.as_ref()?;
        let generation = self.backend.project_generation();
        let page = pin.data["page"].as_u64().unwrap_or(0);
        let pages = pin.data["pages"].as_u64().unwrap_or(0);
        let ready_to_read = pin.request(e, page).is_some();
        let status = if e.state["epoch"] != pin.epoch || !e.connected {
            "Unity session unavailable · saved read"
        } else if e.state["playing"] == true {
            "Play Mode · saved read"
        } else if pin.revision == e.state["revision"].as_u64() && pin.revision.is_some() {
            "Read only · current Unity revision"
        } else if e.busy && pin.data.is_null() {
            "Reading from Unity…"
        } else {
            "Read only · refresh to verify current values"
        };
        let target = (pin.id.clone(), pin.scene.clone(), pin.epoch.clone());
        let read = |label, id, page, cx: &mut Context<Self>| {
            let target = target.clone();
            button(id, label, if ready_to_read { ACCENT } else { MUTED }).on_click(cx.listener(
                move |app, _, w, cx| {
                    if !app.owns_pinned_inspector(w, cx, generation) {
                        return;
                    }
                    let e = &mut app.editor;
                    if let Some(request) = e
                        .inspector_pin
                        .as_ref()
                        .filter(|p| p.id == target.0 && p.scene == target.1 && p.epoch == target.2)
                        .and_then(|pin| pin.request(e, page))
                    {
                        e.object("inspectPinned", request);
                        cx.notify();
                    }
                },
            ))
        };
        let back = button("inspector-unpin", "Unpin", ACCENT).on_click(cx.listener(
            move |app, _, w, cx| {
                if app.owns_pinned_inspector(w, cx, generation) {
                    app.editor.inspector_pin = None;
                    cx.notify();
                }
            },
        ));
        let mut actions = row()
            .flex_wrap()
            .child(read("Refresh", "pin-refresh", page, cx));
        if page > 0 {
            actions = actions.child(read("Previous", "pin-previous", page - 1, cx));
        }
        if page + 1 < pages {
            actions = actions.child(read("Next", "pin-next", page + 1, cx));
        }
        actions = actions.child(back);
        let rows = pin.data["components"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let name = row["name"].as_str()?;
                let state = if row["hidden"] == true {
                    " · Hidden"
                } else if row["enabled"] == false {
                    " · Disabled"
                } else {
                    ""
                };
                Some(div().text_sm().child(format!("{name}{state}")))
            });
        let count = pin.data["count"].as_u64();
        Some(
            col().flex_1().min_h_0().child(
                div()
                    .id("pinned-inspector")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        col()
                            .p_2()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!("Pinned · {}", pin.name)),
                            )
                            .child(label(pin.scene.clone()))
                            .child(label(pin.path.clone()))
                            .child(label(status))
                            .child(actions)
                            .when_some(count, |view, count| {
                                view.child(label(format!(
                                    "Components  ·  {count}  ·  Page {} of {pages}",
                                    page + 1
                                )))
                            })
                            .children(rows),
                    ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_read_ignores_active_selection_and_rejects_stale_or_mismatched_receipts() {
        let mut pin = Pin {
            id: "left-lantern".into(),
            scene: "Assets/Harbor.unity".into(),
            epoch: "attached".into(),
            name: "Lantern".into(),
            path: "Dock/Lantern".into(),
            data: Value::Null,
            revision: None,
        };
        let args = json!({"id":pin.id, "scene":pin.scene, "revision":17, "page":1});
        let state = json!({"revision":17, "epoch":"attached", "selection":{
            "id":"right-lantern", "name":"Lantern", "scene":pin.scene
        }});
        let mut receipt = json!({"revision":17, "epoch":"attached", "pinnedInspectorResult":{
            "id":pin.id, "scene":pin.scene, "name":"Lantern",
            "data":{"page":1, "pages":2, "components":[{"name":"Light"}]}
        }});
        assert!(pin.accept(&args, &state, &receipt));
        assert_eq!(pin.revision, Some(17));
        assert_eq!(pin.data["components"][0]["name"], "Light");

        for (pointer, bad) in [
            ("/epoch", json!("other")),
            ("/revision", json!(16)),
            ("/pinnedInspectorResult/id", json!("right-lantern")),
            ("/pinnedInspectorResult/scene", json!("Assets/Other.unity")),
            ("/pinnedInspectorResult/data/page", json!(0)),
        ] {
            let slot = receipt.pointer_mut(pointer).unwrap();
            let current = std::mem::replace(slot, bad);
            assert!(!pin.accept(&args, &state, &receipt), "{pointer}");
            *receipt.pointer_mut(pointer).unwrap() = current;
        }
        assert!(!pin.accept(&args, &json!({"revision":18,"epoch":"attached"}), &receipt));
        assert_eq!(pin.data["components"][0]["name"], "Light");
    }
}
