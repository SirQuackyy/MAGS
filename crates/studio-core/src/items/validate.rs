//! Items/crafting/loot checks: references, stack/weight sanity, obtainability (what can the
//! player ever get?), item-duplicating crafting loops, buy-craft-sell arbitrage and loot table
//! shape (nested-table cycles, pity rarities nothing drops).
//!
//! Findings reuse the narrative/progression [`Finding`] type so the app's finding rows and
//! graph colouring work unchanged. Subjects are `item:<id>`, `recipe:<id>`, `table:<id>`,
//! `vendor:<id>` (also the graph node ids).

use super::{ItemsDb, LootTable, Recipe};
use crate::narrative::graph::{sort_findings, Finding, Graph, Severity};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Result of [`analyze`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemsReport {
    pub findings: Vec<Finding>,
    /// Items the player can get (start, drops, vendors, crafting from those).
    pub obtainable: BTreeSet<String>,
    /// Recipes whose inputs can all be obtained.
    pub craftable: BTreeSet<String>,
    pub graph: Graph,
    pub errors: usize,
    pub warnings: usize,
}

impl ItemsReport {
    pub fn clean(&self) -> bool {
        self.errors == 0 && self.warnings == 0
    }
}

const MAX_CYCLE_LEN: usize = 6;
const MAX_CYCLES: usize = 60;

pub fn analyze(db: &ItemsDb) -> ItemsReport {
    let mut f: Vec<Finding> = vec![];
    let file = |key: &str| db.origin.get(key).cloned();
    let with_file = |mut x: Finding, key: &str| {
        x.file = file(key);
        x
    };

    // ---------------------------------------------------------------- duplicates / settings
    if db.settings_files.len() > 1 {
        f.push(Finding::new(
            Severity::Warning,
            "duplicate-settings",
            "settings",
            format!("[settings] appears in {} files ({}) — only the first is used", db.settings_files.len(), db.settings_files.join(", ")),
            "keep one [settings] section",
        ));
    }
    for (kind, ids) in [
        ("item", db.items.iter().map(|x| x.id.as_str()).collect::<Vec<_>>()),
        ("recipe", db.recipes.iter().map(|x| x.id.as_str()).collect()),
        ("table", db.loot.iter().map(|x| x.id.as_str()).collect()),
        ("vendor", db.vendors.iter().map(|x| x.id.as_str()).collect()),
    ] {
        let mut seen = BTreeSet::new();
        for id in ids {
            if id.trim().is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
                f.push(Finding::new(Severity::Error, "bad-id", format!("{kind}:{id}"), format!("{kind} id `{id}` must be letters, digits, `_`, `-` or `.`"), "rename it (ids end up in save files and asset names)"));
            }
            if !seen.insert(id) {
                f.push(with_file(Finding::new(Severity::Error, "duplicate-id", format!("{kind}:{id}"), format!("{kind} `{id}` is defined more than once"), "ids must be unique — rename or merge them"), &format!("{kind}:{id}")));
            }
        }
    }

    let item_ids: BTreeSet<&str> = db.items.iter().map(|i| i.id.as_str()).collect();
    let table_ids: BTreeSet<&str> = db.loot.iter().map(|t| t.id.as_str()).collect();
    let rarities = db.settings.rarities();
    let unknown_item = |f: &mut Vec<Finding>, subject: &str, what: &str, id: &str| {
        if !item_ids.contains(id) {
            let mut x = Finding::new(Severity::Error, "unknown-item", subject, format!("{what} refers to unknown item `{id}`"), "add the item to Design/items or fix the id");
            x.file = db.origin.get(subject).cloned();
            f.push(x);
        }
    };
    for s in &db.settings.start {
        unknown_item(&mut f, "settings", "settings.start", &s.item);
    }

    // ---------------------------------------------------------------- items
    for i in &db.items {
        let key = format!("item:{}", i.id);
        let mut push = |sev, kind: &str, msg: String, hint: &str| f.push(with_file(Finding::new(sev, kind, key.clone(), msg, hint), &key));
        if i.stack == 0 {
            push(Severity::Error, "stack", format!("`{}` has stack = 0", i.id), "use 1 for unstackable items");
        }
        if !i.weight.is_finite() || i.weight < 0.0 {
            push(Severity::Error, "weight", format!("`{}` has weight {}", i.id, i.weight), "weights are ≥ 0");
        }
        if let Some(cap) = db.settings.carry_capacity {
            if i.weight > cap {
                push(Severity::Warning, "weight", format!("`{}` weighs {} — more than the carry capacity {cap}", i.id, i.weight), "lower the weight or raise settings.carry_capacity");
            }
        }
        if let Some(v) = i.value {
            if !v.is_finite() || v < 0.0 {
                push(Severity::Error, "value", format!("`{}` has value {v}", i.id), "values are ≥ 0");
            }
        }
        if i.stack > 1 && i.slot.is_some() {
            push(Severity::Warning, "stack", format!("`{}` is equipment (slot {}) but stacks to {}", i.id, i.slot.as_deref().unwrap_or(""), i.stack), "equipment usually has stack = 1");
        }
        if i.consumable && i.effects.is_empty() {
            push(Severity::Warning, "effects", format!("consumable `{}` has no effects", i.id), "add effects = [{ stat = \"health\", amount = 25 }] or an ability");
        }
        if !rarities.iter().any(|r| r == i.rarity()) {
            push(Severity::Warning, "rarity", format!("`{}` has rarity `{}`, not one of {}", i.id, i.rarity(), rarities.join(", ")), "use a listed rarity or add it to settings.rarities");
        }
        for e in &i.effects {
            match (&e.stat, &e.ability) {
                (None, None) => push(Severity::Error, "effects", format!("`{}` has an effect with neither stat nor ability", i.id), "set stat (+ amount) or ability"),
                (Some(st), _) if e.amount.is_none() => push(Severity::Error, "effects", format!("`{}`: effect on stat `{st}` has no amount", i.id), "add amount = …"),
                _ => {}
            }
            if e.duration.is_some_and(|d| !d.is_finite() || d < 0.0) {
                push(Severity::Error, "effects", format!("`{}` has a negative effect duration", i.id), "durations are seconds ≥ 0");
            }
        }
    }

    // ---------------------------------------------------------------- recipes
    for r in &db.recipes {
        let key = format!("recipe:{}", r.id);
        if r.outputs.is_empty() {
            f.push(with_file(Finding::new(Severity::Error, "recipe", key.clone(), format!("recipe `{}` produces nothing", r.id), "add outputs = [{ item = \"…\" }]"), &key));
        }
        if r.inputs.is_empty() {
            f.push(with_file(Finding::new(Severity::Warning, "free-recipe", key.clone(), format!("recipe `{}` has no inputs — the player can craft its output for free, forever", r.id), "add inputs or give the item at start instead"), &key));
        }
        for s in r.inputs.iter().chain(&r.outputs) {
            unknown_item(&mut f, &key, &format!("recipe `{}`", r.id), &s.item);
            if s.count == 0 {
                f.push(with_file(Finding::new(Severity::Error, "recipe", key.clone(), format!("recipe `{}` lists `{}` with count 0", r.id, s.item), "counts are ≥ 1"), &key));
            }
        }
        for o in &r.outputs {
            if let Some(it) = db.item(&o.item) {
                if o.count > it.stack.max(1) {
                    f.push(with_file(Finding::new(Severity::Info, "stack", key.clone(), format!("recipe `{}` makes {} × `{}` but it stacks to {}", r.id, o.count, o.item, it.stack.max(1)), "the output needs several slots — fine if intended"), &key));
                }
            }
        }
        if r.time.is_some_and(|t| !t.is_finite() || t < 0.0) {
            f.push(with_file(Finding::new(Severity::Error, "recipe", key.clone(), format!("recipe `{}` has a negative time", r.id), "time is seconds ≥ 0"), &key));
        }
    }

    // ---------------------------------------------------------------- loot tables
    for t in &db.loot {
        loot_shape(db, t, &item_ids, &table_ids, &mut f);
    }
    for cycle in table_cycles(db) {
        let key = format!("table:{}", cycle[0]);
        f.push(with_file(
            Finding::new(Severity::Error, "table-cycle", key.clone(), format!("loot tables include each other in a loop: {}", cycle.join(" → ")), "nested tables must not loop back — remove one of the table entries"),
            &key,
        ));
    }

    // ---------------------------------------------------------------- vendors
    for v in &db.vendors {
        let key = format!("vendor:{}", v.id);
        for p in v.sells.iter().chain(&v.buys) {
            unknown_item(&mut f, &key, &format!("vendor `{}`", v.id), &p.item);
            if !p.price.is_finite() || p.price <= 0.0 {
                f.push(with_file(Finding::new(Severity::Error, "price", key.clone(), format!("vendor `{}` prices `{}` at {}", v.id, p.item, p.price), "prices are > 0"), &key));
            }
        }
        if v.buy_ratio.is_some_and(|r| !(0.0..=1.0).contains(&r)) {
            f.push(with_file(Finding::new(Severity::Warning, "price", key.clone(), format!("vendor `{}` buys at {}× value", v.id, v.buy_ratio.unwrap_or(0.0)), "buy_ratio > 1 lets players profit from selling what they bought"), &key));
        }
    }

    // ---------------------------------------------------------------- obtainability
    let (obtainable, craftable) = obtainability(db);
    for r in &db.recipes {
        if craftable.contains(&r.id) {
            continue;
        }
        let missing: Vec<&str> = r.inputs.iter().map(|s| s.item.as_str()).filter(|i| item_ids.contains(i) && !obtainable.contains(*i)).collect();
        if !missing.is_empty() {
            let key = format!("recipe:{}", r.id);
            f.push(with_file(
                Finding::new(
                    Severity::Error,
                    "uncraftable",
                    key.clone(),
                    format!("recipe `{}` can never be crafted: needs {} (not dropped, sold, crafted or given at start)", r.id, missing.join(", ")),
                    "add a loot entry, vendor or recipe for the missing input",
                ),
                &key,
            ));
        }
    }
    let used_as_input: BTreeSet<&str> = db.recipes.iter().flat_map(|r| r.inputs.iter().map(|s| s.item.as_str())).collect();
    for i in &db.items {
        let key = format!("item:{}", i.id);
        if !obtainable.contains(&i.id) {
            f.push(with_file(
                Finding::new(Severity::Warning, "unobtainable", key.clone(), format!("`{}` is never dropped, crafted, sold or given at start", i.id), "add it to a loot table, vendor, recipe output or settings.start"),
                &key,
            ));
        } else {
            let sellable = sell_price(db, &i.id).is_some();
            let useful = i.slot.is_some() || i.consumable || !i.effects.is_empty() || used_as_input.contains(i.id.as_str()) || sellable || !i.tags.is_empty();
            if !useful {
                f.push(with_file(
                    Finding::new(Severity::Info, "no-use", key.clone(), format!("`{}` has no use: not equipment, consumable, crafting input or sellable", i.id), "give it a purpose (or a tag such as quest_item)"),
                    &key,
                ));
            }
        }
    }

    // ---------------------------------------------------------------- duplication loops
    duplication_loops(db, &mut f);

    // ---------------------------------------------------------------- arbitrage
    arbitrage(db, &mut f);

    sort_findings(&mut f);
    let mut graph = build_graph(db);
    graph.mark(&f);
    let errors = f.iter().filter(|x| x.severity == Severity::Error).count();
    let warnings = f.iter().filter(|x| x.severity == Severity::Warning).count();
    ItemsReport { findings: f, obtainable, craftable, graph, errors, warnings }
}

