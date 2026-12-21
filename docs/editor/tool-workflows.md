# Studio tools and handoffs

**66 destinations · 191 distinct tool IDs · 8 role inventories**

Each fixed destination has a place in the editor and two suggested next destinations. Tool IDs have one primary home. An existing manual surface can also link to a tool from other contexts. Navigation does not submit a job, send a prompt, edit a project or grant a permission.

The group is the proposed navigation label in Studio. The approved home is recorded separately to preserve the original mapping. The center view, Inspector and return flow below are design and acceptance targets. Some pages still render older controls. A checked inventory is not a completed tool redesign. The current schema digests are in [role-inventory.json](role-inventory.json). The [integration audit](tool-integration-review.md) specifies a preview and next action for every registered tool.

## Shared interaction checklist

- [ ] Start from a selection, a tool name, a recent result or an ordered workflow step. Preserve the exact source, file hash, units, seed, scope and unsaved draft.
- [ ] Present the output in the working area. Put parameters and validation in Inspector. Keep a small results strip for earlier versions and show the latest failure in Console.
- [ ] Name the runtime, intended writes, effective policy, missing prerequisites, cost and any account dependency before execution. A direct local operation must not need a Codex prompt.
- [ ] Let people compare outputs in context and in isolation. Provide Apply, Stage, Send back or Discard only where supported. Keep an unsubmitted local file read-only.
- [ ] Carry a typed result into the next compatible control. Preserve the previous view, focus and draft. Reject stale results and explain what changed.
- [ ] Verify one real success, missing capability, permission denial, cancellation, retry safety, keyboard route and offline behavior for each eligible action.

## Disciplines and placements

Use the editor Tools panel for grouped navigation and Ctrl/Cmd+K to look up a specific tool ID. Ordered workflow steps and their notes take precedence over suggested destinations. A role name indicates a listed tool schema. It does not certify permission to run it here.

## Projects

### Home · home

Approved home **Home / Projects** · Pages 01 · M10

- **Start from** Recent project or saved draft.
- **Center** Recent scenes and resume point.
- **Inspector** Project health and open work.
- **Continue to** Projects or Backlog.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `game_context_snapshot` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, ideation-generalist, orchestrator, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Projects or Backlog, then return with selection, draft and scroll restored.

### Backlog · backlog

Approved home **Home / Projects** · Pages 01 · M10

- **Start from** Idea or issue.
- **Center** Ordered work list and estimates.
- **Inspector** Scope and readiness.
- **Continue to** Pitches & issues or Workflows.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `backlog` | ideation-generalist, orchestrator, qa-telemetry, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Pitches & issues or Workflows, then return with selection, draft and scroll restored.

### Pitches & issues · pitches

Approved home **Home / Projects** · Pages 01 · M10

- **Start from** Pitch or imported issue.
- **Center** Concept alternatives and notes.
- **Inspector** Promote or keep as discussion.
- **Continue to** Backlog or Design doc.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Backlog or Design doc, then return with selection, draft and scroll restored.

### Game jam · jam

Approved home **Home / Projects** · Pages 01 · M10

- **Start from** Time box or prototype.
- **Center** Scope board and playable milestones.
- **Inspector** Time remaining and cuts.
- **Continue to** Backlog or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `jam_status` | ideation-generalist, orchestrator | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Backlog or Playtests, then return with selection, draft and scroll restored.

## World

### Scene dressing · scene-dressing

Approved home **Tools / World** · Pages 02 11 · M14 M16

- **Start from** A saved Unity selection or named bounds object in the active scene.
- **Center** Keep Scene beside the placement map and step through the proposed props. Each shows the prefab and transform Unity will receive.
- **Inspector** Edit density, seed and prop groups in the Scene Dressing panel.
- **Continue to** Apply the reviewed plan in Unity, or pin the map and open Environment or Lighting.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `dressing_apply` | 3d-modeling, unity-systems | No required fields |
| `dressing_plan` | 3d-modeling, ideation-generalist, unity-systems | theme |
| `dressing_probe` | 3d-modeling, unity-systems | No required fields |
| `prop_scatter` | 3d-modeling, unity-systems | target, prefab |

- [ ] Validate this panel with its own source selection and a preview. Continue to Environment or Lighting, then return with selection, draft and scroll restored.

### Levels · levels

Approved home **Tools / World** · Pages 02 11 · M14 M16

- **Start from** Layout specification or seed.
- **Center** Playable grid, spawn points and route overlays.
- **Inspector** Connectivity and build parameters.
- **Continue to** Scene dressing or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `level_generate` | ideation-generalist, unity-systems | No required fields |
| `unity_blockout` | unity-systems | grid |
| `unity_level_build` | unity-systems | No required fields |
| `unity_scene_graph` | qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Scene dressing or Playtests, then return with selection, draft and scroll restored.

### Sketch level · sketch-level

