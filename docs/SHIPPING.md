# Shipping: builds, WebGL preview, publishing, GitHub sync

Everything here lives in the app's **Ship** tab. Project settings are stored in
`.gamedev-agent/project.toml` (committed with the project) — **never any secret**.

## Build targets

Pick a target: Windows, macOS, Linux, Android, iOS or WebGL. The pick is remembered per
project and the main **▶ Build** button / `Ctrl+B` uses it. Each target builds into its own
folder under the build directory (default `Builds/`):

| Target | Output | Notes |
|---|---|---|
| Windows | `Builds/Windows/<Game>.exe` | |
| macOS | `Builds/macOS/<Game>.app` | |
| Linux | `Builds/Linux/<Game>.x86_64` | |
| Android | `Builds/Android/<Game>.apk` (or `.aab`) | Debug-signed unless a keystore is configured |
| iOS | `Builds/iOS/` (Xcode project) | Mac only; sign and run it from Xcode |
| WebGL | `Builds/WebGL/` (`index.html`, `Build/`) | Development = no compression; Release = Gzip + decompression fallback |

The tab shows which **Build Support modules** your Editor has (read from its
`PlaybackEngines` folder) and offers **Install module**, which runs
`unity install-modules --editor-version <v> -m <android|ios|webgl|…> --cm` with the Unity CLI
after you confirm (works for Editors installed by Unity Hub or the Unity CLI; otherwise add the
module in Unity Hub → Installs → ⚙ → Add modules).

**Signed Android builds** (optional): set `[build.android] keystore` / `key_alias`, and save
`ANDROID_KEYSTORE_PASS` / `ANDROID_KEYALIAS_PASS` in Toolchain → Secrets vault. Signed builds run
headless (close the Editor): the passwords are passed only as environment variables of that one
Unity process — never written to the project, the bridge mailbox or logs.

## WebGL preview

**Preview WebGL** serves `Builds/WebGL/` and opens your browser at `http://127.0.0.1:<port>/`.
This is the **only** listening socket the studio opens, and it is deliberately minimal:

* bound to `127.0.0.1` on a random free port — never `0.0.0.0` or a LAN address, so nothing
  off your computer can connect;
* requests must carry `Host: 127.0.0.1:<port>` or `localhost:<port>` (blocks DNS rebinding);
* `GET`/`HEAD` only, read-only, only files inside the build folder (`..`, backslashes, NUL and
  symlinks that leave the folder are refused);
* stops when you click **Stop preview** (or start a new preview) and when the app exits.

## Publishing (itch.io, Steam)

1. Install the uploaders from the Ship tab (shown and confirmed before anything runs):
   * **butler 15.32.0** (itch.io) — pinned SHA-256 per platform, installed into the studio's
     tools folder (`…/gamedev-studio/bin/butler/`).
   * **steamcmd** (Steam) — Valve's bootstrapper, pinned SHA-256 (Windows / macOS), installed
     into `…/gamedev-studio/bin/steamcmd/`. It updates itself on first run. If Valve replaces
     the archive the pin fails safely: get it from
     <https://developer.valvesoftware.com/wiki/SteamCMD> and put it on your PATH.
2. Fill in the settings (saved to `project.toml`):

   ```toml
   [publish]
   version = ""                  # empty = PlayerSettings bundleVersion
   [publish.itch]
   user = "you"
   game = "my-game"
   channels = { webgl = "html5" } # defaults: windows, mac, linux, android, html5
   [publish.steam]
   appid = 1000
   depots = { windows64 = 1001, macos = 1002 }
   branch = "beta"               # "default" cannot be set live by SteamPipe
   ```
3. Credentials, in Toolchain → Secrets vault (Credential Manager / Keychain):
   * `BUTLER_API_KEY` — itch.io → Settings → API keys. Given only to butler's environment when
     you publish.
   * `STEAM_USERNAME` — your Steam build account. The **password and Steam Guard code are typed
     in the Ship tab at publish time and never stored**; leave the password empty to reuse
     steamcmd's cached login.

   These names are *studio-only*: they are never injected into agent (Codex) environments, so
   no agent can publish on its own.
4. **Dry run** lists exactly what will be uploaded (folders, file counts, sizes, destinations),
   the commands (secrets shown as placeholders) and the generated Steam scripts
   (`.gamedev-studio/steam/app_build_<appid>.vdf`, `depot_build_<depot>.vdf`). Nothing is
   written or sent.
