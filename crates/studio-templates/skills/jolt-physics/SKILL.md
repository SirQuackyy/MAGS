---
name: jolt-physics
description: MUST use when the [capabilities.jolt] capability is on and a task needs high body counts (hundreds to thousands of rigid bodies), repeatable fixed-step simulation, or physics stepped from jobs/Burst — Jolt Physics v5.3.0 via com.seep.jolt (JoltPhysicsUnity 0.6.0, work-in-progress bindings): PhysicsSystem setup, object/broad-phase layers, BodyInterface bodies, shapes, constraints, queries and native cleanup. Not for ordinary character controllers, triggers or a few dozen props — Unity PhysX stays the default for those.
---

# Jolt Physics in Unity (com.seep.jolt 0.6.0)

Bindings for **Jolt v5.3.0**; the author calls them **work-in-progress**. API is unmanaged
structs over native handles (`Unity.Mathematics` types, `Unity.Collections`). Namespace `Jolt`;
reference the **`Jolt`** asmdef (`allowUnsafeCode` is on there, not needed in yours unless you use
pointers). Native libraries ship for **windows-x64, linux-x64, macos-x64 only** — no Android, iOS,
WebGL or Apple Silicon builds. Say so if the project targets those.

Read `.gamedev-agent/project.toml`:
```toml
[capabilities.jolt]
replace_physx_for_gameplay = true   # true: gameplay rigid bodies live in Jolt; false: Jolt only for the heavy subsystem
```
Even when `true`, keep PhysX for `CharacterController`, triggers, raycasts against level colliders
and UI unless the task says otherwise — Jolt bodies are invisible to `Physics.*` queries.

Code in `Assets/_Project/Scripts/**`; one owner MonoBehaviour per simulation (e.g. `JoltWorld`).
The package's `Samples~/` (ManagedPhysicsContext, PhysicsBody, shapes, constraints) are the
reference; import them only into a scratch project, not into `Assets/_Project`.

## Lifecycle (from the package sample)

`Jolt.Initialize()` already runs at `SubsystemRegistration` (`Jolt.Unity` assembly). You own
everything after that:

```csharp
using Jolt; using Unity.Mathematics;

static class Layers { public static readonly ObjectLayer Static = 0, Moving = 1; public const uint Count = 2; }
static class BPLayers { public static readonly BroadPhaseLayer Static = 0, Moving = 1; public const uint Count = 2; }

var pairs = ObjectLayerPairFilterTable.Create(Layers.Count);
pairs.EnableCollision(Layers.Static, Layers.Moving);
pairs.EnableCollision(Layers.Moving, Layers.Moving);
var bp = BroadPhaseLayerInterfaceTable.Create(Layers.Count, BPLayers.Count);
bp.MapObjectToBroadPhaseLayer(Layers.Static, BPLayers.Static);
bp.MapObjectToBroadPhaseLayer(Layers.Moving, BPLayers.Moving);
var objVsBp = ObjectVsBroadPhaseLayerFilterTable.Create(bp, BPLayers.Count, pairs, Layers.Count);

system = new PhysicsSystem(new PhysicsSystemSettings {
    MaxBodies = 65536, MaxBodyPairs = 65536, MaxContactConstraints = 10240,
    ObjectLayerPairFilter = pairs, BroadPhaseLayerInterface = bp, ObjectVsBroadPhaseLayerFilter = objVsBp });
jobs = JobSystem.Create(new JobSystemThreadPoolConfig());
```

Bodies:
```csharp
var bodies = system.GetBodyInterface();
var shape = BoxShapeSettings.Create(new float3(0.5f));              // SphereShapeSettings.Create(r), Capsule…, ConvexHull…, Mesh…
var bcs = BodyCreationSettings.Create(shape, (rvec3)pos, rot, MotionType.Dynamic, Layers.Moving);
BodyID id = bodies.CreateAndAddBody(bcs, Activation.Activate);
bcs.Destroy(); shape.Destroy();   // native handles; ShapeSettings_Destroy is a ref-count Release, bodies keep their shape
system.OptimizeBroadPhase();                                        // after bulk adds, before the first step
```

Step at a **fixed** rate from one place, then copy transforms out:
```csharp
void FixedUpdate() {
    if (!system.Update(Time.fixedDeltaTime, 1, jobs, out var err)) Debug.LogError(err);
    var wt = (float4x4)bodies.GetWorldTransform(id);                // or GetPositionAndRotation(id, out p, out r)
    t.SetPositionAndRotation(wt.c3.xyz, new quaternion(wt));
}
```

Teardown (OnDestroy / domain reload): `bodies.RemoveAndDestroyBody(id)` for each body, remove
constraints (`system.RemoveConstraint`), then `system.Destroy()` and `jobs.Destroy()`. Leaking
these leaks native memory every play session.

Useful `BodyInterface` calls: `SetLinearVelocity`, `AddForce`, `AddImpulse`, `AddTorque`,
`MoveKinematic(id, targetPos, targetRot, dt)` (kinematic movers), `SetMotionType`,
`SetObjectLayer`, `SetFriction`, `SetRestitution`, `SetGravityFactor`, `ActivateBody`,
`SetUserData`/`GetUserData` (map back to your entity). Queries: `system.GetNarrowPhaseQuery()`,
`GetBroadPhaseQuery()`; contacts: `ContactListener`; constraints: `HingeConstraint`,
`FixedConstraint`, `DistanceConstraint`, `PointConstraint`, `SliderConstraint`,
`SixDOFConstraint` (+ settings types), added with `system.AddConstraint`.

## Rules

- Positions are `rvec3` (double when the package is built with `JOLT_DOUBLE_PRECISION`; the sample
  throws in that mode), rotations `quaternion`, vectors `float3`.
- Determinism: same build + same platform + same insertion order + fixed `dt` gives repeatable
  results; do not promise cross-platform determinism (the shipped `joltc` is not documented as a
  cross-platform-deterministic build). Never step with `Time.deltaTime`.
- Size limits up front (`MaxBodies`, `MaxBodyPairs`, `MaxContactConstraints`); exceeding
  `MaxBodies` raises a native error. Use the sample's ~65536 / ~10240 for real projects.
- Burst/jobs: the API is unmanaged structs, so reading/writing bodies from jobs is possible, but
  keep `system.Update` on one thread per step and don't create/destroy bodies while it runs.
- This is a dependency on WIP bindings: wrap it behind your own small interface
  (`IPhysicsWorld`) so it can be swapped for PhysX without touching gameplay code.

## Verify

1. `unity_compile` → 0 errors (asmdef references `Jolt`); `unity_console` clean after entering and
   leaving play mode twice (no native leak/assert logs).
2. Edit/Play-mode test: N bodies dropped on a plane settle within T seconds; same seed → same final
   positions on two runs.
3. `unity_profiler_gate` on the stress scene (target body count) stays inside the frame budget.
