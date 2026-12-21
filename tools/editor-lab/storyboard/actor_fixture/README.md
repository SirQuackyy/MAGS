# Attached Animator lookup fixture

Use a fresh, closed copy of the built North Pier Timeline lab named `Lab`.
The copy needs the original `.mags-disposable`, `.mags-timeline-issued`,
North Pier scene, saved Timeline and media. Include the matching bridge
package from the checkout. Omit Library and Temp when copying. Use an
independent copy with no Git checkout, linked paths or hard-linked files.
Never use the original lab or a game project.

## Prepare and launch once

Set `lab` to the canonical absolute path of the fresh copy. From the MAGS
checkout, run the following with Python 3.11 or newer. Use an installed,
activated local Unity Editor. The log destination must be new.

```sh
fixture=tools/editor-lab/storyboard/actor_fixture
unity=/Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app/Contents/MacOS/Unity
ticket=$(python3 -B "$fixture/check.py" prepare "$lab") || exit 1
"$unity" -projectPath "$lab" -logFile "$lab/.mags-actor-fixture/editor.log" \
    -executeMethod MagsActorFixture.BuildFixture -magsActorTicket "$ticket" &
pid=$!
```

Preparation installs only `Assets/Editor/MagsActorFixture.cs` and writes
`.mags-actor-fixture/prepared.json`. It does not send any bridge requests.
Unity imports and compiles the Editor script and bridge. Check compilation
and Console separately. The entry point requires the matching ticket, an
idle interactive Editor and one clean startup or North Pier scene. Before
creating anything it records `.mags-actor-fixture/issued`. It creates the
new folder `Assets/MagsActorFixture`, writes `Beacon.controller` and
`Beacon.unity`, reopens the saved scene, inspects its binding and records
`ready.json`. It leaves the Editor attached to that scene.

Wait for `MAGS_ACTOR_FIXTURE_READY` and a fresh idle heartbeat. Verify the
actual Unity PID. If the process forwarded the project to another Editor,
do not substitute that Editor or resubmit the request.

```sh
python3 -B "$fixture/check.py" verify "$lab" --pid "$pid"
```

Verification checks local receipts, saved assets, original file digests
and a fresh heartbeat. It does not prove that the bridge returned the data.
Use the attached desktop's normal Editor session to request
`cutscene_animator` with the arguments below. The session adds its own
`editorEpoch`.

```json
{"target":"Pier/Beacon","scenePath":"Assets/MagsActorFixture/Beacon.unity"}
```

The result must echo the target, scene path and current epoch, with
`controller` equal to `Beacon`, `truncated` false and exactly these two triggers.

```json
[{"name":"LightUp","transitions":["Idle → Lit"]},{"name":"Unused","transitions":[]}]
```

The Bool named `Powered` must stay out of the list. Re-run the read-only
verification after the probe. Record the before and after digests. No
transition is fired by this fixture. If preparation or launch is interrupted,
preserve its evidence and use a fresh disposable copy for a new run.

Offline checks use opaque temporary files and no Unity process.

```sh
python3 -B tools/editor-lab/storyboard/actor_fixture/test_check.py -v
```

## Inspect interruption settings in the native picker

Use a fresh copy and the same guarded launch above. Add the flag to the
**preparation** command before launching Unity once.

~~~sh
ticket=$(python3 -B "$fixture/check.py" prepare "$lab" --blends) || exit 1
~~~

This variant sets a 0.25 second fixed blend, ordered interruption from the
destination then source and a destination offset of 0.125 cycles on the
new Beacon controller. The setup verifies those values after reopening.
When the attached verification succeeds, use an instrumented development
desktop and a new output folder outside the lab.

~~~sh
python3 -B tools/editor-lab/animator_attached.py --blends \
    --lab "$lab" --pid "$pid" --binary "$desktop" --out "$out" --preview-seconds 4
~~~

The 13-click replay opens and closes Blend details on the first checked
snapshot before choosing LightUp. A verified marker with `expanded` and
`painted` both true in `MAGS_ANIMATOR_BLEND` starts the optional capture
pause. The chooser still rechecks the actual snapshot. Its remaining
steps use the in-memory cue draft. The verifier checks unchanged script,
scene, controller and source trees after replay. This checks authored
settings and their display. It does not run an Animator or predict
which interruption wins during playback.

## Verify a saved contact pose

Prepare a fresh clone using `--contact` with the same guarded launch and
verification steps. This variant binds a saved 24 fps clip to the controller's
Idle state. The left foot reaches the floor at 0.375 seconds, nine frames into
the clip. After reopening the scene, the Editor samples the foot before, at
and after that exact key, exits Animation mode and checks the restored
transform and clean scene. The verifier records the exact clip path, GUID,
SHA-256 and sampled heights. A changed clip or metadata invalidates the receipt.

The variant checks attached Editor sampling using a saved Animator binding.
To accept the desktop review workflow, exercise the matching clip and feedback
in MAGS separately. A receipt from this fixture does not establish a desktop
tab switch, transition playback or final display timing.
