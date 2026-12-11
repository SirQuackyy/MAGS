---
name: meshoptimizer-gltfpack
description: MUST use when exporting, cleaning or simplifying .glb/.gltf meshes for this Unity project (props, environment pieces, characters delivered as glTF) and whenever the [capabilities.meshoptimizer] capability is on; covers gltfpack v1.3 (meshoptimizer) flags for simplification, node/material preservation and why staged files must stay UNCOMPRESSED (the studio applies EXT_meshopt compression on Accept & Import; Unity decodes it with glTFast + com.unity.meshopt.decompress). Not for FBX LOD chains (use blender_batch decimate_lods) or textures.
---

# meshoptimizer / gltfpack (v1.3)

`gltfpack` (from zeux/meshoptimizer v1.3) is on `PATH` when this capability is on. Unity
reads `.glb` through **glTFast** (`com.unity.cloud.gltfast`); meshopt-compressed buffers
are decoded by **`com.unity.meshopt.decompress`** (an *experimental* package).

## The one rule

**Submit uncompressed `.glb` files.** The studio's automated gate
(`mesh_budget_and_rig_auditor`, contact sheets) cannot read meshopt-compressed or quantized
buffers. When the capability is on, the studio runs gltfpack compression itself on
Accept & Import, using `[capabilities.meshoptimizer] compression_mode` from
`.gamedev-agent/project.toml`. So in `_Staging/<idea-id>/models/` never pass `-c`, `-cc`,
`-cz`, `-ce`, `-tc`, `-tu` or `-tw`, and always pass `-noq` (no `KHR_mesh_quantization`).

## Safe staging recipes

Input and output both inside `_Staging/<idea-id>/models/` (your write allowlist). Never
overwrite the source in place — write a new file, audit it, then replace.

```sh
# Simplify to ~50% triangles, keep names (prefab wiring + M_Body/M_Trim material names), float data
gltfpack -i Lantern_src.glb -o Lantern.glb -si 0.5 -kn -km -noq

# Clean/merge without simplifying (removes unused data; still float, names kept)
gltfpack -i Crate_src.glb -o Crate.glb -kn -km -noq

# Keep glTF "extras" (custom properties) too
gltfpack -i Door_src.glb -o Door.glb -kn -km -ke -noq
```

Flags (from the v1.3 README; `gltfpack -h` prints the full list):

| flag | effect | use here |
|---|---|---|
| `-i FILE` / `-o FILE` | input / output (`.gltf` or `.glb`) | always |
| `-si R` | simplify to triangle ratio `R` (0..1, default 1) | yes — budget fits |
| `-kn` | keep named nodes and meshes attached to them | yes — names are references |
| `-km` | keep named materials (no material merging) | yes — style-bible material names |
| `-ke` | keep `extras` | when extras matter |
| `-noq` | disable `KHR_mesh_quantization` (keep float attributes) | **always in staging** |
| `-vpf` | float position quantization variant | no (use `-noq`) |
| `-mi` | GPU instancing for repeated meshes (`EXT_mesh_gpu_instancing`) | no |
| `-c` / `-cc` | `EXT_meshopt_compression` (`-cc` = higher ratio) | **studio only, at import** |
| `-cz` / `-ce khr` | `KHR_meshopt_compression` | **studio only**, and only if glTFast supports it |
| `-tc` / `-tu` | KTX2/BasisU textures (needs `com.unity.cloud.ktx`) | **no** |
| `-tw` | WebP textures | no |

Notes:
- Without `-kn`, gltfpack may merge meshes of static nodes — that breaks per-part wiring
  (`Lid`, `Hinge`, `Hand_R` sockets). Use `-kn` for anything with named parts.
- Simplification is per mesh; check silhouettes in the contact sheet afterwards. For several
  LODs of an FBX deliverable use `blender_batch` `decimate_lods` (`_LOD0.._LODn` naming makes
  Unity build the LOD Group); glTFast does not create LOD Groups from separate `.glb` files.
- Budgets come from `.gamedev-agent/GLOBAL_RULES.md` (Prop < 3k tris, Hero < 50k, …); simplify
  until `mesh_budget_and_rig_auditor` passes rather than guessing a ratio.
- Skinned meshes: simplification can damage deformation areas; prefer re-topology in Blender
  (`blender_queue_lock`) for characters and only use `-si` close to 1.

## Unity side (systems agent)

- `.glb` files under `Assets/` import through glTFast; meshopt-compressed ones need
  `com.unity.meshopt.decompress` installed (the studio adds both packages with this
  capability). If an imported `.glb` shows empty meshes or decode errors in `unity_console`,
  the decompress package is missing — report it, do not re-export uncompressed.
- Reference the imported model by its asset path in `unity_prefab_wire create_prefab`
  (`fromModel`).

## Verify

1. `mesh_budget_and_rig_auditor` on the staged `.glb` passes (tier from the task).
2. Contact sheet / style check looks right after simplification.
3. `submit_for_review` with notes: source tris → final tris, flags used (`-si 0.5 -kn -km -noq`).
4. After import (systems): `unity_console` shows no glTFast/meshopt errors; `unity_screenshot` of
   the prefab in a test scene.
