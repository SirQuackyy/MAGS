//! Draft-only preview of the same timing and damage model as ability_balance.
//! It has no project handle, provider, Editor, file lookup or save operation.
use super::*;
use studio_core::abilities::{self, AbilitySet};

pub(super) struct Report {
    set: AbilitySet,
    level: u32,
    target: Option<usize>,
    pick: Option<usize>,
    notes: Vec<String>,
    example: bool,
}

pub(super) fn inspect(tool: &str, payload: &str) -> Option<Result<Report, String>> {
    if !matches!(tool, "ability_design" | "ability_balance") {
        return None;
    }
    Some(read(tool, payload))
}

fn read(tool: &str, payload: &str) -> Result<Report, String> {
    if payload.len() > contracts::MAX_BYTES {
        return Err("Limit the ability set to 32 KiB.".into());
    }
    let args: Value = serde_json::from_str(payload).map_err(|_| "Check the input JSON.")?;
    let action = args["action"].as_str();
    let example = tool == "ability_design" && action == Some("template");
    if tool == "ability_design" && !matches!(action, Some("template" | "validate" | "save")) {
        return Err(
            "Use the Abilities panel to browse saved sets. Choose validate to check a draft."
                .into(),
        );
    }
    let toml = args.get("toml").and_then(Value::as_str);
    let object = args.get("set");
    if (example && (object.is_some() || toml.is_some() || args.get("name").is_some()))
        || (toml.is_some() && object.is_some())
        || (tool == "ability_balance" && toml.is_some() && args.get("name").is_some())
    {
        return Err("Choose one source. Clear the other inputs before previewing.".into());
    }
    let set: AbilitySet = if example {
        abilities::parse(abilities::TEMPLATE).map_err(|_| "Could not load the built-in example.")?
    } else if let Some(text) = toml {
        abilities::parse(text).map_err(|_| "Check the TOML fields and value types.")?
    } else if let Some(value) = object.filter(|_| tool == "ability_design") {
        serde_json::from_value(value.clone())
            .map_err(|_| "Check the ability set fields and value types.")?
    } else {
        return Err(
            "Paste an inline set to preview. For a saved set, use the Abilities panel.".into(),
        );
    };
    if set.abilities.len() > 64 || set.archetypes.len() > 32 || set.max_level > 10000 {
        return Err("Local preview supports 64 abilities, 32 targets and 10,000 levels.".into());
    }
    let issues = abilities::validate(&set);
    if abilities::has_errors(&issues) {
        return Err(issues
            .iter()
            .filter(|i| i.is_error())
            .take(3)
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" · "));
    }
    let level = match args.get("level") {
        None => set.level,
        Some(n) => n
            .as_u64()
            .and_then(|l| u32::try_from(l).ok())
            .filter(|l| (1..=set.max_level).contains(l))
            .ok_or_else(|| format!("Choose a level from 1 to {}.", set.max_level))?,
    };
    let target = args["archetype"]
        .as_str()
        .map(|id| {
            set.archetypes
                .iter()
                .position(|a| a.id == id)
                .ok_or("Choose an archetype defined in this set.")
        })
        .transpose()?;
    let pick = args["ability"]
        .as_str()
        .map(|id| {
            set.abilities
                .iter()
                .position(|a| a.id == id)
                .ok_or("Choose an ability defined in this set.")
        })
        .transpose()?;
    let notes = issues
        .iter()
        .map(ToString::to_string)
        .chain(abilities::outliers(&set).into_iter().map(|f| f.message))
        .collect();
    Ok(Report {
        set,
        level,
        target,
        pick,
        notes,
        example,
    })
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    Target(Option<usize>),
    Level(u32),
    Ability(Option<usize>),
}

impl Report {
    fn apply(&mut self, change: Change) {
        match change {
            Change::Target(i) if i.is_none_or(|v| v < self.set.archetypes.len()) => self.target = i,
            Change::Level(l) if (1..=self.set.max_level).contains(&l) => self.level = l,
            Change::Ability(i) if i.is_none_or(|v| v < self.set.abilities.len()) => self.pick = i,
            _ => (),
        }
    }
    fn rows(&self) -> Vec<(usize, abilities::DpsBreakdown)> {
        let target = self.target.map(|i| &self.set.archetypes[i]);
        self.set
            .abilities
            .iter()
            .enumerate()
            .filter(|(i, _)| self.pick.is_none_or(|p| p == *i))
            .map(|(i, a)| (i, abilities::dps(&self.set, a, target, self.level)))
            .collect()
    }
}

