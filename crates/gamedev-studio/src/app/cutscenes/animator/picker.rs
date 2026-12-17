//! A parameter list is a snapshot. The user explicitly reads it once, then
//! explicitly rechecks a choice before changing a single text field.
use super::*;
use anyhow::Context as _;
use cutscene::{AnimatorBlend, AnimatorInspection, AnimatorInterrupt};
use gpui::{EntityInputHandler, Subscription};

const BUSY: &str = "checking Animator…";
const CHANGED: &str = "The scene, controller or Trigger list changed. Check in Unity again.";
const UNAVAILABLE: &str =
    "Controller check unavailable. Enter the Trigger manually or retry in Edit Mode.";

type Values = [String; 3];

#[derive(Default)]
pub(super) struct Picker {
    job: Weak<()>,
    bound: Option<Values>,
    snapshot: Option<Rc<AnimatorInspection>>,
    show_blends: bool,
    warning: Option<String>,
    _watch: Vec<Subscription>,
}

impl Picker {
    pub(super) fn new(
        fields: &[Entity<TextInput>; 3],
        script: &Entity<TextInput>,
        w: &mut Window,
        cx: &mut Context<StudioApp>,
    ) -> Self {
        // A field can change and then be undone before Unity replies. Drop
        // the original callback on the first change, including marked text.
        let mut watch: Vec<Subscription> = fields
            .iter()
            .chain([script])
            .map(|field| {
                cx.observe(field, |app, field, cx| {
                    let Some(d) = app
                        .cutscene_ui
                        .animator_link
                        .as_mut()
                        .filter(|d| d.fields.contains(&field) || d.source.field == field)
                    else {
                        return;
                    };
                    if d.picker.bound.is_some() && !d.matches_check(cx) {
                        d.key = Rc::new(());
                        d.picker.clear();
                    }
                    cx.notify();
                })
            })
            .collect();
        let target = fields[0].entity_id();
        watch.push(cx.observe_window_activation(w, move |app, w, cx| {
            if w.is_window_active() {
                return;
            }
            if let Some(d) = app
                .cutscene_ui
                .animator_link
                .as_mut()
                .filter(|d| d.fields[0].entity_id() == target && d.picker.running())
            {
                d.key = Rc::new(());
                d.picker.clear();
                cx.notify();
            }
        }));
        Self {
            _watch: watch,
            ..Default::default()
        }
    }

    pub(super) fn clear(&mut self) {
        self.bound = None;
        self.snapshot = None;
        self.show_blends = false;
        self.warning = None;
        // The project job slot remains occupied until the original request
        // finishes, even after cancellation, field edits or project changes.
    }

    #[cfg(debug_assertions)]
    pub(super) fn lab_state(&self) -> (Option<&AnimatorInspection>, Option<&str>, bool) {
        (
            self.snapshot.as_deref(),
            self.warning.as_deref(),
            self.running(),
        )
    }

    #[cfg(debug_assertions)]
    pub(super) fn lab_blends(&self) -> Option<(Rc<AnimatorInspection>, bool)> {
        Some((self.snapshot.clone()?, self.show_blends))
    }

    pub(super) fn running(&self) -> bool {
        self.job.upgrade().is_some()
    }
}

fn scene_label(scene: &str) -> &str {
    if scene.is_empty() {
        "Unsaved scene"
    } else {
        scene
    }
}

fn check_fields(expected: &Values, actual: [&str; 3], composing: bool) -> bool {
    !composing && expected.each_ref().map(String::as_str) == actual
}

fn selected<'a>(
    fresh: &'a AnimatorInspection,
    target: &str,
    scene: Option<&str>,
    previous: Option<(&AnimatorInspection, usize)>,
) -> Result<Option<&'a str>> {
    ensure!(
        !fresh.epoch.is_empty()
            && fresh.has_identity()
            && fresh.target == target
            && scene
                .filter(|s| !s.is_empty())
                .is_none_or(|s| s == fresh.scene_path),
        CHANGED
    );
    let Some((previous, slot)) = previous else {
        return Ok(None);
    };
    ensure!(previous == fresh, CHANGED);
    Ok(Some(
        fresh.triggers.get(slot).context(CHANGED)?.name.as_str(),
    ))
}

