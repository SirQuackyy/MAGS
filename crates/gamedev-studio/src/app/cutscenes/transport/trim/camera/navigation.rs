//! Keyboard, menu and palette commands inspect the same shot clock as the
//! ruler. Seeking never retimes the selected key or consumes draft history.
use super::*;

impl Session {
    pub(super) fn shortcut(&self, command: Command) -> Option<Action> {
        if self.review.is_some() || self.exact.is_some() || self.drag.is_some() {
            return None;
        }
        let f = &self.frame;
        match command {
            Command::CameraFrame(next) => {
                panel::step_time(f.cursor, self.duration, next).map(Action::Seek)
            }
            Command::CameraCue(next) => self.adjacent_cue(!next).map(Action::Cue),
            Command::InsertCameraKey
                if f.keys.len() < MAX_CAMERA_KEYS && f.free(f.cursor, false) =>
            {
                Some(Action::Insert)
            }
            Command::MoveCameraKey
                if f.keys.get(f.selected)?.t != f.cursor && f.free(f.cursor, true) =>
            {
                Some(Action::Move)
            }
            _ => None,
        }
    }
}

impl Transport {
    fn camera_action(&self, command: Command) -> Option<Action> {
        if self.dragging || self.mix.open || self.started.is_some() || self.source.is_none() {
            return None;
        }
        let draft = self.draft.as_ref()?;
        if draft.stale {
            return None;
        }
        draft.camera()?.shortcut(command)
    }
}

impl StudioApp {
    pub(in crate::app) fn camera_shortcut_available(
        &self,
        command: Command,
        cx: &gpui::App,
    ) -> bool {
        let ui = &self.cutscene_ui;
        let Some(revision) = &ui.revision else {
            return false;
        };
        ui.busy.is_none()
            && ui.animator_link.is_none()
            && ui.current(revision)
            && ui.loaded_root == self.output_root()
            && ui.same_engine(self.backend.studio().as_ref())
            && ui.editor.as_ref().is_none_or(|e| {
                e.base == *revision && !e.dirty(cx) && !e.field.read(cx).composition_pending()
            })
            && ui
                .transport
                .source
                .as_ref()
                .is_some_and(|(_, rel, _)| rel == &revision.rel)
            && ui
                .transport
                .draft
                .as_ref()
                .is_some_and(|d| d.base() == revision.bytes.as_ref())
            && ui.transport.camera_action(command).is_some()
    }

