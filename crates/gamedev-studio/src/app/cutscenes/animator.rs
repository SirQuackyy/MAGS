//! Optional Animator cues live in the open script. Only the existing, explicit
//! Save script and Build in Unity actions can publish or dispatch anything.
#[cfg(debug_assertions)]
pub(super) mod check;
mod picker;
pub(super) mod timing;
use super::*;
use crate::widgets::InputEvent;
use anyhow::{ensure, Context as _, Result};
use gpui::{App, Div, Window};
use std::rc::Rc;
use studio_core::cutscene::ShotTrigger;

const LIMIT: usize = 2 * 1024 * 1024;
const STALE: &str =
    "The script or project changed. Cancel and reopen this trigger. Your script was kept.";

#[derive(Clone, Copy)]
enum Edit {
    Add,
    Change(usize),
    Remove(usize),
}

impl Edit {
    fn slot(self) -> Option<usize> {
        match self {
            Self::Add => None,
            Self::Change(i) | Self::Remove(i) => Some(i),
        }
    }
}

#[derive(Debug, PartialEq)]
struct Review {
    text: String,
    before: Option<String>,
    after: Option<String>,
}

fn describe(link: &ShotTrigger) -> String {
    format!("+{} s  ·  {}  →  {}", link.at, link.target, link.trigger)
}

// All signal names in a validated plan use the bridge's filename alphabet.
// Unity identifies the asset by the trimmed, case-insensitive filename.
fn signal_key(name: &str) -> &str {
    match name.trim_matches('.') {
        "" => "Signal",
        key => key,
    }
}

fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 256
        && !target.contains('\\')
        && !target.chars().any(char::is_control)
        && target
            .split('/')
            .all(|s| !matches!(s, "" | "." | "..") && s.trim() == s)
}

fn prepare(
    text: &str,
    name: &str,
    index: usize,
    id: &str,
    edit: Edit,
    [target, trigger, seconds]: [&str; 3],
) -> Result<Review> {
    ensure!(
        text.len() <= LIMIT,
        "This script exceeds the 2 MiB editor limit."
    );
    let mut script = cutscene::parse(text)?;
    let shot = script
        .shots
        .get_mut(index)
        .filter(|s| s.id == id)
        .context(STALE)?;
    let before = edit
        .slot()
        .map(|slot| shot.triggers.get(slot).map(describe).context(STALE))
        .transpose()?;
    let staged = if let Edit::Remove(slot) = edit {
        shot.triggers.remove(slot);
        None
    } else {
        ensure!(
            valid_target(target),
            "Enter an exact hierarchy path such as Actors/Gate."
        );
        ensure!(
            !trigger.is_empty()
                && trigger.len() <= 64
                && trigger
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')),
            "Use 1–64 letters, digits, dots, hyphens or underscores for the Trigger parameter."
        );
        let at: f64 = seconds
            .trim()
            .parse()
            .context("Enter seconds within this shot.")?;
        ensure!(
            at.is_finite() && (0.0..=shot.duration).contains(&at),
            "Enter 0 to {} seconds within this shot.",
            shot.duration
        );
        let link = ShotTrigger {
            target: target.into(),
            trigger: trigger.into(),
            at,
        };
        if let Edit::Change(slot) = edit {
            ensure!(
                shot.triggers[slot] != link,
                "Change the time, target or parameter first."
            );
            shot.triggers[slot] = link.clone();
        } else {
            shot.triggers.push(link.clone());
        }
        Some(link)
    };
    let patched = cutscene::patch_shot_triggers(text, index, &shot.triggers)?;
    ensure!(
        patched.len() <= LIMIT,
        "The result exceeds the 2 MiB script limit."
    );
    ensure!(
        cutscene::parse(&patched)? == script,
        "The patch changed unrelated script data. Edit the script directly."
    );
    let plan = cutscene::plan(&script, name)?;
    let after = staged
        .map(|link| -> Result<String> {
            let time = cutscene::cue_time(&script, index, link.at)?;
            let matches = |s: &cutscene::SignalPlan| {
                s.kind == "trigger"
                    && s.target.as_deref() == Some(link.target.as_str())
                    && s.trigger.as_deref() == Some(link.trigger.as_str())
            };
            let mut exact = plan.signals.iter().filter(|s| matches(s) && s.time == time);
            let signal = exact
                .next()
                .filter(|s| s.shot == id)
                .context("No unique Timeline cue for this link. Check adjacent shots.")?;
            ensure!(
                exact.next().is_none(),
                "This Trigger already fires on that Timeline millisecond."
            );
            ensure!(
                plan.signals.iter().all(|s| {
                    !signal_key(&signal.name).eq_ignore_ascii_case(signal_key(&s.name))
                        || (s.name == signal.name && matches(s))
                }),
                "Signal {} already identifies a different cue. Choose a distinct object or Trigger name.",
                signal.name
            );
            Ok(format!("{}  ·  Timeline {time:.3} s", describe(&link)))
        })
        .transpose()?;
    Ok(Review {
        text: patched,
        before,
        after,
    })
}

