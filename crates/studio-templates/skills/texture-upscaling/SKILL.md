---
name: texture-upscaling
description: MUST use when a texture, sprite, photo or concept image is too small, blurry, noisy or JPEG-blocky and has to be enlarged or cleaned up (and whenever the [capabilities.ai-upscaler] capability is on); covers the studio's texture_upscale tool — Real-ESRGAN AI models for photos / painted art, edge-aware Scale2x/Scale3x or nearest for pixel art, tileable textures, transparency, palette preservation. Not for generating new art (image_generate) or for normal/height maps (rebuild those from the upscaled albedo with material_from_textures).
---

# Texture upscaling & clean-up

The studio's `texture_upscale` tool does every job below. Write results into your staging
folder (`_Staging/<idea-id>/sprites/…` or `…/models/textures/…`) and submit them for review like
any other asset — the provenance sidecar (and the source's licence sidecar, when it had one)
travel with the file.

## Pick the mode

| source | mode | why |
|---|---|---|
| photo, scan, realistic PBR albedo, CC0 texture | `ai`, model `general` (`realesrgan-x4plus`) | best detail; also removes noise and JPEG blocks |
| hand-painted, cel-shaded, illustration, concept art | `ai`, model `anime` | keeps flat colour areas and line art clean |
| big batches, previews | `ai`, model `fast` | smaller model, native ×2/×3/×4 |
| **pixel art** (sprites, tiles, retro UI) | `pixel`, algo `scale2x` (×2/×4), `scale3x` (×3) or `nearest` | **never** use the AI model on pixel art — it smears pixels into blur |
| no GPU / just a quick enlarge | `smooth` (Lanczos) | no tool needed |

* **Clean up without enlarging:** `scale: 1` with mode `ai` (model `general`) — runs ×4 and
  scales back, which removes compression artefacts and noise at the original size.
* **Exact size:** pass `target: [w, h]` (e.g. a 512² icon from a 300² source).
* **Tileable textures:** `tileable: true` wraps the borders before scaling and crops them after,
  then checks the seams. If the result still shows a seam, run `texture_tileable` (blend).
* **Transparency** is kept automatically: colour and alpha are scaled separately (no dark
  fringes). Pixel modes keep RGBA pixels whole.
* **Palette:** `preservePalette: true` maps the result back onto the source's colours
  (sources with ≤ 256 colours — retro/indexed art).

## Rules

1. Only upscale when the source is genuinely too small for its use (e.g. a 256² prop texture
   that is seen close-up). Prefer regenerating at the right size or picking a higher-resolution
   CC0 source (`asset_library_search`) — upscaling invents detail.
2. Respect the texture budgets of the asset tier (prop ≤ 1024², character/environment ≤ 2048²,
   hero ≤ 4096²): a ×4 of a 1024² texture is over budget.
3. Never upscale normal, height, roughness or AO maps with the AI model (it treats them as
   photos). Upscale the albedo, then rebuild the set with `material_from_textures`.
4. The AI mode needs the `ai-upscaler` capability (Real-ESRGAN, local, GPU via Vulkan). If it
   is off or no Vulkan GPU is present, the tool says so — fall back to `smooth` (or `pixel`).
5. Licences follow the source: an upscaled CC-BY texture is still CC-BY (the sidecar is copied
   with `derivedFrom`).
