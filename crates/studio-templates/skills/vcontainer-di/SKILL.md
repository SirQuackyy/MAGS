---
name: vcontainer-di
description: MUST use when wiring gameplay systems, services, presenters and MonoBehaviours together in this Unity project while the [capabilities.vcontainer] capability is on (jp.hadashikick.vcontainer 1.19.0) — LifetimeScope composition roots, Register/RegisterComponent/RegisterEntryPoint, IStartable/ITickable entry points, constructor injection, scene/child scopes and injected prefab instantiation — instead of singletons, static managers or FindObjectOfType. Not for data-only ScriptableObjects or editor tooling.
---

# VContainer DI (jp.hadashikick.vcontainer 1.19.0)

`using VContainer; using VContainer.Unity;` — reference the **`VContainer`** asmdef. Code in
`Assets/_Project/Scripts/**`. One composition root per scene (a `LifetimeScope` subclass); a
project-wide root scope only if `VContainerSettings` already defines one.

## Composition root

```csharp
public sealed class GameLifetimeScope : LifetimeScope
{
    [SerializeField] HudView hud;                       // scene object, wired with unity_prefab_wire set_field

    protected override void Configure(IContainerBuilder builder)   // protected override — not public
    {
        builder.Register<ScoreService>(Lifetime.Singleton);                       // concrete
        builder.Register<ISaveStore, JsonSaveStore>(Lifetime.Singleton);          // interface -> impl
        builder.Register<EnemySpawner>(Lifetime.Scoped).AsImplementedInterfaces();
        builder.RegisterInstance(gameConfig);                                     // existing object / SO
        builder.RegisterComponent(hud);                                           // MonoBehaviour already in the scene
        builder.RegisterComponentInHierarchy<PlayerView>();                       // find one in the scene's hierarchy
        builder.RegisterComponentInNewPrefab(enemyPrefab, Lifetime.Transient);    // instantiate per resolve
        builder.RegisterEntryPoint<GameLoop>();                                   // plain C# class with IStartable/ITickable…
    }
}
```

Lifetimes: `Singleton` (one per container and its children), `Scoped` (one per scope),
`Transient` (new every resolve).

## Entry points (plain C#, no MonoBehaviour)

Implement the interfaces from `VContainer.Unity`, register with `RegisterEntryPoint<T>()`:
`IInitializable` / `IPostInitializable`, `IStartable` / `IPostStartable`, `IAsyncStartable`
(`StartAsync(CancellationToken)`; returns `UniTask` when com.cysharp.unitask is installed, otherwise
`Awaitable` on Unity 2023.1+), `ITickable` / `IPostTickable`, `IFixedTickable` /
`IPostFixedTickable`, `ILateTickable` / `IPostLateTickable`, plus `IDisposable` for teardown.
They run on VContainer's own PlayerLoop systems — no `Update()` methods needed.

## Injection rules

- **Constructor injection** for plain classes (one public constructor). Use `[Key(...)]` on
  parameters for keyed registrations.
- **MonoBehaviours** can't have constructors: inject with an `[Inject] void Construct(Dep a, Dep b)`
  method (or `[Inject]` fields/properties). Only objects the container knows get injected:
  registered components, objects under a scope's auto-inject list, or ones instantiated through the
  resolver.
- **Runtime instantiation:** `resolver.Instantiate(prefab, parent)` (inject an `IObjectResolver`)
  instead of `Object.Instantiate`, or `resolver.InjectGameObject(go)` after the fact.
- No `FindObjectOfType` / `FindFirstObjectByType`, no static singletons for services; expose
  read-only interfaces (`IScoreReader`) to consumers that shouldn't mutate.
- Avoid service-locator style `resolver.Resolve<T>()` in gameplay code; resolve only in factories.

## Scopes

- Child scopes for transient contexts (a level, a battle, a UI screen):
  `currentScope.CreateChild(builder => builder.RegisterInstance(levelData))` or
  `CreateChildFromPrefab(scopePrefab)`; dispose the child to tear everything down.
- Additive scenes: wrap the load in `using (LifetimeScope.EnqueueParent(parentScope)) { await SceneManager.LoadSceneAsync(...); }`
  so the scene's scope becomes a child; `LifetimeScope.Enqueue(builder => …)` adds registrations for
  scopes created inside the block.
- In the Inspector, a scope's **Parent** reference (`parentReference`) links scene scopes; set it with
  `unity_prefab_wire set_field` on the scope component.

## Wiring the scene (no YAML edits)

`unity_prefab_wire add_component` (`GameLifetimeScope`) on a root object, then `set_field` for its
serialized references (`assetRef` / `objectRef`). Keep a single scope component per scene root.

## Verify

1. `unity_compile` → 0 errors (asmdef references `VContainer`).
2. Edit-mode test building a container: `var b = new ContainerBuilder(); …; using var c = b.Build();
   Assert.NotNull(c.Resolve<ScoreService>());` — catches missing registrations without a scene.
3. `unity_play_mode` → `unity_console` shows no `VContainerException` (unregistered types fail fast at
   scope build).
