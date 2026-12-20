//! Local review drafts belong to one selected event or Project review. A time alone
//! cannot identify a sample, because a contact sheet may repeat timestamps.
use super::*;

type CellId = (usize, usize);

#[derive(Clone, PartialEq, Eq)]
struct Revision {
    file: usize,
    sha: String,
    geometry: [u8; 32],
    model_sha: Option<String>,
}

impl Revision {
    fn new(file: usize, sha: &str, layout: &MotionLayout) -> Option<Self> {
        layout.extent()?;
        let geometry = Sha256::digest(serde_json::to_vec(layout).ok()?).into();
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
    drafts: Rc<std::cell::RefCell<Vec<Draft>>>,
    model_sha: Option<String>,
}

impl MotionNotes {
    pub(super) fn model_revision(&self) -> Option<&str> {
        self.model_sha.as_deref()
    }

    pub(in crate::app) fn for_model(&self, sha: String) -> Self {
        Self {
            drafts: self.drafts.clone(),
            model_sha: Some(sha),
        }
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
        bar = bar
            .child(div().flex_1().min_w_0().child(input.clone()))
            .child(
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
                "Keep this pose note locally while this result stays selected",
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
                        cx.new(|cx| TextInput::new(cx, "Session note for this pose…", false));
                    window.focus(&input.read(cx).focus_handle(), cx);
                    b.motion.notes.drafts.borrow_mut().push(Draft {
                        revision: identity.clone(),
                        cell,
                        input,
                    });
                    cx.notify();
                },
            ));
        bar = bar
            .child(routes::measure_tool("mark-motion-note", true, add, cx))
            .child(label("Selected result only").truncate().flex_1().min_w_0());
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
    Some(bar)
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