#[derive(Clone)]
struct Source {
    revision: Arc<Revision>,
    field: Entity<TextInput>,
    text: Arc<str>,
    script: CutsceneScript,
    name: String,
}

impl Source {
    fn current(&self, app: &StudioApp, cx: &App) -> bool {
        app.cutscene_action(&self.revision).is_some()
            && app.cutscene_ui.editor.as_ref().is_some_and(|ed| {
                ed.base == self.revision && ed.field.entity_id() == self.field.entity_id()
            })
            && self.field.read(cx).text == self.text.as_ref()
            && !self.field.read(cx).composition_pending()
            && self.revision.matches_disk()
    }
}

pub(super) struct Draft {
    key: Rc<()>,
    source: Rc<Source>,
    index: usize,
    edit: Edit,
    fields: [Entity<TextInput>; 3],
    picker: picker::Picker,
    timing: Option<timing::Guide>,
    review: Option<Review>,
    error: Option<String>,
}

#[derive(Clone, Copy)]
enum Step {
    Review,
    Apply,
    Back,
    Cancel,
}

impl Draft {
    // A form belongs to the same editor entity and exact script revision.
    // Renew the callback key and source when the document returns. Old
    // callbacks must remain invalid even when the bytes are identical.
    pub(super) fn restore(&mut self, base: &Arc<Revision>, editor: &Editor) {
        self.key = Rc::new(());
        self.picker.clear();
        if self.source.revision == *base
            && editor.base == *base
            && self.source.field.entity_id() == editor.field.entity_id()
        {
            self.source = Rc::new(Source {
                revision: base.clone(),
                ..(*self.source).clone()
            });
        }
    }

    pub(super) fn detached(&self, ui: &CutsceneUi, cx: &mut Context<StudioApp>) -> Option<Div> {
        if ui.current(&self.source.revision) {
            return None;
        }
        // The replacement may contain no shots at all. Keep a visible way
        // to recover the pending values and cancel even then.
        let [target, trigger, time] = self.fields.each_ref().map(|v| v.read(cx).text.clone());
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(note(
                    "The saved script changed. This Animator draft cannot be applied.",
                    WARN,
                ))
                .child(note(format!("{target}  →  {trigger}  ·  {time} s"), TEXT))
                .child(div().flex().child(self.control(Step::Cancel, cx))),
        )
    }

    fn prepare(&self, cx: &App) -> Result<Review> {
        ensure!(
            !self.fields.iter().any(|f| f.read(cx).composition_pending()),
            "Finish composing the text first."
        );
        let src = &self.source;
        prepare(
            &src.text,
            &src.name,
            self.index,
            &src.script.shots[self.index].id,
            self.edit,
            self.fields.each_ref().map(|f| f.read(cx).text.as_str()),
        )
    }

    fn review(&mut self, cx: &App) {
        match self.prepare(cx) {
            Ok(review) => self.review = Some(review),
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }
}

impl StudioApp {
    pub(in crate::app::cutscenes) fn pending_animator(&mut self, cx: &mut Context<Self>) -> bool {
        if self.cutscene_ui.animator_link.is_none() {
            return false;
        }
        self.cutscene_ui.message =
            Some("Apply or cancel the Animator trigger before continuing.".into());
        cx.notify();
        true
    }

