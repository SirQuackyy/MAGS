# Items, crafting & loot

The **Items** tab (and the agents' `items_design`, `loot_simulate`, `items_build`,
`items_icons` tools) work on plain TOML in `Design/items/*.toml`. Any file may hold any of
the sections; they are merged (so you can split `weapons.toml`, `materials.toml`,
`loot.toml`…). Unknown keys are errors, so typos never silently do nothing.

```toml
[settings]
currency = "gold"
sell_ratio = 0.25            # vendors buy at value × ratio (for the categories they buy)
carry_capacity = 60.0        # optional inventory weight limit
start = [{ item = "health_potion", count = 2 }]
rarities = ["common", "uncommon", "rare", "epic", "legendary"]   # this is the default

[[items]]
id = "iron_sword"            # letters, digits, _ - . (ids are saved in save files)
name = "Iron Sword"          # default: Title Case of the id
description = "Reliable and heavy."
category = "weapon"          # default "misc"
rarity = "uncommon"          # default "common"
stack = 1                    # max stack (1 = not stackable)
weight = 3.5
value = 40                   # base price
slot = "main_hand"           # equipment slot (omit for non-equipment)
consumable = false
stats = { damage = 12 }
effects = [{ stat = "health", amount = 35, duration = 0 }, { ability = "fire_aura" }]
tags = ["starter"]
icon = "Assets/_Project/Art/Icons/Items/iron_sword.png"   # optional, see Icons

[[recipes]]
id = "forge_iron_sword"
station = "anvil"            # omit = craftable anywhere
time = 4.0                   # seconds
unlock = "smithing_1"        # flag your game checks (CraftingService.IsUnlocked)
inputs = [{ item = "iron_bar", count = 3 }, { item = "wood" }]
outputs = [{ item = "iron_sword" }]

[[loot]]
id = "goblin"
rolls = { min = 1, max = 2 } # or rolls = 1
empty_weight = 25            # weight of "nothing" per roll
entries = [
  { item = "iron_ore", weight = 30, min = 1, max = 2 },
  { table = "gems", weight = 3, rarity = "rare" },        # nested table (rarity for pity)
]
guaranteed = [{ item = "goblin_ear" }]
pity = { rarity = "rare", after = 60 }   # after 59 rolls without a rare, the next roll is rare

[[vendors]]
id = "blacksmith"
sells = [{ item = "iron_bar", price = 15 }]
buys = [{ item = "iron_ore", price = 2 }]
buys_categories = ["weapon", "material"]  # bought at value × buy_ratio (default sell_ratio)
buy_ratio = 0.3
```

## What the check finds (`items_design validate`)

| finding | severity | meaning |
|---|---|---|
| `uncraftable` | error | a recipe needs an input nothing drops, sells, crafts or gives at start |
| `duplication` | error / warning | a crafting loop turns one item into more of itself (error when every recipe in the loop has one input type; warning when other inputs might pay for it) |
| `arbitrage` | warning | buy from one vendor and sell to another for profit, or buy a recipe's inputs and sell its output for more |
| `unobtainable` | warning | an item the player can never get |
| `no-use` | info | obtainable but not equipment, consumable, crafting input, sellable or tagged |
| `table-cycle` | error | loot tables that include each other in a loop |
| `pity` | error | the pity rarity is not on any entry of the table |
| `unknown-item` / `unknown-table` / `duplicate-id` / `bad-id` | error | broken references and ids |
| `stack` / `weight` / `effects` / `rarity` / `price` / `loot` / `recipe` | error / warning | stack 0, equipment that stacks, items heavier than the carry capacity, consumables without effects, unknown rarities, zero prices, bad weights or counts |

## Loot rules (simulator = game)

`loot_simulate` and the kit's `LootRoller` share the rules and the random number generator
(xoshiro256** seeded by splitmix64), so the same seed gives the same drops:

1. every `guaranteed` stack drops once per roll of the table;
2. the number of rolls is uniform in `rolls.min..=rolls.max`;
3. each roll picks one entry by weight (`empty_weight` = nothing). With `pity`, after
   `after - 1` rolls of that table (for that player) without the rarity, the roll picks
   among that rarity only; a hit resets the counter;
4. an item entry drops `min..=max` (uniform); a table entry rolls the nested table
   (up to 8 levels deep).

The tab shows, per drop: average per kill, chance per kill, kills until the first one
(p50 / p90) and the share of players who never got one. `−` / `+` change an entry's weight
and re-simulate at once; **Save weights** writes them back into the TOML.

## Build into Unity

Install the `inventory` starter kit (Setup → Starter kits, or Install inventory kit) and
press **Build in Unity** (agents: `items_build`). The bridge creates or updates:

- `Assets/_Project/Data/Items/Items/<id>.asset` — `ItemDefinition`
- `Assets/_Project/Data/Items/Recipes/<id>.asset` — `RecipeDefinition`
- `Assets/_Project/Data/Items/Loot/<id>.asset` — `LootTable`
- `Assets/_Project/Data/Items/Resources/ItemDatabase.asset` — all of them by id
  (`ItemDatabase.Load()` finds it; saves store item ids)

Existing assets are updated in place (their GUIDs, and your scene references, stay); assets
whose entry you removed are listed as orphans and never deleted. The build refuses while
the check reports errors.

## Icons

An item's icon is its `icon` path, else any `<item id>.png` under `Assets/_Project/`
(preferring `Assets/_Project/Art/Icons/Items/`). **Draw missing icons** starts a 2D/UI agent
task that generates them with `image_generate` (style bible, transparent background) and
submits them for review; once accepted, the next build picks them up (textures are switched
to Sprite import automatically).

## Runtime (inventory kit)

```csharp
inventory.TryAdd(item, 3, out int left);            // stacks first, then empty slots, within weight
inventory.Remove(item, 2);                          // all or nothing
equipment.Equip(inventory, slotIndex);              // swaps the old item back
CraftingService.Craft(recipe, inventory, "anvil");  // all or nothing, restores on failure
var roller = new LootRoller(seed);                 // one per player (pity counters)
roller.RollInto(table, inventory);
inventory.WriteTo(save); equipment.WriteTo(save);   // into SaveData.inventory
```

`InventoryScreen` (I / gamepad Y) is the themed UI Toolkit inventory + crafting screen:
drag & drop with the mouse, select-and-place with a gamepad (A on one slot, then A on
another), tooltips with stats and Use / Equip / Split, and a Crafting tab with what is
missing per recipe.

## Common system kits

Settings menu, save slots, pause menu, main menu, photo mode and the inventory are starter
kits (Setup → Starter kits → Install, then **Add to scene**; agents: `system_kits_list`,
`unity_starter_kit_install`, `unity_system_kit_hookup`). They share the `ui-kit`: one theme
(`StarterTheme.uss`, every colour as a `--studio-*` variable), `UI` string-table labels,
gamepad navigation and the accessibility options (text size, screen shake, reduce flashing,
colour-blind mode, hold-to-toggle). Each kit's README lists its string keys and API.
