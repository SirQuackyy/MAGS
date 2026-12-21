//! Inventory, crafting & loot designer.
//!
//! The design data lives in `Design/items/*.toml` (every file may hold any of the sections
//! below; they are merged):
//!
//! ```toml
//! [settings]
//! currency = "gold"
//! sell_ratio = 0.25            # vendors buy at value × ratio (when they buy the category)
//! carry_capacity = 60.0        # optional weight limit
//! start = [{ item = "potion", count = 2 }]
//!
//! [[items]]
//! id = "iron_sword"
//! name = "Iron Sword"
//! category = "weapon"
//! rarity = "uncommon"
//! slot = "main_hand"
//! value = 40
//! weight = 3.5
//! stats = { damage = 12 }
//!
//! [[recipes]]
//! id = "forge_iron_sword"
//! station = "anvil"
//! inputs = [{ item = "iron_bar", count = 3 }]
//! outputs = [{ item = "iron_sword" }]
//!
//! [[loot]]
//! id = "goblin"
//! rolls = { min = 1, max = 2 }
//! empty_weight = 30
//! entries = [{ item = "iron_ore", weight = 50, min = 1, max = 3 }, { table = "gems", weight = 5 }]
//! pity = { rarity = "rare", after = 40 }
//!
//! [[vendors]]
//! id = "blacksmith"
//! sells = [{ item = "iron_bar", price = 15 }]
//! buys_categories = ["weapon", "material"]
//! ```
//!
//! [`validate::analyze`] finds unobtainable recipe inputs, item-duplicating crafting loops,
//! buy-craft-sell arbitrage, never-obtainable items and stack/weight mistakes; [`loot::simulate`]
//! runs seeded drop simulations (same semantics as the runtime kit's `LootRoller`);
//! [`build_plan`] is what the bridge's `items_build` turns into ScriptableObjects of the
//! `inventory` starter kit.

pub mod loot;
pub mod validate;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Folder of the design files, relative to the project root.
pub const ITEMS_DIR: &str = "Design/items";
/// Where `items_build` writes the ScriptableObjects.
pub const DATA_DIR: &str = "Assets/_Project/Data/Items";
/// Item database asset (in a Resources folder so the runtime can find it by name).
pub const DATABASE_ASSET: &str = "Assets/_Project/Data/Items/Resources/ItemDatabase.asset";
/// Conventional folder for item icons (`<item id>.png`).
pub const ICONS_DIR: &str = "Assets/_Project/Art/Icons/Items";
/// Default rarity order (low → high).
pub const DEFAULT_RARITIES: &[&str] = &["common", "uncommon", "rare", "epic", "legendary"];

/// `{ item = "wood", count = 2 }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    pub item: String,
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default = "default_currency")]
    pub currency: String,
    /// Vendors buy items of their `buys_categories` at `value × sell_ratio` (default 0.25).
    #[serde(default)]
    pub sell_ratio: Option<f64>,
    #[serde(default)]
    pub carry_capacity: Option<f64>,
    /// Items the player starts with.
    #[serde(default)]
    pub start: Vec<Stack>,
    /// Rarity names, lowest first.
    #[serde(default)]
    pub rarities: Vec<String>,
}

fn default_currency() -> String {
    "gold".into()
}

impl Default for Settings {
    fn default() -> Self {
        Self { currency: default_currency(), sell_ratio: None, carry_capacity: None, start: vec![], rarities: vec![] }
    }
}

impl Settings {
    pub fn sell_ratio(&self) -> f64 {
        self.sell_ratio.unwrap_or(0.25)
    }

    pub fn rarities(&self) -> Vec<String> {
        if self.rarities.is_empty() {
            DEFAULT_RARITIES.iter().map(|s| s.to_string()).collect()
        } else {
            self.rarities.clone()
        }
    }
}

/// What using / equipping an item does: a stat change (optionally timed) or an ability by name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    #[serde(default)]
    pub stat: Option<String>,
    #[serde(default)]
    pub amount: Option<f64>,
    /// Seconds; none = instant / permanent while equipped.
    #[serde(default)]
    pub duration: Option<f64>,
    /// An ability/effect id defined elsewhere (e.g. the ability designer's effects).
    #[serde(default)]
    pub ability: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default)]
    pub rarity: Option<String>,
    /// Max stack size (1 = not stackable).
    #[serde(default = "one")]
    pub stack: u32,
    #[serde(default)]
    pub weight: f64,
    /// Project path of the icon (a Sprite); empty = `ICONS_DIR/<id>.png` or any `<id>.png`.
    #[serde(default)]
    pub icon: Option<String>,
    /// Base price in `settings.currency`.
    #[serde(default)]
    pub value: Option<f64>,
    /// Equipment slot (`head`, `main_hand`, …).
    #[serde(default)]
    pub slot: Option<String>,
    #[serde(default)]
    pub consumable: bool,
    #[serde(default)]
    pub stats: BTreeMap<String, f64>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_category() -> String {
    "misc".into()
}

