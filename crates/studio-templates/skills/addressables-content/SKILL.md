---
name: addressables-content
description: MUST use when the [capabilities.addressables] capability is on and a task loads or unloads content at runtime — levels, enemies, VFX, audio banks, UI screens — through Unity Addressables (com.unity.addressables; 6000.x bundles 4.2.0, 2022.3 uses 1.2x): groups, addresses and labels, LoadAssetAsync/InstantiateAsync with strict Release, scene loading, download size, and building content with the player. Never add new Resources/ folders or direct references to big optional content while it is on. Not for tiny always-loaded assets.
---

# Addressables

Runtime: `using UnityEngine.AddressableAssets; using UnityEngine.ResourceManagement.AsyncOperations;`
— asmdef **`Unity.Addressables`** (+ `Unity.ResourceManager` for the handle types). Editor API:
`UnityEditor.AddressableAssets` / `UnityEditor.AddressableAssets.Settings` (asmdef
`Unity.Addressables.Editor`, editor code only under `Assets/_Project/Scripts/Editor/`).

Settings live in `Assets/AddressableAssetsData/` (`AddressableAssetSettings.asset`, group assets).
Change them **only through editor API calls** (`unity_live_eval` or an editor script), never by editing
YAML. If your post-turn sweep reverts files under `Assets/AddressableAssetsData/`, report it: that
folder must be allowed for your role in this project.

## Runtime rules

1. **Every load has exactly one release.**
   ```csharp
   AsyncOperationHandle<GameObject> h = Addressables.LoadAssetAsync<GameObject>("enemies/slime");
   GameObject prefab = await h.Task;                       // or await h (UniTask), or h.Completed += …
   if (h.Status != AsyncOperationStatus.Succeeded) { /* log + bail */ }
   // … use prefab …
   Addressables.Release(h);                                // when the owner is destroyed / level unloads
   ```
2. **Instances:** `Addressables.InstantiateAsync(key, parent)` or
   `InstantiateAsync(key, position, rotation, parent)` → free with `Addressables.ReleaseInstance(go)`
   (not `Destroy`). For many spawns, load the prefab once and pool `Object.Instantiate` copies; release
   the prefab handle when the pool dies.
3. **By label:** `Addressables.LoadAssetsAsync<AudioClip>("sfx-ui", clip => {…})` loads everything
   tagged `sfx-ui`; release the returned handle once.
4. **Scenes:** `Addressables.LoadSceneAsync(key, LoadSceneMode.Additive)` → keep the
   `AsyncOperationHandle<SceneInstance>`; unload with `Addressables.UnloadSceneAsync(handle)`.
5. **Remote/DLC:** check `Addressables.GetDownloadSizeAsync(key)` before downloading; show progress.
6. Keys are **addresses** (strings) or `AssetReference` fields (`[SerializeField] AssetReference enemy;`
   → `enemy.LoadAssetAsync<GameObject>()` / `enemy.ReleaseAsset()`), wired with
   `unity_prefab_wire set_field`. Prefer `AssetReference`/typed references in serialized data and string
   addresses only in data tables.
7. Initialization is implicit on first use; call `Addressables.InitializeAsync()` explicitly only to
   control when the catalog loads (e.g. behind a loading screen).

Owner pattern: the system that loads (level loader, spawner) keeps the handles in a list and releases them
all in one place (`OnDestroy` / level exit). Pair with the `unitask-async` skill for cancellation.

## Editor setup (via `unity_live_eval` or an editor script)

```csharp
using UnityEditor; using UnityEditor.AddressableAssets; using UnityEditor.AddressableAssets.Settings;
var settings = AddressableAssetSettingsDefaultObject.Settings;          // null until Addressables is initialised in the project
var group = settings.FindGroup("Enemies") ?? settings.CreateGroup("Enemies", false, false, true, null,
                typeof(UnityEditor.AddressableAssets.Settings.GroupSchemas.BundledAssetGroupSchema),
                typeof(UnityEditor.AddressableAssets.Settings.GroupSchemas.ContentUpdateGroupSchema));
string guid = AssetDatabase.AssetPathToGUID("Assets/_Project/Prefabs/Enemies/Slime.prefab");
AddressableAssetEntry e = settings.CreateOrMoveEntry(guid, group);
e.SetAddress("enemies/slime");
settings.AddLabel("enemies");
e.SetLabel("enemies", true);
settings.BuildAddressablesWithPlayerBuild = AddressableAssetSettings.PlayerBuildOption.BuildWithPlayer;
AssetDatabase.SaveAssets();
```
- Addresses: lowercase `category/name`; one group per content area (Levels, Enemies, VFX, Audio, UI).
- With `BuildWithPlayer`, the studio's player build (`build_player`) also builds content. Otherwise build
  explicitly: `AddressableAssetSettings.BuildPlayerContent(out AddressablesPlayerBuildResult r)` and check
  `r.Error` is empty; `AddressableAssetSettings.CleanPlayerContent()` before a clean rebuild.
- Don't move assets that are also referenced directly from scenes into Addressables without removing
  the direct reference (it duplicates them in the build).

## Verify

1. `unity_compile` → 0 errors (asmdefs reference `Unity.Addressables` / `Unity.ResourceManager`).
2. Play-mode test: load → instantiate → release; afterwards no handles leak (the Addressables Event
   Viewer is optional; at minimum assert `h.IsValid() == false` after `Release`).
3. A Windows dev build via the studio succeeds with content built (`BuildWithPlayer`) and the game loads
   the addressable level/prefab at runtime (`unity_console` clean).
