# Device testing and Steam features

## Devices tab — Android over USB

1. On the phone: Settings → About → tap *Build number* 7× → Developer options → **USB debugging**.
2. Connect the cable, accept *Allow USB debugging?*, then **Refresh devices**.
3. **▶ Build & Run on device** makes an Android development build (Ship tab settings), installs it
   with `adb install -r` and launches it. *Install last build* / *Launch* / *Stop app* reuse the
   last `.apk`. App Bundles (`.aab`) can't be installed by adb — switch App Bundle off for device runs.

`adb` comes from the Editor's Android Build Support module
(`PlaybackEngines/AndroidPlayer/SDK/platform-tools`), `ANDROID_HOME`/`ANDROID_SDK_ROOT` or `PATH`.

- **Logcat** streams the app's lines (its pid, plus crash reporters naming the package) with
  level filters. Unity C# exceptions, native `Fatal signal` tombstones and Java `FATAL EXCEPTION`s
  are detected and written to `Logs/DeviceCrashes/<serial>-<time>-<kind>.log` in Player.log
  format (git-ignored), so the crash importer can read them like any Player.log.
- **Screenshot** saves `adb exec-out screencap -p` to `Logs/DeviceScreenshots/`.
- **Sample performance** every `perf_interval_sec` (default 5 s): frame times from
  `dumpsys SurfaceFlinger --latency` on the game's SurfaceView (falls back to
  `dumpsys gfxinfo <pkg> framestats` / its percentile summary) and memory from
  `dumpsys meminfo` (PSS, Java/native heap, graphics). Samples are stored in `device_perf` and in
  the Performance tab as `device: <model> (<package>)`, where the regression rule applies.

Security: the studio only uses USB. adb's own server listens on `localhost:5037` (adb's default);
the studio never runs `adb tcpip`, `adb connect`, `adb -a` or wireless pairing. Devices that show
up over the network (wireless debugging you turned on yourself) are listed but not used unless
`.gamedev-agent/project.toml` has:

```toml
[devices]
android_package = ""          # empty = PlayerSettings applicationIdentifier
ios_bundle_id = ""
allow_network_devices = false
perf_interval_sec = 5
```

## Devices tab — iOS (macOS only, not yet verified on hardware)

Needs Xcode 15+ (`xcrun devicectl`). **Build in Xcode & Run…** (confirmed first) makes the Unity
iOS build, runs `xcodebuild -project Builds/iOS/Unity-iPhone.xcodeproj -scheme Unity-iPhone
-destination id=<udid> -allowProvisioningUpdates build` (Xcode may create a development
provisioning profile for your team), installs the `.app` with `devicectl device install app`
and launches it with `devicectl device process launch --console`, streaming its output.
Pick your Team once in Xcode (Unity-iPhone → Signing & Capabilities).

## Steam (capability `steam` + starter kit `steam`)

- **Capability** (Settings → Capabilities & Skills): adds Steamworks.NET 2025.165.0 to
  `Packages/manifest.json` (pinned to commit `ea51b029…`) and the agents' `steamworks-net` skill.
- **Scripts** (Ship → Steamworks → *Install Steam scripts*, or `unity_starter_kit_install kit=steam`):
  `Assets/_Project/Scripts/Starter/Steam/` — `SteamManager` (Auto / Steam / Fake), `Achievements`,
  `Stats`, `SteamCloudSaves`, `SteamRichPresence`, `SteamWorkshop`, `ModLoader`. Without
  Steamworks.NET (or without Steam running) the **test backend** logs everything and keeps it in
  `persistentDataPath/steam-fake.json`; the Steamworks panel shows those unlocks.
- **Definitions**: `Design/steam/achievements.toml`, edited in the panel or by agents with
  `steam_achievements`. Every save regenerates `Starter/Steam/Generated/SteamIds.g.cs`
  (`SteamIds.Achievement.*`, `SteamIds.Stat.*`, App ID). Stat-based achievements unlock
  themselves at their threshold.
- **Icons**: `Design/steam/icons/<API_NAME>.png` (256×256 recommended, ≥ 64, square) and
  optionally `<API_NAME>_locked.png`. *Ask 2D/UI agent for missing icons* starts a quick task that
  draws them with `image_generate` (through the normal asset review).
- **Export for Steamworks** writes `Design/steam/export/<appid>/`: `<appid>-achievements-definitions.csv`
  and `<appid>-achievements-localization.csv` in the partner site's Bulk Import/Export format,
  icons renamed to `<API_NAME>_ACHIEVED.png` / `_UNACHIEVED.png`, `STATS_CHECKLIST.md` (stats have
  no CSV import — create them first) and a README with the upload steps. Steamworks has no public
  API for defining achievements, so the upload is yours; nothing is sent to Steam by the studio.
- **steam_appid.txt** (dev only): written to the project root and git-ignored so the Editor can
  start Steam with your App ID. Never copy it into a build.
- **Mods** are data-only: `ModLoader` hands JSON/TXT/CSV to your game and loads AssetBundles;
  code files are ignored. `SteamWorkshop.Upload` publishes to Steam — wire it to an explicit button.

Accounts: a Steamworks partner account and App ID for real Steam testing (480 = Valve's Spacewar
test app works for development); an Apple Developer team for iOS device runs.