Approved home **Tools / World** · Pages 02 11 · M14 M16

- **Start from** Sketch or reference map.
- **Center** Editable silhouette and generated blockout.
- **Inspector** Scale, grid, anchors and bounds.
- **Continue to** Levels or Terrain.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `level_sketch` | 3d-modeling, ideation-generalist, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Levels or Terrain, then return with selection, draft and scroll restored.

### Terrain · terrain

Approved home **Tools / World** · Pages 02 11 · M14 M16

- **Start from** Height map, biome or terrain tile.
- **Center** Elevation, slope, layers and seams.
- **Inspector** Resolution, seed and neighbors.
- **Continue to** Environment or Scene dressing.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `terrain_build` | 3d-modeling, unity-systems | No required fields |
| `terrain_generate` | 3d-modeling, ideation-generalist, unity-systems | No required fields |

- **Ground materials** Inspect a local or provider sample before import. Toggle Single or 2×2 to check detail and seams while Scene stays visible. Use texture imports and assigns the selected source separately.
- **Saved output** Open Inspect terrain map from Workflow to compare the exact generated PNG beside Scene. Refresh checks the saved receipt and Escape returns to the same tool event.
- **Build in Unity** Apply a terrain name and review the exact new scene and asset folder. To add to the active Unity scene, save it first. Existing destinations are rejected. Save spec is a separate action. The attached Unity checks verified a fresh saved Terrain and TerrainCollider, rejected a repeated build, and preserved the original scene and asset bytes and GUID files.
- [ ] Validate this panel with its own source selection and a preview. Continue to Environment or Scene dressing, then return with selection, draft and scroll restored.

### Lighting · lighting

Approved home **Tools / World** · Pages 02 11 · M14 M16

- **Start from** Light, material or time of day.
- **Center** Fixed-camera preset comparison.
- **Inspector** Intensity, overrides, probes and bake cost.
- **Continue to** Environment or Golden tests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `lighting_apply` | 3d-modeling, unity-systems | No required fields |
| `lighting_bake` | 3d-modeling, unity-systems | No required fields |
| `lighting_presets` | 3d-modeling, unity-systems | action |
| `lighting_probes` | 3d-modeling, unity-systems | action |
| `lighting_snapshot` | 3d-modeling, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Environment or Golden tests, then return with selection, draft and scroll restored.

### Environment · environment

Approved home **Tools / World** · Pages 02 11 · M14 M16

- **Start from** Weather state or world preset.
- **Center** Time strip, weather, water and sky preview.
- **Inspector** Transitions, volume scope and reset.
- **Continue to** Lighting or Scene dressing.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `environment_build` | 3d-modeling, unity-systems | No required fields |
| `environment_live` | 3d-modeling, unity-systems | action |
| `environment_spec` | 3d-modeling, audio-sound, ideation-generalist, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Lighting or Scene dressing, then return with selection, draft and scroll restored.

## Project

### Asset Forge · forge

Approved home **Project / Asset Forge** · Pages 10 · M15

- **Start from** Source asset, prompt or variant.
- **Center** Matched variant viewer and source browser.
- **Inspector** Generator, topology, dependencies and budget.
- **Continue to** Materials or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `asset_library_fetch` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound | source, id |
| `asset_library_search` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, ideation-generalist, orchestrator, unity-systems | query |
| `blender_batch` | 3d-modeling, animation-rigging | recipe, input |
| `blender_queue_lock` | 3d-modeling, animation-rigging | No required fields |
| `extmodels_import` | 3d-modeling | source |
| `extmodels_search` | 3d-modeling, ideation-generalist | query |
| `image_generate` | 2d-ui-design, 3d-modeling, ideation-generalist | prompt |
| `import_fix` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, unity-systems | platform |
| `mesh_budget_and_rig_auditor` | 3d-modeling, animation-rigging | path |
| `model_from_image` | 3d-modeling | image |
| `model_postprocess` | 3d-modeling, animation-rigging | input |
| `style_bible_checker` | 2d-ui-design, 3d-modeling | path |
| `texture_tileable` | 2d-ui-design, 3d-modeling | path |
| `unity_create_asset` | audio-sound, unity-systems | type, path |
| `unity_import_settings` | 2d-ui-design, animation-rigging, unity-systems | path, preset |
| `unity_import_unitypackage` | unity-systems | path |
| `unity_prefab_wire` | unity-systems | op |

- [ ] Validate this panel with its own source selection and a preview. Continue to Materials or Review queue, then return with selection, draft and scroll restored.

### Materials · materials

Approved home **Project / Asset Forge** · Pages 10 · M15

