use super::*;

const OP: &str = "hierarchyMove";
const STALE: &str = "Hierarchy changed. Choose the object and destination again.";

#[derive(Clone, PartialEq)]
pub(super) struct Review {
    snapshot: u64,
    source: Value,
    destination: Option<String>,
}

fn source(e: &Editor) -> Option<Value> {
    if e.state[OP] != 1
        || e.busy
        || e.drag.is_some()
        || e.camera_drag.is_some()
        || e.capture
        || e.tree.search.is_some()
        || e.tree.scene_cursor.is_some()
        || e.detached(Group::Hierarchy)
        || e.showing_reference()
    {
        return None;
    }
    let flags = visibility::flags(e).ok()?;
    let state = &e.state;
    let selection = &state["selection"];
    let id = key(selection);
    let i = e.tree.index(id)?;
    if flags["pickingDisabled"] != false
        || flags["hidden"] != false
        || selection["prefab"] != false
        || selection["hierarchyIssue"].is_string()
        || !e.tree.exposed(i)
    {
        return None;
    }
    Some(json!({
        "id":id, "expectedEpoch":state["epoch"], "revision":state["revision"],
        "treeRevision":state["treeRevision"], "sceneSet":state["sceneSet"], "scene":selection["scene"],
        "expected":flags,
    }))
}

fn request(e: &Editor, mode: &str, target: &str) -> Option<Value> {
    let mut args = source(e)?;
    let i = e.tree.index(key(&args))?;
    let node = &e.tree.nodes[i];
    let parent = match node.parent {
        Some(p) => e.tree.nodes[p].id.as_str(),
        None => "",
    };
    if e.state["selection"]["parent"] != parent {
        return None;
    }
    let destination = match mode {
        "root" if node.parent.is_some() => "",
        "up" | "down" => {
            let mut siblings = e
                .tree
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.parent == node.parent && n.group == node.group);
            let (next, sibling) = if mode == "up" {
                siblings.rev().skip_while(|(j, _)| *j != i).nth(1)?
            } else {
                siblings.find(|(j, _)| *j == i)?;
                siblings.next()?
            };
            valid_destination(e, next, sibling)?;
            sibling.id.as_str()
        }
        "under" => {
            let next = e.tree.index(target)?;
            valid_parent(e, i, next)?;
            target
        }
        _ => return None,
    };
    args["mode"] = json!(mode);
    args["destination"] = json!(destination);
    args["resultParent"] = json!(match mode {
        "root" => "",
        "under" => destination,
        _ => parent,
    });
    Some(args)
}

fn valid_parent(e: &Editor, source: usize, index: usize) -> Option<()> {
    let node = &e.tree.nodes[source];
    let candidate = &e.tree.nodes[index];
    if index == source || node.parent == Some(index) || candidate.group != node.group {
        return None;
    }
    let mut ancestor = candidate.parent;
    while let Some(current) = ancestor {
        if current == source {
            return None;
        }
        ancestor = e.tree.nodes[current].parent;
    }
    valid_destination(e, index, candidate)
}

fn valid_destination(e: &Editor, index: usize, node: &Node) -> Option<()> {
    (node.id.starts_with("GlobalObjectId_V1-2-")
        && e.rows
            .get(index)
            .is_some_and(|r| key(r) == node.id && r["prefab"] == false)
        && e.tree.exposed(index))
    .then_some(())
}

impl Hierarchy {
    fn exposed(&self, index: usize) -> bool {
        let node = &self.nodes[index];
        if self.closed.contains(&self.scenes[node.group].path) {
            return false;
        }
        let mut ancestor = node.parent;
        while let Some(current) = ancestor {
            let parent = &self.nodes[current];
            if self.folded.contains(&parent.id) {
                return false;
            }
            ancestor = parent.parent;
        }
        true
    }

    pub(in crate::app::editor) fn cancel_move_review(&mut self) -> bool {
        self.move_review.take().is_some()
    }

