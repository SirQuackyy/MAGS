//! Local review drafts belong to one selected event or Project review. A time alone
//! cannot identify a sample, because a contact sheet may repeat timestamps.
mod store;
use super::*;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

pub(in crate::app) struct SavedMotionNotes {
    path: std::path::PathBuf,
    files: Option<RefCell<Vec<store::Note>>>,
}

#[derive(Default)]
struct StorageStatus {
    saving: bool,
    message: Option<&'static str>,
}

type CellId = (usize, usize);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    file: usize,
    sha: String,
    geometry: [u8; 32],
    model_sha: Option<String>,
}

impl Revision {
    fn new(file: usize, sha: &str, layout: &MotionLayout) -> Option<Self> {
        layout.extent()?;
        // Supplemental measurements do not change the identity of the image cells.
        let mut geometry = layout.clone();
        geometry.root_displacements_m = None;
        let geometry = Sha256::digest(serde_json::to_vec(&geometry).ok()?).into();
        Some(Self {
            file,
            sha: sha.to_owned(),
            geometry,
            model_sha: None,
        })
    }

    fn current(browser: &Browser) -> Option<Self> {
        let chosen = browser.chosen.as_ref()?;
        let file = browser.files.iter().position(|item| item.same(chosen))?;
        let loaded = browser.loaded.as_ref()?;
        let layout = layout(browser, loaded.photo.as_ref()?)?;
        let mut revision = Self::new(file, &loaded.sha, layout)?;
        revision
            .model_sha
            .clone_from(&browser.motion.notes.model_sha);
        Some(revision)
    }
}

// Only the draft text and its identity can follow a Workflow event back
// into Review. Every visit must still verify the receipt and decode the sheet.
#[derive(Clone, Default)]
pub(in crate::app) struct MotionNotes {
    drafts: Rc<RefCell<Vec<Draft>>>,
    model_sha: Option<String>,
    saved: Option<Rc<SavedMotionNotes>>,
    storage_status: Rc<RefCell<StorageStatus>>,
}

impl MotionNotes {
    pub(in crate::app::editor::outputs) fn focus_in_note(&self, window: &Window, cx: &gpui::App) -> bool {
        self.drafts.borrow().iter().any(|draft| {
            draft.input.read(cx).focus_handle().is_focused(window)
        })
    }

    pub(super) fn model_revision(&self) -> Option<&str> {
        self.model_sha.as_deref()
    }

    pub(in crate::app) fn for_model(&self, sha: String) -> Self {
        Self {
            drafts: self.drafts.clone(),
            model_sha: Some(sha),
            ..self.clone()
        }
    }

    pub(in crate::app) fn load_saved(root: &Path, scope: impl Serialize) -> Option<SavedMotionNotes> {
        let path = store::path(root, scope)?;
        let files = store::load(&path).ok().map(RefCell::new);
        Some(SavedMotionNotes { path, files })
    }

    pub(in crate::app) fn with_saved(mut self, saved: Option<SavedMotionNotes>) -> Self {
        self.saved = saved.map(Rc::new);
        self
    }
}

pub(super) fn hydrate(browser: &Browser, cx: &mut Context<StudioApp>) {
    let Some(revision) = Revision::current(browser) else { return };
    let notes = &browser.motion.notes;
    let Some(files) = notes.saved.as_ref().and_then(|saved| saved.files.as_ref()) else {
        return;
    };
    let layout = &browser.motion.layouts[revision.file];
    let mut drafts = notes.drafts.borrow_mut();
    for note in files.borrow().iter().filter(|note| note.key.revision == revision) {
        let cell = note.key.cell;
        if layout.cell(cell.0, cell.1).is_none()
            || drafts.iter().any(|draft| draft.revision == revision && draft.cell == cell)
        {
            continue;
        }
        let input = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Note for this pose…", false);
            input.text.clone_from(&note.text);
            input
        });
        drafts.push(Draft {
            revision: revision.clone(),
            cell,
            input,
            saved_text: Some(note.text.clone()),
        });
    }
}

pub(super) fn markers(browser: &Browser) -> Vec<CellId> {
    let drafts = browser.motion.notes.drafts.borrow();
    if drafts.is_empty() {
        return Vec::new();
    }
    let Some(revision) = Revision::current(browser) else {
        return Vec::new();
    };
    drafts
        .iter()
        .filter(|n| n.revision == revision)
        .map(|n| n.cell)
        .collect()
}