5. **Publish… → Upload now** runs `butler push <Builds/Target> <user>/<game>:<channel>
   --userversion <v>` per target and `steamcmd +login … +run_app_build <vdf> +quit`.
   Symbol files and Unity's `*_DoNotShip` / `*_ButDontShipItWithYourGame` folders are excluded.

**Release notes** are drafted from the features merged into your project since the last publish
(editable before publishing) and prepended to `Docs/CHANGELOG.md` after a successful upload.

## GitHub Issues / Projects sync

Uses your own `gh auth login` (the studio stores no GitHub token). Opt in per project:

```toml
[github]
repo = "owner/name"
sync_issues = false   # true = comment progress and close issues on merge
label = "studio"
# optional Projects v2 status field (ids from `gh project field-list`)
# project = { owner = "owner", number = 1, project_id = "PVT_…", status_field_id = "PVTSSF_…",
#             status_options = { approved = "…", pr_opened = "…", merged = "…" } }
```

* **Import labelled issues → Backlog** (explicit click; read-only on GitHub).
* **Create issue** next to a backlog item (explicit click).
* While **Sync issues** is on, the linked issue gets a comment when the blueprint is approved
  and when its PR is opened, and is closed with a comment when the feature is merged into your
  project (each stage once); with `project` configured, its Projects v2 status moves too.
  Nothing is written to GitHub while sync is off except the two buttons above.

## Team review mode (approvals through GitHub PR reviews)

Opt in per project (Ship tab → GitHub → Team review, or by hand). Needs `[github] repo` and an
`origin` remote on GitHub that you can push to:

```toml
[team]
enabled = false                  # nothing is pushed or posted while false
reviewers = ["alice", "bob"]     # GitHub logins; empty = anyone with write access
required_approvals = 1
allow_self_approval = true       # your own `/approve` comment counts (GitHub won't let you approve your own PR)
on_changes_requested = "revise"  # "revise" = re-draft with the review text as constraints; "reject"
merge_blueprint_doc = false      # merge approved blueprint PRs (Docs/blueprints/<idea>.md) instead of closing them
draft = true                     # open blueprint/asset PRs as drafts
```

* **Tier 1:** when a blueprint is ready, the studio pushes `studio/<idea>/blueprint` (one file:
  `Docs/blueprints/<idea>.md`, committed without touching your working tree) and opens a PR
  "Blueprint: …" requesting the reviewers. It polls the PR every ~60 s (or **Refresh**):
  enough distinct approvals → the gate is approved and agents start; *Request changes* → a revision
  with the review text as constraints, pushed to the same PR (older reviews stop counting); a
  `/reject <reason>` comment rejects. The latest review per reviewer wins, dismissed reviews don't
  count, and reviews/commands from people who aren't reviewers are ignored. The PR is closed
  (not merged, unless `merge_blueprint_doc`) once the gate is decided.
* **Tier 2:** staged assets are posted to a PR on `studio/<idea>/assets` with thumbnails (images
  and gate previews up to 5 MB each, pushed under `_Review/<idea>/`). Reviewers comment
  `/approve #12`, `/reject #12 too noisy`, `/send-back #12 make the blade longer` or `/approve-all`
  (assets can also be named by file name). Every decision is logged on the PR and in the gate
  history; the PR closes when all posted assets are decided.
* **Feature PR:** *Open PR* requests the reviewers, and **Merge into my project** stays blocked
  until the PR is approved (your rule above, or GitHub's own required reviews).
* **Owner override:** the studio's own Approve / Reject / Tier-2 buttons and **Owner override &
  merge** keep working; each use is recorded on the PR. Autopilot never auto-approves blueprints
  or auto-accepts assets while team review is on.

## What you need

| For | Account / tool |
|---|---|
| itch.io | itch.io account + API key (`BUTLER_API_KEY`) and a game page |
| Steam | Steamworks partner account, App ID + depot IDs, a build account (`STEAM_USERNAME`) with Steam Guard |
| Android | Unity Android Build Support (+ SDK/NDK/OpenJDK child modules); optional upload keystore |
| iOS | a Mac with Xcode and an Apple Developer account for signing |
| WebGL | Unity WebGL Build Support |
| GitHub sync | GitHub CLI `gh` signed in (`gh auth login`); `project` scope for Projects v2 (`gh auth refresh -s project`) |
| Team review | `gh auth login`, push access to `origin`; reviewers need a GitHub account with read access to the repo (write access if `reviewers` is empty) |
