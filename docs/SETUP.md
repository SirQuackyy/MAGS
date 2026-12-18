# Setting up MAGS

**MAGS — Multi Agent Game Studio.**

> **Internal names.** The product is called MAGS everywhere you see it, but a few technical
> identifiers keep their original names so existing installs, scripts and projects keep working:
> the binaries `gamedev-studio` / `gamedev-studio-mcp` (and the release archives
> `gamedev-studio-<platform>.zip|tar.gz`), the Rust crates, the config/data folder
> (`%APPDATA%\gamedev-studio`, `~/Library/Application Support/gamedev-studio`,
> `~/.config/gamedev-studio`), the Credential Manager / Keychain service name, the macOS bundle
> identifier `dev.gamedev-studio.app`, the Unity package id `com.studio.agentbridge`, the MCP server
> name and the `STUDIO_*` / `GDS_*` environment variables. The macOS app itself is `MAGS.app` (an
> older `GameDev Agent Studio.app` is renamed by the next in-app update).

Almost everything happens **inside the app** (Setup tab). This page lists the
same checklist so you know in advance what you will need to provide.

## 0. Install the app (once)

### Windows 10/11 (x64)

**Option A — prebuilt:** download `gamedev-studio-windows-x64.zip` from the
repository's Releases (built by `.github/workflows/release.yml`; CI artifacts from
`windows.yml`), unzip anywhere, run `gamedev-studio.exe`.

**Option B — from source:**

```powershell
powershell -ExecutionPolicy Bypass -File tools\install.ps1
```

