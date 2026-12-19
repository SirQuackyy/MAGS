use super::*;

fn document_args(e: &Editor, tab: Tab) -> std::result::Result<Value, &'static str> {
    if !e.connected || !e.modern || e.state["sceneDocuments"] != 1 {
        return Err("New and Open Scene need an attached Unity Editor with scene dialog support.");
    }
    if !(tab == Tab::Home || e.dock.scene_focus)
        || !matches!(e.panel, Panel::Scene | Panel::Hierarchy | Panel::Inspector)
        || e.capture
        || e.drag.is_some()
        || e.camera_drag.is_some()
        || e.resizing.is_some()
        || e.components.field_open()
        || e.opening_unity
        || e.busy
        || e.save_unconfirmed
        || e.preview_gate.is_saving()
        || e.state["playing"] != false
        || e.tree_revision != e.state["treeRevision"]
        || !e.tree_revision.as_u64().is_some_and(|n| n > 0)
        || !e.state["revision"].as_u64().is_some_and(|n| n > 0)
        || !e.state["activeScene"].is_string()
        || !e.state["epoch"]
            .as_str()
            .is_some_and(|epoch| !epoch.is_empty())
        || !e.state["sceneSet"]
            .as_str()
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("Use the main stage in Edit Mode after Unity has finished the current action.");
    }
    Ok(
        json!({"sceneDocuments":1, "expectedEpoch":e.state["epoch"], "sceneSet":e.state["sceneSet"],
        "activeScene":e.state["activeScene"],"treeRevision":e.tree_revision,
        "revision":e.state["revision"],"id":e.state["selection"]["id"]}),
    )
}

fn scoped_document_args(e: &Editor, tab: Tab, cmd: Command) -> std::result::Result<Value, &'static str> {
    let mut args = document_args(e, tab)?;
    if cmd == Command::SaveAs {
        let scene = &e.state["documentScene"];
        if e.state["saveAsScope"] != 1 || !scene.is_string() {
            return Err("Select one scene object, or clear the selection to Save As the active scene.");
        }
        args["documentScene"] = scene.clone();
        args["saveAsScope"] = json!(1);
    }
    Ok(args)
}

