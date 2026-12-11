# Upgrades tab: Unity upgrades and dependency updates

Both features work like Quick Edits. The changes land on `studio/<idea>/integration` in a
separate worktree. You check them with **Review changes**, then **Apply** or **Discard**.
Nothing touches your project before you click Apply.

Upgrade and update worktrees resolve their own packages. They never share your project's
`Library/PackageCache` (marker file `.gamedev-studio/isolated-package-cache`), so Package
Manager can't rewrite your cache for other versions. The cost is that the first import in
these worktrees is a full one.

## Unity upgrade assistant

**Starting an upgrade:** click **Upgrade to Unity X**. The list shows the installed Editors
that are newer than the version in `ProjectSettings/ProjectVersion.txt`. To get a different
version, type it, click **Install via Hub/CLI…** and confirm. This uses the Unity CLI if you
have it, otherwise Unity Hub.

The upgrade then runs these steps:

1. **Integration worktree.** The studio rewrites `ProjectVersion.txt`. It drops the old
   changeset line, which the new Editor writes back. It also raises every registry
   dependency that the target Editor ships a newer version of, using the Editor's
   `BuiltInPackages` and offline tarballs. It never lowers a version. This is committed.
2. **Headless open.** The studio opens the project once with the target Editor:
   `-batchmode -nographics -quit -accept-apiupdate -projectPath <worktree> -logFile …`.
   The API Updater rewrites obsolete calls and the Editor migrates project settings. The
   changed files are classified from `git status` and committed. The Editor.log is parsed for
   compile errors, obsolete-API warnings, Package Manager resolution errors and licence
   errors. The time limit is 90 minutes; the Editor is killed after that.
3. **Unity Systems task.** One Unity Systems task gets the remaining errors and a short table
   of known Unity 6 obsoletions (`upgrade::KNOWN_OBSOLETIONS`). It fixes what lies inside its
   write area and calls `unity_compile` until there are 0 errors. It runs the EditMode and
   PlayMode tests and ends with fixed-format result lines. While it works, Unity tools in its
   worktree use the target Editor (`.gamedev-studio/unity-editor.json`).
4. **Report.** The studio writes `.gamedev-studio/upgrades/<idea>.md`. It covers packages
   changed, API Updater edits, settings migrations, compile errors before and after, test
   counts, manual fixes needed (for example code in `Assets/Plugins`) and warnings.

**After Apply:** the studio re-detects the Editor, so the project opens with the new version.

The upgrade does not use the `studio/upgrade-<version>` branch named in the spec. It uses an
idea-based integration branch so the existing review → merge flow works unchanged.

## Dependency update bot

**Check now**, or once a week when the project opens. The weekly check is on by default; turn
it off with `[maintenance] weekly_check = false` in `.gamedev-agent/project.toml`. A check only
reads:

- **Unity registry and scoped registries** such as OpenUPM:
  `GET <registry>/<package>` returns npm-style JSON. Versions are filtered by each version's
  `unity` / `unityRelease` minimum against the project's Editor, and deprecated versions are
  skipped. Packages that the Editor bundles are left to the upgrade assistant.
- **Git packages pinned to a tag:** `git ls-remote --tags --refs <url>`. Only newer tags of
  the same family count, so `v1.2.3` is compared with `v…` and `upm/…` with `upm/…`. Packages
  that follow a branch or are pinned to a commit are listed as not checked.
- **NuGetForUnity:** `Assets/packages.config` against the nuget.org v3 flat container,
  `https://api.nuget.org/v3-flatcontainer/<id>/index.json`.

**Policy:** a stable patch or minor release counts as **safe**. Majors (including 0.x minors)
and pre-releases need you to pick them. Each update shows its changelog link (Unity
changelog page, GitHub releases or compare, nuget.org page) and the first lines of its notes.

**Queueing:** **Queue N safe updates** or **Queue selected** adds one backlog item,
`deps-update: <bundle>`. The autopilot runs it like any other item. **Run selected now**
starts it immediately. To queue the safe bundle after each weekly check, set
`[maintenance] auto_queue_safe = true`.

**Each run:**

1. The studio edits `manifest.json` / `packages.config` in a worktree, keeping formatting and
   key order, and commits.
2. A Unity Systems task compiles, fixes fallout from API changes and runs the EditMode and
   PlayMode tests.
3. You Review and Apply the result. If **Playtests → Replay after merge** is on, your recorded
   playtests replay after you Apply.

### Studio pins (report only)

The check also compares the studio's own pinned downloads and repositories with upstream:
gltfpack, Aseprite, PixelFX, the remote skills and butler. It uses `git ls-remote` against
GitHub.

- **gltfpack: Make patch.** The studio downloads the new release zips for Windows and macOS.
  It verifies them: HTTPS only, served from github.com or GitHub's release-asset hosts,
  100 MB cap, and the expected executable must be inside. It then writes a PR-ready
  `git apply` patch for `crates/studio-core/src/capabilities.rs` with the new SHA-256 values
  into `<studio data>/pin-updates/`. The patch is never applied automatically.
- **Commit and source-build pins** (tree hashes, Aseprite) are reported with a compare link
  and must be re-pinned by hand.