impl Item {
    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| title_case(&self.id))
    }

    pub fn rarity(&self) -> &str {
        self.rarity.as_deref().unwrap_or("common")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub inputs: Vec<Stack>,
    #[serde(default)]
    pub outputs: Vec<Stack>,
    /// Crafting station id (`anvil`, `campfire`); none = anywhere.
    #[serde(default)]
    pub station: Option<String>,
    /// Seconds to craft.
    #[serde(default)]
    pub time: Option<f64>,
    /// Flag/quest/unlock id the game checks before showing the recipe.
    #[serde(default)]
    pub unlock: Option<String>,
}

/// Rolls per kill/chest: a number or `{ min, max }` (inclusive).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Rolls {
    Fixed(u32),
    Range { min: u32, max: u32 },
}

impl Default for Rolls {
    fn default() -> Self {
        Rolls::Fixed(1)
    }
}

impl Rolls {
    pub fn bounds(&self) -> (u32, u32) {
        match *self {
            Rolls::Fixed(n) => (n, n),
            Rolls::Range { min, max } => (min, max),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LootEntry {
    /// Drop this item…
    #[serde(default)]
    pub item: Option<String>,
    /// …or roll this nested table.
    #[serde(default)]
    pub table: Option<String>,
    pub weight: f64,
    #[serde(default = "one")]
    pub min: u32,
    #[serde(default)]
    pub max: Option<u32>,
    /// Overrides the item's rarity for pity counting.
    #[serde(default)]
    pub rarity: Option<String>,
}

impl LootEntry {
    pub fn max(&self) -> u32 {
        self.max.unwrap_or(self.min)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LootTable {
    pub id: String,
    #[serde(default)]
    pub rolls: Rolls,
    /// Weight of "nothing" in each roll.
    #[serde(default)]
    pub empty_weight: f64,
    #[serde(default)]
    pub entries: Vec<LootEntry>,
    /// Always dropped (once per kill, not per roll).
    #[serde(default)]
    pub guaranteed: Vec<Stack>,
    /// Bad-luck protection, same shape as the balance models' drop tables.
    #[serde(default)]
    pub pity: Option<crate::balance::Pity>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub item: String,
    pub price: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vendor {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// What the player can buy here.
    #[serde(default)]
    pub sells: Vec<Price>,
    /// What the vendor buys at a fixed price.
    #[serde(default)]
    pub buys: Vec<Price>,
    /// Categories it buys at `value × buy_ratio`.
    #[serde(default)]
    pub buys_categories: Vec<String>,
    #[serde(default)]
    pub buy_ratio: Option<f64>,
}

/// One `Design/items/*.toml` file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemsFile {
    #[serde(default)]
    pub settings: Option<Settings>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub recipes: Vec<Recipe>,
    #[serde(default)]
    pub loot: Vec<LootTable>,
    #[serde(default)]
    pub vendors: Vec<Vendor>,
}

impl ItemsFile {
    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).context("not a valid items file (see docs/items.md for the format)")
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
}

/// All design files merged. `origin` maps `item:<id>`, `recipe:<id>`, `table:<id>`,
/// `vendor:<id>` to the project-relative file that defines it (first definition wins for
/// lookups; duplicates are findings).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemsDb {
    pub settings: Settings,
    pub items: Vec<Item>,
    pub recipes: Vec<Recipe>,
    pub loot: Vec<LootTable>,
    pub vendors: Vec<Vendor>,
    pub origin: BTreeMap<String, String>,
    /// `(file, count)` of `[settings]` sections (more than one is a finding).
    pub settings_files: Vec<String>,
    pub files: Vec<String>,
}

impl ItemsDb {
    /// Merge parsed files (`(project-relative path, file)`), in the given order.
    pub fn merge(files: Vec<(String, ItemsFile)>) -> Self {
        let mut db = ItemsDb::default();
        for (rel, f) in files {
            db.files.push(rel.clone());
            if let Some(s) = f.settings {
                if db.settings_files.is_empty() {
                    db.settings = s;
                }
                db.settings_files.push(rel.clone());
            }
            for i in f.items {
                db.origin.entry(format!("item:{}", i.id)).or_insert_with(|| rel.clone());
                db.items.push(i);
            }
            for r in f.recipes {
                db.origin.entry(format!("recipe:{}", r.id)).or_insert_with(|| rel.clone());
                db.recipes.push(r);
            }
            for t in f.loot {
                db.origin.entry(format!("table:{}", t.id)).or_insert_with(|| rel.clone());
                db.loot.push(t);
            }
            for v in f.vendors {
                db.origin.entry(format!("vendor:{}", v.id)).or_insert_with(|| rel.clone());
                db.vendors.push(v);
            }
        }
        db
    }

    /// Parse `(path, text)` pairs; a file that does not parse is an error naming the file.
    pub fn parse_files(files: &[(String, String)]) -> Result<Self> {
        let mut parsed = vec![];
        for (rel, text) in files {
            parsed.push((rel.clone(), ItemsFile::parse(text).with_context(|| rel.clone())?));
        }
        Ok(Self::merge(parsed))
    }

    /// Load every `Design/items/*.toml`. `Ok(None)` when there are none.
    pub fn load(project: &Path) -> Result<Option<Self>> {
        let files = design_files(project);
        if files.is_empty() {
            return Ok(None);
        }
        let mut texts = vec![];
        for p in files {
            let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
            texts.push((rel_path(project, &p), text));
        }
        Ok(Some(Self::parse_files(&texts)?))
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn table(&self, id: &str) -> Option<&LootTable> {
        self.loot.iter().find(|t| t.id == id)
    }

    pub fn recipe(&self, id: &str) -> Option<&Recipe> {
        self.recipes.iter().find(|r| r.id == id)
    }

    /// Short counts for summaries.
    pub fn counts(&self) -> serde_json::Value {
        serde_json::json!({
            "items": self.items.len(),
            "recipes": self.recipes.len(),
            "lootTables": self.loot.len(),
            "vendors": self.vendors.len(),
            "files": self.files,
        })
    }
}

fn rel_path(project: &Path, p: &Path) -> String {
    p.strip_prefix(project).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// `Design/items/*.toml`, sorted.
pub fn design_files(project: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(project.join(ITEMS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")))
        .collect();
    v.sort();
    v
}

/// A design file name for agents / the UI: `name` → `Design/items/<name>.toml`.
pub fn file_rel(name: &str) -> Result<String> {
    let n = name.trim().trim_end_matches(".toml");
    let n = n.strip_prefix(&format!("{ITEMS_DIR}/")).unwrap_or(n);
    if n.is_empty() || n.len() > 64 || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        bail!("item file names are letters, digits, `_` and `-` (got `{name}`)");
    }
    Ok(format!("{ITEMS_DIR}/{n}.toml"))
}

fn title_case(id: &str) -> String {
    id.split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Starter file written by "Create template" / `items_design action=template`.
pub const TEMPLATE: &str = r#"# Items, recipes, loot tables and vendors — see docs/items.md.
# The studio checks this data (Items tab / items_design validate) and builds it into
# ScriptableObjects for the `inventory` starter kit (Build in Unity / items_build).

[settings]
currency = "gold"
sell_ratio = 0.25
carry_capacity = 60.0
start = [{ item = "health_potion", count = 2 }]

[[items]]
id = "wood"
category = "material"
stack = 50
weight = 0.5
value = 1

[[items]]
id = "iron_ore"
category = "material"
stack = 50
weight = 1.0
value = 3

[[items]]
id = "iron_bar"
category = "material"
stack = 20
weight = 1.0
value = 12

[[items]]
id = "ruby"
category = "gem"
rarity = "rare"
stack = 10
weight = 0.1
value = 80

[[items]]
id = "iron_sword"
name = "Iron Sword"
description = "Reliable and heavy."
category = "weapon"
rarity = "uncommon"
slot = "main_hand"
weight = 3.5
value = 40
stats = { damage = 12 }

[[items]]
id = "health_potion"
name = "Health Potion"
category = "consumable"
stack = 10
weight = 0.2
value = 10
consumable = true
effects = [{ stat = "health", amount = 35 }]

[[recipes]]
id = "smelt_iron"
station = "furnace"
time = 2.0
inputs = [{ item = "iron_ore", count = 2 }, { item = "wood", count = 1 }]
outputs = [{ item = "iron_bar" }]

[[recipes]]
id = "forge_iron_sword"
station = "anvil"
time = 4.0
inputs = [{ item = "iron_bar", count = 3 }, { item = "wood", count = 1 }]
outputs = [{ item = "iron_sword" }]

[[loot]]
id = "goblin"
rolls = { min = 1, max = 2 }
empty_weight = 25
entries = [
  { item = "wood", weight = 40, min = 1, max = 3 },
  { item = "iron_ore", weight = 30, min = 1, max = 2 },
  { item = "health_potion", weight = 10 },
  { table = "gems", weight = 3, rarity = "rare" },
]
pity = { rarity = "rare", after = 60 }

[[loot]]
id = "gems"
entries = [{ item = "ruby", weight = 1 }]

[[vendors]]
id = "blacksmith"
sells = [{ item = "iron_bar", price = 15 }, { item = "health_potion", price = 12 }]
buys_categories = ["weapon", "material", "gem"]
"#;

/// Write `Design/items/items.toml` from [`TEMPLATE`] unless a design file already exists.
/// Returns whether it was written.
pub fn create_template(project: &Path) -> Result<bool> {
    if !design_files(project).is_empty() {
        return Ok(false);
    }
    let dir = project.join(ITEMS_DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("items.toml"), TEMPLATE)?;
    Ok(true)
}

/// Kind of entry for [`upsert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Item,
    Recipe,
    Loot,
    Vendor,
}

impl EntryKind {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "item" | "items" => Self::Item,
            "recipe" | "recipes" => Self::Recipe,
            "loot" | "table" | "loot_table" => Self::Loot,
            "vendor" | "vendors" => Self::Vendor,
            other => bail!("unknown entry kind `{other}` (item, recipe, loot, vendor)"),
        })
    }
}

/// Insert or replace (by id) one entry in a design file's text; returns the new TOML.
/// `entry` is the JSON form of [`Item`] / [`Recipe`] / [`LootTable`] / [`Vendor`].
pub fn upsert(file_text: Option<&str>, kind: EntryKind, entry: &serde_json::Value) -> Result<String> {
    let mut f = match file_text {
        Some(t) if !t.trim().is_empty() => ItemsFile::parse(t)?,
        _ => ItemsFile::default(),
    };
    fn put<T: Clone>(v: &mut Vec<T>, x: T, id: impl Fn(&T) -> &str) {
        let key = id(&x).to_owned();
        match v.iter_mut().find(|e| id(e) == key) {
            Some(e) => *e = x,
            None => v.push(x),
        }
    }
    match kind {
        EntryKind::Item => put(&mut f.items, serde_json::from_value::<Item>(entry.clone()).context("item")?, |x| &x.id),
        EntryKind::Recipe => put(&mut f.recipes, serde_json::from_value::<Recipe>(entry.clone()).context("recipe")?, |x| &x.id),
        EntryKind::Loot => put(&mut f.loot, serde_json::from_value::<LootTable>(entry.clone()).context("loot table")?, |x| &x.id),
        EntryKind::Vendor => put(&mut f.vendors, serde_json::from_value::<Vendor>(entry.clone()).context("vendor")?, |x| &x.id),
    }
    f.to_toml()
}

/// Apply reviewed loot weights only if the table still matches the designer's preview.
pub fn save_loot_weights(
    project: &Path,
    file: &str,
    expected: &LootTable,
    weights: &BTreeMap<usize, f64>,
) -> Result<()> {
    use anyhow::ensure;
    use std::io::Write;

    ensure!(!weights.is_empty(), "No loot weights have changed");
    let (path, relative) = crate::guard::resolve_in_root(project, file)?;
    let design_dir = crate::guard::dunce_canonical(project).join(ITEMS_DIR);
    ensure!(
        relative == file
            && path.parent() == Some(design_dir.as_path())
            && path.symlink_metadata()?.is_file()
            && crate::guard::normalize_canonical_path(path.canonicalize()?) == path,
        "Loot table must live in a regular Design/items file"
    );

    let verify_table = || -> Result<()> {
        let current = ItemsDb::load(project)?.context("The item design no longer exists")?;
        let mut matches = current.loot.iter().filter(|table| table.id == expected.id);
        ensure!(
            matches.next() == Some(expected)
                && matches.next().is_none()
                && current.origin.get(&format!("table:{}", expected.id)).map(String::as_str) == Some(file),
            "The loot table changed or moved. Discard the draft and re-check the design before editing."
        );
        Ok(())
    };

    let before = std::fs::read_to_string(&path)?;
    verify_table()?;
    let after = edit_loot_weight_fields(&before, expected, weights)?;
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Missing design folder")?)?;
    temp.as_file().set_permissions(path.metadata()?.permissions())?;
    temp.write_all(after.as_bytes())?;
    temp.as_file().sync_all()?;
    verify_table()?;
    ensure!(
        path.symlink_metadata()?.is_file()
            && crate::guard::normalize_canonical_path(path.canonicalize()?) == path
            && std::fs::read_to_string(&path)? == before,
        "The design file changed while saving. Retry after re-checking the design."
    );
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Patch the numeric tokens in place, preserving comments and unrelated presentation.
fn edit_loot_weight_fields(
    source: &str,
    expected: &LootTable,
    weights: &BTreeMap<usize, f64>,
) -> Result<String> {
    use anyhow::ensure;
    use toml::Spanned;

    #[derive(Deserialize)]
    struct WeightEntry {
        weight: Spanned<f64>,
    }
    #[derive(Deserialize)]
    struct WeightTable {
        id: String,
        #[serde(default)]
        entries: Vec<WeightEntry>,
    }
    #[derive(Deserialize)]
    struct WeightFile {
        loot: Vec<WeightTable>,
    }

    let source_tables = ItemsFile::parse(source)?.loot;
    let mut exact_tables = source_tables.iter().filter(|table| table.id == expected.id);
    ensure!(
        exact_tables.next() == Some(expected) && exact_tables.next().is_none(),
        "The reviewed loot table changed."
    );
    let parsed: WeightFile = toml::from_str(source)?;
    let table = parsed.loot.iter().find(|t| t.id == expected.id).context("Loot table no longer exists")?;
    let mut edits = Vec::with_capacity(weights.len());
    for (&index, &weight) in weights {
        ensure!(weight.is_finite() && weight >= 0., "Loot weights must be finite and nonnegative");
        let span = table.entries.get(index).context("Loot entry no longer exists")?.weight.span();
        ensure!(
            !span.is_empty() && source.get(span.clone()).is_some(),
            "The loot weight could not be located in the design file."
        );
        edits.push((span, weight.to_string()));
    }
    edits.sort_unstable_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut after = source.to_owned();
    for (span, value) in edits {
        after.replace_range(span, &value);
    }
    Ok(after)
}

// ----------------------------------------------------------------------------- icons

/// Icon state of one item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconStatus {
    pub item: String,
    pub name: String,
    /// Resolved project path when an icon exists.
    pub path: Option<String>,
    /// `icon` is set but the file is missing.
    pub broken: bool,
}

/// Every `.png` under `Assets/_Project/` by lower-case file stem (bounded walk).
fn png_index(project: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![project.join("Assets/_Project")];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 50_000 {
                return out;
            }
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) {
                if let Some(stem) = p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()) {
                    let rel = rel_path(project, &p);
                    // prefer the conventional icon folder, then anything with "icon" in the path
                    let better = |old: &String| {
                        let score = |r: &str| (r.starts_with(ICONS_DIR) as u8) * 2 + (r.to_ascii_lowercase().contains("icon") as u8);
                        score(&rel) > score(old)
                    };
                    match out.get(&stem) {
                        Some(old) if !better(old) => {}
                        _ => {
                            out.insert(stem, rel);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Which items have an icon (explicit `icon`, else `<id>.png` somewhere under
/// `Assets/_Project/`, preferring [`ICONS_DIR`]).
pub fn icon_status(project: &Path, db: &ItemsDb) -> Vec<IconStatus> {
    let index = png_index(project);
    db.items
        .iter()
        .map(|i| {
            let explicit = i.icon.as_deref().filter(|s| !s.trim().is_empty());
            let (path, broken) = match explicit {
                Some(p) if project.join(p).is_file() => (Some(p.to_owned()), false),
                Some(_) => (index.get(&i.id.to_ascii_lowercase()).cloned(), true),
                None => (index.get(&i.id.to_ascii_lowercase()).cloned(), false),
            };
            IconStatus { item: i.id.clone(), name: i.display_name(), path, broken }
        })
        .collect()
}

/// Prompt for the 2D/UI agent to draw the missing icons with `image_generate`.
pub fn icon_task_prompt(db: &ItemsDb, icons: &[IconStatus]) -> Option<String> {
    let missing: Vec<&IconStatus> = icons.iter().filter(|s| s.path.is_none()).collect();
    if missing.is_empty() {
        return None;
    }
    let mut s = format!(
        "Draw inventory icons for the items below.\n\n\
         - Use image_generate (purpose: icon, styleBible: true, transparentBackground: true) — one icon per item, readable at 64x64, same framing and lighting for every icon.\n\
         - Name each file exactly `<item id>.png`. Submit them for review as usual; once accepted, move them to {ICONS_DIR}/ (the studio finds icons by item id).\n\
         - Keep each prompt to the item's look; the rarity can tint the background glow (common grey, uncommon green, rare blue, epic purple, legendary orange).\n\
         - Budget: at most {} images in this task.\n\nItems without an icon:\n",
        missing.len().min(40)
    );
    for m in missing.iter().take(40) {
        let item = db.item(&m.item);
        let (cat, rar, desc) = item.map(|i| (i.category.clone(), i.rarity().to_owned(), i.description.clone())).unwrap_or_default();
        s.push_str(&format!("- {} — \"{}\" ({cat}, {rar}){}\n", m.item, m.name, if desc.is_empty() { String::new() } else { format!(": {desc}") }));
    }
    if missing.len() > 40 {
        s.push_str(&format!("…and {} more — run the icon task again after these are done.\n", missing.len() - 40));
    }
    Some(s)
}

/// One-task 2D/UI blueprint for the icon job (Quick-Edit fast path; images still go through
/// the Tier-2 review).
pub fn icon_blueprint(prompt: &str, count: usize) -> crate::blueprint::FeatureBlueprint {
    use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, QUICK_EDIT_TASK};
    let count = count.min(40);
    FeatureBlueprint {
        title: format!("Item icons ({count})"),
        summary: prompt.to_owned(),
        activated_agents: vec![crate::Role::UiDesign2d],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(),
            id: QUICK_EDIT_TASK.into(),
            role: crate::Role::UiDesign2d,
            title: format!("Draw {count} item icon(s)"),
            detail: prompt.to_owned(),
            deps: vec![],
            produces_assets: vec![],
            consumes_assets: vec![],
            persona: None,
        }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 0, models: 0, animations: 0, ui_screens: count as u32, sfx: 0 },
        critique: vec![],
        constraints: vec!["Icons only (<item id>.png): no code or scene changes".into()],
        alternatives: vec![],
        gdd_sections: vec![],
    }
}

// ----------------------------------------------------------------------------- build plan

/// Asset path of an item / recipe / table ScriptableObject.
pub fn asset_path(kind: &str, id: &str) -> String {
    let folder = match kind {
        "item" => "Items",
        "recipe" => "Recipes",
        _ => "Loot",
    };
    format!("{DATA_DIR}/{folder}/{id}.asset")
}

/// What the bridge's `items_build` creates/updates (ScriptableObjects of the `inventory`
/// kit: `ItemDefinition`, `RecipeDefinition`, `LootTable`, `ItemDatabase`).
pub fn build_plan(project: &Path, db: &ItemsDb) -> serde_json::Value {
    use serde_json::json;
    let icons: BTreeMap<String, Option<String>> = icon_status(project, db).into_iter().map(|s| (s.item, s.path)).collect();
    let mut seen = std::collections::BTreeSet::new();
    let items: Vec<_> = db
        .items
        .iter()
        .filter(|i| seen.insert(format!("i:{}", i.id)))
        .map(|i| {
            json!({
                "id": i.id,
                "name": i.display_name(),
                "description": i.description,
                "category": i.category,
                "rarity": i.rarity(),
                "maxStack": i.stack.max(1),
                "weight": i.weight,
                "value": i.value.unwrap_or(0.0),
                "slot": i.slot.clone().unwrap_or_default(),
                "consumable": i.consumable,
                "stats": i.stats.iter().map(|(k, v)| json!({"stat": k, "value": v})).collect::<Vec<_>>(),
                "effects": i.effects.iter().map(|e| json!({
                    "stat": e.stat.clone().unwrap_or_default(),
                    "amount": e.amount.unwrap_or(0.0),
                    "duration": e.duration.unwrap_or(0.0),
                    "ability": e.ability.clone().unwrap_or_default(),
                })).collect::<Vec<_>>(),
                "tags": i.tags,
                "icon": icons.get(&i.id).cloned().flatten(),
                "asset": asset_path("item", &i.id),
            })
        })
        .collect();
    let stacks = |v: &[Stack]| v.iter().map(|s| json!({"item": s.item, "count": s.count})).collect::<Vec<_>>();
    let recipes: Vec<_> = db
        .recipes
        .iter()
        .filter(|r| seen.insert(format!("r:{}", r.id)))
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name.clone().unwrap_or_else(|| title_case(&r.id)),
                "inputs": stacks(&r.inputs),
                "outputs": stacks(&r.outputs),
                "station": r.station.clone().unwrap_or_default(),
                "seconds": r.time.unwrap_or(0.0),
                "unlock": r.unlock.clone().unwrap_or_default(),
                "asset": asset_path("recipe", &r.id),
            })
        })
        .collect();
    let tables: Vec<_> = db
        .loot
        .iter()
        .filter(|t| seen.insert(format!("t:{}", t.id)))
        .map(|t| {
            let (lo, hi) = t.rolls.bounds();
            json!({
                "id": t.id,
                "rollsMin": lo,
                "rollsMax": hi.max(lo),
                "emptyWeight": t.empty_weight,
                "entries": t.entries.iter().map(|e| json!({
                    "item": e.item.clone().unwrap_or_default(),
                    "table": e.table.clone().unwrap_or_default(),
                    "weight": e.weight,
                    "min": e.min,
                    "max": e.max().max(e.min),
                    "rarity": e.rarity.clone().or_else(|| e.item.as_deref().and_then(|i| db.item(i)).map(|i| i.rarity().to_owned())).unwrap_or_default(),
                })).collect::<Vec<_>>(),
                "guaranteed": stacks(&t.guaranteed),
                "pityRarity": t.pity.as_ref().map(|p| p.rarity.clone()).unwrap_or_default(),
                "pityAfter": t.pity.as_ref().map(|p| p.after).unwrap_or(0),
                "asset": asset_path("table", &t.id),
            })
        })
        .collect();
    json!({
        "version": 1,
        "folder": DATA_DIR,
        "database": DATABASE_ASSET,
        "currency": db.settings.currency,
        "items": items,
        "recipes": recipes,
        "tables": tables,
    })
}

