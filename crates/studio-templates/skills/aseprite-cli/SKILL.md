---
name: aseprite-cli
description: MUST use to export or convert .aseprite/.ase files and pixel-art animations headlessly with the Aseprite command line (aseprite -b) when the [capabilities.aseprite] capability is on — sprite sheets plus JSON frame data, per-tag sheets, layer/tag/slice listing, scaling, palette and color-mode conversion and Lua batch scripts — then slicing/animating the result in Unity. Not for painting new art (use sprite_tool or pixelfx) and never opens the Aseprite UI.
---

# Aseprite CLI (batch mode)

The studio builds Aseprite from source on this machine (personal-use EULA) and records the
executable in `.gamedev-agent/project.toml`:

```toml
[capabilities.aseprite]
exe_path = "C:\\Users\\<you>\\AppData\\Local\\gamedev-studio\\build\\aseprite-v1.3.18.6\\build\\bin\\aseprite.exe"
```
Use that `exe_path`; if it is empty or missing, fall back to `aseprite` on `PATH`; if neither exists,
stop and report it (do not download Aseprite). Always pass **`-b` / `--batch`** so no window opens.

Inputs come from the brief or `_Staging/<idea-id>/sprites/`; outputs go to
`_Staging/<idea-id>/sprites/` (2d-ui-design) or `_Staging/<idea-id>/animations/`
(animation-rigging) — your write allowlist. Never write next to the source outside staging.

## Recipes (options from https://www.aseprite.org/docs/cli/)

```sh
A="<exe_path>"

# What is inside?
"$A" -b --list-tags hero.aseprite
"$A" -b --list-layers hero.aseprite
"$A" -b --list-slices hero.aseprite

# Whole file -> packed sheet + JSON (array form is easiest to read)
"$A" -b hero.aseprite --sheet _Staging/<idea-id>/sprites/hero.png \
     --data _Staging/<idea-id>/sprites/hero.json --format json-array --sheet-type packed \
     --shape-padding 2 --list-tags

# One sheet per animation tag
"$A" -b --tag "Run" hero.aseprite --sheet _Staging/<idea-id>/sprites/hero_run.png \
     --data _Staging/<idea-id>/sprites/hero_run.json --format json-array --sheet-type rows

# Individual frames per tag (--split-tags affects --save-as)
"$A" -b --split-tags hero.aseprite --save-as _Staging/<idea-id>/sprites/hero_{tag}_{frame}.png

# Only some layers / hide guide layers (these options go BEFORE the file)
"$A" -b --layer "Body" hero.aseprite --save-as body.gif
"$A" -b --ignore-layer "Guides" hero.aseprite --sheet out.png --data out.json

# Pixel-perfect upscale, trimming, extrude for atlases
"$A" -b icon.aseprite --scale 4 --save-as icon_x4.png
"$A" -b fx.aseprite --trim --sheet fx.png --data fx.json --format json-array
"$A" -b tiles.aseprite --extrude --sheet tiles.png --data tiles.json

# Recolor with another palette, or convert color mode
"$A" -b hero.aseprite --palette night.png --save-as hero_night.png
"$A" -b art.png --dithering-algorithm ordered --dithering-matrix bayer4x4 --color-mode indexed --save-as art_idx.png

# Lua automation (app.params receives --script-param values)
"$A" -b --script-param input=hero.aseprite --script-param out=_Staging/<idea-id>/sprites/ --script tools/export.lua
```

Placeholders for `--save-as` / `--filename-format`: `{title}`, `{tag}`, `{layer}`, `{frame}`
(also zero-padded forms such as `{frame01}`), `{slice}`. `--sheet-type`: `horizontal`, `vertical`,
`rows`, `columns`, `packed`. `--data=""` prints the JSON to stdout. The JSON `frames[].duration` is in
milliseconds per frame; `meta.frameTags` lists `{name, from, to, direction}`.

## Into Unity

1. Submit each sheet with `submit_for_review` (kind `sprite` or `animation`), notes carrying the
   frame size, tags (`Run 0-7, Jump 8-13`) and per-frame duration.
2. After Accept & Import: `unity_import_settings` preset `sprite-pixel` (pixel art) or `sprite-2d`.
3. `unity_sprite_slice` with `rects` from `frames[].frame` (top-left origin; name them
   `<sheet>_<i>`), pivot from your brief (usually `bottom-center` for characters).
4. One clip per tag: `unity_sprite_animation` with `namePrefix`/`from`/`to` matching the tag range and
   `fps = 1000 / duration` (Aseprite durations can vary per frame — if they do, split the tag or ask;
   the clip tool uses a constant fps).

## Verify

1. The command exits 0 and the PNG/JSON exist; open the PNG to check it.
2. Frame count in the JSON equals the tag ranges you expect.
3. After import: `unity_play_mode` + `unity_screenshot` with the clip playing; `unity_console` clean.
