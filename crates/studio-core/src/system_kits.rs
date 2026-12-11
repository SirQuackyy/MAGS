//! Common game-systems starter kits (settings menu, photo mode, save slots, pause menu, main
//! menu, inventory) as a catalog agents and the UI can read: what each kit provides, which
//! components the bridge's `system_kit_hookup` adds to a scene, its string-table keys, and
//! whether it is installed in a project.
//!
//! The C# lives in `studio-templates/starter/<Dir>/` like every starter kit; installing is the
//! usual `install_starter_kit` (dependencies first, edited files never overwritten).

use serde::Serialize;
use std::path::Path;

/// Where the hookup puts the components.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HookupTarget {
    /// A `Systems` GameObject in the open scene (created if missing).
    Systems,
    /// The `Player`-tagged object (falls back to `Systems`).
    Player,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemKit {
    pub id: &'static str,
    pub title: &'static str,
    /// What the player gets, in plain words (for ideation / the orchestrator).
    pub provides: &'static [&'static str],
    /// Full type names `system_kit_hookup` adds (in order).
    pub components: &'static [&'static str],
    pub target: HookupTarget,
    /// Screens this kit opens, added to `Systems` when the scene has none.
    pub companions: &'static [&'static str],
    /// String table (`UI`) key prefix its labels use.
    pub string_prefix: &'static str,
    /// How gameplay code talks to it.
    pub api: &'static str,
}

/// The kits, dependencies first (`ui-kit` is shared styling + helpers).
pub const SYSTEM_KITS: &[SystemKit] = &[
    SystemKit {
        id: "ui-kit",
        title: "UI kit (theme + screen helpers)",
        provides: &[
            "StarterTheme.uss: every colour, radius, spacing and font size as a --studio-* variable on .studio-theme (recolour all menus in one place)",
            "ScreenHost: UIDocument + shared PanelSettings per screen, UI scale for the text-size setting, EventSystem for gamepad navigation",
            "UiText.Get(key, fallback): `UI` string table lookups when Unity Localization is set up",
            "UiStack: back/cancel handling between screens; AccessibilityOptions (text scale, shake scale, reduce flashing, colour-blind mode, hold-to-toggle) with a Changed event",
        ],
        components: &[],
        target: HookupTarget::Systems,
        companions: &[],
        string_prefix: "ui.",
        api: "ScreenHost.Create(gameObject, sortingOrder); UiText.Get(\"ui.back\", \"Back\"); UiStack.Push(screen); AccessibilityOptions.Changed += …",
    },
    SystemKit {
        id: "settings-menu",
        title: "Settings menu",
        provides: &[
            "Graphics: resolution, window mode, vsync, quality level, FPS cap, render scale (URP)",
            "Audio: master / music / effects / voice (core AudioManager + optional AudioMixer exposed parameters)",
            "Controls: opens the accessibility kit's RebindingScreen when it is installed",
            "Gameplay: language (Unity Localization), subtitles, camera sensitivity, invert Y",
            "Accessibility: text size, colour-blind mode hook, reduce flashing, screen-shake strength (feeds the feel kit), hold-to-toggle",
            "Saved through the core SaveSystem (slot `settings`) and applied on boot",
        ],
        components: &["Game.Starter.Settings.SettingsMenu"],
        target: HookupTarget::Systems,
        companions: &[],
        string_prefix: "settings.",
        api: "SettingsMenu.Open(); GameSettings s = SettingsStore.Current; SettingsStore.Changed += s => …; SettingsStore.Save()",
    },
    SystemKit {
        id: "save-slots-ui",
        title: "Save slots screen",
        provides: &[
            "Slot list with thumbnail, date, play time and scene; save / load / delete with confirmation",
            "Uses the core SaveService (versioned SaveData, migrations, corrupt-file recovery)",
        ],
        components: &["Game.Starter.SaveSlots.SaveSlotsScreen"],
        target: HookupTarget::Systems,
        companions: &[],
        string_prefix: "saves.",
        api: "SaveSlotsScreen.OpenForSave() / OpenForLoad(); CaptureState = () => SaveData; SlotLoaded += data => …",
    },
    SystemKit {
        id: "pause-menu",
        title: "Pause menu",
        provides: &[
            "Resume / Settings / Save / Load / Main menu / Quit with gamepad focus",
            "Pauses time (Time.timeScale) and audio (AudioListener.pause), releases the cursor",
            "Replaces the core kit's simple PauseMenu — use one of the two",
        ],
        components: &["Game.Starter.Pause.GamePauseMenu"],
        target: HookupTarget::Systems,
        companions: &["Game.Starter.Settings.SettingsMenu", "Game.Starter.SaveSlots.SaveSlotsScreen"],
        string_prefix: "pause.",
        api: "GamePauseMenu.IsPaused; GamePauseMenu.Instance.SetPaused(true)",
    },
    SystemKit {
        id: "main-menu",
        title: "Main menu",
        provides: &[
            "New game / Continue (newest save) / Load / Settings / Credits / Quit, gamepad navigable",
            "Credits from a Resources/Credits text asset (the licence audit's credits file) or your own scene",
        ],
        components: &["Game.Starter.Menus.MainMenu"],
        target: HookupTarget::Systems,
        companions: &["Game.Starter.Settings.SettingsMenu", "Game.Starter.SaveSlots.SaveSlotsScreen"],
        string_prefix: "menu.",
        api: "set firstScene in the inspector; MainMenu.NewGameRequested / ContinueRequested events",
    },
    SystemKit {
        id: "photo-mode",
        title: "Photo mode",
        provides: &[
            "Freezes time, free camera with collision and a leash to the player",
            "FOV, depth of field, exposure and colour filters (URP volume), frames, hide UI",
            "Screenshots to <persistentDataPath>/Screenshots with a timestamp; gamepad support",
        ],
        components: &["Game.Starter.Photo.PhotoMode"],
        target: HookupTarget::Systems,
        companions: &[],
        string_prefix: "photo.",
        api: "PhotoMode.ToggleMode(); PhotoMode.IsActive; PhotoMode.ScreenshotTaken += path => …",
    },
    SystemKit {
        id: "inventory",
        title: "Inventory, crafting & loot",
        provides: &[
            "ItemDefinition / RecipeDefinition / LootTable / ItemDatabase ScriptableObjects built from Design/items/*.toml (Items tab or items_build)",
            "Inventory (slots, stacking, weight, events), Equipment, CraftingService, seeded LootRoller (same rules as the studio's loot simulator)",
            "Inventory/crafting screen: icon grid, tooltips, drag & drop, gamepad select-and-place",
            "Saves into SaveData.inventory through the core save system",
        ],
        components: &["Game.Starter.Items.Inventory", "Game.Starter.Items.Equipment", "Game.Starter.Items.InventoryScreen"],
        target: HookupTarget::Player,
        companions: &[],
        string_prefix: "inventory.",
        api: "inventory.TryAdd(item, count, out int left); CraftingService.Craft(recipe, inventory); new LootRoller(seed).Roll(table)",
    },
];

