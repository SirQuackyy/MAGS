# MAGS features

Everything **MAGS — Multi Agent Game Studio** can do today, grouped by area. Features are built to be
used by you in the app **and** by the agents through role-scoped MCP tools; human-only actions
(publishing, GitHub writes, secrets, installs, destructive undo) are marked as such in the
linked docs.

> Early preview: everything below is built and covered by automated tests and CI, but
> real-world use is just starting. See [Verification status](#status).

**Jump to:** [Design & narrative](#design) · [Code & systems](#code) · [Art, VFX & animation](#art) · [Audio & music](#audio) · [Levels & environment](#levels) · [QA & performance](#qa) · [Ship & publish](#ship) · [Team & workflow](#workflow) · [Tabs](#tabs) · [Crates](#crates) · [Guardrails](#guardrails) · [Status](#status) · [Limits](#limits)

<a id="design"></a>

## <img src="images/icons/design.svg" width="28" height="28" alt="" align="top"> Design & narrative

| feature | what it does |
|---|---|
| **Ideation & pitches** (Pitches tab) | the Ideation agent works read-only — no worktrees, no engine — and turns a vague idea into pitches with scope and asset-cost estimates; *Promote pitch to feature* hands it to the Orchestrator |
| **Living design doc** (Design doc tab) | `Docs/GDD.md` with stable section ids; blueprints list the sections they implement, merges mark them *possibly stale*; *Check consistency* compares each section with the code and tunables and proposes doc patches or backlog tasks |
| **Project knowledge base** (Knowledge tab) | decision records (`Docs/decisions/NNNN-*.md`) written on approvals, rejections and merges, distilled `Docs/CONVENTIONS.md`, local BM25 search over decisions, docs, commits and comments; agents get the most relevant items in their instructions and a `knowledge_search` tool; *Ask* answers "why is X like this?" with citations |
| **Narrative & dialogue** (Narrative tab, [narrative.md](narrative.md)) | ink scripts with dialogue lints (dead ends, unreachable knots, missing diverts), stable line ids, character bibles, batch voice lines via ElevenLabs (unchanged lines skipped) and subtitles synced into the string tables |
| **Quests & progression** (Progression tab, [narrative.md](narrative.md)) | `Design/progression.toml` (areas, gates, items, abilities, quests) checked for unreachable content, soft-locks, circular requirements and unused rewards, with a critical path and ability-gate order |
| **Balance sheets** (Balance tab) | ScriptableObjects ⇄ CSV grids with column stats; a seeded Monte Carlo simulator for XP curves, economies and drop tables with pity (`Design/balance/*.toml`), charted as percentile bands |
| **Tutorial generator** (Tutorial tab) | scans Input System actions (assets + code) and the gameplay code that reads them, the Ideation agent drafts one step per mechanic (`{ActionName}` prompts shown as the player's real key/button; action ×N / marker / signal / timer triggers) into `Design/tutorial/plan.json`; *Build* installs the tutorial starter kit (UI Toolkit runner, first-play bootstrap, save-system completion) + generated step assets; *Test with AI* plays it as a brand-new player → per-step funnel (`tutorial.md`), slow/stuck steps land in the backlog; human playtest recordings feed the same funnel |
| **UI flow designer** (UI flow tab) | every screen and how players get between them in `Design/ui/flow.toml`: graph view, per-screen inspector, wireframes you drag on a 32×18 grid (or *Sketch → wireframe* from an image via the 2D/UI agent), checks for unreachable screens, dead ends, missing back and d-pad reachability; *Build* generates UI Toolkit UXML + USS in your style, a controller per screen and the `ui-flow` router (back/Esc/B, transitions, spatial focus), checked at 1080p/4K/21:9/16:10; agents: `ui_flow`, `ui_screen_generate` ([docs/ui-flow.md](ui-flow.md)) |
| **Dynamic difficulty** (Difficulty tab, `difficulty` kit) | a DifficultyDirector driven by skill signals (deaths, damage, checkpoint time, accuracy) with hysteresis and caps, parameter curves, an assist mode, and a simulator/fitter that replays recorded playtests to hit a target "flow" band |
| **Game jam mode** (Jam tab, [jam.md](jam.md)) | theme + hours → a scope-cut plan in the backlog, a countdown with milestones, a scope cutter that proposes cuts when you fall behind, a submission checklist and a retrospective; *Submit* opens the Ship tab — never publishes on its own |

<a id="code"></a>

## <img src="images/icons/code.svg" width="28" height="28" alt="" align="top"> Code & systems

| feature | what it does |
|---|---|
| **Quick Edit** (`quick:` prefix, ⚡ button, Ctrl+Shift+Enter) | one Unity Systems agent, no blueprint gate, compile-checked; shows the diff → *Apply to my project* / *Discard* / *Undo* |
| **Agent Studio window in Unity** (Window ▸ Studio ▸ Agent Studio) | send prompts / quick edits without leaving Unity, *Fix console errors*, *Explain selection*, right-click *Ask agent* / *Make variant*, **Ctrl+Alt+B bug report** (screenshot + console + note), live studio status |
| **In-Editor chat** (Unity: Window → Studio → Agent Studio → Chat; studio: Chat tab) | Ask (read-only answer on the conversation's own thread) or Edit (a Quick Edit you Review / Apply / Discard) with optional selection details (components + key fields), Console errors and copied text; replies stream live; both UIs share the same conversations through `Library/AgentBridge/chat/` (files only) |
| **Voice Quick Edit** (hold Ctrl+Shift+Space / Cmd+Shift+Space, or 🎙 next to the prompt) | push-to-talk → transcript in the prompt box for review (optional *send on release*); local whisper.cpp by default (pinned, audio never leaves the machine) or opt-in OpenAI transcription with your `OPENAI_API_KEY` |
| **Starter kits** (Setup tab or New Game Project) | deterministic, tested-pattern C# you own: event channels, save system, audio manager, scene loader, pooling, state machine, health, pause/settings menu, and Third-person / First-person / Platformer 2D / Top-down controllers + a one-click playable scene |
| **System kits** (Setup → Starter kits → Install / Add to scene) | settings menu (graphics, audio, controls, gameplay, accessibility), save slots with thumbnails, pause menu, main menu, photo mode, inventory + crafting screen — UI Toolkit, gamepad navigable, `UI` string-table labels, one theme (`StarterTheme.uss`, `--studio-*` variables). Agents: `system_kits_list`, `unity_starter_kit_install`, `unity_system_kit_hookup` |
| **Live tweak panel** (Tweak tab) | sliders for every `[Tweakable(min, max, step, "Group")]` field (`using Studio.Tweaks;`) in the open Editor — live in Play Mode (250 ms refresh), Undo in Edit Mode; when Play Mode ends you pick which changes to *Keep* (written into the scene/prefab/asset) — nothing is saved silently; presets in `Design/tweaks/` with an A/B toggle; agents tune too (`tweak_list` / `tweak_set`) |
| **Game feel** (`feel` starter kit, Tweak tab → Feel) | trauma camera shake, hit-stop, squash & stretch, impact flash, particle bursts, tweens — `feel_apply` adds and wires them to an object's hit/jump/land/pickup/death events; *Polish pass* has Unity Systems add feel to a named feature (diff to review); every value is `[Tweakable]` |
| **Feel tuner** (tab, [docs/feel-tuner.md](feel-tuner.md)) | jump height / time to apex / time to fall / accel times / coyote / buffer / jump cut / terminal velocity / dash → gravity, jump velocity and accelerations, a jump-arc preview with preset comparison, and "Apply to Unity" → `CharacterFeel` for the platformer and third-person controllers (tunable live in the Tweak tab) |
| **Gameplay cameras** (Cameras tab, [docs/cameras-and-abilities.md](cameras-and-abilities.md)) | camera sets in `Design/cameras/*.toml`: one rig per state (third-person/aim, first-person, top-down, isometric, side-scroller with dead zone, look-ahead and bounds, lock-on group framing, cinematic hand-off) + blends; presets; Build in Unity creates Cinemachine 3/2 cameras (or the cameras kit's own rig) with `StudioCameraDirector.SetState`; frame previews; live tuning in Play Mode with Keep; agents: `camera_rig`, `camera_rig_build`, `camera_rig_live`, `camera_rig_preview` |
| **Abilities & weapons** (Abilities tab) | `Design/abilities/*.toml`: costs, cooldowns, cast timings, targeting, effects (damage, heal, status, knockback, spawn, modifiers), statuses, enemy archetypes; plain-language summaries, sustained DPS, time-to-kill table per level, balance findings; Build writes ScriptableObjects for the `abilities` kit (AbilityRunner, statuses, resources, resistances); agents: `ability_design`, `ability_balance`, `ability_build` |
| **Items** tab ([docs/items.md](items.md)) | `Design/items/*.toml` items, recipes, loot tables, vendors → checks for unobtainable recipe inputs, item-duplicating crafting loops, vendor arbitrage and never-obtainable items; seeded loot simulation (same rules as the game's `LootRoller`) with live weight edits; **Build in Unity** makes the inventory kit's ItemDefinition / Recipe / LootTable / ItemDatabase assets; **Draw missing icons** hands the 2D/UI agent an `image_generate` job. Agents: `items_design`, `loot_simulate`, `items_build`, `items_icons` |
| **Enemy AI** (tab, [docs/enemy-ai.md](enemy-ai.md)) | behaviour trees for the `ai-behaviour` starter kit in `Design/ai/*.toml`: templates, graph view + node editor, validation (unknown leaves, blackboard keys, unreachable children, never-finishing branches), Build in Unity → BehaviourTreeAsset, and a live debugger that colours nodes by their result while the game plays |
| **Multiplayer** (`netcode` capability, `multiplayer` kit) | Netcode for GameObjects matched to your Editor version, a NetworkManager on 127.0.0.1 by default, a player prefab with authority options, lag presets, a local host + N clients launcher and a static `netcode_check` |
| **Save system & migrations** (core kit) | versioned `SaveData` with atomic writes, backups and a migration chain; `save_schema_snapshot` / `save_migration_scaffold` record shipped save formats and generate migrations + old-save tests; the merge gate asks for a migration when the save type changes |
| **Capabilities & Skills** (Settings, per project) | Recast navigation, Effekseer VFX, meshoptimizer/gltfpack, pixelfx, Jolt, Aseprite (built from source), ImageMagick, UniTask, VContainer, Graphy, Addressables — one consent click per machine installs pinned tools and Codex skills once (shared by all projects — other projects just switch them on; Unity packages are the only per-project part); agents get the matching skills attached on turn 1 and a routing rule in GLOBAL_RULES.md |
| **Plugins** (Settings → Plugins, [docs/plugins.md](plugins.md)) | `plugin.toml` folders in the project or shared on this machine: custom roles the orchestrator can assign, command-backed MCP tools, merge gates, Codex skills; commands run only after you allow them per machine (re-asked when the plugin changes); example: `examples/plugins/lint-gate` |
| **Models per agent + A/B** (Settings → Models) | model and reasoning effort per role, Quick Edit and ideation chat (from Codex `model/list`, cached; free-text names allowed), per machine or committed per project in `project.toml [models]`; *Run A/B* on a Quick Edit runs the same request with two models in two worktrees, compares diff / tokens / time side by side, *Keep A* or *Keep B* merges the winner and discards the other |
| **Local models** (Settings → Local models, [docs/local-models.md](local-models.md)) | route cheap work (ideation chat, docs, translations, QA fixes) to Ollama / LM Studio / any OpenAI-compatible Responses server on this machine via a per-thread Codex provider; test connection, per-model tool-calling check, per-route Local/Cloud; loopback-only by default; local tokens shown separately and excluded from budget caps; Doctor check |

<a id="art"></a>

## <img src="images/icons/art.svg" width="28" height="28" alt="" align="top"> Art, VFX & animation

| feature | what it does |
|---|---|
| **Asset Forge** (Forge tab) | one place to request art: concept art and textures via OpenAI image generation (style-bible prompts, provenance sidecars), **Image → 3D** via Tripo with Blender clean-up (scale, pivot, triangle budget, UVs, LODs), greybox levels and more — everything lands in `_Staging/` for the Tier-2 review |
| **Free assets first** | `asset_library_search/fetch`: Poly Haven + ambientCG (CC0 models, PBR textures, HDRIs) and your own packs / Asset Store cache; license sidecar + `Docs/CREDITS.md` written automatically; textures/HDRIs get the right import preset on accept |
| **No-API-key audio & 2D** | `sfx_generate` (16 retro/UI presets, mastered), `sprite_tool` (atlas packing, slicing, pixelate, palette quantize/swap, outline, trim) |
| **Blender without the GUI** | `blender_batch`: Unity-ready FBX export, `_LOD0.._LODn` decimation (Unity builds the LOD Group), auto-UV, apply transforms, thumbnails |
| **Auto-rig & retarget** | headless Blender recipes: Rigify metarig fitted to the mesh → generated rig → automatic weights with Unity-Humanoid-friendly names (`auto_rig`), and Mixamo-style clips retargeted onto your rig and baked per clip (`retarget`) |
| **PBR materials** (Materials tab) | text or an albedo → height, normal, roughness, AO and metallic maps derived locally, a lit-sphere preview, *Save to project* / *Create in Unity* / *Apply to selection*, and a searchable material library with duplicate detection |
| **Shader assistant** | HLSL templates (unlit, lit, toon, dissolve, outline, water, custom) for URP and built-in, a structure lint, a mobile/desktop cost budget, real compiler messages from the Editor and preview renders — agents write HLSL, Shader Graph stays for humans |
| **Animator generator** (Animator tab) | `Design/animation/*.toml` → AnimatorControllers with layers, masks, blend trees, sub-state machines and readable transition conditions; round-trips existing controllers; Animation Rigging presets (foot/hand IK, look-at) |
| **VFX generator** (VFX tab) | 11 particle presets (explosion, muzzle flash, hit spark, smoke, fire, magic, trail, dust, heal aura, rain, snow) with sliders, procedural textures, a mobile/desktop budget meter, prefab build and preview frames |
| **Cutscenes** (Cutscenes tab, [cutscenes.md](cutscenes.md)) | shot lists in `Design/cutscenes/*.toml` → Timeline + Cinemachine cameras with blends, animation/audio/signal tracks, letterbox and fades; optional storyboard frames; Edit-Mode contact sheets |
| **Lip-sync** ([lipsync-and-dubbing.md](lipsync-and-dubbing.md)) | viseme tracks from voice lines (free audio-only estimate, or exact timing via ElevenLabs alignment), blendshape auto-mapping (ARKit, Oculus visemes, VRM/VRoid), a `LipSyncPlayer` kit and baking to AnimationClips |
| **Scene dressing** (Dressing tab, `dressing_*` tools) | furnish a room from a theme (tavern, sci-fi lab, forest clearing, dungeon or your own `Design/dressing/*.toml`): probe the room (walls, doors, tables, NavMesh), plan props deterministically per seed with door paths kept walkable and a triangle/draw-call budget, preview the top-down map, apply as one Undo step |
| **Physics FX** (Physics FX tab) | Humanoid ragdolls (`ragdoll_build`), Unity Cloth for capes/flags/skirts/hair (`cloth_setup`), Blender fracturing (`fracture_mesh`) and destructible prefab pairs (`destructible_build`) with the `physics-fx` starter kit (RagdollController, Destructible) |
| **2D animation** (2D animation tab) | frames for an action generated from a base sprite (OpenAI image edits, budget-capped), aligned to a shared pivot and palette-locked with onion skin; a spritesheet packer (padding, extrude, power-of-two) that imports sprites, clips and Animator states; cut-out 2D rigs (skeletal weights stay in Unity's Skinning Editor) |
| **Texture upscaling & clean-up** (Materials tab, [upscale-and-external-models.md](upscale-and-external-models.md)) | local AI upscaling with Real-ESRGAN (pinned, per-machine consent), pixel-art scalers that keep the palette, tileable-aware padding, alpha handling and JPEG clean-up; provenance and licences carried over |
| **External models** (Asset Forge, [upscale-and-external-models.md](upscale-and-external-models.md)) | search Sketchfab and Poly Pizza (your own tokens) or import a downloaded Fab file; non-commercial / no-derivatives / unknown licences are blocked; imports get attribution and go through clean-up, audit and the Review queue |

<a id="audio"></a>

## <img src="images/icons/audio.svg" width="28" height="28" alt="" align="top"> Audio & music

| feature | what it does |
|---|---|
| **Adaptive music** (Music tab, `adaptive-music` starter kit) | cues of stem layers that fade in with intensity, states (explore/combat/boss) with beat/bar/phrase-synced transitions, crossfades, stingers and one-shot segments; generate stems with ElevenLabs (fitted to the exact bar length) or import files; tempo/length/loop analysis with one-click fixes; live preview mix with an intensity slider, mute/solo; state graph; *Build into Unity* (MusicSet + MusicCue assets) and live Play Mode control; agents use `music_project`/`music_analyze`/`music_fix`/`music_build`/`music_hooks` — see [docs/adaptive-music.md](adaptive-music.md) |
| **AI sound, music & voice** | `audio_generate` (ElevenLabs sound effects, music and text-to-speech) and `voice_list`; every clip is mastered to loudness targets, music and ambience get a loop-seam check |
| **Loudness mastering** | `audio_batch_master`: EBU R128 loudness, trim, loop crossfades, wav/ogg — used by every audio tool |
| **Localized voice dubbing** ([lipsync-and-dubbing.md](lipsync-and-dubbing.md)) | per target locale: ElevenLabs dubbing or TTS of the translated line in the character's voice, loudness matched to the source, length checks, per-line review, a `VoiceLibrary` the game uses for the active language |
| **Surface audio** (Surface audio tab) | footsteps, landings and impacts per surface (`Design/audio/surfaces.toml`): a coverage matrix, free procedural takes or budget-capped ElevenLabs takes, a `surface-audio` kit (detects SurfaceType → physics material → terrain layer → tag), audio occlusion and reverb zones from the level layout |

<a id="levels"></a>

## <img src="images/icons/levels.svg" width="28" height="28" alt="" align="top"> Levels & environment

| feature | what it does |
|---|---|
| **Level generator** (Levels tab) | seeded BSP rooms, caves, Wave Function Collapse and multi-level 3D greybox layouts with a difficulty curve, reachability validation and *Build in Unity* (blockout, ProBuilder or Tilemap, NavMesh check) |
| **Sketch level** (Sketch level tab) | paint a level (wall, floor, door, water, pit, ramp + floor levels, spawn/goal/enemy/pickup/hazard) or import a photo of a paper drawing (colour → tile mapping); live reachability + pacing checks; *Build* as blockout / ProBuilder / Tilemap, *Ask agent to clean up*, *Decorate* (Unity Systems) or *Model a kit* (3D Modeling); agents: `level_sketch` |
| **Greybox levels** | `unity_blockout` turns an ASCII grid into a 3D/2D blockout with colliders; Asset Forge → *Level greybox* |
| **Terrain builder** (Terrain tab) | rolling hills / mountains / island / canyon starting points; noise, erosion, water level and terraces with a live hill-shaded biome preview; ground layers painted by height / slope / moisture with one-click CC0 textures (Poly Haven, ambientCG, local packs — credited); trees, rocks and grass scattered with spacing rules that keep roads clear; instance-count warnings; *Build in Unity* makes a real Terrain with layers, trees, props and grass |
| **Lighting assistant** (Lighting tab) | 8 mood presets (Sunny Day, Golden Hour, Overcast, Night, Horror, Neon City, Cozy Interior, Underwater) + your own in `Design/lighting/`; sliders for sun, ambient, fog, exposure, contrast, saturation, temperature, bloom, vignette; *Apply* sets the sun, ambient, fog and a URP post-processing volume, then shows before/after renders, a "what changed" heat-map, an exposure verdict and a light audit; *Place probes* and *Bake* (realtime / mixed / baked × draft / medium / high) with live progress |
| **Playtest heatmaps** (Heatmaps tab, [cutscenes.md](cutscenes.md)) | where players spend time, die or trigger events, from playtest and AI-playtest recordings, drawn over a top-down capture of the level with hot spots in world coordinates |
| **Weather, day/night & water** (Environment tab, [environment-and-vehicles.md](environment-and-vehicles.md)) | `Design/environment/*.toml`: sun by latitude/season, hour keys (or Lighting presets as keys), phases, weather states with blended transitions, schedule and random weather, water with buoyancy and underwater fog, music links; 24 h timeline + transition matrix; Build in Unity (`environment` kit: TimeOfDay, WeatherSystem, rain/snow particles, water shader); live set time/weather and freeze for golden images; agents: `environment_spec`, `environment_build`, `environment_live` |
| **Vehicles** (Vehicles tab) | car / boat / hover profiles with presets (Arcade, Sim-lite, Drift, Heavy truck, Kart, Speedboat, Hover racer); torque curve and gear editor; estimated top speed, 0–100, power, weight split; Apply to Unity → `VehicleProfile` for the `vehicles` kit (all values `[Tweakable]`); oval / figure-8 / hill-climb test tracks; agents: `vehicle_profile`, `vehicle_apply`, `vehicle_test_track` |

<a id="qa"></a>

## <img src="images/icons/qa.svg" width="28" height="28" alt="" align="top"> QA & performance

| feature | what it does |
|---|---|
| **Doctor** (Setup tab) | one-click self-test of Codex, the MCP server, Unity + bridge, Blender, git/LFS, GPU preview, disk and capability tools — PASS/WARN/FAIL with a fix hint, *Copy report* (redacted) |
| **Playtests → regression tests** (Playtests tab, or *Record playtest* in the Unity Agent Studio window) | records your input, console errors and a screenshot every few seconds into `Tests/Replays/<name>/`; *Make regression test* has QA lock it in (`expect.json` + tests); *Replay all* (on demand or after every merge) files a backlog bug with the error and nearest screenshot for each failure |
| **AI playtester** (Playtests tab) | the QA agent plays your game in the open Editor through input injection, sees a screenshot after every step, flags soft-locks and files bugs with the replay and nearest screenshot; step and time caps |
| **Golden-image tests** (Golden tests tab, [golden-and-soak.md](golden-and-soak.md)) | deterministic screenshots per scene/view/resolution compared with ΔE + SSIM and ignore masks; the merge gate blocks visual regressions until you accept a new baseline |
| **Soak tests** (Soak tab, [golden-and-soak.md](golden-and-soak.md)) | hours-long sessions (random input, replays, AI laps or a player build) sampling memory, GC, object counts and frame times; leak, drift and crash detection with backlog bugs |
| **Accessibility audit** (Accessibility tab, [accessibility-and-store-kit.md](accessibility-and-store-kit.md)) | colour-blind simulation, WCAG contrast and text size, flashing detection, input coverage per device, rebinding screen, subtitle coverage → `Docs/ACCESSIBILITY.md` |
| **Performance history & fixer** (Performance tab) | profiler-gate results and build sizes over time with regression alerts; the fixer audits a scene (static batching, instancing, LODs, shadows, pooling) and keeps only the fixes that measurably help; a size breakdown with import-setting fixes |
| **Code health** (Code health tab) | Unity performance lints (per-frame lookups and allocations), an assembly/namespace dependency map with cycles, unused scripts and assets (*Move to `_Unused/`*), a feature-diff merge gate |
| **Architecture guardrails** (Architecture tab) | layers mapped to folders/asmdefs/namespaces with allowed directions and forbidden APIs (`.gamedev-agent/architecture.toml`), presets or *Suggest from current code*, enforced in the merge gate; agents cannot relax the rules |
| **Test coverage map** (Coverage tab) | static reference coverage and measured line coverage (Unity Code Coverage), risk ranking by complexity × churn, *Generate missing tests* as a QA task |
| **Crash & log import** (Crashes tab) | Player/Editor logs, Windows crash folders and macOS reports grouped by stack signature, linked to the build that produced them, *Create bug* with a suggested owner |
| **Visual diff review** (*Review changes*) | side-by-side code diffs with word highlights, image heat-maps, model turntables, audio waveforms, and plain-language summaries of scene/prefab changes; *Revert file* |
| **Device testing** (Devices tab, [devices-and-steam.md](devices-and-steam.md)) | Android over USB (install, run, logcat with crash capture, frame/memory sampling) and iOS on a Mac (Xcode build & run) |
| **Localization visual QA** (Localization tab, [l10n-qa-and-workspace.md](l10n-qa-and-workspace.md)) | renders every UI screen × locale × resolution and flags overflow, cut-off text, missing glyphs and right-to-left issues; *Shorten translation*, *Widen element* and *Add font fallback* fixes, plus an offline mode with the Editor closed |

<a id="ship"></a>

## <img src="images/icons/ship.svg" width="28" height="28" alt="" align="top"> Ship & publish

| feature | what it does |
|---|---|
| **Builds & WebGL preview** (Ship tab, [SHIPPING.md](SHIPPING.md)) | Windows, macOS, Linux, Android (.apk/.aab), iOS (Xcode project) and WebGL from one picker, Build Support module detection, and an in-app WebGL preview served on 127.0.0.1 only |
| **Publishing** (Ship tab, [SHIPPING.md](SHIPPING.md)) | itch.io via butler and Steam via steamcmd with a dry-run preview and a second confirmation listing every upload; release notes from merged features |
| **Steam features** ([devices-and-steam.md](devices-and-steam.md)) | Steamworks.NET capability + kit: achievements and stats from `Design/steam/achievements.toml`, cloud saves, rich presence, Workshop with a data-only mod loader, and a fake backend so the game runs without Steam |
| **Store kit** (Store kit tab, [accessibility-and-store-kit.md](accessibility-and-store-kit.md)) | trailer capture, auto-cut highlight reels and GIFs, and Steam/itch.io store images with smart cropping |
| **Devlog** tab | drafts a devlog from the week's merged features, decisions, fixes, perf/build-size changes and playtests with your best GIFs/screenshots (tone, audience, length); edit, then copy as Markdown, Steam event BBCode or HTML (itch.io) — never posted automatically |
| **Localization autopilot** (Localization tab) | target locales in `project.toml`; *Translate missing strings* exports the Unity string tables, translates with `Docs/GLOSSARY.md`, flags placeholder mismatches and UXML overflow (longest translation per key), queues per-locale *Accept / Reject*; `en-XA` pseudo-locale; CSV export/import for human translators |
| **Game CI** ([docs/game-ci-and-licenses.md](game-ci-and-licenses.md)) | generates GitHub Actions workflows for your game (GameCI: EditMode + PlayMode tests, build matrix, Library cache, LFS, optional tag releases + itch.io), every action pinned by SHA, least-privilege permissions, fork PRs never get secrets; checks which secrets exist and shows the latest runs via your `gh`; you set secret values at gh's own prompt |
| **Licenses** ([docs/game-ci-and-licenses.md](game-ci-and-licenses.md)) | third-party license inventory (packages, NuGet, asset-library downloads, generated assets, fonts, asset packs) with GPL / non-commercial / unknown-license issues, declarations, generated `Docs/LICENSES.md` + `Docs/CREDITS.md` + an in-game credits screen (starter kit `credits`); warn-only merge gate; MCP `license_audit` |
| **Releases & updates** ([RELEASING.md](RELEASING.md)) | tagged releases for all three platforms with `SHA256SUMS`, optional signing and notarization; *Settings → Updates* installs new versions after a checksum check |
| **Unity upgrades & dependency updates** (Upgrades tab, [UPGRADES.md](UPGRADES.md)) | upgrade the project to a newer Editor in a worktree (API Updater, package bumps, an agent for remaining errors, tests, report), and a weekly check for package updates that runs each as a reviewable feature |
| **Release** ([release-and-agent-review.md](release-and-agent-review.md)) | go/no-go checklist that rolls up tests, golden images, soak, perf, build size, licenses, accessibility, crashes, save compatibility, localization, store settings, code health, architecture and coverage (with "Run now"); semver bumps of PlayerSettings (+ Android / iOS build numbers); notes since the last tag into `Docs/CHANGELOG.md`; local `release/<v>` branch + annotated `v<v>` tag; release build matrix; hotfix branches with cherry-picks; MCP `release_status` / `release_prepare` |

<a id="workflow"></a>

## <img src="images/icons/workflow.svg" width="28" height="28" alt="" align="top"> Team & workflow

| feature | what it does |
|---|---|
| **Two human gates** (Blueprint & Review tabs) | Tier-1: approve, edit constraints or reject a Feature Blueprint before any agent writes code; Tier-2: accept, reject or send back every staged model, sprite, sound and effect |
| **Backlog + Autopilot** | queue requests (or *Plan backlog from GDD*), the autopilot works through them — optional auto-approve (any size, subject to dependency and review checks), auto-accept of assets that passed with zero warnings, auto-merge when QA passed; waits out rate limits; writes `Docs/Reports/<date>.md` |
| **Merge into my project / Undo merge / Save point** | local git only (never pushes); undo is a revert commit; Save point commits your own work so agents see it |
| **Smart scene merge** ([docs/scene-merge-and-devlog.md](scene-merge-and-devlog.md)) | structural three-way merge of `.unity` / `.prefab` / `.asset` / `.mat` / `.controller` YAML (objects by fileID, properties by key, children/components/prefab overrides per item) in the merge queue and "Merge into my project"; overlapping changes open **Resolve scene conflicts** ("Player › Transform › Local Position: yours (0, 1, 3) vs theirs (2, 1, 0)") — keep yours / theirs / type a value, preview, Apply |
| **Agent run timeline** (feature / Quick Edit card) | every thread's turns and items — prompts, messages, reasoning, commands, file changes with patches, tool calls with args and results, approvals, tokens, errors — with a scrub bar and filters; *Open turn diff* shows one turn in the visual diff review; *Fork from here* continues from that turn's files and conversation in a new worktree |
| **Usage & budgets** (Usage tab, [budgets.md](budgets.md)) | tokens per feature, role and task, rate-limit windows, and caps per feature / day / autopilot run that pause agents with a banner when reached |
| **Team review via GitHub** ([SHIPPING.md](SHIPPING.md)) | blueprint and asset gates as GitHub PR reviews and `/approve` comments from listed reviewers; feature PRs wait for approval |
| **GitHub Issues sync** ([SHIPPING.md](SHIPPING.md)) | import labelled issues into the backlog, comment progress, close on merge — only while you have sync turned on |
| **Remote runners** ([runners.md](runners.md)) | builds, tests and agent work on another machine over your own SSH (host keys you trust, no forwarding, no listeners) |
| **Command palette & global search** (Ctrl/Cmd+K) | every action, tab, feature, backlog item, doc and asset file; F5 run game, Ctrl+B build, Ctrl+Shift+U open in Unity, Ctrl+Shift+S save point, Ctrl+Shift+A autopilot |
<a id="tabs"></a>
| **Agent review** ([release-and-agent-review.md](release-and-agent-review.md)) | per-role success rate (8-week sparkline), retries, gate failures by gate, Tier-1 / Tier-2 rejections, tokens and time per task; failure patterns; routing advice you apply with a click; AGENT.md / GLOBAL_RULES.md improvement proposals as diffs you accept or reject, with before → after numbers; MCP `agent_stats` |
| **Multi-project workspace** (Workspace tab, [l10n-qa-and-workspace.md](l10n-qa-and-workspace.md)) | one engine per open project with a background policy (keep running / pause / close), per-project budgets and a workspace daily cap, a shared asset library with provenance, and shared kits and plugins |
| **Navigation, Home & search** | a grouped sidebar (Plan & design · Build & code · Art & animation · Audio · World · QA & performance · Ship · Team & studio) with pinned favourites, recent tabs and discipline workspaces; a Home dashboard with what needs you and suggested next steps; Ctrl/Cmd+K searches tabs, actions, features, backlog items, docs and your project's asset files |
| **Studio tour & guides** | a first-run wizard (Codex sign-in → project → Doctor → starter kit → a sample feature), a short **?** guide on every tab, and *What's new* after updates |

## Tabs at a glance

| sidebar group | tabs |
|---|---|
| Home | Home |
| Plan & design | Blueprint · Backlog · Pitches & issues · Design doc · Knowledge · Chat · Game jam · Narrative · Progression · UI flow · Tutorial · Balance · Items · Abilities · Difficulty |
| Build & code | Checkpoints · Code health · Architecture · Coverage · Upgrades · Tweak · Feel tuner |
| Art & animation | Review queue · Asset Forge · Materials · VFX · Animator · 2D animation · Cutscenes · Physics FX · Scene dressing |
| Audio | Music · Surface audio |
| World | Levels · Sketch level · Terrain · Lighting · Environment · Vehicles · Cameras · Enemy AI |
| QA & performance | Playtests · Heatmaps · Golden tests · Soak tests · Crashes · Performance · Accessibility · Devices |
| Ship | Release · Ship & publish · Store kit · Game CI · Licenses · Devlog · Localization |
| Team & studio | Workspace · Usage & budgets · Agent review · Settings · Setup · Toolchain & keys |

Agent transcripts open from the agent lanes in the left pane. Pin any tab (☆ in its header), pick a
workspace (Design, Code, Art, Audio, QA, Ship) to show only the groups you need, and use
Ctrl/Cmd+K to search everything.

<a id="crates"></a>

## Workspace crates

| crate | what it is |
|---|---|
| `crates/gamedev-studio` | the [gpui](https://gpui.rs) desktop app (DirectX 11 on Windows, Metal on macOS, Vulkan on Linux): tabs, agent lanes, DAG view, review queue with native previews, inspectors, tray icon, toasts |
| `crates/studio-core` | the harness: Codex `app-server` client and wire types, agent turn loop, router, blueprints and critique, DAG scheduler, SQLite store, git worktrees, checkpoints, guards, watchdog, rate-limit gate, Unity bridge client, merge queue, and the engine behind every tab |
| `crates/studio-mcp` | `gamedev-studio-mcp`, the stdio MCP server the agents call — 190+ role-scoped tools |
| `crates/studio-mesh` | glTF/FBX loading, mesh budget and rig audit, animation sampling, headless wgpu renderer with CPU fallback, turntables and contact sheets |
| `crates/studio-media` | audio analysis and mastering, playback, image tools (sprites, diffs, textures, heatmaps), UI Toolkit layout checks, generation API clients |
| `crates/studio-templates` | the project bundle: `.gamedev-agent/` rules and per-role `AGENT.md`, the Unity package **`com.studio.agentbridge`** (bridge 0.9.0) and the starter kits |
| `crates/toolchain-manager` | Setup checklist: detection, confirm-before-run installers (winget / Homebrew / pip / Unity CLI), project creation, secrets in Credential Manager / Keychain |
| `crates/studio-proc` | the only place child processes are created (no console windows on Windows) |

Contracts: [project-layout.md](project-layout.md) (folders, roles, write allowlists, tools) and
[agentbridge-protocol.md](agentbridge-protocol.md) (the Unity Editor mailbox protocol).

<a id="guardrails"></a>

## Guardrails (what the harness enforces)

* **Write allowlists per role** + a global deny of `.unity/.prefab/.mat/.anim/.controller/.asset/.meta`
  and harness files — enforced on approval requests, after every file change (auto-revert + a steer
  message), and again by the merge-queue diff gate.
* **Tool allowlists per role**: the MCP server only lists and accepts the role's tools.
* **Paths**: every agent-supplied path is resolved inside the worktree (no `..`, no symlink/junction escapes).
* **Stall watchdog**: 3-minute lease, identical compiler error twice ⇒ a diagnostic nudge; interrupt after a second idle lease.
* **Rate limits and budgets**: usage limits pause all loops until the window resets; token caps per feature / day / autopilot run.
* **Context**: compaction at 75 % of the window, a fresh-worker handoff at 90 % or after two compactions.
* **Checkpoints**: a snapshot commit + database row before and after every task; *Rewind* restores files and the thread.
* **No network listeners.** MCP is stdio; the Unity bridge is a file mailbox under `Library/AgentBridge/`;
  Blender and local model servers are reached as loopback clients. The one exception is the WebGL
  preview, bound to 127.0.0.1 on a random port while it is open.
* **Secrets** live in Windows Credential Manager / macOS Keychain and are injected only into the
  processes that need them, never written to project files or logs.
* **Human-only actions**: publishing, GitHub writes, secret values, installs, trusting SSH host keys and
  destructive undo always need your click.

<a id="status"></a>

## Verification status

| | status |
|---|---|
| Rust workspace | `cargo test --workspace` — 1,100+ tests on Linux, Windows and macOS in CI |
| Windows / macOS / Linux builds | built and tested on every push by `windows.yml`, `macos.yml`, `linux.yml` |
| Unity C# (bridge + starter kits) | compiled in CI against Unity **2022.3**, **6000.3** and **6000.7** (`unity-csharp.yml`, `tools/unity-check/compile.py`) with obsolete-API warnings treated as errors, plus a static API check and a tree-sitter syntax test |
| Codex app-server protocol | every request, notification and reply validated against the official JSON Schema from `openai/codex` `rust-v0.177.0` (vendored under `crates/studio-core/tests/fixtures/`) |
| Real-world use | **in progress** — live Codex sessions, a real Unity Editor, Blender and the paid APIs are being exercised now; expect rough edges |

<a id="limits"></a>

## Known limits

* The Codex protocol types are **mirrored**, not linked: the official crate pulls the whole Codex runtime.
* `style_bible_checker` is a deterministic perceptual heuristic (palette ΔE, histograms, edge density) — **not CLIP**.
* Sculta has no public package, so it has no default installer; point Setup at your binary.
* Text input is minimal (no IME composition yet).
* UI layout checks approximate UI Toolkit's Yoga layout with taffy.
* Native crash stacks are not symbolicated.