    fn start_trigger(
        &mut self,
        src: &Rc<Source>,
        index: usize,
        edit: Edit,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cutscene_ui.animator_link.is_some() {
            return;
        }
        if !src.current(self, cx) {
            self.cutscene_ui.message =
                Some("Refresh the script and finish any pending edits first.".into());
            cx.notify();
            return;
        }
        let Some(shot) = src.script.shots.get(index) else {
            return;
        };
        let link = edit.slot().and_then(|slot| shot.triggers.get(slot));
        if edit.slot().is_some() && link.is_none() {
            return;
        }
        let fields = [
            (
                "Actors/Gate",
                link.map(|l| l.target.clone())
                    .or_else(|| shot.subject.clone())
                    .unwrap_or_default(),
            ),
            ("Open", link.map(|l| l.trigger.clone()).unwrap_or_default()),
            ("0", link.map_or(0., |l| l.at).to_string()),
        ]
        .map(|(hint, value)| {
            cx.new(|cx| {
                let mut input = TextInput::new(cx, hint, false);
                input.edit_selected_text(value);
                input
            })
        });
        let mut draft = Draft {
            key: Rc::new(()),
            source: src.clone(),
            index,
            edit,
            picker: picker::Picker::new(&fields, &src.field, w, cx),
            timing: None,
            fields,
            review: None,
            error: None,
        };
        if matches!(edit, Edit::Remove(_)) {
            draft.review(cx);
        } else {
            for field in &draft.fields {
                // Enter reviews only. A held or late key cannot apply the patch.
                cx.subscribe(field, |app, field, event: &InputEvent, cx| {
                    let Some(draft) = app.cutscene_ui.animator_link.as_ref().filter(|d| {
                        d.review.is_none()
                            && d.fields.contains(&field)
                            && app.cutscene_ui.current(&d.source.revision)
                    }) else {
                        return;
                    };
                    if field.read(cx).composition_pending() {
                        return;
                    }
                    match event {
                        InputEvent::Cancel => {
                            app.cutscene_ui.animator_link = None;
                            app.cutscene_ui.message = None;
                        }
                        InputEvent::Submit(_) if !draft.picker.running() => {
                            let current = draft.source.current(app, cx);
                            let Some(draft) = app.cutscene_ui.animator_link.as_mut() else {
                                return;
                            };
                            draft.key = Rc::new(());
                            draft.error = None;
                            if current {
                                draft.review(cx);
                            } else {
                                draft.picker.clear();
                                draft.error = Some(STALE.into());
                            }
                        }
                        _ => return,
                    }
                    cx.notify();
                })
                .detach();
            }
            w.focus(&draft.fields[0].read(cx).focus_handle(), cx);
        }
        self.cutscene_ui.animator_link = Some(draft);
        cx.notify();
    }

    fn trigger_step(&mut self, key: &Rc<()>, step: Step, w: &mut Window, cx: &mut Context<Self>) {
        if !self
            .cutscene_ui
            .animator_link
            .as_ref()
            .is_some_and(|d| Rc::ptr_eq(&d.key, key))
        {
            return;
        }
        let Some(mut draft) = self.cutscene_ui.animator_link.take() else {
            return;
        };
        cx.notify();
        if matches!(step, Step::Cancel) {
            self.cutscene_ui.message = None;
            return;
        }
        if draft.picker.running() {
            self.cutscene_ui.animator_link = Some(draft);
            return;
        }
        draft.key = Rc::new(());
        // Retain the read-only snapshot through Review and Back. Editing a
        // field, changing the source or switching projects still retires it.
        draft.error = None;
        if !draft.source.current(self, cx) {
            draft.picker.clear();
            draft.error = Some(STALE.into());
        } else {
            match step {
                Step::Back => {
                    draft.review = None;
                    w.focus(&draft.fields[0].read(cx).focus_handle(), cx);
                }
                Step::Review => draft.review(cx),
                Step::Apply => {
                    let src = &draft.source;
                    if let Some(review) = &draft.review {
                        if draft.prepare(cx).as_ref().ok() == Some(review)
                            && src.field.update(cx, |input, cx| {
                                input.apply_document_edit(&src.text, &review.text, w, cx)
                            })
                        {
                            w.focus(&src.field.read(cx).focus_handle(), cx);
                            self.cutscene_ui.message = Some("Animator change staged in the script. Undo or Save script. Unity is unchanged.".into());
                            return;
                        }
                    }
                    draft.error = Some(STALE.into());
                }
                Step::Cancel => unreachable!(),
            }
        }
        self.cutscene_ui.animator_link = Some(draft);
    }
}