/// Every asset path the build writes (for the post-turn sweep / merge gate bookkeeping).
pub fn plan_paths(plan: &serde_json::Value) -> Vec<String> {
    let mut v: Vec<String> = ["items", "recipes", "tables"]
        .iter()
        .flat_map(|k| plan[*k].as_array().cloned().unwrap_or_default())
        .filter_map(|x| x["asset"].as_str().map(str::to_owned))
        .collect();
    v.push(DATABASE_ASSET.to_owned());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_and_merges() {
        let db = ItemsDb::parse_files(&[("Design/items/items.toml".into(), TEMPLATE.into())]).unwrap();
        assert_eq!(db.items.len(), 6);
        assert_eq!(db.recipes.len(), 2);
        assert_eq!(db.loot.len(), 2);
        assert_eq!(db.vendors.len(), 1);
        assert_eq!(db.settings.carry_capacity, Some(60.0));
        assert_eq!(db.origin["item:wood"], "Design/items/items.toml");
        assert_eq!(db.table("goblin").unwrap().rolls.bounds(), (1, 2));
        assert_eq!(db.item("iron_sword").unwrap().display_name(), "Iron Sword");
        assert_eq!(db.item("iron_bar").unwrap().display_name(), "Iron Bar");
    }

    #[test]
    fn loot_save_refuses_stale_or_ambiguous_tables_and_preserves_other_entries() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        create_template(root).unwrap();
        let file = "Design/items/items.toml";
        let path = root.join(file);
        let db = ItemsDb::load(root).unwrap().unwrap();
        let expected = db.loot.first().unwrap();
        let weights = BTreeMap::from([(0, 13.)]);
        let before = std::fs::read_to_string(&path).unwrap();

        let mut reordered = expected.clone();
        reordered.entries.reverse();
        let stale = upsert(Some(&before), EntryKind::Loot, &serde_json::to_value(reordered).unwrap()).unwrap();
        std::fs::write(&path, &stale).unwrap();
        assert!(save_loot_weights(root, file, expected, &weights).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), stale);

        std::fs::write(&path, &before).unwrap();
        let duplicate = root.join("Design/items/duplicate.toml");
        std::fs::write(&duplicate, &before).unwrap();
        assert!(save_loot_weights(root, file, expected, &weights).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        std::fs::remove_file(duplicate).unwrap();

        assert!(save_loot_weights(root, file, expected, &BTreeMap::from([(0, f64::NAN)])).is_err());
        save_loot_weights(root, file, expected, &weights).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(after, before.replacen("weight = 40, min = 1", "weight = 13, min = 1", 1));
        let saved = ItemsDb::load(root).unwrap().unwrap();
        let mut edited = expected.clone();
        edited.entries[0].weight = 13.;
        assert_eq!(saved.table(&expected.id), Some(&edited));
        assert_eq!(saved.items, db.items);
        assert_eq!(saved.recipes, db.recipes);
        assert_eq!(saved.vendors, db.vendors);
        assert!(save_loot_weights(root, file, expected, &weights).is_err());
    }

    #[test]
    fn weight_patch_preserves_dotted_and_array_of_tables_entries() {
        let source = r#"[[loot]]
id = "seed"
[[loot.entries]]
item = "wood"
weight = 1e0 # first weight
[[loot.entries]]
item = "ore"
weight = 2
[[loot]]
id = "other"
entries = [{ item = "wood", weight = 1 }]
"#;
        let db = ItemsFile::parse(source).unwrap();
        let weights = BTreeMap::from([(0, 0.25), (1, 123.)]);
        let expected = source.replace("weight = 1e0", "weight = 0.25").replace("weight = 2", "weight = 123");
        assert_eq!(edit_loot_weight_fields(source, &db.loot[0], &weights).unwrap(), expected);
    }

    #[test]
    fn files_merge_and_unknown_keys_are_rejected() {
        let a = "[[items]]\nid = \"a\"\n";
        let b = "[settings]\ncurrency = \"coins\"\n[[items]]\nid = \"b\"\nstack = 5\n";
        let db = ItemsDb::parse_files(&[("Design/items/a.toml".into(), a.into()), ("Design/items/b.toml".into(), b.into())]).unwrap();
        assert_eq!(db.items.len(), 2);
        assert_eq!(db.settings.currency, "coins");
        assert_eq!(db.origin["item:b"], "Design/items/b.toml");
        let err = ItemsDb::parse_files(&[("Design/items/c.toml".into(), "[[items]]\nid = \"x\"\nstak = 3\n".into())]).unwrap_err();
        assert!(format!("{err:#}").contains("c.toml"), "{err:#}");
    }

    #[test]
    fn upsert_inserts_and_replaces() {
        let t = upsert(None, EntryKind::Item, &serde_json::json!({"id": "gem", "stack": 5})).unwrap();
        let t = upsert(Some(&t), EntryKind::Item, &serde_json::json!({"id": "gem", "stack": 9, "value": 3.0})).unwrap();
        let t = upsert(Some(&t), EntryKind::Loot, &serde_json::json!({"id": "chest", "entries": [{"item": "gem", "weight": 1.0}]})).unwrap();
        let f = ItemsFile::parse(&t).unwrap();
        assert_eq!(f.items.len(), 1);
        assert_eq!(f.items[0].stack, 9);
        assert_eq!(f.loot[0].entries[0].item.as_deref(), Some("gem"));
        assert!(upsert(None, EntryKind::Item, &serde_json::json!({"name": "no id"})).is_err());
        assert!(EntryKind::parse("weapon").is_err());
    }

    #[test]
    fn file_names_are_checked() {
        assert_eq!(file_rel("weapons").unwrap(), "Design/items/weapons.toml");
        assert_eq!(file_rel("Design/items/loot.toml").unwrap(), "Design/items/loot.toml");
        assert!(file_rel("../x").is_err());
        assert!(file_rel("").is_err());
    }

    #[test]
    fn icons_resolve_by_id_and_plan_lists_assets() {
        let d = tempfile::tempdir().unwrap();
        create_template(d.path()).unwrap();
        assert!(!create_template(d.path()).unwrap(), "never overwrites");
        std::fs::create_dir_all(d.path().join(ICONS_DIR)).unwrap();
        std::fs::write(d.path().join(ICONS_DIR).join("wood.png"), b"png").unwrap();
        std::fs::create_dir_all(d.path().join("Assets/_Project/UI/idea-1/icons")).unwrap();
        std::fs::write(d.path().join("Assets/_Project/UI/idea-1/icons/Ruby.png"), b"png").unwrap();
        let db = ItemsDb::load(d.path()).unwrap().unwrap();
        let icons = icon_status(d.path(), &db);
        let get = |id: &str| icons.iter().find(|s| s.item == id).unwrap().clone();
        assert_eq!(get("wood").path.as_deref(), Some("Assets/_Project/Art/Icons/Items/wood.png"));
        assert_eq!(get("ruby").path.as_deref(), Some("Assets/_Project/UI/idea-1/icons/Ruby.png"));
        assert!(get("iron_bar").path.is_none());
        let prompt = icon_task_prompt(&db, &icons).unwrap();
        assert!(prompt.contains("iron_bar") && !prompt.contains("- wood "), "{prompt}");
        let bp = icon_blueprint(&prompt, 4);
        assert_eq!(bp.tasks[0].role, crate::Role::UiDesign2d);

        let plan = build_plan(d.path(), &db);
        assert_eq!(plan["items"].as_array().unwrap().len(), 6);
        let wood = plan["items"].as_array().unwrap().iter().find(|i| i["id"] == "wood").unwrap();
        assert_eq!(wood["icon"], "Assets/_Project/Art/Icons/Items/wood.png");
        assert_eq!(wood["asset"], "Assets/_Project/Data/Items/Items/wood.asset");
        let goblin = plan["tables"].as_array().unwrap().iter().find(|t| t["id"] == "goblin").unwrap();
        assert_eq!(goblin["rollsMax"], 2);
        assert_eq!(goblin["pityRarity"], "rare");
        assert_eq!(goblin["entries"][3]["table"], "gems");
        assert_eq!(goblin["entries"][0]["rarity"], "common", "entry rarity defaults to the item's");
        let paths = plan_paths(&plan);
        assert!(paths.contains(&DATABASE_ASSET.to_owned()));
        assert_eq!(paths.len(), 6 + 2 + 2 + 1);
    }
}