impl Form {
    fn compare(
        &self,
        id: usize,
        caption: String,
        change: Change,
        selected: bool,
        cx: &mut Context<StudioApp>,
    ) -> impl IntoElement {
        let key = Arc::downgrade(&self.key);
        let stamp = Arc::downgrade(&self.preview_key);
        let target = match change {
            Change::Level(20) => "combat-level",
            Change::Target(Some(1)) => "combat-target",
            Change::Ability(Some(0)) => "combat-ability",
            Change::Ability(None) => "combat-all",
            Change::Target(None) => "combat-reset",
            _ => "",
        };
        routes::measure_tool(
            target,
            !target.is_empty(),
            button(
                ("ability-preview", id),
                caption,
                if selected { ACCENT } else { MUTED },
            ),
            cx,
        )
        .on_click(cx.listener(move |app, _, w, cx| {
            let Some(current) = Self::current(app, &key) else {
                return;
            };
            if !stamp.ptr_eq(&Arc::downgrade(&current.preview_key))
                || current.shown.is_none()
                || current.payload(cx).ok() != current.shown
            {
                return;
            }
            if let Some(Ok(report)) = app
                .editor
                .tool_form
                .as_mut()
                .and_then(|f| f.combat.as_mut())
            {
                report.apply(change);
                w.focus(&app.pane_focus(w), cx);
                cx.notify()
            }
        }))
    }

    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn comparison_state(
        &self,
        cx: &Context<StudioApp>,
    ) -> Option<Value> {
        let report = self.combat.as_ref()?.as_ref().ok()?;
        let rows = report.rows();
        let first = &rows.first()?.1;
        Some(
            json!({"example":report.example,"count":rows.len(),"level":report.level,
            "target":first.archetype,"ability":first.ability,"dps":first.dps,"ttk":first.ttk_s,
            "intact":self.payload(cx).ok()==self.shown && self.shown.as_deref()==Some(r#"{"action":"template"}"#)}),
        )
    }

    pub(super) fn combat_panel(&self, cx: &mut Context<StudioApp>) -> Option<Div> {
        let result = self.combat.as_ref()?;
        let mut panel = col()
            .gap_1()
            .flex_none()
            .min_w_0()
            .p_2()
            .rounded_md()
            .bg(rgb(0x101620));
        let report = match result {
            Err(reason) => {
                return Some(
                    panel
                        .child(label("Local preview unavailable").text_color(rgb(WARN)))
                        .child(reason.clone()),
                )
            }
            Ok(value) => value,
        };
        let set = &report.set;
        panel = panel
            .child(
                label(if report.example {
                    "Built-in example · Read only"
                } else {
                    "Draft comparison · Read only"
                })
                .text_color(rgb(OK)),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{}  ·  Level {}", set.name, report.level)),
            )
            .child(label("Explore here without changing the inputs."));
        let mut levels = row().flex_wrap().gap_1();
        let mut stops = vec![
            1,
            set.level,
            report.level.saturating_sub(1).max(1),
            report.level,
            (report.level + 1).min(set.max_level),
            set.max_level,
        ];
        stops.sort_unstable();
        stops.dedup();
        for (i, level) in stops.into_iter().enumerate() {
            levels = levels.child(self.compare(
                i,
                format!("L{level}"),
                Change::Level(level),
                level == report.level,
                cx,
            ));
        }
        let mut targets = row().flex_wrap().gap_1().child(self.compare(
            9,
            "Unarmored".into(),
            Change::Target(None),
            report.target.is_none(),
            cx,
        ));
        for (i, target) in set.archetypes.iter().enumerate() {
            targets = targets.child(self.compare(
                10 + i,
                target.id.clone(),
                Change::Target(Some(i)),
                Some(i) == report.target,
                cx,
            ));
        }
        panel = panel.child(levels).child(targets);
        if let Some(i) = report.target {
            let target = &set.archetypes[i];
            panel = panel.child(label(format!(
                "{} HP  ·  {} armor",
                target.hp, target.armor
            )));
        }
        if report.pick.is_some() {
            panel = panel.child(self.compare(
                48,
                "All abilities".into(),
                Change::Ability(None),
                false,
                cx,
            ));
        }
        let rows = report.rows();
        let peak = rows.iter().map(|(_, row)| row.dps).fold(0.01, f64::max);
        for (i, d) in rows {
            let ab = &set.abilities[i];
            let mut card = col()
                .gap_1()
                .flex_none()
                .min_w_0()
                .py_1()
                .border_t_1()
                .border_color(rgb(0x2a384d))
                .child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .child(self.compare(
                            50 + i,
                            abilities::display_name(ab),
                            Change::Ability(Some(i)),
                            Some(i) == report.pick,
                            cx,
                        ))
                        .child(format!("{:.2} DPS", d.dps)),
                );
            if d.dps > 0.0 {
                card = card.child(
                    div().h(px(4.)).rounded_sm().bg(rgb(0x293a52)).child(
                        div()
                            .rounded_sm()
                            .h_full()
                            .w(gpui::relative((d.dps / peak).clamp(0., 1.) as f32))
                            .bg(rgb(ACCENT)),
                    ),
                );
            }
            let ttk = match (report.target, d.ttk_s) {
                (_, Some(t)) => format!(" · {t:.2} s to defeat"),
                (Some(_), None) => " · No lethal damage".into(),
                _ => String::new(),
            };
            card = card.child(label(format!("{:.2} s cycle{ttk}", d.cycle_s)));
            if report.pick.is_some() {
                card = card
                    .child(abilities::ability_summary(set, ab))
                    .child(label(format!(
                        "{:.2} per use · {:.2} sustained DPS from effects",
                        d.per_use, d.dot_dps
                    )));
                if let Some(note) = d.note {
                    card = card.child(label(note));
                }
            }
            panel = panel.child(card);
        }
        if !report.notes.is_empty() {
            panel = panel.child(
                label(format!(
                    "{} checks at design level {}",
                    report.notes.len(),
                    set.level
                ))
                .text_color(rgb(WARN)),
            );
            for note in &report.notes {
                panel = panel.child(label(note.clone()));
            }
        }
        Some(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(input: Value) -> Result<Report, String> {
        inspect("ability_balance", &input.to_string()).unwrap()
    }

    #[test]
    fn local_comparison_uses_the_same_core_model_at_each_target_and_level() {
        let mut report = render(
            json!({"toml":abilities::TEMPLATE,"ability":"slash","level":2,"archetype":"brute"}),
        )
        .unwrap();
        let set = abilities::parse(abilities::TEMPLATE).unwrap();
        let baseline = abilities::dps(
            &set,
            set.ability("slash").unwrap(),
            set.archetype("brute"),
            2,
        );
        assert_eq!(report.rows().len(), 1);
        assert_eq!(report.rows()[0].1.ttk_s, baseline.ttk_s);
        report.apply(Change::Level(20));
        assert!(report.rows()[0].1.dps > baseline.dps);
        report.apply(Change::Target(None));
        assert!(report.rows()[0].1.ttk_s.is_none());
        report.apply(Change::Ability(None));
        assert_eq!(report.rows().len(), set.abilities.len());
        report.apply(Change::Target(Some(99)));
        report.apply(Change::Level(0));
        report.apply(Change::Ability(Some(99)));
        assert_eq!((report.target, report.pick, report.level), (None, None, 20));
        assert_eq!(report.set, set);
    }

    #[test]
    fn template_and_inline_validation_are_available_without_writing_anything() {
        let example = inspect("ability_design", r#"{"action":"template"}"#)
            .unwrap()
            .unwrap();
        assert!(example.example);
        let args = json!({"action":"validate","set":example.set});
        let check = inspect("ability_design", &args.to_string())
            .unwrap()
            .unwrap();
        assert!(!check.example);
        assert_eq!(check.set, example.set);
        assert!(inspect("ability_build", &args.to_string()).is_none());
    }

    #[test]
    fn ambiguous_invalid_and_external_sources_do_not_show_a_different_report() {
        for arg in [
            json!({"name":"../outside"}),
            json!({"toml":"bad"}),
            json!({"toml":"name = \"Empty\""}),
            json!({"toml":abilities::TEMPLATE,"name":"saved"}),
            json!({"toml":abilities::TEMPLATE,"archetype":"unknown"}),
            json!({"toml":abilities::TEMPLATE,"ability":"unknown"}),
            json!({"toml":abilities::TEMPLATE,"level":4294967297_u64}),
            json!({"toml":abilities::TEMPLATE,"level":0}),
            json!({"toml":abilities::TEMPLATE.replace("max_level = 20","max_level = 4294967295")}),
        ] {
            assert!(render(arg).is_err());
        }
        for arg in [
            json!({"action":"template","set":{}}),
            json!({"action":"validate","set":{},"toml":abilities::TEMPLATE}),
            json!({"action":"list"}),
        ] {
            assert!(inspect("ability_design", &arg.to_string())
                .unwrap()
                .is_err());
        }
    }
}