fn loot_shape(db: &ItemsDb, t: &LootTable, items: &BTreeSet<&str>, tables: &BTreeSet<&str>, f: &mut Vec<Finding>) {
    let key = format!("table:{}", t.id);
    let file = db.origin.get(&key).cloned();
    let mut push = |sev, kind: &str, msg: String, hint: &str| {
        let mut x = Finding::new(sev, kind, key.clone(), msg, hint);
        x.file = file.clone();
        f.push(x);
    };
    let (lo, hi) = t.rolls.bounds();
    if lo > hi {
        push(Severity::Error, "loot", format!("table `{}` rolls min {lo} > max {hi}", t.id), "swap min and max");
    }
    if t.entries.is_empty() && t.guaranteed.is_empty() {
        push(Severity::Error, "loot", format!("table `{}` has no entries and no guaranteed drops", t.id), "add entries = [{ item = \"…\", weight = 10 }]");
    }
    if !t.empty_weight.is_finite() || t.empty_weight < 0.0 {
        push(Severity::Error, "loot", format!("table `{}` has empty_weight {}", t.id, t.empty_weight), "empty_weight is ≥ 0");
    }
    let total: f64 = t.entries.iter().map(|e| e.weight.max(0.0)).sum::<f64>() + t.empty_weight.max(0.0);
    if !t.entries.is_empty() && total <= 0.0 {
        push(Severity::Error, "loot", format!("table `{}` has a total weight of 0", t.id), "give entries positive weights");
    }
    if t.empty_weight > 0.0 && total > 0.0 && t.empty_weight / total > 0.9 {
        push(Severity::Info, "loot", format!("table `{}` drops nothing {:.0}% of the time", t.id, 100.0 * t.empty_weight / total), "fine for rare containers; lower empty_weight otherwise");
    }
    for (n, e) in t.entries.iter().enumerate() {
        let what = format!("table `{}` entry {}", t.id, n + 1);
        match (&e.item, &e.table) {
            (Some(i), None) => {
                if !items.contains(i.as_str()) {
                    push(Severity::Error, "unknown-item", format!("{what} refers to unknown item `{i}`"), "add the item or fix the id");
                }
            }
            (None, Some(tb)) => {
                if !tables.contains(tb.as_str()) {
                    push(Severity::Error, "unknown-table", format!("{what} refers to unknown table `{tb}`"), "add the table or fix the id");
                }
            }
            _ => push(Severity::Error, "loot", format!("{what} needs exactly one of item or table"), "split it into two entries"),
        }
        if !e.weight.is_finite() || e.weight <= 0.0 {
            push(Severity::Error, "loot", format!("{what} has weight {}", e.weight), "weights are > 0 (use empty_weight for \"nothing\")");
        }
        if e.min == 0 || e.min > e.max() {
            push(Severity::Error, "loot", format!("{what} has count {}..{}", e.min, e.max()), "min ≥ 1 and min ≤ max");
        }
    }
    for g in &t.guaranteed {
        if !items.contains(g.item.as_str()) {
            push(Severity::Error, "unknown-item", format!("table `{}` guarantees unknown item `{}`", t.id, g.item), "add the item or fix the id");
        }
    }
    if let Some(p) = &t.pity {
        if p.after == 0 {
            push(Severity::Error, "pity", format!("table `{}` pity after = 0", t.id), "after ≥ 1 (e.g. 50)");
        }
        let has = t.entries.iter().any(|e| entry_rarity(db, e).as_deref() == Some(p.rarity.as_str()));
        if !has {
            push(Severity::Error, "pity", format!("table `{}` pity guarantees rarity `{}` but none of its entries has it", t.id, p.rarity), "add a direct entry of that rarity (or set rarity on a nested-table entry)");
        }
    }
}

