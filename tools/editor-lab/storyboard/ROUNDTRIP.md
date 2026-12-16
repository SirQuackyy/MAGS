# North Pier Timeline round trip

Use a separate copy of the marked North Pier project with Unity 6000.5.10f1, the editor bridge and a local Timeline package of at least 1.5. The ordinary lab manifest does not include Timeline. This check expects the original Player and two Pier Lantern instances. Keep the original lab and every real project closed to this driver.

Use Python 3 with Pillow for the fixture-specific framing check. The close shot aims at the ground-level Bell guide behind the Player because the capsule pivots at its centre. A close preset designed for a foot pivot otherwise aims above its head.

Generate the pinned request with the repository's parser, validator, planner and sample-time helper. The example only prints JSON. The Python driver checks the canonical request digest before using it.

```sh
cargo run --offline --locked --release -j 2 -q -p studio-core --example pier_timeline > "$plan"
python3 -B tools/editor-lab/storyboard/test_roundtrip.py
python3 -B tools/editor-lab/storyboard/roundtrip.py prepare "$lab" "$plan"
```

Preparation requires a closed, fresh clone. It adds one saved shot list, two PCM16 clips at 44.1 and 48 kHz, and a separate Editor test assembly. Open the clone on the clean North Pier scene. Confirm its Editor PID and check Console and compile status separately. Then run the one-time build.

```sh
python3 -B tools/editor-lab/storyboard/roundtrip.py run "$lab" "$plan" --pid "$pid"
```

This sends one protocol 1 build request and explicitly saves the disposable scene. It records intent before dispatch. A timeout is an uncertain outcome. Never delete the marker to repeat a build. Inspect the existing outcome first. To verify persistence after reopening the saved scene in the same lab, use the current PID. The following command never invokes a build.

```sh
python3 -B tools/editor-lab/storyboard/roundtrip.py check "$lab" "$plan" --pid "$pid"
```

Both live routes request four camera frames, including the two audio start times, then run only Pier.Timeline.Tests in EditMode. The assertions inspect imported clips, timing, lanes, signal assets, receiver and scene bindings independently of the build receipt. Match the saved scene and Timeline digests across the two runs. The framing check measures central neutral foreground coverage and contrast in the wide and close compositions. It rejects an empty sky/water shot and an unchanged wide composition. Inspect the camera frames visually and check the Console again. A successful run does not verify audible playback, camera blending, gameplay input, or editing an existing Timeline. Keep the clean opening and the reopen results separate.