fn note(label: impl Into<SharedString>, color: u32) -> Div {
    div().text_xs().text_color(rgb(color)).child(label.into())
}

impl Draft {
    fn control(&self, step: Step, cx: &mut Context<StudioApp>) -> impl IntoElement {
        let (id, label, color) = match step {
            Step::Review => ("cs-trigger-review", "Review trigger", ACCENT),
            Step::Apply if matches!(self.edit, Edit::Remove(_)) => {
                ("cs-trigger-apply", "Remove from draft", WARN)
            }
            Step::Apply => ("cs-trigger-apply", "Apply to draft", OK),
            Step::Back => ("cs-trigger-back", "Back", MUTED),
            Step::Cancel => ("cs-trigger-cancel", "Cancel", MUTED),
        };
        let key = self.key.clone();
        let b = button(id, label, color);
        #[cfg(debug_assertions)]
        let b = check::button(id, b, cx);
        b.on_click(cx.listener(move |app, _, w, cx| app.trigger_step(&key, step, w, cx)))
    }

    fn form(&self, cx: &mut Context<StudioApp>) -> Div {
        let shot = &self.source.script.shots[self.index];
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL));
        let mut actions = div().flex().flex_wrap().gap_1();
        if let Some(review) = &self.review {
            let title = match self.edit {
                Edit::Add => "Add Animator trigger",
                Edit::Change(_) => "Edit Animator trigger",
                Edit::Remove(_) => "Remove Animator trigger",
            };
            body = body
                .child(note(format!("{title}  ·  {}", shot.id), ACCENT))
                .when_some(review.before.as_ref(), |d, old| {
                    d.child(note(format!("Before  ·  {old}"), WARN))
                })
                .when_some(review.after.as_ref(), |d, new| {
                    d.child(note(format!("After  ·  {new}"), OK))
                })
                .when_some(self.reviewed_routes(cx), |d, routes| d.child(routes))
                .child(note(
                    "Only the open script changes. Save script and Build in Unity are separate.",
                    MUTED,
                ));
            actions = actions.child(self.control(Step::Apply, cx));
            if !matches!(self.edit, Edit::Remove(_)) {
                actions = actions.child(self.control(Step::Back, cx));
            }
        } else if !matches!(self.edit, Edit::Remove(_)) {
            let input = |index: usize, label: String| {
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .gap_1()
                    .child(note(label, TEXT))
                    .child({
                        let field = self.fields[index].clone();
                        #[cfg(debug_assertions)]
                        let field = check::field(
                            ["cs-trigger-target", "cs-trigger-name", "cs-trigger-time"][index],
                            field,
                            cx,
                        );
                        field
                    })
            };
            body = body
                .child(input(0, "Animator hierarchy path".into()))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(input(1, "Trigger parameter".into()))
                        .child(input(2, format!("Shot time (0–{} s)", shot.duration))),
                )
                .child(note(
                    "Enter to review. Check in Unity reads the attached scene. Build verifies the Trigger again.",
                    MUTED,
                ));
            if !self.picker.running() {
                actions = actions.child(self.control(Step::Review, cx));
            }
            actions = actions.child(self.check_controller_button(cx));
            if !self.picker.running() {
                actions = actions.child(self.timing_toggle(cx));
                if let Some(guide) = &self.timing {
                    body = body.child(self.timing_panel(guide, cx));
                }
            }
        }
        body.when_some(self.error.as_ref(), |d, e| d.child(note(e.clone(), ERR)))
            .child(actions.child(self.control(Step::Cancel, cx)))
            .when(
                self.review.is_none() && !matches!(self.edit, Edit::Remove(_)),
                |d| d.when_some(self.controller_choices(cx), |d, choices| d.child(choices)),
            )
    }
}

// Parse a dirty script just once per panel render, never once per shot.
pub(super) struct Cards {
    source: Option<Rc<Source>>,
    error: &'static str,
}