/// Rarity of a loot entry for pity counting: the entry's own, else its item's.
pub fn entry_rarity(db: &ItemsDb, e: &super::LootEntry) -> Option<String> {
    e.rarity.clone().or_else(|| e.item.as_deref().and_then(|i| db.item(i)).map(|i| i.rarity().to_owned()))
}

/// Cycles of nested tables (each reported once, starting at its smallest id).
fn table_cycles(db: &ItemsDb) -> Vec<Vec<String>> {
    let edges: BTreeMap<&str, Vec<&str>> = db.loot.iter().map(|t| (t.id.as_str(), t.entries.iter().filter_map(|e| e.table.as_deref()).collect())).collect();
    let mut out: Vec<Vec<String>> = vec![];
    let mut seen = BTreeSet::new();
    for start in edges.keys() {
        let mut stack = vec![(*start, vec![*start])];
        while let Some((n, path)) = stack.pop() {
            for next in edges.get(n).cloned().unwrap_or_default() {
                if next == *start {
                    let mut cyc: Vec<String> = path.iter().map(|s| s.to_string()).collect();
                    let min = cyc.iter().enumerate().min_by(|a, b| a.1.cmp(b.1)).map(|x| x.0).unwrap_or(0);
                    cyc.rotate_left(min);
                    if seen.insert(cyc.clone()) {
                        let mut shown = cyc.clone();
                        shown.push(cyc[0].clone());
                        out.push(shown);
                    }
                } else if !path.contains(&next) && path.len() < 12 {
                    let mut p = path.clone();
                    p.push(next);
                    stack.push((next, p));
                }
            }
        }
    }
    out
}

