# GameDev Agent Studio (`gamedev-studio`)

A native desktop app for Windows, macOS and Linux (Rust + [gpui](https://gpui.rs): DirectX 11 on Windows, Metal on macOS, Vulkan on Linux) that
runs a **multi-agent Unity game-dev studio** on your existing **Codex
subscription** (`codex login`). It drives `codex app-server` over stdio JSON-RPC,
spins up only the agents a task needs, and puts two human approval gates in
front of everything they produce.

```
prompt / GitHub·GitLab issue
        │  router::classify  (Ideation | Code-Only | Asset-Only | Full-Feature)
        ├─ Ideation ─────────► ideation-generalist only (no worktrees, no engine)
        └─ others ──► orchestrator drafts Feature Blueprint (structured output)
                       └─► unity-systems + qa-telemetry adversarial critique
                            └─► TIER-1 GATE: Approve / Edit Constraints / Reject
                                 └─► DAG scheduler: role agents in parallel, each in a lazy
                                     git worktree (worktrees/<role>-<idea>), PackageCache junction
                                      ├─ assets → _Staging/<idea>/ → automated gate → TIER-2 GATE
                                      │           (Accept & Import / Reject / Send Back w/ note)
                                      ├─ wiring tasks wait for accepted assets
                                      └─ QA (UTF, input replay, 5 s profiler gate) → merge queue → PR
```

## Workspace

| crate | what it is |
|---|---|
| `crates/gamedev-studio` | the gpui app: 3 panes (projects / health / agent lanes · DAG + virtualized JSON-RPC stream · inspector: blueprint gate, review queue with native previews, pitches, checkpoints, toolchain wizard, transcripts), tray icon, toasts |
| `crates/studio-core` | harness: Codex app-server client + wire types, agent turn loop, router, blueprint/critique, DAG, SQLite WAL store, worktrees + junctions, git+SQLite checkpoints, guard, watchdog, rate-limit gate, compaction/handoff, Unity bridge client, symbol index, context snapshot, merge queue / PRs, engine |
| `crates/studio-mcp` | `gamedev-studio-mcp.exe`, the stdio MCP server agents call (38 role-scoped tools incl. `unity_compile`, `unity_screenshot` (returns an image), `unity_blockout`, `unity_starter_scene`, `unity_import_unitypackage`, `unity_sprite_slice`, `asset_library_search/fetch` (free CC0 + your packs), `sfx_generate`, `sprite_tool`, `blender_batch`, `submit_for_review`) |
| `crates/studio-mesh` | glTF/FBX loading (`gltf`, `ufbx`), budget & rig audit, animation sampling/skinning, headless wgpu renderer with CPU fallback, contact sheets |
| `crates/studio-media` | audio analysis/mastering (EBU R128 via `ebur128`, trim, loop crossfade, wav/ogg), rodio playback (Windows), sprite inspection + oxipng, UI Toolkit UXML/USS layout matrix (taffy), localization extraction (tree-sitter C#), style-bible heuristics |
| `crates/studio-templates` | embedded "Initialize Game Project" bundle: `.gamedev-agent/` (GLOBAL_RULES, STYLE_BIBLE, 8 × AGENT.md/MEMORY.md), `.codex/config.toml`, `.gitattributes` (UnityYAMLMerge), `.gitignore`, GDD starter, the Unity package **`com.studio.agentbridge`** (0.3.0, 25 commands + the in-Editor *Agent Studio* window) and the **starter kits** (Core, Third-/First-person, Platformer 2D, Top-down) |
| `crates/toolchain-manager` | Setup checklist backend: detection, confirm-before-run installers (winget/pip/Unity CLI), Unity project creation, Blender add-on enable/launch, Windows Credential Manager secrets, resolved `.codex/config.toml`, locations + diagnostics |
| `crates/studio-proc` | the only place child processes are created — always `CREATE_NO_WINDOW` (0x08000000) |

Contracts: [`docs/project-layout.md`](docs/project-layout.md) (folders, roles,
write allowlists, staging) and
[`docs/agentbridge-protocol.md`](docs/agentbridge-protocol.md) (Unity Editor
mailbox protocol, input-replay format). Story-heavy games:
[`docs/narrative.md`](docs/narrative.md) (ink dialogue lints, line ids, voice lines,
subtitles; the quest & progression soft-lock checker).

## Install & set up (Windows 10/11 x64 · macOS 12+ · Linux x86_64)

**→ Full step-by-step guide, what you must provide, and every file location: [`docs/SETUP.md`](docs/SETUP.md).**

```powershell
powershell -ExecutionPolicy Bypass -File tools\install.ps1   # Windows: prereqs + build + install + shortcuts + launch
```

```sh
bash tools/install.sh                                         # macOS: Xcode CLT/Homebrew checks + build + ~/Applications app + launch
bash tools/install-linux.sh                                   # Linux: dev-library checks + build (Wayland + X11) + ~/.local/share app + menu entry
```

(or download `gamedev-studio-windows-x64.zip` / `gamedev-studio-macos-arm64.zip` /
`gamedev-studio-linux-x64.tar.gz` from Releases — built, checksummed and (when the secrets
are set) signed + notarized by `.github/workflows/release.yml`, see
[`docs/RELEASING.md`](docs/RELEASING.md)). **Settings → Updates** checks for new releases
(daily at startup or *Check now*) and installs them in place after a SHA-256 check. The app opens on
the **Setup** tab: one click installs everything missing; ChatGPT sign-in,
Windows sandbox setup, Unity Editor install, Blender MCP enable/launch, API keys
and **New Game Project / Initialize** all happen in-app.

## Going fast

| | what it does |
|---|---|
| **Quick Edit** (`quick:` prefix, ⚡ button, Ctrl+Shift+Enter) | one Unity Systems agent, no blueprint gate, compile-checked; shows the diff → *Apply to my project* / *Discard* / *Undo* |
| **Backlog + Autopilot** | queue requests (or *Plan backlog from GDD*), the autopilot works through them — optional auto-approve (no blocker/major findings, within scope limits), auto-accept of assets that passed with zero warnings, auto-merge when QA passed; waits out rate limits; writes `Docs/Reports/<date>.md` |
| **Merge into my project / Undo merge / Save point** | local git only (never pushes); undo is a revert commit; Save point commits your own work so agents see it |
| **Agent Studio window in Unity** (Window ▸ Studio ▸ Agent Studio) | send prompts / quick edits without leaving Unity, *Fix console errors*, *Explain selection*, right-click *Ask agent* / *Make variant*, **Ctrl+Alt+B bug report** (screenshot + console + note), live studio status |
| **Playtests → regression tests** (Playtests tab, or *Record playtest* in the Unity Agent Studio window) | records your input, console errors and a screenshot every few seconds into `Tests/Replays/<name>/`; *Make regression test* has QA lock it in (`expect.json` + tests); *Replay all* (on demand or after every merge) files a backlog bug with the error and nearest screenshot for each failure |
| **Localization autopilot** (Localization tab) | target locales in `project.toml`; *Translate missing strings* exports the Unity string tables, translates with `Docs/GLOSSARY.md`, flags placeholder mismatches and UXML overflow (longest translation per key), queues per-locale *Accept / Reject*; `en-XA` pseudo-locale; CSV export/import for human translators |
| **Live tweak panel** (Tweak tab) | sliders for every `[Tweakable(min, max, step, "Group")]` field (`using Studio.Tweaks;`) in the open Editor — live in Play Mode (250 ms refresh), Undo in Edit Mode; when Play Mode ends you pick which changes to *Keep* (written into the scene/prefab/asset) — nothing is saved silently; presets in `Design/tweaks/` with an A/B toggle; agents tune too (`tweak_list` / `tweak_set`) |
| **Game feel** (`feel` starter kit, Tweak tab → Feel) | trauma camera shake, hit-stop, squash & stretch, impact flash, particle bursts, tweens — `feel_apply` adds and wires them to an object's hit/jump/land/pickup/death events; *Polish pass* has Unity Systems add feel to a named feature (diff to review); every value is `[Tweakable]` |
| **Adaptive music** (Music tab, `adaptive-music` starter kit) | cues of stem layers that fade in with intensity, states (explore/combat/boss) with beat/bar/phrase-synced transitions, crossfades, stingers and one-shot segments; generate stems with ElevenLabs (fitted to the exact bar length) or import files; tempo/length/loop analysis with one-click fixes; live preview mix with an intensity slider, mute/solo; state graph; *Build into Unity* (MusicSet + MusicCue assets) and live Play Mode control; agents use `music_project`/`music_analyze`/`music_fix`/`music_build`/`music_hooks` — see [docs/adaptive-music.md](docs/adaptive-music.md) |
| **Tutorial generator** (Tutorial tab) | scans Input System actions (assets + code) and the gameplay code that reads them, the Ideation agent drafts one step per mechanic (`{ActionName}` prompts shown as the player's real key/button; action ×N / marker / signal / timer triggers) into `Design/tutorial/plan.json`; *Build* installs the tutorial starter kit (UI Toolkit runner, first-play bootstrap, save-system completion) + generated step assets; *Test with AI* plays it as a brand-new player → per-step funnel (`tutorial.md`), slow/stuck steps land in the backlog; human playtest recordings feed the same funnel |
| **Lighting assistant** (Lighting tab) | 8 mood presets (Sunny Day, Golden Hour, Overcast, Night, Horror, Neon City, Cozy Interior, Underwater) + your own in `Design/lighting/`; sliders for sun, ambient, fog, exposure, contrast, saturation, temperature, bloom, vignette; *Apply* sets the sun, ambient, fog and a URP post-processing volume, then shows before/after renders, a "what changed" heat-map, an exposure verdict and a light audit; *Place probes* and *Bake* (realtime / mixed / baked × draft / medium / high) with live progress |
| **Terrain builder** (Terrain tab) | rolling hills / mountains / island / canyon starting points; noise, erosion, water level and terraces with a live hill-shaded biome preview; ground layers painted by height / slope / moisture with one-click CC0 textures (Poly Haven, ambientCG, local packs — credited); trees, rocks and grass scattered with spacing rules that keep roads clear; instance-count warnings; *Build in Unity* makes a real Terrain with layers, trees, props and grass |
| **UI flow designer** (UI flow tab) | every screen and how players get between them in `Design/ui/flow.toml`: graph view, per-screen inspector, wireframes you drag on a 32×18 grid (or *Sketch → wireframe* from an image via the 2D/UI agent), checks for unreachable screens, dead ends, missing back and d-pad reachability; *Build* generates UI Toolkit UXML + USS in your style, a controller per screen and the `ui-flow` router (back/Esc/B, transitions, spatial focus), checked at 1080p/4K/21:9/16:10; agents: `ui_flow`, `ui_screen_generate` ([docs/ui-flow.md](docs/ui-flow.md)) |
| **Sketch level** (Sketch level tab) | paint a level (wall, floor, door, water, pit, ramp + floor levels, spawn/goal/enemy/pickup/hazard) or import a photo of a paper drawing (colour → tile mapping); live reachability + pacing checks; *Build* as blockout / ProBuilder / Tilemap, *Ask agent to clean up*, *Decorate* (Unity Systems) or *Model a kit* (3D Modeling); agents: `level_sketch` |
| **Gameplay cameras** (Cameras tab, [docs/cameras-and-abilities.md](docs/cameras-and-abilities.md)) | camera sets in `Design/cameras/*.toml`: one rig per state (third-person/aim, first-person, top-down, isometric, side-scroller with dead zone, look-ahead and bounds, lock-on group framing, cinematic hand-off) + blends; presets; Build in Unity creates Cinemachine 3/2 cameras (or the cameras kit's own rig) with `StudioCameraDirector.SetState`; frame previews; live tuning in Play Mode with Keep; agents: `camera_rig`, `camera_rig_build`, `camera_rig_live`, `camera_rig_preview` |
| **Abilities & weapons** (Abilities tab) | `Design/abilities/*.toml`: costs, cooldowns, cast timings, targeting, effects (damage, heal, status, knockback, spawn, modifiers), statuses, enemy archetypes; plain-language summaries, sustained DPS, time-to-kill table per level, balance findings; Build writes ScriptableObjects for the `abilities` kit (AbilityRunner, statuses, resources, resistances); agents: `ability_design`, `ability_balance`, `ability_build` |
| **Weather, day/night & water** (Environment tab, [docs/environment-and-vehicles.md](docs/environment-and-vehicles.md)) | `Design/environment/*.toml`: sun by latitude/season, hour keys (or Lighting presets as keys), phases, weather states with blended transitions, schedule and random weather, water with buoyancy and underwater fog, music links; 24 h timeline + transition matrix; Build in Unity (`environment` kit: TimeOfDay, WeatherSystem, rain/snow particles, water shader); live set time/weather and freeze for golden images; agents: `environment_spec`, `environment_build`, `environment_live` |
| **Vehicles** (Vehicles tab) | car / boat / hover profiles with presets (Arcade, Sim-lite, Drift, Heavy truck, Kart, Speedboat, Hover racer); torque curve and gear editor; estimated top speed, 0–100, power, weight split; Apply to Unity → `VehicleProfile` for the `vehicles` kit (all values `[Tweakable]`); oval / figure-8 / hill-climb test tracks; agents: `vehicle_profile`, `vehicle_apply`, `vehicle_test_track` |
| **Starter kits** (Setup tab or New Game Project) | deterministic, tested-pattern C# you own: event channels, save system, audio manager, scene loader, pooling, state machine, health, pause/settings menu, and Third-person / First-person / Platformer 2D / Top-down controllers + a one-click playable scene |
| **Greybox levels** | `unity_blockout` turns an ASCII grid into a 3D/2D blockout with colliders; Asset Forge → *Level greybox* |
| **Free assets first** | `asset_library_search/fetch`: Poly Haven + ambientCG (CC0 models, PBR textures, HDRIs) and your own packs / Asset Store cache; license sidecar + `Docs/CREDITS.md` written automatically; textures/HDRIs get the right import preset on accept |
| **No-API-key audio & 2D** | `sfx_generate` (16 retro/UI presets, mastered), `sprite_tool` (atlas packing, slicing, pixelate, palette quantize/swap, outline, trim) |
| **Blender without the GUI** | `blender_batch`: Unity-ready FBX export, `_LOD0.._LODn` decimation (Unity builds the LOD Group), auto-UV, apply transforms, thumbnails |
| **Capabilities & Skills** (Settings, per project) | Recast navigation, Effekseer VFX, meshoptimizer/gltfpack, pixelfx, Jolt, Aseprite (built from source), ImageMagick, UniTask, VContainer, Graphy, Addressables — one consent click per machine installs pinned tools and Codex skills once (shared by all projects — other projects just switch them on; Unity packages are the only per-project part); agents get the matching skills attached on turn 1 and a routing rule in GLOBAL_RULES.md |
| **Models per agent + A/B** (Settings → Models) | model and reasoning effort per role, Quick Edit and ideation chat (from Codex `model/list`, cached; free-text names allowed), per machine or committed per project in `project.toml [models]`; *Run A/B* on a Quick Edit runs the same request with two models in two worktrees, compares diff / tokens / time side by side, *Keep A* or *Keep B* merges the winner and discards the other |
| **Agent run timeline** (feature / Quick Edit card) | every thread's turns and items — prompts, messages, reasoning, commands, file changes with patches, tool calls with args and results, approvals, tokens, errors — with a scrub bar and filters; *Open turn diff* shows one turn in the visual diff review; *Fork from here* continues from that turn's files and conversation in a new worktree |
| **Voice Quick Edit** (hold Ctrl+Shift+Space / Cmd+Shift+Space, or 🎙 next to the prompt) | push-to-talk → transcript in the prompt box for review (optional *send on release*); local whisper.cpp by default (pinned, audio never leaves the machine) or opt-in OpenAI transcription with your `OPENAI_API_KEY` |
| **Game CI** ([docs/game-ci-and-licenses.md](docs/game-ci-and-licenses.md)) | generates GitHub Actions workflows for your game (GameCI: EditMode + PlayMode tests, build matrix, Library cache, LFS, optional tag releases + itch.io), every action pinned by SHA, least-privilege permissions, fork PRs never get secrets; checks which secrets exist and shows the latest runs via your `gh`; you set secret values at gh's own prompt |
| **Licenses** ([docs/game-ci-and-licenses.md](docs/game-ci-and-licenses.md)) | third-party license inventory (packages, NuGet, asset-library downloads, generated assets, fonts, asset packs) with GPL / non-commercial / unknown-license issues, declarations, generated `Docs/LICENSES.md` + `Docs/CREDITS.md` + an in-game credits screen (starter kit `credits`); warn-only merge gate; MCP `license_audit` |
| **Plugins** (Settings → Plugins, [docs/plugins.md](docs/plugins.md)) | `plugin.toml` folders in the project or shared on this machine: custom roles the orchestrator can assign, command-backed MCP tools, merge gates, Codex skills; commands run only after you allow them per machine (re-asked when the plugin changes); example: `examples/plugins/lint-gate` |
| **Smart scene merge** ([docs/scene-merge-and-devlog.md](docs/scene-merge-and-devlog.md)) | structural three-way merge of `.unity` / `.prefab` / `.asset` / `.mat` / `.controller` YAML (objects by fileID, properties by key, children/components/prefab overrides per item) in the merge queue and "Merge into my project"; overlapping changes open **Resolve scene conflicts** ("Player › Transform › Local Position: yours (0, 1, 3) vs theirs (2, 1, 0)") — keep yours / theirs / type a value, preview, Apply |
| **Devlog** tab | drafts a devlog from the week's merged features, decisions, fixes, perf/build-size changes and playtests with your best GIFs/screenshots (tone, audience, length); edit, then copy as Markdown, Steam event BBCode or HTML (itch.io) — never posted automatically |
| **Local models** (Settings → Local models, [docs/local-models.md](docs/local-models.md)) | route cheap work (ideation chat, docs, translations, QA fixes) to Ollama / LM Studio / any OpenAI-compatible Responses server on this machine via a per-thread Codex provider; test connection, per-model tool-calling check, per-route Local/Cloud; loopback-only by default; local tokens shown separately and excluded from budget caps; Doctor check |
| **In-Editor chat** (Unity: Window → Studio → Agent Studio → Chat; studio: Chat tab) | Ask (read-only answer on the conversation's own thread) or Edit (a Quick Edit you Review / Apply / Discard) with optional selection details (components + key fields), Console errors and copied text; replies stream live; both UIs share the same conversations through `Library/AgentBridge/chat/` (files only) |
| **Enemy AI** (tab, [docs/enemy-ai.md](docs/enemy-ai.md)) | behaviour trees for the `ai-behaviour` starter kit in `Design/ai/*.toml`: templates, graph view + node editor, validation (unknown leaves, blackboard keys, unreachable children, never-finishing branches), Build in Unity → BehaviourTreeAsset, and a live debugger that colours nodes by their result while the game plays |
| **Feel tuner** (tab, [docs/feel-tuner.md](docs/feel-tuner.md)) | jump height / time to apex / time to fall / accel times / coyote / buffer / jump cut / terminal velocity / dash → gravity, jump velocity and accelerations, a jump-arc preview with preset comparison, and "Apply to Unity" → `CharacterFeel` for the platformer and third-person controllers (tunable live in the Tweak tab) |
| **Items** tab ([docs/items.md](docs/items.md)) | `Design/items/*.toml` items, recipes, loot tables, vendors → checks for unobtainable recipe inputs, item-duplicating crafting loops, vendor arbitrage and never-obtainable items; seeded loot simulation (same rules as the game's `LootRoller`) with live weight edits; **Build in Unity** makes the inventory kit's ItemDefinition / Recipe / LootTable / ItemDatabase assets; **Draw missing icons** hands the 2D/UI agent an `image_generate` job. Agents: `items_design`, `loot_simulate`, `items_build`, `items_icons` |
| **System kits** (Setup → Starter kits → Install / Add to scene) | settings menu (graphics, audio, controls, gameplay, accessibility), save slots with thumbnails, pause menu, main menu, photo mode, inventory + crafting screen — UI Toolkit, gamepad navigable, `UI` string-table labels, one theme (`StarterTheme.uss`, `--studio-*` variables). Agents: `system_kits_list`, `unity_starter_kit_install`, `unity_system_kit_hookup` |
| **Command palette** (Ctrl+K) | every action; F5 run game, Ctrl+B build, Ctrl+Shift+U open in Unity, Ctrl+Shift+S save point, Ctrl+Shift+A autopilot |

## Guardrails (what the harness enforces)

* **Write allowlists per role** + global deny of `.unity/.prefab/.mat/.anim/.controller/.asset/.meta`
  and harness files — enforced on approval requests, post-hoc on every
  `fileChange` item (auto-revert + steer message), and again by the merge-queue diff gate.
* **Tool allowlists per role**: the MCP server only lists/accepts the role's tools.
* **Paths**: every agent-supplied path is resolved inside the worktree (no `..`, no
  symlink/junction escapes).
* **Stall watchdog**: 3-minute lease, identical compiler error twice ⇒ `turn/steer`
  diagnostic nudge + toast; interrupt after a second idle lease.
* **Rate limits**: `usageLimitExceeded` pauses all loops account-wide until the
  window's `resetsAt` (from `account/rateLimits/updated`) and resumes the same
  thread with a continue prompt; UI shows a countdown.
* **Context**: `thread/compact/start` at 75 % of the window, fresh-worker handoff
  (handoff note + refreshed MEMORY.md) at 90 % or after 2 compactions.
* **Checkpoints**: snapshot commit at `refs/checkpoints/<idea>.<task>/<step>` +
  SQLite row before/after every task; *Rewind* restores files and calls `thread/revert`.
* **No network listeners anywhere.** MCP is stdio; the Unity bridge is a file
  mailbox under `Library/AgentBridge/`; Blender is reached as a client on
  loopback only (config rejects non-loopback hosts). Pushing branches / opening
  PRs happens only when you click **Open PR** (or opt into `auto_open_pr`).
* **Secrets** live in Windows Credential Manager and are injected only into the
  `codex app-server` environment; `.codex/config.toml` uses `env_vars` passthrough,
  never literal values.

## Verification status

| | status |
|---|---|
| Rust workspace, Linux host | `cargo test --workspace`: **202 passed**, 0 failed (4 ignored: live network / timing); clippy clean apart from style lints |
| Windows target | `tools/win-check/check.sh` → `cargo check --target x86_64-pc-windows-msvc` passes for every crate incl. gpui's Windows backend, tray icon, WinRT toasts, junctions, native-tls (C deps stubbed; **not linked or run on Windows yet**) |
| Codex app-server protocol | every request the client sends, every method it subscribes to and every reply it gives to server requests is validated against the **official JSON Schema** from `openai/codex` `rust-v0.177.0` (vendored in `crates/studio-core/tests/fixtures/`), incl. negative cases; flows tested against a scripted fake server. **Not yet run against a live `codex app-server`.** |
| MCP server | end-to-end stdio tests drive the real binary (role-scoped listing, gate, mastering, SFX generation, asset library, traversal denial); live Poly Haven / ambientCG download tests pass (`--ignored`) |
| Unity C# (bridge 0.3.0 + starter kits, 57 files) | tree-sitter syntax test (C# 9 / Unity 2022.3 level) in `cargo test`; static API check against Unity **6000.7** XML API docs + package sources: 0 problems (it caught and fixed a Unity 6 rename, `BakedEmissive` → `BakedEmission`). **Real compile** runs in CI (`.github/workflows/unity-csharp.yml`, Unity 2022.3 / 6000.3 / 6000.7 via `tools/unity-check/compile.py`) — **not run yet** |
| CI | `windows.yml` (tests + release zip on windows-latest) and `unity-csharp.yml` — **not run yet** (repo not pushed) |
| Blender recipes | `py_compile`-checked, plumbing tested with a fake Blender; **not run in real Blender** |
| GPU preview path | wgpu path compiles; only the CPU fallback was exercised (no GPU on the build host) |

## Known deviations / honest limits

* `codex-app-server-protocol` is **mirrored**, not linked: the official crate pulls
  the whole Codex runtime (patched `tokio-tungstenite`, `sqlx`/`libsqlite3-sys`
  that collides with `rusqlite`). The crates.io package of that name is a third-party fork.
* `unity_live_eval` uses `unity command eval` only if you configure
  `unity.eval_cli`; otherwise the bridge's in-Editor Roslyn eval.
* `style_bible_checker` is a deterministic perceptual heuristic (palette ΔE,
  HSV histograms, edge density) — **not CLIP**.
* **Sculta** could not be found on crates.io, so it has no default installer; point Setup at your binary.
  Unity Hub 4+ dropped its `-- --headless` CLI; the official **Unity CLI** (`winget Unity.CLI`,
  `unity install`, `unity mcp`) is used instead when present, with Hub as fallback.
  Tripo is off by default (its PyPI package installs a module named `server`).
* Text input is minimal (no IME composition).
* UI layout checks approximate UI Toolkit's Yoga layout with taffy.
