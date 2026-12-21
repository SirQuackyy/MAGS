<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/banner-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/images/banner-light.svg">
  <img alt="MAGS — Multi Agent Game Studio. Your AI game-dev crew — you call the shots." src="docs/images/banner-dark.svg" width="100%">
</picture>

<p>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/windows.yml"><img alt="Windows CI" src="https://github.com/SirQuackyy/MAGS/actions/workflows/windows.yml/badge.svg"></a>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/macos.yml"><img alt="macOS CI" src="https://github.com/SirQuackyy/MAGS/actions/workflows/macos.yml/badge.svg"></a>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/linux.yml"><img alt="Linux CI" src="https://github.com/SirQuackyy/MAGS/actions/workflows/linux.yml/badge.svg"></a>
  <a href="https://github.com/SirQuackyy/MAGS/actions/workflows/unity-csharp.yml"><img alt="Unity C# compile" src="https://github.com/SirQuackyy/MAGS/actions/workflows/unity-csharp.yml/badge.svg"></a>
</p>
<p>
  <img alt="Platforms" src="https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-8b5cf6">
  <img alt="Unity" src="https://img.shields.io/badge/Unity-2022.3%20%7C%206000.3%20%7C%206000.7-222c37">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-1.100.1-b7410e">
  <img alt="Status" src="https://img.shields.io/badge/editor-preview-ec4899">
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-10b981"></a>
</p>

