---
name: recast-navigation
description: MUST use for any pathfinding, NavMesh baking, AI movement, crowds/local avoidance, off-mesh links (jumps, ladders, doors) or dynamic obstacles in this Unity project; uses Recast/Detour through Unity AI Navigation (com.unity.ai.navigation) or UniRecast (DotRecast) per the project's [capabilities.recast] backend. Never hand-roll A*, grid search or steering for walkable navigation. Not for 2D tilemap grid puzzles or physics-only motion.
---

# Recast navigation (Unity)

Both backends are Recast (voxelise → regions → polygon mesh) + Detour (queries, crowds).
Pick the one the project uses — never mix them in one scene.

1. Read `.gamedev-agent/project.toml`:
   ```toml
   [capabilities.recast]
   backend = "unity_ai_navigation"   # or "unirecast"
   ```
   Missing / unknown → `unity_ai_navigation`.
2. Confirm the package is installed (`Packages/manifest.json`): `com.unity.ai.navigation`
   or `com.ikpil.unirecast`. If it is missing, stop and say so — the studio installs it.

C# goes to `Assets/_Project/Scripts/**`, tests to `Assets/_Project/Tests/**`. Scenes and
prefabs are changed only through `unity_prefab_wire` (`add_component`, `set_field`,
`create_child`) — never by editing `.unity`/`.prefab` YAML.

## Backend `unity_ai_navigation` (default)

Namespaces: components in `Unity.AI.Navigation` (asmdef `Unity.AI.Navigation`), runtime API in
`UnityEngine.AI`. Reference `Unity.AI.Navigation` from your asmdef.

