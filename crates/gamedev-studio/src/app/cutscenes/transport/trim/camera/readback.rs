//! The first click only shows a comparison. Accepting and explicitly saving
//! each obtain a fresh receipt. Neither operation writes to the Unity project.
#[cfg(debug_assertions)]
pub(in crate::app::cutscenes::transport::trim) mod channel_replay;
mod channels;
#[cfg(test)]
mod key_tests;
#[cfg(debug_assertions)]
mod replay;
use super::*;
use anyhow::Context as _;
use cutscene::{CameraCurveRead, CameraValues};
use gpui::{App, Window};

const BUSY: &str = "reading Unity camera…";
const CHECKING: &str = "Checking the saved Unity camera…";
const INTERRUPTED: &str = "Camera check interrupted. Review the source and retry.";
pub(super) const CHANGED: &str =
    "Unity changed. Choose Back, then Read Unity XYZ to compare again.";
const CHANGED_AT_SAVE: &str = "Unity changed. Your draft was kept. Undo the import to read again.";
const UNAVAILABLE: &str = "Cannot read this track. Check the open project and the saved Timeline.";

// Activation belongs to a single camera editor and window. A parked draft's
// observer can never cancel another project's request on the same StudioApp.
pub(in crate::app::cutscenes::transport::trim) struct Watch {
    window: gpui::AnyWindowHandle,
    interrupted: Rc<Cell<bool>>,
    _subscription: gpui::Subscription,
}

fn editor_matches(base: &Revision, document: &Revision, dirty: bool, composing: bool) -> bool {
    // A restored text editor can own an earlier allocation of the same
    // canonical project + document + exact saved bytes.
    !dirty && !composing && base == document
}

#[derive(Clone, Copy)]
pub(in crate::app::cutscenes::transport::trim) enum KeyPick {
    Toggle,
    Only,
    All,
}

pub(super) struct Review {
    pub(super) frame: Frame,
    pub(super) projected: Vec<CameraKey>,
    // Keep skipped keys in the pager so the user can compare or restore
    // them without starting a second read or changing other choices.
    changes: Vec<usize>,
    at: usize,
    channels: channels::Selection,
}

impl Session {
    pub(in crate::app::cutscenes::transport::trim) fn imported(&self) -> Option<&CameraValues> {
        self.frame.imported.as_deref()
    }

    fn compare(&mut self, snapshot: CameraValues) -> Result<()> {
        let shot = &self.original.shots[self.index];
        ensure!(
            !self.modified(&self.frame) && self.exact.is_none() && self.review.is_none(),
            STALE
        );
        ensure!(
            snapshot.shot == shot.id
                && snapshot.plan_sha256 == cutscene::plan_digest(&self.original)?
                && snapshot.keys.len() == self.frame.keys.len(),
            "The shot changed. Refresh the saved script before comparing again."
        );
        let channels = channels::Selection::all(&self.frame, &snapshot);
        if !channels.any() {
            let message = match snapshot.position_curve {
                CameraCurveRead::Custom => {
                    "Positions and times match. Edit custom or mixed tangents in Unity."
                }
                CameraCurveRead::Unavailable => {
                    "Positions and times match. Update AgentBridge to compare curves."
                }
                _ => "Saved Unity positions, times and position curve already match this shot.",
            };
            anyhow::bail!(message);
        }
        self.review = Some(self.preview_channels(Arc::new(snapshot), channels, None)?);
        Ok(())
    }

    fn accept(&mut self, fresh: &CameraValues) -> Result<Arc<CutscenePlan>> {
        let review = self.review.as_ref().context(STALE)?;
        ensure!(review.frame.imported.as_deref() == Some(fresh), CHANGED);
        let frame = review.frame.clone();
        let plan = self.install(frame, None)?.context(STALE)?;
        self.review = None;
        Ok(plan)
    }

    fn review_command(&mut self, action: Act) {
        let Some(r) = self.review.as_mut() else {
            return;
        };
        match action {
            Act::Command(Command::Cancel) => self.review = None,
            Act::CameraInspect(index) => {
                let Ok(at) = r.changes.binary_search(&index) else {
                    return;
                };
                if r.frame.select(index).is_err() {
                    return;
                }
                r.at = at;
            }
            Act::Command(Command::Row(previous)) if !r.changes.is_empty() => {
                r.at = if previous {
                    r.at.saturating_sub(1)
                } else {
                    (r.at + 1).min(r.changes.len() - 1)
                };
                let _ = r.frame.select(r.changes[r.at]);
            }
            _ => return,
        }
        self.revision = Arc::new(());
    }
}

impl Transport {
    pub(in crate::app::cutscenes::transport) fn park_camera_review(&mut self) {
        let Some(Draft {
            edit: Edit::Camera(c),
            stale,
        }) = &mut self.draft
        else {
            return;
        };
        // No unaccepted comparison or pending operation crosses an owner
        // change. Keep accepted frames, Undo, Redo and exact text untouched.
        let reviewing = c.review.take().is_some();
        if reviewing || self.notice.as_deref() == Some(CHECKING) {
            c.revision = Arc::new(());
            if !*stale {
                self.notice = Some(
                    if c.imported().is_some() {
                        "Camera draft kept. Recheck & save to verify Unity again."
                    } else {
                        "Camera check closed. Read Unity XYZ to compare again."
                    }
                    .into(),
                );
            }
        }
    }

    pub(super) fn camera_read_button(
        &self,
        c: &Session,
        enabled: bool,
        cx: &Context<StudioApp>,
    ) -> impl IntoElement {
        let token = c.revision.clone();
        button("camera-read-unity", "Read Unity XYZ + curve", LILAC)
            .relative()
            .child(self.target(3))
            .when(enabled, |b| {
                b.on_click(cx.listener(move |s, _, w, cx| {
                    s.timeline_read_click(&token, Act::ReadUnity(false), w, cx);
                }))
            })
            .when(!enabled, |b| b.opacity(0.5).cursor_default())
    }

