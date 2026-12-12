//! Seeded loot simulation with the same semantics as the `inventory` starter kit's
//! `LootRoller` (C#), so the numbers in the Items tab are what the game will do:
//!
//! 1. every `guaranteed` stack drops once per roll of the table;
//! 2. the number of rolls is uniform in `rolls.min..=rolls.max`;
//! 3. each roll picks one entry by weight, with `empty_weight` meaning "nothing";
//!    when the table has `pity { rarity, after }` and the previous `after - 1` rolls of this
//!    table (for this player) had no entry of that rarity, the roll picks among the entries of
//!    that rarity only; a hit of the rarity resets the counter;
//! 4. an item entry drops `min..=max` (uniform); a table entry rolls the nested table
//!    (depth ≤ [`MAX_DEPTH`]).

use super::validate::entry_rarity;
use super::ItemsDb;
use crate::balance::{Percentiles, Rng};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_DEPTH: usize = 8;
/// players × kills cap (keeps a run well under a second).
pub const MAX_ROLLS: u64 = 2_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LootOptions {
    pub table: String,
    /// Kills / chest openings per simulated player.
    pub kills: u32,
    pub players: u32,
    pub seed: u64,
}

impl LootOptions {
    pub fn new(table: &str) -> Self {
        Self { table: table.to_owned(), kills: 100, players: 500, seed: 1 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ItemDrop {
    pub item: String,
    pub rarity: String,
    /// Average count per kill.
    pub per_kill: f64,
    /// Share of kills that dropped at least one (0..1).
    pub chance_per_kill: f64,
    /// Kills until the first one (players who got it).
    pub kills_to_first: Percentiles,
    /// Share of players who never got one in `kills` kills (0..1).
    pub never: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LootReport {
    pub table: String,
    pub kills: u32,
    pub players: u32,
    pub seed: u64,
    pub items: Vec<ItemDrop>,
    /// Share of dropped stacks per rarity (0..1).
    pub rarities: BTreeMap<String, f64>,
    /// Share of kills that dropped nothing (0..1).
    pub empty_kills: f64,
    /// Pity guarantees triggered per player (mean).
    pub pity_per_player: f64,
    /// Average vendor value dropped per kill (items with a `value`).
    pub value_per_kill: f64,
    pub notes: Vec<String>,
}

#[derive(Default)]
struct PlayerState {
    /// Rolls since the last hit of the table's pity rarity, per table.
    pity: BTreeMap<String, u32>,
    pity_hits: u32,
}

/// Roll `table` once into `out` (item → count). Returns whether pity forced a pick.
fn roll(db: &ItemsDb, table: &str, rng: &mut Rng, st: &mut PlayerState, depth: usize, out: &mut BTreeMap<String, u32>, rarity_out: &mut BTreeMap<String, u32>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Some(t) = db.table(table) else { return };
    for g in &t.guaranteed {
        *out.entry(g.item.clone()).or_default() += g.count;
        let r = db.item(&g.item).map(|i| i.rarity().to_owned()).unwrap_or_default();
        *rarity_out.entry(r).or_default() += 1;
    }
    let (lo, hi) = t.rolls.bounds();
    let hi = hi.max(lo);
    let n = lo + (rng.f64() * (hi - lo + 1) as f64).floor().min((hi - lo) as f64) as u32;
    let rarities: Vec<Option<String>> = t.entries.iter().map(|e| entry_rarity(db, e)).collect();
    for _ in 0..n {
        let forced = match &t.pity {
            Some(p) if p.after > 0 => {
                let since = *st.pity.get(&t.id).unwrap_or(&0);
                since + 1 >= p.after && rarities.iter().any(|r| r.as_deref() == Some(p.rarity.as_str()))
            }
            _ => false,
        };
        // weighted pick
        let candidates: Vec<usize> = (0..t.entries.len())
            .filter(|&i| t.entries[i].weight > 0.0 && (!forced || rarities[i].as_deref() == t.pity.as_ref().map(|p| p.rarity.as_str())))
            .collect();
        let total: f64 = candidates.iter().map(|&i| t.entries[i].weight).sum::<f64>() + if forced { 0.0 } else { t.empty_weight.max(0.0) };
        let mut pick = None;
        if total > 0.0 {
            let mut x = rng.f64() * total;
            for &i in &candidates {
                x -= t.entries[i].weight;
                if x < 0.0 {
                    pick = Some(i);
                    break;
                }
            }
        }
        if forced {
            st.pity_hits += 1;
        }
        let hit_rarity = pick.and_then(|i| rarities[i].clone());
        if let Some(p) = &t.pity {
            let c = st.pity.entry(t.id.clone()).or_default();
            if hit_rarity.as_deref() == Some(p.rarity.as_str()) {
                *c = 0;
            } else {
                *c += 1;
            }
        }
        let Some(i) = pick else { continue };
        let e = &t.entries[i];
        if let Some(item) = &e.item {
            let (mn, mx) = (e.min.max(1), e.max().max(e.min.max(1)));
            let count = mn + (rng.f64() * (mx - mn + 1) as f64).floor().min((mx - mn) as f64) as u32;
            *out.entry(item.clone()).or_default() += count;
            *rarity_out.entry(hit_rarity.unwrap_or_default()).or_default() += 1;
        } else if let Some(nested) = &e.table {
            roll(db, nested, rng, st, depth + 1, out, rarity_out);
        }
    }
}

/// Roll one table once with a fresh player (for previews/tests).
pub fn roll_once(db: &ItemsDb, table: &str, seed: u64) -> BTreeMap<String, u32> {
    let mut rng = Rng::new(seed);
    let mut out = BTreeMap::new();
    roll(db, table, &mut rng, &mut PlayerState::default(), 0, &mut out, &mut BTreeMap::new());
    out
}

pub fn simulate(db: &ItemsDb, opts: &LootOptions) -> Result<LootReport> {
    if db.table(&opts.table).is_none() {
        bail!("unknown loot table `{}` (known: {})", opts.table, db.loot.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(", "));
    }
    let kills = opts.kills.clamp(1, 100_000);
    let players = opts.players.clamp(1, 100_000);
    if kills as u64 * players as u64 > MAX_ROLLS {
        bail!("{} players × {} kills is too many — keep players × kills ≤ {MAX_ROLLS}", players, kills);
    }
    let mut rng = Rng::new(opts.seed);
    let mut totals: BTreeMap<String, u64> = BTreeMap::new();
    let mut kills_with: BTreeMap<String, u64> = BTreeMap::new();
    let mut first: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut rarity_hits: BTreeMap<String, u32> = BTreeMap::new();
    let mut empty = 0u64;
    let mut pity_hits = 0u64;
    for _ in 0..players {
        let mut st = PlayerState::default();
        let mut got_first: BTreeMap<String, u32> = BTreeMap::new();
        for k in 0..kills {
            let mut out = BTreeMap::new();
            roll(db, &opts.table, &mut rng, &mut st, 0, &mut out, &mut rarity_hits);
            if out.is_empty() {
                empty += 1;
            }
            for (item, c) in out {
                *totals.entry(item.clone()).or_default() += c as u64;
                *kills_with.entry(item.clone()).or_default() += 1;
                got_first.entry(item).or_insert(k + 1);
            }
        }
        for (item, k) in got_first {
            first.entry(item).or_default().push(k as f64);
        }
        pity_hits += st.pity_hits as u64;
    }
    let all = kills as f64 * players as f64;
    let mut value = 0.0;
    let mut items: Vec<ItemDrop> = totals
        .iter()
        .map(|(item, &total)| {
            if let Some(v) = db.item(item).and_then(|i| i.value) {
                value += v * total as f64;
            }
            let mut f = first.get(item).cloned().unwrap_or_default();
            let never = 1.0 - f.len() as f64 / players as f64;
            ItemDrop {
                item: item.clone(),
                rarity: db.item(item).map(|i| i.rarity().to_owned()).unwrap_or_default(),
                per_kill: round4(total as f64 / all),
                chance_per_kill: round4(*kills_with.get(item).unwrap_or(&0) as f64 / all),
                kills_to_first: Percentiles::of(&mut f),
                never: round4(never),
            }
        })
        .collect();
    items.sort_by(|a, b| b.per_kill.total_cmp(&a.per_kill).then_with(|| a.item.cmp(&b.item)));
    let rh_total: u32 = rarity_hits.values().sum();
    let rarities = rarity_hits.into_iter().filter(|(r, _)| !r.is_empty()).map(|(r, n)| (r, round4(n as f64 / rh_total.max(1) as f64))).collect();
    let mut notes = vec![];
    let reachable = super::validate::table_items(db, &opts.table);
    for i in &reachable {
        if !totals.contains_key(i) {
            notes.push(format!("`{i}` can drop but never did in {} kills — very rare or weight too low", kills as u64 * players as u64));
        }
    }
    Ok(LootReport {
        table: opts.table.clone(),
        kills,
        players,
        seed: opts.seed,
        items,
        rarities,
        empty_kills: round4(empty as f64 / all),
        pity_per_player: round4(pity_hits as f64 / players as f64),
        value_per_kill: round4(value / all),
        notes,
    })
}

fn round4(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() / 10_000.0
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ItemsDb, TEMPLATE};
    use super::*;

    fn db(text: &str) -> ItemsDb {
        ItemsDb::parse_files(&[("Design/items/t.toml".into(), text.into())]).unwrap()
    }

    #[test]
    fn deterministic_with_seed() {
        let d = db(TEMPLATE);
        let o = LootOptions { table: "goblin".into(), kills: 50, players: 200, seed: 7 };
        let a = simulate(&d, &o).unwrap();
        let b = simulate(&d, &o).unwrap();
        assert_eq!(a, b);
        let c = simulate(&d, &LootOptions { seed: 8, ..o.clone() }).unwrap();
        assert_ne!(a.items, c.items, "another seed gives other numbers");
        assert!(a.items.iter().any(|i| i.item == "ruby"), "nested table drops show up: {:?}", a.items);
        assert!(a.value_per_kill > 0.0);
    }

    #[test]
    fn weights_match_expected_rates() {
        let d = db(r#"
[[items]]
id = "a"
[[items]]
id = "b"
[[loot]]
id = "t"
empty_weight = 2
entries = [{ item = "a", weight = 1 }, { item = "b", weight = 1, min = 2, max = 4 }]
"#);
        let r = simulate(&d, &LootOptions { table: "t".into(), kills: 1000, players: 100, seed: 3 }).unwrap();
        let get = |id: &str| r.items.iter().find(|i| i.item == id).unwrap().clone();
        assert!((get("a").chance_per_kill - 0.25).abs() < 0.01, "{:?}", get("a"));
        assert!((get("b").per_kill - 0.75).abs() < 0.03, "0.25 × avg 3 = 0.75: {:?}", get("b"));
        assert!((r.empty_kills - 0.5).abs() < 0.01);
        assert!(get("a").kills_to_first.p50 <= 4.0);
    }

    #[test]
    fn pity_guarantees_the_rarity() {
        let d = db(r#"
[[items]]
id = "junk"
[[items]]
id = "gem"
rarity = "rare"
[[loot]]
id = "t"
entries = [{ item = "junk", weight = 1000 }, { item = "gem", weight = 1 }]
pity = { rarity = "rare", after = 10 }
"#);
        let r = simulate(&d, &LootOptions { table: "t".into(), kills: 30, players: 200, seed: 11 }).unwrap();
        let gem = r.items.iter().find(|i| i.item == "gem").unwrap();
        assert_eq!(gem.never, 0.0, "every player gets a gem by kill 10");
        assert!(gem.kills_to_first.p90 <= 10.0, "{:?}", gem.kills_to_first);
        assert!(r.pity_per_player >= 2.0, "30 kills → about 3 guarantees: {}", r.pity_per_player);
        // no pity → most players never see one
        let no = db(r#"
[[items]]
id = "junk"
[[items]]
id = "gem"
rarity = "rare"
[[loot]]
id = "t"
entries = [{ item = "junk", weight = 1000 }, { item = "gem", weight = 1 }]
"#);
        let r2 = simulate(&no, &LootOptions { table: "t".into(), kills: 30, players: 200, seed: 11 }).unwrap();
        let never = r2.items.iter().find(|i| i.item == "gem").map(|g| g.never).unwrap_or(1.0);
        assert!(never > 0.9, "{never}");
    }

    #[test]
    fn guaranteed_rolls_and_limits() {
        let d = db(r#"
[[items]]
id = "coin"
[[items]]
id = "key"
[[loot]]
id = "chest"
rolls = 0
guaranteed = [{ item = "key" }]
entries = [{ item = "coin", weight = 1 }]
"#);
        let r = simulate(&d, &LootOptions { table: "chest".into(), kills: 10, players: 10, seed: 1 }).unwrap();
        assert_eq!(r.items.iter().find(|i| i.item == "key").unwrap().per_kill, 1.0);
        assert!(r.items.iter().all(|i| i.item != "coin"), "0 rolls → only the guaranteed drop");
        assert!(r.notes.iter().any(|n| n.contains("coin")));
        assert_eq!(roll_once(&d, "chest", 5).get("key"), Some(&1));
        assert!(simulate(&d, &LootOptions { table: "nope".into(), ..LootOptions::new("x") }).is_err());
        assert!(simulate(&d, &LootOptions { table: "chest".into(), kills: 100_000, players: 100_000, seed: 1 }).is_err());
    }

    #[test]
    fn nested_cycles_stop_at_max_depth() {
        let d = db("[[items]]\nid = \"x\"\n[[loot]]\nid = \"a\"\nentries = [{ table = \"b\", weight = 1 }]\n[[loot]]\nid = \"b\"\nentries = [{ table = \"a\", weight = 1 }, { item = \"x\", weight = 1 }]\n");
        let r = simulate(&d, &LootOptions { table: "a".into(), kills: 20, players: 20, seed: 2 }).unwrap();
        assert!(r.items.iter().any(|i| i.item == "x"));
    }
}
