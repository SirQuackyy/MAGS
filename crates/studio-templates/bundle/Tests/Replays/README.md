# Deterministic input replays

`qa-telemetry` stores Input System replay recordings here as `.json` files and
runs them with the `unity_input_replay` tool (bridge command `input_replay`).

The file format, probe options and returned metrics (velocity curves, peak /
average speed) are documented in
`Packages/com.studio.agentbridge/README.md` ("Input replay format"), and the
bridge command contract is in the studio's `docs/agentbridge-protocol.md`.

Conventions:

- One replay per mechanic: `<mechanic>_<scenario>.json`
  (e.g. `movement_baseline.json`, `dash_wall_bounce.json`).
- Record against a dedicated test scene so results are deterministic.
- Baseline metrics live in `.gamedev-agent/qa-telemetry/MEMORY.md`
  ("Scene boot baselines").