It installs Git, Rust and the Visual Studio 2022 C++ Build Tools with winget
if missing, builds both executables, installs them to
`%LOCALAPPDATA%\gamedev-studio\app\`, adds Start Menu + Desktop shortcuts and
launches the app.

### macOS 12+ (Apple Silicon; Intel builds from source)

**Option A — prebuilt:** download `gamedev-studio-macos-arm64.zip` from the
Releases (`release.yml`; CI artifacts from `macos.yml`), unzip, and drag **GameDev Agent
Studio.app** to *Applications*. Releases are notarized once the maintainer has added the Apple
signing secrets (see [RELEASING.md](RELEASING.md)); until then the app is ad-hoc signed but not
notarized, so the first launch is blocked: right-click the app → **Open** → **Open**, or run once

```sh
xattr -dr com.apple.quarantine "/Applications/MAGS.app"
```

**Option B — from source:**

```sh
bash tools/install.sh
```

It checks for the Xcode Command Line Tools (opens Apple's installer if missing)
and Homebrew (https://brew.sh — paste the command shown there if you don't have
it), installs Rust via rustup if needed, builds both executables, bundles
`~/Applications/MAGS.app` (ad-hoc signed, so no Gatekeeper
prompt) and launches it.

On macOS the Setup tab uses **Homebrew** where Windows uses winget (e.g. `brew
install --cask codex unity-hub blender`, `brew install git-lfs python@3.13 ffmpeg
oxipng uv gh`), API keys go to the **Keychain** instead of Credential Manager,
builds produce `<Game>.app` (Build macOS app / Run game), and shortcuts use **Cmd**
instead of Ctrl.

### Linux (x86_64, Wayland or X11)

The v0.4.0 package targets glibc 2.39 or newer. Run `ldd --version` to check.
The published v0.2.0 Linux binaries require glibc 2.43. On an older distribution
use the source build below. Do not replace your system C library to install MAGS.

**Option A — prebuilt:** download `gamedev-studio-linux-x64.tar.gz` from Releases
(or the `linux` workflow's artifacts), then

```sh
tar -xzf gamedev-studio-linux-x64.tar.gz && bash gamedev-studio-linux-x64/install.sh
```

**Option B — from source:** `bash tools/install-linux.sh` (checks the compiler and the
desktop libraries and prints the exact `apt` / `dnf` / `pacman` line if any is missing,
then runs `cargo build --release --features gamedev-studio/linux-desktop`).

Both install to `~/.local/share/gamedev-studio/app/`, add an app-menu entry
(`~/.local/share/applications/gamedev-studio.desktop`) and a `~/.local/bin/gamedev-studio`
link; `--uninstall` removes them (settings and data stay). The GPU renderer needs a Vulkan
driver (`libvulkan1` + `mesa-vulkan-drivers` on Ubuntu).

**Linux dependencies**. Setup uses one detected system package manager (APT, DNF or
Pacman) and requires `/usr/bin/pkexec` with a desktop authorization agent. Review
the proposed steps and approve the system prompt to install missing Git, Git LFS,
Python 3, Blender or FFmpeg. Availability depends on your distribution and enabled
repositories. The Fedora build uses `ffmpeg-free`, which may lack some codecs.
If the manager is ambiguous or polkit is unavailable, install the listed dependencies
with your usual package manager and rescan. Python integrations use the MAGS virtual
environment. Debian and Ubuntu users with an existing Python may need `python3-venv`.

Install Codex and Unity Hub separately on Linux. The scanner checks
`~/Applications/Unity Hub.AppImage` and `/opt/unityhub/unityhub`, with Editors under
`~/Unity/Hub/Editor/<version>/Editor/Unity`. Sign in and activate your Unity license
in Hub. Linux keeps API keys in session memory. Audio preview is unavailable.

#### Managed Linux networks

If your network uses a private certificate authority, the Linux Studio media
client can read a **complete** administrator-provided PEM trust bundle from
`MAGS_MEDIA_CA_BUNDLE`. Use an absolute path outside the checkout and set the
variable only for processes that need it. This replaces the built-in Mozilla
roots for media requests, including authenticated providers. The normal
certificate and hostname checks stay enabled. Remove the variable to restore
the default. Never accept a certificate supplied by a project or an agent.

The HTTP client checks `ALL_PROXY` before `HTTPS_PROXY`. If both are configured,
select the approved HTTPS proxy for the media process. Keep `NO_PROXY` in place
for local connections. Pass these settings through the process launcher if it
filters environment variables. Do not put credentials in the project.

### Updates

**Settings → Updates** shows the installed version and checks GitHub for the latest
**stable** release (`SirQuackyy/MAGS` by default — change the repository there) at startup,
at most once a day, or when you click **Check now**. **Install update** (always a click; it
asks first while agents are running) downloads the archive for your platform into
`<data dir>/updates/` and verifies it against the release's `SHA256SUMS`. The staged
build verifies the expected projects and paints a hidden native window without
starting Studio or opening any project. If those checks pass, the current desktop
waits for active work to reach a checkpoint before installing the update and
restarting. The previous files stay available as `*.old-<time>` until the new
desktop opens its main window and verifies the expected projects. For development
builds run from a Cargo `target` folder, update with `git pull` and `cargo build`.

## 1. In-app Setup checklist (opens automatically on first run)

Click **Install everything missing** to install supported system and Python packages with one
confirmation (every command is shown before it runs), then work down the list.
Items marked *you do* need you to click or sign in somewhere else.

| # | Step | What the app does | What **you** provide / do | Where to get it |
|---|---|---|---|---|
| 1 | Codex CLI | `winget install OpenAI.Codex` | — | https://developers.openai.com/codex |
| 2 | Sign in with ChatGPT | starts `account/login/start` and opens your browser | *you do:* sign in with a ChatGPT **Plus / Pro / Business / Edu / Enterprise** account | https://chatgpt.com/pricing |
| 3 | Codex Windows sandbox | runs `windowsSandbox/setupStart` ("no admin" or "admin, stronger") | *you do:* accept the Windows prompt if one appears | https://developers.openai.com/codex/windows |
| 4 | Git + Git LFS | `winget install Git.Git`, `GitHub.GitLFS`, `git lfs install` | — | https://git-scm.com/ · https://git-lfs.com/ |
| 5 | Unity Hub / Unity CLI | `winget install Unity.UnityHub` (and the Unity CLI `Unity.CLI` when available) | *you do:* sign in with a **Unity ID** and activate a **Personal** license (Hub → Preferences → Licenses, or `unity auth login`) | https://unity.com/download · https://id.unity.com |
| 6 | Unity Editor | installs the newest 6000.x LTS (or the version your project needs) via the Unity CLI / Hub; the app picks the Editor matching `ProjectSettings/ProjectVersion.txt` automatically | — | https://docs.unity.com/en-us/unity-cli/use-unity-cli |
| 7 | Python launcher `py` | `winget install Python.Python.3.13` | — | https://www.python.org/downloads/windows/ |
| 8 | Blender (recommended) | `winget install BlenderFoundation.Blender` | — | https://www.blender.org/download/ |
| 9 | Blender MCP add-on (recommended) | `py -m pip install -U mcp-for-blender`, copies the add-on (`blender_mcp`), enables it headlessly, **Launch Blender + MCP** starts its server on `127.0.0.1:9876` (remote connections off) | — | https://github.com/ahujasid/blender-mcp |
| 10 | ffmpeg / oxipng / uv | `winget install Gyan.FFmpeg`, `Shssoichiro.Oxipng`, `astral-sh.uv` | — | https://ffmpeg.org/ · https://github.com/shssoichiro/oxipng · https://docs.astral.sh/uv/ |
| 11 | GitHub / GitLab CLI (optional, for PRs) | `winget install GitHub.cli` / `GLab.GLab`; **Log in** opens `gh auth login --web` | *you do:* approve the device code in the browser | https://cli.github.com/ · https://gitlab.com/gitlab-org/cli |
| 12 | API keys (optional) | stores them in **Windows Credential Manager** and injects them only into `codex app-server` | `TRIPO_API_KEY` (Tripo 3D) · `ELEVENLABS_API_KEY` (ElevenLabs) | https://platform.tripo3d.ai (API Keys page) · https://elevenlabs.io/app/settings/api-keys |
| 13 | Sculta (optional) | registers it as an MCP server for the 3D roles | Windows, macOS and Linux use Node.js 18+ to run the CLI and MCP server from a SHA-256 verified revision of wrong-nebula/sculta. Setup checks the WASM engine. No global npm install is needed. Rescan and regenerate the project MCP configuration after setup. Custom paths and arguments are preserved. | https://github.com/wrong-nebula/sculta |
| — | Bezi (optional) | — | *you do:* install Bezi's Unity package and sign in inside Unity | https://www.bezi.com/ |

Secrets appear in **Control Panel → Credential Manager → Windows
Credentials** as `<NAME>.gamedev-studio` (e.g. `TRIPO_API_KEY.gamedev-studio`).

## 2. Project

* **New game:** Setup → *New Game Project* → pick a folder, URP/HDRP/Builtin,
  Git LFS on/off and a **starter** (Empty, Third-person 3D, First-person 3D,
  Top-down 3D, Platformer 2D, Top-down 2D) → **Create project**. The app runs
  Unity's `-createProject`, adds URP/HDRP, Input System, Test Framework,
  Localization and Newtonsoft **at the versions bundled with that exact
  Editor** (registry versions only as a fallback), installs the studio bundle
  and the Unity bridge, commits the bundle, opens Unity and — once the bridge
  connects — creates the render-pipeline asset, enables the Input System,
  builds the `Assets/_Project/…` folders and a Main scene, then installs the
  starter kit and builds a playable starter scene. Press Play.
* **Existing game:** Setup → *Existing Unity project* → **Browse…** (or drag
  the project folder onto the window) → **Initialize Game Project**, then
  **Open in Unity** once so the bridge package compiles.

Agents work from your **last commit** (each one gets its own git worktree), so
commit your own work before starting a feature; the app warns you when there are
uncommitted changes, and **Commit studio bundle** appears if the rules/bridge
are not committed yet.

Starter kits can also be added later: Setup → **Starter kits** → *Install* or
*Install + scene* (files go to `Assets/_Project/Scripts/Starter/<Kit>/`; files
you edited are never overwritten).

## 2b. Capabilities & skills (per project)

Settings → **Capabilities & Skills** turns optional engines/tools on for *this* project
(stored in `.gamedev-agent/project.toml`, so the team shares the choice). Each one adds
Unity packages, native tools and **agent skills**, plus a routing rule in `GLOBAL_RULES.md`
("pathfinding → MUST use `recast-navigation`"), and the matching skills are attached to agent
turns automatically.

**Installed once per machine, switched on per project.** Tools (gltfpack, ImageMagick, Node,
Godot, uv, the pixelfx library, the Aseprite build, the Effekseer toolchain) and skills live
outside your projects — `%LOCALAPPDATA%\gamedev-studio\{bin,tools,build,skills}` and the
tools' own install folders — and are reused by every project. Enabling a capability in a second
project downloads nothing; it only switches it on (skills are handed to Codex from the shared
store). The only per-project part is the Unity packages, because Unity needs them inside the
project. Tool paths you pick (e.g. your own Aseprite.exe) are remembered for the machine, not
written into the committed `project.toml`. Put your own skills, or an edited copy of a studio
skill, in `<project>\.agents\skills\<name>\` to override the shared one for that project.

| Capability | What you get | Installs |
|---|---|---|
| Recast navigation | NavMesh/crowds without custom A* | `com.unity.ai.navigation` (or UniRecast `com.ikpil.unirecast#2026.1.137`) |
| Effekseer VFX | VFX authored as code → EffekseerCore build → filmstrip review → Unity | EffekseerForUnity 1.80.8 (git, pinned), the `effekseer-vfx` + `vfx-review` skills (kanaworksai-hue, MIT, pinned commit + content hash), Godot 4 + uv (winget), the skill's own setup (~250 MB) |
| meshoptimizer | `.glb` compressed with gltfpack on Accept & Import | gltfpack 1.3 (SHA-256 pinned), glTFast + meshopt.decompress (+ KTX optional) |
| pixelfx | 244 code-driven pixel effects (patch-gg/pixelfx, MIT) → sprite sheets → Unity clips | Node.js LTS (winget), pinned pixelfx copy (`PIXELFX_HOME`), its `pixelfx` skill |
| Jolt Physics *(experimental)* | deterministic / high-body-count physics | `com.seep.jolt#v0.6.0` |
| Aseprite CLI | headless sheet/tag exports | **built from source on your PC** (v1.3.18.6 + Skia m124; EULA allows personal-use builds; ~30 min; needs VS 2022 C++ tools, CMake, Ninja — installed if missing) |
| ImageMagick | URP/HDRP mask maps, normal-map flips, batch resizing | winget `ImageMagick.ImageMagick` |
| UniTask · VContainer | async/await and DI conventions for agents' C# | git packages pinned to 2.5.11 / 1.19.0 |
| Graphy | FPS/RAM overlay in play-mode checks | `com.tayx.graphy#v4.0.0` |
| Addressables | async content loading instead of Resources/ | `com.unity.addressables` (editor-matched) |

