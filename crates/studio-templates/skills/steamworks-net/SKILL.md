---
name: steamworks-net
description: MUST use for Steam platform features in this Unity project when the [capabilities.steam] capability is on (Steamworks.NET 2025.165.0 + the studio's `steam` starter kit) — achievements, stats, Steam Cloud saves, rich presence, Workshop mods and the data-only mod loader. Covers the Achievements/Stats/SteamCloudSaves/SteamRichPresence/SteamWorkshop/ModLoader API, the Design/steam/achievements.toml definitions edited with the steam_achievements tool, and the test backend that runs without Steam. Never call Steamworks APIs directly from gameplay code.
---

# Steamworks (Steamworks.NET 2025.165.0 + starter kit `steam`)

The runtime lives in `Assets/_Project/Scripts/Starter/Steam/` (assembly `Game.Starter.Steam`,
namespace `Game.Starter.Steam`). Install it with `unity_starter_kit_install kit=steam` if it is
missing. Gameplay code talks to the kit, never to `Steamworks.*` directly — that keeps the game
running in the Editor, in tests and on platforms without Steam (the **test backend** logs
`[Steam test] …` and stores state in `persistentDataPath/steam-fake.json`).

## Definitions first

Achievements and stats are defined in `Design/steam/achievements.toml` and edited with the
**`steam_achievements`** tool (`list`, `validate`, `upsert_stat`, `upsert_achievement`,
`remove_*`, `generate`). The tool regenerates
`Assets/_Project/Scripts/Starter/Steam/Generated/SteamIds.g.cs` with constants:

```csharp
using Game.Starter.Steam;

Achievements.Unlock(SteamIds.Achievement.FIRST_WIN);   // idempotent, stores immediately
Stats.Add(SteamIds.Stat.wins, 1);                       // batched; WIN_10 unlocks itself at 10
Stats.Set(SteamIds.Stat.distance_km, 12.5f);
```

Rules:
1. **Use the generated constants**, never string literals, so a renamed API name fails to compile.
2. Stat-based achievements: give the achievement `stat` + `threshold` in the TOML — the kit
   unlocks it when the stat reaches the threshold. Don't also call `Unlock` for it.
3. Stats are INT or FLOAT; respect `increment_only`/`min`/`max` from the TOML (the kit clamps).
4. Achievement names/descriptions/icons must be all-ages appropriate; new games get 100
   achievements until Steam's Profile Features threshold.
5. The definitions on the Steamworks partner site are uploaded by the developer (Ship →
   Steamworks → Export for Steamworks). Never claim an achievement "works on Steam" before that.

## Startup

`SteamManager` (created on first use, or put one in the first scene) initialises Steam once:
`mode` Auto (Steam if it starts, else test backend) / Steam / Fake; `appId` (480 = Valve's
Spacewar test app for development). `steam_appid.txt` at the project root is for development only
— never add it to a build or to `Assets/`.

## Cloud saves

Call `SteamCloudSaves.Pull()` before loading saves and `SteamCloudSaves.Push()` after saving
(default folder = the starter SaveSystem's `persistentDataPath/saves`). Newer copy wins, local
files are never deleted, 100 MB per file max.

## Rich presence

`SteamRichPresence.SetStatus("Exploring the caves")` — keys < 64 bytes, values < 256 bytes,
max 30 keys. Localized: `SetDisplayToken("#Status_Exploring")` with tokens defined in Steamworks.

## Workshop + mods

- `ModLoader.LoadAll()` loads `persistentDataPath/Mods/*/` and subscribed Workshop items. A mod is
  a folder with `mod.json` (`id`, `title`, `version`, `data: [...]`, `bundles: [...]`).
- Mods are **data only**: subscribe to `ModLoader.DataFileLoaded` to read JSON/TXT/CSV and use
  the loaded AssetBundles. Never add code loading (Assembly.Load, Lua, scripting) without the
  developer explicitly asking — it would run untrusted code from the internet on players' PCs.
- `SteamWorkshop.Upload(...)` publishes to Steam: only wire it to an explicit "Upload" button in
  mod tools; never call it automatically or from tests.

## Testing

EditMode tests run on the test backend (`SteamManager.Backend` outside Play Mode is a
`FakeSteamBackend`). Assert on `Achievements.IsUnlocked(...)` / `Stats.GetInt(...)`.
