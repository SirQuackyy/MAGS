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

## Native camera draft through the attached Director

Keep the original three-test readback lab intact. Use a fresh, closed copy named Lab of the verified, saved North Pier Timeline project with the matching bridge package and its original marker. The chain fixture expects Timeline 1.8.13, a native Mac development binary and Python 3.11 or later. The fixture images are the original approach and beacon renders.

```sh
python3 -B tools/editor-lab/story_camera.py "$approach" "$beacon" "$replay" --binary "$app"
cargo run --locked --offline --release -q -p studio-core --example pier_camera \
  < "$replay/Project/Design/cutscenes/pier-lights.toml" > "$camera_plan"
python3 -B tools/editor-lab/storyboard/camera_chain.py prepare "$lab" "$replay" "$camera_plan"
```

Open only the marked clone on the saved North Pier scene. Verify the displayed project, arm64 Editor and correct PID. Record compilation and Console separately. The following check refuses a dirty or playing scene. It submits one EditMode test command, leaves an intent marker before submission and does not replay a lost acknowledgement.

```sh
python3 -B tools/editor-lab/storyboard/camera_chain.py run "$lab" "$replay" "$camera_plan" --pid "$pid"
```

Expected total is 87 attached EditMode cases, including the original three readback cases. The chain test checks the entire request and replaces only destination names and paths for its private rig. It inspects the clip and Director pose at 1.233 seconds and the 4.8-second Lamp.Dim signal. Separate synthetic controller tests exercise the transition. Check the saved scene and original playable digests again. Keep live Game timing, playback sound and Cinemachine rendering as separate evidence.

### Compare saved camera output after restart

Keep the two local role receipts separate. The first directory holds the saved build in `result-4.json`. Each directory holds the preview in `result-5.json`, the clean hierarchy in `snapshot.json`, the file hash map in `identity.json` and the two-frame sheet in `contact.png`. Restart the disposable Editor and capture the second sheet without sending a Build. Both receipts must identify the same script digest, scene, Timeline and director. The two samples must be Approach at 1.200 s and Beacon at 3.900 s.

```sh
python3 -B tools/editor-lab/storyboard/compare_contact.py "$fresh" "$reopened"
```

The offline comparison rejects reused Editor sessions, unexpected rebuild requests and incomplete samples. It reports pixel differences including alpha and distinguishes exact PNG identity. A successful read of the evidence does not imply a zero pixel difference. Check Console output, shutdown and project integrity separately.