    pub(super) fn proposed_parent(&self, id: &str) -> bool {
        self.move_review
            .as_ref()
            .and_then(|r| r.destination.as_deref())
            == Some(id)
    }
}

impl StudioApp {
    pub(super) fn choose_hierarchy_parent(
        &mut self,
        id: &str,
        snapshot: u64,
        event: &gpui::ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let e = &mut self.editor;
        let Some(review) = e.tree.move_review.as_ref() else {
            return false;
        };
        if snapshot != review.snapshot
            || e.tree.snapshot != snapshot
            || source(e).as_ref() != Some(&review.source)
        {
            e.tree.cancel_move_review();
            e.message = e.with_save_notice(STALE.into());
        } else if w.is_window_active()
            && self.editor_visible()
            && self.editor_unobstructed()
            && event.modifiers() == Default::default()
            && event.click_count() == 1
        {
            let e = &mut self.editor;
            if request(e, "under", id).is_some() {
                if let Some(review) = e.tree.move_review.as_mut() {
                    review.destination = Some(id.into());
                }
            } else {
                e.message = e
                    .with_save_notice("Choose another editable object in the active scene.".into());
            }
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
}

impl Editor {
    pub(super) fn move_review_keys(&mut self, cmd: Command) -> bool {
        let Some(review) = self.tree.move_review.as_ref() else {
            return false;
        };
        if self.tree.snapshot != review.snapshot || source(self).as_ref() != Some(&review.source) {
            self.tree.cancel_move_review();
            return true;
        }
        let Command::Row(up) = cmd else {
            return true;
        };
        let Some(selected) = self.tree.index(key(&review.source)) else {
            return true;
        };
        let current = review
            .destination
            .as_deref()
            .and_then(|id| self.tree.index(id))
            .unwrap_or(selected);
        let mut candidates = self.tree.visible("").into_iter().filter(|&i| {
            (if up { i < current } else { i > current })
                && valid_parent(self, selected, i).is_some()
        });
        if let Some(index) = if up {
            candidates.next_back()
        } else {
            candidates.next()
        } {
            let id = self.tree.nodes[index].id.clone();
            if let Some(review) = self.tree.move_review.as_mut() {
                review.destination = Some(id);
            }
        }
        true
    }

    pub(in crate::app::editor) fn hierarchy_move_receipt(&mut self, args: &Value) {
        let state = &self.state;
        let receipt = &state["hierarchyMoveReceipt"];
        let confirmed = state["epoch"] == args["expectedEpoch"]
            && state["sceneSet"] == args["sceneSet"]
            && state["activeScene"] == args["scene"]
            && state["selection"]["id"] == args["id"]
            && state["selection"]["parent"] == args["resultParent"]
            && receipt["id"] == args["id"]
            && receipt["mode"] == args["mode"]
            && receipt["destination"] == args["destination"]
            && receipt["parent"] == args["resultParent"]
            && receipt["sibling"].is_u64()
            && state["treeRevision"]
                .as_u64()
                .zip(args["treeRevision"].as_u64())
                .is_some_and(|(a, b)| a > b)
            && state["revision"]
                .as_u64()
                .zip(args["revision"].as_u64())
                .is_some_and(|(a, b)| a > b);
        self.message = self.with_save_notice(if confirmed {
            "Moved in Unity · Undo in Unity or MAGS".into()
        } else {
            "Move unconfirmed. Check Unity before moving again.".into()
        });
    }
}

#[derive(Clone)]
enum Action {
    Cancel,
    Choose(Value),
    Apply(Value),
}

fn button(
    e: &Editor,
    id: &'static str,
    caption: impl Into<SharedString>,
    hint: &'static str,
    action: Option<Action>,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let control = row()
        .id(id)
        .justify_center()
        .rounded_sm()
        .px_1()
        .h(px(23.))
        .bg(rgb(0x293344))
        .tooltip(crate::app::perf::tip(hint.to_owned()))
        .child(div().min_w_0().truncate().child(caption.into()));
    let Some(action) = action else {
        return control.opacity(0.55);
    };
    let owner = e.keys.clone();
    let snapshot = e.tree.snapshot;
    let review = e.tree.move_review.clone();
    let activate = move |app: &mut StudioApp, w: &mut Window, cx: &mut Context<StudioApp>| {
        if !w.is_window_active()
            || !app.editor_visible()
            || !app.editor_unobstructed()
            || !Arc::ptr_eq(&owner, &app.editor.keys)
            || review != app.editor.tree.move_review
        {
            return;
        }
        let editor = &mut app.editor;
        match &action {
            Action::Cancel => {
                editor.tree.cancel_move_review();
            }
            Action::Choose(shown)
                if editor.tree.snapshot == snapshot && source(editor).as_ref() == Some(shown) =>
            {
                editor.tree.move_review = Some(Review {
                    snapshot,
                    source: shown.clone(),
                    destination: None,
                });
                w.focus(&app.pane_focus(w), cx);
                app.editor.focus_hierarchy();
            }
            Action::Apply(shown)
                if editor.tree.snapshot == snapshot
                    && request(
                        editor,
                        shown["mode"].as_str().unwrap_or_default(),
                        shown["destination"].as_str().unwrap_or_default(),
                    )
                    .as_ref()
                        == Some(shown) =>
            {
                let mut args = shown.clone();
                args["issuedMs"] = json!(now());
                editor.tree.cancel_move_review();
                w.focus(&app.pane_focus(w), cx);
                app.watch_document_focus(w, cx);
                app.editor.focus_hierarchy();
                app.editor.object(OP, args);
            }
            _ => {
                editor.tree.cancel_move_review();
                editor.message = editor.with_save_notice(STALE.into());
            }
        }
        cx.notify();
    };
    let key_activate = activate.clone();
    measured(e, id, control)
        .tab_index(0)
        .cursor_pointer()
        .focus(|d| d.border_1().border_color(rgb(0x83b2ff)))
        .hover(|d| d.bg(rgb(0x385789)))
        .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, w, cx| {
            if matches!(ev.keystroke.key.as_str(), "enter" | "space")
                && ev.keystroke.modifiers == Default::default()
            {
                cx.stop_propagation();
                if !ev.is_held && !ev.prefer_character_input {
                    key_activate(app, w, cx);
                }
            }
        }))
        .on_click(cx.listener(move |app, _, w, cx| {
            cx.stop_propagation();
            activate(app, w, cx);
        }))
}