impl Cards {
    pub(super) fn new(
        ui: &CutsceneUi,
        revision: &Arc<Revision>,
        saved: &CutsceneScript,
        name: &str,
        cx: &App,
    ) -> Self {
        let disabled = |error| Self {
            source: None,
            error,
        };
        let Some(ed) = ui.editor.as_ref().filter(|e| e.base == *revision) else {
            return disabled("Reload the saved script to edit Animator triggers.");
        };
        let raw = ed.field.read(cx).text.as_str();
        let (text, script) = if raw == revision.bytes.as_ref() {
            (revision.bytes.clone(), saved.clone())
        } else {
            if raw.len() > LIMIT {
                return disabled("The script exceeds 2 MiB.");
            }
            let Ok(script) = cutscene::parse(raw) else {
                return disabled("Finish the script syntax to edit Animator triggers.");
            };
            (Arc::from(raw), script)
        };
        if script.shots.len() > cutscene::MAX_SHOTS
            || script.shots.iter().map(|s| s.triggers.len()).sum::<usize>() > cutscene::MAX_SIGNALS
        {
            return disabled("Reduce the number of shots or signals in the script first.");
        }
        Self {
            source: Some(Rc::new(Source {
                revision: revision.clone(),
                field: ed.field.clone(),
                text,
                script,
                name: name.into(),
            })),
            error: "",
        }
    }

