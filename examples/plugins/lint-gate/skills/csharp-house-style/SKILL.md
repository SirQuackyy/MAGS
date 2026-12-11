---
name: csharp-house-style
description: House C# style for this game — naming, serialized fields, events and logging rules. Use when writing or reviewing Unity C# scripts.
---

# C# house style

- Types, methods, properties: `PascalCase`; private fields `_camelCase`; serialized fields are
  `[SerializeField] private` with a `[Tooltip]`, never public fields.
- One MonoBehaviour per file, file name = type name, namespace `Game.<Module>`.
- Cross-system communication goes through ScriptableObject event channels, not direct
  references between managers.
- No allocations in `Update`/`FixedUpdate`/`LateUpdate`: cache components in `Awake`, avoid LINQ
  and string concatenation in hot paths, reuse lists.
- No `Debug.Log` in runtime scripts (the `no-debug-log` merge gate enforces it). Editor tooling
  under `Editor/` may log; a deliberate runtime log needs `// lint-allow: debug-log`.