- **Start from** Texture set, shader or selected mesh.
- **Center** Lit object, channel and shader comparisons.
- **Inspector** Inputs, renderer, memory and assignments.
- **Continue to** Lighting or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `material_from_textures` | 2d-ui-design, 3d-modeling | name, albedo |
| `material_generate` | 2d-ui-design, 3d-modeling | prompt, name |
| `material_library` | 2d-ui-design, 3d-modeling, ideation-generalist | action |
| `shader_check` | 2d-ui-design, 3d-modeling | path |
| `shader_create` | 2d-ui-design, 3d-modeling | name |
| `shader_preview` | 2d-ui-design, 3d-modeling | No required fields |
| `texture_upscale` | 2d-ui-design, 3d-modeling | No required fields |
| `unity_create_material` | unity-systems | path |

- [ ] Validate this panel with its own source selection and a preview. Continue to Lighting or Review queue, then return with selection, draft and scroll restored.

### VFX · vfx

Approved home **Project / Asset Forge** · Pages 10 · M15

- **Start from** Emitter or effect preset.
- **Center** Loop, filmstrip and slow scrub.
- **Inspector** Spawn, timing and frame budget.
- **Continue to** Performance or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `vfx_build` | 2d-ui-design, 3d-modeling | name |
| `vfx_presets` | 2d-ui-design, 3d-modeling | action |
| `vfx_preview` | 2d-ui-design, 3d-modeling | name |

- [ ] Validate this panel with its own source selection and a preview. Continue to Performance or Review queue, then return with selection, draft and scroll restored.

## Animation

### Animator · animator

Approved home **Tools / Animation and sound** · Pages 12 · M16

- **Start from** Skeleton, rig or motion clip.
- **Center** Rig, pose, state graph and contact sheet.
- **Inspector** Retargeting, avatar and root motion.
- **Continue to** Cutscenes or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `animation_contact_sheet_renderer` | animation-rigging | path |
| `animator_build` | animation-rigging, unity-systems | name |
| `animator_inspect` | animation-rigging, unity-systems | path |
| `animator_spec` | animation-rigging, unity-systems | action |
| `auto_rig` | animation-rigging | input |
| `retarget` | animation-rigging | target, sources |
| `rig_setup` | animation-rigging, unity-systems | No required fields |
| `unity_create_animator` | unity-systems | path, clips |

- [ ] Validate this panel with its own source selection and a preview. Continue to Cutscenes or Review queue, then return with selection, draft and scroll restored.

### 2D animation · anim-2d

Approved home **Tools / Animation and sound** · Pages 12 · M16

- **Start from** Sprite or image sequence.
- **Center** Onion skin, atlas and animation preview.
- **Inspector** Slice, pivot, frame rate and rig.
- **Continue to** Animator or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `rig2d_setup` | 2d-ui-design, animation-rigging | name |
| `sprite_frames_generate` | 2d-ui-design, animation-rigging, orchestrator | action |
| `sprite_tool` | 2d-ui-design | op |
| `spritesheet_import` | 2d-ui-design, animation-rigging | sheet |
| `spritesheet_pack` | 2d-ui-design, animation-rigging | name |
| `unity_sprite_animation` | 2d-ui-design, animation-rigging, unity-systems | No required fields |
| `unity_sprite_slice` | 2d-ui-design, animation-rigging, unity-systems | path |

- [ ] Validate this panel with its own source selection and a preview. Continue to Animator or Review queue, then return with selection, draft and scroll restored.

### Cutscenes · cutscenes

Approved home **Tools / Animation and sound** · Pages 12 · M16

- **Start from** Shot, cue or selected clip.
- **Center** Shot monitor and synchronized tracks.
- **Inspector** Camera, blend, voice, signal and timing.
- **Continue to** Music or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `cutscene_build` | animation-rigging | name |
| `cutscene_preview` | animation-rigging | name |
| `cutscene_script` | animation-rigging, ideation-generalist | action |
| `lipsync_bake` | animation-rigging, audio-sound | lineIds, character |
| `lipsync_generate` | animation-rigging, audio-sound | No required fields |
| `lipsync_map` | animation-rigging, audio-sound | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Music or Review queue, then return with selection, draft and scroll restored.

## Audio

### Music · music

Approved home **Tools / Animation and sound** · Pages 12 · M16

- **Start from** Cue, stem or adaptive state.
- **Center** Synchronized mix, waveform and transition loop.
- **Inspector** Tempo, layers, intensity and peaks.
- **Continue to** Surface audio or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `audio_batch_master` | audio-sound | inputs, kind |
| `audio_generate` | audio-sound | kind |
| `music_analyze` | audio-sound | name |
| `music_build` | audio-sound | name |
| `music_fix` | audio-sound | name, cue, layer, fix |
| `music_hooks` | unity-systems | No required fields |
| `music_project` | audio-sound, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Surface audio or Review queue, then return with selection, draft and scroll restored.

### Surface audio · surface-audio

Approved home **Tools / Animation and sound** · Pages 12 · M16

