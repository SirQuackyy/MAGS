# Isolated M03 assembly reload proof

This opt-in fixture adds **two EditMode cases in a separate test assembly**. It requires a fresh, unversioned W North Pier clone with the authenticated foreground opener and an empty Library before first launch. The existing 47-object scene stays closed while the Test Runner owns its untitled scratch scene. No test saves an asset, opens a scene, starts a player or invokes a remote service.

Install only in the cold clone prepared by the private W lab runner. The install gate checks the exact saved scene, metadata, bridge source, special markers and absent PID. It exclusively creates the new test folder. The operator supplies the same ready.json and attached.pid records as the foreground proof after opening the clean clone with the foreground opener. Neither command starts or stops Unity.

```sh
python3 -IBu tools/editor-lab/reload/check.py install "$NEW/Lab"
python3 -IBu tools/editor-lab/reload/check.py test "$NEW/Lab" --pid "$EDITOR_PID"
```

The runner sends one filtered run_tests request. A missing reply means an uncertain outcome. Preserve the entire clone and do not resume, replay or re-arm it. After an acknowledged run, compare EditMode.json, verified.json and the separately recorded clean shutdown. A successful result needs two passes, no skips or warnings beyond the known legacy Input Manager digest, a visibly different managed domain and bridge epoch, the original PID, a rejected stale status request, unchanged source hashes and the exact original 47 saved IDs in order.

The tests exercise EditorObjects.RunReady inside the runner because the live run_tests job has exclusive ownership. The first test verifies separate temporary IDs for two same-named non-collider objects and a local rotation from 0° to 25°, then one Undo and one Redo. The second verifies the live gesture token just before a real assembly reload. It checks that both temporary IDs change on the same native objects. It submits one deliberately retired token with a fresh ID and revision only after checking that no current gesture exists. Neither object may move. The integration does not generate GPUI pointer events. The foreground pointer test remains separate.

Run the offline receipt and install guard tests with `python3 -IBu tools/editor-lab/reload/test_check.py -v`. These tests alone cannot establish that a Unity domain reload occurred.