    pub(in crate::app) fn camera_shortcut(&mut self, command: Command, cx: &mut Context<Self>) {
        let ui = &mut self.cutscene_ui;
        // The periodic scan may not have seen a concurrent script edit yet.
        // Only recheck disk for an actual edit, never on paint or navigation.
        if matches!(command, Command::InsertCameraKey | Command::MoveCameraKey) {
            let Some(root) = ui.loaded_root.as_deref() else {
                return;
            };
            if !ui.transport.editing(root) {
                return;
            }
            if ui.transport.draft.as_ref().is_some_and(|d| d.stale) {
                cx.notify();
                return;
            }
        }
        if let Some(action) = ui.transport.camera_action(command) {
            self.cue_action(Act::Key(action), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{timeline, BODY};
    use super::*;

    fn camera(t: &Transport) -> &Session {
        t.draft.as_ref().and_then(Draft::camera).unwrap()
    }

    fn press(t: &mut Transport, command: Command) {
        let action = t.camera_action(command).unwrap();
        t.adjust_camera(action).unwrap();
    }

    #[test]
    fn cues_at_one_timestamp_are_distinct_and_playhead_seeks_preserve_redo() {
        use Command::*;
        let (_dir, path, mut t) = timeline(BODY, Lane::Voice);
        assert!(t.camera_action(CameraFrame(true)).is_none());
        t.arm_camera(None).unwrap();
        assert_eq!(camera(&t).current_cue(), Some(1));
        press(&mut t, CameraCue(false));
        assert_eq!(camera(&t).current_cue(), Some(0));
        assert!(t.camera_action(CameraCue(false)).is_none());
        for index in 1..=3 {
            press(&mut t, CameraCue(true));
            assert_eq!(camera(&t).current_cue(), Some(index));
            assert_eq!(camera(&t).frame.cursor, 0.117);
        }
        press(&mut t, CameraFrame(false));
        assert_eq!(camera(&t).frame.cursor, 0.1);
        assert_eq!(camera(&t).current_cue(), None);
        assert_eq!(camera(&t).frame.selected, 0);
        assert!(camera(&t).undo.is_empty());
        press(&mut t, InsertCameraKey);
        assert!(t.camera_action(InsertCameraKey).is_none());
        assert!(t.camera_action(MoveCameraKey).is_none());
        press(&mut t, CameraFrame(true));
        assert_eq!(camera(&t).frame.cursor, 4. / RATE);
        assert_eq!(camera(&t).frame.keys[1].t, 0.1);
        press(&mut t, MoveCameraKey);
        assert_eq!(camera(&t).undo.len(), 2);
        t.adjust(Undo).unwrap();
        press(&mut t, CameraCue(false));
        assert_eq!(camera(&t).frame.cursor, 0.120);
        assert_eq!(camera(&t).redo.len(), 1);
        t.adjust(Redo).unwrap();
        assert_eq!(camera(&t).frame.keys[1].t, 4. / RATE);
        assert_eq!(camera(&t).frame.cursor, 4. / RATE);
        assert_eq!(camera(&t).frame.selected, 1);
        assert_eq!(std::fs::read_to_string(path).unwrap(), BODY);
    }

    #[test]
    fn disabled_commands_do_not_cross_a_cut_or_touch_a_stale_or_different_draft() {
        use Command::*;
        let (_dir, _, mut t) = timeline(BODY, Lane::Camera);
        t.arm_camera(None).unwrap();
        assert!(t.camera_action(CameraFrame(false)).is_none());
        assert!(t.camera_action(InsertCameraKey).is_none());
        assert!(t.camera_action(Branch(true)).is_none());
        t.adjust_camera(Action::Seek(3.)).unwrap();
        assert!(t.camera_action(CameraFrame(true)).is_none());
        assert!(t.camera_action(CameraCue(true)).is_none());
        assert!(t.camera_action(MoveCameraKey).is_none());
        press(&mut t, CameraFrame(false));
        t.draft.as_mut().unwrap().stale = true;
        for command in [
            InsertCameraKey,
            MoveCameraKey,
            CameraFrame(true),
            CameraCue(false),
        ] {
            assert!(t.camera_action(command).is_none());
        }
        assert!(camera(&t).undo.is_empty());
        t.cancel_draft();
        let (_dir, _, mut t) = timeline(BODY, Lane::Voice);
        t.arm(None).unwrap();
        assert!(t.camera_action(CameraCue(true)).is_none());
        assert!(t.camera_action(InsertCameraKey).is_none());
    }

    #[test]
    fn undo_and_redo_restore_the_exact_cue_not_just_a_coincident_time() {
        use Command::*;
        let (_dir, path, mut t) = timeline(BODY, Lane::Voice);
        t.arm_camera(None).unwrap();
        // Dialogue, audio, an ordinary signal and a Trigger all round to
        // the same shot tick. Insert on the voice then inspect the Trigger.
        press(&mut t, InsertCameraKey);
        press(&mut t, CameraCue(true));
        press(&mut t, CameraCue(true));
        assert_eq!(camera(&t).current_cue(), Some(3));
        t.adjust(Undo).unwrap();
        assert_eq!(camera(&t).current_cue(), Some(1));
        assert_eq!(camera(&t).frame.selected, 0);
        assert_eq!(camera(&t).frame.cursor, 0.117);
        assert_eq!((camera(&t).undo.len(), camera(&t).redo.len()), (0, 1));
        // Inspecting a different time before Redo must not erase the Trigger.
        t.adjust_camera(Action::Cue(5)).unwrap();
        t.adjust(Redo).unwrap();
        assert_eq!(camera(&t).current_cue(), Some(3));
        assert_eq!(camera(&t).frame.selected, 1);
        assert_eq!(camera(&t).frame.keys[1].t, 0.117);
        assert_eq!((camera(&t).undo.len(), camera(&t).redo.len()), (1, 0));
        assert_eq!(std::fs::read_to_string(path).unwrap(), BODY);
    }

    #[test]
    fn occupied_and_disabled_keys_do_not_destroy_redo_or_seek_away_from_the_cue() {
        use Command::*;
        let (_dir, _, mut t) = timeline(BODY, Lane::Voice);
        t.arm_camera(None).unwrap();
        t.adjust(Row(true)).unwrap();
        assert_eq!(camera(&t).current_cue(), Some(1));
        press(&mut t, InsertCameraKey);
        t.adjust_camera(Action::Nudge(1, true)).unwrap();
        t.adjust(Undo).unwrap();
        let keys = camera(&t).frame.keys.clone();
        assert!(t.adjust_camera(Action::Insert).is_err());
        assert!(t.camera_action(InsertCameraKey).is_none());
        t.adjust_camera(Action::Move).unwrap();
        t.adjust(Row(false)).unwrap();
        t.adjust_camera(Action::Cue(3)).unwrap();
        t.adjust(Row(false)).unwrap();
        assert_eq!(camera(&t).current_cue(), Some(3));
        assert_eq!(camera(&t).frame.selected, 2);
        assert!(t.adjust_camera(Action::Move).is_err());
        assert!(t.camera_action(MoveCameraKey).is_none());
        assert_eq!((camera(&t).undo.len(), camera(&t).redo.len()), (1, 1));
        assert_eq!(camera(&t).frame.keys, keys);
        t.adjust(Redo).unwrap();
        assert_eq!(camera(&t).frame.selected, 1);
        assert_eq!(camera(&t).frame.keys[1].offset[1], keys[1].offset[1] + 0.1);
        assert_eq!(camera(&t).current_cue(), Some(1));
    }

    #[test]
    fn move_across_another_key_and_multiple_cues_is_one_reversible_edit() {
        use Command::*;
        let (_dir, path, mut t) = timeline(BODY, Lane::Voice);
        t.arm_camera(None).unwrap();
        press(&mut t, InsertCameraKey);
        t.adjust_camera(Action::Nudge(0, true)).unwrap();
        t.adjust_camera(Action::Cue(4)).unwrap();
        press(&mut t, InsertCameraKey);
        t.adjust(Row(true)).unwrap();
        t.adjust_camera(Action::Cue(5)).unwrap();
        let original = camera(&t).frame.keys.clone();
        let before = t.source.as_ref().unwrap().2.clone();
        let depth = camera(&t).undo.len();
        press(&mut t, MoveCameraKey);
        let moved = camera(&t).frame.keys.clone();
        assert_eq!(moved.len(), original.len());
        assert_eq!(moved[1], original[2]);
        assert_eq!(moved[2].offset, original[1].offset);
        assert_eq!(moved[2].t, 0.9);
        assert_eq!(camera(&t).frame.selected, 2);
        assert_eq!(camera(&t).current_cue(), Some(5));
        assert_eq!(camera(&t).undo.len(), depth + 1);
        let after = t.source.as_ref().unwrap().2.clone();
        assert_eq!(before.signals, after.signals);
        assert_eq!(before.animations, after.animations);
        assert_eq!(before.audio, after.audio);
        t.adjust(Undo).unwrap();
        assert_eq!(camera(&t).frame.keys, original);
        assert_eq!(camera(&t).frame.selected, 1);
        assert_eq!(camera(&t).current_cue(), Some(5));
        assert_eq!(t.source.as_ref().unwrap().2, before);
        t.adjust_camera(Action::Cue(0)).unwrap();
        t.adjust(Redo).unwrap();
        assert_eq!(camera(&t).frame.keys, moved);
        assert_eq!(camera(&t).frame.selected, 2);
        assert_eq!(camera(&t).current_cue(), Some(5));
        assert_eq!(t.source.as_ref().unwrap().2, after);
        assert_eq!(std::fs::read_to_string(path).unwrap(), BODY);
    }
}
