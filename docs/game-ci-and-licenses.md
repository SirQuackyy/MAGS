# Game CI and the license audit

## Game CI tab — GitHub Actions for your game

The **Game CI** tab writes GitHub Actions workflows that test and build *your game's* repository
with [GameCI](https://game.ci/docs/github/getting-started) (docs "v4 (current)"):

| file | runs on | does |
|---|---|---|
| `.github/workflows/game-ci.yml` | pushes to the configured branches, pull requests, manual runs | EditMode + PlayMode tests (`game-ci/unity-test-runner`, Linux — GameCI tests only run on Linux hosts), then one build job per target (`game-ci/unity-builder`), builds uploaded as artifacts |
| `.github/workflows/game-release.yml` (optional) | tags `v*` | builds every target, attaches zips to a GitHub Release (`gh release create`), optionally pushes to itch.io with butler |

Settings live in `.gamedev-agent/project.toml`:

```toml
[game_ci]
targets = ["windows64", "webgl"]   # windows64 | macos | linux64 | android | ios | webgl
license = "personal"               # personal | pro | server
license_server = ""                # https URL when license = "server"
tests = true
test_mode = "all"                  # all | editmode | playmode
checks = false                     # publish test results as a check run (adds checks: write)
# il2cpp = true                    # unset = read ProjectSettings scriptingBackend
# lfs = true                       # unset = detect from .gitattributes
branches = ["main"]
project_path = ""                  # Unity project folder inside the repo ("" = root)
release = false
itch = false                       # needs [publish.itch] user/game
android_signing = false
retention_days = 14
```

What the generator does for you:

* `unityVersion` stays `auto`, so GameCI reads `ProjectSettings/ProjectVersion.txt` on every run
  (the header comment shows the version + changeset found today).
* `Library/` is cached per target, keyed by a hash of `Assets/`, `Packages/` and `ProjectSettings/`.
* Git LFS repos get GameCI's LFS recipe (object list → `.git/lfs` cache → `git lfs pull`).
* Mono builds of every platform run on Linux runners; IL2CPP desktop builds run on
  `windows-2022` / `macos-latest` (GameCI: IL2CPP needs the target's own OS — those runners use
  2× / 10× the Actions minutes).
* Android builds free disk space first and use `androidAppBundle` when `[build.android]
  app_bundle = true`; signing reads `ANDROID_KEYSTORE_*` secrets on the Android step only.
* iOS exports the Xcode project (signing needs a Mac with your Apple team).
* Steam uploads stay manual in **Ship → Publish** (steamcmd needs your Steam Guard login).

**Write & commit** writes the files and commits only those paths on your current branch. The
studio never pushes — push when you're ready and GitHub runs the workflow. **Latest runs** reads
`gh run list` / `gh run view --json jobs` (read-only) and shows a badge per job.

### Security

* **Secrets.** The workflows only reference GitHub secrets you add yourself:
  Personal license → `UNITY_LICENSE` (the whole `Unity_lic.ulf`), `UNITY_EMAIL`,
  `UNITY_PASSWORD`; Plus/Pro → `UNITY_SERIAL`, `UNITY_EMAIL`, `UNITY_PASSWORD` (GameCI activation
  docs); itch.io → `BUTLER_API_KEY`; Android signing → `ANDROID_KEYSTORE_BASE64`,
  `ANDROID_KEYSTORE_PASS`, `ANDROID_KEYALIAS_NAME`, `ANDROID_KEYALIAS_PASS`.
  **Set secret…** opens a terminal running `gh secret set NAME --repo owner/name`: you type the
  value at gh's own prompt; the studio never sees, stores or logs it. **Check secrets** runs
  `gh secret list` (names only — GitHub never returns values).
* **Pinned actions.** Every third-party action is pinned by full commit SHA with the tag in a
  comment (resolved with `git ls-remote`, Dec 2026): actions/checkout v6.1.0, actions/cache
  v5.1.0, actions/upload-artifact v7.0.2, actions/download-artifact v8.0.2,
  game-ci/unity-builder v4.8.2, game-ci/unity-test-runner v4.4.1, jlumbroso/free-disk-space
  v1.3.1. butler is downloaded at the studio's pinned version and checked with `sha256sum -c`.
* **Least privilege.** Workflows default to `permissions: contents: read`; only the release
  job gets `contents: write`, only the test job gets `checks: write` (when check runs are on).
  Without LFS, checkouts use `persist-credentials: false`.
* **Forks.** No `pull_request_target`. GitHub does not give repository secrets to workflows
  triggered by pull requests from forks, so the Unity jobs are skipped for those PRs (an `if:`
  guard) instead of failing activation — fork code never runs with your secrets.
* **itch.io approvals.** The itch job runs in the `itch` environment: add required reviewers to
  it (Settings → Environments) to approve every upload.

## Licenses tab — third-party inventory and credits

The **Licenses** tab (and the `license_audit` MCP tool for Unity Systems and QA) lists everything
third-party in the project with its license:

| source | how the license is found |
|---|---|
| Unity / git / embedded packages | `Packages/packages-lock.json` (or `manifest.json`) + the package's `LICENSE*` or `package.json` `license` in `Packages/` or `Library/PackageCache/<name>@*`; other `com.unity.*` packages are assumed Unity Companion License (marked *assumed*); `com.unity.modules.*` are engine parts and skipped |
| NuGet (NuGetForUnity) | `Assets/packages.config` + the `.nuspec` license expression or license file |
| asset-library downloads | `<asset>.license.json` sidecars written by `asset_library_fetch` |
| generated assets | `<asset>.provenance.json` (OpenAI Images, ElevenLabs) → provider terms, linked |
| fonts | `.ttf` / `.otf` / `.ttc` under `Assets/` + the license file next to them (`OFL.txt`, `LICENSE*`) |
| third-party folders | Asset Store / vendor folders at the top of `Assets/` or in `Assets/Plugins/` (license file at their root, or a readme mentioning the Asset Store) |
| declarations | `[licenses] declared = [{ name, path, license, url, author }]` for anything else |
| studio tools | tools/skills of enabled capabilities (listed, not shipped) |

Issues: GPL/AGPL/LGPL in the build (warning, with what the license would require), non-commercial
licenses in a game marked commercial (error), unknown licenses and missing license files
(warnings), and notes for attribution, share-alike, provider terms and assumed licenses.

**Write files** produces `Docs/LICENSES.md` (inventory + issues), `Docs/CREDITS.md` (a generated
block between `<!-- studio:credits:… -->` markers — hand-written text around it is kept; the
asset library's per-download lines are folded into the block) and
`Assets/_Project/Resources/Credits/credits.json`, which the **credits** starter kit
(`CreditsScreen`, UI Toolkit) shows in game.

After the role branches merge, a warn-only **license gate** checks the items a feature added and
logs unknown / copyleft / non-commercial ones; nothing blocks the merge.

```toml
[licenses]
commercial = true           # sold, ads or IAP → NC licenses are errors
credit_cc0 = true           # list CC0 items in the credits as a courtesy
include_studio_tools = true
ignore = []                 # path prefixes to leave out
```

The audit is a helper, not legal advice: check the actual license text for anything important.
