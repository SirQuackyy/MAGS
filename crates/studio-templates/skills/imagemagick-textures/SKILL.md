---
name: imagemagick-textures
description: MUST use for batch texture processing with ImageMagick (magick) when the [capabilities.imagemagick] capability is on — packing PBR channels into Unity URP/HDRP mask or metallic-smoothness maps, roughness→smoothness inversion, DirectX↔OpenGL normal-map Y flips, channel extraction, power-of-two resizing, trim/pad/extent and nearest-neighbour pixel-art scaling. Not for painting textures, sprite atlases (sprite_tool pack_atlas) or palette work (sprite_tool quantize_palette).
---

# ImageMagick texture recipes

`magick` (ImageMagick 7) is on `PATH`. Work only in `_Staging/<idea-id>/models/` (3d-modeling)
or `_Staging/<idea-id>/sprites/` (2d-ui-design); never modify a source file in place — write a new
file. Parentheses are quoted as `'('` `')'` so the same command works in PowerShell and bash.
Write 8-bit RGBA PNGs with the `PNG32:` prefix when an alpha channel must survive.

## Which packed map Unity expects (verified in the URP/HDRP shader sources)

| target | R | G | B | A |
|---|---|---|---|---|
| **URP Lit** `_MetallicGlossMap` (Workflow: Metallic, Smoothness source: Metallic Alpha) | metallic | — | — | smoothness |
| URP Lit `_OcclusionMap` (separate texture) | — | **occlusion** | — | — |
| **HDRP Lit** `_MaskMap` | metallic | ambient occlusion | detail mask | smoothness |
| **URP Terrain Lit** layer mask map | metallic | ambient occlusion | height | smoothness |

Smoothness = 1 − roughness. Most CC0 sets (ambientCG, Poly Haven) ship **roughness**, so invert it.
Normal maps: Unity uses **OpenGL** (+Y up). ambientCG `*_NormalDX` and other DirectX normals need
the green channel flipped; `*_NormalGL` is already right.

## Recipes

```sh
# URP Lit metallic-smoothness map: R = metallic, A = smoothness (G, B unused -> black)
magick metal.png '(' metal.png -fill black -colorize 100 ')' '(' metal.png -fill black -colorize 100 ')' \
       '(' rough.png -negate ')' -channel RGBA -combine PNG32:Rock_MetallicSmoothness.png

# No metal map (dielectric): constant 0 metallic
magick '(' rough.png -fill black -colorize 100 ')' '(' rough.png -fill black -colorize 100 ')' \
       '(' rough.png -fill black -colorize 100 ')' '(' rough.png -negate ')' -channel RGBA -combine PNG32:Rock_MetallicSmoothness.png

# HDRP / Terrain mask map: R metallic, G AO, B detail mask (white = full detail) or height, A smoothness
magick metal.png ao.png '(' ao.png -fill white -colorize 100 ')' '(' rough.png -negate ')' \
       -channel RGBA -combine PNG32:Rock_MaskMap.png

# DirectX -> OpenGL normal map (flip green)
magick Rock_NormalDX.png -channel G -negate +channel Rock_Normal.png

# Pull one channel out as a grayscale image
magick packed.png -channel G -separate Rock_AO.png

# Power-of-two, keeping aspect (fits inside 1024x1024), then pad to exactly 1024x1024 transparent
magick in.png -resize 1024x1024 -background none -gravity center -extent 1024x1024 PNG32:out.png

# Trim empty borders (reset the virtual canvas), pad 2 px transparent margin
magick sprite.png -trim +repage -bordercolor none -border 2 PNG32:sprite_trim.png

# Pixel art: integer upscale with nearest-neighbour, never smooth filters
magick icon.png -filter point -resize 400% PNG32:icon_x4.png

# Batch: write converted copies to another folder (mogrify overwrites in place without -path;
# the -path directory must already exist)
mkdir -p _Staging/<idea-id>/models/half          # PowerShell: New-Item -ItemType Directory -Force <dir>
magick mogrify -path _Staging/<idea-id>/models/half -resize 50% _Staging/<idea-id>/models/src/*.png
```

How the packing works: `-combine` takes the **gray values of each input image in order** into the
channels selected by `-channel` (`RGBA` → 1st image = R, 2nd = G, 3rd = B, 4th = A). Every input must
be the same size; resize first if not. `-negate` inverts (roughness → smoothness); `-fill black
-colorize 100` makes a same-size black image, `-fill white` a white one.

## Check the result (do not trust a recipe blindly)

Channel means of the packed map must match the sources (within ~0.01):
```sh
magick Rock_MaskMap.png -format "%[fx:mean.r] %[fx:mean.g] %[fx:mean.b] %[fx:mean.a]\n" info:
magick metal.png -format "%[fx:mean]\n" info:
magick ao.png    -format "%[fx:mean]\n" info:
magick rough.png -negate -format "%[fx:mean]\n" info:
```
If a channel is off (e.g. gamma-shifted), add `-colorspace Gray` to that input or `-set colorspace sRGB`
before `-combine`, re-run, and re-check. Report the numbers in your notes.

## Unity import (after Accept & Import)

The studio applies presets on import: color maps → `texture-albedo` (sRGB), `*_Normal*` →
`texture-normal`, roughness/metal/AO/mask maps → `texture-mask` (linear, sRGB off). A packed map must be
**linear** — if it was imported as sRGB, ask the systems agent to run `unity_import_settings` with
`texture-mask`. Build the material with `unity_create_material`.

## Verify

1. Every output exists, is the expected size (`magick identify out.png`) and has the right channel means.
2. `style_bible_checker` for color/albedo maps.
3. `submit_for_review` each map with notes naming the packing (`HDRP MaskMap: R metal, G AO, B 1.0, A 1-rough`).
