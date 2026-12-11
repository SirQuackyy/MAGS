# Inventory, crafting & loot

Design items, recipes, loot tables and vendors in `Design/items/*.toml` (format:
`docs/items.md`), check them in the studio's **Items** tab (crafting loops, unobtainable
items, arbitrage, loot simulation) and press **Build in Unity** (agents: `items_build`). That
creates `ItemDefinition`, `RecipeDefinition` and `LootTable` assets under
`Assets/_Project/Data/Items/` and the `ItemDatabase` in its `Resources/` folder. Edit the TOML,
not the assets.

Add `Inventory`, `Equipment` and `InventoryScreen` to the player
(`system_kit_hookup kit=inventory`). I / gamepad Y opens the screen.

```csharp
inventory.TryAdd(item, 3, out int left);            // fills stacks, then empty slots, within weight
CraftingService.Craft(recipe, inventory, "anvil");  // all-or-nothing
var roller = new LootRoller(seed);                 // one per player: keeps pity counters
roller.RollInto(goblinTable, inventory);
InventoryScreen.ItemUsed += item => ApplyEffects(item);
inventory.WriteTo(saveData); equipment.WriteTo(saveData);   // SaveData.inventory
```

`LootRoller` uses the same rules and random generator as the studio's loot simulator, so the
drop rates you see in the Items tab are what players get.

String keys (`UI` table): `inventory.tab.items`, `inventory.tab.crafting`, `inventory.weight`,
`inventory.weight_free`, `inventory.weight_value`, `inventory.use`, `inventory.equip`,
`inventory.split`, `inventory.hint`, `inventory.equipped`, `inventory.craft`,
`inventory.no_recipes`, `inventory.rarity.<rarity>`, `inventory.category.<category>`,
`inventory.stat.<stat>`, `inventory.slot.<slot>`.