**[What is MAGS?](#what-is-mags) · [Meet the crew](#crew) · [How it works](#how-it-works) · [Features](#features) · [Quick start](#quick-start) · [Safety](#safety) · [Docs](#docs)**

</div>

<a id="what-is-mags"></a>

## MAGS 1.0

MAGS is a local-first game studio for Unity. The desktop app connects to your Unity Editor and local Codex session. The redesigned editor is a preview. Launch with `MAGS_EDITOR=1` to open Studio from Home. Unset the flag to return to the classic shell.

> [!IMPORTANT]
> The project's hosted MAGS AWS services are being retired. Account sign-in through those services, cross-device cloud sync, hosted workers and remote cloud review depend on a running deployment. Local desktop workflows, an attached Unity Editor and Companion's offline features can still be used with their own prerequisites. The cloud documentation describes the service architecture and its setup requirements.

## 👋 What is MAGS?

**MAGS stands for _Multi Agent Game Studio_.** It's a native desktop app for Windows, macOS
and Linux that turns your Codex subscription into a small game-dev crew for **Unity**.

The [iPhone and iPad companion](ios/README.md) can generate and playtest levels offline. With a connected account and project, you can follow desktop and hosted runs, inspect task and merge checks, and send supported review and recovery actions. Merge approval requires a current, shareable review. The 1.0 checkout includes build 137 and its shared build inputs. Installing on a physical device requires Apple signing and provisioning. The Companion guide also links to historical Simulator downloads.

You describe what you want — *"add a double jump with dust puffs and a sound"* — and a team of
specialist AI agents plans it, writes the C#, makes the art and audio, tests it in your open
Unity Editor and hands it back for review. **Project changes go through verification and your configured approval gates.**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/stats-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/images/stats-light.svg">
  <img alt="191 agent tools (MCP), 8 agent roles, a catalog of studio destinations and starter kits across three platforms" src="docs/images/stats-dark.svg" width="100%">
</picture>

## Redesigned desktop editor

| Workspace | What you can do |
|---|---|
| **Scene and Playtest** | Open the Hierarchy and Inspector beside Scene, work with transforms in the attached Unity Editor, and open split Scene and Game for playtesting. Hold the right mouse button and use WASD to move while looking around. Choose a camera still or **Open in Unity** when live capture is unavailable. |
| **Layouts and keyboard** | Keep a tool or preview alongside Scene. Use Studio, Playtest and Review layouts, and save and restore panel arrangements. The command palette opens with Ctrl/Cmd+K. In the redesigned profile, Ctrl/Cmd+Shift+P pauses and Ctrl/Cmd+Shift+S opens Save As. Scene edits use Unity's Undo stack. Text fields and captured Game input have their own focus rules. |
| **Project, asset previews and Forge** | Browse project files and staged output. Compare variants and inspect supported images, meshes, audio and video before choosing what to stage or approve. Supported controls vary by format and platform. Approval is scoped to the reviewed revision. |
| **Tools and Timeline** | Open tools in the workspace alongside Scene. Use contextual panels for tasks such as lighting, materials, animation, audio and Build Profiles. The Timeline tools work with supported Unity clips, tracks and signals. The animation-sheet preview lets you inspect frames alongside Scene. |
| **Workflow and Merge** | Follow Blueprint, task worktrees, QA and the review gates. Use Quick Edit for a single Apply or Discard decision. Merge verification is tied to an integration commit and the current project policy. |
| **Workspace and Companion** | Inspect Git, Git LFS, checkpoints, devices and jobs in Workspace. The Companion app can show supported check and approval actions when connected to a compatible deployment. See the feature-by-feature limits before relying on a phone workflow. |

The [editor checklist](docs/editor/overhaul-checklist.md) and [test ledger](docs/editor/ledger.md) record the exact tested revisions and which checks used fixtures, native GPUI or a live Unity Editor. Some macOS Scene tests exceeded 30 changed paints per second during continuous input. Results vary by layout and test, and sustained 30 fps across platforms and split Playtest remains unverified. Full inspector, shortcut, cloud and physical-device parity also remain open.

## ✨ Why MAGS

<table>
  <tr>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/gates.svg" width="56" alt=""><br>
      <b>🛂 You call the shots</b><br>
      <sub>Two approval gates: you sign off the plan before any code is written, and every model, sprite and sound before it is imported.</sub>
    </td>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/team.svg" width="56" alt=""><br>
      <b>🧑‍🤝‍🧑 A whole crew, on demand</b><br>
      <sub>Eight specialist agents. Only the ones a task needs are started, and each works in its own git worktree.</sub>
    </td>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/engine.svg" width="56" alt=""><br>
      <b>🎮 Unity-native</b><br>
      <sub>Agents drive your open Editor through a bridge package: compile, play, screenshot, run tests, wire prefabs — never raw YAML.</sub>
    </td>
    <td width="25%" valign="top" align="center">
      <img src="docs/images/icons/private.svg" width="56" alt=""><br>
      <b>🔒 Private by default</b><br>
      <sub>Local project work, OS credential storage for supported integrations, and optional local models.</sub>
    </td>
  </tr>
</table>

<a id="crew"></a>

## 🧑‍🚀 Meet the crew

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/crew-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/images/crew-light.svg">
  <img alt="The eight agent roles: Orchestrator, Ideation, Unity Systems, 3D Modeling, Animation, 2D and UI, Audio, QA" src="docs/images/crew-dark.svg" width="100%">
</picture>

<details>
<summary><b>Who owns what</b> — files and example tools per role</summary>

| role | owns | example tools |
|---|---|---|
| **Orchestrator** | the plan: blueprints, task graph, routing | `game_context_snapshot`, `gdd_and_symbol_indexer`, `release_status` |
| **Ideation** | pitches, the design doc, balance, quests, level sketches | `balance_simulate`, `level_generate`, `progression_check` |
| **Unity Systems** | C# gameplay code, scenes, prefabs, packages | `unity_compile`, `unity_prefab_wire`, `unity_run_tests`, `tweak_set` |
| **3D Modeling** | models, materials, shaders, lighting, terrain | `blender_batch`, `model_from_image`, `material_generate`, `terrain_build` |
| **Animation** | rigs, clips, animators, cameras, cutscenes, lip-sync | `auto_rig`, `retarget`, `animator_build`, `cutscene_build` |
| **2D & UI** | sprites, icons, UI screens, VFX | `sprite_tool`, `image_generate`, `ui_screen_generate`, `vfx_build` |
| **Audio** | sound effects, music, voice, mastering, dubbing | `sfx_generate`, `audio_generate`, `music_build`, `voice_dub` |
| **QA & Telemetry** | tests, playtests, performance, accessibility | `unity_input_replay`, `unity_play_step`, `golden_capture`, `accessibility_audit` |

Every role has its own instructions (`.gamedev-agent/<role>/AGENT.md`), memory, write allowlist
and tool allowlist — see [docs/project-layout.md](docs/project-layout.md). The Orchestrator gets a
generated catalog of every studio capability, so plans use the right specialist for each job.

</details>

<a id="how-it-works"></a>

## 🧭 How it works

<p align="center">
  <img src="docs/images/how-it-works.svg" width="100%" alt="Your idea goes to the Orchestrator, which drafts a Feature Blueprint. You approve it at the Tier-1 gate. Role agents then work in parallel, each in its own git worktree, using MCP tools, the Unity bridge and Blender. You review the produced assets at the Tier-2 gate, merge gates check compile, tests, code health, golden images and licenses, and the feature is merged into your project.">
</p>

| | step | what happens |
|:-:|---|---|
| 🧠 | **Plan** | A router decides what kind of request it is; the Orchestrator drafts a *Feature Blueprint* — tasks, roles, assets, tests — and the systems and QA agents critique it. |
| 🛂 | **Approve** | You can approve, revise or reject the blueprint. If automatic approval is enabled, MAGS still checks required dependencies and project policy before starting. |
| 🛠️ | **Build** | Independent tasks can run in parallel in isolated Git worktrees. Tasks with declared inputs wait for the required producer or approved artifact revision. Assets go to staging for automated checks and review. |
| 👀 | **Review** | You accept, reject or send back each asset with a note. |
| ✅ | **Merge** | MAGS checks the integration candidate against the project’s required gates. If a repair changes the candidate or the destination advances, verification runs again before publication. |

When a run is waiting, open its task or merge checks to see which dependency, resource or review it needs. MAGS can keep completed outputs and resume verification from their recorded revisions after a storage or worker interruption. Unity batch verification waits in a shared queue, and recovery keeps a held task visible with its next required action. See the [storage and recovery guide](docs/storage-management.md) and [execution evidence reference](docs/execution-evidence.md).

For small tweaks, **⚡ Quick Edit** skips the blueprint: one agent, a compile-checked diff, *Apply* or *Discard*.

## 🎬 A day in the studio

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/day-in-the-studio-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/images/day-in-the-studio-light.svg">
  <img alt="A day in the studio, in six panels: you ask, the Orchestrator plans and you approve the blueprint, the crew builds in parallel, you review art and audio, merge gates check everything, then you press Play." src="docs/images/day-in-the-studio-dark.svg" width="100%">
</picture>

<details>
<summary><b>The same request, step by step</b> — an example of how one feature flows through MAGS</summary>

> **You:** "Add a double jump with dust puffs and a sound."

1. **Router → Orchestrator.** It's a full feature. The Orchestrator reads your project
   (`game_context_snapshot`), finds your `PlayerController`, and drafts a blueprint: a
   double-jump task for **Unity Systems**, a dust-puff effect for **2D & UI**, a jump sound for
   **Audio**, and Play Mode tests for **QA**.
2. **🛂 Tier-1 gate.** You read the blueprint and add a constraint — "keep coyote time working" — then approve.
3. **The crew gets to work** in their own worktrees:
   - Unity Systems adds the second jump, compiles in your Editor and fixes its own errors.
   - 2D & UI picks the *dust puff* VFX preset, tunes it to your style bible and builds the prefab.
   - Audio generates a short "whoosh" with the free procedural generator and masters it.
4. **👀 Tier-2 gate.** The effect and the sound appear in the Review queue with previews. You
   send the sound back with "a bit softer" and accept the effect.
5. **QA** writes a Play Mode test, replays an input recording that double-jumps over a gap,
   and checks the frame budget.
6. **✅ Merge gates** run — compile, tests, code health — and you click **Merge into my project**.
   You tweak the jump height live in the Tweak tab, then keep the value.

</details>

<a id="features"></a>

## 🎮 Features

<table>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/design.svg" width="24" alt="" align="top"> Design &amp; narrative</h3>
      📘 living design doc &amp; decision log · 📜 ink dialogue with voices &amp; subtitles · 🗺 quest graph with soft-lock checks
      <details><summary>more</summary>
      <ul>
        <li>Balance sheets with a Monte Carlo economy simulator</li>
        <li>UI flow designer and tutorial generator</li>
        <li>Game jam mode with a scope cutter</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#design">Full list →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/code.svg" width="24" alt="" align="top"> Code &amp; systems</h3>
      ⚡ Quick Edit &amp; in-Editor chat · 🧰 29 starter kits · 🎚 live tweak panel &amp; game-feel toolkit
      <details><summary>more</summary>
      <ul>
        <li>Designers for cameras, abilities, items, enemy AI and difficulty</li>
        <li>Jump-arc tuner, save system with migrations, multiplayer kit</li>
        <li>Plugins, per-role model routing, local models, voice prompts</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#code">Full list →</a>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/art.svg" width="24" alt="" align="top"> Art, VFX &amp; animation</h3>
      🆓 CC0 libraries first · 🧊 image → 3D with Blender clean-up · ✨ PBR materials, shaders &amp; VFX
      <details><summary>more</summary>
      <ul>
        <li>Auto-rig, retarget, animator controllers and cutscenes</li>
        <li>Lip-sync, 2D frame animation and spritesheets</li>
        <li>Scene dressing, ragdolls, cloth and destructible props</li>
        <li>Local texture upscaling; licensed models from Sketchfab &amp; Poly Pizza</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#art">Full list →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/audio.svg" width="24" alt="" align="top"> Audio &amp; music</h3>
      🎼 adaptive music with a full Music tab · 🔊 procedural &amp; AI sound · 🎚 loudness mastering
      <details><summary>more</summary>
      <ul>
        <li>Stem layers, music states and beat-synced transitions</li>
        <li>Localized voice dubbing</li>
        <li>Surface-aware footsteps and impacts, reverb zones</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#audio">Full list →</a>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/levels.svg" width="24" alt="" align="top"> Levels &amp; environment</h3>
      🏗 level generator &amp; sketch-to-level · ⛰ terrain with erosion &amp; biomes · 🌦 weather, day/night &amp; water
      <details><summary>more</summary>
      <ul>
        <li>Lighting moods, probes and bakes</li>
        <li>Playtest heatmaps over a top-down map</li>
        <li>Vehicle kit with a live tuner</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#levels">Full list →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/qa.svg" width="24" alt="" align="top"> QA &amp; performance</h3>
      🤖 an AI playtester that files bugs · 🖼 golden-image &amp; soak tests · 🚀 a perf auto-fixer that measures
      <details><summary>more</summary>
      <ul>
        <li>Record playtests and turn them into regression tests</li>
        <li>Accessibility audit, code health, architecture rules, coverage map</li>
        <li>Crash import and localization visual QA</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#qa">Full list →</a>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/ship.svg" width="24" alt="" align="top"> Ship &amp; publish</h3>
      📦 desktop, Android, iOS &amp; WebGL builds · 🛫 itch.io &amp; Steam (dry run first) · ✅ release go/no-go checklist
      <details><summary>more</summary>
      <ul>
        <li>Steam achievements, cloud saves and Workshop</li>
        <li>Store-page kit, devlog drafts, localization</li>
        <li>CI for your game, license audit and a credits screen</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#ship">Full list →</a>
    </td>
    <td width="50%" valign="top">
      <h3><img src="docs/images/icons/workflow.svg" width="24" alt="" align="top"> Team &amp; workflow</h3>
      🧭 sidebar, Ctrl/Cmd+K search &amp; a Home dashboard · 🔀 smart scene merges · 📊 budgets &amp; usage
      <details><summary>more</summary>
      <ul>
        <li>Backlog and autopilot that respect your gates</li>
        <li>Agent run timeline with "fork from here", agent performance review</li>
        <li>Team review through GitHub pull requests, remote runners</li>
        <li>Multi-project workspace with a shared asset library</li>
      </ul>
      </details>
      <a href="docs/FEATURES.md#workflow">Full list →</a>
    </td>
  </tr>
</table>

<p align="center"><b>→ The full catalog lives in <a href="docs/FEATURES.md">docs/FEATURES.md</a>.</b></p>

## 📸 Screenshots

<!--
Maintainers: drop real captures here and they will show up below once referenced:
  docs/images/screenshots/studio-overview.png   (main window with agent lanes)
  docs/images/screenshots/blueprint-gate.png    (Tier-1 gate with a blueprint)
  docs/images/screenshots/review-queue.png      (Tier-2 asset review with previews)
  docs/images/screenshots/music-tab.png         (adaptive music editor)
  docs/images/screenshots/unity-window.png      (MAGS Agent Studio window inside Unity)
  docs/images/screenshots/demo.gif              (30-second end-to-end demo)
-->

The illustrations above show the workflow. The [editor test ledger](docs/editor/ledger.md) records native UI and live Unity verification by build.

<a id="quick-start"></a>

## 🚀 Quick start

**Download** a desktop archive and its `SHA256SUMS` from [GitHub Releases](https://github.com/SirQuackyy/MAGS/releases).
Check the release notes for the platforms available for that version. The 1.0 Windows
installer was withheld after the Windows CI suite failed. The source includes the Windows
build instructions below.

**Build from source** with the helper for your platform.

```powershell
# Windows 10/11 — installs prerequisites, builds, adds shortcuts, launches
powershell -ExecutionPolicy Bypass -File tools\install.ps1
```

```sh
bash tools/install.sh          # macOS 12+ (Apple Silicon) → ~/Applications/MAGS.app
bash tools/install-linux.sh    # Linux x86_64 (Wayland or X11)
```

**You'll need**

- A ChatGPT plan that includes Codex, and the Codex CLI (MAGS can install it and sign you in)
- Unity Hub and a compatible Unity Editor, such as 2022.3 LTS or Unity 6. Live editor-preview evidence uses Unity 6000.5.10f1 on Apple silicon with URP 17.5 and Input System 1.20.
- Git + Git LFS
- Optional: Blender (models, rigs, LODs), ElevenLabs / OpenAI / Tripo API keys for generation,
  Ollama or LM Studio for local models

**First run.** A short **studio tour** walks you through it: sign in to ChatGPT, create a game
with **New Game Project** (or point it at an existing Unity project and click **Initialize**), run
the **Doctor**, pick a starter kit and, if you like, send a first feature. *Setup → Install
everything missing* shows every command before it runs. After that MAGS opens on **Home**,
which lists what needs you and suggests the next step; every tab has a **?** guide, and
**Ctrl/Cmd+K** searches tabs, actions, features, docs and your project's assets.

The full guide — with every file location, and the few internal names that still say
`gamedev-studio` — is in [docs/SETUP.md](docs/SETUP.md).

<a id="safety"></a>

## 🔒 Safety & privacy

| | |
|:-:|---|
| 🔌 | **Local transport.** The Unity bridge uses a project-local command mailbox and a local binary frame transport for supported previews. MCP runs over stdio. WebGL preview binds to the loopback interface while open. |
| 🔑 | **Your keys stay in your OS keychain** (Windows Credential Manager / macOS Keychain) for the desktop integrations that use the credential store. |
| 🛂 | **Human-only actions:** publishing, GitHub writes, secret values, installs, trusting SSH hosts and destructive undo always need your click. Agents can only prepare or dry-run them. |
| 🧱 | **Scoped agents:** every role has its own write and tool allowlists, and outputs are checked again before anything merges. |
| 💸 | **Budgets:** token caps per feature, per day and per autopilot run pause agents with a banner. |
| 📌 | **Consent per machine** before any third-party tool or skill is installed, with pinned versions and checksums. |
| 🌿 | **Git review:** a local merge and an explicit remote publish are separate actions. Review the destination and candidate before publishing. |

<a id="docs"></a>

## 📚 Documentation

| | |
|---|---|
| [Editor checklist](docs/editor/overhaul-checklist.md) · [Evidence ledger](docs/editor/ledger.md) | preview coverage, revisions and remaining checks |
| [Tool workflows](docs/editor/tool-workflows.md) · [Shortcut evidence](docs/editor/shortcut-evidence.csv) · [Phone parity](docs/editor/phone-parity.md) | navigation, input and device support |
| [Cloud and iPhone](docs/cloud-sync.md) | setup, routing diagrams, tool coverage and two-way verification |
| [Blueprint scheduling](docs/blueprint-scheduling.md) | dependencies, approval and task readiness |
| [Storage and recovery](docs/storage-management.md) | Unity scratch space, wait states and safe recovery |
| [Setup](docs/SETUP.md) | install, first run, where everything lives |
| [Features](docs/FEATURES.md) | the full feature catalog |
| [Project layout](docs/project-layout.md) | folders, roles, write allowlists, tools |
| [Agent tool parity](docs/agent-tool-parity.md) | every studio action ↔ the agent tool that does it (or why it stays human-only) |
| [Unity bridge protocol](docs/agentbridge-protocol.md) | the Editor mailbox and its commands |
| [Shipping](docs/SHIPPING.md) | builds, WebGL preview, publishing, GitHub sync, team review |
| [Releasing](docs/RELEASING.md) | cutting signed releases of MAGS itself |
| [Plugins](docs/plugins.md) | custom roles, tools and gates |
| [Budgets](docs/budgets.md) · [Local models](docs/local-models.md) · [Remote runners](docs/runners.md) | cost and compute |
| [Narrative](docs/narrative.md) · [UI flow](docs/ui-flow.md) · [Items](docs/items.md) · [Jam mode](docs/jam.md) | design tools |
| [Adaptive music](docs/adaptive-music.md) · [Lip-sync & dubbing](docs/lipsync-and-dubbing.md) | audio |
| [Cutscenes & heatmaps](docs/cutscenes.md) · [Cameras & abilities](docs/cameras-and-abilities.md) · [Enemy AI](docs/enemy-ai.md) · [Feel tuner](docs/feel-tuner.md) | gameplay |
| [Golden & soak tests](docs/golden-and-soak.md) · [Accessibility & store kit](docs/accessibility-and-store-kit.md) · [Devices & Steam](docs/devices-and-steam.md) | QA and platforms |
| [Game CI & licenses](docs/game-ci-and-licenses.md) · [Upgrades](docs/UPGRADES.md) · [Scene merge & devlog](docs/scene-merge-and-devlog.md) | maintenance |

<a id="roadmap"></a>

## Known limits

The [release checklist](docs/editor/overhaul-checklist.md#stop-conditions-for-rollout) tracks editor migration, cross-platform usability, cloud recovery, and device coverage. Unity remains the authority for scene storage and changes. Keep a saved project and use **Open in Unity** for actions the preview does not expose.

## 🛠️ Contributing

```sh
cargo test --workspace --locked   # the full Rust test suite
tools/win-check/check.sh --tests  # type-check every crate for Windows from Linux/macOS
```

The Unity C# is checked by `tools/unity-check/` (a static API check, plus a real compile against
three Unity versions in [`unity-csharp.yml`](.github/workflows/unity-csharp.yml)). The toolchain is
pinned in `rust-toolchain.toml`. Please keep new features usable both from the UI and by the
agents (the parity tests will remind you), and add tests for the logic behind them.

## 🙏 Acknowledgements

Built on [gpui](https://gpui.rs) from the Zed team and on OpenAI's
[Codex](https://github.com/openai/codex) app-server. Free assets come from
[Poly Haven](https://polyhaven.com) and [ambientCG](https://ambientcg.com) (CC0). MAGS
integrates with [Blender](https://www.blender.org), inkle's [ink](https://www.inklestudios.com/ink/),
Unity's Netcode for GameObjects, [GameCI](https://game.ci), [Steamworks.NET](https://steamworks.github.io),
[meshoptimizer](https://github.com/zeux/meshoptimizer), [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
and [Aseprite](https://www.aseprite.org), among others — see `Docs/CREDITS.md` in generated projects.

Unity is a trademark of Unity Technologies. Blender is a trademark of the Blender Foundation.
Codex and ChatGPT are trademarks of OpenAI. Steam is a trademark of Valve. MAGS is not
affiliated with or endorsed by any of them.

## 📄 License

MAGS is licensed under the [Apache License 2.0](LICENSE) — see also [NOTICE](NOTICE).

Code MAGS copies into **your** project — the Unity bridge package (Editor-only) and the starter
kits / generated templates (these ship in your player build) — is covered by the same license. The
Licenses tab lists installed starter kits in your generated `Docs/LICENSES.md` and credits screen,
so you can include the Apache-2.0 notice with your game like any other third-party component.
Third-party tools and assets MAGS downloads at your request keep their own licenses (also tracked
by the Licenses tab).

<p align="center"><img src="docs/images/logo.svg" width="72" alt="MAGS mascot"><br><sub><b>MAGS</b> — Multi Agent Game Studio · made with 💜 for game devs</sub></p>
