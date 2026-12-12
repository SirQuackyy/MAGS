# Texture upscaling and external models

Two Asset Forge additions: making textures bigger or cleaner, and bringing in ready-made 3D models
from outside sources with their licence tracked from the first byte.

## Texture upscaling

**Where:** Materials → *Upscale & clean up* (humans), `texture_upscale` (3D and 2D/UI agents).

| mode | how | use for |
|---|---|---|
| `ai`, model `general` | Real-ESRGAN `realesrgan-x4plus` | photos, realistic albedo |
| `ai`, model `anime` | `realesrgan-x4plus-anime` | painted / cel-shaded art |
| `ai`, model `fast` | `realesr-animevideov3` (native ×2/×3/×4) | quick previews |
| `pixel`, algo `scale2x` / `scale3x` / `nearest` | built in (EPX / AdvMAME3x / nearest), deterministic | pixel art — never use `ai` on it |
| `smooth` | built-in Lanczos | everything when the AI upscaler is not installed |

- `scale` 2–4 enlarges; `scale: 1` with an `ai` model cleans up JPEG blocks and noise at the same
  size (runs ×4, then scales back); `target: [w, h]` resizes the result to an exact size.
- `tileable: true` wraps the texture around itself before upscaling (pad = side/8, 4–64 px), crops
  afterwards and checks the seams — so repeating textures still repeat.
- Transparency is upscaled separately (colour bleeds under transparent pixels first, so edges
  don't get halos) and merged back; pixel modes keep RGBA together so no new colours appear.
- `preserve_palette` (the panel turns it on when you pick pixel art) snaps every pixel back to
  the source palette (≤ 256 colours).
- Results: `<stem>@<k>x.png` (or `<stem>_clean.png`, `<stem>_<W>x<H>.png`) next to the source or
  in the agent's staging folder, `<stem>.provenance.json` (generator, mode, model, scale) and —
  when the source had one — a copy of its `<stem>.license.json` with `derivedFrom`. The panel and
  the tool show a before/after image.
- Batches: a folder or up to 64 files (PNG, JPEG, TGA, BMP); earlier outputs are skipped.

**AI upscaler capability** (`ai-upscaler`, Settings → Capabilities & Skills): downloads the official
Real-ESRGAN ncnn-vulkan portable build v0.2.5.0 (BSD-3-Clause, ~45–52 MB, SHA-256 pinned for
Windows, macOS universal and Linux) into the studio's tool folder and exposes it as
`REALESRGAN_HOME`. It needs a Vulkan GPU (any recent NVIDIA / AMD / Intel / Apple GPU); without
one use `smooth` or `pixel`. Option `tile_size` (0 = automatic) lowers VRAM use on small GPUs.

Never upscale normal, height or roughness maps with `ai` — upscale the albedo, then rebuild the
set with `material_from_textures`.

## External models

**Where:** Asset Forge → *External models* (humans), `extmodels_search` (3D, ideation),
`extmodels_import` (3D).

| source | search | download | key |
|---|---|---|---|
| Sketchfab (Data API v3) | public — `downloadable=true`, licence, max triangles, animated | needs your API token; the archive comes from a signed S3 URL (`sketchfab-prod-media.s3.amazonaws.com`) fetched without the token | `SKETCHFAB_API_TOKEN` (your Sketchfab account settings → API token) |
| Poly Pizza (API v1.1) | needs a key | direct file links | `POLYPIZZA_API_KEY` (request one from Poly Pizza) |
| Fab | no public API — download the file from fab.com yourself | *Import a downloaded Fab file*: pick the file, paste the listing URL, title, author and the licence you accepted | — |

Keys live in the OS secret store (Toolchain → Secrets); they are handed only to the 3D agent (and
the Poly Pizza key to ideation for search), never logged. HTTP goes only to the exact hosts above
(`api.sketchfab.com`, `media.sketchfab.com`, `sketchfab-prod-media.s3.amazonaws.com`,
`api.poly.pizza`, `static.poly.pizza`), HTTPS only, archives ≤ 400 MB, unpacked ≤ 1 GB.

**Licence policy.** The licence is always read from the source (or from the developer's Fab
declaration), never from the agent. Against `[licenses] commercial` in the project settings:

| licence | verdict |
|---|---|
| CC0, CC BY, CC BY-SA, Sketchfab Standard / Free Standard, Fab Standard | allowed (credit / share-alike notes) |
| CC BY-NC, BY-NC-SA, BY-NC-ND in a commercial project | blocked, developer may override |
| CC BY-ND (and -NC-ND) when the model will be cleaned up | blocked, developer may override |
| unknown licence | blocked, developer may override |
| Sketchfab Editorial | blocked, no override |

An override is a two-click action in Asset Forge ("Import anyway…" → "Confirm exception &
import"); it is stored per model (`extmodels:override:<source>:<id>`) with its reason and copied
into the licence sidecar. Agents cannot approve one.

**Import pipeline** (one job per model, shown live in Asset Forge; db meta
`extimport:<idea>:<job>`): model details → licence check → download (≤ 20 per hour per source)
→ unpack into `_Staging/<idea>/models/raw/<Name>/` (zip-slip safe, symlinks refused, renamed
files fixed up in glTF `uri`s) → `<stem>.license.json` (the same shape as the CC0 library's,
so the licence audit and the credits screen pick it up) → `model_postprocess` in Blender
(skipped with a warning when Blender is missing) → budget audit + turntable → optional Tier-2
review submit.

Attribution text follows TASL: `"<title>" by <author> (<url>) is licensed under <licence>
(<licence url>)`.