    pub(super) fn card(
        &self,
        i: usize,
        id: &str,
        ui: &CutsceneUi,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let draft = ui.animator_link.as_ref().filter(|d| {
            ui.current(&d.source.revision)
                && ui
                    .editor
                    .as_ref()
                    .is_some_and(|ed| ed.field.entity_id() == d.source.field.entity_id())
        });
        let panel = div().flex().flex_col().min_w_0().gap_1().pt_1();
        if let Some(active) = draft.filter(|d| d.index == i) {
            if self
                .source
                .as_ref()
                .is_none_or(|src| src.text != active.source.text)
            {
                return panel
                    .child(note(STALE, WARN))
                    .child(div().flex().child(active.control(Step::Cancel, cx)));
            }
            return panel.child(active.form(cx));
        }
        let Some(src) = &self.source else {
            return panel.when(i == 0, |d| d.child(note(self.error, WARN)));
        };
        let Some(shot) = src.script.shots.get(i).filter(|s| s.id == id) else {
            return panel.child(note(
                "Shot order changed. Save the script to refresh these cards.",
                WARN,
            ));
        };
        let editable = ui.animator_link.is_none() && ui.busy.is_none();
        let action = |edit: Edit, cx: &mut Context<StudioApp>| {
            let (kind, label, color) = match edit {
                Edit::Add => ("cs-trigger-add", "+ Animator trigger", ACCENT),
                Edit::Change(_) => ("cs-trigger-edit", "Edit", MUTED),
                Edit::Remove(_) => ("cs-trigger-remove", "Remove", WARN),
            };
            let key = ((i as u64) << 32) | edit.slot().unwrap_or_default() as u64;
            let source = src.clone();
            let b = button((kind, key), label, color);
            #[cfg(debug_assertions)]
            let b = if i == 1 && id == "gate" {
                check::button(kind, b, cx)
            } else {
                b
            };
            b.on_click(cx.listener(move |s, _, w, cx| s.start_trigger(&source, i, edit, w, cx)))
        };
        let mut panel = panel;
        if !shot.triggers.is_empty() {
            let mut rows = div()
                .id(("cs-triggers", i as u64))
                .flex()
                .flex_col()
                .gap_1()
                .when(shot.triggers.len() > 3, |d| {
                    d.max_h(px(152.)).overflow_y_scroll()
                });
            for (slot, link) in shot.triggers.iter().enumerate() {
                rows = rows.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .items_center()
                        .flex_none()
                        .child(div().flex_1().min_w_0().child(note(describe(link), LILAC)))
                        .when(editable, |d| {
                            d.child(action(Edit::Change(slot), cx))
                                .child(action(Edit::Remove(slot), cx))
                        }),
                );
            }
            panel = panel.child(rows);
        }
        panel.when(editable, |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(action(Edit::Add, cx))
                    .when(!Arc::ptr_eq(&src.text, &src.revision.bytes), |d| {
                        d.child(chip("Unsaved script", WARN))
                    }),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = r#"# unsaved note
name = "Demo"
[[shot]]
id = "wide"
subject = "Hero"
duration = 2.0
description = "edited by hand"  # keep me
[[shot]]
id = "close"
subject = "Set/Gate"
duration = 3.5
"#;

    fn change(text: &str, edit: Edit, values: [&str; 3]) -> Result<Review> {
        prepare(text, "Demo", 1, "close", edit, values)
    }

    #[test]
    fn animator_reviews_exact_link_and_preserves_other_script_edits() {
        let first = change(SCRIPT, Edit::Add, ["Set/Gate", "Open", "0.125"]).unwrap();
        assert!(first.before.is_none());
        assert!(first.after.unwrap().contains("Timeline 2.125 s"));
        assert!(first.text.contains("edited by hand\"  # keep me"));
        let second = change(&first.text, Edit::Add, ["Hero", "Wave", "3.5"]).unwrap();
        let edit = change(&second.text, Edit::Change(0), ["Set/Gate", "Close", "1"]).unwrap();
        assert!(edit.before.unwrap().contains("Open"));
        assert!(edit.after.unwrap().contains("Close"));
        let remaining = change(&edit.text, Edit::Remove(0), [""; 3]).unwrap();
        assert!(remaining.after.is_none());
        let result = cutscene::parse(&remaining.text).unwrap();
        assert!(result.shots[0].triggers.is_empty());
        assert_eq!(
            result.shots[1].triggers,
            [ShotTrigger {
                target: "Hero".into(),
                trigger: "Wave".into(),
                at: 3.5
            }]
        );
        let clear = change(&remaining.text, Edit::Remove(0), [""; 3]).unwrap();
        assert_eq!(
            cutscene::parse(&clear.text).unwrap(),
            cutscene::parse(SCRIPT).unwrap()
        );
    }

    #[test]
    fn animator_does_not_stage_invalid_or_stale_shot_edits() {
        let values = ["Set/Gate", "Open", "0"];
        assert!(prepare(SCRIPT, "Demo", 0, "close", Edit::Add, values).is_err());
        assert!(change(SCRIPT, Edit::Change(0), values).is_err());
        assert!(change(SCRIPT, Edit::Remove(0), values).is_err());
        let invalid = SCRIPT.replace("duration = 2.0", "duration = -2.0");
        assert!(change(&invalid, Edit::Add, values).is_err());
        for bad in ["-0.01", "3.501", "inf", "NaN", "1.2s", ""] {
            assert!(change(SCRIPT, Edit::Add, ["Hero", "Open", bad]).is_err());
        }
        for bad in [
            "",
            "Hero/",
            "./Gate",
            "Set//Gate",
            "Set/../Gate",
            " Gate",
            "Scene\\Gate",
        ] {
            assert!(change(SCRIPT, Edit::Add, [bad, "Open", "0"]).is_err());
        }
        assert!(change(SCRIPT, Edit::Add, ["Hero", "not valid", "0"]).is_err());
    }

    #[test]
    fn review_matches_the_planner_at_a_fractional_millisecond_cut() {
        let source = SCRIPT
            .replace("duration = 2.0", "duration = 2.0006")
            .replace("duration = 3.5", "duration = 3.5006");
        let review = change(&source, Edit::Add, ["Set/Gate", "Open", "3.5006"]).unwrap();
        assert!(review.after.unwrap().contains("Timeline 5.501 s"));
        let plan = cutscene::plan(&cutscene::parse(&review.text).unwrap(), "Demo").unwrap();
        assert_eq!(plan.signals[0].time, plan.shots[1].end);
        assert_eq!(plan.signals[0].time, plan.duration);
    }

    #[test]
    fn animator_rejects_ambiguous_signal_assets_and_rounded_duplicates() {
        let first = change(SCRIPT, Edit::Add, ["Front/Gate", "Open", "0"]).unwrap();
        assert!(change(&first.text, Edit::Change(0), ["Front/Gate", "Open", "0"]).is_err());
        assert!(change(&first.text, Edit::Add, ["Front/Gate", "Open", "0.0001"]).is_err());
        assert!(change(&first.text, Edit::Add, ["Back/Gate", "Open", "1"]).is_err());
        assert!(change(&first.text, Edit::Add, ["Back/gate", "open", "1"]).is_err());
        assert!(change(&first.text, Edit::Add, ["Front/Gate", "Open", "1"]).is_ok());
        let named = format!("{SCRIPT}signals = [{{ name = \"Gate.Open\", at = 1.0 }}]\n");
        assert!(change(&named, Edit::Add, ["Front/Gate", "Open", "0"]).is_err());
    }
}
