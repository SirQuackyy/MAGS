//! Abilities tab: abilities & weapons in `Design/abilities/*.toml` — plain-language cards, DPS
//! bars, a time-to-kill table against every enemy archetype (with level), balance findings and
//! "Build in Unity" (the abilities kit's ScriptableObjects; works without the Editor open).
//! Agents have the same actions: ability_design / ability_balance / ability_build.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Div, Entity, SharedString};
use serde_json::Value;
use std::sync::{Arc, Weak};
use studio_core::abilities::{self, AbilitySet, SetEntry};
use studio_core::engine::Studio;
use studio_core::events::Level;

#[derive(Default)]
pub struct AbilitiesUi {
    owner: Option<Weak<Studio>>,
    list: Vec<SetEntry>,
    selected: Option<String>,
    editor: Option<Entity<TextInput>>,
    editor_for: Option<String>,
    saved_source: Option<String>,
    status: Option<(bool, String)>,
    target: Option<String>,
    loaded: bool,
    busy: Option<&'static str>,
    last_build: Option<Value>,
    /// Level the numbers are shown at (0 = the set's own level).
    level: u32,
}

/// Colour of a time-to-kill cell: quick kills green, slow ones red (relative to the table).
pub fn ttk_color(ttk: Option<f64>, fastest: f64, slowest: f64) -> u32 {
    match ttk {
        None => MUTED,
        Some(_) if slowest <= fastest => OK,
        Some(t) => {
            let f = ((t - fastest) / (slowest - fastest)).clamp(0.0, 1.0);
            if f < 0.34 {
                OK
            } else if f < 0.67 {
                WARN
            } else {
                ERR
            }
        }
    }
}

/// "3.2 s", "45 s", "2.1 min", "—" (cannot kill).
pub fn ttk_label(ttk: Option<f64>) -> String {
    match ttk {
        None => "—".into(),
        Some(t) if t < 10.0 => format!("{t:.1} s"),
        Some(t) if t < 120.0 => format!("{t:.0} s"),
        Some(t) => format!("{:.1} min", t / 60.0),
    }
}

fn bar(width_frac: f64, color: u32) -> Div {
    div().h(px(6.)).w(px((width_frac.clamp(0.0, 1.0) * 160.0) as f32 + 1.0)).rounded_sm().bg(rgb(color))
}

impl StudioApp {
    fn refresh_abilities(&mut self) {
        self.abilities_ui.loaded = true;
        if let Some(s) = self.backend.studio() {
            self.abilities_ui.list = s.ability_sets();
            if !self.abilities_ui.list.iter().any(|entry| Some(&entry.path) == self.abilities_ui.selected.as_ref()) {
                self.abilities_ui.selected = self.abilities_ui.list.first().map(|e| e.path.clone());
            }
        }
    }

    fn ability_editor(&mut self, entry: &SetEntry, cx: &mut Context<Self>) -> Entity<TextInput> {
        if self.abilities_ui.editor_for.as_deref() != Some(entry.path.as_str()) || self.abilities_ui.editor.is_none() {
            self.abilities_ui.saved_source = self.backend.studio().and_then(|s| {
                match abilities::read_source(&s.paths.root, &entry.path) {
                    Ok(text) => Some(text),
                    Err(error) => {
                        self.abilities_ui.status = Some((false, format!("{error:#}")));
                        None
                    }
                }
            });
            let text = self.abilities_ui.saved_source.clone().unwrap_or_default();
            let editor = cx.new(|cx| {
                let mut t = TextInput::new(cx, "TOML ability set (Shift+Enter for a new line)", true);
                t.text = text;
                t
            });
            cx.observe(&editor, |_, _, cx| cx.notify()).detach();
            self.abilities_ui.editor = Some(editor);
            self.abilities_ui.editor_for = Some(entry.path.clone());
        }
        self.abilities_ui.editor.clone().expect("editor")
    }

    fn new_ability_set(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        let Some(name) = std::iter::once("player".to_owned()).chain((2..100).map(|i| format!("abilities-{i}"))).find(|n| !root.join(abilities::set_rel(n)).exists()) else {
            self.abilities_ui.status = Some((false, "All default set names are in use.".into()));
            return;
        };
        let r = abilities::parse(abilities::TEMPLATE).and_then(|mut set| {
            set.name = name.clone();
            abilities::save(&root, &set)
        });
        match r {
            Ok(rel) => {
                self.backend.log(Level::Info, "abilities", format!("created {rel} from the template — rename, retune and Build"));
                self.select_ability_source(rel);
            }
            Err(e) => self.backend.log(Level::Error, "abilities", format!("{e:#}")),
        }
        self.refresh_abilities();
    }

