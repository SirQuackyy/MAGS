//! One name draft belongs to one object in one snapshot. Retain the original
//! selection and revision even if a later Unity poll selects a similar object.
use super::*;
#[cfg(debug_assertions)]
mod check;
pub(super) mod delete;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, WARN},
    InputEvent, TextInput,
};

#[derive(Clone, Debug, PartialEq)]
struct Target {
    root: PathBuf,
    epoch: String,
    id: String,
    revision: u64,
    tree: u64,
    name: String,
    scene: String,
}
impl Target {
    fn from_state(root: &std::path::Path, state: &Value) -> Option<Self> {
        if state["playing"] != false || state["objectRename"] != true {
            return None;
        }
        let selected = &state["selection"];
        Some(Self {
            root: root.into(),
            epoch: state["epoch"].as_str().filter(|e| !e.is_empty())?.into(),
            id: selected["id"].as_str().filter(|id| !id.is_empty())?.into(),
            name: selected["name"].as_str()?.into(),
            scene: selected["scene"].as_str()?.into(),
            revision: state["revision"].as_u64()?,
            tree: state["treeRevision"].as_u64()?,
        })
    }
    fn request(&self, text: &str) -> Result<Value, &'static str> {
        let name = text.trim();
        if name.is_empty()
            || name.encode_utf16().count() > 255
            || text.chars().any(char::is_control)
        {
            return Err("Use one line with 1–255 characters.");
        }
        if name == self.name {
            return Err("Enter a different name.");
        }
        Ok(
            json!({"action":"rename","name":name,"id":self.id,"original":self.name,
            "expectedEpoch":self.epoch,"scene":self.scene,"treeRevision":self.tree,"revision":self.revision}),
        )
    }
}

pub(super) struct Draft {
    target: Target,
    input: Entity<TextInput>,
    focus: bool,
    error: Option<&'static str>,
}

impl Editor {
    fn rename_target(&self) -> Option<Target> {
        if !self.enabled
            || self.legacy
            || !self.connected
            || !self.modern
            || self.busy
            || self.capture
            || self.camera_drag.is_some()
            || self.drag.is_some()
            || self.resizing.is_some()
            || self.tree_revision != self.state["treeRevision"]
        {
            return None;
        }
        let target = Target::from_state(&self.link.as_ref()?.root, &self.state)?;
        self.rows
            .iter()
            .any(|row| {
                row["id"] == target.id && row["scene"] == target.scene && row["name"] == target.name
            })
            .then_some(target)
    }
}

impl StudioApp {
    pub(in crate::app) fn rename_open(&self) -> bool {
        self.editor.rename.is_some() || self.editor.delete_review.is_some() || self.editor.components.field_open()
    }

    pub(super) fn open_object_rename(&mut self, cx: &mut Context<Self>) {
        if !self.editor_visible()
            || !self.editor_unobstructed()
            || self.editor.panel != Panel::Hierarchy
            || !(self.tab == Tab::Home || self.editor.dock.scene_focus)
        {
            return;
        }
        let Some(target) = self.editor.rename_target() else {
            self.editor.message="Rename needs a current Hierarchy selection and a ready Unity Editor with rename support.".into();
            cx.notify();
            return;
        };
        let input = cx.new(|cx| {
            let mut f = TextInput::new(cx, "GameObject name", false);
            f.edit_selected_text(target.name.clone());
            f
        });
        cx.subscribe(&input, |app, field, ev: &InputEvent, cx| {
            if !app.editor.rename.as_ref().is_some_and(|d| d.input == field) {
                return;
            }
            match ev {
                InputEvent::Cancel => app.close_object_rename(cx),
                InputEvent::Submit(_) => app.confirm_object_rename(cx),
                _ => {}
            }
        })
        .detach();
        self.editor.rename = Some(Box::new(Draft {
            target,
            input,
            focus: true,
            error: None,
        }));
        cx.notify();
    }

