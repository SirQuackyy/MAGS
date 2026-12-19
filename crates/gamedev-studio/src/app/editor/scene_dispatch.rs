//! Desktop-only provenance for queued selection and camera requests. Never
//! put a project handle or an activation token on the Unity wire.
use super::*;
use std::path::Path;
use std::sync::{Mutex, Weak};

pub(super) fn same_project<T>(
    root: &Path,
    lab: Option<&Path>,
    original: Option<&Weak<T>>,
    current: Option<(&Path, &Arc<T>)>,
) -> bool {
    match (lab, original, current) {
        (Some(disposable), None, None) => disposable == root,
        (None, Some(owner), Some((active_root, active))) => {
            active_root == root && owner.ptr_eq(&Arc::downgrade(active))
        }
        _ => false,
    }
}

pub(super) fn snap_request(args: &Value) -> bool {
    matches!(args["action"].as_str(), Some("snapQuery" | "snapCommit"))
        || (args["action"] == "begin" && (args.get("snapProbe").is_some() || args.get("snapEdit").is_some()))
}

pub(super) fn scoped_save_as(args: &Value) -> bool {
    args["action"] == "saveAs" && args["saveAsScope"] == 1
}

pub(super) fn save_as_rejection(error: &anyhow::Error) -> Option<&'static str> {
    match error.to_string().lines().next()? {
        "unity bridge error: Scene changed before Save As" => Some("Scene changed. Refresh before using Save As."),
        "unity bridge error: Choose an unused path in Assets for Save As" => Some("Choose an unused path in Assets for Save As."),
        _ => None,
    }
}

pub(super) fn scoped(op: &Operation) -> bool {
    matches!(op, Operation::BuildOrder(_)) || matches!(op, Operation::Objects(args)
        if scoped_save_as(args) || snap_request(args) || matches!(args["action"].as_str(), Some("select" | "selectGroup" | "editGroupLights" | "editGroupBoolean" | "hierarchyView" | "hierarchyMove" | "pick" | "frame" | "handleMode" | "alignToView" | "inspect" | "reviewDelete" | "deleteObject"))
        || matches!(args["action"].as_str(), Some("begin" | "commit")))
}

#[derive(Clone, Default)]
pub(super) struct SceneFocus(Arc<Mutex<Option<Instant>>>, Arc<Mutex<Option<Instant>>>);

impl SceneFocus {
    pub(super) fn take_document(&self, queued: Instant) -> bool {
        self.1.lock().ok().and_then(|mut armed| armed.take())
            .is_some_and(|at| at <= queued && at.elapsed() <= Duration::from_millis(500))
    }

    // Re-activating a window permits a new command, never one queued before
    // a blur. The queue's existing monotonic timestamp is the dispatch ticket.
    fn changed(&self, active: bool, at: Instant) {
        if let Ok(mut since) = self.0.lock() {
            *since = active.then_some(at);
        }
    }

    pub(super) fn validate(&self, args: &Value, queued: Instant) -> Result<()> {
        // Ordinary Frame can also originate in a detached Hierarchy.
        let align = args["action"] == "alignToView";
        let snap = snap_request(args);
        if align || snap {
            ensure!(
                queued.elapsed() <= Duration::from_millis(150),
                "Scene request expired. Check the displayed camera pose."
            );
        }
        if align || snap
            || args["action"] == "deleteObject"
            || (args["action"] == "frame" && args.get("follow").is_some())
        {
            ensure!(
                self.0
                    .lock()
                    .is_ok_and(|since| since.is_some_and(|at| at <= queued)),
                "Scene focus changed. Use the active Scene window."
            );
        }
        Ok(())
    }
}