    fn select_ability_source(&mut self, file: String) {
        let ui = &mut self.abilities_ui;
        ui.selected = Some(file);
        ui.editor_for = None;
        ui.saved_source = None;
        ui.status = None;
        ui.target = None;
        ui.level = 0;
        ui.last_build = None;
    }

    fn ability_draft_dirty(&self, cx: &Context<Self>) -> bool {
        let ui = &self.abilities_ui;
        match (&ui.saved_source, &ui.editor) {
            (Some(saved), Some(editor)) => &editor.read(cx).text != saved,
            _ => false,
        }
    }

    fn save_ability_set(&mut self, file: &str, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let ui = &mut self.abilities_ui;
        if ui.busy.is_some()
            || ui.selected.as_deref() != Some(file)
            || !ui.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&s)))
        {
            return;
        }
        let (Some(saved), Some(editor)) = (&ui.saved_source, &ui.editor) else { return };
        let draft = &editor.read(cx).text;
        match abilities::save_reviewed_source(&s.paths.root, file, saved, draft) {
            Ok(()) => {
                ui.saved_source = Some(draft.clone());
                ui.status = Some((true, "Ability draft saved.".into()));
                ui.last_build = None;
            }
            Err(error) => ui.status = Some((false, format!("{error:#}"))),
        }
        self.refresh_abilities();
    }

    fn build_reviewed_abilities(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        let owner = Arc::downgrade(&studio);
        let ui = &self.abilities_ui;
        if ui.busy.is_some()
            || self.ability_draft_dirty(cx)
            || !ui.owner.as_ref().is_some_and(|old| old.ptr_eq(&owner))
        {
            return;
        }
        let (Some(file), Some(saved)) = (ui.selected.clone(), ui.saved_source.clone()) else { return };
        self.abilities_ui.busy = Some("Building…");
        self.abilities_ui.last_build = None;
        self.abilities_ui.status = None;
        self.run_bg("abilities", async move { Ok(studio.ability_build_reviewed(&file, &saved).await) }, cx, move |app, result| {
            if !app.backend.studio().is_some_and(|current| owner.ptr_eq(&Arc::downgrade(&current))) {
                return;
            }
            let ui = &mut app.abilities_ui;
            ui.busy = None;
            match result {
                Ok(report) => ui.last_build = Some(report),
                Err(error) => ui.status = Some((false, format!("{error:#}"))),
            }
        });
    }

    fn ttk_table(&self, set: &AbilitySet, level: u32) -> Div {
        let m = abilities::matrix(set, level);
        let all: Vec<f64> = m.ttk.iter().flatten().flatten().copied().collect();
        let fastest = all.iter().copied().fold(f64::INFINITY, f64::min);
        let slowest = all.iter().copied().fold(0.0, f64::max);
        let cell = |w: f32| div().w(px(w)).flex_none().text_xs();
        let mut header = div().flex().gap_1().child(cell(110.).text_color(rgb(MUTED)).child("time to kill"));
        for a in &m.archetypes {
            let hp = set.archetype(a).map(|x| x.hp).unwrap_or(0.0);
            header = header.child(cell(78.).text_color(rgb(MUTED)).child(format!("{a} ({hp:.0} hp)")));
        }
        let mut table = div().flex().flex_col().gap_1().child(header);
        for (i, id) in m.abilities.iter().enumerate() {
            let mut row = div().flex().gap_1().child(cell(110.).text_color(rgb(TEXT)).truncate().child(id.clone()));
            for t in &m.ttk[i] {
                row = row.child(cell(78.).text_color(rgb(ttk_color(*t, fastest, slowest))).child(ttk_label(*t)));
            }
            table = table.child(row);
        }
        if m.archetypes.is_empty() {
            table = table.child(div().text_xs().text_color(rgb(MUTED)).child("Add [[archetype]] enemies (hp, armor, resist) to see time-to-kill."));
        }
        table
    }

    fn ability_matchup(
        &self,
        saved: Option<&AbilitySet>,
        draft: &AbilitySet,
        level: u32,
        dirty: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected = self.abilities_ui.target.as_deref()
            .and_then(|id| draft.archetype(id))
            .or_else(|| draft.archetypes.first());
        let Some(target) = selected else {
            return self.nav.sections.panel("Matchup preview")
                .child(div().text_xs().text_color(rgb(MUTED)).child("Add an enemy archetype to compare time to kill."));
        };
        let mut picker = div().flex().flex_wrap().gap_1();
        for (index, archetype) in draft.archetypes.iter().enumerate() {
            let id = archetype.id.clone();
            picker = picker.child(
                button(SharedString::from(format!("ab-matchup-{index}")), id.clone(), if id == target.id { ACCENT } else { MUTED })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.abilities_ui.target = Some(id.clone());
                        cx.notify();
                    })),
            );
        }

        let mut preview = self.nav.sections.panel("Matchup preview")
            .child(picker)
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {:.0} HP · level {level} · sustained damage estimate", target.id, target.hp)));
        let saved_target = saved.and_then(|set| set.archetype(&target.id));
        for ability in draft.abilities.iter().filter(|ability| abilities::deals_damage(ability)) {
            let after = abilities::dps(draft, ability, Some(target), level);
            let readout = |result: &abilities::DpsBreakdown| format!("{:.1} DPS · {} to kill", result.dps, ttk_label(result.ttk_s));
            let comparison = if dirty {
                let before = saved.zip(saved_target).and_then(|(set, target)| {
                    let old = set.abilities.iter().find(|old| old.id == ability.id)?;
                    (level <= set.max_level).then(|| abilities::dps(set, old, Some(target), level))
                });
                format!("Saved {} → Draft {}", before.as_ref().map(readout).unwrap_or_else(|| "unavailable".into()), readout(&after))
            } else {
                readout(&after)
            };
            preview = preview.child(div().flex().flex_wrap().gap_2().text_xs()
                .child(div().text_color(rgb(TEXT)).child(abilities::display_name(ability)))
                .child(div().text_color(rgb(MUTED)).child(comparison)));
        }
        if dirty {
            for removed in saved.into_iter().flat_map(|set| &set.abilities).filter(|old| !draft.abilities.iter().any(|ability| ability.id == old.id)) {
                preview = preview.child(div().text_xs().text_color(rgb(WARN)).child(format!("{} · removed in draft", abilities::display_name(removed))));
            }
        }
        preview
    }

    pub(super) fn abilities_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        let studio = self.backend.studio();
        let owner = studio.as_ref().map(Arc::downgrade);
        let same_owner = match (&self.abilities_ui.owner, &owner) {
            (Some(previous), Some(current)) => previous.ptr_eq(current),
            (None, None) => true,
            _ => false,
        };
        if !same_owner {
            self.abilities_ui = AbilitiesUi { owner, ..AbilitiesUi::default() };
        }
        if !self.abilities_ui.loaded {
            self.refresh_abilities();
        }
        let entry = self.abilities_ui.selected.as_ref().and_then(|file| self.abilities_ui.list.iter().find(|e| &e.path == file)).cloned();
        let editor = entry.as_ref().map(|e| self.ability_editor(e, cx));
        let busy = self.abilities_ui.busy;
        let dirty = self.ability_draft_dirty(cx);
        let saved = self.abilities_ui.saved_source.as_deref().and_then(|source| abilities::parse(source).ok());
        let draft = editor.as_ref().map(|input| abilities::parse(&input.read(cx).text));
        let draft_issues = draft.as_ref().and_then(|result| result.as_ref().ok()).map(|set| abilities::validate(set)).unwrap_or_default();
        let can_save = dirty && busy.is_none() && draft.as_ref().is_some_and(Result::is_ok) && !abilities::has_errors(&draft_issues);

        let mut list = vec![];
        for (ix, e) in self.abilities_ui.list.iter().enumerate() {
            let sel = self.abilities_ui.selected.as_deref() == Some(e.path.as_str());
            let path = e.path.clone();
            let errors = e.issues.iter().filter(|i| i.is_error()).count();
            list.push(
                div()
                    .id(("ab-row", ix as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(e.name.clone()))
                    .child(div().min_w_0().truncate().text_xs().text_color(rgb(MUTED)).child(e.path.rsplit('/').next().unwrap_or(&e.path).to_owned()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} abilities", e.set.as_ref().map(|s| s.abilities.len()).unwrap_or(0))))
                    .child(chip(if errors > 0 { format!("{errors} error(s)") } else { "ok".to_owned() }, if errors > 0 { ERR } else { OK }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.abilities_ui.busy.is_none() && !this.ability_draft_dirty(cx) {
                            this.select_ability_source(path.clone());
                        }
                        cx.notify();
                    })),
            );
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let Some(e) = entry.clone() {
            for i in &draft_issues {
                detail = detail.child(div().text_xs().text_color(rgb(if i.is_error() { ERR } else { WARN })).child(format!("• {i}")));
            }
            if let Some(Err(error)) = &draft {
                detail = detail.child(div().text_xs().text_color(rgb(ERR)).child(format!("{error:#}")));
            }
            if let Some(set) = draft.as_ref().and_then(|draft| draft.as_ref().ok()).filter(|_| !abilities::has_errors(&draft_issues)) {
                let level = if self.abilities_ui.level == 0 { set.level } else { self.abilities_ui.level }.clamp(1, set.max_level.max(1));
                let destination_taken = self.abilities_ui.list.iter().any(|entry| entry.path != e.path && entry.name.eq_ignore_ascii_case(&set.name));
                let can_build = !dirty && !destination_taken && busy.is_none() && self.abilities_ui.saved_source.is_some();
                detail = detail.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(primary("ab-build", busy.unwrap_or("Build in Unity"), if can_build { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                            if can_build {
                                this.build_reviewed_abilities(cx);
                            }
                            cx.notify();
                        })))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!("numbers at level {level}")))
                        .child(button("ab-lvl-down", "−", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.abilities_ui.level = level.saturating_sub(1).max(1);
                            cx.notify();
                        })))
                        .child(button("ab-lvl-up", "+", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.abilities_ui.level = level + 1;
                            cx.notify();
                        })))
                        .when(dirty, |d| d.child(div().text_xs().text_color(rgb(WARN)).child("Save the reviewed draft to build it."))),
                );
                detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{}/{} · {} abilities, {} statuses, {} enemy profiles and a database",
                    abilities::ASSETS_DIR, set.name, set.abilities.len(), set.statuses.len(), set.archetypes.len()
                )));
                if destination_taken {
                    detail = detail.child(div().text_xs().text_color(rgb(WARN)).child("Another source uses this set name. Give the sets distinct names before building."));
                }
                detail = detail.child(self.ability_matchup(saved.as_ref(), set, level, dirty, cx));
                let findings = abilities::outliers(set);
                if !findings.is_empty() {
                    detail = detail.child(section("BALANCE FINDINGS"));
                    for f in &findings {
                        detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {}: {}", f.ability, f.message)));
                    }
                }
                detail = detail.child(section("ABILITIES & WEAPONS"));
                let rows: Vec<(String, abilities::DpsBreakdown, String, abilities::AbilityKind)> = set
                    .abilities
                    .iter()
                    .map(|a| (abilities::display_name(a), abilities::dps(set, a, None, level), abilities::ability_summary(set, a), a.kind))
                    .collect();
                let max_dps = rows.iter().map(|r| r.1.dps).fold(0.0, f64::max).max(0.01);
                for (name, d, summary, kind) in rows {
                    detail = detail.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_2()
                            .rounded_sm()
                            .bg(rgb(PANEL2))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().text_sm().text_color(rgb(TEXT)).child(name))
                                    .child(chip(if kind == abilities::AbilityKind::Weapon { "weapon" } else { "ability" }, ACCENT))
                                    .when(d.dps > 0.0, |x| x.child(chip(format!("{:.1} DPS", d.dps), OK)))
                                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("one use every {:.2} s", d.cycle_s))),
                            )
                            .child(div().text_xs().text_color(rgb(TEXT)).child(if summary.is_empty() { "no effects yet".to_owned() } else { summary }))
                            .when(d.dps > 0.0, |x| x.child(div().flex().gap_2().items_center().child(bar(d.dps / max_dps, ACCENT)).child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.0} per use{}", d.per_use, if d.dot_dps > 0.0 { format!(" + {:.1}/s over time", d.dot_dps) } else { String::new() })))))
                            .when_some(d.note.clone(), |x, n| x.child(div().text_xs().text_color(rgb(WARN)).child(n))),
                    );
                }
                detail = detail.child(section(SharedString::from(format!("TIME TO KILL (level {level}, resistances and armor applied)")))).child(self.ttk_table(set, level));
            }
            if let Some(b) = self.abilities_ui.last_build.as_ref().filter(|_| !dirty) {
                let rep = &b["report"];
                detail = detail.child(div().text_xs().text_color(rgb(OK)).child(format!(
                    "wrote {} asset(s), {} unchanged, {} removed → {}",
                    rep["written"].as_array().map(Vec::len).unwrap_or(0),
                    rep["unchanged"].as_array().map(Vec::len).unwrap_or(0),
                    rep["removed"].as_array().map(Vec::len).unwrap_or(0),
                    rep["database"].as_str().unwrap_or("?")
                )));
                if let Some(u) = b.get("unity").filter(|u| u.is_object()) {
                    detail = detail.child(div().text_xs().text_color(rgb(if u["ok"].as_bool() == Some(true) { OK } else { WARN })).child(format!("Unity: {} imported, {} loaded, {} prefab link(s)", u["imported"], u["loaded"], u["prefabsLinked"].as_array().map(Vec::len).unwrap_or(0))));
                    for p in u["problems"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
                        detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {p}")));
                    }
                }
                for k in ["note", "unityError"] {
                    if let Some(t) = b[k].as_str() {
                        detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child(t.to_owned()));
                    }
                }
                detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child("Runtime: AbilityRunner (+ ResourcePool, StatBlock) on the player, DamageReceiver + StatusEffectController + Health on enemies; runner.TryActivate(\"fireball\")."));
            }
            if let Some(ed) = editor {
                let path = e.path.clone();
                detail = detail
                    .child(sections.heading("Source", format!("Source · {}", e.path)))
                    .when(self.abilities_ui.saved_source.is_some() && busy.is_none(), |panel| panel.child(div().min_h(px(160.)).child(ed)))
                    .child(button("ab-save", "Validate & save", if can_save { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        if can_save {
                            this.save_ability_set(&path, cx);
                        }
                        cx.notify();
                    })));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Create or load")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Abilities and weapons live in Design/abilities/<name>.toml: costs, cooldowns, cast timings, targeting and effects (damage, heal, status, knockback, spawn, stat modifiers), plus enemy archetypes for time-to-kill. Every ability reads as a sentence below; Build writes ScriptableObjects for the abilities kit.",
            ))
                .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("ab-new", "+ New from template", if dirty || busy.is_some() { MUTED } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                        if this.abilities_ui.busy.is_none() && !this.ability_draft_dirty(cx) {
                            this.new_ability_set();
                        }
                        cx.notify();
                    })))
                    .child(button("ab-refresh", if dirty { "Discard draft and reload" } else { "Refresh from disk" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if this.abilities_ui.busy.is_none() {
                            this.refresh_abilities();
                            if let Some(file) = this.abilities_ui.selected.clone() {
                                this.select_ability_source(file);
                            }
                        }
                        cx.notify();
                    }))),
            ))
            .when(dirty, |panel| panel.child(div().text_xs().text_color(rgb(WARN)).child("Unsaved draft. Save or discard it before opening another set.")))
            .child(crate::app::desk::pair(wide,
                sections.panel("Ability sets")
                .child(section(SharedString::from(format!("ABILITY SETS ({})", self.abilities_ui.list.len()))))
                .when(self.abilities_ui.list.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Choose New from template to create the first set.")))
                .children(list),
                sections.panel("Balance and details")
                .when_some(self.abilities_ui.status.clone(), |panel, (ok, text)| panel.child(div().text_xs().text_color(rgb(if ok { OK } else { WARN })).child(text)))
                .child(detail)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttk_labels_and_colors() {
        assert_eq!(ttk_label(None), "—");
        assert_eq!(ttk_label(Some(3.24)), "3.2 s");
        assert_eq!(ttk_label(Some(45.0)), "45 s");
        assert_eq!(ttk_label(Some(150.0)), "2.5 min");
        assert_eq!(ttk_color(None, 1.0, 10.0), MUTED);
        assert_eq!(ttk_color(Some(1.0), 1.0, 10.0), OK);
        assert_eq!(ttk_color(Some(5.5), 1.0, 10.0), WARN);
        assert_eq!(ttk_color(Some(10.0), 1.0, 10.0), ERR);
        assert_eq!(ttk_color(Some(4.0), 4.0, 4.0), OK, "one value: no scale");
    }
}