| Need | Use |
|---|---|
| bake walkable area | `NavMeshSurface` on a level root: `agentTypeID`, `collectObjects` (`All`, `Volume`, `Children`, `MarkedWithModifier`), `layerMask`, `useGeometry` (`NavMeshCollectGeometry.RenderMeshes`/`PhysicsColliders`), `BuildNavMesh()` |
| rebake at runtime (procedural / greybox levels) | `surface.UpdateNavMesh(surface.navMeshData)` → `AsyncOperation` (await it; don't rebake every frame) |
| per-object area / exclusion | `NavMeshModifier` (`overrideArea` + `area`, `ignoreFromBuild`, `applyToChildren`), volumes: `NavMeshModifierVolume` (`size`, `center`, `area`) |
| jumps, drops, ladders, doors | `NavMeshLink` (`startPoint`/`endPoint` or, in 2.x, `startTransform`/`endTransform`, `width`, `bidirectional`, `costModifier`, `area`, `autoUpdate`, `activated`) |
| moving blockers (crates, doors) | `NavMeshObstacle` with `carving = true` and `carveOnlyStationary = true` for things that settle; leave carving off for fast movers (avoidance only) |
| agents | `NavMeshAgent`: `SetDestination`, `pathPending`, `remainingDistance`, `stoppingDistance`, `isOnNavMesh`, `Warp`, `areaMask`, `agentTypeID` |
| crowd avoidance | built in: `obstacleAvoidanceType` (`ObstacleAvoidanceType.*`), `avoidancePriority` (0 = most important … 99), `NavMesh.avoidancePredictionTime` |
| custom link traversal | `autoTraverseOffMeshLink = false`, poll `isOnOffMeshLink` + `currentOffMeshLinkData.endPos`, animate, then `CompleteOffMeshLink()` |
| queries without an agent | `NavMesh.SamplePosition`, `NavMesh.CalculatePath`, `NavMesh.GetAreaFromName` |
| agent sizes | agent types live in Navigation settings; enumerate with `NavMesh.GetSettingsCount()` / `GetSettingsByIndex(i)` (`agentTypeID`) |

Rules:
- One `NavMeshSurface` per agent type per level; bake in edit mode for static levels
  (`unity_live_eval` can call `BuildNavMesh()` on the surface) and at runtime only for
  generated content.
- Spawn agents on the mesh: `NavMesh.SamplePosition(pos, out var hit, 2f, NavMesh.AllAreas)`
  then `agent.Warp(hit.position)`.
- Check `!agent.pathPending && agent.remainingDistance <= agent.stoppingDistance` for arrival,
  not `velocity == 0`.
- Unity 2022.3 ships AI Navigation 1.1.x: `NavMeshLink` there has `startPoint`/`endPoint`
  only (no `startTransform`). Code for 1.1.x if the project is on 2022.3.

## Backend `unirecast` (DotRecast, pure C#)

Use when you need the navmesh outside the Unity NavMesh system (server-side/headless
simulation, deterministic queries, reading/writing navmesh bytes). Assemblies:
`UniRecast.Core`, `DotRecast.Core`, `DotRecast.Recast`, `DotRecast.Recast.Toolset`,
`DotRecast.Detour`, `DotRecast.Detour.Crowd`, `DotRecast.Detour.TileCache`.

- **Bake:** `UniRecast.Core.UniRcNavMeshSurface` (MonoBehaviour) → `Bake()` gathers active
  Terrains plus MeshFilters under GameObjects **tagged `NavMesh`** in the scene, builds with
  `RcNavMeshBuildSettings` (`cellSize`, `agentRadius`, `agentHeight`, `agentMaxClimb`,
  `agentMaxSlope`, `tiled`, `tileSize`, …) and keeps the result: `GetNavMeshData()` →
  `DtNavMesh`. Its editor bake also writes `<SceneName>.obj` and `<SceneName>.bytes` into the
  **project root** — those files are outside your write allowlist and are reverted; load or
  rebuild the mesh at runtime instead, or ship bytes under `Assets/_Project/` via a reviewed
  task.
- **Load bytes:** `new DtMeshSetReader().Read(binaryReader, maxVertPerPoly)` → `DtNavMesh`.
- **Query:** `var q = new DtNavMeshQuery(navMesh); var filter = new DtQueryDefaultFilter();`
  `q.FindNearestPoly(center, halfExtents, filter, out long startRef, out RcVec3f nearest, out bool over)`,
  `q.FindPath(startRef, endRef, startPos, endPos, filter, pathSpan, out int count, maxPath)`,
  `q.FindStraightPath(...)` for corner points. Check every `DtStatus` with `.Succeeded()`.
- **Crowds:** `var crowd = new DtCrowd(new DtCrowdConfig(maxAgentRadius), navMesh);`
  `crowd.AddAgent(pos, new DtCrowdAgentParams { radius, height, maxSpeed, maxAcceleration, collisionQueryRange, pathOptimizationRange, separationWeight, updateFlags = DtCrowdAgentUpdateFlags.DT_CROWD_ANTICIPATE_TURNS | DtCrowdAgentUpdateFlags.DT_CROWD_OBSTACLE_AVOIDANCE | DtCrowdAgentUpdateFlags.DT_CROWD_SEPARATION })`,
  `crowd.RequestMoveTarget(agent, polyRef, pos)`, step with `crowd.Update(dt, null)` from one
  owner (FixedUpdate), read `agent.npos` / `agent.vel`, `crowd.RemoveAgent(agent)` on despawn.
- **Off-mesh connections** are geometry input (`IRcInputGeomProvider.AddOffMeshConnection(start, end, radius, bidir, area, flags)`) and need a rebuild.
- **Dynamic obstacles:** `DtTileCache.AddObstacle(pos, radius, height)` / `AddBoxObstacle(...)`, then `Update()`.
- **Handedness:** DotRecast is right-handed. UniRecast converts with
  `vector3.ToRightHand()` = `(-x, y, z)`; convert results back with `new Vector3(-p.X, p.Y, p.Z)`.
  Getting this wrong mirrors paths on X.

## Verify

1. `unity_compile` → 0 errors; `unity_console` clean.
2. Play-mode test in `Assets/_Project/Tests/`: agent reaches a target across a link/obstacle
   within N seconds; run with `unity_run_tests`.
3. `unity_play_mode` + `unity_screenshot` with the agent mid-route (enable NavMesh gizmos for
   AI Navigation) to eyeball the mesh.
4. Report bake settings (agent radius/height/climb/slope) in your final message.
