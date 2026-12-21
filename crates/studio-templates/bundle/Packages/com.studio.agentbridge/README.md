# MAGS Agent Bridge (`com.studio.agentbridge`)

Editor-only Unity package that lets **MAGS — Multi Agent Game Studio** (and its
`gamedev-studio-mcp` tools) inspect and change a Unity project
*deterministically* — through `SerializedObject`, `PrefabUtility`, the Test
Runner API and the Profiler — instead of editing `.unity`/`.prefab` YAML as
text.

The bridge talks to the studio through a **file mailbox** in
`Library/AgentBridge/`. It opens **no socket, pipe or HTTP listener**; only
processes that can already write to the project folder can reach it. The full
wire contract is in `docs/agentbridge-protocol.md` of the studio repository.

## Requirements

* Unity 2022.3 LTS or Unity 6 (6000.x).
* `com.unity.nuget.newtonsoft-json` and `com.unity.test-framework`
  (pulled in automatically as dependencies).
* Optional: `com.unity.inputsystem` ≥ 1.1 for `input_replay` / `input_record` (and the input
  part of `setup_project`); `com.unity.localization` for `localization_sync` / `localization_tables`;
  `com.unity.render-pipelines.universal` ≥ 12 for the URP part of `setup_project`. The bridge compiles without
  them (`versionDefines` in the asmdef) and reports the command as unavailable.

## Installation

"Initialize Game Project" in the studio copies this folder to
`Packages/com.studio.agentbridge/` (an *embedded* package — no manifest entry
needed). To install by hand, copy the folder there, or reference it from
`Packages/manifest.json`:

```json
"com.studio.agentbridge": "file:../path/to/com.studio.agentbridge"
```

Open **Window > Studio > Agent Bridge** to see the heartbeat, queued requests,
active jobs and recent commands.

### Latency tip

The bridge polls the inbox from `EditorApplication.update`. When the Editor is
in the background Unity throttles that loop; set **Edit > Preferences >
General > Interaction Mode = No Throttling** for millisecond round trips.

## Commands

| command | kind | what it does |
|---|---|---|
| `ping` | sync | Unity version, project path, play state, command list |
| `scene_graph` | sync | hierarchy of a scene / prefab / all loaded scenes, components, optional serialized fields |
| `prefab_wire` | sync | `set_field`, `add_component`, `remove_component`, `create_child`, `create_prefab` |
| `eval` | sync | run a C# snippet in the Editor, return its value |
| `asset_refresh` | sync | re-import paths or refresh the AssetDatabase |
| `import_staged` | sync | move a reviewed item from `_Staging/` into `Assets/` and import it |
| `localization_sync` | sync | add/update string-table entries from a `Key,English(en)` CSV |
| `run_tests` | async | Unity Test Framework EditMode / PlayMode run |
| `input_replay` | async | enter play mode, replay a JSON input recording, sample a probe's motion |
| `input_record` | sync | record a playtest (input, console errors, screenshots) into `Tests/Replays/<name>/` |
| `localization_tables` | sync | export every string table (all locales) as JSON / import translations |
| `profiler_capture` | async | enter play mode, record frame time / draw calls / SetPass / GC alloc / triangles |
| `build_player` | async | player build for `windows64`, `macos`, `linux64`, `android` (.apk/.aab, optional keystore), `ios` (Xcode project, Mac only) or `webgl` (static-server friendly compression); Development by default |
| `compile` | async | refresh + recompile; structured compiler errors/warnings |
| `console` | sync | recent console entries (ring of 2000, survives reloads) |
| `screenshot` | sync/async | Game view (play mode), a camera, or the Scene view to PNG. For a batch capture pass `scenePath` under `Assets/` and optionally `cameraPath` from the root. A live Editor must already have that one saved scene open in Edit Mode. |
| `play_mode` | sync/async | enter / exit / pause / resume / step / status |
| `tweak_list` | sync | every `[Tweakable]` field (runtime attribute in `Studio.AgentBridge.Runtime`) with value, range and target key — live objects in Play Mode |
| `tweak_set` | sync | set tweakable fields (clamped/snapped); live in Play Mode, Undo in Edit Mode |
| `tweak_pending` / `tweak_persist` | sync | play-mode changes captured when play stops; keep (write + save) or discard them by id — never persisted silently |
| `feel_apply` | sync | add the feel starter kit (shake, hit-stop, squash, flash, particles) to a prefab/scene object and wire its events |
| `create_asset` | sync | ScriptableObject `.asset` with fields |
| `create_material` | sync | URP / HDRP / Standard material with colors, PBR values, textures |
| `import_settings` | sync | importer presets for sprites, textures, models, animations, audio |
| `create_animator` | sync | AnimatorController with states, parameters, transitions, 1D blend tree |
| `setup_project` | sync | URP asset, input handling, player names, folders, Main scene |
| `package_add` | async | install a package (survives the resulting domain reload) |

