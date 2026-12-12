<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/banner-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/images/banner-light.svg">
  <img alt="GameDev Agent Studio — a team of AI agents that builds your Unity game with you, and you approve every step." src="docs/images/banner-dark.svg" width="100%">
</picture>

<p>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/windows.yml"><img alt="Windows CI" src="https://github.com/SirQuackyy/MAGS/actions/workflows/windows.yml/badge.svg"></a>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/macos.yml"><img alt="macOS CI" src="https://github.com/SirQuackyy/MAGS/actions/workflows/macos.yml/badge.svg"></a>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/linux.yml"><img alt="Linux CI" src="https://github.com/SirQuackyy/MAGS/actions/workflows/linux.yml/badge.svg"></a>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/unity-csharp.yml"><img alt="Unity C# compile" src="https://github.com/SirQuackyy/MAGS/actions/workflows/unity-csharp.yml/badge.svg"></a>
</p>
<p>
  <img alt="Platforms" src="https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-5b3df5">
  <img alt="Unity" src="https://img.shields.io/badge/Unity-2022.3%20%7C%206000.3%20%7C%206000.7-222c37">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-1.100.1-b7410e">
  <img alt="Status" src="https://img.shields.io/badge/status-early%20preview-ff8c42">
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-3da639"></a>
</p>

