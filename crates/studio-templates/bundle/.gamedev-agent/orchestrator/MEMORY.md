# Orchestrator MEMORY

Concise bullets only. Append with `memory_append`; never delete — mark
obsolete entries `(superseded: …)`.

## Current milestone goals
- (example) M1 "Vertical slice": one biome, core movement + combat loop, 3 enemy archetypes, main menu + HUD.

## Active feature roadmap
- (example) idea-0001-dash-ability — approved, executing.

## Approved architectural patterns
- Pure C# domain logic + thin MonoBehaviour adapters; ScriptableObject event channels instead of singletons.
- One Assembly Definition per gameplay module under `Assets/_Project/Scripts/<Module>/`.

## Cross-agent dependency conventions
- Animation nodes depend on the rig/model node; wiring nodes wait for Tier-2 acceptance.
- QA verification is always the final DAG node.

## Post-mortems & rejected plans
- (example) Plan for a global `GameManager` singleton rejected — conflicts with event-channel pattern.