Async commands survive the domain reload that entering play mode performs:
their state is persisted to `Library/AgentBridge/jobs/<id>.json` and resumed
from an `[InitializeOnLoad]` constructor.

Requests wait in the inbox (until their timeout) while the Editor is
compiling, importing, in play mode (unless the command allows it), or running
another exclusive job.

## Adding your own command

Any static method in any Editor assembly can become a command:

```csharp
using Newtonsoft.Json.Linq;
using Studio.AgentBridge;

static class MyCommands
{
    [CliCommand("count_enemies", AllowWhilePlaying = true, Description = "Counts Enemy components")]
    public static object CountEnemies(JObject args)
    {
        string tag = CliArgs.Str(args, "tag", "Enemy");
        return new JObject { ["count"] = UnityEngine.GameObject.FindGameObjectsWithTag(tag).Length };
    }
}
```

Throw `CliException` for clean, user-facing errors. For long-running work
return `CliAsync.Start<MyJob>(state)` where `MyJob : ICliJob` keeps all its
state in `job.State` and calls `job.Save()` before anything that can reload the
domain.

## `eval` compilers

`eval` tries, in order:

1. **Roslyn scripting** (fast, in-process, a trailing expression is the
   result). Install the netstandard2.0 builds of
   `Microsoft.CodeAnalysis.CSharp.Scripting` and its dependencies
   (`Microsoft.CodeAnalysis`, `Microsoft.CodeAnalysis.CSharp`,
   `Microsoft.CodeAnalysis.Scripting`, and any of `System.Collections.Immutable`,
   `System.Reflection.Metadata`, `System.Runtime.CompilerServices.Unsafe`,
   `System.Memory`, `System.Buffers`, `System.Text.Encoding.CodePages`,
   `System.Threading.Tasks.Extensions`, `System.Numerics.Vectors` that the
   project does not already contain) into `Assets/Plugins/Editor/Roslyn/`, with
   the plugin importer limited to the **Editor** platform (NuGetForUnity works
   too). Only add assemblies that are missing; duplicates cause compile errors.
2. **The compiler bundled with the Editor**. Unity 6.5 on macOS supplies
   `Resources/Scripting/DotNetSdk/dotnet` and
   `DotNetSdk/sdk/<version>/Roslyn/bincore/csc.dll`. Other layouts include
   `Data/DotNetSdkRoslyn/csc.dll`
   run by `Data/NetCoreRuntime/dotnet`, or older `Tools/Roslyn/csc.exe` /
   `MonoBleedingEdge` `csc.exe`. The snippet is wrapped in a static method,
   compiled to `Library/AgentBridge/eval/<id>.dll` (~1–3 s), and loaded
   without a domain reload. Loaded eval assemblies stay in memory until the
   next domain reload.

The `compiler` field of the result says which path ran. Default `using`s:
`System`, `System.Linq`, `System.Collections.Generic`, `UnityEngine`,
`UnityEditor`, `UnityEngine.SceneManagement`, `UnityEditor.SceneManagement`
(write `UnityEngine.Object` explicitly — `Object` is ambiguous). Snippets run on
the main thread; do not `await` inside them.

## Notes and limitations

* `input_replay` and `profiler_capture` use
  `EditorSceneManager.playModeStartScene`, so your open scenes (even unsaved)
  are untouched; the previous start scene is restored afterwards.
* `input_replay` temporarily sets the Input System to deliver input when the
  Game view is unfocused and restores the previous settings when done.
  Samples are taken once per Editor update (≈ once per player frame).
* PlayMode `run_tests` refuses to start while open scenes are dirty (the Test
  Runner would block on a save dialog) unless `saveDirtyScenes: true`.
  When the test framework exposes its active-run check, the bridge waits for
  cleanup to finish before returning results or runner errors.
* Batch mode: `Unity.exe -batchmode -projectPath <p> -executeMethod
  Studio.AgentBridge.BatchEntry.Run -agentbridgeRequest <req.json>
  -agentbridgeResponse <resp.json> -logFile <log>` (no `-quit`). Exit code 0 =
  ok, 1 = command failed, 2 = usage error. In batch mode the request timeout
  counts from Editor start-up rather than `createdUtcMs`.
* The heartbeat goes stale during long domain reloads, imports and builds;
  callers should not assume the Editor has closed until its process is gone.
  `heartbeat.json` carries `bridgeVersion` so the studio can offer an update.
* `create_material` picks property names with `Material.HasProperty`
  (`_BaseMap`/`_BaseColor` for URP, `_BaseColorMap`/`_NormalMap`/`_MaskMap` for
  HDRP, `_MainTex`/`_Color` for Standard). HDRP materials may need one
  Inspector visit for HDRP to re-validate keywords.
* `setup_project` never discards open scene edits: it refuses when a dirty
  Untitled scene is open, and creates `Main.unity` additively otherwise.