// Avoid surfacing multiline bridge logs, infrastructure or absolute paths.
fn report(error: &anyhow::Error) -> String {
    let text = error.to_string();
    let line = text.lines().next().unwrap_or_default();
    if line.len() > 240
        || line.contains(['/', '\\'])
        || line.chars().any(char::is_control)
        || line.trim().is_empty()
    {
        UNAVAILABLE.to_owned()
    } else {
        line.to_owned()
    }
}

fn blend_note(blend: Option<&AnimatorBlend>) -> String {
    match blend {
        Some(AnimatorBlend::State {
            slot,
            source,
            ordered,
            offset,
            self_transition,
        }) => {
            let source = match source {
                AnimatorInterrupt::None => "None",
                AnimatorInterrupt::Source => "Source",
                AnimatorInterrupt::Destination => "Destination",
                AnimatorInterrupt::SourceThenDestination => "Source, then destination",
                AnimatorInterrupt::DestinationThenSource => "Destination, then source",
            };
            let order = if *ordered { "Ordered" } else { "Unordered" };
            let restart = match self_transition {
                Some(true) => " · Any State can restart this state",
                Some(false) => " · Any State restart disabled",
                None => "",
            };
            format!("Outgoing #{slot} · Interrupt source · {source} · {order} · Destination offset {offset} cycles{restart}")
        }
        Some(AnimatorBlend::Machine { slot }) => {
            format!("Outgoing #{slot} · State machine route without a timed blend")
        }
        Some(AnimatorBlend::Unknown {}) => "Blend details unavailable. Check Unity.".into(),
        None => "Update AgentBridge for blend details.".into(),
    }
}

fn route_rows(option: &cutscene::AnimatorTriggerOption, details: bool) -> Div {
    let mut rows = div().flex_1().min_w_0().flex().flex_col().gap_1();
    if option.transitions.is_empty() {
        return rows.child(note("No transition reported", MUTED));
    }
    for (i, route) in option.transitions.iter().enumerate() {
        let rule = option
            .transition_rules
            .as_ref()
            .and_then(|rules| rules.get(i));
        rows = rows.child(
            div()
                .flex()
                .flex_col()
                .child(note(route.clone(), TEXT))
                .child(note(
                    rule.cloned().unwrap_or_else(|| {
                        "Timing and conditions unavailable on this bridge.".into()
                    }),
                    MUTED,
                ))
                .when(details, |row| {
                    let blend = option
                        .transition_blends
                        .as_ref()
                        .and_then(|list| list.get(i));
                    row.child(note(blend_note(blend), LILAC))
                }),
        );
    }
    rows
}

