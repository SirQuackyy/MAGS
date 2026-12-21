# Attached Build Profiles inclusion check

This check uses the signed local macOS arm64 Editor and the exact closed disposable
`pass97/flight99/Lab` fixture. The earlier `north100` copy has already run its setup
and cannot be reused. No player build, signed output, upload or game is involved.

From the checkout root set `P` and `T` to the canonical private `pass97` and
`pass100` evidence folders. Run the offline suite and audit before allocating space.

```sh
python3 -B -m unittest discover -s tools/editor-lab/order -p 'test*.py'
python3 -Bu tools/editor-lab/order/prepare_inclusion.py "$P/flight99/Lab"
```

## Managed run

Set `pin` to the full committed revision of the frozen MAGS checkout. The
default invocation verifies the source, package and Editor without creating a
directory or starting Unity. Use Python 3.11 or later.

```sh
u="$T/north-inclusion-be"
python3 -Bu tools/editor-lab/order/operate_inclusion.py "$P/flight99/Lab" --output "$u" --commit "$pin"
```

For an authorized single run, add both `--launch --write` to that command.
The operator exclusively reserves the new name, prepares the copy and starts
the signed arm64 Editor. It waits for 20 seconds of continuous fresh idle
heartbeats, checks 47 saved hierarchy rows and records a separate redacted
Console result before and after the inclusion check. The managed mode uses
its own one-shot observer. Do not run the standalone steps below in that lab.

The operator audits all 29 command receipts, then requests one clean shutdown.
Unity checks the same PID, nonce, epoch, loaded scene set, exact build list,
source hashes and idle mailbox on the main thread. After process exit the
operator verifies the receipt, zero exit status, missing lock and heartbeat,
empty queues, restoration and unchanged seed before writing `verified.json`.
An intermediate `inclusion-proof/passed.json` alone cannot prove closure.
A failed check preserves the lab for inspection. Never restart this command
against an issued folder, kill the Editor or delete its outstanding requests
as a substitute for verification.

## Standalone checker

For an authorized local run, choose a fresh direct child of `pass100`. The
preparer checks the original source hashes, copies a fixed set of inputs into
the new directory, and binds its ticket to that directory and the local bridge.
Use the same frozen source tree for the preparer and verifier.

```sh
set -eu
u="$T/north-inclusion-be"
bin="/Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app/Contents/MacOS/Unity"
test -x "$bin"
/usr/bin/file "$bin" | grep -q arm64
/usr/bin/codesign --verify "$bin"
python3 -Bu tools/editor-lab/order/prepare_inclusion.py "$P/flight99/Lab" --output "$u"
"$bin" -projectPath "$u/Lab" -logFile "$u/attached.log" -executeMethod MagsOrderLab.Prepare &
pid=$!
printf '%s\n' "$pid" > "$u/attached.pid"
```

Wait for `Lab/Library/MagsOrderReady` containing exactly the launched PID, an
idle matching `Lab/Library/AgentBridge/heartbeat.json`, and no compile errors
in the attached log. Keep other clients off this project. Leave the active
scene clean and the default shared scene list intact. Run the checker once.

```sh
python3 -Bu tools/editor-lab/order/check.py "$u/Lab" --pid "$pid" --write --inclusion
```

The old order-only check remains available without `--inclusion` in its own
fixture. The inclusion run records an intent before each requested change.
It checks a valid enable, a stale stamp rejection, an incorrect slot GUID
rejection, and a reviewed restoration, each followed by an independent
preflight. The terminal record `inclusion-proof/passed.json` requires exact
scene, metadata and build settings hashes and a stable loaded-scene identity.
This measures the attached Editor state and on-disk bytes during the run.
Restart persistence and GPUI interaction require their own checks.

On any missing or contradictory reply leave the private copy and its receipt
directory intact. Inspect the fresh Editor state separately. Do not replay
the test against that copy or infer rollback from a timeout.

## Desktop active scene navigation

Use a new output directory and a debug-assertions desktop binary. This check
uses a synthetic peer with no Unity project or player build. Keep the test
window in the foreground for the whole run.

```sh
python3 -Bu tools/editor-lab/order/native.py "$T/locate-active-bg" --binary "$bin" --locate-active
```

Optionally add `--capture "$capture"` with the existing process-scoped PNG
helper. The replay opens the exact active scene on page two, cancels a review,
includes it after a second review, and verifies its new build index on page one.
It returns to the same physical slot, reviews exclusion and verifies restoration.
The similarly named enabled scene in another folder must stay unchanged.