- **Start from** Surface material, trigger or emitter.
- **Center** Footstep mapping, impact audition and reverb zones.
- **Inspector** Variation, attenuation and uncovered surfaces.
- **Continue to** Music or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `reverb_zones_build` | audio-sound, unity-systems | No required fields |
| `sfx_generate` | audio-sound | preset |
| `surface_audio_build` | audio-sound, unity-systems | No required fields |
| `surface_audio_map` | audio-sound, orchestrator, qa-telemetry, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Music or Playtests, then return with selection, draft and scroll restored.

## Gameplay

### Tweak · tweak

Approved home **Tools / Gameplay** · Pages 02 06 · M09 M14

- **Start from** Runtime object or eligible field.
- **Center** Live play preview with original values.
- **Inspector** Temporary overrides and Keep or Discard.
- **Continue to** Feel tuner or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `tweak_list` | unity-systems | No required fields |
| `tweak_set` | unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Feel tuner or Playtests, then return with selection, draft and scroll restored.

### Feel tuner · feel-tuner

Approved home **Tools / Gameplay** · Pages 02 06 · M09 M14

- **Start from** Character movement profile.
- **Center** Jump arc and response curves.
- **Inspector** Acceleration, timing and test values.
- **Continue to** Tweak or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `feel_apply` | unity-systems | target |
| `feel_profile` | unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Tweak or Playtests, then return with selection, draft and scroll restored.

### Physics FX · physics-fx

Approved home **Tools / Gameplay** · Pages 02 06 · M09 M14

- **Start from** Mesh or character.
- **Center** Cloth, joints or fracture simulation.
- **Inspector** Mass, collision layers and cost.
- **Continue to** Performance or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `cloth_setup` | 3d-modeling, animation-rigging, unity-systems | preset |
| `destructible_build` | 3d-modeling, unity-systems | intact, fractured |
| `fracture_mesh` | 3d-modeling | input |
| `ragdoll_build` | 3d-modeling, animation-rigging, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Performance or Playtests, then return with selection, draft and scroll restored.

### Vehicles · vehicles

Approved home **Tools / Gameplay** · Pages 02 06 · M09 M14

- **Start from** Vehicle controller.
- **Center** Torque and speed charts with test track.
- **Inspector** Gearing, handling and drive type.
- **Continue to** Tweak or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `vehicle_apply` | unity-systems | No required fields |
| `vehicle_profile` | ideation-generalist, unity-systems | action |
| `vehicle_test_track` | unity-systems | kind |

- [ ] Validate this panel with its own source selection and a preview. Continue to Tweak or Playtests, then return with selection, draft and scroll restored.

### Cameras · cameras

Approved home **Tools / Gameplay** · Pages 02 06 · M09 M14

- **Start from** Camera rig or tracked subject.
- **Center** Framing, safe areas and live camera view.
- **Inspector** Lens, follow target and damping.
- **Continue to** Cutscenes or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `camera_rig` | animation-rigging, ideation-generalist, unity-systems | action |
| `camera_rig_build` | animation-rigging, unity-systems | name |
| `camera_rig_live` | animation-rigging, qa-telemetry, unity-systems | name, action |
| `camera_rig_preview` | animation-rigging, unity-systems | name |

- [ ] Validate this panel with its own source selection and a preview. Continue to Cutscenes or Playtests, then return with selection, draft and scroll restored.

### Enemy AI · enemy-ai

Approved home **Tools / Gameplay** · Pages 02 06 · M09 M14

- **Start from** Behavior tree or active agent.
- **Center** State trace and scene overlays.
- **Inspector** Conditions, transitions and diagnostics.
- **Continue to** Difficulty or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `ai_debug` | qa-telemetry, unity-systems | action |
| `ai_tree_build` | unity-systems | path |
| `ai_tree_check` | qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Difficulty or Playtests, then return with selection, draft and scroll restored.

## Design

### Design doc · design-doc

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Selected section or symbol.
- **Center** Structured design document and references.
- **Inspector** Linked systems and revision.
- **Continue to** Knowledge or Narrative.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `gdd_and_symbol_indexer` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, ideation-generalist, orchestrator, qa-telemetry, unity-systems | No required fields |
| `gdd_sections` | 2d-ui-design, ideation-generalist, orchestrator, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Knowledge or Narrative, then return with selection, draft and scroll restored.

### Knowledge · knowledge

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Search term or project topic.
- **Center** Ranked passages and sources.
- **Inspector** Origin, owner and memory scope.
- **Continue to** Design doc or Chat.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `knowledge_remember` | ideation-generalist, orchestrator | text |
| `knowledge_search` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, ideation-generalist, orchestrator, qa-telemetry, unity-systems | No required fields |
| `memory_append` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, ideation-generalist, orchestrator, qa-telemetry, unity-systems | bullet |

- [ ] Validate this panel with its own source selection and a preview. Continue to Design doc or Chat, then return with selection, draft and scroll restored.

