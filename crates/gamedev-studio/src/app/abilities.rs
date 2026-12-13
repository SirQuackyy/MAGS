//! Abilities tab: abilities & weapons in `Design/abilities/*.toml` — plain-language cards, DPS
//! bars, a time-to-kill table against every enemy archetype (with level), balance findings and
//! "Build in Unity" (the abilities kit's ScriptableObjects; works without the Editor open).
//! Agents have the same actions: ability_design / ability_balance / ability_build.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Div, Entity, SharedString};
use serde_json::Value;
use studio_core::abilities::{self, AbilitySet, SetEntry};
use studio_core::events::Level;

#[derive(Default)]
pub struct AbilitiesUi {
    list: Vec<SetEntry>,
    selected: Option<String>,
    editor: Option<Entity<TextInput>>,
    editor_for: Option<String>,
    loaded_ms: i64,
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
    fn refresh_abilities(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.abilities_ui.loaded_ms < 3000 {
            return;
        }
        self.abilities_ui.loaded_ms = now;
        if let Some(s) = self.backend.studio() {
            self.abilities_ui.list = s.ability_sets();
            if self.abilities_ui.selected.is_none() {
                self.abilities_ui.selected = self.abilities_ui.list.first().map(|e| e.name.clone());
            }
        }
    }

    fn ability_editor(&mut self, entry: &SetEntry, cx: &mut Context<Self>) -> Entity<TextInput> {
        if self.abilities_ui.editor_for.as_deref() != Some(entry.path.as_str()) || self.abilities_ui.editor.is_none() {
            let text = self.backend.studio().and_then(|s| std::fs::read_to_string(s.paths.root.join(&entry.path)).ok()).unwrap_or_default();
            self.abilities_ui.editor = Some(cx.new(|cx| {
                let mut t = TextInput::new(cx, "TOML ability set (Shift+Enter for a new line)", true);
                t.text = text;
                t
            }));
            self.abilities_ui.editor_for = Some(entry.path.clone());
        }
        self.abilities_ui.editor.clone().expect("editor")
    }

    fn new_ability_set(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        let name = std::iter::once("player".to_owned()).chain((2..100).map(|i| format!("abilities-{i}"))).find(|n| !root.join(abilities::set_rel(n)).exists()).unwrap_or_else(|| "abilities".into());
        let r = abilities::parse(abilities::TEMPLATE).and_then(|mut set| {
            set.name = name.clone();
            abilities::save(&root, &set)
        });
        match r {
            Ok(rel) => {
                self.backend.log(Level::Info, "abilities", format!("created {rel} from the template — rename, retune and Build"));
                self.abilities_ui.selected = Some(name);
                self.abilities_ui.editor_for = None;
            }
            Err(e) => self.backend.log(Level::Error, "abilities", format!("{e:#}")),
        }
        self.refresh_abilities(true);
    }

    fn save_ability_set(&mut self, entry: &SetEntry, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(text) = self.abilities_ui.editor.as_ref().map(|e| e.read(cx).text.clone()) else { return };
        match abilities::parse(&text) {
            Ok(set) => {
                let issues = abilities::validate(&set);
                if abilities::has_errors(&issues) {
                    self.backend.log(Level::Error, "abilities", format!("{} not saved — {}", entry.path, issues.iter().filter(|i| i.is_error()).map(|i| i.to_string()).collect::<Vec<_>>().join("; ")));
                    return;
                }
                match std::fs::write(s.paths.root.join(&entry.path), &text) {
                    Ok(()) => self.backend.log(Level::Info, "abilities", format!("saved {} ({} abilities)", entry.path, set.abilities.len())),
                    Err(e) => self.backend.log(Level::Error, "abilities", format!("{e:#}")),
                }
            }
            Err(e) => self.backend.log(Level::Error, "abilities", format!("{} not saved — {e:#}", entry.path)),
        }
        self.refresh_abilities(true);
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

    pub(super) fn abilities_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        self.refresh_abilities(false);
        let entry = self.abilities_ui.selected.as_ref().and_then(|n| self.abilities_ui.list.iter().find(|e| &e.name == n)).cloned();
        let editor = entry.as_ref().map(|e| self.ability_editor(e, cx));
        let busy = self.abilities_ui.busy;

        let mut list = vec![];
        for (ix, e) in self.abilities_ui.list.iter().enumerate() {
            let sel = self.abilities_ui.selected.as_deref() == Some(e.name.as_str());
            let n = e.name.clone();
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
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} abilities", e.set.as_ref().map(|s| s.abilities.len()).unwrap_or(0))))
                    .child(chip(if errors > 0 { format!("{errors} error(s)") } else { "ok".to_owned() }, if errors > 0 { ERR } else { OK }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.abilities_ui.selected = Some(n.clone());
                        this.abilities_ui.level = 0;
                        cx.notify();
                    })),
            );
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let Some(e) = entry.clone() {
            for i in &e.issues {
                detail = detail.child(div().text_xs().text_color(rgb(if i.is_error() { ERR } else { WARN })).child(format!("• {i}")));
            }
            if let Some(set) = e.set.clone() {
                let level = if self.abilities_ui.level == 0 { set.level } else { self.abilities_ui.level }.clamp(1, set.max_level.max(1));
                let can_build = !abilities::has_errors(&e.issues);
                let nb = set.name.clone();
                detail = detail.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(primary("ab-build", if busy == Some("building…") { "Building…" } else { "▶ Build in Unity" }, if can_build { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                            if this.abilities_ui.busy.is_none() && can_build {
                                let Some(s) = this.backend.studio() else { return };
                                let n = nb.clone();
                                this.abilities_ui.busy = Some("building…");
                                this.run_bg("abilities", async move { Ok(s.ability_build(&n).await) }, cx, |app, r: anyhow::Result<Value>| {
                                    app.abilities_ui.busy = None;
                                    match r {
                                        Ok(v) => app.abilities_ui.last_build = Some(v),
                                        Err(e) => app.backend.log(Level::Error, "abilities", format!("{e:#}")),
                                    }
                                });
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
                        .when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(WARN)).child(b))),
                );
                let findings = abilities::outliers(&set);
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
                    .map(|a| (abilities::display_name(a), abilities::dps(&set, a, None, level), abilities::ability_summary(&set, a), a.kind))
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
                detail = detail.child(section(SharedString::from(format!("TIME TO KILL (level {level}, resistances and armor applied)")))).child(self.ttk_table(&set, level));
            }
            if let Some(b) = &self.abilities_ui.last_build {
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
                let ent = e.clone();
                detail = detail
                    .child(section(SharedString::from(format!("SET ({})", e.path))))
                    .child(div().min_h(px(160.)).child(ed))
                    .child(button("ab-save", "Validate & save", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.save_ability_set(&ent, cx);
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
                    .child(button("ab-new", "+ New from template", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.new_ability_set();
                        cx.notify();
                    })))
                    .child(button("ab-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_abilities(true);
                        this.abilities_ui.editor_for = None;
                        cx.notify();
                    }))),
            ))
            .child(crate::app::desk::pair(wide,
                sections.panel("Ability sets")
                .child(section(SharedString::from(format!("ABILITY SETS ({})", self.abilities_ui.list.len()))))
                .when(self.abilities_ui.list.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Choose New from template to create the first set.")))
                .children(list),
                sections.panel("Balance and details")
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
