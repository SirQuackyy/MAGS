//! An attached Hierarchy review never addresses a Project asset. The desktop
//! retains the painted selection and the bridge independently pins its object.
use super::*;
use gpui::FocusHandle;
#[cfg(debug_assertions)]
mod check;

pub(in crate::app::editor) struct Review {
    target: Target,
    path: String,
    controls: Arc<()>,
    cancel: FocusHandle,
    confirm: FocusHandle,
    focus: bool,
    started: Instant,
    offer: Option<Offer>,
    failed: bool,
}

struct Offer {
    token: String,
    components: u64,
    parent: String,
}

impl Target {
    fn delete_request(&self, token: Option<&str>) -> Value {
        let mut args = json!({"action":"reviewDelete","id":self.id,"original":self.name,
            "scene":self.scene,"expectedEpoch":self.epoch,"revision":self.revision,"treeRevision":self.tree});
        if let Some(token) = token {
            args["action"] = json!("deleteObject");
            args["token"] = json!(token);
        }
        args
    }

    fn offer(&self, state: &Value) -> Option<Offer> {
        let review = &state["deleteReview"];
        if state["objectDeleteReview"] != 1
            || state["selection"]["prefab"] != false
            || state["activeScene"] != self.scene
            || Self::from_state(&self.root, state).as_ref() != Some(self)
            || review["id"] != self.id
            || !review["parent"].is_string()
            || review["parent"] != state["selection"]["parent"]
        {
            return None;
        }
        let token = review["token"].as_str()?;
        let components = review["componentCount"].as_u64()?;
        if token.len() != 32
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
            || !(1..=64).contains(&components)
        {
            return None;
        }
        Some(Offer {
            token: token.into(),
            components,
            parent: review["parentName"].as_str()?.into(),
        })
    }
}

impl Editor {
    pub(in crate::app::editor) fn delete_receipt(&mut self, args: &Value, result: &Result<Value>) {
        let Some(draft) = self.delete_review.as_mut() else {
            return;
        };
        if draft.target.delete_request(None) != *args {
            return;
        }
        draft.offer = result
            .as_ref()
            .ok()
            .and_then(|state| draft.target.offer(state));
        draft.failed = draft.offer.is_none();
    }
}

impl StudioApp {
    fn delete_target(&self) -> Option<Target> {
        let e = &self.editor;
        if !self.editor_visible()
            || e.detached(Group::Hierarchy)
            || !(self.tab == Tab::Home || (e.dock.scene_focus && e.dock.tree && !e.dock.expanded))
            || e.panel != Panel::Hierarchy
            || e.save_unconfirmed
            || e.state["objectDeleteReview"] != 1
            || e.state["selection"]["prefab"] != false
        {
            return None;
        }
        let target = e.rename_target()?;
        (self.output_root().as_ref() == Some(&target.root)
            && e.state["activeScene"] == target.scene
            && e.tree.delete_candidate(&target.id))
        .then_some(target)
    }

    pub(in crate::app::editor) fn review_object_delete(&mut self, cx: &mut Context<Self>) {
        if !self.editor_unobstructed() {
            return;
        }
        if self.tab == Tab::Home && self.editor.project_focused() {
            if !self.editor.busy && self.editor.project.can_change_selection() {
                self.editor.message =
                    "Project Delete is disabled. MAGS cannot restore deleted assets yet.".into();
                cx.notify();
            }
            return;
        }
        let Some(target) = self.delete_target() else {
            self.editor.message="Delete needs one non-prefab leaf in the active Hierarchy and a ready Unity Editor.".into();
            cx.notify();
            return;
        };
        let Some(path) = self.editor.tree.selected_path(Some(&target.id)) else {
            return;
        };
        self.editor
            .send(Operation::Objects(target.delete_request(None)));
        if self.editor.busy {
            self.editor.delete_review = Some(Box::new(Review {
                target,
                path,
                controls: Arc::new(()),
                cancel: cx.focus_handle(),
                confirm: cx.focus_handle(),
                focus: true,
                started: Instant::now(),
                offer: None,
                failed: false,
            }));
        } else {
            self.editor.message = "Unity did not receive the review request.".into();
        }
        cx.notify();
    }

    fn delete_ready(&self) -> bool {
        self.editor.delete_review.as_ref().is_some_and(|d| {
            d.offer.is_some()
                && d.started.elapsed() < Duration::from_secs(60)
                && self.delete_target().as_ref() == Some(&d.target)
        })
    }