**[Features](#features) · [How it works](#how-it-works) · [Quick start](#quick-start) · [Safety](#safety) · [Docs](#docs) · [Roadmap](#roadmap)**

</div>

---

**GameDev Agent Studio** is a native desktop app for Windows, macOS and Linux that turns your
Codex subscription into a small game studio. Describe a feature — *"add a double jump with
dust puffs and a sound"* — and a team of specialist AI agents plans it, writes the C#,
makes the art and audio, tests it in your Unity Editor and hands it back for review. Nothing
lands in your project until you say so.

> [!NOTE]
> **Early preview.** CI builds and tests the app on Windows, macOS and Linux and compiles the
> Unity C# against Unity 2022.3, 6000.3 and 6000.7 on every push. Real-world testing with live
> projects is in progress — expect rough edges, and please [open an issue](https://github.com/SirQuackyy/MAGS/issues) when you hit one.

## ✨ Why GameDev Agent Studio

<table>
  <tr>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/gates.svg" width="56" alt=""><br>
      <b>You stay in charge</b><br>
      <sub>Two approval gates: you sign off the plan before any code is written, and every model, sprite and sound before it is imported.</sub>
    </td>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/team.svg" width="56" alt=""><br>
      <b>A whole team, on demand</b><br>
      <sub>Eight specialist agents — systems, 3D, animation, 2D/UI, audio, QA and more. Only the ones a task needs are started.</sub>
    </td>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/engine.svg" width="56" alt=""><br>
      <b>Unity-native</b><br>
      <sub>Agents drive your open Editor through a bridge package: compile, play, screenshot, run tests, wire prefabs — no raw YAML edits.</sub>
    </td>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/private.svg" width="56" alt=""><br>
      <b>Private by default</b><br>
      <sub>No network listeners, secrets in your OS keychain, local git only, and an option to run cheap tasks on local models.</sub>
    </td>
  </tr>
</table>

<a id="how-it-works"></a>

## 🧭 How it works

<p align="center">
  <img src="docs/images/how-it-works.svg" width="100%" alt="Your idea goes to the Orchestrator, which drafts a Feature Blueprint. You approve it at the Tier-1 gate. Role agents then work in parallel, each in its own git worktree, using MCP tools, the Unity bridge and Blender. You review the produced assets at the Tier-2 gate, merge gates check compile, tests, code health, golden images and licenses, and the feature is merged into your project.">
</p>

1. **Plan.** A router decides what kind of request it is. The Orchestrator drafts a *Feature
   Blueprint* — tasks, roles, assets, tests — and the systems and QA agents critique it.
2. **Approve.** You approve the blueprint, tighten its constraints, or reject it with feedback.
3. **Build.** Agents run in parallel in isolated git worktrees, each limited to its own files
   and tools. Assets go to a staging area and through automated checks.
4. **Review.** You accept, reject or send back each asset with a note.
5. **Merge.** Compile, tests, code health, golden images, licenses and save migrations are
   checked, then the feature is merged into your project — locally, with one-click undo.

For small tweaks, **Quick Edit** skips the blueprint: one agent, a compile-checked diff, *Apply* or *Discard*.

## 🤝 Meet the team

<p align="center">
  <img src="docs/images/team.svg" width="100%" alt="The eight agent roles: Orchestrator, Ideation, Unity Systems, 3D Modeling, Animation, 2D and UI, Audio, QA">
</p>

| role | owns | example tools |
|---|---|---|
| **Orchestrator** | the plan: blueprints, task graph, routing | `game_context_snapshot`, `gdd_and_symbol_indexer` |
| **Ideation** | pitches, the design doc, balance, quests, level sketches | `balance_simulate`, `level_generate`, `progression_check` |
| **Unity Systems** | C# gameplay code, scenes, prefabs, packages | `unity_compile`, `unity_prefab_wire`, `unity_run_tests`, `tweak_set` |
| **3D Modeling** | models, materials, shaders, lighting, terrain | `blender_batch`, `model_from_image`, `material_generate`, `terrain_build` |
| **Animation** | rigs, clips, animators, cameras, cutscenes, lip-sync | `auto_rig`, `retarget`, `animator_build`, `cutscene_build` |
| **2D & UI** | sprites, icons, UI screens, VFX | `sprite_tool`, `image_generate`, `ui_screen_generate`, `vfx_build` |
| **Audio** | sound effects, music, voice, mastering, dubbing | `sfx_generate`, `audio_generate`, `music_build`, `voice_dub` |
| **QA & Telemetry** | tests, playtests, performance, accessibility | `unity_input_replay`, `unity_play_step`, `golden_capture`, `accessibility_audit` |

Every role has its own instructions (`.gamedev-agent/<role>/AGENT.md`), memory, write allowlist
and tool allowlist — see [docs/project-layout.md](docs/project-layout.md).

<a id="features"></a>

## 🎮 Features

<table>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/design.svg" width="24" alt="" align="top"> Design &amp; narrative</h3>
      <ul>
        <li>Pitches, a living design doc and a searchable decision log</li>
        <li>ink dialogue with lints, line ids, voices and subtitles</li>
        <li>Quest graph with soft-lock detection</li>
        <li>Balance sheets with a Monte Carlo economy simulator</li>
        <li>UI flow designer, tutorial generator, game jam mode</li>
      </ul>
      <a href="docs/FEATURES.md#design">More →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/code.svg" width="24" alt="" align="top"> Code &amp; systems</h3>
      <ul>
        <li>Quick Edit, voice prompts and a chat inside the Unity Editor</li>
        <li>Starter kits: controllers, saves, menus, inventory, multiplayer</li>
        <li>Live tweak panel, game-feel toolkit and a jump-arc tuner</li>
        <li>Designers for cameras, abilities, items, enemy AI, difficulty</li>
        <li>Plugins, per-role model routing, local models</li>
      </ul>
      <a href="docs/FEATURES.md#code">More →</a>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/art.svg" width="24" alt="" align="top"> Art, VFX &amp; animation</h3>
      <ul>
        <li>Free CC0 libraries first, generation when you want it</li>
        <li>Concept art and textures, image → 3D with Blender clean-up</li>
        <li>PBR materials, shaders, particle VFX presets</li>
        <li>Auto-rig, retarget, animator controllers, cutscenes</li>
        <li>Lip-sync, 2D frame animation and spritesheets</li>
        <li>Scene dressing, ragdolls, cloth and destructible props</li>
        <li>Local texture upscaling; licensed models from Sketchfab &amp; Poly Pizza</li>
      </ul>
      <a href="docs/FEATURES.md#art">More →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/audio.svg" width="24" alt="" align="top"> Audio &amp; music</h3>
      <ul>
        <li>Adaptive music: stem layers, states, beat-synced transitions</li>
        <li>A full Music tab with live mixing and Play Mode control</li>
        <li>Procedural and AI sound effects, music and voice</li>
        <li>Loudness mastering and loop checks on everything</li>
        <li>Localized voice dubbing</li>
        <li>Surface-aware footsteps and impacts, reverb zones</li>
      </ul>
      <a href="docs/FEATURES.md#audio">More →</a>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/levels.svg" width="24" alt="" align="top"> Levels &amp; environment</h3>
      <ul>
        <li>Level generator with pacing and reachability checks</li>
        <li>Sketch a level, or import a photo of a paper drawing</li>
        <li>Terrain builder with erosion, biomes and scatter</li>
        <li>Lighting moods, probes and bakes</li>
        <li>Playtest heatmaps over a top-down map</li>
        <li>Weather, day/night &amp; water, and a vehicle tuner</li>
      </ul>
      <a href="docs/FEATURES.md#levels">More →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/qa.svg" width="24" alt="" align="top"> QA &amp; performance</h3>
      <ul>
        <li>Record playtests and turn them into regression tests</li>
        <li>An AI playtester that plays your game and files bugs</li>
        <li>Golden-image tests, soak tests, crash import</li>
        <li>Accessibility audit, code health, architecture rules</li>
        <li>Performance history and an auto-fixer that measures</li>
        <li>Localization visual QA for every screen and language</li>
      </ul>
      <a href="docs/FEATURES.md#qa">More →</a>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/ship.svg" width="24" alt="" align="top"> Ship &amp; publish</h3>
      <ul>
        <li>Desktop, Android, iOS and WebGL builds with a local preview</li>
        <li>itch.io and Steam publishing with a dry run first</li>
        <li>Steam achievements, cloud saves and Workshop</li>
        <li>Store-page kit, devlog drafts, localization</li>
        <li>CI for your game, license audit and credits screen</li>
        <li>Release manager with a go/no-go checklist</li>
      </ul>
      <a href="docs/FEATURES.md#ship">More →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/workflow.svg" width="24" alt="" align="top"> Team &amp; workflow</h3>
      <ul>
        <li>Backlog and autopilot that respects your gates</li>
        <li>Smart three-way merge for scenes and prefabs</li>
        <li>Agent run timeline with "fork from here"</li>
        <li>Token budgets, usage dashboard, remote runners</li>
        <li>Team review through GitHub pull requests</li>
        <li>Agent review: how each role performs, with proposals you approve</li>
        <li>Multi-project workspace with a shared asset library</li>
      </ul>
      <a href="docs/FEATURES.md#workflow">More →</a>
    </td>
  </tr>
</table>

<p align="center"><b>→ The full catalog lives in <a href="docs/FEATURES.md">docs/FEATURES.md</a>.</b></p>

## 🎬 A day in the studio

*An example of how one request flows through the studio.*

> **You:** "Add a double jump with dust puffs and a sound."

1. **Router → Orchestrator.** It's a full feature. The Orchestrator reads your project
   (`game_context_snapshot`), finds your `PlayerController`, and drafts a blueprint: a
   double-jump task for **Unity Systems**, a dust-puff effect for **2D & UI**, a jump sound for
   **Audio**, and Play Mode tests for **QA**.
2. **🛑 Tier-1 gate.** You read the blueprint and add a constraint — "keep coyote time working" — then approve.
3. **Agents get to work** in their own worktrees:
   - Unity Systems adds the second jump, compiles in your Editor and fixes its own errors.
   - 2D & UI picks the *dust puff* VFX preset, tunes it to your style bible and builds the prefab.
   - Audio generates a short "whoosh" with the free procedural generator and masters it.
4. **🛑 Tier-2 gate.** The effect and the sound appear in the Review queue with previews. You
   send the sound back with "a bit softer" and accept the effect.
5. **QA** writes a Play Mode test, replays an input recording that double-jumps over a gap,
   and checks the frame budget.
6. **Merge gates** run — compile, tests, code health — and you click **Merge into my project**.
   You tweak the jump height live in the Tweak tab, then keep the value.

## 📸 Screenshots

<!--
Maintainers: drop real captures here and they will show up below once referenced:
  docs/images/screenshots/studio-overview.png   (main window with agent lanes)
  docs/images/screenshots/blueprint-gate.png    (Tier-1 gate with a blueprint)
  docs/images/screenshots/review-queue.png      (Tier-2 asset review with previews)
  docs/images/screenshots/music-tab.png         (adaptive music editor)
  docs/images/screenshots/unity-window.png      (Agent Studio window inside Unity)
  docs/images/screenshots/demo.gif              (30-second end-to-end demo)
-->

Screenshots and a demo GIF are coming with the first public release.

<a id="quick-start"></a>

## 🚀 Quick start

**Download** the latest build from [Releases](https://github.com/SirQuackyy/MAGS/releases)
(`gamedev-studio-windows-x64.zip`, `gamedev-studio-macos-arm64.zip`, `gamedev-studio-linux-x64.tar.gz`),
or **build from source**:

```powershell
# Windows 10/11 — installs prerequisites, builds, adds shortcuts, launches
powershell -ExecutionPolicy Bypass -File tools\install.ps1
```

```sh
bash tools/install.sh          # macOS 12+ (Apple Silicon)
bash tools/install-linux.sh    # Linux x86_64 (Wayland or X11)
```

**You'll need**

- A ChatGPT plan that includes Codex, and the Codex CLI (the app can install it and sign you in)
- Unity Hub and a Unity Editor — 2022.3 LTS or Unity 6
- Git + Git LFS
- Optional: Blender (models, rigs, LODs), ElevenLabs / OpenAI / Tripo API keys for generation,
  Ollama or LM Studio for local models

**First run.** A short **studio tour** walks you through it: sign in to ChatGPT, create a game
with **New Game Project** (or point it at an existing Unity project and click **Initialize**), run
the **Doctor**, pick a starter kit and, if you like, send a first feature. *Setup → Install
everything missing* shows every command before it runs. After that the app opens on **Home**,
which lists what needs you and suggests the next step; every tab has a **?** guide, and
**Ctrl/Cmd+K** searches tabs, actions, features, docs and your project's assets.

The full guide — with every file location — is in [docs/SETUP.md](docs/SETUP.md).

<a id="safety"></a>

## 🔒 Safety & privacy

- **No network listeners.** The Unity bridge is a file mailbox inside your project's `Library/`
  folder, MCP runs over stdio, and Blender and local models are reached as loopback clients.
  The only exception is the WebGL preview, which listens on 127.0.0.1 while it is open.
- **Your keys stay in your OS keychain** (Windows Credential Manager / macOS Keychain) and are
  never written into project files or logs.
- **Human-only actions:** publishing, GitHub writes, secret values, installs, trusting SSH hosts
  and destructive undo always need your click. Agents can only prepare or dry-run them.
- **Scoped agents:** every role has its own write and tool allowlists, and outputs are
  checked again before anything merges.
- **Budgets:** token caps per feature, per day and per autopilot run pause agents with a banner.
- **Consent per machine** before any third-party tool or skill is installed, with pinned
  versions and checksums.
- **Local git only:** merges never push. Pull requests open only when you click *Open PR*.

<a id="docs"></a>

## 📚 Documentation

| | |
|---|---|
| [Setup](docs/SETUP.md) | install, first run, where everything lives |
| [Features](docs/FEATURES.md) | the full feature catalog |
| [Project layout](docs/project-layout.md) | folders, roles, write allowlists, tools |
| [Unity bridge protocol](docs/agentbridge-protocol.md) | the Editor mailbox and its commands |
| [Shipping](docs/SHIPPING.md) | builds, WebGL preview, publishing, GitHub sync, team review |
| [Releasing](docs/RELEASING.md) | cutting signed releases of the studio itself |
| [Plugins](docs/plugins.md) | custom roles, tools and gates |
| [Budgets](docs/budgets.md) · [Local models](docs/local-models.md) · [Remote runners](docs/runners.md) | cost and compute |
| [Narrative](docs/narrative.md) · [UI flow](docs/ui-flow.md) · [Items](docs/items.md) · [Jam mode](docs/jam.md) | design tools |
| [Adaptive music](docs/adaptive-music.md) · [Lip-sync & dubbing](docs/lipsync-and-dubbing.md) | audio |
| [Cutscenes & heatmaps](docs/cutscenes.md) · [Cameras & abilities](docs/cameras-and-abilities.md) · [Enemy AI](docs/enemy-ai.md) · [Feel tuner](docs/feel-tuner.md) | gameplay |
| [Golden & soak tests](docs/golden-and-soak.md) · [Accessibility & store kit](docs/accessibility-and-store-kit.md) · [Devices & Steam](docs/devices-and-steam.md) | QA and platforms |
| [Game CI & licenses](docs/game-ci-and-licenses.md) · [Upgrades](docs/UPGRADES.md) · [Scene merge & devlog](docs/scene-merge-and-devlog.md) | maintenance |

<a id="roadmap"></a>

## 🗺️ Roadmap

- **Now:** hands-on testing with real Unity projects, live Codex sessions, Blender and the paid
  APIs, and fixing what that turns up.
- **Next:** screenshots and a demo, a navigation overhaul for the growing number of tabs, a
  guided first-run tour, a release manager with a go/no-go checklist, and more world-building kits.
- **Later:** signed and notarized releases by default, and more engines and platforms based on feedback.

Ideas and bug reports are welcome in [Issues](https://github.com/SirQuackyy/MAGS/issues).

## 🛠️ Contributing

```sh
cargo test --workspace            # the full Rust test suite
tools/win-check/check.sh --tests  # type-check every crate for Windows from Linux/macOS
```

The Unity C# is checked by `tools/unity-check/` (a static API check, plus a real compile against
three Unity versions in [`unity-csharp.yml`](.github/workflows/unity-csharp.yml)). The toolchain is
pinned in `rust-toolchain.toml`. Please keep new features usable both from the UI and by the
agents, and add tests for the logic behind them.

## 🙏 Acknowledgements

Built on [gpui](https://gpui.rs) from the Zed team and on OpenAI's
[Codex](https://github.com/openai/codex) app-server. Free assets come from
[Poly Haven](https://polyhaven.com) and [ambientCG](https://ambientcg.com) (CC0). The studio
integrates with [Blender](https://www.blender.org), inkle's [ink](https://www.inklestudios.com/ink/),
Unity's Netcode for GameObjects, [GameCI](https://game.ci), [Steamworks.NET](https://steamworks.github.io),
[meshoptimizer](https://github.com/zeux/meshoptimizer), [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
and [Aseprite](https://www.aseprite.org), among others — see `Docs/CREDITS.md` in generated projects.

Unity is a trademark of Unity Technologies. Blender is a trademark of the Blender Foundation.
Codex and ChatGPT are trademarks of OpenAI. Steam is a trademark of Valve. This project is not
affiliated with or endorsed by any of them.

## 📄 License

GameDev Agent Studio is licensed under the [Apache License 2.0](LICENSE) — see also [NOTICE](NOTICE).

Code the studio copies into **your** project — the Unity bridge package (Editor-only) and the
starter kits / generated templates (these ship in your player build) — is covered by the same
license. The Licenses tab lists installed starter kits in your generated `Docs/LICENSES.md` and
credits screen, so you can include the Apache-2.0 notice with your game like any other third-party
component. Third-party tools and assets the studio downloads at your request keep their own
licenses (also tracked by the Licenses tab).