pub fn system_kit(id: &str) -> Option<&'static SystemKit> {
    SYSTEM_KITS.iter().find(|k| k.id == id)
}

/// Catalog rows for agents / the UI, with install state when a project is given.
pub fn list(project: Option<&Path>) -> Vec<serde_json::Value> {
    SYSTEM_KITS
        .iter()
        .map(|k| {
            let starter = crate::unity_requests::starter_kit(k.id);
            let installed = match (project, starter) {
                (Some(p), Some(s)) => Some(p.join(s.install_dir()).is_dir()),
                _ => None,
            };
            serde_json::json!({
                "id": k.id,
                "title": k.title,
                "provides": k.provides,
                "requires": starter.map(|s| s.requires.to_vec()).unwrap_or_default(),
                "installDir": starter.map(|s| s.install_dir()),
                "hookup": if k.components.is_empty() { serde_json::Value::Null } else { serde_json::json!({"components": k.components, "companions": k.companions, "target": k.target}) },
                "stringKeyPrefix": k.string_prefix,
                "api": k.api,
                "installed": installed,
            })
        })
        .collect()
}

/// Arguments for the bridge's `system_kit_hookup` command.
pub fn hookup_args(id: &str, scene: Option<&str>) -> anyhow::Result<serde_json::Value> {
    let k = system_kit(id).ok_or_else(|| anyhow::anyhow!("`{id}` is not a system kit ({})", SYSTEM_KITS.iter().filter(|k| !k.components.is_empty()).map(|k| k.id).collect::<Vec<_>>().join(", ")))?;
    if k.components.is_empty() {
        anyhow::bail!("`{id}` has nothing to add to a scene (it is used by the other kits)");
    }
    let mut v = serde_json::json!({
        "kit": k.id,
        "components": k.components,
        "companions": k.companions,
        "target": match k.target { HookupTarget::Systems => "systems", HookupTarget::Player => "player" },
    });
    if let Some(s) = scene.filter(|s| !s.trim().is_empty()) {
        v["scene"] = serde_json::json!(s);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_system_kit_is_a_bundled_starter_kit_with_core_and_ui_kit() {
        for k in SYSTEM_KITS {
            let s = crate::unity_requests::starter_kit(k.id).unwrap_or_else(|| panic!("{} is not in STARTER_KITS", k.id));
            if k.id != "ui-kit" {
                assert!(s.requires.contains(&"ui-kit"), "{} requires ui-kit", k.id);
            }
            // every kit resolves to core first through its dependencies
            let mut order = vec![];
            fn walk(id: &str, order: &mut Vec<String>) {
                let s = crate::unity_requests::starter_kit(id).unwrap();
                for d in s.requires {
                    walk(d, order);
                }
                if !order.iter().any(|o| o == id) {
                    order.push(id.to_owned());
                }
            }
            walk(k.id, &mut order);
            assert_eq!(order.first().map(String::as_str), Some("core"), "{}: {order:?}", k.id);
            for c in k.components {
                let ns = c.rsplit_once('.').unwrap().0;
                assert!(ns.starts_with("Game.Starter."), "{c}");
                let file = format!("{}.cs", c.rsplit('.').next().unwrap());
                assert!(s.files().iter().any(|(p, _)| p.rsplit('/').next() == Some(file.as_str())), "{}: {file} missing", k.id);
            }
        }
    }

    #[test]
    fn list_and_hookup_args() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("Assets/_Project/Scripts/Starter/SettingsMenu")).unwrap();
        let rows = list(Some(d.path()));
        let settings = rows.iter().find(|r| r["id"] == "settings-menu").unwrap();
        assert_eq!(settings["installed"], true);
        assert_eq!(rows.iter().find(|r| r["id"] == "photo-mode").unwrap()["installed"], false);
        assert!(rows.iter().find(|r| r["id"] == "ui-kit").unwrap()["hookup"].is_null());
        let a = hookup_args("inventory", Some("Assets/Scenes/Main.unity")).unwrap();
        assert_eq!(a["target"], "player");
        assert_eq!(a["scene"], "Assets/Scenes/Main.unity");
        assert!(hookup_args("ui-kit", None).is_err());
        assert!(hookup_args("core", None).is_err());
    }
}