    fn close_object_rename(&mut self, cx: &mut Context<Self>) {
        self.editor.rename = None;
        if let Some(main) = self.editor.windows.main {
            let focus = self.focus.clone();
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, w, cx| w.focus(&focus, cx));
            });
        }
        cx.notify();
    }

    fn confirm_object_rename(&mut self, cx: &mut Context<Self>) {
        let current = self.editor.rename_target();
        let Some(draft) = self.editor.rename.as_mut() else {
            return;
        };
        if current.as_ref() != Some(&draft.target) {
            draft.error = Some("The selection or hierarchy changed. Cancel and reopen Rename.");
            cx.notify();
            return;
        }
        if draft.input.read(cx).composition_pending() {
            return;
        }
        let request = match draft.target.request(&draft.input.read(cx).text) {
            Ok(args) => args,
            Err(msg) => {
                draft.error = Some(msg);
                cx.notify();
                return;
            }
        };
        self.editor.send(Operation::Objects(request));
        if self.editor.busy {
            self.close_object_rename(cx)
        } else if let Some(form) = self.editor.rename.as_mut() {
            form.error = Some("Unity did not accept the request. Check the connection.");
            cx.notify();
        }
    }

    pub(super) fn rename_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if self.editor.delete_review.is_some() {
            return self.delete_overlay(w, cx);
        }
        let draft = self.editor.rename.as_mut()?;
        if std::mem::take(&mut draft.focus) {
            w.focus(&draft.input.read(cx).focus_handle(), cx)
        }
        let scene = if draft.target.scene.is_empty() {
            "Unsaved scene"
        } else {
            &draft.target.scene
        };
        let description = format!("{}   ·   {}", scene, draft.target.name);
        let panel = div()
            .flex()
            .flex_col()
            .w(px(388.))
            .max_w_full()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(0x202731))
            .border_1()
            .border_color(rgb(0x435672))
            .child("Rename GameObject")
            .child(shell::label(description).truncate())
            .child(draft.input.clone())
            .when_some(draft.error, |d, msg| {
                d.child(div().text_xs().text_color(rgb(WARN)).child(msg))
            })
            .child(
                shell::row()
                    .child(shell::label("Enter applies · Esc cancels").text_xs())
                    .child(div().flex_1())
                    .child(
                        button("cancel-rename", "Cancel", MUTED)
                            .on_click(cx.listener(|s, _, _, cx| s.close_object_rename(cx))),
                    )
                    .child(
                        button("apply-rename", "Rename", ACCENT)
                            .on_click(cx.listener(|s, _, _, cx| s.confirm_object_rename(cx))),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(96.))
                .px_2()
                .flex()
                .justify_center()
                .items_start()
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_and_unicode_are_checked_before_rename() {
        let mut s = json!({"playing":false,"objectRename":true,"epoch":"a","revision":4,"treeRevision":7,
            "selection":{"id":"session:9","name":"Lamp","scene":""}});
        let root = std::path::Path::new("fixture");
        let original = Target::from_state(root, &s).unwrap();
        for bad in ["", " Lamp ", "x\ny", "\t", "\u{0000}"] {
            assert!(original.request(bad).is_err());
        }
        assert!(original.request(&"🎨".repeat(128)).is_err());
        let args = original.request("  港の灯  ").unwrap();
        assert_eq!(args["name"], "港の灯");
        assert_eq!(args["revision"], 4);
        assert_eq!(args["id"], "session:9");
        assert_eq!(args["scene"], "");
        for key in ["epoch", "revision", "treeRevision"] {
            let mut changed = s.clone();
            changed[key] = json!(44);
            assert_ne!(Target::from_state(root, &changed).as_ref(), Some(&original));
        }
        s["selection"]["id"] = json!("session:10");
        assert_ne!(Target::from_state(root, &s).as_ref(), Some(&original));
        s["objectRename"] = Value::Null;
        assert!(Target::from_state(root, &s).is_none());
    }
}