### Narrative · narrative

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Dialogue file or line.
- **Center** Branch map with voiced line playback.
- **Inspector** Speaker, localization and validation.
- **Continue to** Cutscenes or Localization.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `dialogue_check` | 2d-ui-design, ideation-generalist, qa-telemetry | No required fields |
| `dialogue_lines` | 2d-ui-design | No required fields |
| `voice_dub` | audio-sound | action |
| `voice_dub_status` | audio-sound, orchestrator, qa-telemetry | No required fields |
| `voice_lines_generate` | audio-sound | No required fields |
| `voice_list` | audio-sound | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Cutscenes or Localization, then return with selection, draft and scroll restored.

### Progression · progression

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Quest or milestone.
- **Center** Reachability and critical path.
- **Inspector** Prerequisites and dead ends.
- **Continue to** Tutorial or Balance.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `progression_check` | ideation-generalist, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Tutorial or Balance, then return with selection, draft and scroll restored.

### UI flow · ui-flow

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Screen or selected control.
- **Center** Navigation graph and resolution previews.
- **Inspector** State, bindings and safe areas.
- **Continue to** Accessibility or Localization.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `input_rebind_ui_create` | unity-systems | No required fields |
| `ui_flow` | 2d-ui-design, ideation-generalist, orchestrator, unity-systems | action |
| `ui_resolution_matrix_renderer` | 2d-ui-design, qa-telemetry | uxmlPath |
| `ui_screen_generate` | 2d-ui-design, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Accessibility or Localization, then return with selection, draft and scroll restored.

### Tutorial · tutorial

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Mechanic or onboarding step.
- **Center** Interactive walkthrough and triggers.
- **Inspector** Input hint, conditions and completion.
- **Continue to** UI flow or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `tutorial_mechanics` | 2d-ui-design, ideation-generalist | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to UI flow or Playtests, then return with selection, draft and scroll restored.

### Balance · balance

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Table, row or simulation seed.
- **Center** Distributions and before/after charts.
- **Inspector** Inputs, tolerances and outliers.
- **Continue to** Difficulty or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `balance_simulate` | ideation-generalist, unity-systems | No required fields |
| `data_table` | ideation-generalist, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Difficulty or Playtests, then return with selection, draft and scroll restored.

### Items · items

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Item or loot group.
- **Center** Icon, inventory card and simulated drops.
- **Inspector** Stats, rarity, recipe and references.
- **Continue to** Balance or Asset Forge.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `items_build` | unity-systems | No required fields |
| `items_design` | 2d-ui-design, ideation-generalist, orchestrator, qa-telemetry, unity-systems | action |
| `items_icons` | 2d-ui-design, unity-systems | No required fields |
| `loot_simulate` | ideation-generalist, qa-telemetry, unity-systems | table |

- [ ] Validate this panel with its own source selection and a preview. Continue to Balance or Asset Forge, then return with selection, draft and scroll restored.

### Abilities · abilities

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Ability or existing set.
- **Center** Timing curve and effect preview.
- **Inspector** Costs, cooldown and validation.
- **Continue to** Balance or VFX.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `ability_balance` | ideation-generalist, qa-telemetry, unity-systems | No required fields |
| `ability_build` | unity-systems | name |
| `ability_design` | ideation-generalist, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Balance or VFX, then return with selection, draft and scroll restored.

### Difficulty · difficulty

Approved home **Tools / Design** · Pages 01 04 · M14 M22

- **Start from** Profile or selected playtest.
- **Center** Challenge curves and cohort comparison.
- **Inspector** Fit range, seed and samples.
- **Continue to** Balance or Heatmaps.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `difficulty_fit` | ideation-generalist, qa-telemetry, unity-systems | name |
| `difficulty_profile` | ideation-generalist, qa-telemetry, unity-systems | action |
| `difficulty_simulate` | ideation-generalist, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Balance or Heatmaps, then return with selection, draft and scroll restored.

## Engineering

### Code health · code-health

Approved home **Tools / Engineering** · Pages 04 07 · M14 M22

- **Start from** Diagnostic or changed file.
- **Center** Linked issue list and source excerpts.
- **Inspector** Rule, severity and proposed fix.
- **Continue to** Coverage or Architecture.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `code_health` | qa-telemetry, unity-systems | No required fields |
| `unity_compile` | qa-telemetry, unity-systems | No required fields |
| `unity_console` | qa-telemetry, unity-systems | No required fields |
| `unity_live_eval` | qa-telemetry, unity-systems | code |

- [ ] Validate this panel with its own source selection and a preview. Continue to Coverage or Architecture, then return with selection, draft and scroll restored.

### Architecture · architecture

Approved home **Tools / Engineering** · Pages 04 07 · M14 M22

