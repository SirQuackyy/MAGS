# `com.studio.agentbridge` — Editor mailbox protocol v1

The Rust side (`studio-core::unity`, used by `gamedev-studio-mcp` and the app)
talks to the Unity Editor through a **file mailbox** inside the project's
`Library/` folder. There is deliberately **no network listener**: nothing is
reachable from other machines or users, and no port has to be opened. The
mailbox lives under `Library/`, which Unity never imports and git ignores.

```
<UnityProject>/Library/AgentBridge/
├── heartbeat.json         # written by the Editor every ~1 s
├── inbox/<id>.json        # requests   (written by Rust, consumed by Unity)
├── outbox/<id>.json       # responses  (written by Unity, consumed by Rust)
├── jobs/<id>.json         # Unity-private: in-flight async jobs that must
│                          # survive domain reloads (play-mode entry, recompiles)
├── requests/<id>.json     # Unity → Studio requests (Agent Studio window, menus, bug reports)
├── studio-status.json     # Studio → Unity status snapshot (written by the app)
├── recording.json         # Unity-private: armed/active `input_record` playtest (0.5.0)
├── ai-session.json        # Unity-private: running AI `play_session` (caps, start scene) (0.6.0)
├── tweak-session.json     # Unity-private: fields tweaked in Play Mode + pending keep/discard changes (0.7.0)
├── build-reports/<ts>-<target>.json  # per-asset packed sizes after `build_player` (0.7.0)
└── shots/<id>.png         # screenshots (`screenshot` command, bug reports)
```

## Atomic writes

Both sides write `<name>.json.tmp` and then rename to `<name>.json`.
Readers ignore `*.tmp`. Rust deletes the outbox file after reading it.
Unity deletes the inbox file once the request is accepted (moved to a job or
answered).

## heartbeat.json

```json
{
  "protocol": 1,
  "bridgeVersion": "0.3.0",
  "unityVersion": "6000.0.32f1",
  "projectPath": "C:/Games/MyGame",
  "projectName": "MyGame",
  "pid": 12345,
  "isPlaying": false,
  "isCompiling": false,
  "isUpdating": false,
  "busyJobId": null,
  "utcMs": 1765400000000
}
```

The Editor is considered **online** if `utcMs` is < 5 s old. Rust falls back to
batch mode (below) when offline and the caller allows it.

## Request (`inbox/<id>.json`)

```json
{
  "protocol": 1,
  "id": "0193b0c2-…",            // UUID, also the file name
  "command": "scene_graph",      // [CliCommand] name
  "args": { … },                 // command-specific JSON object
  "timeoutMs": 30000,
  "role": "unity-systems",       // calling agent role (for logging/guards)
  "createdUtcMs": 1765400000000
}
```

## Response (`outbox/<id>.json`)

```json
{
  "protocol": 1,
  "id": "0193b0c2-…",
  "ok": true,
  "result": { … },               // command-specific JSON (null on error)
  "error": null,                 // string when ok=false
  "logs": ["…"],                 // Debug.Log/Warning/Error captured during the command
  "durationMs": 12
}
```

Unknown commands, malformed JSON, or exceptions produce `ok:false` with a
message; the bridge must never throw out of `EditorApplication.update`.

## Commands

All commands are static methods tagged `[CliCommand("name")]`, signature
`static object Run(JObject args)` (sync) or `static CliAsync Run(JObject args)`
(async — completes over later Editor ticks, possibly across domain reloads).
The registry is discovered with `TypeCache.GetMethodsWithAttribute<CliCommand>()`,
so projects can add their own commands.

