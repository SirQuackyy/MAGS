# Desktop editor evidence

## 14 December 2026, Apple Silicon

The local branch engine-redesign started at 7df7a9cfdf33e9c59448faa363b60816c11bc535 from a clean mobile/cloud-studio-workflows worktree. Its eleven local commits include Companion pairing, reconnect, shared reviews, verified files, browsing and retries. Remote main 5aa0403e60f6de47a86b1b1f68b065643dc7c09f is an ancestor. The mobile branch was absent from the remote query. Private main was c87aad475b10bf6a85d6aece66ade5f047cb95b7 locally and remotely. A second private worktree had uncommitted changes. Both were left alone. Existing Unity and MAGS processes were running. No game, deployed service, credential or real workspace was used for verification.

Handoff SHA-256 a1bcb0c29c35993ad542bb955025534a4b2ad13781cae11aea55b9110a13cc7b. See tickets.csv for prerequisites. Run git rev-parse HEAD to identify the exact checked-out revision. Evidence names below are relative to the private engine-redesign-evidence directory adjacent to the worktree unless linked. Keep raw logs local. Do not publish project paths, prompts, machine IDs or credentials.

## M00 baseline

- Rust 1.100.1, macOS arm64. With CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0, cargo test --locked -p gamedev-studio passed 94/94 (cargo-baseline.log). cargo build --locked -p gamedev-studio -p studio-mcp succeeded (build-baseline.log).
- tools/editor-lab/inventory.py compared the 66 approved tab IDs and variants and queried tools/list for all eight roles using disposable SQLite roots. The rebuilt executable and pre-existing executable yielded identical inventories. See [191 tools by role and input schema digest](role-inventory.json). Availability of an installed tool is separate from the grant.
- The signed 6000.5.10f1-arm64 bundle passed codesign verification. The sibling without the suffix lacks Info.plist. The actual interactive heartbeat and ping matched the canonical disposable Lab root, Editor 6000.5.10f1 and protocol 1. Embedded AgentBridge 0.10.1 advertised 101 commands. URP 17.5.0, Input System 1.20.0, Test Framework 1.7.0. The initial project used legacy input handling. Verify routing after enabling the new backend and restarting only the fixture.
- Batch -batchmode -nographics -runTests -testPlatform EditMode exited 0, 2/2 identity tests passed (batch.xml, batch.log). This measures the fixture only.
- Live Editor direct mailbox via tools/editor-lab/probe.py on the same project. [Original trace](baseline-live.ndjson) records observed file events in UTC ms. Console 193 ms, two warnings about URP global settings and legacy input, no errors. EditMode 2/2 in 7699 ms including reload. Ping, loaded scene graph, camera PNG 1280×720 and play status all replied. Historical timeouts did not reproduce at this layer. This runner does not measure GPUI receipt. See console.json, run_tests.json, baseline-camera.png, scene_graph.json. Two identically named non-collider prefab instances are under a scaled parent in North Pier. Harbour is loaded additively.
- No cloud, signed device, Linux or Windows execution. No rollout or package auto-upgrade. Keep legacy default until the acceptance matrix passes.

## Protocol and transport experiments

- Baseline commit 33a3d9275e6004d64c6db83188078fe70dd8669b. GPUI --check-ui with MAGS_CHECK_DRAW=1 recorded 8 base, 66 solo and 66 workflow paint callbacks in paint-.log, paint-solo.log and paint-workflow.log. Input requires separate verification.
- AgentBridge compile via the original live mailbox succeeded twice after changes with no compiler warnings or errors (compile-1.log, compile-2.log). The direct Unix socket receiver saw 90 RGBA8 frames at 1280×720, 20.95 fps, p95 capture-to-receive age 196 ms by same-host wall clock, 1 producer drop. Editor RSS went from 1766528 to 1771200 KiB over this short sample (stream.log). The scene was static. The raw rows were upside down relative to the camera still. Keep the transport experimental pending real presentation timings, CPU and long-run checks.
- tools/editor-lab/edits.py selected by saved ID, cancelled without modifying state, applied a 25-degree local Y change, rejected a duplicate, then performed one Undo, Redo and Undo in the live Unity Editor (edits.log). This is a direct mailbox test. It does not establish native pointer input, persistence or the full edit matrix.