- **Start from** Assembly or dependency.
- **Center** Module graph and constraint violations.
- **Inspector** Rule source, ownership and dependencies.
- **Continue to** Code health or Coverage.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `architecture_check` | orchestrator, qa-telemetry, unity-systems | No required fields |
| `architecture_rules` | orchestrator, qa-telemetry, unity-systems | No required fields |
| `netcode_check` | qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Code health or Coverage, then return with selection, draft and scroll restored.

### Coverage · coverage

Approved home **Tools / Engineering** · Pages 04 07 · M14 M22

- **Start from** Class, system or candidate SHA.
- **Center** Coverage map and missing cases.
- **Inspector** Test generator inputs and evidence.
- **Continue to** Code health or Playtests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `coverage_gaps` | orchestrator, qa-telemetry, unity-systems | No required fields |
| `coverage_map` | orchestrator, qa-telemetry, unity-systems | No required fields |
| `tests_generate` | orchestrator, qa-telemetry, unity-systems | types |
| `unity_run_tests` | qa-telemetry, unity-systems | mode |

- [ ] Validate this panel with its own source selection and a preview. Continue to Code health or Playtests, then return with selection, draft and scroll restored.

### Upgrades · upgrades

Approved home **Tools / Engineering** · Pages 04 07 · M14 M22

- **Start from** Package or save schema.
- **Center** Version and migration diff.
- **Inspector** Compatibility, backup and rollback.
- **Continue to** Setup or Checkpoints.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `save_migration_scaffold` | qa-telemetry, unity-systems | No required fields |
| `save_schema_snapshot` | qa-telemetry, unity-systems | No required fields |
| `unity_package_add` | unity-systems | name |

- [ ] Validate this panel with its own source selection and a preview. Continue to Setup or Checkpoints, then return with selection, draft and scroll restored.

## Game

### Playtests · playtests

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Scene, route or QA candidate.
- **Center** Final Game view, event ruler and replay.
- **Inspector** Capture owner, device, seed and SHA.
- **Continue to** Heatmaps or Golden tests.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `playtest_list` | ideation-generalist, orchestrator, qa-telemetry, unity-systems | No required fields |
| `unity_input_record` | qa-telemetry | action |
| `unity_input_replay` | qa-telemetry | replayPath |
| `unity_multiplayer_scene` | unity-systems | No required fields |
| `unity_play_mode` | qa-telemetry, unity-systems | action |
| `unity_play_session` | qa-telemetry | action |
| `unity_play_step` | qa-telemetry | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Heatmaps or Golden tests, then return with selection, draft and scroll restored.

### Heatmaps · heatmaps

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Run or gameplay cohort.
- **Center** Spatial overlay and event density.
- **Inspector** Time range, filters and sample count.
- **Continue to** Playtests or Difficulty.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `playtest_heatmap` | ideation-generalist, qa-telemetry | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Playtests or Difficulty, then return with selection, draft and scroll restored.

### Golden tests · golden

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Baseline and new capture.
- **Center** Expected, actual and image difference.
- **Inspector** Threshold, renderer and revision.
- **Continue to** Playtests or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `golden_accept` | qa-telemetry | run, keys, reason |
| `golden_capture` | qa-telemetry | No required fields |
| `golden_compare` | qa-telemetry | No required fields |
| `unity_screenshot` | 2d-ui-design, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Playtests or Review queue, then return with selection, draft and scroll restored.

### Soak tests · soak

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Scenario and target machine.
- **Center** Frame, memory and error timelines.
- **Inspector** Duration, thresholds and stop conditions.
- **Continue to** Performance or Crashes.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `soak_report` | qa-telemetry | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Performance or Crashes, then return with selection, draft and scroll restored.

### Crashes · crashes

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Crash or player log.
- **Center** Symbolized trace and reproduction steps.
- **Inspector** Build identity, platform and evidence.
- **Continue to** Code health or Backlog.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `crash_list` | qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Code health or Backlog, then return with selection, draft and scroll restored.

### Performance · performance

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Profiler capture or build.
- **Center** Frame-time, memory and size comparison.
- **Inspector** Budgets, proposed fixes and verification.
- **Continue to** Soak tests or Release.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `build_size_report` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, qa-telemetry, unity-systems | No required fields |
| `perf_audit` | 3d-modeling, orchestrator, qa-telemetry, unity-systems | No required fields |
| `perf_fix` | 3d-modeling, unity-systems | No required fields |
| `perf_history` | 3d-modeling, orchestrator, qa-telemetry, unity-systems | No required fields |
| `perf_verify` | 3d-modeling, unity-systems | findings |
| `unity_profiler_gate` | qa-telemetry | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Soak tests or Release, then return with selection, draft and scroll restored.

### Accessibility · accessibility

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Screen or gameplay task.
- **Center** Contrast, focus, input and readability checks.
- **Inspector** Severity, affected control and alternatives.
- **Continue to** UI flow or Localization.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `accessibility_audit` | 2d-ui-design, qa-telemetry | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to UI flow or Localization, then return with selection, draft and scroll restored.

