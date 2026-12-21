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

The chain verifier requires 125 attached EditMode cases, including the original three readback cases. Four cases cover the first trim of an animation whose script uses the asset length. They verify a shorter right edge, both edges moving, unsupported extension past the source and unsupported easing. A read requires a plain clip and both duration flags. The Editor reads the saved animation without changing the clip, artist lane or Undo stack. In MAGS, review the proposed duration and end, recheck before accepting into the draft, and recheck again before saving to the script. A first trim needs an explicit start offset. An older bridge may only support changing the start.

To check the earlier 121-case receipt without dispatch, use `python3 -B tools/editor-lab/storyboard/camera_chain.py archive "$old_lab"` on the closed original lab with its sibling `test100` results. This verifies the archived test source and receipt separately. It cannot qualify a new run.

The replacement tests preserve the existing owner and unrelated work. Six cases cover scene references to the playable, track or rig, a cue targeting the old rig, and recovery after two interrupted replacement stages. Successful replacements retain the previous playable and GUID in a separate recovery folder. Two cases verify that an external prefab or a closed scene can keep its playable reference while a rebuild is refused and camera readback remains available. The chain test checks the entire request and replaces only destination names and paths for its private rig. It inspects the clip and Director pose at 1.233 seconds and the 4.8-second Lamp.Dim signal. Separate synthetic controller tests exercise the transition. Check the saved scene and original playable digests again. Keep live Game timing, playback sound and Cinemachine rendering as separate evidence.

### Compare saved camera output after restart

Keep the two local role receipts separate. The first directory holds the saved build in `result-4.json`. Each directory holds the preview in `result-5.json`, the clean hierarchy in `snapshot.json`, the file hash map in `identity.json` and the two-frame sheet in `contact.png`. Restart the disposable Editor and capture the second sheet without sending a Build. Both receipts must identify the same script digest, scene, Timeline and director. The two samples must be Approach at 1.200 s and Beacon at 3.900 s.

```sh
python3 -B tools/editor-lab/storyboard/compare_contact.py "$fresh" "$reopened"
```

The offline comparison rejects reused Editor sessions, unexpected rebuild requests and incomplete samples. It reports pixel differences including alpha and distinguishes exact PNG identity. A successful read of the evidence does not imply a zero pixel difference. Check Console output, shutdown and project integrity separately.

## Review an edit from the attached Unity Timeline in GPUI

Use a **different closed copy for each row**. Each copy must be named `Lab` and contain the original North Pier build, Timeline, markers, media and matching AgentBridge. Omit Library, Temp and Git metadata. Use independent local files without symlinks or hard links. The fixture creates a second scene and playable inside that disposable copy. Never aim this at a game or a working project.

| Mode | What Unity changes between reads | Required GPUI observations |
| --- | --- | --- |
| No flag | Two camera keys, then another change to X | 13 states, 9 clicks, next changed key |
| `--curve` | Linear to Hold across all XYZ channels | 12 states, 8 clicks, identical keys and times, changed midpoint |
| `--cue` | Dialogue voice start from 625 to 875 ms | 14 states, 10 clicks, linked line and voice realigned |
| `--motion` | Animation length from 825 to 750 ms | 16 states, 12 clicks, original 0.40000001 s script start and unchanged source animation |

Run from the repository root with Python 3.11 or newer. Set `lab` to the canonical absolute path of the fresh copy, `app` to the Mac development executable and `out` to a new results directory outside the copy. This example uses the animation trim. For another row use its option in all three Python commands, omitting the option entirely for the first row.

```sh
fixture=tools/editor-lab/storyboard/camera_fixture
unity=/Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app/Contents/MacOS/Unity
ticket=$(python3 -B "$fixture/check.py" prepare "$lab" --motion) || exit 1
"$unity" -projectPath "$lab" -logFile "$lab/.mags-camera-fixture/editor.log" \
  -executeMethod MagsCameraFixture.BuildFixture -magsCameraTicket "$ticket" &
pid=$!
```

Wait for `MAGS_CAMERA_FIXTURE_READY`, verify the process and inspect Console and compilation separately. Use the same PID while the Editor is idle. Leave GPUI active for the entire replay. The optional six-second hold after Refresh is the capture point for the reviewed change.

```sh
python3 -B "$fixture/check.py" verify "$lab" --pid "$pid" --motion
python3 -B tools/editor-lab/camera_attached.py --motion --lab "$lab" \
  --binary "$app" --pid "$pid" --out "$out" --preview-seconds 6
```

The verifier requests the second edit after it observes the blocked Save. It checks stale rejection, fresh review, draft Undo and Redo, one local save, reopen, the artist lane and unrelated source fingerprints. Preserve `input.log`, `verified.json`, the Editor log and the fixture receipts. A scripted input trace alone cannot prove that the Editor participated. If the request is interrupted, keep the clone and evidence and avoid replaying it.

Close only the Editor that owns this fixture lease. Any dirty scratch scene must be backed up before exit. Check for the matching `closed.json` receipt and keep any recovery copy.

```sh
python3 -B "$fixture/close.py" "$lab" --pid "$pid"
```

If shutdown times out, keep the original PID, request, fixture directory and log. The Editor may still be exiting. Never resend the close request or remove a marker. After exit, check the existing evidence with the same PID and clone.

```sh
python3 -B "$fixture/close.py" "$lab" --pid "$pid" --reconcile
```

This command reads the original launch and close requests, prepared inputs, lease, PID, nonce and `closing.json`. It verifies the process has exited, the Unity lock is absent and any required scratch recovery matches its SHA-256. It needs no live heartbeat, sends no command and does not create `closed.json`. Preserve the JSON printed to stdout separately. A stale lock, a reused live PID or missing evidence leaves shutdown unconfirmed. Keep the clone intact. A successful exit check says nothing about the replay or saved animation, which require their own receipts.

For offline checks of the driver and forged-receipt rejection, run the following from the repository root. These use temporary files and never start either application.

```sh
(cd tools/editor-lab && python3 -B -m unittest test_camera_attached test_camera_chain)
```
