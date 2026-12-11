# Deterministic input replays

`qa-telemetry` stores Input System replay recordings here as `.json` files and
runs them with the `unity_input_replay` tool (bridge command `input_replay`).

The file format, probe options and returned metrics (velocity curves, peak /
average speed) are documented in
`Packages/com.studio.agentbridge/README.md` ("Input replay format"), and the
bridge command contract is in the studio's `docs/agentbridge-protocol.md`.

Recorded playtests (bridge 0.5.0, `input_record` / **Record playtest** in the
Unity Agent Studio window or the studio's Playtests tab) are folders:

```
Tests/Replays/<name>/
├── replay.json   # input replay v1 — what the player loop saw (Keyboard/Mouse/Gamepad)
├── log.json      # console errors/exceptions (game-time stamps), screenshot list, scene
├── shots/*.png   # Game view every few seconds
└── expect.json   # optional: what the replay must still do (written by QA)
```

The studio replays every recording (on demand, or after each merge when
`[playtest] replay_after_merge = true` in `.gamedev-agent/project.toml`) and
files a backlog bug — with the error and the nearest screenshot — for every
replay that logs console errors or misses its `expect.json`.

Conventions:

- One replay per mechanic: `<mechanic>_<scenario>.json`
  (e.g. `movement_baseline.json`, `dash_wall_bounce.json`).
- Record against a dedicated test scene so results are deterministic.
- Baseline metrics live in `.gamedev-agent/qa-telemetry/MEMORY.md`
  ("Scene boot baselines").
