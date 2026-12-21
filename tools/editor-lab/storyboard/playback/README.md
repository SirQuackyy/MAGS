# Timeline voice playback and Animator binding

This opt-in comparison needs a **closed, disposable copy** of the built North Pier Timeline lab, with its original scene, Timeline, cue files, markers and Timeline-enabled bridge. The project directory must be named `Lab`. Use a fresh copy for each run. The harness does not launch Unity or install packages.

From the MAGS checkout, install the isolated PlayMode test assembly in the closed copy.

```sh
python3 -B tools/editor-lab/storyboard/playback/check.py prepare "$lab"
```

Open this copy in the local Unity 6000.5.10f1 Editor and confirm the active scene is the clean saved North Pier scene. Record the Editor version, project identity, compilation and Console separately. Use the attached Editor's verified PID for exactly one test submission.

```sh
python3 -B tools/editor-lab/storyboard/playback/check.py run "$lab" --pid "$pid"
```

The runner invokes only `Pier.Timeline.Playback.Tests`. Its prebuild setup creates a disposable controller with Idle and Dimmed states. It calls the bridge's real Timeline builder for three temporary scenes, saves them under a unique folder and closes them. During PlayMode each scene loads additively and the Director runs on Unity's normal game clock. A passive listener counts actual signal deliveries. The test never invokes the notification or the Animator trigger itself.

- **Triggered** requires the saved reaction on Lamp, one 0.5-second signal delivery and a subsequent transition to Dimmed. The other Lamp shares the controller and must stay Idle.
- **Blended** requires a fixed quarter-second transition on Lamp, with multiple ordered intermediate poses before Dimmed. The other Lamp must stay Idle throughout.
- **Voices** opens the existing saved North Pier scene and verifies its two output lanes and exact audio sources. Samples from the Unity listener must contain the expected first tone before the overlap, both tones during the overlap, and silence outside the cue interval. The test leaves system settings alone and stores only measured levels and counts.
- **Control** uses an ordinary signal with the same marker time and name. It must arrive once with no saved Animator listener. Both Lamps must stay Idle.

The test runner removes the generated folder after leaving PlayMode, provided the folder GUID and contents still match the fixture. The verifier checks all four case receipts, cleanup, restored scene and original file hashes. The installed test sources and evidence remain in the disposable copy. Inspect `Library/MagsTimelinePlayback/result.json` for the result, or `tests.json` and the individual case receipts for failures.

A timeout or lost acknowledgement leaves `issued` in place. Reconcile that attempt from its receipts and Editor log. The verifier refuses to submit another run against the same copy. The offline guard suite runs with `python3 -B tools/editor-lab/test_playback.py` and uses a fake bridge only.

After a successful runner reply, the verifier gives the same local Editor up to 45 seconds to return to Edit Mode. If the final inspection was interrupted, use `python3 -B tools/editor-lab/storyboard/playback/check.py reconcile "$lab" --pid "$pid"` against the same open lab and source revision. Reconciliation reads the acknowledged runner result and all four ticketed cases, rechecks the live scene and hashes, and never sends a test request. Missing receipts and already completed runs are refused.