/// Items reachable from a table (entries, guaranteed, nested tables; cycles safe).
pub fn table_items(db: &ItemsDb, table: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut todo = vec![table.to_owned()];
    let mut visited = BTreeSet::new();
    while let Some(t) = todo.pop() {
        if !visited.insert(t.clone()) {
            continue;
        }
        let Some(tb) = db.table(&t) else { continue };
        for g in &tb.guaranteed {
            out.insert(g.item.clone());
        }
        for e in &tb.entries {
            if let Some(i) = &e.item {
                out.insert(i.clone());
            }
            if let Some(n) = &e.table {
                todo.push(n.clone());
            }
        }
    }
    out
}

/// (obtainable items, craftable recipes): start + every loot table + vendor sells, then
/// recipes whose inputs are all obtainable, to a fixed point.
pub fn obtainability(db: &ItemsDb) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut have: BTreeSet<String> = db.settings.start.iter().map(|s| s.item.clone()).collect();
    for t in &db.loot {
        have.extend(table_items(db, &t.id));
    }
    for v in &db.vendors {
        have.extend(v.sells.iter().map(|p| p.item.clone()));
    }
    let mut craftable = BTreeSet::new();
    loop {
        let mut changed = false;
        for r in &db.recipes {
            if craftable.contains(&r.id) {
                continue;
            }
            if r.inputs.iter().all(|s| have.contains(&s.item)) {
                craftable.insert(r.id.clone());
                for o in &r.outputs {
                    have.insert(o.item.clone());
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let known: BTreeSet<&str> = db.items.iter().map(|i| i.id.as_str()).collect();
    have.retain(|i| known.contains(i.as_str()));
    (have, craftable)
}

/// DFS frame: current item, the (item, recipe) steps so far, and the gain along them.
type LoopFrame<'a> = (&'a str, Vec<(&'a str, &'a Recipe)>, f64);

/// A crafting edge `from` → `to` through one recipe, with the item gain along it.
#[derive(Debug, Clone)]
struct CraftEdge<'a> {
    to: &'a str,
    recipe: &'a Recipe,
    gain: f64,
}

fn duplication_loops(db: &ItemsDb, f: &mut Vec<Finding>) {
    let mut edges: BTreeMap<&str, Vec<CraftEdge>> = BTreeMap::new();
    for r in &db.recipes {
        for i in &r.inputs {
            for o in &r.outputs {
                if i.count == 0 {
                    continue;
                }
                edges.entry(i.item.as_str()).or_default().push(CraftEdge { to: o.item.as_str(), recipe: r, gain: o.count as f64 / i.count as f64 });
            }
        }
    }
    let mut reported: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut count = 0usize;
    let nodes: Vec<&str> = edges.keys().copied().collect();
    for &start in &nodes {
        // DFS over simple paths from `start` back to `start` (bounded length)
        let mut stack: Vec<LoopFrame> = vec![(start, vec![], 1.0)];
        while let Some((n, path, gain)) = stack.pop() {
            if count >= MAX_CYCLES {
                return;
            }
            for e in edges.get(n).map(|v| v.as_slice()).unwrap_or(&[]) {
                let g = gain * e.gain;
                if e.to == start {
                    let mut cyc = path.clone();
                    cyc.push((n, e.recipe));
                    // canonical key: recipe ids rotated to the smallest
                    let mut key: Vec<String> = cyc.iter().map(|(_, r)| r.id.clone()).collect();
                    let min = key.iter().enumerate().min_by(|a, b| a.1.cmp(b.1)).map(|x| x.0).unwrap_or(0);
                    key.rotate_left(min);
                    if g > 1.0 + 1e-9 && reported.insert(key.clone()) {
                        count += 1;
                        let single_input = cyc.iter().all(|(_, r)| {
                            let distinct: BTreeSet<&str> = r.inputs.iter().map(|s| s.item.as_str()).collect();
                            distinct.len() == 1
                        });
                        let loop_text: Vec<&str> = cyc.iter().map(|(item, _)| *item).chain(std::iter::once(start)).collect();
                        let recipes: Vec<&str> = cyc.iter().map(|(_, r)| r.id.as_str()).collect();
                        let subject = format!("recipe:{}", key[0]);
                        let mut x = if single_input {
                            Finding::new(
                                Severity::Error,
                                "duplication",
                                subject.clone(),
                                format!("crafting loop {} turns 1 `{start}` into {:.2} (recipes {}) — players can multiply items forever", loop_text.join(" → "), g, recipes.join(", ")),
                                "make one step lossy (more inputs or fewer outputs) so the loop yields ≤ 1",
                            )
                        } else {
                            Finding::new(
                                Severity::Warning,
                                "duplication",
                                subject.clone(),
                                format!("crafting loop {} yields {:.2}× `{start}` (recipes {}) — it duplicates items unless the other inputs cost more than the gain", loop_text.join(" → "), g, recipes.join(", ")),
                                "check that the extra inputs are scarce, or make a step lossy",
                            )
                        };
                        x.file = db.origin.get(&subject).cloned();
                        f.push(x);
                    }
                } else if path.len() + 1 < MAX_CYCLE_LEN && e.to != n && !path.iter().any(|(i, _)| *i == e.to) {
                    let mut p = path.clone();
                    p.push((n, e.recipe));
                    stack.push((e.to, p, g));
                }
            }
        }
    }
}

/// Cheapest vendor price to buy `item`, with the vendor id.
pub fn buy_price<'a>(db: &'a ItemsDb, item: &str) -> Option<(f64, &'a str)> {
    db.vendors
        .iter()
        .flat_map(|v| v.sells.iter().filter(|p| p.item == item && p.price > 0.0).map(move |p| (p.price, v.id.as_str())))
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// Best price a vendor pays for `item` (fixed `buys` price, or value × ratio for a bought
/// category), with the vendor id.
pub fn sell_price<'a>(db: &'a ItemsDb, item: &str) -> Option<(f64, &'a str)> {
    let it = db.item(item);
    db.vendors
        .iter()
        .filter_map(|v| {
            if let Some(p) = v.buys.iter().find(|p| p.item == item) {
                return Some((p.price, v.id.as_str()));
            }
            let it = it?;
            if v.buys_categories.contains(&it.category) {
                let ratio = v.buy_ratio.unwrap_or_else(|| db.settings.sell_ratio());
                return it.value.map(|val| (val * ratio, v.id.as_str()));
            }
            None
        })
        .filter(|(p, _)| p.is_finite() && *p > 0.0)
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

fn arbitrage(db: &ItemsDb, f: &mut Vec<Finding>) {
    let cur = &db.settings.currency;
    for i in &db.items {
        if let (Some((buy, from)), Some((sell, to))) = (buy_price(db, &i.id), sell_price(db, &i.id)) {
            if sell > buy + 1e-9 {
                let key = format!("item:{}", i.id);
                let mut x = Finding::new(
                    Severity::Warning,
                    "arbitrage",
                    key.clone(),
                    format!("buy `{}` from {from} for {buy} {cur} and sell it to {to} for {sell:.2} — +{:.2} {cur} each, unlimited", i.id, sell - buy),
                    "vendors should pay less than they charge",
                );
                x.file = db.origin.get(&key).cloned();
                f.push(x);
            }
        }
    }
    for r in &db.recipes {
        if r.inputs.is_empty() || r.outputs.is_empty() {
            continue;
        }
        let mut cost = 0.0;
        let mut all = true;
        for s in &r.inputs {
            match buy_price(db, &s.item) {
                Some((p, _)) => cost += p * s.count as f64,
                None => all = false,
            }
        }
        if !all {
            continue;
        }
        let revenue: f64 = r.outputs.iter().filter_map(|o| sell_price(db, &o.item).map(|(p, _)| p * o.count as f64)).sum();
        if revenue > cost + 1e-9 {
            let key = format!("recipe:{}", r.id);
            let mut x = Finding::new(
                Severity::Warning,
                "arbitrage",
                key.clone(),
                format!("buy the inputs of `{}` for {cost:.2} {cur}, craft and sell the result for {revenue:.2} — +{:.2} {cur} per craft", r.id, revenue - cost),
                "raise input prices, lower the output's value, or have vendors not buy it",
            );
            x.file = db.origin.get(&key).cloned();
            f.push(x);
        }
    }
}

/// Items, recipes, loot tables and vendors as a graph (inputs → recipe → outputs,
/// table → drops, vendor → wares).
pub fn build_graph(db: &ItemsDb) -> Graph {
    let mut g = Graph::default();
    for t in &db.loot {
        g.add_node(format!("table:{}", t.id), format!("🎲 {}", t.id), "area");
    }
    for v in &db.vendors {
        g.add_node(format!("vendor:{}", v.id), format!("🛒 {}", v.name.clone().unwrap_or_else(|| v.id.clone())), "ability");
    }
    for r in &db.recipes {
        g.add_node(format!("recipe:{}", r.id), format!("⚒ {}", r.id), "quest");
    }
    for i in &db.items {
        g.add_node(format!("item:{}", i.id), i.display_name(), "item");
    }
    for t in &db.loot {
        for e in &t.entries {
            if let Some(i) = &e.item {
                g.add_edge(format!("table:{}", t.id), format!("item:{i}"), format!("w{}", e.weight), false);
            }
            if let Some(n) = &e.table {
                g.add_edge(format!("table:{}", t.id), format!("table:{n}"), "nested", true);
            }
        }
        for s in &t.guaranteed {
            g.add_edge(format!("table:{}", t.id), format!("item:{}", s.item), "always", false);
        }
    }
    for v in &db.vendors {
        for p in &v.sells {
            g.add_edge(format!("vendor:{}", v.id), format!("item:{}", p.item), format!("{}", p.price), true);
        }
    }
    for r in &db.recipes {
        for s in &r.inputs {
            g.add_edge(format!("item:{}", s.item), format!("recipe:{}", r.id), format!("×{}", s.count), false);
        }
        for s in &r.outputs {
            g.add_edge(format!("recipe:{}", r.id), format!("item:{}", s.item), format!("×{}", s.count), false);
        }
    }
    g
}

#[cfg(test)]
mod tests {
    use super::super::{ItemsDb, TEMPLATE};
    use super::*;

    fn db(text: &str) -> ItemsDb {
        ItemsDb::parse_files(&[("Design/items/t.toml".into(), text.into())]).unwrap()
    }

    fn kinds(r: &ItemsReport) -> Vec<(Severity, String, String)> {
        r.findings.iter().map(|f| (f.severity, f.kind.clone(), f.subject.clone())).collect()
    }

    #[test]
    fn template_is_clean() {
        let r = analyze(&db(TEMPLATE));
        assert!(r.clean(), "{:#?}", r.findings);
        assert!(r.obtainable.contains("iron_sword"), "craftable from dropped ore + wood");
        assert!(r.craftable.contains("forge_iron_sword"));
        assert!(r.graph.nodes.iter().any(|n| n.id == "recipe:smelt_iron"));
        assert!(r.graph.edges.iter().any(|e| e.from == "table:goblin" && e.to == "table:gems" && e.weak));
    }

    #[test]
    fn unobtainable_inputs_block_recipes() {
        let r = analyze(&db(r#"
[[items]]
id = "dragon_scale"
category = "material"
[[items]]
id = "shield"
slot = "off_hand"
[[recipes]]
id = "make_shield"
inputs = [{ item = "dragon_scale", count = 2 }]
outputs = [{ item = "shield" }]
"#));
        let k = kinds(&r);
        assert!(k.contains(&(Severity::Error, "uncraftable".into(), "recipe:make_shield".into())), "{k:?}");
        assert!(k.contains(&(Severity::Warning, "unobtainable".into(), "item:dragon_scale".into())));
        assert!(k.contains(&(Severity::Warning, "unobtainable".into(), "item:shield".into())), "outputs of blocked recipes are unobtainable too");
        assert!(r.findings[0].severity == Severity::Error, "errors sort first");
        assert_eq!(r.findings.iter().find(|f| f.kind == "uncraftable").unwrap().file.as_deref(), Some("Design/items/t.toml"));
    }

    #[test]
    fn crafting_cycles_that_multiply_items() {
        // A → B (1 → 2), B → A (1 → 1): every loop doubles A
        let text = r#"
[settings]
start = [{ item = "a" }]
[[items]]
id = "a"
stack = 99
[[items]]
id = "b"
stack = 99
[[recipes]]
id = "split"
inputs = [{ item = "a" }]
outputs = [{ item = "b", count = 2 }]
[[recipes]]
id = "join"
inputs = [{ item = "b" }]
outputs = [{ item = "a" }]
"#;
        let r = analyze(&db(text));
        let dup: Vec<&Finding> = r.findings.iter().filter(|f| f.kind == "duplication").collect();
        assert_eq!(dup.len(), 1, "one loop, reported once: {:#?}", r.findings);
        assert_eq!(dup[0].severity, Severity::Error);
        assert!(dup[0].message.contains("2.00"), "{}", dup[0].message);
        // lossy loop: join needs 2 b → gain 1.0 → fine
        let fixed = text.replace("inputs = [{ item = \"b\" }]", "inputs = [{ item = \"b\", count = 2 }]");
        assert!(analyze(&db(&fixed)).findings.iter().all(|f| f.kind != "duplication"));
        // a second input makes it a warning (depends on that input's cost)
        let multi = text.replace("inputs = [{ item = \"b\" }]", "inputs = [{ item = \"b\" }, { item = \"c\" }]").replace("[[recipes]]\nid = \"split\"", "[[items]]\nid = \"c\"\n[[recipes]]\nid = \"split\"");
        let r = analyze(&db(&multi));
        let d = r.findings.iter().find(|f| f.kind == "duplication").unwrap();
        assert_eq!(d.severity, Severity::Warning, "{:#?}", r.findings);
    }

    #[test]
    fn price_arbitrage_direct_and_through_crafting() {
        let r = analyze(&db(r#"
[[items]]
id = "ore"
category = "material"
value = 10
[[items]]
id = "bar"
category = "material"
value = 100
[[recipes]]
id = "smelt"
inputs = [{ item = "ore", count = 2 }]
outputs = [{ item = "bar" }]
[[vendors]]
id = "shop"
sells = [{ item = "ore", price = 5 }]
buys = [{ item = "ore", price = 6 }]
buys_categories = ["material"]
"#));
        let arb: Vec<&Finding> = r.findings.iter().filter(|f| f.kind == "arbitrage").collect();
        assert!(arb.iter().any(|f| f.subject == "item:ore" && f.message.contains("+1.00")), "{arb:#?}");
        // 2 ore cost 10, a bar sells for 100 × 0.25 = 25 → +15
        assert!(arb.iter().any(|f| f.subject == "recipe:smelt" && f.message.contains("+15.00")), "{arb:#?}");
        assert_eq!(sell_price(&db("[[items]]\nid = \"x\"\nvalue = 8\ncategory = \"gem\"\n[[vendors]]\nid = \"v\"\nbuys_categories = [\"gem\"]\nbuy_ratio = 0.5\n"), "x").unwrap().0, 4.0);
    }

    #[test]
    fn loot_table_shape_and_sanity() {
        let r = analyze(&db(r#"
[settings]
carry_capacity = 10.0
[[items]]
id = "anvil"
weight = 50.0
stack = 0
[[items]]
id = "helm"
slot = "head"
stack = 5
[[items]]
id = "elixir"
consumable = true
rarity = "mythic"
[[loot]]
id = "a"
rolls = { min = 3, max = 1 }
entries = [{ table = "b", weight = 1 }, { item = "ghost", weight = 0 }, { item = "helm", table = "b", weight = 1 }]
pity = { rarity = "legendary", after = 10 }
[[loot]]
id = "b"
entries = [{ table = "a", weight = 1 }]
"#));
        let k = kinds(&r);
        for want in [
            (Severity::Error, "stack", "item:anvil"),
            (Severity::Warning, "weight", "item:anvil"),
            (Severity::Warning, "stack", "item:helm"),
            (Severity::Warning, "effects", "item:elixir"),
            (Severity::Warning, "rarity", "item:elixir"),
            (Severity::Error, "loot", "table:a"),
            (Severity::Error, "unknown-item", "table:a"),
            (Severity::Error, "pity", "table:a"),
            (Severity::Error, "table-cycle", "table:a"),
        ] {
            assert!(k.contains(&(want.0, want.1.into(), want.2.into())), "missing {want:?} in {k:#?}");
        }
        assert_eq!(r.findings.iter().filter(|f| f.kind == "table-cycle").count(), 1, "a → b → a reported once");
    }

    #[test]
    fn duplicates_and_unknown_references() {
        let r = analyze(&db("[[items]]\nid = \"x\"\n[[items]]\nid = \"x\"\n[[recipes]]\nid = \"r\"\ninputs = [{ item = \"nope\" }]\noutputs = [{ item = \"x\", count = 0 }]\n[[vendors]]\nid = \"v\"\nsells = [{ item = \"x\", price = 0 }]\n"));
        let k = kinds(&r);
        assert!(k.contains(&(Severity::Error, "duplicate-id".into(), "item:x".into())), "{k:#?}");
        assert!(k.contains(&(Severity::Error, "unknown-item".into(), "recipe:r".into())));
        assert!(k.contains(&(Severity::Error, "recipe".into(), "recipe:r".into())));
        assert!(k.contains(&(Severity::Error, "price".into(), "vendor:v".into())));
    }
}
