# Localization visual QA and the multi-project workspace

## Localization visual QA

**Where:** Localization tab → *Localization QA* (also the command palette), and the
`l10n_visual_qa` agent tool (QA & Telemetry, 2D/UI).

**What it checks.** Every UI screen in every locale:

| issue | meaning | typical fix |
|---|---|---|
| text overflows | the translated text needs more room than its element has | *Widen element* (wrap, flexible width) or *Shorten translation* |
| truncated (…) | the text is shown with an ellipsis | same as overflow |
| missing glyphs | the element's font cannot draw some characters | *Add font fallback* |
| right-to-left | Arabic / Hebrew / … text in a component that does not shape RTL text | RTL-capable text setup, mirrored layout |
| clipped by parent | the element sticks out of a parent that hides overflow | layout fix |

**Screens.** UI flow screens (`Design/ui/flow.toml`), every `.uxml` under `Assets/_Project/UI`
(configurable), plus anything listed in `[l10n_qa] screens` in `.gamedev-agent/project.toml`,
including uGUI / TextMeshPro scenes (`.unity`).

**Locales.** `[localization]` source + targets (+ `en-XA` when the pseudo-locale is on or the
run asks for it). Translations come from the Unity Localization string tables; with the Editor
closed, from the translator CSVs in `Docs/Localization/`.

**Two modes.**

- *Unity* (Editor open): the bridge (`l10n_capture`, 0.10.0) enters Play Mode and renders each UXML
  screen into a RenderTexture through a temporary UIDocument with the strings substituted. It then
  measures each text element with Unity's own text engine and font assets. Scenes are loaded,
  their `Text` / `TMP_Text` strings replaced, measured, and the Game view captured. Nothing is saved.
- *Offline* (Editor closed): the studio's UXML layout (the same one as
  `ui_resolution_matrix_renderer`) with the substitutions, and a glyph check against the
  project's `.ttf/.otf` files. It is an estimate: font metrics differ from Unity's, and scenes
  are skipped.

**Results.** Each run is stored in `.gamedev-studio/l10n-qa/<run>/` (`run.json` + `shots/`), and the
latest one is also written to `Docs/QA/l10n-visual-qa.md` / `.json`. The tab shows:

- a grid of screens × locales with issue counts;
- for the selected cell, the source locale and the target locale side by side, with each issue's
  box drawn on the capture;
- an issue list with checkboxes.

**Actions:**
- *Shorten translation*: the 2D/UI agent rewrites the selected translations to a character budget
  estimated from how much they overflow. The results go to the translation review queue (Accept /
  Reject per locale); nothing is imported without you.
- *Widen element* / *Add font fallback*: a Unity Systems quick task with the issues attached, which
  you review and apply like any quick edit.

## Multi-project workspace

**Where:** the *Workspace* tab, plus the project switcher in the top bar (the active project, and
up to three recent ones as `⇄` buttons).

- **Open projects.** Each open project has its own engine: agents, review queue, budget and Unity
  bridge. The active project's events drive the views. A background project only shows its
  toasts, warnings, merge/build results and "blueprint waiting" lines, prefixed with its name.
- **When you switch away** (machine config `[workspace] background`):
  - *Keep running*: its agents keep working.
  - *Pause* (default): no new agent turns start; running ones finish. It resumes when you
    switch back.
  - *Close*: the engine shuts down and reopens when you switch back.
  
  `max_background` (default 3) closes the oldest idle background project beyond that number.
- **Status cards** show Unity version, whether the Editor is open, running agents, blueprints to
  approve, assets to review, today's tokens and last activity. They come from each project's own
  database, so they work for projects that aren't open too.
- **Budgets.** Each project keeps its own caps (machine `[budget]` plus that project's
  `[budget]` override). `[workspace] daily_cap` adds a cap for all open projects together; when
  it is reached every open project is paused and you get one toast.
- **Shared asset library** (`<data dir>/shared-library`):
  - *Promote* an imported asset of the active project. It is copied with its sidecars (never
    `.meta`), a SHA-256 per file, and its licence and origin (from its provenance sidecar, a
    `Docs/CREDITS.md` line, or "own work").
  - *Import* one into another project. The asset's agent stages it with `shared_library_import`,
    runs the usual checks and submits it to your Tier-2 review, so it goes through the same gate
    as any other asset.
  - Agents also find these assets with `shared_library_search`, and through
    `asset_library_search` (source `local`).
- **Shared kits** (`<data dir>/shared-kits`):
  - *Export as kit* copies a folder's scripts, asmdefs, UXML/USS and docs (no `.meta`, no
    binaries).
  - *Install* copies a kit into `Assets/_Project/Scripts/Shared/<kit>/` and never overwrites a
    file you edited.
  - Unity Systems agents can `shared_kit_install` a kit in their worktree.
  - Project plugins can be moved to the machine plugin store from here.

**Agent access and limits.**
- `workspace_projects` is read-only.
- Promoting, exporting, switching, closing and removing projects stay human actions, because they
  write outside the project or affect other projects.