    pub(super) fn camera_review_controls(
        &self,
        c: &Session,
        r: &Review,
        stale: bool,
        cx: &Context<StudioApp>,
    ) -> Div {
        let stale = stale || self.notice.as_deref() == Some(CHANGED);
        let at = r.frame.selected;
        let source = r.frame.imported.as_ref().unwrap();
        let status = if r.graph_keys().any(|(i, skipped)| i == at && skipped) {
            "Skipped"
        } else {
            "Included"
        };
        let retimed = r
            .changes
            .iter()
            .filter(|&&i| c.frame.keys[i].t != r.frame.keys[i].t)
            .count();
        let xyz = |label: &str, key: &CameraKey, color| {
            let [x, y, z] = key.offset.map(exact::display);
            div().text_color(rgb(color)).child(format!(
                "{label}    {} s    X {x}    Y {y}    Z {z}",
                exact::display(key.t)
            ))
        };
        let mut actions = div().flex().items_center().flex_wrap().gap_1();
        for (id, label, act, enabled) in [
            ("back", "Back", Act::Command(Command::Cancel), true),
            (
                "previous",
                "Prev",
                Act::Command(Command::Row(true)),
                r.at > 0,
            ),
            (
                "next",
                "Next",
                Act::Command(Command::Row(false)),
                r.at + 1 < r.changes.len(),
            ),
            (
                "apply",
                "Recheck & use in draft",
                Act::ReadUnity(true),
                !stale,
            ),
        ] {
            if r.changes.is_empty() && matches!(id, "previous" | "next") {
                continue;
            }
            let token = c.revision.clone();
            actions = actions.child(
                button(
                    SharedString::from(format!("camera-review-{id}")),
                    label,
                    if id == "apply" { OK } else { MUTED },
                )
                .relative()
                .child(self.target(match id {
                    "apply" => 4,
                    "back" => 2,
                    "next" => 3,
                    _ => 1,
                }))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        s.timeline_read_click(&token, act, w, cx);
                    }))
                })
                .when(!enabled, |b| b.opacity(0.45).cursor_default()),
            );
        }
        let shot = &c.original.shots[c.index];
        let basis = shot.camera.subject.as_deref().map_or_else(
            || "World".to_string(),
            |subject| format!("Current subject pose · {subject}"),
        );
        let mode = c.frame.interpolation.name();
        let (curve, color) = match source.position_curve {
            CameraCurveRead::Unavailable => (
                format!("Older bridge · Curve unknown · Draft keeps {mode}"),
                WARN,
            ),
            CameraCurveRead::Custom => (
                format!("Custom or mixed tangents stay in Unity · Draft keeps {mode}"),
                WARN,
            ),
            _ if r.channels.curve_excluded() => (
                format!(
                    "Unity {} omitted · Keep script {mode}",
                    source.position_curve.interpolation().unwrap().name()
                ),
                WARN,
            ),
            _ if c.frame.interpolation == r.frame.interpolation => {
                (format!("Position curve matches · {mode}"), MUTED)
            }
            _ => (
                format!(
                    "Position curve for this shot · Script {mode} → Unity {}",
                    r.frame.interpolation.name()
                ),
                OK,
            ),
        };
        div().flex().flex_col().gap_1()
            .child(div().text_color(rgb(LILAC)).child(format!("{}  ·  {basis}", source.scene_path)))
            .when(r.channels.multiple(), |d| d.child(self.channel_buttons(c, r, stale, cx)))
            // Keep navigation above variable-length rows. A mismatch warning
            // must not move Back behind the footer in a short dock.
            .child(actions)
            .when(r.changes.len() > 1 || r.skipping_keys(), |d| {
                d.child(self.key_buttons(c, r, stale, cx))
            })
            .when_some(self.notice.clone(), |d, notice| d.child(div().text_color(rgb(WARN)).child(notice)))
            .when(r.changes.is_empty(), |d| d.child(format!(
                "Curve only · Keep all {} script positions and times", r.frame.keys.len()
            )))
            .when(!r.changes.is_empty(), |d| d
                .child(format!("Change {} of {}  ·  Key {} {status}  ·  {retimed} retimed  ·  Seconds from shot cut", r.at + 1, r.changes.len(), at + 1))
                .child(xyz("Script", &c.frame.keys[at], MUTED))
                .child(xyz("Unity", &source.keys[at], TEXT))
                .when(r.partial(), |d| d.child(xyz("Draft", &r.frame.keys[at], OK))))
            .child(div().text_color(rgb(color)).child(curve))
            .child(if r.channels.multiple() {
                "XYZ and timing apply to included keys. Curve applies to the whole shot. Other tracks stay in Unity. Rebuild stays blocked."
            } else {
                "Only included changes enter this script. Rotation and other tracks stay in Unity. Rebuild stays blocked."
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app::cutscenes::transport::trim) enum Request {
    Compare,
    Accept,
    Save,
}

#[derive(Clone, Copy)]
enum ReadTarget {
    Camera(usize),
    Cue(cutscene::CueSource),
}

enum Snapshot {
    Camera(CameraValues),
    Cue(cutscene::CueReview),
}

impl Transport {
    fn current_timeline_read(&self, ticket: &Arc<()>) -> bool {
        self.current_camera(ticket)
            || self
                .draft
                .as_ref()
                .and_then(Draft::timing)
                .is_some_and(|d| Arc::ptr_eq(&d.revision, ticket))
    }
}

pub(in crate::app::cutscenes::transport::trim) fn report(error: anyhow::Error) -> String {
    let msg = error.to_string();
    if msg.is_empty()
        || msg.len() > 245
        || msg.contains(['/', '\\'])
        || msg.chars().any(char::is_control)
    {
        return UNAVAILABLE.into();
    }
    msg
}

impl StudioApp {
    pub(in crate::app::cutscenes::transport::trim) fn timeline_read_click(
        &mut self,
        token: &Arc<()>,
        action: Act,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !w.is_window_active() || !self.cutscene_ui.transport.current_timeline_read(token) {
            return;
        }
        if matches!(
            action,
            Act::CameraChannel(_)
                | Act::CameraKeys(_)
                | Act::CameraInspect(_)
                | Act::CuePart(_)
                | Act::CueSide(_)
                | Act::Align(_)
        ) && !self
            .cutscene_ui
            .revision
            .as_ref()
            .is_some_and(|doc| self.can_read_timeline(doc, token, cx))
        {
            // A parked form or an external script edit must not install a new preview.
            if self.cutscene_ui.busy.is_none() {
                self.cutscene_ui.transport.notice = Some(if matches!(action, Act::Align(_)) {
                    "Check the saved script, then reopen Edit cue.".into()
                } else {
                    "Check the saved script and read Unity again.".into()
                });
                cx.notify();
            }
            return;
        }
        if matches!(action, Act::ReadUnity(_) | Act::Command(Command::Save)) {
            // A quick switch away and back still invalidates pending reads,
            // including the final recheck before an explicit script save.
            let ui = &mut self.cutscene_ui;
            if ui.busy.is_some() {
                return;
            }
            let Some(draft) = &mut ui.transport.draft else {
                return;
            };
            let watch = match &mut draft.edit {
                Edit::Camera(c) => &mut c.read_watch,
                Edit::Timing(d) => &mut d.read_watch,
            };
            let interrupted = Rc::new(Cell::new(false));
            let signal = interrupted.clone();
            *watch = Some(Watch {
                window: w.window_handle(),
                interrupted,
                _subscription: cx.observe_window_activation(w, move |_, w, _| {
                    if !w.is_window_active() {
                        signal.set(true);
                    }
                }),
            });
        }
        w.focus(&self.focus, cx);
        self.cue_action(action, cx);
    }

    fn can_read_timeline(&self, document: &Arc<Revision>, token: &Arc<()>, cx: &App) -> bool {
        let ui = &self.cutscene_ui;
        self.tab == crate::app::Tab::Cutscenes
            && self.editor_visible()
            && !self.palette_open
            && !self.keyboard_open()
            && !self.layout_picker_open()
            && !self.rename_open()
            && !self.build_picker_open()
            && self.diff_review.is_none()
            && ui.current(document)
            && ui.busy.is_none()
            && ui.transport.current_timeline_read(token)
            && ui
                .transport
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.stale && draft.base() == &*document.bytes)
            && ui.editor.as_ref().is_none_or(|ed| {
                editor_matches(
                    &ed.base,
                    document,
                    ed.dirty(cx),
                    ed.field.read(cx).composition_pending(),
                )
            })
            && document.matches_disk()
    }

    fn finish_camera_read(
        &mut self,
        request: Request,
        result: Result<CameraValues>,
        cx: &mut Context<Self>,
    ) {
        let t = &mut self.cutscene_ui.transport;
        let Some(Draft {
            edit: Edit::Camera(c),
            stale: false,
        }) = &mut t.draft
        else {
            return;
        };
        c.revision = Arc::new(());
        t.notice = None;
        let outcome = match (request, result) {
            (_, Err(error)) => Err(error),
            (Request::Compare, Ok(snapshot)) => c.compare(snapshot),
            (Request::Accept, Ok(snapshot)) => c.accept(&snapshot).map(|plan| {
                t.source.as_mut().unwrap().2 = plan;
                t.notice = Some(
                    "Imported camera motion · Save rechecks Unity and only updates this script."
                        .into(),
                );
            }),
            (Request::Save, Ok(snapshot)) if c.imported() == Some(&snapshot) => {
                self.cue_checked(Act::Command(Command::Save), Some(&snapshot), None, cx);
                return;
            }
            (Request::Save, _) => Err(anyhow::anyhow!(CHANGED_AT_SAVE)),
        };
        if let Err(e) = outcome {
            t.notice = Some(report(e));
        }
        cx.notify();
    }

    // While previewing, Save, Undo, pointer edits and late button events
    // cannot bypass the explicit recheck. Escape returns to the same key.
    pub(in crate::app::cutscenes::transport::trim) fn route_timeline_read(
        &mut self,
        action: Act,
        cx: &mut Context<Self>,
    ) -> bool {
        let ui = &mut self.cutscene_ui;
        let Some(Draft { edit, stale }) = &mut ui.transport.draft else {
            return false;
        };
        let (request, target, ticket, watch) = match edit {
            Edit::Camera(c) => {
                if c.exact.is_some() {
                    return false;
                }
                let request = match (c.review.is_some(), action) {
                    (
                        true,
                        Act::ReadUnity(true)
                        | Act::CameraChannel(_)
                        | Act::CameraKeys(_)
                        | Act::CameraInspect(_),
                    ) if *stale || ui.transport.notice.as_deref() == Some(CHANGED) => return true,
                    (true, Act::ReadUnity(true)) => Request::Accept,
                    (true, Act::CameraKeys(pick)) => {
                        ui.transport.notice = c.choose_keys(pick).err().map(report);
                        cx.notify();
                        return true;
                    }
                    (true, Act::CameraChannel(part)) => {
                        ui.transport.notice = c.choose_channels(part).err().map(report);
                        cx.notify();
                        return true;
                    }
                    (true, _) => {
                        c.review_command(action);
                        if c.review.is_none() && !*stale {
                            ui.transport.notice = None;
                        } else if matches!(action, Act::Command(Command::Save))
                            && ui.transport.notice.is_none()
                        {
                            ui.transport.notice =
                                Some("Use the motion in a draft before saving.".into());
                        }
                        cx.notify();
                        return true;
                    }
                    (false, Act::ReadUnity(false)) if !c.modified(&c.frame) => Request::Compare,
                    (false, Act::Command(Command::Save)) if c.imported().is_some() => Request::Save,
                    _ => return false,
                };
                (
                    request,
                    ReadTarget::Camera(c.index),
                    c.revision.clone(),
                    &c.read_watch,
                )
            }
            Edit::Timing(d) => {
                let request = match (d.review.is_some(), action) {
                    (true, Act::ReadUnity(true) | Act::CuePart(_) | Act::CueSide(_))
                        if *stale || ui.transport.notice.as_deref() == Some(cue_read::CHANGED) =>
                    {
                        return true
                    }
                    (true, Act::CueSide(side)) => {
                        ui.transport.notice = d.choose_side(side).err().map(report);
                        cx.notify();
                        return true;
                    }
                    (true, Act::ReadUnity(true)) if !d.resolved() => return true,
                    (true, Act::CuePart(part)) => {
                        ui.transport.notice = d.choose_part(part).err().map(report);
                        cx.notify();
                        return true;
                    }
                    (true, Act::ReadUnity(true)) => Request::Accept,
                    (true, _) => {
                        if matches!(action, Act::Command(Command::Cancel)) {
                            d.review = None;
                            d.choices = None;
                            d.pair = None;
                            d.revision = Arc::new(());
                            if !*stale {
                                ui.transport.notice = None;
                            }
                        } else if matches!(action, Act::Command(Command::Save))
                            && !*stale
                            && ui.transport.notice.is_none()
                        {
                            ui.transport.notice =
                                Some("Use the timing in a draft before saving.".into());
                        }
                        cx.notify();
                        return true;
                    }
                    (false, Act::ReadUnity(false)) if !d.modified() => Request::Compare,
                    (false, Act::Command(Command::Save)) if d.frame.imported.is_some() => {
                        Request::Save
                    }
                    _ => return false,
                };
                (
                    request,
                    ReadTarget::Cue(d.source.unity),
                    d.revision.clone(),
                    &d.read_watch,
                )
            }
        };
        let camera = matches!(target, ReadTarget::Camera(_));
        let Some(doc) = ui.revision.clone() else {
            return true;
        };
        let Some(window) = cx.active_window() else {
            return true;
        };
        let Some(watch) = watch.as_ref().filter(|watch| watch.window == window) else {
            ui.transport.notice =
                Some("Click Recheck & save in this window to verify Unity.".into());
            cx.notify();
            return true;
        };
        let interrupted = watch.interrupted.clone();
        let Some((_, _, plan)) = ui.transport.source.as_ref() else {
            return true;
        };
        let name = plan.name.clone();
        let Some(studio) = self.cutscene_owner() else {
            self.cutscene_ui.transport.notice =
                Some("Open the project in Unity to inspect its saved Timeline.".into());
            cx.notify();
            return true;
        };
        if !self.can_read_timeline(&doc, &ticket, cx) {
            self.cutscene_ui.transport.notice =
                Some("Resolve source changes or pending text before checking Unity.".into());
            cx.notify();
            return true;
        }
        let root = studio.paths.root.clone();
        let owner = Arc::downgrade(&studio);
        let ui = &mut self.cutscene_ui;
        let busy = if camera { BUSY } else { "reading Unity cue…" };
        let Some(job) = ui.retained.start(&root, busy) else {
            return true;
        };
        ui.busy = Some(busy);
        interrupted.set(false);
        ui.transport.notice = Some(if camera { CHECKING } else { cue_read::CHECKING }.into());
        let epoch = ui.epoch.clone();
        let source = doc.clone();
        let task = self.backend.rt.spawn(async move {
            let reviewed = source.reviewed(&name)?;
            match target {
                ReadTarget::Camera(index) => {
                    reviewed.camera_values(index).await.map(Snapshot::Camera)
                }
                ReadTarget::Cue(selector) => reviewed.cue_review(selector).await.map(Snapshot::Cue),
            }
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!(UNAVAILABLE)));
            let current = this
                .update(cx, |app, cx| {
                    let ui = &mut app.cutscene_ui;
                    if !ui.retained.finish(&root, &job) {
                        return false;
                    }
                    ui.busy = ui.retained.busy(ui.loaded_root.as_deref());
                    cx.notify();
                    if !Arc::ptr_eq(&ui.epoch, &epoch)
                        || !ui.transport.current_timeline_read(&ticket)
                    {
                        return false;
                    }
                    ui.transport.notice = Some(
                        if camera {
                            INTERRUPTED
                        } else {
                            "Cue check interrupted. Review the source and retry."
                        }
                        .into(),
                    );
                    !interrupted.get()
                        && app
                            .cutscene_owner()
                            .is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                        && cx.active_window() == Some(window)
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            let _ = window.update(cx, |_, w, cx| {
                let _ = this.update(cx, |app, cx| {
                    if interrupted.get()
                        || !w.is_window_active()
                        || !app.can_read_timeline(&doc, &ticket, cx)
                        || !Arc::ptr_eq(&epoch, &app.cutscene_ui.epoch)
                        || !app
                            .cutscene_owner()
                            .is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                    {
                        return;
                    }
                    match result {
                        Ok(Snapshot::Camera(values)) => {
                            app.finish_camera_read(request, Ok(values), cx)
                        }
                        Ok(Snapshot::Cue(values)) => app.finish_cue_read(request, Ok(values), cx),
                        Err(e) if camera => app.finish_camera_read(request, Err(e), cx),
                        Err(e) => app.finish_cue_read(request, Err(e), cx),
                    }
                });
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{timeline, BODY};
    use super::*;
    use std::fs;

    fn camera(t: &mut Transport) -> &mut Session {
        let Edit::Camera(c) = &mut t.draft.as_mut().unwrap().edit else {
            panic!()
        };
        c
    }

    fn receipt(c: &Session) -> CameraValues {
        CameraValues {
            epoch: "unity".into(),
            revision: "a".repeat(64),
            scene_path: "Assets/Pier.unity".into(),
            plan_sha256: cutscene::plan_digest(&c.original).unwrap(),
            shot: c.original.shots[c.index].id.clone(),
            position_curve: CameraCurveRead::Unavailable,
            keys: c.frame.keys.clone(),
        }
    }

    #[test]
    fn restored_clean_text_accepts_equal_revisions_but_never_new_bytes_or_a_different_root() {
        let (dir, path, _t) = timeline(BODY, Lane::Camera);
        let (other, _, _t) = timeline(BODY, Lane::Camera);
        let read = |root: &Path| {
            let entry = cutscene::list(root).remove(0);
            Arc::new(Revision::read(root, &entry).unwrap())
        };
        let saved = read(dir.path());
        let restored = read(dir.path());
        assert!(!Arc::ptr_eq(&saved, &restored));
        assert!(editor_matches(&saved, &restored, false, false));
        assert!(!editor_matches(&saved, &restored, true, false));
        assert!(!editor_matches(&saved, &restored, false, true));
        assert!(!editor_matches(&saved, &read(other.path()), false, false));
        fs::write(path, BODY.replace("retained", "external")).unwrap();
        assert!(!editor_matches(&saved, &read(dir.path()), false, false));
        assert!(!saved.matches_disk());
    }

    #[test]
    fn switching_project_retires_late_requests_and_unaccepted_reviews_without_editing() {
        let (_dir, path, mut t) = timeline(BODY, Lane::Camera);
        t.arm_camera(None).unwrap();
        let ticket = camera(&mut t).revision.clone();
        t.notice = Some(CHECKING.into());
        let mut t = t.park_trim().unwrap();
        assert!(!t.current_camera(&ticket));
        assert!(t.notice.as_deref().unwrap().contains("Read Unity XYZ"));
        let c = camera(&mut t);
        let ticket = c.revision.clone();
        let mut fresh = receipt(c);
        fresh.keys[0].offset[0] += 1.;
        c.compare(fresh.clone()).unwrap();
        let mut t = t.park_trim().unwrap();
        assert!(!t.current_camera(&ticket));
        let c = camera(&mut t);
        assert!(c.review.is_none() && c.accept(&fresh).is_err());
        assert!(c.undo.is_empty() && c.redo.is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), BODY);
    }

    #[test]
    fn interrupted_recheck_keeps_accepted_keys_and_undo_while_still_requiring_a_fresh_proof() {
        let (dir, path, mut t) = timeline(BODY, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        let mut fresh = receipt(c);
        fresh.keys[0].offset[0] += 1.;
        c.compare(fresh.clone()).unwrap();
        let ticket = c.revision.clone();
        let plan = c.accept(&fresh).unwrap();
        t.source.as_mut().unwrap().2 = plan;
        t.notice = Some(CHECKING.into());
        let mut t = t.park_trim().unwrap();
        assert!(!t.current_camera(&ticket));
        assert!(t.notice.as_deref().unwrap().contains("Recheck & save"));
        assert_eq!(camera(&mut t).imported(), Some(&fresh));
        assert!(t.commit(dir.path(), None).is_err());
        t.adjust(Command::Undo).unwrap();
        assert!(camera(&mut t).imported().is_none());
        t.adjust(Command::Redo).unwrap();
        assert_eq!(camera(&mut t).imported(), Some(&fresh));
        assert_eq!(fs::read_to_string(path).unwrap(), BODY);
    }

    #[test]
    fn position_only_review_never_claims_to_know_artist_tangents() {
        let keys = [0., 1.].map(|t| CameraKey {
            t,
            offset: [t, 0., 0.],
        });
        for mode in [
            CameraInterpolation::Auto,
            CameraInterpolation::Linear,
            CameraInterpolation::Hold,
        ] {
            let guide = panel::guide(mode, &keys, true);
            assert!(guide.contains("Script guide") && guide.contains("tangents are not imported"));
            assert!(!guide.contains("Unity uses"));
        }
        assert!(panel::guide(CameraInterpolation::Auto, &keys, false)
            .contains("Unity uses ease in/out"));
        let tiny = 1.25e-300;
        let text = exact::display(tiny);
        assert!(text.len() < 24 && text.parse::<f64>().unwrap() == tiny);
    }

    #[test]
    fn curve_only_import_keeps_the_cursor_and_requires_exact_rechecks_for_use_and_save() {
        let (dir, path, mut t) = timeline(BODY, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        c.frame.select(1).unwrap();
        c.frame.cursor = 1.5;
        let mut snapshot = receipt(c);
        snapshot.position_curve = CameraCurveRead::Hold;
        c.compare(snapshot.clone()).unwrap();
        for previous in [false, true] {
            c.review_command(Act::Command(Command::Row(previous)));
            let r = c.review.as_ref().unwrap();
            assert!(r.changes.is_empty());
            assert_eq!((r.frame.selected, r.frame.cursor), (1, 1.5));
            assert_eq!(r.frame.interpolation, CameraInterpolation::Hold);
            assert_eq!(c.frame.interpolation, CameraInterpolation::Auto);
        }
        let mut stale = snapshot.clone();
        stale.position_curve = CameraCurveRead::Linear;
        assert!(c.accept(&stale).is_err());
        assert!(c.undo.is_empty());
        let plan = c.accept(&snapshot).unwrap();
        assert_eq!(
            plan.shots[0].camera_interpolation,
            CameraInterpolation::Hold
        );
        assert_eq!(plan.shots[0].camera.keys, c.original.shots[0].camera.keys);
        assert_eq!(plan.animations, c.original.animations);
        assert_eq!(c.undo.len(), 1);
        t.source.as_mut().unwrap().2 = plan;
        t.adjust(Command::Undo).unwrap();
        assert_eq!(
            camera(&mut t).frame.interpolation,
            CameraInterpolation::Auto
        );
        assert!(camera(&mut t).imported().is_none());
        t.adjust(Command::Redo).unwrap();
        assert_eq!(
            camera(&mut t).frame.interpolation,
            CameraInterpolation::Hold
        );
        assert!(t.commit_checked(dir.path(), None, Some(&stale)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), BODY);
        t.commit_checked(dir.path(), None, Some(&snapshot)).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# Preserve spacing and retained metadata"));
        assert!(saved.contains("Assets/Tower.fbx#Wave"));
        let script = cutscene::parse(&saved).unwrap();
        assert_eq!(
            script.shots[0].camera_interpolation,
            CameraInterpolation::Hold
        );
        assert_eq!(script.shots[0].camera_keys, snapshot.keys);
    }

    #[test]
    fn only_an_exact_curve_can_replace_the_script_mode_and_cancel_never_imports_it() {
        let original = cutscene::parse(BODY).unwrap();
        let keys = cutscene::editable_camera_keys(&original, 0).unwrap();
        let body =
            cutscene::patch_camera_motion(BODY, 0, &keys, CameraInterpolation::Linear).unwrap();
        for (curve, hint) in [
            (CameraCurveRead::Unavailable, "Update AgentBridge"),
            (CameraCurveRead::Custom, "custom or mixed"),
            (CameraCurveRead::Linear, "already match"),
        ] {
            let (_dir, path, mut t) = timeline(&body, Lane::Camera);
            t.arm_camera(None).unwrap();
            let c = camera(&mut t);
            let mut snapshot = receipt(c);
            snapshot.position_curve = curve;
            assert!(c
                .compare(snapshot.clone())
                .unwrap_err()
                .to_string()
                .contains(hint));
            assert!(c.review.is_none());
            snapshot.position_curve = CameraCurveRead::Auto;
            c.compare(snapshot.clone()).unwrap();
            assert_eq!(
                c.review.as_ref().unwrap().frame.interpolation,
                CameraInterpolation::Auto
            );
            c.review_command(Act::Command(Command::Cancel));
            assert!(c.review.is_none() && c.undo.is_empty());
            assert_eq!(c.frame.interpolation, CameraInterpolation::Linear);
            snapshot.position_curve = curve;
            snapshot.keys[0].offset[0] += 1.;
            c.compare(snapshot.clone()).unwrap();
            let plan = c.accept(&snapshot).unwrap();
            assert_eq!(
                plan.shots[0].camera_interpolation,
                CameraInterpolation::Linear
            );
            assert_eq!(c.frame.keys, snapshot.keys);
            assert_eq!(fs::read_to_string(&path).unwrap(), body);
        }
    }

    #[test]
    fn time_only_change_is_visible_and_undoable_and_another_retime_invalidates_the_review() {
        let body = BODY.replace(
            "subject=\"Tower\"",
            "subject=\"Tower\"\ncamera_keys=[{t=0.0,offset=[1,2,3]},{t=1.125,offset=[4,5,6]},{t=3.0,offset=[7,8,9]}]",
        );
        let (dir, path, mut t) = timeline(&body, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        let mut snapshot = receipt(c);
        snapshot.keys[1].t = 1.625;
        c.compare(snapshot.clone()).unwrap();
        let review = c.review.as_ref().unwrap();
        assert_eq!(review.changes, [1]);
        assert_eq!(review.frame.cursor, 1.625);
        assert_eq!(review.projected[1].t, 1.625);
        assert_eq!(c.frame.keys[1].t, 1.125);
        let mut changed = snapshot.clone();
        changed.keys[1].t = 1.75;
        assert!(c.accept(&changed).is_err());
        assert!(c.undo.is_empty());
        let saved = c.accept(&snapshot).unwrap();
        assert_eq!(saved.animations, c.original.animations);
        t.source.as_mut().unwrap().2 = saved;
        t.adjust(Command::Undo).unwrap();
        assert_eq!(camera(&mut t).frame.keys[1].t, 1.125);
        t.adjust(Command::Redo).unwrap();
        assert_eq!(camera(&mut t).frame.keys[1].t, 1.625);
        assert!(t.commit_checked(dir.path(), None, Some(&changed)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        t.commit_checked(dir.path(), None, Some(&snapshot)).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.contains("Assets/Tower.fbx#Wave"));
        let script = cutscene::parse(&after).unwrap();
        assert_eq!(script.shots[0].camera_keys, snapshot.keys);
    }

    #[test]
    fn comparing_navigates_changes_without_editing_or_consuming_history() {
        let (dir, path, mut t) = timeline(BODY, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        let mut source = receipt(c);
        assert!(c.compare(source.clone()).is_err());
        let original = c.frame.keys.clone();
        source.keys[0].offset[0] += 2.;
        source.keys[1].offset[1] += 3.;
        c.compare(source).unwrap();
        assert_eq!(c.review.as_ref().unwrap().frame.selected, 0);
        c.review_command(Act::Command(Command::Row(false)));
        assert_eq!(c.review.as_ref().unwrap().frame.selected, 1);
        assert_eq!(c.frame.keys, original);
        assert!(t.adjust_camera(Action::Insert).is_err());
        assert!(t.commit(dir.path(), Some(BODY)).is_err());
        let c = camera(&mut t);
        c.review_command(Act::Command(Command::Cancel));
        assert!(c.review.is_none() && c.undo.is_empty() && c.redo.is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), BODY);
    }

    #[test]
    fn use_and_save_require_distinct_rechecks_and_keep_other_tracks_in_the_script() {
        let md = format!("# Keep me\n```toml\n{BODY}```\nFooter\n");
        let (dir, path, mut t) = timeline(&md, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        let mut fresh = receipt(c);
        fresh.keys[0].offset[0] += 1.;
        let mut stale = fresh.clone();
        stale.revision = "b".repeat(64);
        c.compare(fresh.clone()).unwrap();
        assert!(c.accept(&stale).is_err());
        assert!(c.review.is_some() && c.undo.is_empty());
        let plan = c.accept(&fresh).unwrap();
        assert_eq!(c.undo.len(), 1);
        assert_eq!(plan.animations, c.original.animations);
        assert_eq!(plan.audio, c.original.audio);
        assert_eq!(plan.shots[1], c.original.shots[1]);
        t.source.as_mut().unwrap().2 = plan;
        t.adjust(Command::Undo).unwrap();
        assert!(camera(&mut t).imported().is_none());
        t.adjust(Command::Redo).unwrap();
        assert_eq!(camera(&mut t).imported(), Some(&fresh));
        assert!(t.commit(dir.path(), None).is_err());
        assert!(t.commit_checked(dir.path(), None, Some(&stale)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), md);
        t.commit_checked(dir.path(), None, Some(&fresh)).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with("# Keep me\n") && saved.ends_with("Footer\n"));
        assert!(saved.contains("Assets/Tower.fbx#Wave"));
        assert_eq!(
            cutscene::parse(&saved).unwrap().shots[0].camera_keys,
            fresh.keys
        );
    }

    #[test]
    fn reject_a_changed_session_and_same_size_script_replacement_even_after_recheck() {
        let (dir, path, mut t) = timeline(BODY, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        let mut fresh = receipt(c);
        fresh.keys[0].offset[1] += 1.;
        c.compare(fresh.clone()).unwrap();
        let mut wrong = fresh.clone();
        wrong.epoch = "reopened".into();
        assert!(c.accept(&wrong).is_err());
        let changed = BODY.replace("Flash", "Light");
        assert_eq!(changed.len(), BODY.len());
        let plan = c.accept(&fresh).unwrap();
        t.source.as_mut().unwrap().2 = plan;
        fs::write(&path, &changed).unwrap();
        assert!(t.commit_checked(dir.path(), None, Some(&fresh)).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), changed);
    }

    #[test]
    fn skipped_key_is_still_checked_at_save_and_never_written_to_the_script() {
        let body = BODY.replace(
            "subject=\"Tower\"",
            "subject=\"Tower\"\ncamera_keys=[{t=0.0,offset=[1,2,3]},{t=1.1254321,offset=[4,5,6]},{t=3.0,offset=[7,8,9]}]",
        );
        let (dir, path, mut t) = timeline(&body, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        let mut source = receipt(c);
        source.keys[0].offset[1] = 20.;
        source.keys[1].offset[1] = 80.;
        source.keys[1].t = 1.65;
        c.compare(source.clone()).unwrap();
        c.choose_keys(KeyPick::Only).unwrap();
        let mut expected = c.frame.keys.clone();
        expected[0] = source.keys[0].clone();
        let accepted = c.accept(&source).unwrap();
        t.source.as_mut().unwrap().2 = accepted;
        let mut changed = source.clone();
        changed.keys[1].offset[1] = 81.;
        assert!(t.commit_checked(dir.path(), None, Some(&changed)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        assert_eq!(camera(&mut t).imported(), Some(&source));
        t.commit_checked(dir.path(), None, Some(&source)).unwrap();
        let saved = fs::read_to_string(path).unwrap();
        assert_eq!(
            cutscene::parse(&saved).unwrap().shots[0].camera_keys,
            expected
        );
        assert!(saved.contains("Assets/Tower.fbx#Wave"));
    }

    #[test]
    fn selective_camera_timing_reprojects_blend_holds_and_rechecks_excluded_edits() {
        let body = BODY.replace(
            "subject=\"Plaza\"",
            "subject=\"Plaza\"\nblend=0.4\ncamera_keys=[{t=0.0,offset=[1,2,3]},{t=1.125,offset=[4,5,6]},{t=2.0,offset=[7,8,9]}]",
        );
        let (dir, path, mut t) = timeline(&body, Lane::Camera);
        t.seek(90);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        assert_eq!(c.index, 1);
        let before = c.frame.keys.clone();
        let mut source = receipt(c);
        source.keys[0].offset[0] = 19.;
        source.keys[1].t = 1.625;
        source.keys[2].offset[1] = -4.;
        source.position_curve = CameraCurveRead::Hold;
        c.compare(source.clone()).unwrap();
        c.review_command(Act::Command(Command::Row(false)));
        let button = c.revision.clone();
        c.choose_channels(Some(0)).unwrap();
        assert!(!Arc::ptr_eq(&button, &c.revision));
        let r = c.review.as_ref().unwrap();
        assert_eq!((r.at, r.frame.selected), (0, 1));
        assert_eq!(r.changes, [1, 2]);
        assert_eq!(r.frame.sample(0.8), before[0].offset);
        c.choose_channels(Some(1)).unwrap();
        c.choose_channels(Some(4)).unwrap();
        let r = c.review.as_ref().unwrap();
        let mut edited = before.clone();
        edited[1].t = 1.625;
        assert!(r.partial() && r.channels.curve_excluded());
        assert_eq!(r.changes, [1]);
        assert_eq!(r.frame.keys, edited);
        assert_eq!(r.frame.cursor, 1.625);
        assert_eq!(r.frame.interpolation, CameraInterpolation::Auto);
        assert_eq!(r.projected.len(), 4);
        assert_eq!(r.projected[0].offset, r.projected[1].offset);
        assert_eq!(r.projected[1].t, 0.4);
        assert_eq!(r.projected[2].t, 2.025);
        let projected = r.projected.clone();
        assert!(c.choose_channels(Some(3)).is_err());
        assert_eq!(c.review.as_ref().unwrap().projected, projected);
        assert_eq!(c.frame.keys, before);
        assert!(c.undo.is_empty() && c.redo.is_empty());

        let mut stale = source.clone();
        stale.keys[0].offset[0] += 1.;
        assert!(c.accept(&stale).is_err());
        assert!(c.undo.is_empty());
        let accepted = c.accept(&source).unwrap();
        assert_eq!(accepted.shots[1].camera.keys, projected);
        assert_eq!(accepted.shots[0], c.original.shots[0]);
        assert_eq!(accepted.animations, c.original.animations);
        assert_eq!(accepted.audio, c.original.audio);
        assert_eq!(c.undo.len(), 1);
        t.source.as_mut().unwrap().2 = accepted;
        t.adjust(Command::Undo).unwrap();
        assert_eq!(camera(&mut t).frame.keys, before);
        t.adjust(Command::Redo).unwrap();
        assert_eq!(camera(&mut t).frame.keys, edited);
        assert_eq!(camera(&mut t).imported(), Some(&source));
        stale = source.clone();
        stale.position_curve = CameraCurveRead::Linear;
        assert!(t.commit_checked(dir.path(), None, Some(&stale)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        t.commit_checked(dir.path(), None, Some(&source)).unwrap();
        let saved = cutscene::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.shots[1].camera_keys, edited);
        assert_eq!(
            saved.shots[1].camera_interpolation,
            CameraInterpolation::Auto
        );
    }

    #[test]
    fn selective_camera_keeps_exact_script_time_and_curve_only_returns_to_the_same_key() {
        let body = BODY.replace(
            "subject=\"Tower\"",
            "subject=\"Tower\"\ncamera_keys=[{t=0.0,offset=[1,2,3]},{t=1.1254321,offset=[4,5,6]},{t=3.0,offset=[7,8,9]}]",
        );
        let (_dir, path, mut t) = timeline(&body, Lane::Camera);
        t.arm_camera(None).unwrap();
        let c = camera(&mut t);
        c.frame.select(2).unwrap();
        let mut source = receipt(c);
        source.keys[1].t = 1.5;
        source.keys[1].offset[2] = 66.;
        source.position_curve = CameraCurveRead::Linear;
        c.compare(source.clone()).unwrap();
        c.choose_channels(Some(3)).unwrap();
        let r = c.review.as_ref().unwrap();
        assert_eq!(r.frame.keys[1].t, 1.1254321);
        assert_eq!(r.projected[1].t, 1.125);
        assert_eq!(r.projected[1].offset, [4., 5., 66.]);
        c.choose_channels(Some(2)).unwrap();
        let r = c.review.as_ref().unwrap();
        assert!(r.changes.is_empty());
        assert_eq!(r.frame.keys, c.frame.keys);
        assert_eq!(r.frame.interpolation, CameraInterpolation::Linear);
        assert_eq!((r.frame.selected, r.frame.cursor), (2, 3.));
        c.choose_channels(None).unwrap();
        let r = c.review.as_ref().unwrap();
        assert!(!r.partial());
        assert_eq!(r.frame.keys, source.keys);
        c.review_command(Act::Command(Command::Cancel));
        assert!(c.undo.is_empty() && c.redo.is_empty() && c.review.is_none());
        assert_eq!((c.frame.selected, c.frame.cursor), (2, 3.));
        assert_eq!(fs::read_to_string(path).unwrap(), body);
    }

    #[test]
    fn selective_camera_rejects_invalid_mixed_radius_and_unsupported_curve_without_losing_preview()
    {
        let body = BODY.replace(
            "subject=\"Tower\"",
            "subject=\"Tower\"\ncamera_keys=[{t=0.0,offset=[800,0,0]},{t=3.0,offset=[1,2,3]}]",
        );
        for curve in [CameraCurveRead::Custom, CameraCurveRead::Unavailable] {
            let (_dir, path, mut t) = timeline(&body, Lane::Camera);
            t.arm_camera(None).unwrap();
            let c = camera(&mut t);
            let mut source = receipt(c);
            source.keys[0].offset = [0., 800., 0.];
            source.position_curve = curve;
            c.compare(source.clone()).unwrap();
            for id in [0, 2, 3, 4, usize::MAX] {
                assert!(c.choose_channels(Some(id)).is_err());
                let review = c.review.as_ref().unwrap();
                assert!(!review.partial());
                assert_eq!(review.frame.keys, source.keys);
                assert_eq!(review.frame.imported.as_deref(), Some(&source));
            }
            c.choose_channels(Some(1)).unwrap();
            let r = c.review.as_ref().unwrap();
            assert_eq!(r.frame.keys[0].offset, [0.; 3]);
            assert_eq!(r.frame.interpolation, CameraInterpolation::Auto);
            assert!(c.undo.is_empty() && c.redo.is_empty());
            assert_eq!(fs::read_to_string(path).unwrap(), body);
        }
    }
}
