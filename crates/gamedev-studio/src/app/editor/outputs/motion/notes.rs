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
    pub(in crate::app::editor) fn for_model(&self, sha: String) -> Self {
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
    Some(format!(
        "{heading}\n{model}Sheet SHA-256 {}\n{}",
        revision.sha,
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
    let mut matching = notes.iter().filter(|n| n.revision == revision);
    let active = matching.clone().find(|n| Some(n.cell) == selected);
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
    // Advance from the current note and wrap back to the first marked pose.
    let next = if active.is_some() {
        matching
            .clone()
            .skip_while(|n| Some(n.cell) != selected)
            .nth(1)
            .or_else(|| matching.next())
    } else {
        matching.next()
    };
    if let Some(next) = next.filter(|n| Some(n.cell) != selected) {
        let cell = next.cell;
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
        assert_eq!(
            note,
            "Walk · side · sample 2 · 0.500 s\nSheet SHA-256 abc\nFoot slides"
        );
        assert!(reference(&layout, &marker, (0, 0), "Foot slides").unwrap() != note);
        assert!(reference(&layout, &marker, (0, 2), "Foot slides").is_none());
        layout.angles[0] = "front".into();
        assert!(Revision::new(0, "abc", &layout).unwrap() != marker);
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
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