| command | kind | args | result |
|---|---|---|---|
| `ping` | sync | `{}` | `{bridgeVersion, unityVersion, projectPath, projectName, productName, isPlaying, commands:[…]}` |
| `scene_graph` | sync | `{scenePath?, prefabPath?, maxDepth?=8, includeComponents?=true, includeFields?=false}` — neither path ⇒ active scene(s) | `{source, roots:[Node]}` where `Node = {name, path, active, tag, layer, components:[{type, fields?:{propertyPath: value}}], prefabSource?, children:[Node]}` |
| `prefab_wire` | sync | `{assetPath, objectPath, op, …}` (see below) | `{changed:[…], saved:true}` |
| `eval` | sync | `{code, usings?:[…]}` | `{value, valueType, compiler:"roslyn-scripting"\|"csc"}` |
| `asset_refresh` | sync | `{paths?:[…]}` | `{imported:[…]}` |
| `run_tests` | async | `{mode:"PlayMode"\|"EditMode", filter?, assemblies?:[…]}` | `{passed, failed, skipped, durationS, failures:[{name, message, stack}]}` |
| `input_replay` | async | `{replayPath, scenePath?, probeObjectPath?, timeScale?=1}` | `{framesSimulated, durationS, samples:[{t, position:[x,y,z], velocity:[x,y,z]}], peakSpeed, avgSpeed}` |
| `profiler_capture` | async | `{scenePath?, seconds?=5, warmupSeconds?=1}` | `{frames, frameTimeMs:{avg,p50,p95,p99,max}, drawCalls:{avg,max}, setPassCalls:{avg,max}, gcAllocBytesPerFrame:{avg,max}, triangles:{avg,max}}` |
| `build_player` | async | `{outputPath, target?="windows64"\|"macos"\|"linux64"\|"android"\|"ios"\|"webgl" (default: the Editor's desktop), development?=true, scenes?:[…], android?:{appBundle?=false, keystore?, keyAlias?}}` *(targets beyond windows64/macos and `android` 0.5.0)* — desktop/Android outputs get their extension (`.exe`, `.app`, `.x86_64`, `.apk`/`.aab`) appended when `outputPath` is a folder; `ios` (Mac Editor only: an Xcode project) and `webgl` (index.html + Build/) write into the `outputPath` folder. Fails fast if the target's Build Support module is missing (`BuildPipeline.IsBuildTargetSupported`). Per-build settings are applied and **restored** afterwards so project files are unchanged: WebGL compression `Disabled` for development builds, `Gzip` + decompression fallback for release builds (any static server works); Android `buildAppBundle` and, with `keystore`, a custom keystore whose passwords are read **only** from the environment variables `STUDIO_ANDROID_KEYSTORE_PASS` / `STUDIO_ANDROID_KEYALIAS_PASS` of a batch-mode Editor (the studio never puts them in the mailbox). | `{result:"Succeeded"\|…, totalSizeBytes, durationS, outputPath, target, development, webglCompression?, errors:[…], sizeReport?}` — `sizeReport` *(0.7.0)*: `Library/AgentBridge/build-reports/<tsMs>-<target>.json` = `{version:1, target, platform, tsMs, result, totalSize, outputPath, assets:[{path, type, bytes}] (≤5000, largest first), assetsTruncated}` from `BuildReport.packedAssets` (null if it could not be written) |
| `import_audit` *(0.7.0)* | sync | `{platform?="Standalone"\|"Android"\|"iPhone"\|"WebGL" (studio names standalone/android/ios/webgl also accepted), folders?=["Assets"], paths?:[…], audio?=true, limit?=3000 (≤20000)}` — read-only. Textures (`t:Texture2D`), audio clips and models under `folders` (or exactly `paths`), skipping `Editor/` and `_Unused/` folders | `{platform, textures:[{path, width, height, maxSize, format (override or "Automatic"), autoFormat, compression, overridden, mipmaps, textureType, srgb, npotScale, readable, filterMode, fileBytes}], audio:[{path, length, channels, frequency, loadType, compressionFormat, quality, sampleRateSetting, sampleRate, forceToMono, overridden, fileBytes}], models:[{path, triangles, vertices, meshes, readable, meshCompression, uvChannels, blendShapes, skinned, hasLodGroup, fileBytes}], truncated}` |
| `import_fix` *(0.7.0)* | sync | `{platform, fixes:[{path:"Assets/…", kind:"texture"\|"audio"\|"model", settings:{…}}] (≤2000), dryRun?=false}` — texture: `maxSize` (power of two 32–16384), `format` (Automatic, ASTC_4x4…12x12, ETC2_RGB4, ETC2_RGBA8, DXT1, DXT5, BC4–BC7, RGBA32, RGB24), `compression`, `overridden` (these go to the platform override), `mipmaps`, `srgb`, `readable`, `textureType` (Default/NormalMap/Sprite), `npotScale`; audio: `loadType`, `compressionFormat` (PCM/Vorbis/ADPCM/AAC), `quality` 0–1, `sampleRateSetting`, `sampleRate`, `overridden:false` (removes the override), `forceToMono`; model: `readable`, `meshCompression`. Applied in one `StartAssetEditing` batch | `{platform, dryRun, applied:[{path, kind, previous:{…same keys…}, applied:{…}}], errors:[{path, error}]}` — `previous` re-applied through `import_fix` restores the old settings (the studio's undo) |
| `lod_group_create` *(0.7.0)* | sync | `{lods:["Assets/…" LOD0 first, 2–8 models/prefabs], output:"Assets/….prefab", heights?:[0.6, 0.25, 0.06] (strictly decreasing), overwrite?=false}` — instantiates every level under one root with a `LODGroup` and saves it as a prefab | `{prefab, lods:[{height, renderers}]}` |
| `perf_scene_audit` *(0.9.0)* | sync | `{scenePath? (opened additively and closed again; default: every loaded scene), limit?=20000}` — facts for the studio's Perf fixer (the rules live in the studio) | `{scenes, pipeline:"builtin"\|"URP"\|"HDRP"\|"custom:<type>", srpBatcher, renderers:[{id (GlobalObjectId), path, scene, kind, skinned, mesh:"<asset>::<name>", triangles, materials:[key], staticBatching, movable, movingReason, castsShadows, size (m), lodGroup}], materials:[{key (asset path or "instance:<name>"), name, shader, shaderPath ("Assets/…" project shaders only), instancing, signature (hash of shader + property values + keywords + queue), users}], lights:[{id, path, kind, mode:"realtime"\|"mixed"\|"baked", shadows, range}], bodies:[{id, path, kinematic, colliders, nonConvexMesh}], truncated}` |
| `perf_capture_detail` *(0.9.0)* | async, exclusive | `{scenePath?, seconds?=5 (≤300), warmupSeconds?=1.5}` — like `profiler_capture`, from the profiler counters/markers this Editor has (looked up by name via `ProfilerRecorderHandle.GetAvailable`) | `{frames, scenePath, frameTimeMs:{avg,p50,p95,p99,max}, framesOverBudget, renderThreadMs:{…}\|null, batches, setPassCalls, drawCalls, triangles, gcAllocBytesPerFrame, physicsMs, animationMs, scriptsMs: {avg,max}\|null, updateTypes:[{typeName, count}] (active MonoBehaviours implementing Update/FixedUpdate/LateUpdate, top 30), markers:[names used]}` |
| `perf_fix` *(0.9.0)* | sync | `{ops:[{op:"static_batching"\|"shadows_off"\|"convex_colliders", targets:[GlobalObjectId]} \| {op:"enable_instancing", materials:["Assets/….mat"]}], dryRun?=false}` or `{revert:[applied items]}` — one Undo group "Perf fixer"; touched scenes are saved, materials via `SaveAssets` | `{applied:[{op, target, path, previous}], errors:[{target, error}], saved:[scene paths], dryRun}` — `convex_colliders` reports one item per MeshCollider (target = the collider's GlobalObjectId); re-sending `applied` as `revert` restores every previous value |
| `difficulty_profile_apply` *(0.9.0)* | sync | `{path:"Assets/….asset", profile:{enabled, targetDeathsPer10Min, targetBand, targetDamagePerMinute, initialLevel, minLevel, maxLevel, gain, hysteresis, maxStep, updateInterval, windowSeconds, assistLevel, deathsWeight, damageWeight, checkpointWeight, accuracyWeight, checkpointPar, accuracyTarget, parameters:[{name, label, points:[{x, y}]}]}}` — creates/updates `Game.Starter.Difficulty.DifficultyProfile` (the `difficulty` starter kit; looked up by name) through SerializedObject | `{path, created, fieldsSet, missing:[field names the asset doesn't have]}` |
| `release_version` *(0.10.0)* | sync (`set`: Edit Mode only) | `{action:"get"}` or `{action:"set", version?, androidVersionCode? (1–2100000000), iosBuildNumber? (digits and dots)}` — the Release tab's version fields; missing / null = unchanged; `set` saves the project settings | `{bundleVersion, androidVersionCode, iosBuildNumber, saved?}` |
| `surface_audio_build` *(0.10.0)* | sync | `{asset:"Assets/….asset", clips:["Assets/….wav"], definition:{defaultSurface, settings:{strideM, walkSpeed, runSpeed, footstepVolume:[min,max], impactMinSpeed, impactMaxSpeed, impactHeavySpeed, impactCooldownMs, maxVoices, occlusionRateHz, occlusionCutoffHz, occlusionVolume}, surfaces:[{id, name, physicsMaterials, terrainLayers, tags, volume, pitch, events:[{kind:"footstep"\|"land"\|"impact_light"\|"impact_heavy", clips:[index into clips], volume:[min,max], pitch:[min,max]}]}]}, silent?:[cells without takes], force?=false}` — the studio's `surface_audio::build_plan`; creates/updates `Game.Starter.SurfaceAudio.SurfaceAudioMap` (the `surface-audio` kit; looked up by name) via `ApplyDefinition(json, clips)`; an asset with `managedByStudio` off is left alone unless `force` | `{asset, created, surfaces, clips, missingClips:[paths that are not AudioClips], next}` or `{asset, skipped:true, message}` |
| `reverb_zones_build` *(0.10.0)* | sync | `{zones:[{name, position:[x,y,z], preset (UnityEngine.AudioReverbPreset name; "CarpetedHallway"/"CarpettedHallway" both accepted), minDistance, maxDistance}], rootName?="ReverbZones"}` — replaces the root of that name in the active scene (Undo-able) with one AudioReverbZone child per zone; the scene is marked dirty, not saved | `{root, scene, zones:[{name, preset, minDistance, maxDistance}], skipped:["<name>: unknown preset …"], note}` |
| `spritesheet_import` *(0.10.0)* | sync | `{sheet:"Assets/….png", rects:[{name, x, y, w, h, pivot:[x,y]}] (top-left origin), pixelsPerUnit?, filterMode?="point"\|"bilinear", animations:[{name, fps, loop, frames:[frame names, holds expanded]}], clipsFolder?="Assets/_Project/Art/Animations", controllerPath?:"Assets/….controller", name?}` — the studio's `anim2d::import_plan`; imports the sheet if the Editor has not yet, then `sprite_slice` + one `sprite_animation` per action (`<clipsFolder>/<name>_<action>.anim`; the first action becomes the default state) | `{sheet, slice:{…sprite_slice result}, clips:[{…sprite_animation result, clip}], controller, next}` |
| `rig2d_setup` *(0.10.0)* | sync | `{prefab:"Assets/….prefab", name?, pixelsPerUnit, parts:[{name, sprite:"Assets/….png[#sub]", parent ("" for the root), joint:[x,y] (0..1 in the part sprite), position:[x,y] (units from the parent joint), order}]}` — cut-out rig: one bone GameObject per part with a child SpriteRenderer offset so the joint sits on the bone; saved with `PrefabUtility.SaveAsPrefabAsset`. SpriteSkin weights have no public authoring API (com.unity.2d.animation's weight generator is internal), so mesh-deform rigs are a Skinning Editor step | `{prefab, parts, missingSprites:[…], next}` |
| `localization_sync` | sync | `{csvPath, tableCollection, locale?="en"}` | `{added, updated, available:bool}` (`available:false` if `com.unity.localization` is not installed) |
| `import_staged` | sync | `{from, to}` — both project-relative; `to` must be under `Assets/` | `{imported:[…]}` |
| `compile` | async | `{timeoutSec?=180}` — `AssetDatabase.Refresh` + `CompilationPipeline.RequestScriptCompilation`; when nothing compiled but the project is broken, one clean-cache recompile collects the errors | `{compiled, succeeded, errors:[{file, line, column, code, message}], warnings:[…same], durationMs}` (`file` project-relative, `/`; `code` e.g. `"CS0103"`) |
| `console` | sync | `{sinceUtcMs?, limit?=200, minLevel?="log"\|"warning"\|"error"}` — 2000-entry ring persisted in `console.jsonl` | `{entries:[{utcMs, level:"log"\|"warning"\|"error"\|"exception"\|"assert", message, stack}]}` (oldest first) |
| `screenshot` | sync / async | `{view?="game"\|"scene"\|"camera", cameraPath?, width?=1280, height?=720}` — play-mode Game view is async (`ScreenCapture.CaptureScreenshot`, Game view resolution); camera/scene/edit-mode renders are sync | `{path, width, height, view}` — `path` absolute with `/`, under `Library/AgentBridge/shots/<id>.png` (files older than 1 day are purged at start-up) |
| `play_mode` | sync / async | `{action:"enter"\|"exit"\|"pause"\|"resume"\|"step"\|"status"}` — enter/exit are async across the reload and refused while an exclusive job runs | `{isPlaying, isPaused}` |
| `create_asset` | sync | `{type, path, fields?:{propertyPath: value\|{assetRef}}, overwrite?=false}` — `type` short/full ScriptableObject name; overwrite of the same type resets in place (GUID kept) | `{path, guid, type}` |
| `create_material` | sync | `{path, shader?, color?, metallic?, smoothness?, textures?:{baseMap\|normalMap\|metallicMap\|occlusionMap\|emissionMap: assetPath}, emission?:[r,g,b], overwrite?=false}` — default shader from the active pipeline; property names chosen by `Material.HasProperty` | `{path, guid, shader, applied:{prop: value}, warnings:[…]}` |
| `import_settings` | sync | `{path, preset, overrides?:{propertyPath: value}, clips?:[{name, firstFrame?, lastFrame?, loop?}], humanoid?=false, sourceModel?}` — presets `sprite-2d`, `sprite-ui`, `sprite-pixel` *(0.4.0; Point filter, Uncompressed, no mipmaps, alpha is transparency, Clamp, optional `pixelsPerUnit`; keeps a sliced Multiple sheet sliced)*, `texture-albedo`, `texture-normal`, `texture-mask` (linear, sRGB off: roughness/metallic/AO/height/packed masks), `texture-hdri` (equirect `.hdr`/`.exr` → cubemap, sRGB off, mipmaps, CompressedHQ = BC6H on desktop; skyboxes/reflection probes), `model-prop`, `model-character`, `model-animation`, `audio-sfx`, `audio-music`, `audio-ui`; then `SaveAndReimport` | `{path, importer, preset, applied:{…}}` |
| `create_animator` | sync | `{path, clips:[{name, clipPath, clipName?}], defaultState?, parameters?:[{name, type, default?}], transitions?:[{from, to, hasExitTime?, duration?, conditions:[{parameter, mode, threshold?}]}], blendTree?:{state, parameter, children:[{clipPath, clipName?, threshold}]}, overwrite?=false}` — `from` may be `Any`/`Entry`, `to` may be `Exit` | `{path, guid, states:[name…], parameters:[{name, type}], defaultState}` |
| `setup_project` | sync | `{pipeline?="URP"\|"HDRP"\|"Builtin", inputSystem?=true, companyName?, productName?, createFolders?=true, createMainScene?=true}` | `{pipelineAsset, scene, foldersCreated:[…], missingPackages:[…], needsRestart, notes:[…]}` |
| `package_add` | async | `{name, version?}` — `name` may also be a git/file URL | `{name, version, status:"installed"}` |
| `import_unitypackage` *(0.3.0)* | async, exclusive | `{path}` — a `.unitypackage` inside the project (the MCP tool requires `_Staging/`); `AssetDatabase.ImportPackage(path, interactive:false)`, completion via `importPackageCompleted/Failed/Cancelled` (recorded in `SessionState`, so it survives the script reload a package triggers) | `{imported:[assetPath…], overwritten:[…], listTruncated, listError, package}` — `imported` is read from the package's own `<guid>/pathname` entries before importing |
| `blockout` *(0.3.0)* | sync | `{grid:[row…], legend?:{char: floor\|wall\|platform\|spawn\|pickup\|enemy\|goal\|hazard\|empty}, mode?="3d"\|"2d", cellSize?=2, wallHeight?=3, platformHeight?=1, name?="Blockout", parent?, replace?=true, save?=true, origin?:[x,y,z], materialColors?:{type:"#RRGGBB"}}` — default legend `#` wall, `.`/`_` floor, `=` platform, `S` spawn (tag Respawn), `P`/`C` pickup (trigger), `E` enemy, `G`/`X` goal (tag Finish, trigger), `H`/`^`/`~` hazard (trigger volume), space empty. Row 0 is the far (3D) / top (2D) edge; equal tiles in a row merge into one object. 3D uses primitives + colliders + `Assets/_Project/Art/Materials/Blockout/Blockout_<Type>.mat`; 2D uses `BlockoutSquare.png` sprites + `BoxCollider2D`, `=` gets a one-way `PlatformEffector2D`. Undoable | `{root, mode, rows, objects, counts:{type:n}, spawn:[x,y,z]\|null, bounds:[x,y,z], scene, saved}` |
| `starter_scene` *(0.3.0)* | sync | `{kit:"third-person"\|"first-person"\|"top-down-3d"\|"platformer-2d"\|"top-down-2d", scenePath?="Assets/_Project/Scenes/Starter_<Kit>.unity", overwrite?=false, force?=false, addToBuild?=true}` — needs the starter kit installed (types are found by full name at run time); refuses when an open scene is dirty unless `force` | `{scene, kit, player, levelObjects, spawn, notes:[…], next}` |
| `multiplayer_scene` *(0.6.0)* | sync | `{scenePath?="Assets/_Project/Scenes/Starter_Multiplayer.unity", overwrite?=false, force?=false, addToBuild?=true}` — calls `Game.Starter.Multiplayer.Editor.MultiplayerSceneBuilder.Build` from the `multiplayer` starter kit (found by assembly name at run time; the kit compiles only when `com.unity.netcode.gameobjects` is installed). Creates `Assets/_Project/Prefabs/Network/{NetworkManager.prefab, NetworkPlayer.prefab, NetworkPrefabs.asset}`; Unity Transport listens on **127.0.0.1** (this machine only). `starter_scene {kit:"multiplayer"}` is an alias | `{scene, networkManagerPrefab, playerPrefab, prefabsList, listenAddress:"127.0.0.1", port:7777, notes:[…], next}` |
| `sprite_slice` *(0.3.0)* | sync | `{path, grid?:{cellWidth, cellHeight, padding?:n\|[x,y], offset?:[x,y], skipEmpty?=true} \| rects?:[{name?, x, y, w, h, pivot?}], origin?="top-left"\|"bottom-left", pivot?=[x,y]\|"center"\|"bottom-center"\|…, namePrefix?, pixelsPerUnit?, filterMode?="point"\|"bilinear"}` — Multiple sprite mode via `ISpriteEditorDataProvider` when `com.unity.2d.sprite` is installed (keeps `spriteID`s of unchanged names), otherwise `TextureImporter.spritesheet` | `{path, sprites, names:[…], skippedEmpty, textureSize:[w,h], api}` |
| `input_record` *(0.5.0)* | sync, allowed while playing | `{action:"start"\|"stop"\|"status", name?, screenshotEverySec?=5, enterPlayMode?=true (start), exitPlayMode?=false (stop), description?}` — records a human playtest into `Tests/Replays/<name>/` (see "Playtest recordings" below); `start` refuses while an exclusive job runs; `stop` before Play was pressed cancels | start/status: `{available, recording, armed, name, dir, elapsedS, events, errors, shots, tutorialEvents (0.7.0), isPlaying, last}` · stop: `{name, dir, replayPath, logPath, durationS, events, errors, shots, tutorialEvents (0.7.0), stopReason, endedUtcMs}` or `{cancelled:true, dir}` |
| `localization_tables` *(0.5.0)* | sync | `{action:"export", collection?, path?}` \| `{action:"import", data:{collections:[{name, entries:[{key, smart?, values:{code: text}}]}]} \| path, createLocales?=true, createCollections?=false, assetDirectory?="Assets/_Project/Localization"}` \| `{action:"import_reviewed", review:{sourceLocale, locale, cells:[{collection, key, id, source, current, text}]}}` — attached review validates every stable key ID and both locale values on the Editor thread before writing. `current:null` means the target entry is absent. | export: `{available, reviewedImport?, locales:[code…], collections:[{name, locales:[…], entries:[{key, id, smart, values:{code: text}}]}]}` (with `path`: written there, `{path, collections, entries}` returned) · import: `{available, added, updated, unchanged, createdLocales:[…], createdTables:["coll/code"…], skipped:[{collection, locale?, reason}]}` · `available:false` without `com.unity.localization` |
| `l10n_capture` *(0.10.0)* | async (play), exclusive | `{screens:[{path:"Assets/….uxml"\|"Assets/….unity", kind?:"uxml"\|"scene"}] (≤ 60), locales:[{code, texts:{"<source text>":"<translation>"}, rtl?}] (≤ 40), resolutions?:[[w,h]] (64–8192, ≤ 6; UXML only — scenes use the Game view size), out?="Library/AgentBridge/l10n-qa/<id>"}` — Play Mode; UXML via a temporary UIDocument + PanelSettings rendering to a RenderTexture; uGUI/TMP scenes via `LoadSceneInPlayMode` + Game view capture; strings substituted by source text; selected Localization locale switched when the package is present | `{shots:[{screen, locale, resolution, png}], elements:[{screen, locale, resolution, element, text, sourceText?, rect:[x,y,w,h], content:[w,h], preferred:[w,h], wrap, elided, font, missing:[char…], rtlSupport?, parent?:[x,y,w,h]}], warnings:[…]}` (screen px, top-left origin; ≤ 20 000 elements) |
| `play_session` *(0.6.0)* | async (start/stop), sync (status), allowed while playing | `{action:"start", name?, scene?, goal?, maxSteps?=120 (≤1000), maxMinutes?=15 (≤60), screenshotEverySec?=5}` \| `{action:"stop", reason?}` \| `{action:"status"}` — AI playtest session: `start` (Edit Mode only; refuses while a recording or exclusive job runs) records the session with the `input_record` recorder and enters Play Mode; `stop` saves the recording, exits Play Mode and restores the play-mode start scene. See "AI playtest sessions" below | start: `{session:{name, phase, recording, steps, maxSteps, remainingS, deadlineUtcMs}, scene, recorder}` · stop: `{stopped, session, recording:<input_record stop result>}` · status: `{available, active, session, last, isPlaying, recorder}` |
| `play_step` *(0.6.0)* | async, allowed while playing | `{actions?:[{device:"keyboard"\|"mouse"\|"gamepad", control, value?=1 (number, bool or [x,y]), holdFrames?=frames}] (≤32), frames?=30 (1–600), screenshot?=true, state?:[query…] (≤32), playerPath?}` — Play Mode only; counts against the session's step/time caps | `{framesAdvanced, gameTimeS, stepGameTimeS, realTimeS, fps, timeScale, scene, inputsWritten, player:{path, position, active}\|null, state:{query: value\|{error}}, errors:[{level, message, stack}], session, recording, recordingTimeS, screenshot?:{path, width, height, view}, screenshotError?}` |
| `tweak_list` *(0.7.0)* | sync, allowed while playing | `{filter?, includeAssets?=true, includePrefabs?=false (Edit Mode only), folders?=["Assets"], maxTargets?=300, maxPrefabs?=300}` — `[Tweakable]` fields (see "Live tweaks" below) | `{playing, editScope?, targets:[{target:{kind:"scene"\|"prefab"\|"asset", path, object, component, index, occurrence}, key, label, type, fields:[{field, label, group, kind:"float"\|"int"\|"bool"\|"enum"\|"color"\|"vector2"\|"vector3"\|"vector4"\|"string", value, min?, max?, step?, enumNames?}]}], truncated, prefabsScanned, skipped:[…], pending, touched}` |
| `tweak_set` *(0.7.0)* | sync, allowed while playing | `{target (object or key), field, value}` \| `{changes:[{target, field, value}…] (≤200), save?=false}` — only `[Tweakable]` fields; values coerced/clamped/snapped. Either form accepts optional `expectedScope`. Play Mode: live, no Undo, recorded for the keep/discard prompt. Edit Mode: Undo + dirty (`save` saves assets and scenes that had no other unsaved edits) | `{playing, applied:[{key, field, value, before}], errors:[{target, field, error}], saved?:{savedScenes, unsavedScenes, savedAssets}, pending, touched}` |
| `tweak_pending` *(0.7.0)* | sync, allowed while playing | `{}` | `{playing, pending:[{id:"<key>#<field>", target, field, label, kind, value, original, persistable, reason?}], touched, capturedUtcMs}` |
| `tweak_persist` *(0.7.0)* | sync, Edit Mode only | `{keep?:[id…], discard?:[id…], discardRest?=false, changes?:[{target, field, value}…]}` — keep: write the captured value into the scene/prefab/asset and save; discard: drop (asset/prefab targets revert to `original`); `changes`: persist explicit values | `{kept:[id], discarded:[id], applied:[…], errors:[{id\|target, error}], savedScenes, unsavedScenes, savedAssets, pending}` |
| `feel_apply` *(0.7.0)* | sync | `{prefabPath \| scenePath, objectPath?="" (prefab root), events?=["hit","jump","land","pickup","death"], intensity?=1 (0–3), presetPath?="Assets/_Project/Settings/Feel/<Object>Feel.asset", writeHooks?=true}` — needs the `feel` starter kit compiled in the project | `{object, presetPath, added:[…], wired:["Health.onDamaged → FeelPlayer.PlayHit"…], unwired:[{event, hint}], hookScript?:{path, class, events, next}, cameraShake?, written:[paths], tweak}` |
| `cutscene_build` *(0.7.0)* | sync | `{plan:<studio cutscene plan v1>, scenePath?, save?=true}` — Edit Mode only; see "Cutscenes" below. Needs `com.unity.timeline` ≥ 1.5 (Cinemachine 3 optional) | `{timeline, root, scene, saved, cameraMode:"cinemachine"\|"cameras", durationS, shots, tracks, animationClips, audioClips, signals, triggersWired, keptReactions, overlay, assets:[path…], warnings:[…], next}` |
| `cutscene_preview` *(0.7.0)* | sync | `{root:"Cutscene_<name>", scenePath?, times:[{t, shot}] (≤64), width?=480, height?=270}` — Edit Mode scrub; restores touched objects | `{root, durationS, width, height, frames:[{t, shot, camera, path}\|{t, shot, error}], note}` |
| `level_topdown_capture` *(0.7.0)* | sync | `{scene?, resolution?=1024 (128–4096, longer side), plane?="auto"\|"xz"\|"xy", bounds?:{min:[a,b], max:[a,b]}}` — `auto` picks `xy` (2D) when most renderers are sprites/tilemaps | `{path, width, height, scene, renderers, plane, transform:{plane, min:[a,b], max:[a,b], width, height}}` — `min`/`max` are the plane coordinates at the image's bottom-left/top-right (xz: X right, Z up; xy: X right, Y up) |
| `animator_build` *(0.8.0)* | sync | `{plan:<studio animator plan v1>}` — see "Animator plans" below | `{path, guid, created, layers, states, transitions, blendTrees, parameters, masks:[path…], missingClips:[{clip, usedBy, reason}], warnings:[…]}` |
| `animator_inspect` *(0.8.0)* | sync | `{path:"Assets/….controller", name?}` | `{plan:<animator plan v1>, notes:[…]}` — the same shape `animator_build` takes (state positions from the controller) |
| `rig_setup` *(0.8.0)* | sync | `{plan:{target:"<hierarchy path>"\|"Assets/….prefab", rigName?="Rig", weight?=1, constraints:[{type:"two_bone_ik", name, root, mid, tip, weight?, hint?:"forward"\|"backward"} \| {type:"multi_aim", name, constrained, aim_axis, up_axis, weight, min_limit, max_limit, distance} \| {type:"damped", name, bones:[…], damp_position, damp_rotation, weight}]}}` — bones are `@<HumanBodyBones>` (humanoid avatars) or paths under the target. Needs `com.unity.animation.rigging` (used through reflection); replaces an existing child with the same rig name | `{target, animator, rig, created:[paths], notes, saved, next}` |
| `vfx_build` *(0.8.0)* | sync | `{plan:<studio VFX plan v1>}` — see "VFX plans" below; builds in a preview scene | `{prefab, guid, replaced, systems, materials:[path…], pipeline:"urp"\|"hdrp"\|"builtin", warnings}` |
| `vfx_preview` *(0.8.0)* | sync | `{prefab:"Assets/….prefab", times:[seconds…] (1–64), size?=384 (64–1024), background?="#14161b"}` — Edit Mode `ParticleSystem.Simulate` per time in a preview scene | `{prefab, frames:[{t, path, particles}], size, bounds:{center, size}, textures:[{system, texture, width, height}]}` |
| `ai_tree_build` *(0.8.0)* | sync, Edit Mode only | `{tree:{treeName, tickRate, rootIndex, perception:{sightRange, sightAngle, hearingRadius, loseTargetAfter, eyeHeight}, keys:[{name, type}], nodes:[{id, type, name, children:[index…], args:[{key, value}], policy, count, until, seconds, reactive, hysteresis, considerations:[{key, curve, min, max, threshold, weight}]}], sourcePath, sourceHash}, path:"Assets/….asset"}` — the studio compiles `Design/ai/<enemy>.toml` into `tree` (validated, defaults resolved); the bridge creates or updates a `Game.Starter.AI.BehaviourTreeAsset` (ai-behaviour starter kit, looked up by name) with `JsonUtility.FromJsonOverwrite` | `{path, created, nodes, tree, written:[path], next}` |
| `ai_debug` *(0.8.0)* | sync, allowed in Play Mode | `{action:"list"\|"watch"\|"stop", agent?, since?=0}` — calls `Game.Starter.AI.BTDebug` by reflection. `list`: running `EnemyBrain`s; `watch`: starts/keeps watching (expires 30 s after the last poll) and returns snapshots recorded after cursor `since` (ring of 120 ticks; Editor and development builds only); `stop` | list `{playing, agents:[{id:"Name#n", name, tree, position:[x,y,z], watching}]}`; watch `{agent, playing, cursor, snapshots:[{frame, time, path:[node ids root→leaf], statuses:{id:"success"\|"failure"\|"running"}, blackboard:{key: value}}]}` |
| `feel_profile_apply` *(0.8.0)* | sync, Edit Mode only | `{path:"Assets/….asset", values:{jumpHeight, timeToApex, timeToFall, jumpCut, terminalVelocity, coyoteMs, jumpBufferMs, maxSpeed, accelTime, decelTime, airControl, dashDistance, dashDuration}}` — creates or updates a `Game.Starter.CharacterFeel` (core starter kit) through SerializedObject (Undo-able); only float fields are written | `{path, created, applied:{field: value}, unknown:[names], written:[path], next}` |
| `lipsync_blendshapes` *(0.9.0)* | sync | `{target}` — scene hierarchy path (active object) or `Assets/…` prefab / model | `{target, renderers:[{path (relative to target), mesh, blendShapes:[name…]}]}` |
| `lipsync_bake` *(0.9.0)* | sync | `{tracks:[{track:"<…>.visemes.json", out:"Assets/….anim"}] (≤ 200), map:{viseme:[{shape, weight}]}, rendererPath?="" (path from the animated root to the SkinnedMeshRenderer), fps?=30, blend?=0.06, lead?=0.02, maxWeight?=100}` — same blend/lead rule as the kit's `VisemeTrack.Sample`; existing clips are updated in place (GUID kept) | `{clips:[{track, out, lengthS, curves, frames}], rendererPath, fps}` |
| `voice_library_build` *(0.9.0)* | sync | `{folder?="Assets/_Project/Audio", out?="Assets/_Project/Audio/Voice/VoiceLibrary.asset", assetTable?=false, sourceLocale?="en"}` — every clip with a `kind:"voice"\|"dub"` provenance sidecar (or under `Voice/` / `Voice/<locale>/`) → the lipsync kit's `VoiceLibrary` (+ `<id>.visemes.json` TextAssets); `assetTable` also adds them to the `VoiceLines` Asset Table (com.unity.localization) | `{library, created, clips, locales:[…], withVisemes, assetTable?, assetTableEntries?, missingLocales?, assetTableError?}` |
| `material_pbr_create` *(0.9.0)* | sync | `{path:"Assets/….mat", textures:{baseMap, normalMap?, metallicMap? (R metallic, A smoothness), occlusionMap?, heightMap?}, tiling?:[x,y], metallic?=0, smoothness?=1 (scale of the map's alpha), shader?, overwrite?=true, configureImporters?=true, useHeight?=false, parallax?=0.02}` — importers first (normal-map type, sRGB off for data maps, repeat wrap), then the `create_material` path | `{path, guid, shader, applied, warnings, importersConfigured:[paths]}` |
| `material_list` *(0.9.0)* | sync | `{folder?="Assets", limit?=1000 (≤5000), thumbnails?=false, thumbnailLimit?=200}` | `{materials:[{path, guid, name, shader, textures:{<prop>:{path, guid}}, thumbnail?}], total, thumbnailsPending}` — thumbnails are cached in `Library/AgentBridge/thumbs/<guid>.png` |
| `material_apply` *(0.9.0)* | sync | `{material:"Assets/….mat", targets?:[hierarchy path…] \| selection:true, slot?}` — one Undo group, scenes marked dirty | `{material, applied:[names], skipped:[…]}` |
| `camera_rig_build` *(0.9.0)* | sync | `{plan:<studio camera-rig plan v1>, scenePath?, save?=true}` — Edit Mode only; see "Camera rigs" below. Needs the `cameras` starter kit compiled (kit types are resolved by name); Cinemachine 3 or 2.x optional | `{root, scene, backend:"cinemachine3"\|"cinemachine2"\|"fallback", camera, startState, rigs:[{id, object, kind, components:[…], follow}], warnings:[…], saved, usage}` |
| `camera_rig_live` *(0.9.0)* | sync, allowed while playing | `{action:"status"\|"set"\|"state", root:"CameraRig_<set>", rig?:"Rig_<id>", field?:"fov"\|"orthoSize"\|"distance"\|"damping"\|"aimDamping"\|"shoulderOffset"\|"cameraSide"\|"deadZone"\|"softZone"\|"lookAhead"\|"framingSize"\|"noiseAmplitude", value?, state?}` — `set` updates the rig's `StudioCameraRig` and re-applies its Cinemachine components; `state` (Play Mode) calls `StudioCameraDirector.SetState` | `{root, playing, backend, state, rigs:[{rig, id, kind, active, fov, orthoSize, distance, damping:[x,y,z], aimDamping:[h,v], shoulderOffset:[x,y,z], cameraSide, deadZone:[w,h], softZone:[w,h], lookAhead, framingSize, noiseAmplitude}]}` |
| `camera_rig_preview` *(0.9.0)* | sync | `{root:"CameraRig_<set>", rig?:"Rig_<id>", width?=480, height?=270}` — Edit Mode; activates each rig in turn, poses the main camera (Cinemachine brain manual update or the fallback rig's `DesiredPose`), renders, restores | `{root, backend, width, height, frames:[{rig, id, path}]}` |
| `ability_build` *(0.9.0)* | sync, exclusive | `{set, database, paths:["Assets/_Project/Abilities/<set>/…asset"], kitDir}` — the studio writes the assets as YAML; this imports them, links `spawnPrefab` from `spawnPrefabPath` and checks each loads as its `Game.Starter.Abilities` type (needs the `abilities` kit compiled) | `{set, imported, loaded, prefabsLinked:[…], problems:[…], ok}` |
| `environment_build` *(0.10.0)* | sync | `{name, path:"Assets/….asset", profile:<EnvironmentProfile JsonUtility layout: startHour, dayLengthMinutes, latitude, declination, northOffset, moon, moonIntensity, moonColor, keys:[{hour, sunColor, sunIntensity, ambientSky, ambientEquator, ambientGround, fogColor, fogDensity, skyExposure, skyTint}], phases, initialWeather, defaultBlendSeconds, weather:[{id, label, particleRate, fogDensityAdd, wind, lightDim, wetness, ambientVolume}], transitions, schedule, randomWeather, randomMinMinutes, randomMaxMinutes, randomChances, water, waterLevel, waterSize, waveHeight, waveScale, waveSpeed, buoyancyDisplacement, depthBeforeSubmerged, waterDrag, waterAngularDrag, underwaterFogColor, underwaterFogDensity, underwaterLowpassHz, musicPhase, musicWeather, freezeInBatchMode, frozenHour, frozenWeather>, weatherRefs:[{index, id, particles?:"Assets/….prefab", ambientLoop?:"Assets/…"}], water?:{shaderPath, shaderName, shaderSource, materialPath, colors:{_ShallowColor:[r,g,b,a]…}, floats:{_WaveHeight…}, level, size:[x,z]}, setupScene=true, saveScene=false, force=false}` — Edit Mode; `JsonUtility.FromJsonOverwrite` onto `Game.Starter.Environment.EnvironmentProfile` (the `environment` kit, looked up by name), then object references via SerializedObject; writes the water shader only when missing (or `force`) and the material; scene setup adds/refreshes `Environment_<name>` (TimeOfDay, WeatherSystem, Moon light, EnvironmentMusicLink when music mappings exist, `Water` plane with WaterVolume, UnderwaterEffect on the main camera) and previews the start hour | `{path, created, scene:{root, created, sun, components, links, water, saved}, written:[…], warnings:[…]}` |
| `environment_live` *(0.10.0)* | sync, allowed while playing | `{action:"status"\|"set_time"\|"set_weather"\|"freeze"\|"unfreeze", hour?, weather?, seconds?}` — finds the first TimeOfDay / WeatherSystem in the open scenes; `set_time` also previews in Edit Mode (changes the scene's lighting settings), `set_weather` needs Play Mode | `{playing, object, hour, phase, frozen, sunElevation, weather, previousWeather, blend, lightDim, fogAdd, wind, wetness}` |
| `vehicle_profile_apply` *(0.10.0)* | sync | `{path:"Assets/….asset", profile:<VehicleProfile JsonUtility layout: kind/drivetrain/differential as ints, torqueCurve:[{x,y}], gears:[…], mass, maxTorque, …>, assignTo?:"<scene object path>"}` — Edit Mode; creates/updates `Game.Starter.Vehicles.VehicleProfile` (the `vehicles` kit) and optionally sets the `profile` field of that object's Car/Boat/Hover controller | `{path, created, unknown:[profile keys the asset lacks], assigned:{object, component}, written}` |
| `sprite_animation` *(0.4.0)* | sync | `{path (sliced texture) \| sprites?:["Assets/…png#spriteName"\|assetPath…], fps?=12, loop?=true, clipPath?="Assets/_Project/Art/Animations/<name>.anim", property?="SpriteRenderer"\|"Image", targetPath?="" (child path of the animated object), namePrefix?, from?, to?, overwrite?=true, controllerPath?, stateName?=<clip name>, setDefault?=false}` — keys `m_Sprite` at `i/fps` in natural name order (`fx_2` before `fx_10`) plus a closing key so the last frame lasts `1/fps`; loop time via `m_AnimationClipSettings.m_LoopTime`; an existing clip is rebuilt in place (GUID kept); `controllerPath` creates the controller or adds/updates a state (a new controller's state becomes default); `Image` needs uGUI | `{clip, created, frames, fps, loop, lengthSeconds, binding:{path, type, property}, sprites:[…], controller?:{path, created, state, stateAdded, isDefault}}` |
| `ui_colors_dump` *(0.6.0)* | sync, allowed in Play Mode | `{maxElements?=500}` — visible uGUI `Text`, TextMeshPro (`TMP_Text`, by reflection) and UI Toolkit `TextElement`s of the open scene(s); `fg` = text colour × CanvasGroup alpha / opacity; `bg` = nearest earlier sibling or ancestor non-text `Graphic` whose rect contains the text centre (uGUI) or nearest `resolvedStyle.backgroundColor` (UI Toolkit), else `null` with `bgSource:"scene"`; in Edit Mode runtime-built UI and UI Toolkit layouts may be missing | `{screen:[w,h], isPlaying, elements:[{source:"ugui"\|"tmp"\|"uitk", path, text, fg:"#RRGGBB[AA]", bg\|null, bgSource, fontSize, bold, screenRect:[x,y,w,h]\|null}], notes:[…]}` — `screenRect` in screen pixels, top-left origin (UI Toolkit: panel coordinates scaled by screen/panel size) |
| `capture_frames` *(0.6.0)* | async, exclusive, allowed in Play Mode | `{count?=45 (2–3600), fps?=15 (1–120), outDir? (inside the project; default Library/AgentBridge/captures/frames-<id>), scenePath? (only when not playing), warmupSec?=1 (0 when already playing)}` — enters Play Mode if needed (and exits afterwards); `Time.captureDeltaTime = 1/fps` while capturing, one `ScreenCapture.CaptureScreenshot` per player frame | `{outDir, pattern:"frame_%05d.png", frames, requested, fps, width, height}` |
| `trailer_capture` *(0.6.0)* | async, exclusive | `{scenePath?, durationSec?=30 (1–600), fps?=30, resolution?="1920x1080"\|[w,h], replay? ("Tests/Replays/<name>" folder with replay.json, a .json path, or a bare name), audio?=true, name?="trailer", outDir?, forceFrames?=false}` — Unity Recorder (`com.unity.recorder` ≥ 4.0, `STUDIO_HAS_RECORDER`): `MovieRecorderSettings` + `CoreEncoderSettings` H.264 MP4, `GameViewInputSettings` at `resolution`, constant frame rate; otherwise a PNG sequence like `capture_frames`. With `replay` the `input_replay` job runs inside this job (same phases and state) and recording stops when the replay ends or after `durationSec` | `{mode:"unity-recorder"\|"frames", outDir, fps, width, height, durationS, video?, videoExists?, framesDir?, pattern?, frames?, requested?, replay:{…input_replay result}\|null, note?}` |
| `data_table` *(0.6.0)* | sync | `{action:"types"\|"export"\|"import", type?, folder?="Assets", path?, dryRun?=false, includeEngineTypes?=false}` — `types`: ScriptableObject types under `folder` (engine/package types hidden unless `includeEngineTypes`); `export`: every main asset of exactly `type` (short/full name, or an `Assets/…` folder holding a single type) as RFC 4180 CSV, rows sorted by path, columns `guid,path,<propertyPath>…` (int/long, float/double `R` invariant, bool `true`/`false`, enum name, string, char, LayerMask int, vectors `x;y;z`, colours `r;g;b;a`; nested structs flattened `a.b`; arrays/object references skipped); written to `path` (project-relative `.csv`, LF, UTF-8 without BOM) or returned inline; `import`: rows matched by `guid` (else `path`), each changed cell parsed and range-checked (`#RRGGBB[AA]` also accepted for colours, enum names case-insensitive or raw ints), applied with `ApplyModifiedProperties` in one collapsed Undo group, then `SaveAssets`; bad cells are skipped and reported | `types`: `{types:[{type, name, assets, assembly}]}` · `export`: `{type, assets, columns:[{name, kind, enumNames?}], skipped:[{column, reason}], path?\|csv?}` · `import`: `{rows, changedAssets:[path…], changedCells, changes:[{path, column, old, new}] (≤500), errors:[{row, column, value, error}], dryRun}` |
| `save_schema` *(0.6.0)* | sync | `{type?="SaveData"}` — short or full name of a compiled class/struct; reflection over public / `[SerializeField]` instance fields (base classes first) that are not static/const/readonly/`[NonSerialized]`/`[SerializeReference]` | `{schema:{format:1, type, assembly, version, source:"bridge", fields:[Field]}}` with `Field = {name, type:int\|long\|float\|double\|bool\|string\|enum\|vector2\|vector3\|vector4\|vector2Int\|vector3Int\|quaternion\|color\|color32\|rect\|bounds\|object\|list\|objectRef\|unknown, typeName?, values?:["Name=Value"] (enums), fields?:[Field] (objects), element?:{…} (lists)}`; `version` = `const int CurrentVersion`, else the `version` field's initial value, else 1 |
| `level_build` *(0.6.0)* | sync | `{layout:{grid:[row…], heights?:["0012…"], ramps?:[{x, y, dir:"n"\|"e"\|"s"\|"w", from}], …}, mode?="blockout"\|"probuilder"\|"tilemap", tileMap?:{kind\|char: "Assets/…(.asset TileBase \| .prefab)"}, cellSize?=2 (tilemap 1), stepHeight?=1, wallHeight?=3, name?="Level", scenePath?, force?=false, replace?=true, save?=true, addToBuild?=true, bakeNavMesh?=true}` — the studio levelgen layout (blockout legend + `/` ramp, *(0.9.0)* `D` door = floor + a lintel above head height or `tileMap.door` prefab, `~` water = sunken trigger volume off the NavMesh / solid `Water` tilemap; row 0 = far edge = +Z). **blockout**/**probuilder**: per-row merged blocks (raised floors are solid from −0.2 m to `level·stepHeight`, walls rise `wallHeight` above the highest neighbouring floor, ramps are tilted slabs rising one level towards `dir`), markers via the blockout builder on their cell's level, `tileMap` prefabs replace per-cell floor/wall pieces or markers; ProBuilder (`ShapeGenerator.GenerateCube`) is used through reflection and falls back to primitives with a warning. Then a temporary in-memory NavMesh (Humanoid agent, `NavMeshBuilder.BuildNavMeshData` → `NavMesh.AddNavMeshData`, removed afterwards) checks `NavMesh.CalculatePath` spawn → every goal/enemy/pickup; with AI Navigation installed a `NavMeshSurface` (collect Children) is baked and its data saved next to the scene. **tilemap**: `Grid` + `Floor`/`Walls` (TilemapCollider2D)/`Hazards` (trigger) tilemaps, default tiles `Assets/_Project/Art/Tiles/Blockout/Tile_<Kind>.asset`, sprite markers or `tileMap` prefabs; levels are ignored. `scenePath` opens or creates the scene (unsaved changes elsewhere refuse unless `force`) and frames the camera. Undoable | `{root, mode, usedProBuilder, rows, columns, objects, counts, spawn, navmesh:{checked, ok?, unreachable?:[{kind,x,y,reason}], goalPathMeters?, reason?}, bake:{baked, asset?, reason?}\|null, scene, saved, assets:[…], warnings:[…]}` |
| `ui_flow_build` *(0.9.0)* | sync | `{config?="Assets/_Project/UI/Flow/UIFlowConfig.asset", addToScene?=false, save?=true}` — after the studio's UI flow build: `AssetDatabase.Refresh`, load the `UIFlowConfig` (kit type `Game.Starter.UIFlow.UIFlowConfig`, by name), check `flow` and every `screens[].uxml`; `addToScene` adds/updates a "UI Flow" GameObject (UIDocument + `Game.Starter.UIFlow.UIFlowRouter`, `config` set through SerializedObject; PanelSettings = the project's first one or a new `Assets/_Project/UI/Flow/FlowPanelSettings.asset`, ScaleWithScreenSize 1920×1080, match 0.5, first ThemeStyleSheet found). Refuses in Play Mode; `pending: true` while compiling. Undoable | `{config, screens:[{id, uxml, ok}], warnings:[…], router?, panelSettings?, scene?, saved?}` \| `{pending, reason}` |
| `shader_check` *(0.6.0)* | sync | `{path:"Assets/….shader"}` — force-reimports the shader, then `ShaderUtil.GetShaderMessages` / `ShaderHasError`, pass counts per subshader and `keywordSpace.keywordNames`. Variants compile lazily, so errors in rarely used variants can appear later | `{path, name, hasError, isSupported, renderQueue, subshaders, passesPerSubshader:[n], keywords:[…], errors:[{message, details, file, line, platform}], warnings:[…], note}` |
| `shader_preview` *(0.6.0)* | sync | `{material?:"Assets/….mat" \| shader?:"Assets/….shader"\|"Shader/Name", mesh?="sphere"\|"cube"\|"quad"\|"Assets/…(mesh or model)", lightAngle?:[pitch,yaw]\|yaw (default [50,-30]), rotation?=0 (mesh yaw), size?=512 (64-2048), background?="#2B2D31"}` — renders in `EditorSceneManager.NewPreviewScene()` with a hidden camera (`cameraType = Preview`, `camera.scene` = the preview scene), key + fill directional lights and the procedural or project mesh; every object is `HideAndDontSave` and destroyed, the preview scene closed — open scenes are never modified | `{path (PNG in shots/), width, height, view:"shader_preview", shader, material, mesh}` |
| `lighting_apply` *(0.8.0)* | sync | `{name?, sun?:{enabled, rotation:[pitch,yaw,roll], color:[r,g,b,a], intensity, shadows:"none"\|"hard"\|"soft", shadowStrength}, ambient?:{mode:"skybox"\|"trilight"\|"flat", sky, equator, ground, color, intensity}, fog?:{enabled, mode:"linear"\|"exponential"\|"exponentialSquared", color, density, start, end}, reflection?:{intensity, bounces}, volume?:{enabled, name, profilePath:"Assets/….asset", components:[{type:"ColorAdjustments"\|"Tonemapping"\|"Bloom"\|"Vignette"\|"WhiteBalance"\|"LiftGammaGain"\|"DepthOfField", params:{<field>: number\|bool\|enum name\|[r,g,b,a]\|[x,y(,z,w)]}}]}, scenePath?, save?=true, force?} \| {restore:{…previous…}}` — the plan comes from studio-core `lighting.rs`. Sun: `RenderSettings.sun`, else the first directional light, else a new "Sun". Volume (URP only, `STUDIO_HAS_URP`): global, priority 10, profile created/updated with sub-asset overrides; parameters are set by field name (`overrideState` on), unknown fields become warnings; the main camera's `renderPostProcessing` is turned on. Ambient probe refreshed with `DynamicGI.UpdateEnvironment` | `{scene, sun:{object, created}, volume:{object, profile, overrides:[…], cameraPostProcessing} \| {skipped}, renderSettings, previous, saved, assets, warnings}` |
| `lighting_probes` *(0.8.0)* | sync | `{action:"bounds"\|"place"\|"clear", plan?:{columns:[[x,z]…], heights:[m…], maxProbes, reflection:[{center:[x,y,z], size:[x,y,z]}]}, scenePath?, save?=true}` — `bounds`: union of enabled non-trigger collider bounds (renderers when there are none) plus the bounds of objects named `Room*`/`Area*` or tagged `Room` (≤ 64). `place`: `Physics.RaycastAll` down each column; every upward-facing hit ≥ 1.5 m below the previous floor is a floor, probes at `floor + height` stay 0.2 m below the next surface above; no hits at all → a flat grid at the bounds' floor. Replaces the root objects "Studio Light Probes" (LightProbeGroup) and "Studio Reflection Probes" (baked, box-projected, 128 px) | `bounds`: `{bounds:{min,max}, rooms:[{min,max}], colliders, renderers}`; `place`: `{lightProbes, reflectionProbes, columns, missedColumns, maxFloors, objects, saved, warnings}`; `clear`: `{removed}` |
| `lighting_bake` *(0.8.0)* | async | `{mode, bakedGI, mixedBakeMode:"Shadowmask", lightBakeType:"Realtime"\|"Mixed"\|"Baked", lightmapResolution, lightmapMaxSize, directSampleCount, indirectSampleCount, save?=true}` (from studio-core `bake_settings`) — active scene must be saved; creates `Assets/_Project/Lighting/<Scene>.lighting` when the scene has no LightingSettings; sets the bake type of directional/point/spot lights; `Lightmapping.BakeAsync`, completes when `Lightmapping.isRunning` is false; abort → `Lightmapping.Cancel()`. The lightmapper and bounce settings are left at the project's defaults (their APIs are obsolete in Unity 6.7) | `{mode, seconds, lightmaps, lightsChanged, giStaticRenderers, assets:[settings, LightingData], warnings}` |
| `lighting_bake_reviewed` *(attached capability)* | exclusive | `{op:"review", plan}` reads one saved, clean scene. `{op:"start", review}` requires the exact latest unblocked review and explicit confirmation. | Review binds the Editor epoch, scene GUID, scope, source and dependency hashes, plan, settings and output paths, affected counts, blocker and ticket. Start consumes the proposal before rechecking. The completion receipt reports the saved setup, generated data and lightmap count. A missing completion is uncertain. Never repeat the start automatically. |
| `lighting_bake_status` *(0.8.0)* | sync | `{}` for legacy progress. During a reviewed operation use `{ticket}` with the owning Editor. | Legacy progress returns `{running, progress}`. A reviewed progress reply also binds ticket and epoch. A progress reply alone cannot confirm completion. |
| `lighting_snapshot` *(0.8.0)* | sync | `{views?=2 (0–4), size?=960 (256–1920, 16:9), label?}` — renders the main camera and orbit views around the scene bounds (32° down, every 360/views°) with a hidden temporary camera copied from the main one (URP post-processing on) to `Library/AgentBridge/shots/<id>_<label>_*.png` | `{scene, shots:[{path, view}], lights:[{name, kind, mode, shadows, position, range, intensity}], renderSettings, bounds, probes:{lightProbeGroups, reflectionProbes}}` |
| `terrain_build` *(0.8.0)* | sync | `{name, heightsPath:"Design/terrain/<n>/heights.r16" (16-bit LE, row 0 = z 0), resolution:129\|257\|513\|1025, size:[x,height,z], alphamap:{path (layer-major u8, resolution² per layer), resolution, layers}, layers:[{name, diffuse?:"Assets/…", normal?, tileSize, color:[r,g,b,a]}], trees:[{name, prefab, instances:[[x,z (0..1), scale, yawDeg]…]}], props:[{name, prefab, instances, alignToNormal}], details:[{name, prefab?\|texture?, path (u8 instance counts, detailResolution²)}], detailResolution, assetDir?="Assets/_Project/Terrain/<name>", scenePath?, position?:[x,y,z] (default centred), replace?=true, save?=true, force?}` — writes `<name>.asset` (TerrainData) and `Layers/<layer>.terrainlayer` (layers without a texture get `<layer>_Color.png`), sets heights, alphamaps (re-normalised), tree instances (≤ 50 000), detail layers (instance-count mode), creates the `Terrain_<name>` GameObject and prop prefab instances (≤ 2000) under `Terrain_<name>/Props/<set>` | `{root, scene, createdScene, terrainData, resolution, size, layers, treePrototypes, trees, props, detailLayers, saved, assets, warnings}` |
| `terrain_new_destination` | sync | `{name, assetDir?, scenePath?}`. Checks for an unused asset folder and new scene path or a saved, clean active scene. No writes. | `{editorEpoch, activeScene: {path, handle} or null}` |
| `terrain_build_new` | sync | `terrain_build` inputs plus `editorEpoch` and `expectedScene` from `terrain_new_destination`. Rechecks the destination on Unity's main thread before opening or writing the scene. The desktop stages one isolated input set per dispatch. | Same as `terrain_build` |
| `prop_scatter` *(0.8.0)* | sync | `{action:"bounds"\|"place", target:"Hierarchy/Path", prefab?, points?:[[x,z,yawDeg,scale]…] (world), maxSlope?=35, alignToNormal?=false, save?=true}` — bounds of the target's enabled non-trigger colliders; `place` ray-casts every point onto them first (hits on other objects are ignored), then instantiates the prefab into `<target>/Scatter_<prefab>` (replaced; ≤ 2000) | `bounds`: `{bounds:{min,max}, colliders}`; `place`: `{placed, missed, tooSteep, group, saved}` |
| `golden_capture` *(0.8.0)* | sync (edit) / async (play), exclusive | `{scene:"Assets/….unity", views:[{name, camera? (hierarchy path to copy), position?:[x,y,z], rotation?:[x,y,z] (euler), fov?, orthographicSize?}] (≤ 64), resolutions:[[w,h]] (16–8192, ≤ 8), mode?="edit"\|"play", out?="Library/AgentBridge/golden/<id>" (inside the project), settings?:{seed?=1234, warmupFrames?=3, quality? (level name), disableEffects?=["MotionBlur","FilmGrain"] (volume override types), antialiasing?=false, postProcessing?=true}}` — see "Golden captures" below | `{scene, mode, outDir, captures:[{view, width, height, path} \| {view, error}], warnings:[…], unityVersion, renderPipeline, graphicsDevice}` |
| `soak_session` *(0.8.0)* | sync (async for `start` with Play Mode), allowed while playing | `{action:"start"\|"stop"\|"status", name (start: letters/digits/-/_), durationMin?=30 (1–720), sampleEverySec?=10 (1–300), input?="random"\|"idle"\|"external", enterPlayMode? (default: input ≠ external), seed?=1, scene?}` — see "Soak sessions" below | status: `{active, name, input, seed, sampleEverySec, startedUtcMs, deadlineUtcMs, enteredPlayMode, samplesPath, samples, endReason?, endedUtcMs?, elapsedSec, remainingSec, playing}` |
| `soak_sample` *(0.8.0)* | sync, allowed while playing | `{}` | one sample (fields below) |
| `music_build` *(0.8.0)* | sync, Edit Mode only | `{name, folder:"Assets/_Project/Audio/Music/<name>", force?=false, cues:[{id, asset, clips:["Assets/….wav"…], definition:{cueId, title, bpm, beatsPerBar, bars, musicalKey, offsetSeconds, looped, layers:[{id, role, clipIndex, volumeDb, min, max, fade, curve:0\|1\|2, parameter}]}}], set:{asset, stingerClips:[…], definition:{setName, defaultState, intensitySmoothing, states:[{id, cue, hasIntensity, intensity, min, max}], transitions:[{from, to, sync:0\|1\|2\|3, phraseBars, crossfade, viaStinger, viaSegment}], stingers:[{id, clipIndex, sync, volumeDb}], parameters:[{id, defaultValue, smoothing}]}}}` — needs the `adaptive-music` starter kit (types by name); assets edited in Unity since the last build (fingerprint of their visible serialized values) are only overwritten with `force`; `managedByStudio` off = skipped | `{set, created, updated, skipped, missingClips, next}` or `{needsForce:true, edited:[path], message}` |
| `music_live` *(0.8.0)* | sync, allowed in Play Mode | `{action:"status"\|"set_state"\|"set_intensity"\|"set_parameter"\|"stinger", state?, value?, smoothing?, id?}` on `MusicDirector.Instance` | `{playing, director, set, state, cue, pendingState, switchIn, intensity, targetIntensity, bar, beat, bpm, layers:[{id, volume}], hint?}` |
| `items_build` *(0.9.0)* | sync | `{plan:{version, folder, database, items:[{id, name, description, category, rarity, maxStack, weight, value, slot, consumable, stats:[{stat,value}], effects:[{stat,amount,duration,ability}], tags, icon?, asset}], recipes:[{id, name, inputs:[{item,count}], outputs, station, seconds, unlock, asset}], tables:[{id, rollsMin, rollsMax, emptyWeight, entries:[{item?, table?, weight, min, max, rarity}], guaranteed, pityRarity, pityAfter, asset}]}, dryRun?=false, fixIconImport?=true}` — the studio's items plan (studio-core `items::build_plan` from `Design/items/*.toml`) → the inventory kit's `Game.Starter.Items.ItemDefinition` / `RecipeDefinition` / `LootTable` / `ItemDatabase` (looked up with `TypeCache`; missing kit → error naming `unity_starter_kit_install kit=inventory`). Pass 1 loads or creates every asset, pass 2 writes fields through SerializedObject so references resolve; existing assets keep their GUIDs; nothing is deleted | `{created:[…], updated:[…], unchanged:n, database, missingIcons:[id…], iconImportsFixed:[…], orphans:[asset paths not in the plan], warnings:[…]}`; dryRun → `{dryRun, wouldCreate:[…], items, recipes, tables}` |
| `system_kit_hookup` *(0.9.0)* | sync | `{kit, components:[full type names], companions?:[full type names], target?="systems"\|"player", scene?, save?=true}` — adds the kit's components to a `Systems` root GameObject (created if missing) or the `Player`-tagged object (falls back to Systems with a warning); companions (screens the kit opens, e.g. the pause menu's SettingsMenu and SaveSlotsScreen) are added to Systems when no instance exists in the scene. `scene` opens that scene first (refuses when the open scene has unsaved changes). Undo-recorded | `{kit, scene, gameObject, added:[…], existing:[…], saved, warnings:[…]}` |
| `dress_scene_probe` *(0.10.0)* | sync | `{bounds?:{min:[x,y,z], max:[x,y,z]} \| target?:"Hierarchy/Path", cell?=0.5, id?, scenePath?, keywords?:[…], prefabFolders?=["Assets"], maxPrefabs?=300, surfaceKeywords?}` — floor/ceiling by ray-casts at the centre; each side shrunk to the nearest hit at 1.1 m, then sampled every 0.5 m for openings ≥ 0.8 m (doors; a side with no hits at all is an open edge — no wall); renderers named *door* add doors, names matching `surfaceKeywords` become host surfaces (top face), other small renderers become obstacle discs (`Dressing_*` groups ignored); walk grid from `NavMesh.SamplePosition` (or ray-cast + capsule checks without a NavMesh); prefab candidates (filtered by `keywords` against path + labels) with bounds size, triangles and renderer count | `{room:{id, min, max, floorY, ceilingY, walls, doors, surfaces, obstacles, walkable:{origin, cell, cols, rows, cells}}, navMesh, walkableCells, solidSides, prefabs:[{path, name, labels, size, triangles, renderers}], scene}` |
| `dress_scene` *(0.10.0)* | sync | `{action:"apply"\|"remove"\|"list", id, items?:[{prefab, position:[x,y,z], yaw, scale, set, mode}] (≤ 600), scenePath?, save?=true}` — `apply` replaces `Dressing_<id>` and instantiates every item under `Dressing_<id>/<set>` (prefab rotation × yaw, scale × prefab scale) as one Undo group; `remove` deletes the group (Undo-able); `list` lists `Dressing_*` groups | apply: `{placed, replaced, missing:[…], group, saved, assets}`; remove: `{removed, group, saved}`; list: `{groups:[{id, objects}]}` |
| `ragdoll_build` *(0.10.0)* | sync | `{target \| prefab (+ target inside it), bones:[{bone (HumanBodyBones), parent?, collider:"box"\|"capsule"\|"sphere", end?, radiusScale, massFraction, joint?:{lowTwist, highTwist, swing1, swing2}}], totalMass, drag, angularDrag, enableProjection, continuousCollision, save?=true}` — needs a Humanoid Animator; replaces CharacterJoints/colliders on those bones, adds Rigidbody (mass = share × total, damping, ContinuousSpeculative), capsule from bone to `end`, sphere head, boxes for hips/chest (from the neighbouring bones) and feet/hands, CharacterJoint to the parent body (twist along the bone). One Undo group in scenes; prefabs saved via LoadPrefabContents | `{bodies:[{bone, transform, mass, collider}], skipped:[…], totalMass, assets}` |
| `cloth_setup` *(0.10.0)* | sync | `{target \| prefab, renderer?, preset, anchor:"top"\|"min_x", pinFraction, maxDistance, exponent, stretchingStiffness, bendingStiffness, damping, friction, worldVelocityScale, worldAccelerationScale, useGravity, capsules:[{from, to, radius}], spheres:[{bone, radius}], save?=true}` — adds/updates `Cloth` on the SkinnedMeshRenderer; per vertex `maxDistance × ((t − pin)/(1 − pin))^exponent` with t = 0 at the anchor (highest local Y, or lowest local X for flags), 0 inside the pinned band; capsule/sphere colliders (triggers) on child objects `ClothCollider_<bone>` of the Humanoid bones | `{renderer, vertices, pinned, colliders:[…], humanoid, note, assets}` |
| `destructible_build` *(0.10.0)* | sync | `{name, intact, fractured, health, impactSpeed, explosionForce, explosionRadius, chunkLifetime, pool, intactMass, chunkMasses:[{name, mass}], defaultChunkMass, intactRigidbody?=true, outDir?="Assets/_Project/Prefabs/Destructibles"}` — needs the physics-fx kit's `Game.Starter.PhysicsFx.Destructible`; `<name>_Fractured.prefab`: every MeshFilter gets a convex MeshCollider + Rigidbody (mass by chunk name, else the default); `<name>.prefab`: the intact model with a collider, Rigidbody and Destructible (`fracturedPrefab`, `health`, `impactSpeed`, `explosionForce`, `explosionRadius`, `chunkLifetime`, `poolSize`) | `{intact, fractured, chunks, chunksMass, assets}` |

### `prefab_wire` operations

`assetPath` is a `.prefab` (edited via `PrefabUtility.LoadPrefabContents` /
`SaveAsPrefabAsset`) or a `.unity` scene (opened additively via
`EditorSceneManager`, saved with `SaveScene`). `objectPath` is `/`-separated
from the root (`Player/Model/Hand_R`).

| `op` | extra args |
|---|---|
| `set_field` | `component` (type name), `field` (SerializedProperty path), `value` (JSON scalar/array/object) **or** `assetRef` (`{path}` or `{guid}`) **or** `objectRef` (`{objectPath, component?}`) |
| `add_component` | `component` |
| `remove_component` | `component` |
| `create_child` | `name`, `prefab?` (asset path to instantiate) |
| `create_prefab` | `fromModel` (asset path of .fbx/.glb), `saveAs` (.prefab path) — `assetPath` ignored |

All writes go through `SerializedObject`/`SerializedProperty` with
`ApplyModifiedProperties`, never through YAML text.

## Animator plans (`animator_build`, 0.8.0)

The studio turns `Design/animation/<name>.toml` into a plan (studio-core
`animator.rs`; condition modes, state positions and rig presets are decided and
unit-tested there):

```
{version:1, name, controllerPath, clips:[asset paths],
 parameters:[{name, type:"float"|"int"|"bool"|"trigger", default}],
 layers:[{name, weight, blending:"override"|"additive", ikPass, defaultState,
          mask?:{path, parts:[AvatarMaskBodyPart…] (empty = use the asset as is)},
          machines:["Combat", "Combat/Combo"],
          states:[{name, machine, position:[x,y], speed, speedParam, tag,
                   motion:{kind:"none"} | {kind:"clip", path, clip} |
                          {kind:"blend", blendType:"Simple1D"|"SimpleDirectional2D"|"FreeformDirectional2D"|"FreeformCartesian2D"|"Direct",
                           param, paramY, children:[{motion:{path, clip}, threshold, position:[x,y], directParam, timeScale}]}}],
          transitions:[{from:"<state>"|"Any"|"Entry", to:"<state>"|"Exit",
                        conditions:[{parameter, mode:"if"|"ifNot"|"greater"|"less"|"equals"|"notEqual", threshold}],
                        hasExitTime, exitTime, duration, fixedDuration, canTransitionToSelf}]}]}
```

`clip` names a sub-clip of a model (`Hero.fbx#Run`); empty = the file's only
clip. A default state inside a sub-machine becomes that machine's default plus
an Entry transition from the layer root.

## VFX plans (`vfx_build`, 0.8.0)

`Design/vfx/<name>.toml` names a preset and overrides module values; the
resolved plan (studio-core `vfx.rs`) has every value set (snake_case keys):

```
{version:1, name, kind, prefab_path,
 main:{duration, looping, prewarm, lifetime:[min,max], speed:[…], size:[…], rotation:[deg…], color:["#rrggbb","#rrggbb"], gravity, max_particles, simulation_space:"local"|"world", play_on_awake},
 emission:{rate, rate_over_distance, bursts:[{time, count:[min,max], cycles, interval}]},
 shape:{kind:"sphere"|"hemisphere"|"cone"|"box"|"circle"|"edge"|"point", radius, angle, arc, box_size:[x,y,z], radius_thickness, rotation:[x,y,z]},
 color_over_life:[{t, color, alpha}] (≤8), size_over_life:[[t, mult]…], rotation_speed:[deg/s…],
 velocity:{drag, orbital_y, radial, linear:[x,y,z]}, noise:{strength, frequency, scroll_speed},
 renderer:{mode:"billboard"|"stretched"|"horizontal"|"vertical", blend:"additive"|"alpha", length_scale, velocity_scale, sorting_order, texture:"soft_circle"|"spark"|"smoke"|"ring"|"flare"|"Assets/….png"},
 trail:{enabled, lifetime, width, ratio}, collision:{enabled, bounce, dampen, lifetime_loss},
 sub_emitters:[{on:"birth"|"death"|"collision", inherit_color, plan:<same shape, no sub_emitters>}]}
```

Procedural textures are written by the studio to
`Assets/_Project/VFX/Textures/vfx_<name>.png` before the build (imported with
alpha-is-transparency, clamp, ≤256 px); materials are shared per texture and
blend mode at `Assets/_Project/VFX/Materials/VFX_<texture>_<add|alpha>.mat`.

## Studio requests (Unity → Studio, 0.3.0)

The **Window › Studio › Agent Studio** window, the `Assets/Studio/Ask Agent About This…`,
`Assets/Studio/Make Variant…` and `GameObject/Studio/Ask Agent About This…` context menus,
**Window › Studio › Fix Console Errors** and the **Studio/Bug Report** shortcut
(Ctrl+Alt+B, rebindable in Edit › Shortcuts) write one file per request:

```json
// Library/AgentBridge/requests/<id>.json   (written as <id>.json.tmp, then renamed)
{
  "id": "6f1c…",                          // 32 hex chars, also the file name
  "kind": "prompt",                       // prompt | quick-edit | fix-console | explain | bug-report | variant
  "text": "make the jump floatier",
  "selection": [
    {"assetPath": "Assets/_Project/Scripts/Player/PlayerJump.cs", "type": "MonoScript"},
    {"hierarchyPath": "Level/Player", "type": "GameObject"}
  ],
  "scene": "Assets/_Project/Scenes/Main.unity",   // or the prefab open in Prefab Mode
  "playMode": false,
  "consoleTail": [{"level": "error", "message": "…", "stack": "…", "utcMs": 1765400000000}],
  "screenshot": "Library/AgentBridge/shots/req-<token>.png",   // or null
  "createdAt": 1765400000000,
  "unityVersion": "6000.7.0f1"
}
```

The app (`studio_core::unity_requests::poll`) claims each request by renaming it
to `<id>.json.taken` before parsing, so a request is handled once. Unparseable,
oversized (> 512 KiB) or stale (> 24 h) files become `<id>.json.bad`.
`to_prompt` turns a request into a prompt + router labels (`from-unity`, the kind,
`quick-edit` / `bug` / …) and attaches the screenshot (only if it is a
project-relative path inside the project). `quick-edit` requests use the Quick Edit
fast path; `fix-console` and `bug-report` include the console tail.

Status flows the other way: the app keeps `Library/AgentBridge/studio-status.json`
current (atomic, ≤ 20 events) and the window refreshes it every second:

```json
{
  "appVersion": "0.3.0",
  "agents": [{"role": "unity-systems", "idea": "grapple", "task": "core", "state": "running", "detail": "unity_compile"}],
  "awaitingReview": 2,
  "gates": [{"idea": "grapple", "title": "Grapple Hook", "state": "awaiting-approval"}],
  "events": [{"utcMs": 1765400000000, "level": "info", "text": "Blueprint ready: Grapple Hook"}],
  "autopilot": false,
  "pausedUntil": null,                      // unix ms while rate-limited
  "acceptedRequests": ["6f1c…"],            // ids the app has picked up
  "updatedAt": 1765400000000
}
```

The window treats the studio as connected while `updatedAt` is < 15 s old; requests
sent while the app is closed wait in `requests/` until it starts.

## Editor chat (Agent Studio › Chat, 0.8.0)

A conversation mailbox under `Library/AgentBridge/chat/` (files only, like everything
else here). The Unity window and the studio app's **Chat** tab both write the inbox and
both render `history.json`, so they show the same conversation.

```json
// chat/inbox/<id>.json — a message (written as .tmp, then renamed)
{
  "id": "9b2e…", "conversation": "c-1", "kind": "message",
  "mode": "ask",                          // ask (read-only answer) | edit (Quick Edit) | auto (by wording)
  "text": "why does the player fall through the floor?",
  "selection": {                          // optional; Unity caps: 10 objects × 12 components × 20 fields, 20 assets
    "objects": [{"hierarchyPath": "Level/Player", "active": true, "tag": "Player", "layer": "Default",
                 "prefab": "Assets/_Project/Prefabs/Player.prefab",
                 "components": [{"type": "Rigidbody", "enabled": null, "fields": [{"name": "Mass", "value": "1.0"}]}]}],
    "assets": [{"path": "Assets/_Project/Scripts/Player.cs", "type": "MonoScript", "guid": "…"}],
    "truncated": false
  },
  "scene": "Assets/_Project/Scenes/Main.unity", "playMode": false,
  "console": [{"level": "error", "message": "…", "stack": "…"}],   // optional: errors of the last 15 min
  "copied": "NullReferenceException: …",  // optional: clipboard text the developer chose to include
  "from": "unity", "createdAt": 1765400000000, "unityVersion": "6000.7.0f1"
}
// chat/inbox/<id>.json — an action
{"id": "…", "conversation": "c-1", "kind": "action",
 "action": {"type": "apply", "idea": "idea-0042-jump", "message": "9b2e…-r"}}   // apply | review | discard | new-conversation
```

The studio claims inbox files like `requests/` (`.taken`, `.bad` for unreadable / > 256 KiB
/ > 24 h) and caps every field again (text 8 000 chars, copied text 4 000, 10 console
entries, 20 objects × 16 components × 24 fields, values 160 chars, the selection block in
the prompt 12 000 chars). The reply to message `<id>` has id `<id>-r`; while it is written,
`chat/stream/<id>-r.json` holds the text so far:

```json
{"id": "9b2e…-r", "conversation": "c-1", "seq": 7, "state": "streaming",
 "text": "Its Rigidbody uses Discrete collision…", "idea": null, "diff": null, "error": null, "updatedMs": 1765400000300}
```

`state`: `thinking` → `streaming` → `done` (Ask), or `working` → `ready` (Edit: `idea` set,
`diff` = `{files, insertions, deletions}`) → `applied` / `discarded`; `error` on failure.
The file is rewritten atomically at most every 200 ms; the window polls it every 0.3 s while
a reply is pending. `chat/history.json` (`{version: 1, conversations: [{id, title, createdMs,
updatedMs, threadId, messages: [{id, role: user|assistant|system, mode, text, ts, state,
idea, replyTo, selectionSummary, diff, from}]}]}`, ≤ 30 conversations × 200 messages) is
written only by the studio.

Ask answers run as a read-only Ideation turn on the conversation's own Codex thread
(resumed for follow-ups). Edit runs the normal Quick Edit; **Apply** (confirmed in the UI
first) is the same merge as the Quick Edit card's, **Review in studio** opens its diff in
the app.

## Async jobs and domain reloads

Async commands persist a job record to `jobs/<id>.json` before doing anything
that can trigger a domain reload (entering play mode, `AssetDatabase.Refresh`,
script compilation). An `[InitializeOnLoad]` static constructor resumes
jobs after every reload and on `EditorApplication.playModeStateChanged`. The
response is written only when the job finishes or times out.

## Batch-mode fallback

When no Editor is open, Rust launches (with `CREATE_NO_WINDOW`):

```
Unity.exe -batchmode -nographics -projectPath <path>
  -executeMethod Studio.AgentBridge.BatchEntry.Run
  -agentbridgeRequest <abs path to request json>
  -agentbridgeResponse <abs path to response json>
  -logFile <abs path>
```

`BatchEntry.Run` executes one request (sync, or pumps async jobs until done),
writes the response, and calls `EditorApplication.Exit(code)` (0 = ok).

## Golden captures (`golden_capture`, 0.8.0)

Each view is rendered from a temporary hidden camera: with `camera`, a `Camera.CopyFrom` of that
scene camera at its transform (a camera-less object lends only its transform); otherwise the
given pose. Then, for every resolution: `Random.InitState(seed)` + `warmupFrames` discarded
renders + the capture (`Camera.Render` into an sRGB ARGB32 RenderTexture → PNG). For stable
pixels: `allowMSAA` and dynamic resolution off; with URP (by reflection, no package reference)
the camera's post anti-aliasing is set to None and dithering off, post-processing follows the
source camera and `postProcessing`; the listed volume override types (`MotionBlur`,
`FilmGrain` by default) are switched off on every loaded scene's volume profiles for the capture
and restored afterwards, as are the quality level and `Random.state`. Edit Mode opens the scene
additively when it is not loaded (and renders only that scene when several are open); Play Mode
uses `playModeStartScene`, sets `Time.captureDeltaTime = 1/60` while warming up and restores
everything on exit. Animated shaders keep their own time — mask such regions in `golden.toml`.

The studio compares captures with `Tests/Golden/<scene key>/<view>@<w>x<h>.png` (CIE76 ΔE per
pixel, SSIM, 1-px anti-aliasing allowance, ignore masks — `studio-media/src/golden.rs`). When no
Editor has the project open and batch mode is allowed, it runs the command headless **with** a
graphics device (`-batchmode` without `-nographics`).

## Soak sessions (`soak_session` / `soak_sample`, 0.8.0)

`start` writes `Library/AgentBridge/soak-session.json` and truncates
`Library/AgentBridge/soak/<name>/samples.jsonl`; every `sampleEverySec` one JSON line is
appended (and `{"event": …}` lines for `start`, `end`, `playModeExited`, `playModeExit`):

```
{t, utcMs, playing, paused, frame, allocatedMB, reservedMB, monoUsedMB, monoHeapMB, gfxMB, gcCount,
 textures, meshes, materials, audioClips, gameObjects, frames, frameMsP50, frameMsP95, frameMsMax,
 errors, warnings, lastError}
```

`textures`/`meshes`/`materials`/`audioClips` are `Resources.FindObjectsOfTypeAll` counts (they
include Editor-owned objects in the Editor — trends matter, not absolute values);
`gameObjects` counts objects in loaded scenes incl. DontDestroyOnLoad. Frame times are the
player-frame deltas seen since the previous sample; `errors`/`warnings` the console entries since
then. With `input: random` (Input System) 1–3 seeded controls (WASD, Space, Shift, E, mouse
buttons, gamepad left stick / South / West) are held for 10–90 frames at a time through the same
state-event injection as `play_step`; a project without those devices falls back to `idle`.
The session ends at its deadline (`end` / `duration`), on `stop`, or — when it entered Play
Mode itself — when Play Mode stops (`playModeExited`). With `input: external` Play Mode
entries/exits are logged (`playModeExit`) and sampling continues.

Player builds use the `soak` starter kit instead (`Game.Starter.SoakProbe`): started with
`-soak <folder> -soakMinutes N -soakSampleSec S -soakSeed X -soakInput random`, it writes the
same lines to `<folder>/samples.jsonl` and quits after the duration (no `end` line = crash/hang).

## Security notes

* No sockets, pipes, or HTTP listeners. Access is governed by the project
  folder's filesystem ACLs, i.e. the same user who can edit the project.
* `eval` executes arbitrary C# inside the Editor by design; it is only
  reachable by processes that can already write to the project's `Library/`.
* `import_staged` refuses destinations outside `Assets/` and sources outside
  `_Staging/`.
* `import_unitypackage` only reads packages inside the project; the MCP tool
  further requires `_Staging/`. A package decides its own destination paths, so
  the result lists them for review (and for the merge-queue gate).
* Requests from Unity are treated exactly like prompts typed into the app; the
  screenshot reference is ignored unless it resolves inside the project.

## Input replay file format

`input_replay` reads a JSON file (path absolute or project-relative, must be
inside the project; convention: `Tests/Replays/*.json`).

```json
{
  "version": 1,
  "fps": 60,
  "duration": 3.0,
  "description": "optional free text",
  "events": [
    { "t": 0.00, "device": "Keyboard", "control": "w",         "value": 1 },
    { "t": 1.50, "device": "Keyboard", "control": "space",     "value": 1 },
    { "t": 1.60, "device": "Keyboard", "control": "space",     "value": 0 },
    { "t": 2.00, "device": "Keyboard", "control": "w",         "value": 0 },
    { "t": 2.20, "device": "Mouse",    "control": "delta",     "value": [40, 0] },
    { "t": 2.50, "device": "Gamepad",  "control": "leftStick", "value": [0, 1] },
    { "t": 2.90, "device": "Gamepad",  "control": "leftStick", "value": [0, 0] }
  ]
}
```

| field | meaning |
|---|---|
| `version` | must be `1` |
| `fps` | informational: rate the recording was authored/recorded at |
| `duration` | seconds of game time to run (default: last event `t` + 0.5) |
| `events[].t` | seconds of **game time** (`Time.time`) since replay start; events are sorted by `t`, ties keep file order |
| `events[].device` | `Keyboard`, `Mouse` or `Gamepad` (`*.current`; a virtual device is added if none exists and removed afterwards) |
| `events[].control` | Input System control path relative to the device, e.g. `w`, `space`, `leftShift`, `leftButton`, `position`, `delta`, `scroll`, `leftStick`, `buttonSouth`, `leftTrigger`, `dpad/up` |
| `events[].value` | number (buttons/keys/axes: `1` pressed, `0` released) or `[x, y]` for Vector2 controls |

Semantics: a value **holds** until a later event changes it (press = `1`,
release = `0`). `delta` and `scroll` controls are one-shot (applied for one
frame). Each frame the bridge queues one `StateEvent` per touched device that
carries every held control. When the replay ends all held controls are
released. `timeScale` (request arg) sets `Time.timeScale` for the run.

Sampling: once per player frame the bridge reads the world position of
`probeObjectPath` (`GameObject.Find` path; default: the object tagged
`Player`), producing `samples[] = {t, position:[x,y,z], velocity:[x,y,z]}`
(velocity is the finite difference to the previous sample, capped at 4000
samples). The result also contains `eventsApplied` and `probe` (resolved path
or null) in addition to the fields listed in the commands table.

## Playtest recordings (`input_record`, 0.5.0)

`input_record start` (also **Record playtest** in Window › Studio › Agent Studio)
writes `Library/AgentBridge/recording.json` and enters Play Mode; the recorder
survives the domain reload and hooks in on `EnteredPlayMode`. After every player
input update (`InputSystem.onAfterUpdate` with `InputState.currentUpdateType`
Dynamic, Fixed or Manual) it compares the Keyboard (`allKeys`), Mouse
(buttons, `position`, `delta`, `scroll`) and Gamepad (face/shoulder/stick
buttons, `start`/`select`, `dpad/up|down|left|right`, triggers, sticks) controls
of `*.current` with their previous values and emits replay events on change —
so the file holds exactly what the game saw:

* buttons/keys: `1` / `0`; triggers: float (3 decimals, ≥ 0.01 change);
  sticks: `[x, y]` (3 decimals, ≥ 0.01 change); mouse `position`: `[x, y]`
  (whole pixels); `delta` / `scroll`: one-shot `[x, y]` per update when non-zero;
* `t` = `Time.time` − time at the first sampled update (game time, the clock
  `input_replay` uses; pausing with `timeScale = 0` collapses the pause);
* capped at 200 000 events (`truncated` in `log.json`).

`Application.logMessageReceived` errors, exceptions and asserts (≤ 500) are
stamped with the same clock; warnings are counted. A Game-view screenshot
(`ScreenCapture.CaptureScreenshot`) is taken every `screenshotEverySec` of game
time (first after ≤ 1 s, ≤ 400 shots). Exiting Play Mode or `stop` writes:

```
Tests/Replays/<name>/            # name: [A-Za-z0-9_-], default playtest-<yyyyMMdd-HHmmss>; -2, -3… if taken
├── replay.json   {version:1, fps, duration, description, recordedWith:"input_record", scene, events:[…]}
├── log.json      {version:1, name, scene, startedUtcMs, endedUtcMs, durationS, unityVersion, frames, events,
│                  truncated, warnings, errors:[{t, level, message, stack}], shots:[{t, file}],
│                  tutorial:[{t, e, seq?, id?, i, n?, need?, reason?, sec?}] (0.7.0), replay, stopReason,
│                  positionEverySec, tracked, positions:[[t,x,y,z]…], telemetry:[{t, name, p:[x,y,z], data}],
│                  build:{commit, branch, appVersion}}          # tutorial + last five keys: 0.7.0
└── shots/NNN_<t>s.png
```

*(0.7.0)* `Debug.Log` lines starting with `[StudioTutorial] ` (the tutorial
starter kit's TutorialRunner, Editor + development builds) are not dropped like
other info logs: their JSON payload goes into `log.json` → `tutorial` (≤ 5000)
with `t` set to the recording clock. Events: `run_start`, `step_start`,
`step_progress` (`n`/`need` for action steps), `step_retry` (`reason`),
`step_complete` / `step_skip` (`sec` = game seconds on the step),
`run_complete` (`reason`: completed | skipped), `run_abort`. A payload that is
not JSON is kept as `{t, message}`. `status` and the stop summary report
`tutorialEvents`. The studio's Tutorial tab builds a per-step funnel from them.

**Heatmap data (0.7.0).** `start` also takes `positionEverySec` (default 0.25,
0 = off, ≤ 100 000 samples) and `track` (`tag:<Tag>` or a hierarchy path,
default `tag:Player`; looked up again once a second until it exists). Game
code reports events with the starter kit's
`Game.Starter.StudioTelemetry.Event(name, position, data?)` (`Health` reports
`damage`/`player_damage` and `death`/`player_death`); the recorder subscribes
to its static `Recorded` event by reflection (no assembly reference; ≤ 20 000
events). `build` is read from `.git` (`HEAD`, loose refs, `packed-refs`,
linked worktrees) without running git, plus `Application.version`.

A recompile during play stores the buffers in `<dir>/.partial.json` and resumes
after the reload; an Editor restart mid-recording saves what was captured
(`stopReason: "editor reloaded"`).

The studio adds an optional `expect.json` (written by the QA agent) that its
"Replay all playtests" job checks after `input_replay`:
`{version:1, scenePath?, probeObjectPath?, timeScale?, maxConsoleErrors=0,
forbiddenErrors:[substring…], peakSpeed?:{min?, max?}, avgSpeed?:{min?, max?},
finalPosition?:{value:[x,y,z], tolerance}, notes}` — console entries come from
`console {sinceUtcMs: <replay start>, minLevel:"error"}`. Hand-written replays
(`Tests/Replays/<name>.json`) use `Tests/Replays/<name>.expect.json`.

## AI playtest sessions (`play_session` / `play_step`, 0.6.0)

The studio's **Playtest with AI** action drives a QA & Telemetry agent through
these two commands in your open Editor:

* `play_session start` writes `Library/AgentBridge/ai-session.json`
  (`{active, phase: starting|running|stopping|expired, name, scene, goal, steps,
  maxSteps, startedUtcMs, deadlineUtcMs, startSceneOverridden, prevStartScene,
  recording}`), sets `EditorSceneManager.playModeStartScene` when `scene` is
  given, arms the `input_record` recorder (screenshots every
  `screenshotEverySec`) and enters Play Mode. It answers once five player
  frames have run.
* `play_step` queues one Input System state event per touched device (exactly
  like `input_replay`; missing devices are added for the step and removed
  afterwards), releases each action after its `holdFrames` (buttons/axes → 0,
  sticks → `[0,0]`; mouse `position` keeps its value; `delta`/`scroll` are
  one-shot), waits `frames` player frames across Editor updates, releases
  everything, then captures the Game view (`ScreenCapture.CaptureScreenshot`
  into `shots/play-step-<id>.png`). The recorder sees the injected input, so
  the session's `replay.json` replays the AI's run. While a step runs the
  Input System's background/Game-view-focus settings are overridden (like
  `input_replay`) and restored afterwards.
* State queries are read-only: `"Path/To/Object"` → `{active, position}`,
  `"Path/To/Object:Component.member.sub"` → the field/property (public or not)
  serialised like `eval` results.
* Caps: a step past `maxSteps` or the deadline fails with "step cap reached" /
  "time cap reached"; once a second the watchdog checks the deadline and, when
  passed, stops the recording and exits Play Mode (`phase: expired`). Leaving
  Play Mode any other way ends the session (`last.reason: "play mode ended"`).
  The studio additionally caps the agent turn and always sends
  `play_session stop` when the run ends or is cancelled.

## Live tweaks (`tweak_*`, 0.7.0)

* `Studio.Tweaks.TweakableAttribute` lives in the runtime assembly
  `Studio.AgentBridge.Runtime` (auto-referenced; custom asmdefs add a reference).
  Only serialized fields (public or `[SerializeField]`) of MonoBehaviours and
  ScriptableObjects are listed; others appear in `skipped` with the reason.
* Target keys are `kind|path|object|component|index|occurrence`: `path` is the
  scene path (scene name for unsaved scenes, `DontDestroyOnLoad`), the prefab or
  the asset; `object` is the hierarchy path (from the scene root object, or
  below the prefab root); `occurrence` picks among objects with the same path.
* Coercion (identical in the studio): numbers snap to `step` (relative to
  `min`), clamp to `[min, max]` when `max > min`, ints round; vectors clamp per
  component; colours accept `[r,g,b(,a)]`, `{r,g,b,a}` or `#RRGGBB(AA)` and stay
  ≥ 0 (HDR allowed); enums take a name (case-insensitive) or an index.
* Play Mode: the first `tweak_set` of a field stores its original value in
  `tweak-session.json`. On `ExitingPlayMode` the bridge reads the live value of
  every touched field and moves it to `pending` (a newer capture of the same
  field replaces the older one but keeps the first original). The studio shows
  them and calls `tweak_persist` with the user's choice — the bridge never
  writes play-mode values into scenes, prefabs or assets on its own. Scene
  objects spawned at runtime (`(Clone)`), DontDestroyOnLoad objects and objects
  in never-saved scenes are `persistable: false`.
* ScriptableObject and prefab assets keep play-mode edits in memory (Unity does
  not revert them); discarding restores `original` and saves.

The desktop copies `tweak_list.editScope` to the optional `tweak_set.expectedScope` argument.
The bridge uses the existing Editor epoch and rejects a stale value before applying any field.
During a Play Mode transition, the scope is unavailable. The desktop displays values read-only
when the attached bridge supplies no current scope.

A settled `tweak_pending` response can expose `reviewScope`, `reviewToken` and
per-row `reviewable`, `reviewOriginal` and `reviewReason`. The reviewed
`tweak_persist` request sends those scope and token values plus explicit `keep`
IDs. The bridge checks each saved component and its original field value before
applying. Selected scene fields share one Unity Undo group and Save remains a
separate action. Guarded `discard` accepts the same scope and token. Older
requests retain the original keep and discard contract.

## Game feel (`feel_apply`, 0.7.0)

The `feel` starter kit (`Assets/_Project/Scripts/Starter/Feel/`, namespace
`Game.Starter.Feel`) is looked up by type name, so the bridge has no compile
dependency on it. `feel_apply` adds FeelPlayer (+ a FeelPreset asset; the
`intensity` argument sets its master intensity), SquashStretch / ImpactFlash
for the events that use them, ParticleBurst (assigning
`Assets/_Project/Art/Materials/Feel/FeelParticles.mat`, created with the
render pipeline's particle shader) and, for scene targets, a CameraShake on the
scene's main camera. Wiring:

| event | UnityEvent names matched (case-insensitive, `m_`/`on` stripped) | fallback |
|---|---|---|
| hit | `damage`, `hit`, `hurt` (not `heal`/`hitpoint`) | C# event hook |
| jump | `jump` | FeelMotionEvents on an `IsGrounded` controller, then C# hook |
| land | `land`, `grounded` | FeelMotionEvents, then C# hook |
| pickup | `pickup`, `pickedup`, `collect` | C# hook |
| death | `death`, `died`, `die`, `killed`, `dead` | C# hook |

Listeners are added with `UnityEventTools.AddVoidPersistentListener` (no
duplicates). Public C# events with non-generic parameter types get a hook
MonoBehaviour generated in `Assets/_Project/Scripts/Feel/Generated/` that the
caller adds after the next compile. `written` lists every file created or
modified so the studio's post-turn sweep keeps them.


## Cutscenes and optional Animator cues

The studio turns `Design/cutscenes/<name>.toml` into a plan using the
timing and camera calculations in studio-core. Unity executes the plan.

```
{version:1, name, title, scene?, duration, letterbox, assetDir, timelinePath, signalsDir, rootName,
 shots:[{id, index, start, end, clipStart, blendIn, description, cameraInterpolation?,
         camera:{preset, fov, space:"subject"|"world", subject?, lookAt?, lookHeight, lookForward, follow,
                 keys:[{t, offset:[x,y,z]}]}}],          # t from clipStart; offsets in the subject's yaw frame
 fadeKeys:[[t, alpha]…], audio:[{time, path, line, shot}], animations:[{time, target, clip, duration?, shot}],
 signals:[{time, name, kind:"line"|"trigger"|"signal", target?, trigger?, shot}], warnings:[…]}
```

The shot’s optional `cameraInterpolation` controls position curves only.
Omitting it retains the original automatic tangents. The script stores
`camera_keys` in seconds from the cut. In the plan the bridge receives
millisecond-rounded keys on the clip clock, including incoming overlap
and boundary holds. Custom motion does not apply to a tracking camera.

The desktop and role-scoped tools require an attached Edit Mode Editor
advertising `cutsceneProvenance: 1`. Linear and Hold also require
`cameraInterpolation: 1`. The public tool names remain unchanged. The
internal requests are `cutscene_build_verified` and
`cutscene_preview_verified`. Neither starts a batch Editor. Legacy
`cutscene_build_curves` still requires a non-default mode. Legacy previews
are identified as unverified.

Both protected requests carry `planSha256`, the lowercase SHA-256 digest of
the compact JSON build plan with recursively sorted object keys. The host
checks the source path, unique name and exact script bytes again just before
publication. The bridge persists the supplied digest alongside the generated
playable identity, file hash, scene identity and ordered rig structure. A
verified preview also requires the exact `timelinePath`. Successful replies
must include `planVerified: true` and the requested digest. This is an
edit-conflict check between cooperating processes. It provides no authentication.
A missing receipt after dispatch calls for inspection before any retry.

Verified contact sheets accept 1–100 shot samples, including one per shot
when the public count is zero. Explicitly spaced samples remain limited
to 64. The camera move and shot bindings are checked before evaluation.
An evaluated camera mismatch rejects the request. The reader checks the
frame count, order, requested shot, time and any frame error.

With Cinemachine 3, a verified sample checks both clips in an overlap.
Each camera and move must resolve to its own generated rig. The output
must be the local main camera or the output generated for that scene.
A solo camera, redirected Brain, physical output or lens-mode override
requires inspection in Unity. The bridge checks both active cameras
and the incoming weight after evaluation. At the cut it expects only
the incoming camera. The manual update restores the timing override
even if a Cinemachine callback fails. Plain cameras use hard cuts.

On a verified rebuild, a surviving SetTrigger listener with a conflicting
target, argument or signal type blocks replacement before the old rig is
removed. `triggersWired` counts distinct verified signal assets with an
enabled link. Compatible retained links count once even when several cues
reuse them.

An attached Editor can advertise `cutscene_animator` in `ping.commands`.
This read requires desktop role `studio`, the main stage and idle Edit Mode.
The desktop sends the session epoch and one exact hierarchy path. A
supplied scene path must match the active scene. No scenes are opened.
The controller asset supplies parameter names even for an inactive actor.
The response includes the resolved controller’s display name and condition
references. A transition may also depend on exit time or other conditions.

```json
{"target":"Pier/Beacon","scenePath":"Assets/MagsActorFixture/Beacon.unity","editorEpoch":"<session>"}
```

```json
{"target":"Pier/Beacon","scenePath":"Assets/MagsActorFixture/Beacon.unity","epoch":"<session>","actorKey":"<64 hex characters>","controllerChain":["<64 hex characters>"],"controller":"Beacon","triggers":[{"name":"LightUp","transitions":["Idle → Lit"]},{"name":"Unused","transitions":[]}],"truncated":false}
```

The picker checks the snapshot again when selecting a parameter.
`actorKey` identifies the scene instance, actor and Animator in this
Editor session. `controllerChain` runs from the assigned runtime controller
through any overrides to the base controller. Both use opaque lowercase
SHA-256 values scoped to the session. They are equality checks, never
saved cross-session IDs. Replacing an actor or controller with an identically
named one invalidates a pending choice. A bridge without these fields
supports manual entry. Update the package to use a checked selection. The picker
discards stale results on field edits, scene or session changes, and
interrupted reads. The response is bounded to 64 Trigger parameters,
eight transition labels each, and 128 labels total. A partial response
sets `truncated`. Manual entry remains available without the command.
Only explicit draft review, save and build can publish the authored cue.

### Standalone animation clip keys

When `ping.commands` includes `animation_clip_read` and Editor status reports
`animationClipKeys: true`, Project can read the key times of a standalone
`.anim` file under `Assets`. The desktop role sends the exact project-relative
`path`, `guid` and `editorEpoch`. Pending import or an unsaved clip, Play Mode,
animation preview and prefab stages block the read. There is no batch fallback.

The reply includes `path`, `guid`, `localId`, `epoch`, `assetRevision`,
`sha256` for the saved file and `metadataSha256` for its metadata. `duration`
is in seconds, `frameRate` is the clip frame rate and `curves` counts numeric and
object-reference curves. Each `keys` entry contains a distinct `time` in
seconds and a `count` of keys at that time. The inspector covers up to 512
curves, 512 distinct times and 32,768 keys. For larger clips, use Unity.
The desktop checks the saved file and metadata digests independently before
displaying a report and invalidates it when the Editor session or asset revision
changes. Choosing a time only selects a row. Pose sampling and rig binding
require separate actions.

### Imported model clips

When `ping.commands` includes `animation_source_clips` and Editor status
reports `animationSourceClips: 1`, Project can list the Unity AnimationClip
sub-assets for a selected FBX or GLB file. The attached desktop sends the exact
`path`, `guid` and `editorEpoch`. Play Mode, animation preview, pending import
or unsaved import settings prevent the read. This command does not import files,
change clips or use a batch Editor.

The reply gives the path and GUID, the two file digests, the current Unity
dependency hash, epoch and asset revision. It contains up to 64 clips with
`name`, signed decimal `localId`, `duration` in seconds and `frameRate`. The
desktop checks both file fingerprints before and after the read and discards
the result on selection, session or asset revision changes. The dependency hash
identifies what Unity currently reports for the import. Listing a clip does
not pair it with a recorded motion sheet or inspect its rig.

When Editor status also reports `animationSourceClipKeys: true`, the attached
desktop can send `animation_source_clip_keys` for a selected clip. Carry the
list receipt's `path`, `guid`, `sha256`, `metadataSha256`, `dependency` and
`assetRevision`, the current `editorEpoch`, and the selected signed decimal
`localId`. Unity validates the saved model import both before and after reading
key times, and applies the same curve and key bounds as the standalone reader.
The response carries the identities and dependency hash alongside the timing.
Selecting key times in Project leaves the model, scene and Undo stack alone.

### Isolated transform pose

When the attached Editor advertises `animation_pose_read` and status
reports `animationPose: 1`, the desktop can sample a key on the
currently selected saved rig. The desktop role sends the clip report's
`path`, `guid`, `localId`, `sha256`, `metadataSha256`, `assetRevision`
and `editorEpoch`, the saved `rig` GlobalObjectId and the current object
`revision`. `key` is the zero-based index in the verified timing report.

Unity samples an isolated copy of the transform hierarchy in a private
preview scene. It returns the exact input identities, the scene path and
its two saved hashes, the sampled seconds, and up to 256 joints. Each
joint has a relative `path`, its earlier `parent` index or `-1`,
whether a curve binds to it, and its `position` in the rig parent's
coordinate space and `localPosition` relative to its own parent.
The desktop checks both pairs of hashes and the selected rig again before
displaying the pose. Selection, active scene, dirty state and the Undo
group must survive the read. Animation inspection remains available while an
earlier write receipt is unresolved. There is no batch fallback.

When the attached Editor also advertises `animation_source_clip_pose` and
reports `animationSourceClipPose: true`, the desktop can sample a key from an
imported model clip. Send the same pose arguments plus the exact `dependency`
from the imported timing receipt. Unity resolves the signed local ID against
the current import and rechecks it after sampling. A temporary copy of the
imported clip holds the last pose at the endpoint, even for looping clips.
The reply includes the import dependency, and local pose feedback includes it
in the stored identity. Older bridges still support their existing timing
and standalone pose commands.

Desktop pose feedback is saved locally against the exact clip and scene file
pairs, saved rig identity and key time. Sampling the same pose in a new session
loads that feedback. Saving feedback verifies the source files again and does
not modify the Unity project.

The preview handles only transform curves with unambiguous paths on a
saved non-prefab hierarchy. For humanoid retargeting, object-reference
curves, prefab rigs, skinned rendering, constraints, Animator transitions
and Timeline playback, open the rig in Unity.

`cutscene_build` (Edit Mode) creates under `Cutscene_<name>` (replacing an
earlier build):

* a `PlayableDirector` (play on awake off) with the `TimelineAsset` at
  `timelinePath` (fixed duration) and a `SignalReceiver` — reactions on the old
  receiver are carried over;
* `Cameras/Shot_<id>/Rig` per shot. With **Cinemachine 3** the rig is a
  `CinemachineCamera` (lens FOV, the main camera's clip planes) aiming with
  `CinemachineHardLookAt` (look-at target + `lookHeight`) or following with
  `CinemachineFollow` (tracking, `LockToTargetWithWorldUp`); a `CinemachineTrack`
  bound to the main camera's `CinemachineBrain` (added if missing) holds one
  `CinemachineShot` per shot from `clipStart` to `end`, so overlapping clips
  blend. The `Cameras` group is inactive except during the cutscene (an
  activation track), so the shot cameras never take over gameplay. Without
  Cinemachine 3 the rigs are plain `Camera`s (main camera settings, depth + 1)
  switched by one activation track per shot at the cut times (no blends);
* camera moves as `AnimationClip` sub-assets of the timeline animating
  `Rig` (position, and rotation when no live look-at) — curves on a child, so
  Timeline's root-motion offsets never apply;
* `Animation` tracks per target (`ApplySceneOffsets`), `Dialogue` audio tracks
  (one `Audio/LaneN` source per overlapping lane), a `Signals` track with
  `SignalEmitter`s for `signalsDir/<name>.signal` assets (`trigger` signals get
  an `Animator.SetTrigger(trigger)` reaction when the target has an Animator);
* `Overlay` (Screen Space Overlay canvas, sorting order 500, uGUI images found by
  reflection): letterbox bars (`letterbox` = bar height / screen height) and a
  black `Fade` image whose `CanvasGroup.m_Alpha` follows `fadeKeys`; active only
  during the cutscene.

Subject offsets are converted to world positions **at build time** — rebuild
after moving characters (tracking and live look-at still follow them).

`cutscene_preview` snapshots every transform under bound Animators, the root's
children and the main camera, then for each time sets `director.time`,
`Evaluate()`s, runs `CinemachineBrain.ManualUpdate` (snapping, no damping) and
renders the live camera to `Library/AgentBridge/shots/<request>_NN.png`;
`director.Stop()` and the snapshot restore the scene afterwards. Screen-space
overlay UI is not part of camera renders.


## Enemy AI (`ai_tree_build` / `ai_debug`, 0.8.0)

Trees are authored in `Design/ai/<enemy>.toml` and compiled by the studio (validation:
`studio_core::ai_tree::validate`, tick semantics mirrored in `studio_core::ai_tree::sim`; see
docs/enemy-ai.md). The bridge never parses tree sources itself — it only overwrites the
asset's serialized fields with the compiled JSON. The live debugger is pull-based: the studio
polls `ai_debug watch` (about every 250 ms) with the cursor it got last time; the runtime only
records snapshots for watched agents, so unwatched enemies cost nothing.
## Camera rigs (`camera_rig_*`, 0.9.0)

The studio turns `Design/cameras/<set>.toml` into a **plan** (`studio-core/src/camera_rig.rs`:
kind defaults, fixed-angle offsets from pitch/yaw, components per backend, expanded blend table);
the bridge only executes it. `camera_rig_build` replaces any earlier `CameraRig_<set>` and creates:

* `Rig_<id>` per rig with the cameras kit's `StudioCameraRig` (every resolved value, JsonUtility
  field names = the plan's `settings` keys; `follow` / `lookAt` / `targets` resolved from hierarchy
  paths). Only the start state's rig object is active.
* With Cinemachine 3: a `CinemachineCamera` (priority from the plan, lens FOV / orthographic size)
  plus per kind — third-person/aim `CinemachineThirdPersonFollow` (shoulder offset, arm, side
  0..1 from the studio's −1..1, distance, damping, `AvoidObstacles` set by property name because it
  only exists with the physics module), third-person `orbit` `CinemachineOrbitalFollow` +
  `CinemachineRotationComposer` + `CinemachineInputAxisController`, first-person
  `CinemachineHardLockToTarget` + `CinemachinePanTilt` + input controller, top-down/isometric
  `CinemachineFollow` (world-space offset, fixed rotation), side-scroller
  `CinemachinePositionComposer` (dead zone, hard limits = soft zone, look-ahead; the studio's
  screen position is measured from the bottom-left, Cinemachine's from the centre with +y down)
  and, with bounds, `CinemachineConfiner2D` on a trigger `BoxCollider2D` child, lock-on
  `CinemachineFollow` + `CinemachineRotationComposer` looking at a `CinemachineTargetGroup` child +
  `CinemachineGroupFraming`; noise → `CinemachineBasicMultiChannelPerlin` with the package's
  `Handheld_normal_mild` / `_strong` profiles. The main camera gets a `CinemachineBrain` whose
  default blend and custom blends asset (`Assets/_Project/Cameras/<set>_Blends.asset`, between the
  `Rig_<id>` object names) come from the plan.
* With Cinemachine 2.x (`STUDIO_HAS_CINEMACHINE2`): the same with `CinemachineVirtualCamera` and its
  pipeline components (`Cinemachine3rdPersonFollow`, `CinemachineTransposer`,
  `CinemachineFramingTransposer`, `CinemachineGroupComposer`, `CinemachinePOV`); orbit falls back
  to a shoulder camera.
* Without Cinemachine the rigs compute their pose (`StudioCameraRig.DesiredPose`) and the
  director moves the main camera with the same blend table and per-axis damping.
* `StudioCameraDirector` on the root: `startState`, `cinemachineDriven`, default blend and the
  blend table (rig ids, `*` wildcards), `targetCamera`. `SetState(id)` activates exactly one rig;
  cinematic rigs play `Cutscene_<name>`'s `PlayableDirector` and return to `returnTo` when it stops.
* `shake = "feel"`: the feel kit's `CameraShake` on the main camera (it runs after the brain).


### Worktree recovery

On macOS a partially installed Editor can still have an executable. MAGS checks the app metadata before selecting a Hub installation and verifies the app signature before launch. If the configured bundle is incomplete or fails verification, the bridge looks for the project’s pinned version, preferring the native architecture. It does not fall through to a different Unity version or a command from PATH. An invalid upgrade override stops that upgrade.

If the operating system kills Unity before a log appears, compare the reported PID and time with macOS termination records. Signature rejection calls for a valid installation. Use **Settings → Unity editor path → Save settings** to select the matching executable in Hub. Keep code signing enabled. A license or terms prompt needs the account holder’s decision.

An offline compile or console check can retry once if its batch Editor was killed by signal 9 before writing a reply. On macOS, if the matching Hub Editor and embedded bridge are available, MAGS opens that worktree with one import worker and waits for a fresh, idle heartbeat with the same canonical project path, protocol and Editor version. The Editor stays open for subsequent EditMode and PlayMode calls. A timeout points to the worktree's batch log. If a suitable Editor cannot be opened, the single retry uses reduced batch parallelism.

A stopped Editor can leave a stale heartbeat. MAGS checks for continued activity and a worktree lock before switching back to batch. A response must match the current request and protocol. No killed test or write is replayed. For an unresolved failure, inspect the latest worktree batch log and the operating system's termination report for that process. Never treat an offline compilation as evidence of a passing Editor test.

### Desktop test timeouts

Bridge 0.10.1 records each test run as `waiting-for-start` after dispatch, `running` after Unity's start callback and `waiting-for-editor` after results arrive. Runner setup errors return the failure to the caller even when Unity never delivers a finish callback. Check the phase in the job file or timeout response before investigating packages. A stalled run never starts a second suite automatically. Refresh the embedded bridge in an isolated checkout before testing a new package version.

## Optional live desktop session

Protocol 1 remains the control and recovery path. The opt-in interactive desktop verifies a fresh heartbeat, canonical project, PID, Unity version, advertised commands and the Editor epoch from ping. Its requests use the live mailbox only. An old package without the epoch can still return the read-only scene graph, Console, Play status and a camera still. The desktop never starts a batch Editor to replay a gesture.

The editor_objects command returns a bounded hierarchy snapshot, active scene, dirty state and authoritative selection. Use the supplied object ID, revision and epoch. GlobalObjectId identifies a saved object. A temporary handle expires with its Editor session. Select by ID. Pick additionally requires the snapshot tree revision, owner and a recent preview sequence. Begin, commit and cancel identify a single gesture. The Editor applies and records a committed change on the main thread. A timeout leaves the outcome unknown. Reconcile against a fresh snapshot and Unity Undo before further writes.

### Hierarchy rename

Only enable this command when the attached Editor advertises `objectRename=true`. Older packages still support their existing actions. Let the user rename in Unity when the capability is absent.

For `editor_objects` action `rename`, capture `id`, `scene`, `original`, `expectedEpoch`, `treeRevision` and `revision` together when editing begins. Send the proposed `name` with that snapshot and the current `editorEpoch`. A name must change, be trimmed and contain 1–255 UTF-16 code units without control characters. The selected object must still be loaded, editable, present in the snapshot and on the main stage in Edit Mode. Reject stale drafts and refresh selection. Never retry a submitted rename automatically.

The Unity main thread records one Undo group and any prefab instance modifications, marks the scene dirty and returns updated state. Saving is separate. The command does not rename project files. Those require a GUID-bound asset move review.

### Group component field snapshots

When `compareGroupFields=1`, the attached desktop can compare one exact component type and assembly across two to sixteen selected objects. Send `editor_objects` with `action=editGroupBoolean`, `stage=compare`, the current epoch and object and tree revisions, the selected IDs in snapshot order, `type`, `assembly`, and a zero-based `page`. A reply echoes the scope and contains up to eight visible top-level fields, with values and prefab override flags in the requested object order. The walk is limited to 128 fields. Scalars and supported vectors carry comparison eligibility. Summaries for collections and unsupported values carry no equality claim.

This explicit snapshot reads serialized Unity state on the main thread in Edit Mode. It creates no offer, writes no values, and acquires no Undo group. Refresh requests a fresh snapshot. Custom Inspector controls and collection details can be opened in Unity.

### Reviewed group properties

When `editGroupBoolean=1`, the attached desktop can review `isTrigger` on one matching Box, Sphere or Capsule Collider per selected object or `useGravity` on matching Rigidbodies. Send `action=editGroupBoolean`, `stage=review`, the Editor epoch and object and tree revisions, the selected IDs in snapshot order, the exact component `type`, `field` and proposed Boolean `value`.

The reply contains a short-lived token and the reviewed object, component, slot and current value rows. `stage=apply` echoes the review scope, token and exact rows. `stage=cancel` consumes the token. Selection, component signature and source changes invalidate a review. The Unity main thread revalidates the targets before writing, records one Editor Undo group and returns the updated Editor state. The command is available only to the attached desktop in Edit Mode.

### Material thumbnail diagnostics

A verified `editor_objects` thumbnail for an imported material can include optional `shaderStatus` version 1. The status records the asset revision, shader name, active render pipeline, graphics API, current shader support and cached compiler observations. It shows up to six diagnostics, with errors listed first and only the source filename and line for each. A material can return this status while the thumbnail is pending.

The desktop shows diagnostics only for the matching attached Editor epoch and asset revision. Opening a material preview reads the current compiler report. Use the explicit `shader_check` tool when a reimport or updated check is needed. A preview cannot establish that every variant and platform compiled.

An attached desktop `shader_preview` request supplies `editorEpoch`. Unity verifies the epoch and Edit Mode, renders the PNG under `Library/AgentBridge/shader-previews/`, and may include the same `shaderStatus` report from the shader used in that render. Review identifies that report as an observation at capture time. It verifies both PNG digests again when comparing or refreshing two captures. A bridge that omits `shaderStatus` still supplies the image preview. Managed role calls without `editorEpoch` retain the existing reply shape.

### Project asset organization

The desktop enables move and rename only in a connected, idle Edit Mode session advertising `assetMoves` and `assetReceipt=2` in `editor_objects` status. An updated `assetRevision` triggers a fresh Project index. The following desktop operations use role `studio`, the current `editorEpoch` and the existing main-thread dispatcher. They are unavailable to role tools and batch mode.

Unity 6000.5 or later with the 2D Sprite provider can advertise `assetSpritePivot`. For a whole-image single PNG sprite, `assetPivot` with `stage: "review"` checks the local path, texture SHA-256, Unity asset GUID, metadata digest and pivot editing capability. It returns the loaded pivot, sprite identity, importer revision and proposed normalized coordinates. If the proposal changes the pivot, the reply includes a one-time review token. The origin is bottom left.

`stage: "apply"` consumes that token only for the same asset, importer, proposed pivot and revision. Unity applies the pivot through the Sprite Editor data provider and then verifies the loaded sprite and exact asset identity. Undo and Redo operate on the original Unity importer group. Its matching callback reimports only if the saved metadata, asset identity and restored importer settings still match that recorded edit. Texture bytes, sprite identity and scene content are preserved.

| Action | Request and result |
| --- | --- |
| `assetLocate` | Resolve up to 512 known Unity GUIDs into current paths under Assets. Missing assets have no entry. The desktop verifies each result against the index and the metadata identity before assigning a favorite. |
| `assetPlan` | Supply source, destination, GUID and SHA-256 of the selected file. Unity checks the imported asset and destination and returns a token and a plan that also binds the importer, dependencies, destination folder and session. A successful plan makes no file changes. |
| `assetMove` | After the person reviews the destination, return the unchanged plan and token. The token expires after 90 seconds or when displaced or used. Unity revalidates the plan, calls AssetDatabase.MoveAsset once, and checks the main asset GUID and local file ID. Unity rejects dirty importers and checks the retained metadata against the reviewed SHA-256. The desktop verifies the path, GUID, destination SHA-256, retained metadata and absence of both original files. Older receipt-v2 bridges can omit the returned `importer` digest. The desktop still checks the destination metadata against the approved plan. |

The move is limited to supported files no larger than 16 MiB, an unchanged type and an existing, unoccupied destination under Assets. Linked paths, editing a prefab in isolation, unsaved source edits and active transform gestures prevent a move. Unity can change the serialized name of its native assets on rename. If the resulting hash differs, the bridge compares the imported properties excluding only the main object's expected name. A timeout or unverified result triggers a refresh. Check Unity before issuing any new action. The desktop never retries the move or rewrites the file directly. Use a new reviewed move to return the asset. Transform Undo, Git and merge approval remain independent.

### Verify a local Forge import

After local approval, the desktop can offer **Reimport & check** in idle Edit Mode when `editor_objects` status advertises `assetVerify`. Use a separate explicit request with `action=assetVerify`, the current `editorEpoch`, project-relative `path`, Unity `guid` and file `sha256`. Send the SHA-256 of the local .meta file as `metadata`. Current bridges reject a changed digest before reimport. For a newly committed file the Editor may still lack an AssetDatabase entry. Unity checks the metadata digest, the declared GUID and the absence of another path using that ID before the first import. The action is limited to local GLB, PNG and WAV files in Forge folders under Assets/_Project and to the 16 MiB inspection limit. It rejects dirty importer state and does all Unity work on the Editor thread.

Match the returned epoch, path, GUID and file digest. When the response includes `metadata`, verify it against the resulting .meta bytes. Require `usable=true` and the corresponding measurements. A GameObject returns `meshes`, a Texture2D returns `width` and `height`, and an AudioClip returns `samples`, `rate` and `channels`. Current bridges also report `uniqueMeshes`, `importedVertices` and `importedTriangles` for models. These geometry totals count each distinct imported mesh once and include triangles from triangle submeshes. Texture replies can include `mipLevels` and `graphicsFormat`. Older replies supply the basic measurements. A missing model importer can return DefaultAsset. Preserve the local receipt and label Unity verification unavailable or unsuccessful if identity or type cannot be confirmed. Never automatically retry an uncertain write.

Forge can retain a successful measurement in its checkout-local history when the response supplies a verified metadata digest. It reopens as a previous Unity measurement only while the approved asset, branch and metadata bytes match. A replacement or a changed importer keeps the approval receipt and requires a new explicit check for current measurements. Older replies without the digest remain available for the live check.

If a PNG loaded as a Cubemap, the response can include `fixSprite` with the current importer metadata digest. Only an explicit **Set 2D sprite** action sends this value back. Unity checks it again, switches the texture to a single 2D sprite and saves the importer settings. Review the resulting local metadata change separately. This action never commits, approves an agent task or launches an Editor.

### Install clips from an approved sprite sheet

Protocol 1 accepts the desktop command `sprite_sheet_install_reviewed` in an attached Editor in Edit Mode. The desktop verifies both files against a local Forge approval on its current branch. The request includes the asset-relative `sheet` and `manifest` paths, `sheetSha256`, `manifestSha256`, and the optional `controller` choice. The files must form one paired Forge output and the attached Editor must have the 2D Sprite package.

The separately advertised `sprite_sheet_install_role_reviewed` uses the same fields for a Tier 2 sheet from the 2D/UI or Animation & Rigging role. Before each request the desktop verifies the selected approval revision, checks that its import commit is reachable from the open project branch in the same Git repository, and matches the committed and working files to the recorded pair. Unity limits this command to paired role sheets under `Assets/_Project/Art/Sprites/` and `Assets/_Project/Art/Animations/`, with Forge sheets using their own command. The Review panel retains the sheet preview if the role commit is still awaiting integration or the attached bridge lacks this command.

`op: "review"` returns the sprite count, exact clip paths, frame steps, rates and optional controller path without writing assets. It returns a token bound to the Editor epoch, file digests, importer metadata and controller choice. `op: "apply"` supplies that token as `expected` and requires the same inputs and unused output paths. Apply uses a 2D texture importer, preserves the sprite IDs of unchanged names when available, and creates the reviewed clips through Unity. The reviewed clip duration matches the manifest steps at their frame rate. An uncertain write follows the usual desktop receipt barrier. The legacy `spritesheet_import` and `sprite_animation` calls retain their original behavior.

### Inspect a Forge replacement

When status advertises `assetUsage=1`, **Used by → Check in Unity** sends a read-only `editor_objects` request as Studio in idle Edit Mode. Send `action=assetUsage`, `editorEpoch` and the approved destination's `path`, `guid` and `sha256`. Keep sending that identity with the one-use `cursor` returned by each incomplete page. There is one scan per Editor. A new scan supersedes it. A cursor expires after 12 seconds. A different project revision, identity or epoch invalidates the observation.

Unity visits up to 32,000 paths under Assets, yields after 128 entries or approximately 6 ms between entries and returns up to 128 direct matches. Initial enumeration and a single import query can take longer. Match the epoch, identity and `revision` throughout. Require advancing `visited`, `done=true` and consistent `checked`, `skipped`, `count`, `limited` and `files` before displaying results. Show partial coverage explicitly. The list describes saved import dependencies. It cannot establish runtime resolution, unsaved references or visual equivalence.

**Files** is available without this capability. It reads saved text for GUID candidates within fixed file, traversal and byte limits. Neither scan grants approval, triggers an import or launches Unity. Refresh results after an edit.

### Viewport transport

On a supported local Unix host, viewport_open negotiates a separate private Unix domain socket. The one-time name comes from the random owner ID. The desktop binds inside a mode 0700 directory, accepts one peer, verifies its 32 ASCII owner bytes and removes the endpoint. Never log that owner. viewport_close is scoped to the session. The Editor holds at most two readbacks and three reusable byte buffers. Unity objects, render requests, capture and device updates run on the main thread. The writer only exchanges packets and bytes.

Wire 2 frames have seven little-endian 64-bit fields followed by a BGRA8 payload. The fields are sequence, UTC capture milliseconds, cumulative producer drops, width, height, payload length and source (0 camera, 1 Game). Sequence numbers increase across both sources. Reject unknown dimensions, sources and out-of-order frames before display. A final Game frame may include screen-space UI. A camera preview does not imply a complete Game view. Use Still, Retry or Open in Unity if the stream is unavailable.

The default is 1280 × 720 with exactly 3,686,400 bytes. A viewer may opt into 960 × 540 by sending `"previewSize":"960x540"` in `viewport_open`. That request accepts either 960 × 540 with 2,073,600 bytes or a legacy 1280 × 720 reply. Both surfaces must then keep the negotiated dimensions and exact payload length for the entire connection. The receiver validates them before allocating. Camera picking and projections use normalized coordinates. The shared pool retains its fixed maximum buffer size across reconnects. Only the current frame length is sent.

| Desktop control bit | Effect |
|---|---|
| 0 through 3 | W, A, S and D while input is captured |
| 5 | Reduced camera cadence and no Game capture. Only valid with idleThrottle in the handshake |
| 6 | Request Game alongside Scene |
| 7 | Explicit keyboard capture. Requires Game and an available input backend |

A fresh Game paint is required to renew keyboard capture. After 450 ms without a fresh Game frame the desktop clears direction and capture bits. The Editor separately removes the virtual device on release, pause, expired control packets and disposal. A resumed view requires a new click to capture input. The desktop requests reduced cadence after 1.2 seconds without a viewport paint. This is a power and safety fallback. It is separate from the measured foreground presentation target.

### Camera timing and controls

On macOS an Edit Mode viewer can schedule work on Unity's main run loop while another application has focus. The session holds a user-initiated activity that allows idle sleep. Its timer runs in default mode, checks thread identity, avoids nested rendering, and polls only the two owned readbacks. During active camera navigation the timer polls each readback on the main thread. MAGS requests a player loop update at most every 50 ms on this path. Play, idle and the normal Editor fallback keep Unity’s native scheduling. A pending readback at shutdown or clock failure requests another update. Unity's editor update remains responsible for writes and cleanup. Idle, Play transitions, assembly reload and disposal stop the timer. Set `MAGS_DISABLE_PREVIEW_CLOCK=1` in the Editor process to use the original update loop. No system or Editor preference changes are needed.

The desktop can request `cameraNavigation: 1` when opening the viewport. Only a reply containing both `wire: 3` and `cameraNavigation: 1` enables extended controls. A wire 2 peer keeps the seven-field frame header and ordinary one-byte control packets. Play Mode uses wire 2. Wire 3 inserts an eighth little-endian u64 after source, containing the most recent camera event timestamp applied before rendering, or zero. Payload length and BGRA order are unchanged.

A wire 3 camera event replaces a neutral control byte with a fixed 16-byte message. The origin is the displayed image after removing the letterbox. A new stream starts with a fresh camera and never replays a previous stream's input.

| Offset | Encoding | Meaning |
|---|---|---|
| 0 | u8 | 16, reserved for navigation |
| 1 | u8 | 1 orbit, 2 pan, 3 zoom, 4 reset, 5 look |
| 2, 4 | i16 LE | Horizontal and vertical deltas. A full image span equals 16,384 units. |
| 6 | u64 LE | UTC milliseconds of the last coalesced event |
| 14 | u8 | Look only. Bits 0–5 represent W, A, S, D, Q and E. Bit 6 boosts movement. |
| 15 | u8 | Fly speed in units of 0.04 metres per second, clamped to 10–240 |

The socket worker validates and coalesces motion. The main thread rejects stale timestamps, motion predating a Frame operation, and input during Play. Each look packet moves the hidden camera for at most 50 ms. Input silence produces no further movement. Picking rejects frames rendered before the latest camera change. A camera receipt carries no authority to modify objects, change selection or add an Undo entry.

### Optional interactive Scene transport

Protocol 1 remains the identity, heartbeat and command path. The attached desktop requests camera navigation only in Edit Mode. An older package may answer with wire 2 and a 56-byte header. For wire 3 the producer appends the most recently applied input timestamp in milliseconds as little-endian u64. If both sides request and return `selectionAxes: 1`, another 76 bytes follow. They hold the selection revision as u64, then 17 little-endian f32 values for the top-down pivot, three parent-space position derivatives (horizontal, vertical, depth) and three projected local-axis pairs. Zero revision suppresses the overlay. The picture and projection are captured together. The desktop hides handles for invalid projections, stale frames, different revisions, Game and incompatible bridges. Frame dimensions remain fixed at 1280 × 720 BGRA8.

Control byte 16 identifies an expiring camera delta. Byte 17 requires a negotiated `transformPreview: 1` and carries a 32-byte ASCII gesture token, u64 revision, u64 input timestamp in milliseconds, one-byte field and axis, then an f32 absolute proposed value. Fields 1, 2 and 3 represent local position, Euler rotation and scale. Axes are zero-based. Only the latest sample is retained. Invalid, expired, wrong-owner and stale samples cannot write to a Transform. Live samples renew the otherwise 12-second gesture lease. A disconnect discards render copies. A fresh session cannot continue the old drag.

The main thread validates the active selection and uses hidden renderer copies only for the preview request. It restores source visibility in a finally block. This represents supported mesh geometry. Skinned renderers, LOD groups, static batches, empty or excessively large selections and unsupported configurations fall back to updating on release. Lighting, animation and component simulation are outside the mesh proposal. A revision-checked commit records the real change once through Unity Undo. Cancel discards the proposal. The normal mailbox retains all writes. On macOS the preview timer can process one status read or a matching preview owner's begin request through the existing claim, deadline, epoch and dispatch checks when it is the only request waiting.

### Projected mesh snap edits

`editor_objects` advertises `snapEdit: 1` with a compatible Scene camera and handle protocol. The desktop must explicitly negotiate this mode. `begin` carries `snapEdit: 1`, `tool: 1`, the saved object ID and scene, Editor epoch, owner, camera session, object and tree revisions, handle projection and axis. Keep the returned gesture and `snapAfterSequence` watermark. A legacy `snapProbe: 1` begin still authorizes read-only queries and cancellation.

Use `snapQuery` with `kind: "sourceVertex"` on a newer delivered frame. Carry the original scope, gesture, normalized Scene coordinates and the frame's `sequence`, `capturedMs`, `issuedMs` and camera `ack`. On explicit release, `snapCommit` carries the same fields from a fresh release frame, `kind: "surface"` or `"targetVertex"`, and `planMove: 1`. Unity derives both hits and the constrained position. The request contains no target position or transform value. A changed stage, selection, scene, mesh, projection, socket, revision, expired request, miss or off-axis target prevents the write.

A writable lease can review a destination through `snapQuery` and `planMove: 1`. The review reports a candidate local pose and retains the verified source for the separate release. For a surface, Unity uses the chosen visible face to solve contact on the active axis and verifies visibility again at the contact. The candidate includes the normalized `contact` used for the desktop marker. Vertex release still requires the exact matching vertex on the active axis.

When the active camera state also advertises `snapFreeVertex: 1`, the writable begin may include `snapFree: 1` with `axis: 0` as its scope field. Require `snapFree: 1` in the begin receipt and in every sample on this lease. Only source and target vertices are accepted. Unity converts their world displacement into the captured parent space and verifies the representable result on all three axes. A free candidate reports `freeVertex: true` and a local `position` on success. The desktop rejects scalar or surface receipts on a free lease. A missing capability or explicit acknowledgment abandons the gesture.

The release consumes the gesture and applies exactly one supported Move through Unity Undo. A successful reply includes `snappedSequence` and an advanced revision for that same object and camera session. A duplicate release cannot apply again. After an uncertain acknowledgement, read the selected object's actual position before any further write. These operations require an attached desktop request. The read-only probe cannot authorize a write through either commit route.

### Reviewed Balance tables

The attached desktop can use `data_table_reviewed` when it is advertised by `ping`. Requests include the current `editorEpoch`, the ScriptableObject `type`, the draft `csv`, and a `baseline` SHA-256 of the exact UTF-8 CSV returned by a prior inline `data_table` export. The command accepts drafts up to 4 MiB and reviews up to 500 changed cells. Unity verifies the current export, column order, row identity and value types on the main thread.

- `op: "validate"` returns the proposed changes and field errors. If the draft has changes and passes validation, the response includes a `review` digest. Validation leaves Unity's Undo group and files alone.
- `op: "apply"` requires the exact draft and digest. Unity recomputes the baseline and review before applying the changes in one Editor Undo group, then returns a normalized table in `csv`. The changed Unity assets are dirty for the user to save in the Editor. The desktop preserves the existing project CSV. An uncertain acknowledgement uses the desktop receipt barrier.

The unflagged Balance sheet and existing role tools retain the `data_table` interface. Older bridges can validate a temporary project-local draft from the new dock.
