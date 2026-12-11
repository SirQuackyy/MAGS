---
name: effekseer-unity
description: MUST use when wiring Effekseer particle effects (.efkefc/.efk) into Unity gameplay — spawning hit, slash, projectile, explosion, buff or aura VFX from C#, attaching emitters, pooling, timing to animation events and cleanup — with EffekseerForUnity (org.effekseer.effekseerforunity 1.80.8). Authoring the effect itself belongs to the effekseer-vfx skill (and vfx-review for scoring); this skill is the Unity side only. Not for Unity VFX Graph, Shuriken ParticleSystem or pixel-art sprite sheets.
---

# Effekseer in Unity

Runtime package: `org.effekseer.effekseerforunity` 1.80.8 (git
`https://github.com/effekseer/EffekseerForUnity_Release.git?path=Assets/Effekseer#1808`).
Namespace `Effekseer`, runtime asmdef **`Effekseer`** (URP pass: `Effekseer.URP`). Add
`"Effekseer"` to the `references` of the asmdef that plays effects.

Authoring loop (brief → recipe → EffekseerCore build → review) is the **effekseer-vfx** skill;
an independent score comes from **vfx-review**. Do not re-author effects here.

## Getting an effect into the project

- Import is automatic: Effekseer's `AssetPostprocessor` turns `X.efkefc` / `X.efkproj` /
  `X.efk` into an `EffekseerEffectAsset` saved as `X.asset` next to it, plus textures,
  models (`.efkmodel`), materials (`.efkmat`) and curves it references (paths are relative to
  the effect file, so keep the folder structure the effect was built with).
- Effects are reviewed assets: they arrive through Tier-2 (Accept & Import) into
  `Assets/_Project/…`. You reference the imported `.asset`; you never write `.asset` YAML.
- Wire references with `unity_prefab_wire set_field` (`assetRef: {path: ".../Fireball.asset"}`)
  on a serialized `EffekseerEffectAsset` field, or `unity_create_asset` for a ScriptableObject
  "VFX library" that maps ids → `EffekseerEffectAsset`.

## Playing effects (C#)

Fire-and-forget at a point (no GameObject):

```csharp
using Effekseer;
[SerializeField] EffekseerEffectAsset hitFx;
EffekseerHandle h = EffekseerSystem.PlayEffect(hitFx, hitPoint);
h.SetRotation(Quaternion.LookRotation(hitNormal));
h.SetScale(Vector3.one * 0.5f);
```

Attached to an object (follows its transform; one emitter can own several handles):

```csharp
var emitter = GetComponent<EffekseerEmitter>();   // effectAsset, playOnStart, isLooping
EffekseerHandle h = emitter.Play();               // or emitter.Play(otherAsset)
emitter.Stop();          // let particles finish
emitter.StopImmediate(); // remove now
```

Useful members (all verified in 1.80.8 sources):
- `EffekseerHandle`: `exists`, `Stop()`, `StopRoot()`, `SetLocation`, `SetRotation`,
  `SetScale`, `SetAllColor`, `SetTargetLocation` (homing/beam end points),
  `SetDynamicInput(i, value)` / `GetDynamicInput(i)` (4 inputs), `SendTrigger(i)`, `paused`,
  `shown`, `speed`, `layer`, `instanceCount`.
- `EffekseerEmitter`: `effectAsset`, `playOnStart`, `isLooping`, `TimingOfUpdate`
  (`Update`/`FixedUpdate`), `EmitterScale` (`Local`/`Global`), `TimeScale`, `exists`,
  `paused`, `speed`, `SetTargetLocation`, `SetDynamicInput*`, `SendTrigger`.
- `EffekseerSystem`: `PlayEffect(asset, Vector3)`, `PlayEffect(asset, EffekseerPlayEffectParameters)`,
  `StopAllEffects()`, `SetPausedToAllEffects(bool)`, `restInstanceCount`, `IsValid`.

Rules:
- Check `handle.exists` before touching a stored handle; handles go stale when the effect ends.
- Looping effects (auras, buffs): keep the handle, `Stop()` on end/disable, never leak.
- Pause with the game: `EffekseerSystem.SetPausedToAllEffects(true)` in the pause menu, or
  `TimeScale` on emitters; hit-stop = set `handle.speed = 0` for the freeze, then restore.
- Budget: watch `EffekseerSystem.restInstanceCount` in stress tests; cap concurrent spawns per
  type (simple counters or a pool of emitters) instead of spawning per bullet.
- Time effects to gameplay with animation events / the attack's hit frame, not `Invoke` delays.

## Rendering setup (once per project)

- **URP:** the URP renderer asset needs the `EffekseerURPRenderPassFeature` renderer feature
  (`Effekseer.URP` assembly). If effects are invisible in URP, this is missing — report it; adding
  a renderer feature edits a renderer `.asset`, so do it through the bridge (`unity_live_eval`)
  in a task that owns project settings, not by hand-editing YAML.
- Built-in/HDRP: see the package's `External/` folders; HDRP needs its own integration.

## Verify

1. `unity_compile` → 0 errors (asmdef references `Effekseer`).
2. Play-mode test: spawn the effect, assert `handle.exists` becomes true then false for one-shots
   (within the effect length + margin), and that loops stop after `Stop()`.
3. `unity_play_mode` + `unity_screenshot` at the hit frame; check scale/orientation.
4. `unity_profiler_gate` on a stress scene (many simultaneous effects) stays inside the frame budget.