The first time you enable one on a machine, the app lists everything it will install or run
(URLs, versions, hashes, licenses) — **Enable & install** is the only click. After that it
re-syncs automatically whenever a project opens (idempotent). A project you clone with
capabilities already on never downloads anything until you confirm on your machine. New Game
Projects start with Recast, meshoptimizer and UniTask on. Disabling a capability removes its
skills (your own edits and skills are never touched) but leaves Unity packages in place.

Notes: Unity packages are added through the running Editor when it's open, otherwise to
`Packages/manifest.json` — use **Save point** so agent worktrees get them. Third-party skill
instructions to publish anything publicly (pixelfx's "publish on Patch") are overridden.

## 3. Where everything lives

Paths below are Windows; on macOS `%APPDATA%\gamedev-studio` and `%LOCALAPPDATA%\gamedev-studio`
are both `~/Library/Application Support/gamedev-studio`, the Unity Editor log is
`~/Library/Logs/Unity/Editor.log`, Editors live in `/Applications/Unity/Hub/Editor/<version>/Unity.app`,
and secrets are in **Keychain Access** (search `gamedev-studio`). On Linux config is
`~/.config/gamedev-studio`, data `~/.local/share/gamedev-studio` (app in `…/app`).

| What | Path |
|---|---|
| App config | `%APPDATA%\gamedev-studio\config.toml` |
| Toolchain config | `%APPDATA%\gamedev-studio\toolchain.toml` |
| App + MCP logs | `%LOCALAPPDATA%\gamedev-studio\logs\studio.log`, `mcp-<role>.log` |
| Installed app / tools | `%LOCALAPPDATA%\gamedev-studio\app\`, `…\bin\` |
| Updates | downloads + staging `%LOCALAPPDATA%\gamedev-studio\updates\<tag>\`, last check `…\updates\state.json`; repository + startup check in `config.toml` `[updates]` |
| Codex login | `%USERPROFILE%\.codex\auth.json` (global config `%USERPROFILE%\.codex\config.toml`) |
| Unity Editors | `C:\Program Files\Unity\Hub\Editor\<version>\Editor\Unity.exe` |
| Unity Editor log | `%LOCALAPPDATA%\Unity\Editor\Editor.log` (streamed into the app's event view) |
| Per project | `.codex\config.toml`, `.gamedev-agent\` (rules, style bible, memories), `.gamedev-studio\studio.db` (+ `index.db`, `previews\`, `refs\`), `worktrees\<role>-<idea>\`, `_Staging\<idea>\`, `Packages\com.studio.agentbridge\`, `Library\AgentBridge\heartbeat.json` |
| Unity window ↔ app | `Library\AgentBridge\requests\*.json` (from the Agent Studio window), `Library\AgentBridge\studio-status.json` (shown in it) |
| Reports / credits | `Docs\Reports\<date>.md` (autopilot session reports), `Docs\CREDITS.md` (CC0 / pack licenses of fetched assets — commit it with **Save point**) |
| Starter kits | `Assets\_Project\Scripts\Starter\<Kit>\` |
| Capabilities | per project: `.gamedev-agent\project.toml` (+ optional overrides in `.agents\skills\`); per machine (shared by all projects): skills `%LOCALAPPDATA%\gamedev-studio\skills\`, gltfpack `…\bin\`, pixelfx `…\tools\`, Aseprite + Skia `…\build\`, tool paths/consent in `%APPDATA%\gamedev-studio\config.toml` |
| Asset library | Settings → *Asset library*: your pack folders, plus (optional) `%APPDATA%\Unity\Asset Store-5.x`, `%USERPROFILE%\GameAssets`, `%USERPROFILE%\Downloads` |

The Setup tab shows all of these with ✓/· and opens any of them in Explorer on click;
**Copy diagnostics** puts versions, paths and statuses (secrets redacted) on the clipboard.

## 4. Making things

* **Prompt box** — type anything; ideas go to the Ideation agent, everything
  else gets a Feature Blueprint Card to approve.
* **Asset Forge** tab — one click for a 3D prop (or hero asset), a rigged
  character with a chosen clip set (Idle/Walk/Run/Jump/Attack/Hit/Death…), a
  modular environment kit, a UI screen, sprites/icons, an SFX pack or a music
  loop. Budgets, folders, checks and the right agents are filled in for you.
* **Reference images** — drag `.png/.jpg` concept art onto the window; they are
  attached to the next request (agents open them) and can be added to the Style
  Bible with one click.
* **Review** tab — 3D turntable / wireframe / skeleton / per-clip scrubber,
  audio waveform + loop test + LUFS, sprite inspector, UI at 4 aspect ratios.
  **Accept & Import** moves the asset into `Assets/_Project/…`, writes a stable
  `.meta` GUID and applies the right import preset (humanoid rig, loop clips,
  sprite/UI/audio settings).
* **Open in Unity** (top bar / per feature / per agent), **Build Windows (Dev)**
  and **Run game** are one click each.
* **Quick Edit** — start a prompt with `quick:` (or press ⚡ / Ctrl+Shift+Enter)
  for small tweaks: one agent, no blueprint gate, compile-checked, then
  *Apply to my project* or *Discard*.
* **Backlog / Autopilot** — queue requests (or *Plan backlog from GDD*) and let
  the autopilot work through them; its auto-approve/accept/merge rules are in
  Settings → Automation (all off by default). A report lands in `Docs/Reports/`.
* **Merge into my project** — finished features merge into your current branch
  locally (no push); **Undo merge** creates a revert commit. **Save point**
  (Ctrl+Shift+S) commits your own work so agents see it.
* **Inside Unity** — Window ▸ Studio ▸ **Agent Studio**: send prompts or quick
  edits, *Fix console errors*, *Explain selection*; right-click assets or
  GameObjects → Studio → *Ask agent* / *Make variant*; **Ctrl+Alt+B** files a bug
  report with a screenshot, the console tail and your note.
* **Free assets & no-key tools** — agents search Poly Haven / ambientCG (CC0)
  and your own packs before generating anything, make retro/UI SFX with
  `sfx_generate`, process sprites with `sprite_tool`, and run Blender headless
  (`blender_batch`) for Unity-ready FBX and LODs. Asset Forge has one-click
  templates for *Retro / UI SFX*, *PBR material / skybox* and *Level greybox*.
* **Ctrl+K** opens the command palette with every action.
* **Ship** tab: build for Windows/macOS/Linux/Android/iOS/WebGL (with Unity module status and
  "Install module"), preview WebGL builds on 127.0.0.1, publish to itch.io / Steam with a dry run
  first, and sync GitHub issues — see [SHIPPING.md](SHIPPING.md).


## 5. Let a project run unattended

1. Open a trusted project. In **Settings → Tool approvals**, select **Auto-accept all project tools**. The same control is available on the first approval banner. It applies immediately to pending calls and stays on for this project on this device. The top bar lets you turn it off.
2. For a queue of features, use **Backlog → Autopilot**. Enable automatic plan approval and automatic asset acceptance if you want the queue to advance through eligible reviews. Blueprints of any size can start. Set token caps in **Budget**. The local merge option is independent. A request sent straight from Home still follows its plan and review gates.
3. Keep Studio running and the machine awake. An Editor task also needs the correct licensed Unity version and an active Studio bridge. Watch **Activity** for automatic decisions. Open **Workflows → Details** to see the failed task ID and the reason the agent reported.

The switch covers MCP tool confirmations for the current role, consented plugins and the project's configured MCP servers. **Those calls can edit files, execute code and use provider credits.** Only connect trusted servers. The token budget does not cap third-party invoices. New or changed MCP configurations need a fresh opt-in. To refresh the selection, turn the switch off and on after reviewing the project configuration.

A tool confirmation grants no new sandbox permissions. Login flows, questions that need actual input, provider authorization, team checks, licensing and budget stops retain their own rules. Disabling auto-accept affects subsequent requests. Calls already sent may finish.

### Recover a blocked workflow

- A missed manual confirmation expires after five minutes. Enable auto-accept before retrying if you want the project to run unattended.
- If a required asset is missing, Studio gives the producer the asset ID and asks it to submit the existing output for review within the retry limit. A real pending review stays open. A plan with no producer needs correction.
- On Apple Silicon, check that Graphy has uGUI and Jolt uses a compatible native package. Save the repaired package files to a project save point before reusing an old worktree. Verify Unity compiles and the bridge is online.
- After resolving the reported error, select **Retry failed tasks**. Studio keeps completed tasks, reruns the failed chain and starts fresh agent threads. Check provider history before retrying an interrupted paid operation.

### Unity batch interruptions

A completed offline C# build cannot establish that Unity ran its own tests. Studio queues batch launches for the current OS user and limits import workers during verification. A quiet Editor can finish its import without an early idle interruption. Cancellation still works.

On Unix, a compile or console process killed with signal 9 before responding gets one retry with a single job worker. Studio keeps both logs under `.gamedev-studio/batch` in the affected worktree. A signal alone cannot identify the caller. Check available memory and the OS termination report, then open that worktree with the project's matching licensed Editor and let the AgentBridge connect. A live Editor in another directory cannot verify these changes. Check the test report before repeating interrupted tests. A killed verification never counts as a successful gate.

## Project sync and hosted fallback

MAGS runs locally unless a compatible adapter has been paired on this device. Pair a trusted project using the adapter’s setup command. Use the same pairing name and branch on a second device. Restart MAGS after registration. Open **Settings → Project sync** to start a session, run one exchange, or disconnect. Read the activity log for pairing, authentication and conflict status.

Sync can transfer project source, packages and assets. Back up edits and review both devices first. A conflicting edit requires reconciliation. Do not commit authentication files, service settings or personal logs to a game repository. Close an active session and disable its wrapper before upgrading an adapter with pinned binary hashes.

The desktop sends only a session action and the active project folder to the locally installed adapter. The adapter controls the enabled operations. A paired staging session can return a seeded BSP level or a block mesh when the necessary local tool is unavailable. It does not automatically retry a paid order, a denied action or a Unity test. Keep Unity on a licensed device. Auto-accept applies only to a trusted project and does not handle provider authorization or license agreements.