impl StudioApp {
    // A queued scene change belongs to one activation of exactly one pane.
    // Switching focus consumes the ticket, including blur then re-activation.
    pub(super) fn watch_document_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let owner = self.pane_focus(w);
        let activation = self.editor.scene_focus.1.clone();
        let blur = activation.clone();
        if let Ok(mut armed) = activation.lock() {
            *armed = Some(Instant::now());
        }
        self.editor.document_watch = Some([
            cx.observe_window_activation(w, move |_, _, _| {
                if let Ok(mut armed) = activation.lock() { *armed = None; }
            }),
            cx.on_blur(&owner, w, move |_, _, _| {
                if let Ok(mut armed) = blur.lock() { *armed = None; }
            }),
        ]);
    }

    pub(super) fn watch_scene_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.editor.scene_watch.is_some() && self.editor.windows.main == Some(w.window_handle())
        {
            return;
        }
        let active = self.editor.scene_focus.clone();
        active.changed(w.is_window_active(), Instant::now());
        let blur = active.clone();
        self.editor.scene_watch = Some([
            cx.observe_window_activation(w, move |app, w, cx| {
                active.changed(w.is_window_active(), Instant::now());
                if !w.is_window_active() {
                    app.editor.release_movement();
                    let tool_canceled = app.editor.dock.cancel_main_drag_from(w.window_handle());
                    let hierarchy_canceled = app.editor.tree.cancel_move_review();
                    if app.editor.cancel_split_resize() || tool_canceled || hierarchy_canceled {
                        cx.notify();
                    }
                }
                if !w.is_window_active() && app.editor.delete_review.take().is_some() {
                    app.editor.message =
                        "Delete review cancelled when the window lost focus.".into();
                    w.focus(&app.focus, cx);
                    cx.notify();
                }
            }),
            cx.on_blur(&self.focus, w, move |app, w, cx| {
                app.editor.release_movement();
                app.editor.cancel_mesh_snap();
                let tool_canceled = app.editor.dock.cancel_main_drag_from(w.window_handle());
                if app.editor.cancel_split_resize() || tool_canceled {
                    cx.notify();
                }
                blur.changed(w.is_window_active(), Instant::now());
            }),
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_follow_and_selection_reject_a_same_path_replacement() {
        let root = Path::new("fixture");
        let other = Path::new("another");
        let original = Arc::new(());
        let replaced = Arc::new(());
        let owner = Arc::downgrade(&original);
        for args in [
            json!({"action":"frame","follow":true}),
            json!({"action":"frame","follow":false}),
            json!({"action":"frame"}),
            json!({"action":"select"}),
            json!({"action":"selectGroup"}),
            json!({"action":"editGroupLights"}),
            json!({"action":"hierarchyView"}),
            json!({"action":"alignToView"}),
            json!({"action":"begin","snapProbe":1}),
            json!({"action":"begin"}),
            json!({"action":"commit","field":"light"}),
            json!({"action":"snapQuery"}),
            json!({"action":"pick"}),
            json!({"action":"reviewDelete"}),
            json!({"action":"deleteObject"}),
        ] {
            assert!(scoped(&Operation::Objects(args)));
        }
        assert!(same_project(
            root,
            None,
            Some(&owner),
            Some((root, &original))
        ));
        assert!(!same_project(
            root,
            None,
            Some(&owner),
            Some((root, &replaced))
        ));
        assert!(!same_project(
            root,
            None,
            Some(&owner),
            Some((other, &original))
        ));
        assert!(!same_project(root, None, Some(&owner), None));
        assert!(same_project::<()>(root, Some(root), None, None));
        assert!(!same_project(
            root,
            Some(root),
            None,
            Some((root, &replaced))
        ));
    }

    #[test]
    fn scene_documents_expires_on_blur_timeout_or_second_delivery() {
        let f = SceneFocus::default();
        let now = Instant::now();
        assert!(!f.take_document(now));
        *f.1.lock().unwrap() = Some(now);
        assert!(f.take_document(now));
        assert!(!f.take_document(now));
        *f.1.lock().unwrap() = Some(now + Duration::from_millis(1));
        assert!(!f.take_document(now));
        *f.1.lock().unwrap() = Some(now - Duration::from_secs(1));
        assert!(!f.take_document(now));
    }

    #[test]
    fn queued_delete_cannot_cross_a_window_or_focus_change() {
        let focus = SceneFocus::default();
        let worker = focus.clone();
        let args = json!({"action":"deleteObject"});
        let t = Instant::now();
        assert!(worker.validate(&args, t).is_err());
        focus.changed(true, t);
        assert!(worker.validate(&args, t).is_ok());
        focus.changed(false, t);
        assert!(worker.validate(&args, t).is_err());
        focus.changed(true, t + Duration::from_millis(1));
        assert!(worker.validate(&args, t).is_err());
    }

    #[test]
    fn geometry_probes_expire_even_when_the_window_is_reactivated() {
        for args in [json!({"action":"begin","snapProbe":1}), json!({"action":"snapQuery"}),
            json!({"action":"begin","snapEdit":1}), json!({"action":"snapCommit"})] {
            let focus = SceneFocus::default();
            let t = Instant::now();
            assert!(focus.validate(&args, t).is_err());
            focus.changed(true, t - Duration::from_secs(1));
            assert!(focus.validate(&args, t).is_ok());
            assert!(focus.validate(&args, t - Duration::from_millis(200)).is_err());
            focus.changed(false, t);
            focus.changed(true, t + Duration::from_millis(1));
            assert!(focus.validate(&args, t).is_err());
        }
    }

    #[test]
    fn alignment_expires_and_cannot_cross_blur_or_reactivation() {
        let focus = SceneFocus::default();
        let args = json!({"action":"alignToView"});
        let t = Instant::now();
        assert!(focus.validate(&args, t).is_err());
        focus.changed(true, t - Duration::from_secs(1));
        assert!(focus.validate(&args, t).is_ok());
        assert!(focus
            .validate(&args, t - Duration::from_millis(200))
            .is_err());
        focus.changed(false, t);
        assert!(focus.validate(&args, t).is_err());
        focus.changed(true, t + Duration::from_millis(1));
        assert!(focus.validate(&args, t).is_err());
    }

    #[test]
    fn queued_follow_cannot_cross_blur_deactivation_or_reactivation() {
        let focus = SceneFocus::default();
        let worker = focus.clone();
        let t = Instant::now();
        let at = |tick| t + Duration::from_millis(tick);
        let lock = json!({"action":"frame", "follow":true});
        let unlock = json!({"action":"frame", "follow":false});
        assert!(worker.validate(&lock, t).is_err());
        focus.changed(true, at(1));
        assert!(worker.validate(&lock, at(2)).is_ok());
        focus.changed(false, at(3));
        assert!(worker.validate(&lock, at(2)).is_err());
        assert!(worker.validate(&unlock, at(4)).is_err());
        assert!(worker.validate(&json!({"action":"frame"}), at(4)).is_ok());
        focus.changed(true, at(5));
        assert!(worker.validate(&lock, at(2)).is_err());
        assert!(worker.validate(&unlock, at(6)).is_ok());
        focus.changed(true, at(7)); // The main pane blurred into a text field.
        assert!(worker.validate(&unlock, at(6)).is_err());
        assert!(worker.validate(&lock, at(8)).is_ok());
    }
}