impl StudioApp {
    // Palette dispatch can follow a deferred focus restoration. Re-read both
    // the GPUI owner and the scope shown when the command was chosen.
    pub(super) fn scene_document(&mut self, cmd: Command, cx: &mut Context<Self>) {
        if !self.editor_visible() || !self.editor_unobstructed() || self.editor.busy {
            return;
        }
        let Some(window) = cx.active_window() else {
            return;
        };
        let e = &mut self.editor;
        let args = match scoped_document_args(e, self.tab, cmd) {
            Ok(args) => args,
            Err(reason) => {
                if !e.save_unconfirmed {
                    e.message = reason.into();
                }
                cx.notify();
                return;
            }
        };
        let owner = Group::of(e.panel)
            .filter(|&group| e.detached(group))
            .map(|group| e.windows.panes[group as usize].as_ref().map(|p| p.handle))
            .unwrap_or(e.windows.main);
        if owner != Some(window) {
            return;
        }
        let session = e.keys.clone();
        let panel = e.panel;
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, w, cx| {
                let _ = view.update(cx, |s, cx| {
                    if !w.is_window_active()
                        || !s.editor_visible()
                        || !s.editor_focus(w)
                        || !s.pane_focus(w).is_focused(w)
                        || s.editor.panel != panel
                        || !Arc::ptr_eq(&s.editor.keys, &session)
                        || scoped_document_args(&s.editor, s.tab, cmd).as_ref() != Ok(&args)
                    {
                        return;
                    }
                    let project = s.backend.studio();
                    if !attached_project(
                        project.as_ref().map(|p| p.paths.root.as_path()),
                        s.editor.lab.as_deref(),
                        s.editor.link.as_ref().map(|l| l.root.as_path()),
                    ) {
                        s.editor.message =
                            "Reconnect to the active project before changing scenes.".into();
                        cx.notify();
                        return;
                    }
                    s.watch_document_focus(w, cx);
                    s.editor.object(
                        match cmd {
                            Command::NewScene => "newScene",
                            Command::OpenScene => "openScene",
                            Command::SaveAs => "saveAs",
                            _ => unreachable!("other commands do not open a scene dialog"),
                        },
                        args,
                    );
                    cx.notify();
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Editor {
        Editor {
            connected: true,
            modern: true,
            panel: Panel::Scene,
            tree_revision: json!(7),
            state: json!({"sceneDocuments":1,"epoch":"fixture","activeScene":"","revision":9,"playing":false,
                "sceneSet":"a".repeat(32),"treeRevision":7,"selection":{"id":"session-object"}}),
            ..Editor::default()
        }
    }

    #[test]
    fn scene_documents_require_ready_focused_versioned_snapshot() {
        let e = scene();
        let args = document_args(&e, Tab::Home).unwrap();
        assert_eq!(args["id"], "session-object");
        assert_eq!(args["revision"], 9);
        assert_eq!(args["activeScene"], "");
        assert!(args.get("path").is_none());
        assert!(document_args(&e, Tab::Workspace).is_err());
        for panel in [Panel::Game, Panel::Project, Panel::Console] {
            let mut e = scene();
            e.panel = panel;
            assert!(document_args(&e, Tab::Home).is_err());
        }
        for key in [
            "sceneDocuments",
            "sceneSet",
            "activeScene",
            "playing",
            "revision",
            "treeRevision",
            "epoch",
        ] {
            let mut e = scene();
            e.state[key] = Value::Null;
            assert!(document_args(&e, Tab::Home).is_err(), "{key}");
        }
        for change in [0, 1, 2, 3, 4, 5, 6, 7] {
            let mut e = scene();
            match change {
                0 => e.state["playing"] = json!(true),
                1 => e.capture = true,
                2 => e.busy = true,
                3 => e.save_unconfirmed = true,
                4 => e.connected = false,
                5 => e.modern = false,
                6 => e.tree_revision = json!(8),
                _ => e.preview_gate = PreviewGate::saving(),
            }
            assert!(document_args(&e, Tab::Home).is_err());
        }
    }

    #[test]
    fn guarded_save_as_uses_the_displayed_target_and_refuses_an_ambiguous_scene() {
        let mut e = scene();
        assert!(scoped_document_args(&e, Tab::Home, Command::SaveAs).is_err());
        e.state["saveAsScope"] = json!(1);
        assert!(scoped_document_args(&e, Tab::Home, Command::SaveAs).is_err());
        e.state["documentScene"] = json!("Assets/Selected Scene.unity");
        let args = scoped_document_args(&e, Tab::Home, Command::SaveAs).unwrap();
        assert_eq!(args["saveAsScope"], 1);
        assert_eq!(args["documentScene"], "Assets/Selected Scene.unity");
        assert_eq!(args["activeScene"], "");
        assert!(args.get("path").is_none());
        assert!(scoped_document_args(&e, Tab::Home, Command::OpenScene).unwrap()
            .get("documentScene").is_none());
    }

    #[test]
    fn scene_documents_hold_camera_and_replace_old_hierarchy_on_verified_snapshot() {
        let (send, ops) = async_channel::bounded(1);
        let mut e = scene();
        e.link = Some(Connection {
            root: PathBuf::new(),
            send,
            updates: async_channel::bounded(1).1,
            frames: async_channel::bounded(1).1,
            game: async_channel::bounded(1).1,
        });
        e.still = Some("previous.png".into());
        e.object("openScene", document_args(&e, Tab::Home).unwrap());
        let (op, start) = ops.try_recv().unwrap();
        assert!(
            matches!(op,Operation::Objects(ref v) if v["action"]=="openScene" && v["expectedEpoch"]=="fixture")
        );
        assert!(e.busy && e.preview_gate.is_saving());
        e.object("newScene", json!({}));
        assert!(ops.try_recv().is_err());
        e.received(Reply::SceneReady {
            action: "openScene",
            snapshot: json!({"rows":[],"limited":false,
            "revision":10,"treeRevision":8,"activeScene":"Assets/Pier.unity"}),
            preview: PreviewGate::resumed(44),
            message: "Scene opened in Unity",
            changed: true,
            start,
        });
        assert!(!e.busy && e.still.is_none() && e.rows.is_empty());
        assert_eq!(e.tree_revision, 8);
        assert!(!e.preview_gate.accepts(44) && e.preview_gate.accepts(45));
        assert_eq!(e.state["activeScene"], "Assets/Pier.unity");
        assert!(ops.try_recv().is_err());
    }
}
