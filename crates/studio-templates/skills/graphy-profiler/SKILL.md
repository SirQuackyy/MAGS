---
name: graphy-profiler
description: MUST use when the [capabilities.graphy] capability is on and a QA task needs an on-screen FPS/RAM/audio overlay or in-test frame-rate readings — Graphy (com.tayx.graphy 4.0.0): adding the [Graphy] prefab to test scenes, presets, reading GraphyManager.CurrentFPS/AverageFPS/OnePercentFPS and AllocatedRam in play-mode tests, and screenshots with the overlay. Numbers that gate a merge still come from unity_profiler_gate. Not for shipping builds' UI or performance fixes themselves.
---

# Graphy overlay for QA (com.tayx.graphy 4.0.0)

Namespace `Tayx.Graphy`, asmdef **`Tayx.Graphy`** (auto-referenced). Prefab:
`Packages/com.tayx.graphy/Prefab/[Graphy].prefab` (VR variant: `[Graphy] VR.prefab`). It uses uGUI and
picks the Input System automatically when installed (`GRAPHY_NEW_INPUT`).

Graphy is a **diagnostic overlay**: it helps you see spikes in screenshots and read FPS inside a test.
Pass/fail on performance is decided by `unity_profiler_gate` (5 s capture, p95 frame time,
GC, draw calls) — never by Graphy numbers alone.

## Put it in a test scene (QA owns `Assets/_Project/Tests/**` only)

- Prefer creating the overlay from test code so no shipped scene changes:
  ```csharp
  #if UNITY_EDITOR
  var prefab = UnityEditor.AssetDatabase.LoadAssetAtPath<GameObject>("Packages/com.tayx.graphy/Prefab/[Graphy].prefab");
  var graphy = Object.Instantiate(prefab);
  #endif
  ```
  (Play-mode tests run in the Editor here, so `AssetDatabase` is available behind `#if UNITY_EDITOR`.)
- Or, for a dedicated perf scene under `Assets/_Project/Tests/`, add it with
  `unity_prefab_wire { assetPath: "<test scene>.unity", op: "create_child", name: "[Graphy]",
  prefab: "Packages/com.tayx.graphy/Prefab/[Graphy].prefab" }`. Never add it to gameplay scenes.

## Read numbers in a test

```csharp
using Tayx.Graphy;
var g = GraphyManager.Instance;                 // G_Singleton<GraphyManager>
g.SetPreset(GraphyManager.ModulePreset.FPS_FULL_RAM_FULL);
yield return new WaitForSecondsRealtime(5f);    // let the averages settle
Debug.Log($"fps cur={g.CurrentFPS:F1} avg={g.AverageFPS:F1} 1%={g.OnePercentFPS:F1} 0.1%={g.Zero1PercentFps:F1} " +
          $"ram alloc={g.AllocatedRam:F0}MB reserved={g.ReservedRam:F0}MB mono={g.MonoRam:F0}MB");
```

Other `GraphyManager` controls: `Enable()`, `Disable()`, `ToggleActive()`, `ToggleModes()`,
`SetModulePosition(ModuleType, ModulePosition)`, `SetModuleMode(ModuleType, ModuleState)`, `KeepAlive`
(survives scene loads by default). Presets (`ModulePreset`): `FPS_BASIC`, `FPS_TEXT`, `FPS_FULL`,
`FPS_TEXT_RAM_TEXT`, `FPS_FULL_RAM_TEXT`, `FPS_FULL_RAM_FULL`, `…_AUDIO_TEXT`, `…_AUDIO_FULL`,
`FPS_FULL_RAM_FULL_AUDIO_FULL_ADVANCED_FULL`, `FPS_BASIC_ADVANCED_FULL`.

Assert only loose sanity bounds from Graphy (e.g. `AverageFPS > 20` in a smoke test); put real budgets
in `unity_profiler_gate`.

## Screenshots with the overlay

`unity_play_mode` (enter) → wait → `unity_screenshot` captures the Game view with the overlay so the
review shows FPS/RAM at the moment of a spike. Include the screenshot path in your QA report
(`Docs/QA/**`).

## Verify

1. `unity_compile` → 0 errors (test asmdef references `Tayx.Graphy` if you use the API).
2. `unity_run_tests` (PlayMode) passes; console shows the Graphy log line.
3. `unity_profiler_gate` result attached for the same scene.
