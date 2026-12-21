//! Items tab: Design/items/*.toml (items, recipes, loot tables, vendors) → an item table with
//! category filters and search, the crafting/loot graph, a loot-table editor with seeded drop
//! simulation (weights adjustable in place), the validation findings, and "Build in Unity"
//! (the inventory kit's ScriptableObjects) / "Draw missing icons" (a 2D/UI agent task).
//! Agents do the same through items_design, loot_simulate, items_build and items_icons.

use super::graph_view::graph_view;
use super::narrative::finding_row;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::items::{self, loot, validate, IconStatus, ItemsDb};
use studio_core::narrative::graph::Severity;

#[derive(Default)]
pub struct ItemsUi {
    owner: Option<Weak<Studio>>,
    checking: bool,
    weight_status: Option<(bool, String)>,
    saved_sim: Option<loot::LootReport>,
    db: Option<ItemsDb>,
    report: Option<validate::ItemsReport>,
    icons: Vec<IconStatus>,
    error: Option<String>,
    loaded: bool,
    category: Option<String>,
    search: Option<Entity<TextInput>>,
    selected: Option<String>,
    table: Option<String>,
    sim: Option<loot::LootReport>,
    sim_error: Option<String>,
    seed: u64,
    /// Edited weights of the selected table (entry index → weight) not saved yet.
    pending: BTreeMap<usize, f64>,
}

enum Loaded {
    Missing,
    Bad(String),
    Ok(Box<(ItemsDb, validate::ItemsReport, Vec<IconStatus>)>),
}

/// Display weight after `pending` edits.
fn weight_of(ui: &ItemsUi, table: &items::LootTable, i: usize) -> f64 {
    ui.pending.get(&i).copied().unwrap_or(table.entries[i].weight)
}

/// `db` with the pending weight edits applied to `table`.
fn with_pending(db: &ItemsDb, table: &str, pending: &BTreeMap<usize, f64>) -> ItemsDb {
    let mut d = db.clone();
    if let Some(t) = d.loot.iter_mut().find(|t| t.id == table) {
        for (&i, &w) in pending {
            if let Some(e) = t.entries.get_mut(i) {
                e.weight = w;
            }
        }
    }
    d
}

fn rarity_color(r: &str) -> u32 {
    match r {
        "uncommon" => OK,
        "rare" => ACCENT,
        "epic" => 0xcba6f7,
        "legendary" => WARN,
        _ => MUTED,
    }
}