impl Draft {
    pub(super) fn reviewed_routes(&self, cx: &App) -> Option<Div> {
        if !self.matches_check(cx) || self.picker.running() || self.picker.warning.is_some() {
            return None;
        }
        let snapshot = self.picker.snapshot.as_ref()?;
        let name = &self.picker.bound.as_ref()?[1];
        let selected = snapshot
            .triggers
            .iter()
            .find(|option| option.name == *name)?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(note(
                    format!("Last checked · {} · Possible routes", snapshot.controller),
                    LILAC,
                ))
                .when(snapshot.truncated, |d| {
                    d.child(note(
                        "Partial controller snapshot. Check Unity for omitted routes.",
                        WARN,
                    ))
                })
                .child(
                    div()
                        .id("cs-reviewed-routes")
                        .max_h(px(128.))
                        .overflow_y_scroll()
                        .child(route_rows(selected, true)),
                ),
        )
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.fields
            .iter()
            .chain([&self.source.field])
            .any(|f| f.read(cx).composition_pending())
    }

    fn matches_check(&self, cx: &App) -> bool {
        self.picker.bound.as_ref().is_some_and(|values| {
            check_fields(
                values,
                self.fields.each_ref().map(|f| f.read(cx).text.as_str()),
                self.composing(cx),
            ) && self.source.field.read(cx).text == self.source.text.as_ref()
        })
    }

    pub(super) fn check_controller_button(&self, cx: &mut Context<StudioApp>) -> Div {
        let holder = div().flex().items_center();
        if self.picker.running() {
            return holder.child(chip(BUSY, ACCENT));
        }
        if self.composing(cx) {
            return holder.child(note("Finish composing to check Unity.", MUTED));
        }
        let values = self.fields.each_ref().map(|f| f.read(cx).text.as_str());
        if !valid_target(values[0]) {
            return holder.child(note("Enter a hierarchy path to check Unity.", MUTED));
        }
        if values.iter().any(|v| v.len() > 4096) {
            return holder.child(note("Shorten the cue fields to check Unity.", MUTED));
        }
        let values = values.map(str::to_owned);
        let key = self.key.clone();
        let label = if self.picker.snapshot.is_some() {
            "Refresh in Unity"
        } else {
            "Check in Unity"
        };
        let lookup = button("cs-trigger-lookup", label, LILAC);
        #[cfg(debug_assertions)]
        let lookup = check::button("cs-trigger-lookup", lookup, cx);
        holder.child(lookup.on_click(cx.listener(move |app, _, w, cx| {
            app.check_animator(&key, &values, None, w, cx);
        })))
    }

    pub(super) fn controller_choices(&self, cx: &mut Context<StudioApp>) -> Option<Div> {
        if !self.matches_check(cx) || self.picker.running() {
            return None;
        }
        if let Some(warning) = &self.picker.warning {
            return Some(note(warning.clone(), WARN));
        }
        let snapshot = self.picker.snapshot.as_ref()?;
        let values = self.picker.bound.as_ref()?;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .pt_1()
            .child(note(
                format!(
                    "Checked controller · {}  ·  Scene · {}  ·  Triggers · {}",
                    snapshot.controller,
                    scene_label(&snapshot.scene_path),
                    snapshot.triggers.len()
                ),
                LILAC,
            ))
            .when(snapshot.truncated, |d| {
                d.child(note(
                    "Partial list. Some names, parameters or transitions were omitted.",
                    WARN,
                ))
            });
        if snapshot.triggers.is_empty() {
            return Some(body.child(note(
                "No supported Triggers returned. You can still enter one manually.",
                MUTED,
            )));
        }
        let mut instructions = div().flex().items_center().gap_2().child(
            note(
                "Select a Trigger to recheck and fill the field. Routes show possibilities.",
                MUTED,
            )
            .flex_1()
            .min_w_0(),
        );
        if snapshot.triggers.iter().any(|o| !o.transitions.is_empty()) {
            let expanded = self.picker.show_blends;
            let key = self.key.clone();
            let expected = snapshot.clone();
            let details = button(
                "cs-trigger-blends",
                if expanded { "Hide details" } else { "Blend details" },
                LILAC,
            )
            .flex_none()
            .tooltip(crate::app::perf::tip(
                "Inspect outgoing order, interruption settings and destination offsets in this snapshot",
            ));
            #[cfg(debug_assertions)]
            let details = check::button("cs-trigger-blends", details, cx);
            instructions =
                instructions.child(details.on_click(cx.listener(move |app, _, w, cx| {
                    if !app.animator_window(w) {
                        return;
                    }
                    let Some(d) = app.cutscene_ui.animator_link.as_mut().filter(|d| {
                        Rc::ptr_eq(&d.key, &key)
                            && d.review.is_none()
                            && !d.picker.running()
                            && d.picker.show_blends == expanded
                            && d.matches_check(cx)
                            && d.picker
                                .snapshot
                                .as_ref()
                                .is_some_and(|s| Rc::ptr_eq(s, &expected))
                    }) else {
                        return;
                    };
                    d.picker.show_blends = !expanded;
                    cx.notify();
                })));
        }
        body = body.child(instructions).when(self.picker.show_blends, |d| {
            d.child(note(
                "Slots include muted routes. Ordered interruption gives higher priority routes precedence. Check Any State in Unity.",
                MUTED,
            ))
        });
        let mut rows = div()
            .id("cs-trigger-options")
            .max_h(px(168.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1();
        for (slot, option) in snapshot.triggers.iter().enumerate() {
            let key = self.key.clone();
            let selected = values[1] == option.name;
            let expected = snapshot.clone();
            let label = if selected {
                format!("✓ {}", option.name)
            } else {
                option.name.clone()
            };
            let routes = route_rows(option, self.picker.show_blends);
            #[cfg(debug_assertions)]
            let routes = if slot == 0 && self.picker.show_blends && check::blends() {
                routes
                    .relative()
                    .child(check::marker("cs-trigger-expanded", cx))
            } else {
                routes
            };
            let choose = button(
                ("cs-trigger-use", slot as u64),
                label,
                if selected { OK } else { ACCENT },
            )
            .max_w(px(165.))
            .truncate()
            .tooltip(crate::app::perf::tip(format!(
                "Recheck {} in Unity and fill the Trigger field",
                option.name
            )));
            #[cfg(debug_assertions)]
            let choose = if slot == 0 {
                check::button("cs-trigger-choice", choose, cx)
            } else {
                choose
            };
            rows = rows.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(choose.on_click(cx.listener(move |app, _, w, cx| {
                        // Reuse the exact form snapshot bound to this rendered list.
                        let Some(values) = app
                            .cutscene_ui
                            .animator_link
                            .as_ref()
                            .filter(|d| {
                                d.picker
                                    .snapshot
                                    .as_ref()
                                    .is_some_and(|s| Rc::ptr_eq(s, &expected))
                            })
                            .and_then(|d| d.picker.bound.clone())
                        else {
                            return;
                        };
                        app.check_animator(&key, &values, Some((expected.clone(), slot)), w, cx);
                    })))
                    .child(routes),
            );
        }
        Some(body.child(rows))
    }
}

