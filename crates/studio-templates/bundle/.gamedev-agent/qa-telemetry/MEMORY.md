# QA & Telemetry MEMORY

## Performance budgets
- (example) Frame time p95 < 16.6 ms on target PC spec; draw calls ≤ 1500; SetPass ≤ 200; GC alloc/frame 0 B steady state (≤ 1 KB spikes on scene load only).

## Known flaky test patterns
- (example) Physics tests that assert exact positions after N frames — assert ranges and use `WaitForFixedUpdate`.

## Deterministic input replay script paths
- (example) `Tests/Replays/movement_baseline.json` — 10 s run/jump/dash course in `Assets/_Project/Scenes/Test_Movement.unity`.

## Scene boot baselines
- (example) `Test_Movement` boots in < 1.5 s in Editor play mode; peak run speed 6.0 m/s, dash peak 14.0 m/s.