### Devices · devices

Approved home **Game / QA** · Pages 06 · M09 M22

- **Start from** Connected test target.
- **Center** Device sessions, player logs and screenshots.
- **Inspector** Platform, availability and installation state.
- **Continue to** Playtests or Crashes.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Playtests or Crashes, then return with selection, draft and scroll restored.

## Agent

### Workflows · workflows

Approved home **Agent / Workflows** · Pages 03 04 · M11

- **Start from** Active feature.
- **Center** Task graph, runs and files.
- **Inspector** Blocker and next eligible action.
- **Continue to** Workflow details or Activity.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `studio_job` | 2d-ui-design, ideation-generalist, orchestrator, qa-telemetry, unity-systems | kind |

- [ ] Validate this panel with its own source selection and a preview. Continue to Workflow details or Activity, then return with selection, draft and scroll restored.

### Activity · activity

Approved home **Agent / Workflows** · Pages 03 04 · M11

- **Start from** Run, role or receipt.
- **Center** Time-ordered events with artifacts.
- **Inspector** Duration, route and retry reason.
- **Continue to** Workflows or Agent review.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `report_progress` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, ideation-generalist, orchestrator, qa-telemetry, unity-systems | message |
| `studio_status` | ideation-generalist, orchestrator, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Workflows or Agent review, then return with selection, draft and scroll restored.

### Workflow details · blueprint

Approved home **Agent / Workflows** · Pages 03 04 · M11

- **Start from** Proposed feature.
- **Center** Target reference and dependency table.
- **Inspector** Constraints, critique and plan decision.
- **Continue to** Workflows or Review queue.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Workflows or Review queue, then return with selection, draft and scroll restored.

### Chat · chat

Approved home **Agent / Workflows** · Pages 03 04 · M11

- **Start from** Selected object or file.
- **Center** Conversation with referenced assets.
- **Inspector** Pinned context, route and budget.
- **Continue to** Workflow details or Activity.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Workflow details or Activity, then return with selection, draft and scroll restored.

### Review queue · review

Approved home **Agent / Reviews** · Pages 05 07 · M12 M13

- **Start from** Pending submission.
- **Center** Current and proposed results with verified files.
- **Inspector** Checks, feedback, destination and decision.
- **Continue to** Workflows or Agent review.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `submit_for_review` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound | path, assetId |

- [ ] Validate this panel with its own source selection and a preview. Continue to Workflows or Agent review, then return with selection, draft and scroll restored.

### Agent review · agent-review

Approved home **Agent / Reviews** · Pages 05 07 · M12 M13

- **Start from** Role, turn or proposal.
- **Center** Trace, tool calls and quality findings.
- **Inspector** Permissions, evidence and disposition.
- **Continue to** Activity or Review queue.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `agent_stats` | ideation-generalist, orchestrator | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Activity or Review queue, then return with selection, draft and scroll restored.

## Workspace

### Checkpoints · checkpoints

Approved home **Workspace / Projects and history** · Pages 08 09 · M17 M19

- **Start from** Saved project revision.
- **Center** Change list and restore comparison.
- **Inspector** Digest, exclusions and recovery copy.
- **Continue to** Projects or Workflows.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Projects or Workflows, then return with selection, draft and scroll restored.

### Projects · workspace

Approved home **Workspace / Projects and history** · Pages 08 09 · M17 M19

- **Start from** Branch, project or checkpoint.
- **Center** History, file changes and reconciliation.
- **Inspector** LFS, devices, jobs and service receipts.
- **Continue to** Checkpoints or Setup.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `scene_merge_status` | orchestrator, unity-systems | No required fields |
| `shared_kit_install` | unity-systems | id |
| `shared_kits_list` | orchestrator, unity-systems | No required fields |
| `shared_library_import` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound | id |
| `shared_library_search` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, orchestrator, unity-systems | No required fields |
| `workspace_projects` | orchestrator | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Checkpoints or Setup, then return with selection, draft and scroll restored.

## Build

### Release · release

Approved home **Build / Release** · Pages 14 · M22

- **Start from** Release candidate.
- **Center** Readiness by revision and target.
- **Inspector** Required checks, exceptions and output.
- **Continue to** Ship & publish or Licenses.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `release_prepare` | orchestrator | No required fields |
| `release_status` | 2d-ui-design, 3d-modeling, animation-rigging, audio-sound, ideation-generalist, orchestrator, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Ship & publish or Licenses, then return with selection, draft and scroll restored.

### Ship & publish · ship

Approved home **Build / Release** · Pages 14 · M22

- **Start from** Build profile or platform.
- **Center** Scene list, artifacts and build history.
- **Inspector** Runner, modules, signing and explicit publish plan.
- **Continue to** Game CI or Release.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `publish_plan` | orchestrator, qa-telemetry | No required fields |
| `steam_achievements` | qa-telemetry, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to Game CI or Release, then return with selection, draft and scroll restored.