impl StudioApp {
    pub(super) fn animator_window(&self, w: &Window) -> bool {
        self.editor_visible()
            && w.is_window_active()
            && !self.keyboard_open()
            && !self.layout_picker_open()
            && !self.rename_open()
            && !self.build_picker_open()
            && self.diff_review.is_none()
    }

    fn check_animator(
        &mut self,
        key: &Rc<()>,
        values: &Values,
        choice: Option<(Rc<AnimatorInspection>, usize)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.cutscene_ui.animator_link.as_ref() else {
            return;
        };
        if !Rc::ptr_eq(key, &d.key)
            || d.review.is_some()
            || matches!(d.edit, Edit::Remove(_))
            || !self.animator_window(w)
            || d.picker.running()
            || !check_fields(
                values,
                d.fields.each_ref().map(|f| f.read(cx).text.as_str()),
                d.composing(cx),
            )
            || !d.source.current(self, cx)
        {
            return;
        }
        #[cfg(debug_assertions)]
        if check::reject_dispatch("animator-inspection") {
            return;
        }
        let Some(studio) = self.cutscene_owner() else {
            return;
        };
        let scene = d.source.script.scene.clone();
        let requested_scene = choice
            .as_ref()
            .map(|(snapshot, _)| snapshot.scene_path.clone())
            .or(scene);
        let root = studio.paths.root.clone();
        let owner = Arc::downgrade(&studio);
        let ui = &mut self.cutscene_ui;
        let Some(job) = ui.retained.start(&root, BUSY) else {
            return;
        };
        ui.busy = Some(BUSY);
        let draft = ui.animator_link.as_mut().unwrap();
        draft.key = Rc::new(());
        draft.error = None;
        draft.picker.clear();
        draft.picker.job = job.clone();
        draft.picker.bound = Some(values.clone());
        let key = draft.key.clone();
        let target = values[0].clone();
        let window = w.window_handle();
        let task = self.backend.rt.spawn(async move {
            studio
                .cutscene_animator(&target, requested_scene.as_deref())
                .await
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!(UNAVAILABLE)));
            // Release the original root's slot even if the user closed the
            // form, changed projects or detached the original window.
            let accepted = this
                .update(cx, |app, cx| {
                    let ui = &mut app.cutscene_ui;
                    if !ui.retained.finish(&root, &job) {
                        return false;
                    }
                    ui.busy = ui.retained.busy(ui.loaded_root.as_deref());
                    cx.notify();
                    app.cutscene_owner()
                        .is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                })
                .unwrap_or(false);
            if !accepted {
                return;
            }
            let _ = window.update(cx, |_, w, cx| {
                let _ = this.update(cx, |app, cx| {
                    let Some(draft) = app.cutscene_ui.animator_link.as_ref() else {
                        return;
                    };
                    if !Rc::ptr_eq(&draft.key, &key)
                        || !draft.matches_check(cx)
                        || !app.animator_window(w)
                        || !draft.source.current(app, cx)
                    {
                        return;
                    }
                    let draft = app.cutscene_ui.animator_link.as_mut().unwrap();
                    draft.key = Rc::new(());
                    let outcome = result.and_then(|snapshot| -> Result<_> {
                        let trigger = selected(
                            &snapshot,
                            &draft.fields[0].read(cx).text,
                            draft.source.script.scene.as_deref(),
                            choice.as_ref().map(|(old, slot)| (old.as_ref(), *slot)),
                        )?;
                        if let Some(name) = trigger {
                            let values = draft.picker.bound.as_mut().context(CHANGED)?;
                            if values[1] != name {
                                // Use the same single Undo entry as a typed replacement.
                                let length = values[1].encode_utf16().count();
                                draft.fields[1].update(cx, |input, cx| {
                                    input.replace_text_in_range(Some(0..length), name, w, cx)
                                });
                                values[1] = name.to_owned();
                            }
                        }
                        Ok(snapshot)
                    });
                    match outcome {
                        Ok(snapshot) => draft.picker.snapshot = Some(Rc::new(snapshot)),
                        Err(e) => draft.picker.warning = Some(report(&e)),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cutscene::AnimatorTriggerOption;

    fn snapshot() -> AnimatorInspection {
        AnimatorInspection {
            epoch: "first".into(),
            target: "Harbor/Gate".into(),
            scene_path: "Assets/Harbor.unity".into(),
            controller: "HarborGate".into(),
            actor_key: "1".repeat(64),
            controller_chain: vec!["2".repeat(64)],
            triggers: vec![
                AnimatorTriggerOption {
                    name: "Open".into(),
                    transitions: vec!["Closed → Opening".into()],
                    transition_rules: Some(vec!["No exit wait · Blend 0.25 s".into()]),
                    transition_blends: None,
                },
                AnimatorTriggerOption {
                    name: "Close".into(),
                    transitions: vec![],
                    transition_rules: Some(vec![]),
                    transition_blends: None,
                },
            ],
            truncated: false,
        }
    }

    #[test]
    fn check_is_read_only_and_an_explicit_choice_uses_its_exact_case_and_slot() -> Result<()> {
        let s = snapshot();
        let scene = Some(s.scene_path.as_str());
        assert_eq!(selected(&s, &s.target, scene, None)?, None);
        assert_eq!(selected(&s, &s.target, scene, Some((&s, 0)))?, Some("Open"));
        assert_eq!(selected(&s, &s.target, None, Some((&s, 1)))?, Some("Close"));
        assert!(selected(&s, &s.target, scene, Some((&s, 2))).is_err());
        assert!(selected(&s, "Harbor/gate", scene, None).is_err());
        assert!(selected(&s, &s.target, Some("Assets/Other.unity"), None).is_err());
        Ok(())
    }

    #[test]
    fn changed_scene_session_controller_and_routes_reject_an_old_choice() {
        let old = snapshot();
        for case in 0..8 {
            let mut fresh = old.clone();
            match case {
                0 => fresh.epoch = "reconnected".into(),
                1 => fresh.scene_path = "Assets/Dock.unity".into(),
                2 => fresh.target = "Other/Gate".into(),
                3 => fresh.controller = "NewGate".into(),
                4 => fresh.triggers[0].name = "OPEN".into(),
                5 => fresh.triggers.swap(0, 1),
                6 => fresh.triggers[0].transitions.clear(),
                _ => fresh.truncated = true,
            }
            assert!(
                selected(&fresh, &old.target, None, Some((&old, 0))).is_err(),
                "case {case}"
            );
        }
    }

    #[test]
    fn same_route_with_a_different_blend_or_condition_requires_a_new_review() {
        let old = snapshot();
        for note in [
            Some("No exit wait · Blend 0.5 s"),
            Some("No exit wait · Blend 0.25 s · Also requires Locked = false"),
            Some("Exit at 0.75 cycles · Blend 0.25 s"),
            None,
        ] {
            let mut fresh = old.clone();
            fresh.triggers[0].transition_rules = note.map(|s| vec![s.into()]);
            assert!(selected(&fresh, &old.target, None, Some((&old, 0))).is_err());
        }
    }

    #[test]
    fn blend_notes_preserve_priority_source_order_and_unknown_or_legacy_data() {
        let blend = AnimatorBlend::State {
            slot: 3,
            source: AnimatorInterrupt::DestinationThenSource,
            ordered: false,
            offset: "0.125".into(),
            self_transition: Some(true),
        };
        let note = blend_note(Some(&blend));
        for part in [
            "Outgoing #3",
            "Destination, then source",
            "Unordered",
            "0.125 cycles",
            "can restart",
        ] {
            assert!(note.contains(part), "{part}: {note}");
        }
        assert!(
            blend_note(Some(&AnimatorBlend::Machine { slot: 1 })).contains("without a timed blend")
        );
        assert!(blend_note(Some(&AnimatorBlend::Unknown {})).contains("unavailable"));
        assert!(blend_note(None).contains("Update AgentBridge"));
    }

    #[test]
    fn unchanged_names_and_rules_cannot_hide_an_interruption_or_priority_change() {
        let mut old = snapshot();
        let route = |case: usize| AnimatorBlend::State {
            slot: if case == 1 { 1 } else { 2 },
            source: if case == 2 {
                AnimatorInterrupt::DestinationThenSource
            } else {
                AnimatorInterrupt::SourceThenDestination
            },
            ordered: case != 3,
            offset: if case == 4 { "0.125" } else { "0.25" }.into(),
            self_transition: match case {
                5 => None,
                6 => Some(true),
                _ => Some(false),
            },
        };
        old.triggers[0].transition_blends = Some(vec![route(0)]);
        assert!(selected(&old, &old.target, None, Some((&old, 0))).is_ok());
        for case in 1..=7 {
            let mut fresh = old.clone();
            fresh.triggers[0].transition_blends = (case != 7).then(|| vec![route(case)]);
            assert!(
                selected(&fresh, &old.target, None, Some((&old, 0))).is_err(),
                "{case}"
            );
        }
    }

    #[test]
    fn same_labels_cannot_mask_a_replaced_actor_base_or_override() {
        let mut old = snapshot();
        old.controller_chain = vec!["2".repeat(64), "3".repeat(64), "4".repeat(64)];
        assert!(selected(&old, &old.target, None, Some((&old, 0))).is_ok());
        for case in 0..6 {
            let mut fresh = old.clone();
            match case {
                0 => fresh.actor_key = "5".repeat(64),
                1..=3 => fresh.controller_chain[case - 1] = "5".repeat(64),
                4 => fresh.controller_chain.swap(0, 1),
                _ => {
                    fresh.controller_chain.remove(0);
                }
            }
            assert!(fresh.has_identity());
            assert!(
                selected(&fresh, &old.target, None, Some((&old, 0))).is_err(),
                "case {case}"
            );
        }
        let mut legacy = old.clone();
        legacy.controller_chain.clear();
        assert!(selected(&legacy, &old.target, None, None).is_err());
        assert!(selected(&legacy, &old.target, None, Some((&legacy, 0))).is_err());
    }

    #[test]
    fn unsaved_scene_is_labeled_and_never_matches_a_saved_scene() -> Result<()> {
        let mut s = snapshot();
        let saved = std::mem::take(&mut s.scene_path);
        assert_eq!(scene_label(&s.scene_path), "Unsaved scene");
        assert_eq!(scene_label(&saved), saved);
        assert_eq!(selected(&s, &s.target, None, Some((&s, 0)))?, Some("Open"));
        assert!(selected(&s, &s.target, Some(&saved), None).is_err());
        let mut changed = s.clone();
        changed.scene_path = saved;
        assert!(selected(&changed, &s.target, None, Some((&s, 0))).is_err());
        Ok(())
    }

    #[test]
    fn field_edits_and_composition_invalidate_a_reply_without_releasing_its_job() {
        let actual = ["Harbor/Gate", "Open", "0.625"];
        let expected = actual.map(str::to_owned);
        assert!(check_fields(&expected, actual, false));
        assert!(!check_fields(&expected, actual, true));
        for i in 0..3 {
            let mut changed = actual;
            changed[i] = "edited";
            assert!(!check_fields(&expected, changed, false));
        }
        let lease = Arc::new(());
        let mut picker = Picker {
            job: Arc::downgrade(&lease),
            bound: Some(expected),
            snapshot: Some(Rc::new(snapshot())),
            ..Default::default()
        };
        picker.clear();
        assert!(picker.running() && picker.bound.is_none() && picker.snapshot.is_none());
        drop(lease);
        assert!(!picker.running());
    }

    #[test]
    fn errors_do_not_embed_absolute_paths_or_bridge_logs() {
        assert_eq!(
            report(&anyhow::anyhow!("Scene changed.\nlogs:\nprivate")),
            "Scene changed."
        );
        for message in ["failed at /tmp/example", "failed at C:\\temp", "a\tb"] {
            assert_eq!(report(&anyhow::anyhow!(message)), UNAVAILABLE);
        }
    }
}