    fn close_delete(
        &mut self,
        shown: &Arc<()>,
        apply: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.windows.main != Some(w.window_handle())
            || !self
                .editor
                .delete_review
                .as_ref()
                .is_some_and(|d| Arc::ptr_eq(shown, &d.controls))
            || apply && (!w.is_window_active() || !self.delete_ready())
        {
            return;
        }
        let Some(draft) = self.editor.delete_review.take() else {
            return;
        };
        if apply {
            let Some(offer) = draft.offer.as_ref() else {
                w.focus(&self.focus, cx);
                cx.notify();
                return;
            };
            self.editor.send(Operation::Objects(
                draft.target.delete_request(Some(&offer.token)),
            ));
            if !self.editor.busy {
                self.editor.message =
                    "Delete was not sent. Review again after reconnecting.".into();
            }
        }
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(in crate::app::editor) fn delete_review_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.editor.delete_review.as_ref() else {
            return;
        };
        if self.editor.windows.main != Some(w.window_handle()) {
            return;
        }
        cx.stop_propagation();
        let mods = ev.keystroke.modifiers;
        if ev.is_held
            || ev.prefer_character_input
            || !w.is_window_active()
            || mods.alt
            || mods.control
            || mods.platform
            || mods.function
        {
            w.prevent_default();
            return;
        }
        if ev.keystroke.key == "escape" {
            let controls = draft.controls.clone();
            self.close_delete(&controls, false, w, cx);
        } else if ev.keystroke.key == "tab" {
            w.prevent_default();
            if draft.cancel.is_focused(w) && self.delete_ready() {
                w.focus(&draft.confirm, cx);
            } else {
                w.focus(&draft.cancel, cx);
            }
        }
        // Enter/Space use GPUI's native key-up click on the focused control.
    }

    pub(in crate::app::editor) fn delete_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let ready = self.delete_ready();
        let d = self.editor.delete_review.as_mut()?;
        if std::mem::take(&mut d.focus) || !ready && d.confirm.is_focused(w) {
            w.focus(&d.cancel, cx);
        }
        let scene = if d.target.scene.is_empty() {
            format!("Unsaved scene  /  {}", d.path)
        } else {
            d.path.clone()
        };
        let cancel = d.controls.clone();
        let mut buttons = shell::row().child(div().flex_1()).child(
            button("cancel-object-delete", "Cancel", MUTED)
                .track_focus(&d.cancel)
                .focus(|s| s.border_color(rgb(0x87afff)))
                .on_click(cx.listener(move |s, _, w, cx| s.close_delete(&cancel, false, w, cx))),
        );
        let note = if let Some(offer) = d.offer.as_ref().filter(|_| ready) {
            let confirm = d.controls.clone();
            buttons = buttons.child(
                button("confirm-object-delete", "Delete object", WARN)
                    .track_focus(&d.confirm)
                    .focus(|s| s.border_color(rgb(0xffba83)))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.close_delete(&confirm, true, w, cx)),
                    ),
            );
            let parent = if offer.parent.is_empty() {
                "Scene root"
            } else {
                &offer.parent
            };
            format!("Parent · {parent}\n{} components including Transform · No children\n\nThis changes the open scene. Unity Undo can restore the object. The scene stays unsaved.",offer.components)
        } else if !d.failed && d.offer.is_none() && self.editor.busy && self.editor.connected {
            "Checking the selected object in Unity…".into()
        } else if d.failed {
            "Unity could not verify this object. Check visibility and picking on the object and its parents, then check for children or protected components.".into()
        } else {
            "This review is no longer current. Cancel and review the selection again.".into()
        };
        let height = f32::from(w.viewport_size().height);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .capture_key_down(|ev, w, cx| {
                    // Prevent GPUI from arming a key-up click from an IME or a repeat.
                    if ev.is_held || ev.prefer_character_input || !w.is_window_active() {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                })
                .pt(px(if height < 420. { 6. } else { 72. }))
                .px_2()
                .flex()
                .justify_center()
                .items_start()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(440.))
                        .max_w_full()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .bg(rgb(0x202731))
                        .border_1()
                        .border_color(rgb(0x435672))
                        .child(if d.failed { "Delete unavailable" } else { "Delete this GameObject?" })
                        .child(
                            div()
                                .id("review-delete-details")
                                .max_h(px((height - 200.).clamp(64., 320.)))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    shell::label(d.target.name.clone())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .flex_none(),
                                )
                                .child(shell::label(scene).text_xs().flex_none())
                                .child(shell::label(note).flex_none()),
                        )
                        .child(buttons),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_editor_response_can_enable_delete() {
        let state = json!({"epoch":"a","treeRevision":7,"revision":4,"playing":false,
            "activeScene":"A","objectRename":true,"objectDeleteReview":1,
            "selection":{"id":"one","name":"Lamp","scene":"A","parent":"group","prefab":false},
            "deleteReview":{"id":"one","parent":"group","parentName":"Lights","componentCount":2,"token":"a".repeat(32)}});
        let target = Target::from_state(std::path::Path::new("fixture"), &state).unwrap();
        let review = target.delete_request(None);
        assert_eq!(review["action"], "reviewDelete");
        assert!(review.get("token").is_none());
        let token = target.offer(&state).unwrap().token;
        let confirm = target.delete_request(Some(&token));
        assert_eq!(confirm["action"], "deleteObject");
        assert_eq!(confirm["treeRevision"], 7);
        assert_eq!(confirm["id"], "one");
        for key in [
            "objectDeleteReview",
            "playing",
            "epoch",
            "revision",
            "treeRevision",
            "activeScene",
        ] {
            let mut changed = state.clone();
            changed[key] = Value::Null;
            assert!(target.offer(&changed).is_none(), "{key}");
        }
        for key in ["token", "componentCount", "parent", "id", "parentName"] {
            let mut changed = state.clone();
            changed["deleteReview"][key] = Value::Null;
            assert!(target.offer(&changed).is_none(), "{key}");
        }
        for key in ["id", "name", "scene", "parent", "prefab"] {
            let mut changed = state.clone();
            changed["selection"][key] = Value::Null;
            assert!(target.offer(&changed).is_none(), "{key}");
        }
    }
}