struct Draft {
    revision: Revision,
    cell: CellId,
    input: Entity<TextInput>,
    saved_text: Option<String>,
}

fn reference(
    layout: &MotionLayout,
    revision: &Revision,
    (angle, sample): CellId,
    text: &str,
) -> Option<String> {
    layout.cell(angle, sample)?;
    let clip = layout.clip.as_deref().unwrap_or("Turntable");
    let heading = format!(
        "{clip} · {} · sample {} · {:.3} s",
        layout.angles[angle],
        sample + 1,
        layout.times_s[sample]
    );
    let model = revision
        .model_sha
        .as_ref()
        .map(|sha| format!("GLB SHA-256 {sha}\n"))
        .unwrap_or_default();
    let geometry: String = revision.geometry.iter().map(|byte| format!("{byte:02x}")).collect();
    Some(format!(
        "{heading}\nRecorded time {} s · sheet {} · angle {}\n{model}Sheet SHA-256 {}\nLayout SHA-256 {}\n{}",
        layout.times_s[sample],
        revision.file + 1,
        angle + 1,
        revision.sha,
        geometry,
        text.trim()
    ))
}

pub(super) fn controls(
    browser: &Browser,
    scope: &Option<OutputScope>,
    cx: &mut Context<StudioApp>,
) -> Option<Div> {
    let revision = Revision::current(browser)?;
    let motion = &browser.motion;
    let selected = motion.selection;
    let notes = motion.notes.drafts.borrow();
    let active = notes
        .iter()
        .find(|n| n.revision == revision && Some(n.cell) == selected);
    let mut bar = row().h(px(32.)).px_1().gap_1().flex_none();
    if let Some(note) = active {
        let input = note.input.clone();
        let cell = note.cell;
        let identity = revision.clone();
        bar = bar.child(div().flex_1().min_w_0().child(input.clone()));
        if let Some(saved) = motion.notes.saved.as_ref().filter(|saved| saved.files.is_some()) {
            let path = saved.path.clone();
            let key = store::Key { revision: revision.clone(), cell };
            let pending = motion.notes.storage_status.borrow().saving;
            let save = inspect_control(tool("save-motion-note", if pending { "Saving…" } else { "Save" }, false), !pending)
                .tooltip(crate::app::perf::tip(
                    "Save this note on this computer for the exact clip, sheet and sample. Clear the text and save to remove a saved note.",
                ))
                .on_click(OutputScope::inspect(scope, browser, cx, move |app, window, cx| {
                    let b = &app.editor.outputs;
                    if b.motion.selection != Some(key.cell)
                        || Revision::current(b).as_ref() != Some(&key.revision)
                        || b.motion.notes.storage_status.borrow().saving
                    {
                        return;
                    }
                    let handle = b.motion.notes.clone();
                    let drafts = handle.drafts.borrow();
                    let Some(draft) = drafts.iter().find(|draft| draft.revision == key.revision && draft.cell == key.cell) else { return };
                    let previous = draft.saved_text.clone();
                    let text = draft.input.read(cx).text.trim();
                    let replacement = (!text.is_empty()).then(|| text.to_owned());
                    if replacement.as_deref().is_some_and(|text| !store::valid_text(text)) {
                        handle.storage_status.borrow_mut().message = Some("Enter a single line of up to 512 bytes.");
                        cx.notify();
                        return;
                    }
                    if replacement == previous {
                        handle.storage_status.borrow_mut().message = Some(if previous.is_some() {
                            "Pose note is already saved."
                        } else {
                            "Enter a note before saving."
                        });
                        cx.notify();
                        return;
                    }
                    drop(drafts);
                    if handle.focus_in_note(window, cx) {
                        window.focus(&app.pane_focus(window), cx);
                    }
                    *handle.storage_status.borrow_mut() = StorageStatus { saving: true, message: None };
                    let (path, key) = (path.clone(), key.clone());
                    cx.spawn(async move |app, cx| {
                        let (worker_key, worker_text) = (key.clone(), replacement.clone());
                        let result = cx.background_executor().spawn(async move {
                            store::update(&path, worker_key, previous.as_deref(), worker_text)
                        }).await;
                        let _ = app.update(cx, |_, cx| {
                            let mut status = handle.storage_status.borrow_mut();
                            status.saving = false;
                            status.message = Some(match result {
                                Ok(()) => {
                                    if let Some(files) = handle.saved.as_ref().and_then(|saved| saved.files.as_ref()) {
                                        let mut files = files.borrow_mut();
                                        files.retain(|note| note.key != key);
                                        if let Some(text) = &replacement {
                                            files.push(store::Note { key: key.clone(), text: text.clone() });
                                        }
                                    }
                                    let mut drafts = handle.drafts.borrow_mut();
                                    if let Some(index) = drafts.iter().position(|draft| draft.revision == key.revision && draft.cell == key.cell) {
                                        if replacement.is_none() && drafts[index].input.read(cx).text.trim().is_empty() {
                                            drafts.remove(index);
                                        } else {
                                            drafts[index].saved_text.clone_from(&replacement);
                                        }
                                    }
                                    if replacement.is_some() { "Pose note saved locally." } else { "Saved pose note removed." }
                                }
                                Err(_) => "Could not save. Reopen the preview and try again.",
                            });
                            cx.notify();
                        });
                    }).detach();
                    cx.notify();
                }));
            bar = bar.child(routes::measure_tool("save-motion-note", true, save, cx));
        }
        bar = bar.child(
                inspect_control(tool("copy-motion-note", "Copy note", false), true)
                    .tooltip(crate::app::perf::tip(
                        "Copy feedback with the clip, angle, sample time and sheet revision",
                    ))
                    .on_click(OutputScope::inspect(
                        scope,
                        browser,
                        cx,
                        move |app, _, cx| {
                            let browser = &app.editor.outputs;
                            if browser.motion.selection != Some(cell)
                                || Revision::current(browser).as_ref() != Some(&identity)
                            {
                                return;
                            }
                            let layout = &browser.motion.layouts[identity.file];
                            if let Some(text) =
                                reference(layout, &identity, cell, &input.read(cx).text)
                            {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                            }
                        },
                    )),
            );
    } else if let Some(cell) = selected {
        let identity = revision.clone();
        let add = inspect_control(tool("mark-motion-note", "Add note", false), true)
            .tooltip(crate::app::perf::tip(
                "Add feedback to this exact pose",
            ))
            .on_click(OutputScope::inspect(
                scope,
                browser,
                cx,
                move |app, window, cx| {
                    let b = &mut app.editor.outputs;
                    if b.motion.selection != Some(cell)
                        || Revision::current(b).as_ref() != Some(&identity)
                        || b.motion
                            .notes
                            .drafts
                            .borrow()
                            .iter()
                            .any(|n| n.revision == identity && n.cell == cell)
                    {
                        return;
                    }
                    let input =
                        cx.new(|cx| TextInput::new(cx, "Note for this pose…", false));
                    window.focus(&input.read(cx).focus_handle(), cx);
                    b.motion.notes.drafts.borrow_mut().push(Draft {
                        revision: identity.clone(),
                        cell,
                        input,
                        saved_text: None,
                    });
                    cx.notify();
                },
            ));
        bar = bar
            .child(routes::measure_tool("mark-motion-note", true, add, cx))
            .child(label(if motion.notes.saved.is_some() {
                "Local pose feedback"
            } else {
                "Selected result only"
            }).truncate().flex_1().min_w_0());
    } else {
        bar = bar.child(label("Session notes").flex_1().min_w_0().truncate());
    }
    let marked = notes.iter().filter(|n| n.revision == revision).map(|n| n.cell);
    if let Some(cell) = next_note(marked, selected) {
        let go = inspect_control(tool("jump-motion-note", "Next note", false), true).on_click(
            OutputScope::inspect(scope, browser, cx, move |app, w, cx| {
                let b = &mut app.editor.outputs;
                if b.motion.selection == selected
                    && Revision::current(b).as_ref() == Some(&revision)
                {
                    b.motion.scrub = None;
                    b.motion.selection = Some(cell);
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                }
            }),
        );
        bar = bar.child(routes::measure_tool("jump-motion-note", true, go, cx));
    } else if selected.is_none() {
        return None;
    }
    let message = motion.notes.storage_status.borrow().message.or_else(|| {
        motion.notes.saved.as_ref().filter(|saved| saved.files.is_none()).map(|_| {
            "Saved pose notes could not be read."
        })
    });
    if let Some(message) = message {
        Some(col().child(bar).child(label(message).px_2().h(px(18.))))
    } else {
        Some(bar)
    }
}