pub(super) fn bar(e: &Editor, visible: &[usize], cx: &mut Context<StudioApp>) -> Option<Div> {
    let id = key(&e.state["selection"]);
    if e.state[OP] != 1 || !visible.contains(&e.tree.index(id)?) || e.detached(Group::Hierarchy) {
        return None;
    }
    let toolbar = strip().gap_1().min_w_0().overflow_hidden();
    if let Some(review) = &e.tree.move_review {
        let dest = review.destination.as_deref().unwrap_or_default();
        let proposal = request(e, "under", dest).filter(|_| {
            review.snapshot == e.tree.snapshot && source(e).as_ref() == Some(&review.source)
        });
        let caption = e
            .tree
            .index(dest)
            .and_then(|index| {
                proposal.as_ref()?;
                Some(format!("Move under {}", e.tree.nodes[index].label))
            })
            .unwrap_or_else(|| "Pick parent · ↑ ↓".into());
        return Some(
            toolbar
                .child(
                    button(
                        e,
                        "move-under-confirm",
                        caption,
                        "Move the selected object under the chosen parent.",
                        proposal.map(Action::Apply),
                        cx,
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(
                    button(
                        e,
                        "move-under-cancel",
                        "Cancel",
                        "Cancel without changing Unity.",
                        Some(Action::Cancel),
                        cx,
                    )
                    .flex_none(),
                ),
        );
    }
    Some(
        toolbar
            .child(label("Move").flex_1().min_w_0().truncate())
            .child(button(
                e,
                "move-up",
                "↑",
                "Move above the previous sibling.",
                request(e, "up", "").map(Action::Apply),
                cx,
            ))
            .child(button(
                e,
                "move-down",
                "↓",
                "Move below the next sibling.",
                request(e, "down", "").map(Action::Apply),
                cx,
            ))
            .child(button(
                e,
                "move-root",
                "Root",
                "Move to the active scene root.",
                request(e, "root", "").map(Action::Apply),
                cx,
            ))
            .child(button(
                e,
                "move-under",
                "Parent…",
                "Choose a new parent in Hierarchy.",
                source(e).map(Action::Choose),
                cx,
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Editor, Vec<String>) {
        let scene = "Assets/Pier.unity";
        let epoch = "ad448c894564406bba6e9b7a4f60bc75";
        let ids: Vec<_> = (101..108)
            .map(|i| format!("GlobalObjectId_V1-2-94f4b94b4a93e66373ce9263d38f27b4-{i}-0"))
            .collect();
        let rows: Vec<_> = [
            ("Shelf", 0, scene), ("Lantern", 1, scene), ("Child", 2, scene),
            ("Lantern", 1, scene), ("Display", 0, scene), ("Spare", 0, scene),
            ("Display", 0, "Assets/Elsewhere.unity"),
        ].into_iter().zip(&ids).map(|((name,depth,scene),id)|
            json!({"name":name,"id":id,"scene":scene,"depth":depth,"prefab":false})
        ).collect();
        let mut selection = rows[1].clone();
        selection["parent"] = json!(ids[0]);
        let mut e = Editor {
            connected: true,
            modern: true,
            tree_revision: json!(9),
            rows,
            state: json!({"epoch":epoch,"revision":7,"selection":selection,"playing":false,"paused":false,
                "activeScene":scene,"treeRevision":9,"sceneSet":"aa23f5624a864cafbf17418c1aa1bc5c","hierarchyMove":1,
                "hierarchyView":{"version":1,"generation":11,"id":ids[1],"objectKey":format!("{epoch}.17"),
                "parent":format!("{epoch}.16"),"hidden":false,"pickingDisabled":false,"reason":""}}),
            ..Default::default()
        };
        e.tree.rebuild(&e.rows, false);
        (e, ids)
    }

    #[test]
    fn moves_pin_the_exact_sibling_scene_and_parent() {
        let (mut e, ids) = fixture();
        assert!(request(&e, "up", "").is_none());
        let down = request(&e, "down", "").unwrap();
        assert_eq!(down["id"], ids[1]);
        assert_eq!(down["destination"], ids[3]);
        assert_eq!(down["resultParent"], ids[0]);
        assert_eq!(request(&e, "root", "").unwrap()["resultParent"], "");
        assert_eq!(
            request(&e, "under", &ids[4]).unwrap()["resultParent"],
            ids[4]
        );
        for i in [0, 1, 2, 6] {
            assert!(request(&e, "under", &ids[i]).is_none());
        }
        e.rows[3]["prefab"] = json!(true);
        assert!(request(&e, "down", "").is_none());
        e.state["treeRevision"] = json!(10);
        assert!(request(&e, "root", "").is_none());
    }

    #[test]
    fn keyboard_parent_review_never_retargets_unity_selection() {
        let (mut e, ids) = fixture();
        e.tree.move_review = Some(Review {
            snapshot: e.tree.snapshot,
            source: source(&e).unwrap(),
            destination: None,
        });
        assert!(e.move_review_keys(Command::Row(false)));
        assert!(e.tree.proposed_parent(&ids[3]));
        assert!(e.move_review_keys(Command::Row(false)));
        assert!(e.tree.proposed_parent(&ids[4]));
        assert_eq!(key(&e.state["selection"]), ids[1]);
        e.state["revision"] = json!(8);
        assert!(e.move_review_keys(Command::Row(false)));
        assert!(e.tree.move_review.is_none());
    }
}
