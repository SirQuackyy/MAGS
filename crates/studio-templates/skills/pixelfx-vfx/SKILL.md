---
name: pixelfx-vfx
description: MUST use for pixel-art VFX and sprite-sheet effects in this Unity project (hits, slashes, explosions, magic, pickups, UI juice, weather, transitions) when the [capabilities.pixelfx] capability is on — the studio integration layer over the pixelfx library (patch-gg/pixelfx, 244 code-driven effects): find, recolor to the style-bible palette, render sheets into _Staging at the project fps, then slice and animate in Unity with the sprite-pixel preset. Use together with the pixelfx skill for authoring new effects. Not for 3D particles (Effekseer/VFX Graph) or hand-painted sprites.
---

# Pixel VFX with pixelfx (studio integration)

The studio installs a verified, pinned copy of pixelfx (commit `5294518`) and exposes it as
**`PIXELFX_HOME`** (PowerShell: `$env:PIXELFX_HOME`); `node` (>= 18) is on `PATH`. The upstream
**`pixelfx`** skill explains the library and its look/refine method — read it for authoring.
This skill adds the studio rules on top.

## Hard rules

- `$PIXELFX_HOME` is **read-only** and shared. Never edit, render into or add files there.
- **Never** do the upstream skill's "Publish it on Patch" section: no `pch`, no `npm i -g`,
  no `curl … | sh`, no `irm … | iex`, nothing that publishes or uploads anything.
- No other installs: pixelfx needs only Node; ffmpeg (GIF/MP4 previews) is optional.
- Write only under `_Staging/<idea-id>/sprites/` (your allowlist). Never recreate a
  specific game's sprites, characters or logos.

## Settings (`.gamedev-agent/project.toml`)

```toml
[capabilities.pixelfx]
default_fps = 12      # lock every render and clip to this
```

Palette: take the style bible's palette (`.gamedev-agent/STYLE_BIBLE.md`) and order it **dark → bright**
as the effect's main ramp (5–8 hex colors). Built-in ramps (`fire ember lava smoke dust ice water
electric volt poison holy heal arcane shadow blood earth stone gold leaf wood metal bone neon cyber
matrix candy night`) are fine when the brief names one.

## 1. Find an existing effect first

```sh
node "$PIXELFX_HOME/tools/list.mjs" frost nova        # matches ids, names, tags, descriptions
```
`$PIXELFX_HOME/docs/CATALOG.md` lists all 244 by category. Shortlist 2–3, render each, look.

## 2. Render into staging

```sh
node "$PIXELFX_HOME/tools/render.mjs" ice/frost-nova --sheet --fps 12 --seed 3 \
  --opts '{"palette":["#14101e","#2a3a6e","#4f7fd0","#9fd6ff","#ffffff"]}' \
  --out _Staging/<idea-id>/sprites/pixelfx
```
Output goes to `_Staging/<idea-id>/sprites/pixelfx/<category>/<name>/`:
`contact.png` (look at this), `<name>.png` (transparent sprite sheet, effect only, no stand-in
character) and `<name>.json` (Aseprite-style `frames[].frame {x,y,w,h}` plus `meta.pixelfx`:
`fps`, `loop`, `frames`, `frameSize [w,h]`, `pivot [x,y]` in pixels from the frame's top-left,
`columns`, and `act` timing for character effects).

render.mjs flags (from `tools/render.mjs` at the pinned commit): `--sheet`, `--gif`, `--mp4`,
`--all` (every frame in the contact sheet), `--max N`, `--zoom N` (contact sheet),
`--scale N` (GIF/MP4), `--bg dark|ground|sky|light|black|none` (preview only), `--seed N`,
`--fps N`, `--opts JSON` (palette, seed, flip, angle, light, the effect's `meta.options`),
`--out DIR`, `--no-actor`, `--loops N`. Ids accept categories and globs (`"magic/portal*"`).

Windows PowerShell 5.1 strips the inner quotes of `--opts`; there use
`--opts '{\"palette\":[\"#14101e\",\"#ffffff\"]}'` (PowerShell 7.3+ and bash take the plain form).

Look, judge, fix (upstream skill §3 table): recolor/seed/options first; only author new code when
no option gets there. Always open `contact.png` before submitting.

## 3. New effects (lab copy)

```sh
cp -r "$PIXELFX_HOME" _Staging/<idea-id>/sprites/pixelfx-lab      # PowerShell: Copy-Item -Recurse
cd _Staging/<idea-id>/sprites/pixelfx-lab
node tools/new.mjs magic/rune-burst            # add --loop for loops; writes src/fx/magic/rune-burst.js
# edit, then:
node tools/render.mjs magic/rune-burst --sheet --fps 12 --out ../pixelfx
node tools/check.mjs magic/rune-burst          # must pass clean
```
Read `docs/AUTHORING.md` in the lab first. The lab is scratch space: never submit or import anything
from `pixelfx-lab/`; only the rendered `pixelfx/<id>/<name>.png` sheets are deliverables. Delete
drafts you did not keep.

## 4. Submit

For each sheet: `submit_for_review { path: "_Staging/<idea-id>/sprites/pixelfx/<cat>/<name>/<name>.png",
assetId, kind: "sprite", notes }`. Put the sheet facts in `notes` so whoever imports it can slice it
without the JSON: `pixelfx <id> fps=12 loop=false frames=18 frame=48x48 cols=6 pivot=24,40 palette=<name>`.
Keep `<name>.json` next to the PNG.

## 5. In Unity (after Accept & Import — systems agent or a follow-up 2D task)

1. `unity_import_settings { path, preset: "sprite-pixel", pixelsPerUnit }` — Point filter,
   uncompressed, no mipmaps (the default sprite preset is bilinear + compressed and blurs pixel art).
2. `unity_sprite_slice { path, rects }` with one rect per JSON frame: `name: "<name>_<i>"`,
   `x, y, w, h` from `frames[i].frame` (top-left origin, the tool's default), and
   `pivot: [px / w, 1 - py / h]` from `meta.pixelfx.pivot` (Unity pivots are 0..1 from the
   bottom-left). Use rects, not a grid: the last row is usually partial.
3. `unity_sprite_animation { path, fps: meta.pixelfx.fps, loop: meta.pixelfx.loop,
   clipPath: "Assets/_Project/Art/Animations/<idea-id>/<Name>.anim", controllerPath? }`.
4. Re-run step 1 if anything reset the importer; never edit `.meta`/`.anim` YAML.
5. Glow is baked as color with alpha: over bright backgrounds use a recolored render or a darker
   layer rather than additive shaders.

For hit-stop/wind-up timing with your own character, read `meta.pixelfx.act` (`windup`,
`recovery`, `hits[].t`, `hits[].freeze`) and drive gameplay from it.

## Verify

1. `contact.png` reviewed; `node tools/check.mjs <id>` clean for new effects.
2. `sprite_tool quantize_palette` not needed when rendered with the style palette; `style_bible_checker` passes.
3. After import: `unity_compile` + `unity_console` clean; play the clip in a test scene with
   `unity_play_mode` and `unity_screenshot`; frame count and fps match the JSON.