pub(super) fn status_visible(browser: &Browser) -> bool {
    let notes = &browser.motion.notes;
    notes.storage_status.borrow().message.is_some()
        || notes.saved.as_ref().is_some_and(|saved| saved.files.is_none())
}

fn next_note(cells: impl Iterator<Item = CellId>, selected: Option<CellId>) -> Option<CellId> {
    // Visit notes in the selected camera first, in sample order, then wrap
    // through the other cameras. Exact cell indices also work at tied times.
    let (camera, sample) = selected.unwrap_or_default();
    cells
        .filter(|&cell| Some(cell) != selected)
        .min_by_key(|&(angle, index)| (angle < camera, angle, angle == camera && index < sample, index))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_pose_includes_revision_and_sample_even_at_equal_times() {
        let mut layout = MotionLayout {
            clip: Some("Walk".into()),
            angles: vec!["side".into()],
            times_s: vec![0.5, 0.5],
            cell_width: 256,
            cell_height: 256,
            header_height: 24,
            loop_seam: None,
            root_displacements_m: None,
        };
        let marker = Revision::new(0, "abc", &layout).unwrap();
        assert!(Revision::new(1, "abc", &layout).unwrap() != marker);
        assert!(Revision::new(0, "def", &layout).unwrap() != marker);
        let note = reference(&layout, &marker, (0, 1), "  Foot slides  ").unwrap();
        let mut model = marker.clone();
        model.model_sha = Some("model-a".into());
        let exported = reference(&layout, &model, (0, 1), "Foot slides").unwrap();
        assert!(exported.contains("GLB SHA-256 model-a\nSheet SHA-256 abc"));
        let other = Revision {
            model_sha: Some("model-b".into()),
            ..model.clone()
        };
        assert!(other != model && marker != model);
        assert_eq!(note, format!(
            "Walk · side · sample 2 · 0.500 s\nRecorded time 0.5 s · sheet 1 · angle 1\nSheet SHA-256 abc\nLayout SHA-256 {}\nFoot slides",
            studio_core::golden::sha256_hex(&serde_json::to_vec(&layout).unwrap()),
        ));
        assert!(reference(&layout, &marker, (0, 0), "Foot slides").unwrap() != note);
        assert!(reference(&layout, &marker, (0, 2), "Foot slides").is_none());
        layout.root_displacements_m = Some(vec![[0.; 3], [1., 0., 0.]]);
        assert!(Revision::new(0, "abc", &layout).unwrap() == marker);
        layout.angles[0] = "front".into();
        assert!(Revision::new(0, "abc", &layout).unwrap() != marker);
        layout.times_s[0] = 0.499_875;
        let subframe = Revision::new(1, "abc", &layout).unwrap();
        assert!(reference(&layout, &subframe, (0, 0), "Heel")
            .unwrap()
            .contains("Recorded time 0.499875 s · sheet 2 · angle 1"));
    }

    #[test]
    fn note_navigation_follows_samples_in_a_camera_instead_of_creation_order() {
        let marks = [(2, 7), (0, 8), (1, 9), (1, 1), (1, 6)];
        let next = |selected| next_note(marks.into_iter(), selected);
        assert_eq!(next(None), Some((0, 8)));
        assert_eq!(next(Some((1, 3))), Some((1, 6)));
        assert_eq!(next(Some((1, 9))), Some((1, 1)));
        assert_eq!(next(Some((2, 7))), Some((0, 8)));
        assert_eq!(next_note([(0, 0)].into_iter(), Some((0, 0))), None);
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app) fn lab_motion_note_text(&self, cx: &gpui::App) -> Option<String> {
        let browser = &self.editor.outputs;
        let revision = Revision::current(browser)?;
        let cell = browser.motion.selection?;
        let note = self.lab_motion_note()?;
        reference(browser.motion.layouts.get(revision.file)?, &revision, cell, &note.read(cx).text)
    }

    pub(in crate::app) fn lab_motion_note_saved(&self) -> bool {
        let browser = &self.editor.outputs;
        browser.motion.notes.storage_status.borrow().message == Some("Pose note saved locally.")
    }

    pub(in crate::app) fn lab_motion_note(&self) -> Option<Entity<TextInput>> {
        let browser = &self.editor.outputs;
        let revision = Revision::current(browser)?;
        let cell = browser.motion.selection?;
        browser
            .motion
            .notes
            .drafts
            .borrow()
            .iter()
            .find(|n| n.revision == revision && n.cell == cell)
            .map(|n| n.input.clone())
    }
}