### Store kit · store-kit

Approved home **Build / Release** · Pages 14 · M22

- **Start from** Capture, clip or store target.
- **Center** Crop guides and storefront previews.
- **Inspector** Dimensions, regions and export formats.
- **Continue to** Licenses or Release.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Licenses or Release, then return with selection, draft and scroll restored.

### Game CI · game-ci

Approved home **Build / Release** · Pages 14 · M22

- **Start from** Pipeline or commit.
- **Center** Job graph and log excerpts.
- **Inspector** Runner, trigger, cost and artifacts.
- **Continue to** Ship & publish or Performance.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `game_ci_preview` | orchestrator, qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Ship & publish or Performance, then return with selection, draft and scroll restored.

### Licenses · licenses

Approved home **Build / Release** · Pages 14 · M22

- **Start from** Dependency or asset set.
- **Center** Attribution and unresolved rights.
- **Inspector** Source, usage scope and blockers.
- **Continue to** Release or Store kit.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `license_audit` | qa-telemetry, unity-systems | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Release or Store kit, then return with selection, draft and scroll restored.

### Devlog · devlog

Approved home **Build / Release** · Pages 14 · M22

- **Start from** Feature, release or date range.
- **Center** Draft with selected clips and changes.
- **Inspector** Audience, redactions and export.
- **Continue to** Store kit or Release.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Store kit or Release, then return with selection, draft and scroll restored.

### Localization · localization

Approved home **Build / Release** · Pages 14 · M22

- **Start from** String table, locale or screen.
- **Center** Language comparison and overflow captures.
- **Inspector** Missing entries, RTL and fallback.
- **Continue to** UI flow or Accessibility.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `l10n_visual_qa` | 2d-ui-design, qa-telemetry | action |
| `localization_string_extractor` | 2d-ui-design, qa-telemetry, unity-systems | paths |
| `unity_localization_tables` | 2d-ui-design, qa-telemetry, unity-systems | action |

- [ ] Validate this panel with its own source selection and a preview. Continue to UI flow or Accessibility, then return with selection, draft and scroll restored.

## Settings

### Usage & budgets · usage

Approved home **Settings / System and tools** · Pages 15 16 · M22

- **Start from** Account, run or date range.
- **Center** Cost and token history.
- **Inspector** Limits, alerts and remaining allowance.
- **Continue to** Agent review or Settings.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `usage_report` | orchestrator, qa-telemetry | No required fields |

- [ ] Validate this panel with its own source selection and a preview. Continue to Agent review or Settings, then return with selection, draft and scroll restored.

### Settings · settings

Approved home **Settings / System and tools** · Pages 15 16 · M22

- **Start from** Project or machine preference.
- **Center** Scoped settings and current layout.
- **Inspector** Effective value, source and reset.
- **Continue to** Usage & budgets or Toolchain & keys.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Usage & budgets or Toolchain & keys, then return with selection, draft and scroll restored.

### Setup · setup

Approved home **Settings / System and tools** · Pages 15 16 · M22

- **Start from** Selected project or starter kit.
- **Center** Readiness checks and proposed file list.
- **Inspector** Pinned versions, permissions and missing steps.
- **Continue to** Toolchain & keys or Projects.

| Individual tool | Advertised roles | Required inputs by schema |
|---|---|---|
| `doctor_quick` | orchestrator, qa-telemetry, unity-systems | No required fields |
| `system_kits_list` | 2d-ui-design, ideation-generalist, orchestrator, unity-systems | No required fields |
| `unity_setup_project` | unity-systems | No required fields |
| `unity_starter_kit_install` | unity-systems | kit |
| `unity_starter_scene` | unity-systems | kit |
| `unity_system_kit_hookup` | unity-systems | kit |

- [ ] Validate this panel with its own source selection and a preview. Continue to Toolchain & keys or Projects, then return with selection, draft and scroll restored.

### Toolchain & keys · toolchain

Approved home **Settings / System and tools** · Pages 15 16 · M22

- **Start from** Runtime or provider.
- **Center** Detected capabilities and compatibility.
- **Inspector** Executable, version and private credential status.
- **Continue to** Setup or Settings.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Setup or Settings, then return with selection, draft and scroll restored.

## Tools

### All tools · tools

Approved home **Tools / Search** · Pages 02 10 · M14

- **Start from** Selection or search text.
- **Center** Grouped tool destinations.
- **Inspector** Requirements, restrictions and favorites.
- **Continue to** Asset Forge or Playtests.

This page coordinates existing manual actions or linked tools. There is no exclusive MCP command assigned to this page.

- [ ] Validate this panel with its own source selection and a preview. Continue to Asset Forge or Playtests, then return with selection, draft and scroll restored.