impl StudioApp {
    fn items_reload(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.items_ui.checking || !self.items_ui.pending.is_empty() {
            return;
        }
        self.items_ui.checking = true;
        let root = s.paths.root.clone();
        let owner = Arc::downgrade(&s);
        self.run_bg(
            "items",
            async move {
                Ok(tokio::task::spawn_blocking(move || match ItemsDb::load(&root) {
                    Ok(None) => Loaded::Missing,
                    Ok(Some(db)) => {
                        let r = validate::analyze(&db);
                        let icons = items::icon_status(&root, &db);
                        Loaded::Ok(Box::new((db, r, icons)))
                    }
                    Err(e) => Loaded::Bad(format!("{e:#}")),
                })
                .await?)
            },
            cx,
            move |app, l: Loaded| {
                if !app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio))) {
                    return;
                }
                let ui = &mut app.items_ui;
                ui.checking = false;
                ui.sim = None;
                ui.sim_error = None;
                ui.saved_sim = None;
                ui.icons.clear();
                match l {
                    Loaded::Missing => {
                        ui.db = None;
                        ui.report = None;
                        ui.error = None;
                    }
                    Loaded::Bad(e) => {
                        ui.db = None;
                        ui.report = None;
                        ui.error = Some(e);
                    }
                    Loaded::Ok(b) => {
                        let (db, r, icons) = *b;
                        if ui.table.as_ref().is_none_or(|t| db.table(t).is_none()) {
                            ui.table = db.loot.first().map(|t| t.id.clone());
                        }
                        if ui.selected.as_ref().is_some_and(|id| !r.graph.nodes.iter().any(|node| node.id == *id)) {
                            ui.selected = None;
                        }
                        ui.db = Some(db);
                        ui.report = Some(r);
                        ui.icons = icons;
                        ui.error = None;
                        app.items_simulate();
                    }
                }
            },
        );
    }

    fn items_simulate(&mut self) {
        let ui = &mut self.items_ui;
        let (Some(db), Some(t)) = (&ui.db, &ui.table) else {
            ui.sim = None;
            return;
        };
        let o = loot::LootOptions { table: t.clone(), kills: 100, players: 400, seed: ui.seed.max(1) };
        let result = if ui.pending.is_empty() {
            ui.saved_sim = None;
            loot::simulate(db, &o)
        } else {
            ui.saved_sim = loot::simulate(db, &o).ok();
            loot::simulate(&with_pending(db, t, &ui.pending), &o)
        };
        match result {
            Ok(r) => {
                ui.sim = Some(r);
                ui.sim_error = None;
            }
            Err(e) => {
                ui.sim = None;
                ui.sim_error = Some(format!("{e:#}"));
            }
        }
    }

    /// Write the pending weight edits back into the table's design file.
    fn items_save_weights(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.items_ui;
        let (Some(s), Some(db), Some(t)) = (self.backend.studio(), ui.db.as_ref(), ui.table.as_ref()) else { return };
        if ui.checking || !ui.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&s))) {
            return;
        }
        let (Some(file), Some(expected)) = (db.origin.get(&format!("table:{t}")), db.table(t)) else { return };
        match items::save_loot_weights(&s.paths.root, file, expected, &ui.pending) {
            Ok(()) => {
                ui.weight_status = Some((true, format!("Saved weights for {t}")));
                ui.pending.clear();
                self.items_reload(cx);
            }
            Err(error) => ui.weight_status = Some((false, format!("{error:#}"))),
        }
        cx.notify();
    }

    fn items_adjust_weight(&mut self, index: usize, value: f64) {
        let ui = &mut self.items_ui;
        if ui.checking || !value.is_finite() {
            return;
        }
        let Some(entry) = ui.db.as_ref().and_then(|db| db.table(ui.table.as_ref()?))
            .and_then(|table| table.entries.get(index))
        else { return };
        if value == entry.weight {
            ui.pending.remove(&index);
        } else {
            ui.pending.insert(index, value);
        }
        ui.weight_status = None;
        self.items_simulate();
    }

    fn items_icon_task(&mut self) {
        let (Some(s), Some(db)) = (self.backend.studio(), self.items_ui.db.clone()) else { return };
        let Some(prompt) = items::icon_task_prompt(&db, &self.items_ui.icons) else {
            self.backend.log(Level::Info, "items", "every item already has an icon");
            return;
        };
        let count = self.items_ui.icons.iter().filter(|i| i.path.is_none()).count();
        let bp = items::icon_blueprint(&prompt, count);
        self.backend.spawn("items", async move { s.start_quick_task(bp, &prompt, Some("items:icons".into())).map(|_| ()) });
    }

    pub(super) fn items_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let owner = self.backend.studio().map(|studio| Arc::downgrade(&studio));
        let same_project = match (&self.items_ui.owner, &owner) {
            (None, None) => true,
            (Some(old), Some(current)) => old.ptr_eq(current),
            _ => false,
        };
        if !same_project {
            self.items_ui = ItemsUi { owner, ..ItemsUi::default() };
        }
        if !self.items_ui.loaded {
            self.items_ui.loaded = true;
            self.items_ui.seed = 1;
            self.items_ui.search = Some(cx.new(|cx| TextInput::new(cx, "Search items by id, name or tag", false)));
            self.items_reload(cx);
        }
        let has_project = self.backend.studio().is_some();
        let mut root = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{}/*.toml — items, crafting recipes, loot tables and vendors. The check finds unobtainable recipe inputs, crafting loops that duplicate items, buy-craft-sell arbitrage and stack/weight mistakes; the simulator uses the same rules as the game's LootRoller. Build in Unity turns it into the inventory kit's assets. Agents use items_design, loot_simulate and items_build. See docs/items.md.",
                items::ITEMS_DIR
            )));
        let mut actions = div().flex().flex_wrap().gap_1().items_center().child(button("it-reload", if self.items_ui.checking { "Checking…" } else { "Re-check" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
            if this.items_ui.pending.is_empty() {
                this.items_reload(cx);
            } else {
                this.items_ui.weight_status = Some((false, "Save or discard the weight draft before re-checking".into()));
            }
            cx.notify();
        })));
        if has_project && !self.items_ui.checking && self.items_ui.db.is_none() && self.items_ui.error.is_none() {
            actions = actions.child(primary("it-template", "Create example items", OK).on_click(cx.listener(|this, _, _, cx| {
                if let Some(s) = this.backend.studio() {
                    match items::create_template(&s.paths.root) {
                        Ok(_) => this.backend.log(Level::Info, "items", format!("created {}/items.toml — replace the example items with yours", items::ITEMS_DIR)),
                        Err(e) => this.backend.log(Level::Error, "items", format!("{e:#}")),
                    }
                    this.items_reload(cx);
                }
                cx.notify();
            })));
        }
        if let Some(s) = self.backend.studio() {
            let root_path = s.paths.root.clone();
            let installed = studio_core::unity_requests::starter_kit("inventory").map(|k| root_path.join(k.install_dir()).is_dir()).unwrap_or(false);
            if !installed {
                let r = root_path.clone();
                actions = actions.child(button("it-kit", "Install inventory kit", ACCENT).on_click(cx.listener(move |this, _, _, _| {
                    let (b, r) = (this.backend.clone(), r.clone());
                    this.backend.spawn("starter", async move { b.install_starter(&r, "inventory", None).await });
                })));
            }
            if self.items_ui.db.is_some() && !self.items_ui.checking {
                let r = root_path.clone();
                let errors = self.items_ui.report.as_ref().map(|r| r.errors).unwrap_or(0);
                if errors > 0 || !self.items_ui.pending.is_empty() {
                    let reason = if errors > 0 { "Fix findings before building" } else { "Save or discard weights before building" };
                    actions = actions.child(chip(reason, MUTED));
                } else {
                    let owner = Arc::downgrade(&s);
                    actions = actions.child(primary("it-build", "Build in Unity", OK).on_click(cx.listener(move |this, _, _, _| {
                        if this.items_ui.pending.is_empty()
                            && !this.items_ui.checking
                            && this.backend.studio().is_some_and(|active| owner.ptr_eq(&Arc::downgrade(&active)))
                        {
                            let (b, r) = (this.backend.clone(), r.clone());
                            this.backend.spawn("items", async move { b.items_build(&r).await });
                        }
                    })));
                }
                let missing = self.items_ui.icons.iter().filter(|i| i.path.is_none()).count();
                if missing > 0 {
                    actions = actions.child(button("it-icons", format!("Draw {missing} missing icon(s) (2D/UI agent)"), ACCENT).on_click(cx.listener(|this, _, _, _| this.items_icon_task())));
                }
                let r = root_path.clone();
                actions = actions.child(button("it-hook", "Add inventory to scene", MUTED).on_click(cx.listener(move |this, _, _, _| {
                    let (b, r) = (this.backend.clone(), r.clone());
                    this.backend.spawn("starter", async move { b.system_kit_hookup(&r, "inventory").await });
                })));
            }
        }
        root = root.child(actions);
        if !has_project {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first."));
        }
        if self.items_ui.checking {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Checking the current item design…"));
        }
        if let Some(e) = &self.items_ui.error {
            return root.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let (Some(db), Some(r)) = (self.items_ui.db.clone(), self.items_ui.report.clone()) else {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "No {}/*.toml yet — Create example items writes a small, valid example (wood → iron → sword, a goblin loot table with pity, a blacksmith).",
                items::ITEMS_DIR
            )));
        };

        // ---------------------------------------------------------------- summary
        let missing_icons = self.items_ui.icons.iter().filter(|i| i.path.is_none()).count();
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(chip(format!("{} items", db.items.len()), ACCENT))
                .child(chip(format!("{} recipes", db.recipes.len()), ACCENT))
                .child(chip(format!("{} loot tables", db.loot.len()), ACCENT))
                .child(chip(format!("{} vendors", db.vendors.len()), ACCENT))
                .when(r.errors > 0, |d| d.child(chip(format!("{} error(s)", r.errors), ERR)))
                .when(r.warnings > 0, |d| d.child(chip(format!("{} warning(s)", r.warnings), WARN)))
                .when(r.clean(), |d| d.child(chip("no loops, arbitrage or dead ends found", OK)))
                .when(missing_icons > 0, |d| d.child(chip(format!("{missing_icons} without icon"), WARN))),
        );

        // ---------------------------------------------------------------- items table
        let mut cats: Vec<String> = db.items.iter().map(|i| i.category.clone()).collect();
        cats.sort();
        cats.dedup();
        let current = self.items_ui.category.clone();
        let mut filter = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Category:"));
        filter = filter.child(button("it-cat-all", "All", if current.is_none() { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
            this.items_ui.category = None;
            cx.notify();
        })));
        for (k, c) in cats.iter().enumerate() {
            let cat = c.clone();
            filter = filter.child(button(SharedString::from(format!("it-cat-{k}")), c.clone(), if current.as_deref() == Some(c.as_str()) { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.items_ui.category = Some(cat.clone());
                cx.notify();
            })));
        }
        let search = self.items_ui.search.clone();
        let needle = search.as_ref().map(|s| s.read(cx).text.trim().to_ascii_lowercase()).unwrap_or_default();
        root = root.child(desk.heading("Items", SharedString::from(format!("ITEMS ({})", db.items.len())))).child(filter);
        if let Some(s) = search {
            root = root.child(div().w(px(420.)).child(s));
        }
        let icon_of = |id: &str| self.items_ui.icons.iter().find(|i| i.item == id).map(|i| i.path.is_some()).unwrap_or(false);
        let header = div()
            .flex()
            .gap_2()
            .text_xs()
            .text_color(rgb(MUTED))
            .child(div().w(px(190.)).child("item"))
            .child(div().w(px(90.)).child("category"))
            .child(div().w(px(90.)).child("rarity"))
            .child(div().w(px(50.)).child("stack"))
            .child(div().w(px(60.)).child("weight"))
            .child(div().w(px(60.)).child("value"))
            .child(div().w(px(90.)).child("slot"))
            .child(div().w(px(40.)).child("icon"));
        root = root.child(header);
        let selected = self.items_ui.selected.clone();
        let shown: Vec<&items::Item> = db
            .items
            .iter()
            .filter(|i| current.as_ref().is_none_or(|c| &i.category == c))
            .filter(|i| needle.is_empty() || i.id.to_ascii_lowercase().contains(&needle) || i.display_name().to_ascii_lowercase().contains(&needle) || i.tags.iter().any(|t| t.to_ascii_lowercase().contains(&needle)))
            .take(400)
            .collect();
        for (k, i) in shown.iter().enumerate() {
            let node = format!("item:{}", i.id);
            let worst = r.findings.iter().filter(|f| f.subject == node).map(|f| f.severity).min();
            let is_sel = selected.as_deref() == Some(node.as_str());
            let n2 = node.clone();
            root = root.child(
                div()
                    .id(("it-row", k as u64))
                    .flex()
                    .gap_2()
                    .text_xs()
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(rgb(PANEL2)))
                    .child(div().w(px(190.)).truncate().text_color(rgb(match worst {
                        Some(Severity::Error) => ERR,
                        Some(Severity::Warning) => WARN,
                        _ => TEXT,
                    })).child(format!("{} ({})", i.display_name(), i.id)))
                    .child(div().w(px(90.)).truncate().text_color(rgb(MUTED)).child(i.category.clone()))
                    .child(div().w(px(90.)).text_color(rgb(rarity_color(i.rarity()))).child(i.rarity().to_owned()))
                    .child(div().w(px(50.)).text_color(rgb(TEXT)).child(i.stack.to_string()))
                    .child(div().w(px(60.)).text_color(rgb(TEXT)).child(format!("{:.2}", i.weight)))
                    .child(div().w(px(60.)).text_color(rgb(TEXT)).child(i.value.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into())))
                    .child(div().w(px(90.)).truncate().text_color(rgb(MUTED)).child(i.slot.clone().unwrap_or_default()))
                    .child(div().w(px(40.)).text_color(rgb(if icon_of(&i.id) { OK } else { MUTED })).child(if icon_of(&i.id) { "✓" } else { "·" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.items_ui.selected = Some(n2.clone());
                        cx.notify();
                    })),
            );
        }

        // ---------------------------------------------------------------- graph
        root = root.child(desk.heading("Crafting", "CRAFTING & LOOT GRAPH (inputs → recipe → outputs, table → drops; click a node)")).child(graph_view(
            "it-graph",
            &r.graph,
            300.0,
            selected.as_deref(),
            |app: &mut StudioApp, id| app.items_ui.selected = Some(id),
            cx,
        ));
        if let Some(sel) = &selected {
            root = root.children(r.findings.iter().filter(|f| &f.subject == sel).enumerate().map(|(i, f)| finding_row(40_000 + i, f)));
        }

        // ---------------------------------------------------------------- loot tables
        root = root.child(desk.heading("Loot", "LOOT TABLES (simulated with the game's rules)"));
        let mut picker = div().flex().flex_wrap().gap_1();
        for (k, t) in db.loot.iter().enumerate() {
            let id = t.id.clone();
            let active = self.items_ui.table.as_deref() == Some(t.id.as_str());
            picker = picker.child(button(SharedString::from(format!("it-tb-{k}")), t.id.clone(), if active { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if !this.items_ui.pending.is_empty() {
                    this.items_ui.weight_status = Some((false, "Save or discard the weight draft before switching tables".into()));
                    cx.notify();
                    return;
                }
                this.items_ui.table = Some(id.clone());
                this.items_ui.weight_status = None;
                this.items_simulate();
                cx.notify();
            })));
        }
        root = root.child(picker);
        if let Some(t) = self.items_ui.table.clone().and_then(|t| db.table(&t).cloned()) {
            let total: f64 = (0..t.entries.len()).map(|i| weight_of(&self.items_ui, &t, i).max(0.0)).sum::<f64>() + t.empty_weight.max(0.0);
            let (lo, hi) = t.rolls.bounds();
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "rolls {lo}–{hi} per kill · nothing {:.0}%{}{}",
                if total > 0.0 { 100.0 * t.empty_weight.max(0.0) / total } else { 0.0 },
                t.pity.as_ref().map(|p| format!(" · pity: a {} drop at the latest every {} rolls", p.rarity, p.after)).unwrap_or_default(),
                if t.guaranteed.is_empty() { String::new() } else { format!(" · always: {}", t.guaranteed.iter().map(|g| format!("{}×{}", g.count, g.item)).collect::<Vec<_>>().join(", ")) }
            )));
            for (i, e) in t.entries.iter().enumerate() {
                let w = weight_of(&self.items_ui, &t, i);
                let pct = if total > 0.0 { 100.0 * w.max(0.0) / total } else { 0.0 };
                let what = e.item.clone().map(|x| format!("{x} ×{}–{}", e.min, e.max())).or_else(|| e.table.clone().map(|x| format!("table {x}"))).unwrap_or_default();
                let bar = (pct * 0.88).clamp(1.0, 88.0) as f32;
                root = root.child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .child(div().min_w_0().flex_1().truncate().text_color(rgb(TEXT)).child(what))
                        .child(div().w(px(70.)).text_color(rgb(MUTED)).child(format!("w {w:.1}")))
                        .child(div().w(px(88.)).flex_shrink_0().h(px(8.)).bg(rgb(PANEL2)).child(div().w(px(bar)).h(px(8.)).bg(rgb(ACCENT))))
                        .child(div().w(px(50.)).text_color(rgb(TEXT)).child(format!("{pct:.1}%")))
                        .child(button(SharedString::from(format!("it-w-dn-{i}")), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.items_adjust_weight(i, (w * 0.8).max(0.1));
                            cx.notify();
                        })))
                        .child(button(SharedString::from(format!("it-w-up-{i}")), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.items_adjust_weight(i, (w * 1.25).max(0.1));
                            cx.notify();
                        }))),
                );
            }
            let dirty = !self.items_ui.pending.is_empty();
            root = root.child(
                div()
                    .flex()
                    .gap_1()
                    .when(dirty, |d| {
                        d.child(primary("it-w-save", "Save weights to the TOML", OK).on_click(cx.listener(|this, _, _, cx| this.items_save_weights(cx))))
                            .child(button("it-w-reset", "Discard changes", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.items_ui.pending.clear();
                                this.items_ui.weight_status = None;
                                this.items_simulate();
                                cx.notify();
                            })))
                    })
                    .child(button("it-reseed", "Re-roll (new seed)", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.items_ui.seed = this.items_ui.seed.wrapping_add(1);
                        this.items_simulate();
                        cx.notify();
                    }))),
            );
            if let Some((ok, message)) = &self.items_ui.weight_status {
                root = root.child(div().text_xs().text_color(rgb(if *ok { OK } else { WARN })).child(message.clone()));
            }
            if let (Some(saved), Some(draft)) = (&self.items_ui.saved_sim, &self.items_ui.sim) {
                let mut rates = BTreeMap::new();
                for drop in &saved.items {
                    rates.entry(&drop.item).or_insert((0., 0.)).0 = drop.chance_per_kill;
                }
                for drop in &draft.items {
                    rates.entry(&drop.item).or_insert((0., 0.)).1 = drop.chance_per_kill;
                }
                root = root.child(desk.panel("Compare loot weights")
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Saved → draft · same seed {}", self.items_ui.seed.max(1))))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("Empty kills {:.1}% → {:.1}% · value per kill {:.2} → {:.2}",
                        saved.empty_kills * 100., draft.empty_kills * 100., saved.value_per_kill, draft.value_per_kill)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Drop chance per kill"))
                    .children(rates.into_iter().take(40).map(|(item, (before, after))| div()
                        .flex().gap_2().text_xs()
                        .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT)).child(item.clone()))
                        .child(div().flex_none().text_color(rgb(MUTED))
                            .child(format!("{:.1}% → {:.1}%", before * 100., after * 100.))))));
            }
            if let Some(e) = &self.items_ui.sim_error {
                root = root.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
            }
            if let Some(sim) = self.items_ui.sim.clone() {
                root = root.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{} players × {} kills · empty kills {:.0}% · pity triggers {:.1}/player · value {:.2}/kill · rarities: {}",
                    sim.players,
                    sim.kills,
                    sim.empty_kills * 100.0,
                    sim.pity_per_player,
                    sim.value_per_kill,
                    sim.rarities.iter().map(|(r, s)| format!("{r} {:.0}%", s * 100.0)).collect::<Vec<_>>().join(", ")
                )));
                root = root.child(
                    div()
                        .flex()
                        .gap_2()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(div().w(px(160.)).child("drop"))
                        .child(div().w(px(80.)).child("per kill"))
                        .child(div().w(px(90.)).child("chance/kill"))
                        .child(div().w(px(150.)).child("kills to first (p50 / p90)"))
                        .child(div().w(px(90.)).child("never got one")),
                );
                for d in sim.items.iter().take(40) {
                    root = root.child(
                        div()
                            .flex()
                            .gap_2()
                            .text_xs()
                            .child(div().w(px(160.)).truncate().text_color(rgb(rarity_color(&d.rarity))).child(d.item.clone()))
                            .child(div().w(px(80.)).text_color(rgb(TEXT)).child(format!("{:.3}", d.per_kill)))
                            .child(div().w(px(90.)).text_color(rgb(TEXT)).child(format!("{:.1}%", d.chance_per_kill * 100.0)))
                            .child(div().w(px(150.)).text_color(rgb(TEXT)).child(format!("{:.0} / {:.0}", d.kills_to_first.p50, d.kills_to_first.p90)))
                            .child(div().w(px(90.)).text_color(rgb(if d.never > 0.5 { WARN } else { TEXT })).child(format!("{:.0}%", d.never * 100.0))),
                    );
                }
                root = root.children(sim.notes.iter().map(|n| div().text_xs().text_color(rgb(WARN)).child(n.clone())));
            }
        }

        // ---------------------------------------------------------------- findings
        root = root.child(desk.heading("Findings", SharedString::from(format!("FINDINGS ({})", r.findings.len()))));
        if r.findings.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(OK)).child("Everything is obtainable, no crafting loop duplicates items and no vendor can be farmed."));
        }
        root.children(r.findings.iter().take(200).enumerate().map(|(i, f)| finding_row(41_000 + i, f)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_weights_override_the_file() {
        let db = ItemsDb::parse_files(&[("Design/items/t.toml".into(), items::TEMPLATE.into())]).unwrap();
        let mut ui = ItemsUi::default();
        ui.pending.insert(0, 99.0);
        ui.pending.insert(0, 5.0);
        let t = db.table("goblin").unwrap();
        assert_eq!(weight_of(&ui, t, 0), 5.0, "latest edit wins");
        assert_eq!(weight_of(&ui, t, 1), t.entries[1].weight);
        let d = with_pending(&db, "goblin", &ui.pending);
        assert_eq!(d.table("goblin").unwrap().entries[0].weight, 5.0);
        assert_eq!(db.table("goblin").unwrap().entries[0].weight, 40.0, "the loaded data is untouched");
        assert_eq!(rarity_color("rare"), ACCENT);
    }
}
