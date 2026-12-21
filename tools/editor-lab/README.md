# Local MAGS verification

The scripts operate only on disposable fixtures. Do not mark a real game as disposable. Never put login credentials into the fixture. The editor shell is opt-in. Existing Studio, cloud routing and approval policy remain the defaults.

## Create a separate fixture

From this worktree, build with the pinned Rust toolchain. The following macOS example assumes a licensed, signed Unity 6000.5.10f1 arm64 installation. The create script refuses existing directories and nested projects. The first import needs the pinned Unity packages in the local cache or normal package registry access.

```sh
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
cargo build --locked -p gamedev-studio -p studio-mcp
export E="$(mktemp -d)"
export P="$E/Lab"
export UNITY="/Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app/Contents/MacOS/Unity"
mkdir "$E/home"
python3 tools/editor-lab/create.py "$P"
"$UNITY" -batchmode -nographics -projectPath "$P" -runTests -testPlatform EditMode -testResults "$E/batch.xml" -logFile "$E/batch.log"
"$UNITY" -projectPath "$P" -executeMethod PierLab.Create -logFile "$E/live.log"
```

Keep the interactive Editor open. Only in this fixture, use Unity's Player Settings to enable the new Input System and restart the fixture Editor if prompted. Check that North Pier is the active saved scene and Harbour is loaded additively. Use Game view for HUD testing. The preview camera has a separate render path. The Scene and Game probes cannot own the live stream simultaneously with a second desktop.

## Run the app

```sh
env HOME="$E/home" MAGS_EDITOR=1 MAGS_EDITOR_LAB="$P" target/debug/gamedev-studio
```

The marked lab skips account startup and real project history. Use Legacy or launch with no MAGS_EDITOR to revert the shell. MAGS_DISABLE_STREAM=1 leaves protocol-1 control and still capture available. The keyboard profile reads local settings only. Use the Window menu for presets and reset. Ctrl+Shift+D detaches or returns Hierarchy, Inspector or Project/Console. Ctrl+Shift+I opens the shared preview page. On macOS the corresponding Cmd shortcuts work too.

## Inspect outputs before deciding

Choose Preview from the editor toolbar or a tool's inspection button. Open files displays a read-only set. Pin one image as A, choose another, then drag the divider. Drag elsewhere to pan, scroll to zoom, double-click to fit or choose 1:1. Try the dark, light and grid backgrounds. GIFs have separate Play, Pause and frame controls with a 64 MiB and 180-frame cap. Orbit 3D geometry, inspect the metre grid or skeleton, or audition WAV output and check loudness. Use Load Unity thumbnail for supported, already imported assets. Thumbnails are reference renders. Check actual scene lighting and final Game HUD separately.

Pending submissions use their own review record. Inspect source, destination, automated result and notes. The preview displays a shortened SHA-256 after comparing the complete digest. A second click confirms the existing Accept and Import operation on the role branch. Feedback is required for Send back and Reject on this panel. An unconfirmed decision requires reconciling the database and worktree before doing anything further. Opening a file does not approve, stage or import it.

A standalone media fixture uses two existing disposable screenshots and needs no Unity process.

```sh
mkdir "$E/MediaLab" "$E/gallery-home"
touch "$E/MediaLab/.mags-disposable"
python3 tools/editor-lab/outputs.py "$E/MediaLab" "$E/trigger0.png" "$E/trigger1.png"
env HOME="$E/gallery-home" MAGS_EDITOR=1 MAGS_EDITOR_LAB="$E/MediaLab" MAGS_EDITOR_START=review MAGS_DISABLE_STREAM=1 target/debug/gamedev-studio
```

## Repeat targeted checks

- Run probe.py with the Lab path for protocol 1 baseline queries and live EditMode. Use persistence.py for stale selection, save and reopen, cycles.py for edit stress, lost_ack.py for the dropped receipt, reconnect.py for stream ownership, thumbnails.py for hash-bound project previews, properties.py for child and light Undo. Check the preconditions in each script and wait for a clean, idle Editor. Run one at a time. A failed test can leave a changed scene. Reconcile before continuing.
- Run play.py with the Lab path and --visibility for background and hidden Game behavior. This test needs Pillow. Run soak.py with the Lab path and built desktop executable for a 1,200-second Scene sample. Redirect stdout to a separate log. Archive soak-frames.log before another run. RSS and observed GPUI paints are sampled locally. These are not input-to-display measurements.
- Debug-only MAGS_CHECK_INPUT accepts edit, pick, panels, hierarchy, routes, clipboard, play, thumb, text and legacy in the marked Lab. Use outputs in the standalone media fixture and floating with clean local preferences. Each sequence dispatches actual window events at the default 1180 × 740 content size. Check the transition logs and a finish marker. A process exit alone does not indicate success.
- The old/new migration probe uses the recorded historical base and a file allowlist. Do not use it as an installer. Keep the old shell and explicit rollback until the outstanding acceptance matrix in the ledger passes.

## Measure painting and window visibility on macOS

Compile the observer outside the worktree. It reads the visibility and focus of the two named processes and the display sleep state. It does not collect window names or screen images. Use a fresh directory for every run.

```sh
run="$(mktemp -d "$E/soak.XXXXXXXX")"
swiftc tools/editor-lab/visibility.swift -o "$run/visibility"
caffeinate -i python3 -u tools/editor-lab/soak.py "$P" target/debug/gamedev-studio \
  --seconds 1200 --interval 10 --observer "$run/visibility" \
  --trace "$run/frames.log" > "$run/samples.log"
```

The guard stops its own desktop above 768 MiB sampled RSS. Compare the total rate with windows where the desktop was frontmost. The observer samples once per interval, so transitions within an interval are approximate. No-paint intervals at startup and shutdown are recorded separately. A successful exit checks identity and state preservation. Performance has separate acceptance criteria.

soak.py opts its marked fixture into MAGS_TRACE_STREAM. For a split input test, set the same variable explicitly. Calculate timing for each surface with the following command.

```sh
python3 tools/editor-lab/frame_report.py "$run/frames.log" --samples "$run/samples.log"
python3 -m unittest discover -s tools/editor-lab -p 'test_frame_report.py'
```

A frame is matched by surface, sequence and capture timestamp. Capture-to-arrival includes rendering, GPU readback, queue and socket time. Conversion uses monotonic elapsed time. The other values use the shared machine clock in milliseconds. A GPUI paint callback can precede the display scanout. These metrics cannot establish input-to-display latency. An absent sample stays unknown.

## Refresh the tool reference

Run the following with the handoff panel CSV extracted in the private evidence folder. The inventory helper starts the compiled MCP server under temporary homes for each of the eight roles. It asks only for tools/list. Compare both files and review any schema change before updating the catalogue. A matching list does not establish permission or executable capability.

```sh
python3 tools/editor-lab/inventory.py target/debug/gamedev-studio-mcp "$E/MAGS-Panel-Map.csv" "$E/role-inventory.json" "$E/tool-inputs.tsv" "$E/forms.json"
cmp "$E/role-inventory.json" docs/editor/role-inventory.json
cmp "$E/tool-inputs.tsv" crates/gamedev-studio/src/app/editor/tool-inputs.tsv
cmp "$E/forms.json" crates/gamedev-studio/src/app/editor/tool_inspector/forms.json
```

## Preview a material and check rate changes

Launch the standalone MediaLab with MAGS_EDITOR_START=materials. Select Local sample to render a ceramic surface with the local PBR code. Choose a map, adjust roughness and open Inspect all 7 files. Review should open on that channel. Escape returns to the draft. The lab disables project saves and paid generation. MAGS_CHECK_INPUT=materials runs this sequence through GPUI on the marked MediaLab. MAGS_CHECK_INPUT=routes and hierarchy use the interactive North Pier project instead.

The separate idle.py probe requires the updated package and exclusive use of the viewport. It measures binary arrivals, never requests Play, and checks that the clean project, Editor session and selection survive the transitions.

```sh
python3 tools/editor-lab/idle.py "$P" --seconds 10 --cycles 1
```

Each cycle has three phases. Record the Editor focus separately with --observer when comparing rates. Socket timing and presentation are different checks.

### Split Playtest input regression

Use the marked interactive North Pier lab at the default 1180 × 740 content size with an isolated preference directory and no other stream client. Start in Edit mode with a clean scene and the fixture in its original position. Set MAGS_EDITOR=1, MAGS_EDITOR_LAB to the absolute lab directory, MAGS_CHECK_INPUT=play and MAGS_TRACE_STREAM=1 for the debug desktop process. Capture standard output in a new log. Keep the GPUI window active and unobscured.

Run `python3 tools/editor-lab/check_split.py "$log"` on the recorded output. The checker requires the margin click to leave capture off, an image click to acquire WASD, Escape to release keys, a selected event to survive Stop, one ordered reply for each Play control and a clean finish. It also requires matched socket arrivals and window paints for both surfaces. Inspect the trigger HUD and listener samples separately. The local input journal records observations only. It cannot replay commands or prove Unity consumed a key.

### Stream continuity and crash recovery

`interrupt_preview.py` requires a disposable, clean North Pier project already attached to an interactive Editor and a debug desktop on macOS. Run it with the absolute project path, the compiled gamedev-studio executable, a new log path and `--cycles 3`. The diagnostic starts its own isolated desktop process, waits for four fresh Scene paints, suspends only that child for six seconds and observes the new stream. It never suspends the Editor. It checks for an unchanged session and selection, a clean scene and no gesture receipts. Closing an interrupted preview requires its matching owner and a confirmed release. A protocol error, an uncertain close or an initial connection failure leaves Still and Retry available.

For an endurance trace, add `--require-flow` to the frame_report.py command above. The diagnostic rejects missing matches, a gap over 12 seconds between socket arrivals, early termination of arrivals and a sampled foreground freeze over 12 seconds even if the process and heartbeat stayed alive. A background without paints is recorded separately. This loose continuity threshold allows for disconnect detection and reacquisition. Measure frame rate and latency against the handoff separately.

## Check Timeline, Project, Music and local media keys

Use a fresh preference home for each lab. All input modes require a debug build, the editor flag and a marked lab. For a standalone storyboard preview, pass an empty marked folder and two local PNGs to `python3 tools/editor-lab/storyboard/install.py`. Launch with `MAGS_EDITOR_START=storyboard` and `MAGS_DISABLE_STREAM=1`. This preview follows the saved cutscene plan on a 30 fps timebase, with silent stills and no Unity calls for playback. It does not reproduce Cinemachine interpolation, fades or recorded sound.

For automated keyboard checks, install the same fixture in the clean interactive North Pier lab with no other shot lists. Use 1180 × 740 content bounds and standard bindings. Capture each run to a different log, one desktop at a time.

- `MAGS_CHECK_INPUT=timing` opens Cutscenes, steps across frame zero, plays through a cut, clicks the final empty shot, steps back, opens the palette and leaves the tab.
- `MAGS_CHECK_INPUT=child` runs both Mac forms of Create Child and one native Undo per command. The harness checks the parent, selection, object count and clean status before proceeding. It also tries the command in Project.
- `MAGS_CHECK_INPUT=lower` filters Project and Console and logs thumbnail and stack availability. The number of Console matches depends on existing messages.
- Use `MAGS_CHECK_INPUT=music` with a standalone marked media lab. This keyboard fixture has three unlinked stems. It exercises controls and makes no sound.
- Use `MAGS_CHECK_INPUT=outputs` with `MAGS_CHECK_MOVIE=1` on macOS for the six-item media fixture including a local MP4. It exercises the sampled preview.

Run `python3 tools/editor-lab/check_preview_input.py --timing "$timing" --music "$music" --child "$child" --movie "$movie"` on the four corresponding logs. Keep the Project and Console run separate. Review the captures and confirm the selected object, actual Unity receipt and dirty state independently before accepting edits.

### Verify the Scene and tool dock

In the disposable North Pier lab, collect at least 60 seconds using `soak.py` with the visibility observer and `--interval 10`. Add `--tool lighting`, `--tool review`, `--tool materials` or `--tool storyboard` for a panel run. Repeat with no panel. Test the background desktop, sleeping display and minimized window separately. The foreground check requires MAGS in front and Unity behind it.

```sh
python3 tools/editor-lab/frame_report.py "$run/frames.log" --samples "$run/samples.log" --require-scene-30
python3 tools/editor-lab/check_dock.py "$run/dock-input.log"
python3 tools/editor-lab/check_camera.py "$run/camera-input.log"
```

Use separate clean preference directories, a 1180 × 740 content area, `MAGS_EDITOR=1`, `MAGS_EDITOR_LAB` pointing at the marked lab and `MAGS_TRACE_STREAM=1`. Set `MAGS_CHECK_INPUT=dock` or `MAGS_CHECK_INPUT=camera` for the two desktop input runs. The dock check verifies distinct picks, Frame, tool focus, divider movement, expanded Scene and both placements. The camera check pairs pointer timestamps with actual pixel changes, camera acknowledgements and first GPUI paints. The 100 ms response target is independent of frame age, throughput and object mutation latency. GPUI paint timestamps do not measure physical panel scan-out.

### Measure movement in the foreground

Use an interactive, marked, disposable North Pier project with the matching preview package, both saved scenes, 47 fixture objects, two lanterns and a 1180 × 740 GPUI content area. Keep the desktop window visible and avoid other work on the test machine while collecting timing evidence. This test **edits the disposable lantern**. It checks the target ID and translation, dispatches a single Undo, cancels the rotation and scale, then checks the selection and dirty flag after each phase. It stops on unexpected state. Inspect the fixture before rerunning an interrupted test.

```sh
test -f "$P/.mags-disposable" || exit 1
run=$(mktemp -d)
HOME="$run" MAGS_EDITOR=1 MAGS_EDITOR_LAB="$P" MAGS_TRACE_STREAM=1 \
    MAGS_CHECK_INPUT=sweep MAGS_SWEEP_MS=15200 MAGS_SWEEP_HANDLES=1 \
    MAGS_SWEEP_IMMEDIATE=1 target/debug/gamedev-studio > "$run/input.log" 2>&1
python3 tools/editor-lab/check_motion.py "$run/input.log"
python3 -m unittest discover -s tools/editor-lab -p 'test_motion.py'
```

With handles enabled the check dispatches W, E and R and presses the projected X arrow, Y ring and X square. Without that variable it scrubs Inspector position and rotation. Both modes exercise Alt-drag orbit, middle-button pan, right-button look, alternating held W and S and an orbit with Lighting docked. Immediate mode includes mouse-down in timing. Without that flag it waits for the gesture handshake. Record the mode alongside every result.

The rolling floor tests **every** one-second window at millisecond resolution, including startup and direction reversals. Count only the first GPUI paint of a sequence with a fresh matching input receipt, valid timestamps and changed Unity image bytes. The comparison precedes GPUI overlays, so a moving handle alone cannot pass. A partial capture, unexpected receipt, failed restore or any rolling second below 30 fails. Older logs may use a sparse fingerprint. Require `exact_pixels`, `from_press` and `handles` for current direct input evidence. These timestamps measure GPUI paint callbacks, without a monitor scan-out or physical input latency measurement. Screen recording is a separate run. Keep negative results with the successful evidence.

For a longer run, use a new evidence directory. This command starts two disposable desktop sessions against the **same** already-open lab Editor. Each action lasts 82.5 seconds by default. Eight direct actions and seven Inspector and camera actions yield 1,237.5 seconds of input. The two sessions have separate timing reports and memory samples. The script exits with failure if a rolling window misses 30 or if cleanup cannot be verified. It never retries an uncertain edit.

```sh
python3 tools/editor-lab/endurance_motion.py "$P" target/debug/gamedev-studio "$E/endurance"
python3 tools/editor-lab/drag_disconnect.py "$P"
```

Run the disconnect test separately when the Editor is idle and the preview desktop has closed. It deliberately breaks its own private socket after a visible, uncommitted proposal. A new begin must succeed before the 12-second timeout and leave the original selection and scene clean. The test never sends a commit.

### Keep a tool beside Scene for every action

Set `MAGS_SWEEP_LIGHTING=1` alongside `MAGS_SWEEP_HANDLES=1` and `MAGS_SWEEP_IMMEDIATE=1` in the single-run command above. The input check opens Lighting before Move, returns focus to the Scene toolbar, and dispatches real GPUI commands and drags. The measurement requires nonempty Scene bounds and a Lighting dock marker on every credited frame. Compare the same input with the tool closed. The separate endurance runner clears the extra flag so its two old and new runs remain comparable.

Each phase reports the number of valid rolling windows, the number below 30, the earliest minimum, the longest gap and the longest silences within that gap across input, capture, receipt and first paint. Silences can overlap. Summing them would double-count time. Overlapping one-second windows also reuse frames. Report duration, individual pauses and memory alongside the minimum. A local camera test cannot establish physical display timing or split Game performance.

### Inspect spacing and rendering load

The motion report also measures spacing between consecutive changed images. These counts exclude the initial press and the release boundary. An interval over 33.3 ms can occur even when every rolling second contains 30 changes. Include the p95 and p99 spacing, count over 50 ms and longest interval when judging consistency. Millisecond timestamps can round 33.3 ms to 34 ms. The worst gap with boundaries and the first response remain separate. The ordered `edit_receipts` list reports begin, commit, Undo and cancel round trips independently of the motion window.

For a heavier draw test, close other preview clients and use the same marked, clean Pier fixture. Supply a new directory outside the project.

```sh
python3 tools/editor-lab/load_motion.py "$P" target/debug/gamedev-studio "$E/load-docked"
```

The runner attaches a uniquely named, nonserialized group of 768 mesh renderers behind the edit target via the Editor main thread. It captures a before and loaded camera still, runs the eight docked gestures, removes its own group and verifies the final camera bytes, selection and 47 original rows. An in-frustum count includes potentially occluded meshes. This stresses rendering while leaving the normal hierarchy size unchanged. Keep the receipt in `cleanup.json` and inspect any interruption before another edit. Neither the game nor a new Editor is launched by the runner.

To isolate direct trace file writes, repeat with the same signed desktop and duration in a new evidence directory, adding `--buffered-trace`. The runner drains the same trace into a bounded 32 MiB buffer and writes it after motion stops. This comparison still includes the desktop's logging and the scheduler. The report records which capture mode was used.

A separate synthetic probe can be run on macOS without Unity or GPUI.

```sh
python3 tools/editor-lab/socket_pacing.py
```

It measures send through acknowledgement for one 720p-sized byte buffer on a private Unix socket. Each configuration uses 96 measured messages in three trials. Compare the effective socket sizes, read counts and p95 time. Run it separately from interactive measurements. The Editor process can set `MAGS_DEFAULT_SCENE_BUFFER=1` to restore its default negotiated Scene socket size.

### Local Workspace browser

The following creates a **new** isolated Git repository and separate desktop profile in a previously absent evidence directory. It creates a three-stage text conflict, an altered staged file and a small local LFS object. It checks real GPUI navigation, paging, a single SHA-256 receipt, return to Scene, and unchanged index, HEAD, working files and conflict state. The fixture uses no Unity process, network, checkout from a remote or user Git identity.

```sh
python3 tools/editor-lab/workspace_browser.py target/debug/gamedev-studio "$E/workspace-check"
```

Open Workspace with Ctrl+0 or Cmd+0. With the repository focused, Left and Right select History, Changes, Conflicts or LFS. Up and Down move across entries. Use Verify local LFS object or Ctrl+Alt+L (Cmd+Option+L on Mac). The check covers one standard local cache file up to 256 MiB and the selected pointer's digest and size. A missing, linked, changed, custom or unreadable store cannot earn a match. Remote LFS, Unity import, checkpoint acceptance and device delivery each require separate proof.

### Split Play Mode

Run the native `MAGS_CHECK_INPUT=play` sequence against the two-scene lab using the same window size and trace settings. After it exits, run the following command with the desktop log.

```sh
python3 tools/editor-lab/check_split.py "$run/input.log"
```

The report includes the whole session, activation through the first pause, the focused interval from the letterbox check, and the brief W press through release. Phase boundaries use the last GPUI paint timestamp before each scripted event. Each surface needs its own matched receipt, sequence and capture time. Duplicate paints receive no credit. Preserve the activation delay and the duration of the movement when presenting these numbers. Wire 2 has no camera motion acknowledgement. This rate measures new painted frames only. Use the separate Edit Mode test to measure changed pixels tied to individual gestures.

On macOS the navigation-capable client uses a 36 Hz Scene target in split Play Mode. Two pending images can share one bounded publication queue. One GPU slot stays available to Game. Both streams share three image buffers. The final-frame Game capture target remains 30 Hz. The Editor process can set `MAGS_LEGACY_SPLIT_RATE=1` for the earlier 15 Hz split Scene path. Normal Edit Mode and the protocol 1 mailbox remain independent.

### Comparing the two negotiated frame sizes

The normal Scene and Game stream remains 1280 × 720. For a controlled comparison, launch a marked disposable lab with `MAGS_PREVIEW_SIZE=960x540` and `MAGS_TRACE_STREAM=1` in the desktop environment. Leave the existing input steps and durations unchanged. Each new connection logs `MAGS_RESOLUTION`, the local stream number and the dimensions of its first validated frame. The label in the viewport shows 540p when that size is received. An older package can ignore the request. Check the trace for the actual size.

Report the 540p experiment separately. The motion checker still reports all timings, changes, receipts and restoration, and deliberately exits nonzero for the 720p gate. A trace with mixed sizes also fails the full-resolution target. Earlier logs predate resolution markers and are identified as legacy by the motion checker. Camera stills remain full size.

### Inspecting Playtest events and launch shortcuts

With a clean marked lab and an attached interactive Editor, the debug `play` input sequence selects an event on the ruler after Game capture is released. It presses Right, Left and Right. The expected selected event IDs are 1, 2, 1 and 2. The sequence continues through Pause, Step, Resume and Stop. Run `check_split.py` on the log. Require the four IDs in the `ruler` field for this version. An older log without marker observations can show only row selection.

The `build-keys` sequence checks both Build Profiles chords, disabled launch commands and composer focus. Run `check_build_keys.py` on the log. A pass shows routing and suppression in the marked project. It gives no evidence of a successful player build or external launch.

Use `reconnect.py "$LAB" --cycles 12 --sizes` on a clean marked North Pier lab to cover each requested size with both normal shutdown and an interrupted socket. The unknown size should fall back to 720p. No additional Unity instance is needed.

### Offline Project and staged import review

Use an isolated copy of the marked three-file review lab with no Unity project settings and no connected backend. The 1180-point Mac input check expects eight files under Assets, seven at the root and one current image for the submitted model under `Assets/_Project/Art/Models/pier/Lantern_reference.png`. The three staged files are `Lantern.glb`, `Lantern_reference.png` and `Lantern_sound.wav` under `_Staging/pier/models`. The third project row is a valid LFS pointer sorted between the two example images and the model. Run in a fresh preferences directory. Record SHA-256 for every file under Assets and staging before and after the run.

```sh
MAGS_EDITOR=1 MAGS_EDITOR_LAB="$lab" MAGS_DISABLE_STREAM=1 MAGS_REVIEW_FIXTURE=1 \
MAGS_CHECK_INPUT=outputs MAGS_CHECK_COMPARE=1 target/debug/gamedev-studio > "$run/input.log" 2>&1
python3 tools/editor-lab/check_import_preview.py "$run/input.log"
# With Pillow installed and the disposable Project folder beside input.log
python3 tools/editor-lab/check_import_preview.py "$run/input.log" --pixels
```

The check covers two folder depths, return to All files, Refresh, the model and its two companions, Current, Proposed, Wipe, divider movement, an unavailable pointer and return to Scene. It must keep decisions disabled. Check the two file manifests independently. A pass cannot establish a successful import or audible playback.

## Review version, playback and receipt inputs

On macOS, use the marked, disconnected pier sample with the single-node Lantern GLB, a three-second sound, reference PNG and two project pictures. The lab requires a new output directory outside any Git checkout. Use the development desktop with debug assertions and the matching receipt helper.

```sh
cargo build --locked -p gamedev-studio --bin gamedev-studio
cargo build --locked -p studio-core --example review_receipt_lab
python3 tools/editor-lab/review_inputs.py "$PIER_SAMPLE" "$NEW_RUN"
```

The runner makes three disposable folders. It generates silent five- and ten-second WAVs for Space and arrow-key tests. It compares two GLBs at the same orbit and zoom, checks the source dimensions and switches two waveform views. The receipt helper makes an actual Git commit in a new repository, reopens SQLite and exports the matched review for the disconnected desktop. The desktop does not run an agent or offer approvals in this mode. Each checker reads the native input trace and compares before and after hashes. The audio test requires a usable output device and verifies the decoder clock. It cannot establish audible sound quality.

For a build outside the default output directory, supply `--binary` and `--receipt`. The runner sends events through GPUI only. Preserve the asset folder, trace, checksum lists and commit receipt together when reporting results.

### Check the Project dock and offline Scene on macOS

Use a debug-enabled desktop with the default 1180 × 740 content area. Supply the marked sample generated by `outputs.py` with two 1280 × 720 images and the local pier MP4 used by the Review tests. Supply an existing camera PNG separately. Choose an output directory that does not exist yet.

```sh
python3 -B tools/editor-lab/project_dock.py "$media_sample" "$camera_png" "$new_run" --binary "$desktop"
```

The runner creates a disconnected Project with its own preferences, a silent WAV and an unresolved Git LFS pointer. It sends keyboard, scroll and pointer events to that window. It replaces one image in the copy and verifies the expected SHA-256 of every asset after both launches. It checks GLB orbit and zoom, filtering, favorites, size, audio focus, a paused movie sample, stepping, seeking in both views, and return from Console. The sampled MP4 is silent. This is a local GPUI test, independent of live Unity, a phone or a cloud job.

To exercise local Git LFS, add `--local-lfs` to the same command with a fresh output directory. The runner creates a new repository with no remote and all Git transports disabled. It stores the replacement image as a local LFS object. The selected entry must first display a notice, then show the restored thumbnail and dimensions after `git lfs checkout`. The script checks the SHA-256. This tests external restoration and refresh. The Workspace download button and remote credentials need their own checks.

To exercise actual scan limits outside the normal test suite, compile the standalone runner. It creates up to 100,001 empty files in a new temporary directory and removes its own fixture on exit. It checks both catalogs and the exact thresholds for file and directory entry counts.

```sh
rustc --edition 2021 -O tools/editor-lab/index_limits.rs -o "$lab_tools/index_limits"
"$lab_tools/index_limits"
```

For a hands-on sample, set `MAGS_EDITOR=1`, `MAGS_DISABLE_STREAM=1`, `MAGS_EDITOR_START=project` and `MAGS_EDITOR_LAB` to a disposable offline fixture with a saved capture, a GLB and no ProjectSettings directory. Use a separate preference home. The sample opens the first indexed GLB and a labeled saved capture. Ordinary projects require an explicit click on **Show saved still**. Closing the preview never stages or approves an asset.

## Replay a reviewed Unity asset move on macOS

Use a fresh Pier lab as above. After creating the lab and **before** starting the interactive Editor, opt in to the independent scene observer.

```sh
cp tools/editor-lab/asset-move/PierAssetChecks.cs "$P/Assets/Editor/"
```

Launch the interactive Editor with `-executeMethod PierLab.Create` from the setup instructions. Let import and any Input System restart finish. Keep the saved North Pier scene active with Play stopped. In another terminal from the same checkout with the same lab environment, run the following command with a new output directory.

```sh
python3 -B tools/editor-lab/project_move.py "$P" "$E/move-results" --binary target/debug/gamedev-studio
```

For a keyboard run, add `--keys` to the command on a fresh lab. F2 opens a draft, Escape cancels, and Return reopens the review with only the stem selected. The trace must show that the extension is preserved. Never repeat a timed-out move blindly.

The observer belongs only in a disposable project. The runner checks its bytes, the marker, the active scene, both prefab links and bridge support. It moves the referenced material to Lighting and back through Unity. It then opens two GPUI windows in sequence with private preferences. The first pins Amber, cancels a move, then reviews and commits a rename. The observer puts a different asset at the old path. The second window must find the original material in Favorites and follow it back when Unity moves it externally. The observer leaves the replacement in Lighting. Check `first.log` and `reopen.log` alongside the process result. After any uncertain response, inspect the GUID, current path and scene in this lab before starting another run.

## Inspect a merge draft beside a saved Scene

Use a development build with debug assertions and a PNG from a disposable camera capture. Supply a new results directory. This replay creates its own disconnected project, separate preferences and an inert confirmation marker. It does not load a Studio account, send an approval or change Git.

```sh
python3 -B tools/editor-lab/patch_review.py "$PIER_CAPTURE" "$NEW_RUN" --binary target/debug/gamedev-studio
```

The 14 observations cover both pages, changed lines, restoring full context, file search, unified and side-by-side code comparison, Escape and return. The five display changes under test must also clear a pending confirmation. The example can be explored manually in a marked disconnected sample by setting `MAGS_EDITOR_START=merge-preview`, `MAGS_DISABLE_STREAM=1`, `MAGS_EDITOR=1` and `MAGS_EDITOR_LAB` to the sample path. Leave `MAGS_CHECK_INPUT` unset for manual use. There is no Apply action in this sample. Use the separate engine tests for checked edits, rejection and the resulting Git history.

## Favorite tools across restarts

Use the development desktop and an offline PNG from the marked pier sample. The runner creates three isolated launches. It finds a tool, pins it, reopens it in the palette and sidebar, unpins it and reopens the recent tool. It checks saved IDs and confirms that the sample assets are untouched.

```sh
python3 -B tools/editor-lab/tool_favorites.py "$PIER_CAPTURE" "$NEW_RUN" --binary target/debug/gamedev-studio
```

## Stage and approve a local variant

On macOS use the same disconnected pier media sample and camera PNG as the Project dock test. Use a development binary with debug assertions. Choose a new results directory outside the sample. The runner copies just the six media sources, creates a marked Git repository with no remotes, disables Git transports and hooks, and isolates preferences.

```sh
python3 -B tools/editor-lab/forge_variants.py "$media_sample" "$camera_png" "$new_run" --binary "$desktop"
```

Use `--geometry-only` to run the three read-only inspections. The original unindexed fixture has no UVs. A temporary copy supplies 224 mapped triangles. The first UV set uses floats with three collapsed faces and four faces outside the first tile. The second uses normalized unsigned shorts with no flagged faces. The test switches channels, changes the selected version and orbits before returning to the first map. The replay checks the exact selection digest, all four model budgets, the issue filter, enlargement, orbit and the compact variant strip. It restores the original test bytes before the approval sequence. No model is written to a real project.

The runner drives the native window through GPUI input. It checks orbit, grid, wireframe, switching versions, cancel, restart, stale branch, discard, approval, receipt recovery on reopen, comparison after a source change, replacement, image framing and audio playback. It checks the exact parent, changed paths, source and destination hashes, unchanged GLB binary payload, preserved metadata and unrelated staged work. Each input is sent once. A missing target or an unrendered selected take fails the run. The write-enabled offline fixture requires both the disposable marker and the local Git marker created by the runner.

For interactive use, choose **Project → Variants**, select a take and use **Send to staging**. Compare the saved copy, then choose **Approve & import** and confirm the local commit. Open **Asset Forge → Staged** to resume. Agent review and the manual queue are separate. A local commit does not establish that Unity can load the file.

After two approvals, choose **History** to inspect an earlier file. **Older** and **Newer** move between recorded approvals for that source. Compare **In project**, inspect **Mesh & UVs**, and use **Back to variants** to restore the previous take. The details card reports the saved source digest and commit. Opening a historical file clears any unconfirmed operation. Select the staged variant again to act on it.

The full replay changes the fixture source after approval. Verify the older models still have their own geometry, approvals remain read only when their hashes match a pending file, image fit controls remain interactive and audio stops on leaving History. Each archived file is read locally from its recorded Git commit. A missing, corrupted or oversized file must never fall back to a newly generated take.

Use **Asset Forge → Approved → Inspect** if the original moved or the local import was deleted. The catalog groups by recorded source path. It never infers that another asset is the same file by name. Use **Older** or **Newer** to change the approval. **All approvals** returns to the prior list. A missing payload keeps its recipe, revision and commit visible. After retrieving it in Workspace, use **Retry preview** to recheck the same receipt without issuing any project change.

The disconnected runner moves its generated source and removes only its own disposable import. It simulates an LFS receipt with a separate Git index and an unreferenced commit inside the test repository. After the unavailable state appears, the runner supplies the object locally and clicks Retry once. It checks the digest, disabled decisions, persisted deletion, original branch tip and unrelated staged work. The runner restores its fixture receipt and files before the image and audio cases. This is local object recovery. An authenticated remote fetch requires a separate test.

The optional Unity checks in `forge/ForgeImportTests.cs` and `forge/ForgePlayTests.cs` are specific to the marked North Pier fixture. Put them only in its existing EditMode and PlayMode test assemblies. They expect approved lantern GLBs with 224 triangles, a 1280 × 720 sprite, a 3-second mono 44.1 kHz clip and an installed GLB importer. Use **Reimport & check** in attached Edit Mode. Record compiler output, retained Console entries, interactive tests and batch XML separately. Keep these tests out of game projects and the distributed bridge package.

## Verify a full lighting preset, comparison frames and Restore

Use Python 3.11 or newer with Pillow and one fresh North Pier copy named `Lab` for each run. The full-preset fixture **saves changes** inside that disposable copy. Start from the original generated URP project, with the current bridge, no Git metadata, no existing `Assets/_Project` folder or sidecar, and the empty `.mags-disposable` marker. Keep Timeline fixtures separate. Open only the clean saved `Assets/North Pier.unity` in Unity 6000.5.10f1 arm64. Close the additive Harbour scene before starting. Wait for import and compilation to finish and check Console separately.

From the repository root, set `lab` to the canonical project path, `pid` to that Editor's PID and `out` to a new, absent directory outside the project.

```sh
python3 -B tools/editor-lab/lighting_settings.py "$lab" --pid "$pid" \
  --out "$out" --allow-disposable-save --repeat-profile
```

1. Inspect `before.png` and `after.png` alongside `verified.json`. Both 960 × 540 PNGs must match their SHA-256, action ticket, scene, Editor session, side and camera fingerprint. The image pair covers the **first** full save, with the real post settings on each side. The driver rejects stale and duplicate frame requests. A changed PNG alone cannot establish the artistic quality of the result.
2. The second save changes contrast and reflection intensity. It must leave a single scene Volume, a clean scene, new profile and metadata, and unchanged hashes for the first profile and its metadata. Existing versions are retained. A standalone one-save test omits `--repeat-profile` and requires another fresh clone.
3. The driver checks refusal of a stale Restore and a conflicting light edit. After one Unity Undo reaches the saved state, Restore returns ambient, fog and reflections to their values immediately before the latest save. The scene deliberately finishes dirty. The sun and Volume stay applied. Preserve the receipts and files before retiring the copy. A timeout or lost acknowledgement requires reviewing the existing result. Never remove `Library/MagsSettingsIssued` to retry.

The desktop can retain Restore when it cannot verify the images. Older bridges cannot supply a verified comparison and may require a new preset name. This protocol test does not drive GPUI, test probe placement or bake lighting. Use `lighting_attached.py` in a separate clean lab for the native fixed-exposure, static-mesh sun comparison. That study excludes post effects, fog and baked lighting.

```sh
(cd tools/editor-lab && python3 -B -m unittest test_lighting_settings test_lighting_sun test_lighting_instance test_lighting_attached)
```

## Scrub a saved storyboard beside a saved Scene

Use two local fixture PNGs and a fresh output path on macOS. The runner installs the three-shot pier script, adds a 0.4-second overlap, a two-second 44.1 kHz PCM16 waveform and a missing audio reference, and leaves shot three without a board. It creates no Unity project and never contacts a provider.

```sh
python3 -B tools/editor-lab/story_scrub.py "$approach_png" "$beacon_png" "$new_run" --binary "$desktop"
```

The native window plays, pauses on press, drags across the blend and exact cut, enters the missing shot and releases outside the ruler. The next pointer move must be inert. The replay then steps with Left and Right, checks the command palette and compares every fixture file before and after. The timebase is 30 frames per second. The trace counts from zero and the user-facing frame number starts at one.

Five lanes use one playhead. Up and Down traverse exact cue times, including coincident dialogue, audio and signal events at 2.517 seconds. The local waveform is silent. For a separate real Editor run, follow [the Timeline round trip](storyboard/ROUNDTRIP.md). A clean second launch must use `check` to read the existing Timeline without building it again.

## Offline input checks for the redesigned panels

Give each runner an empty output path and the instrumented development binary. Each uses an isolated project, private preferences and window-local GPUI input.

```sh
python3 -B tools/editor-lab/hierarchy_groups.py "$output/hierarchy" --binary "$desktop"
python3 -B tools/editor-lab/shortcut_profile.py "$output/profile" --binary "$desktop"
python3 -B tools/editor-lab/keyboard_acceptance.py "$output/keys" --binary "$desktop"
python3 -B tools/editor-lab/layout_library.py "$output/layouts" --binary "$desktop"
python3 -B tools/editor-lab/save_as.py "$output/save-as" --binary "$desktop"
python3 -B tools/editor-lab/project_selection.py "$output/project-keys" --binary "$desktop" --keys
python3 -B tools/editor-lab/project_selection.py "$output/project-rows" --binary "$desktop"
python3 -B tools/editor-lab/story_mix.py "$approach_png" "$beacon_png" "$output/mix" --binary "$desktop"
python3 -B tools/editor-lab/story_trim.py "$approach_png" "$beacon_png" "$output/trim" --binary "$desktop"
for mode in save stale history
do
    python3 -B tools/editor-lab/workspace_conflicts.py "$desktop" "$output/recovery-$mode" --recovery "$mode"
done
python3 -B tools/editor-lab/build_profiles.py "$output/chooser" --binary "$desktop" --keys
python3 -B tools/editor-lab/build_profiles.py "$output/build" --binary "$desktop"
python3 -B tools/editor-lab/forge_variants.py "$sample" "$capture" "$output/cutout" --binary "$desktop" --cutout-only
```

The Build Profiles and Hierarchy bridges are protocol fixtures. The keyboard fixture uses an in-memory clipboard and simulated composition. The shortcut importer reads the sample profile without rewriting it. None of the checks starts a player build, agent or paid job.

The Save As peer withholds heartbeat ticks during a delayed chooser response. MAGS must accept a valid result only in the original session, reject a duplicate keypress, honor cancellation and refresh the hierarchy once. Test the real dialog only in a separate marked, attached Unity project. Project checks range selection, toggle, filters and blocked edits. Timeline checks sample and cut boundaries with a silent sink. The recovery runs create private test repositories and verify both conflict files and metadata. The history case reads prior copies after the original conflict is gone. The build chooser accepts only protocol status and prerequisite checks. Target browsing must leave preferences unchanged until the explicit save.

### Direct references before a Forge replacement

Use a separate marked North Pier lab with glTFast and the live Forge prerequisites above. Copy the lantern source to `Assets/00  Forge impact.glb` before starting. Install `forge/ForgeUsageLab.cs` in the lab's Editor directory only. Keep the test branch and non-Forge staged file intact. Use `MAGS_CHECK_INPUT=forge-variants` and the following separate `MAGS_FORGE_TEST` runs.

1. Run `impact-import` once on the unapproved source. Verify the Glacier receipt and loaded mesh. If the receipt is uncertain, check the history before continuing.
2. Write the empty trigger `Library/mags-forge-create-links` in the marked lab. Wait for four lines in `Library/mags-forge-links-result`. Unity creates three prefabs and a separate saved scene.
3. Run `impact-inspect`. Compare the Files and Unity lists with those four paths, including page two. Record the GUID, metadata, source, reference hashes, current commit and staged file.
4. Run `impact-replace` once. Inspect the Jade and Glacier comparison, explicit confirmation, Unity reimport and refreshed links. Require only the destination GLB in the new commit. Recheck the recorded identities and files.
5. Add `forge/ForgeUsageTests.cs` to the EditMode assembly. Compile, run the live EditMode and PlayMode suites, wait for North Pier to be restored and check the Console separately. Run batch checks only after closing this lab.

For a suspended display link, `MAGS_CHECK_DRAW=1` requests a 100 ms GPUI draw loop for marked input labs. Exclude this mode from all performance measurements.


## Recover moved Project favorites offline

Use a marked, disposable North Pier Unity lab with two small, imported top-level GLBs. The runner copies two model and sidecar pairs to an empty offline fixture. It never opens Unity. It tests duplicate IDs, replacement at the old path, a move across folders, explicit recheck, removal and path-only bookmarks. The runner compares file hashes after every launch.

```sh
MAGS_CHECK_DRAW=1 python3 -B tools/editor-lab/project_favorites.py "$north_pier_lab" "$new_run" --binary "$desktop"
```

## Check the selected audio output

On a Mac or Windows machine with a working audio endpoint, run the following opt-in test. It opens the selected output twice, sends zero samples through two stems, changes their gains, checks the sample clock and stops. It cannot establish perceived loudness or audible quality.

```sh
cargo test --locked -p studio-media silent_mix_advances_changes_gain_stops_and_reopens -- --ignored --nocapture
```

## Review a local merge and a Quick Edit

Use a development desktop binary with debug assertions. These commands create four new disconnected Git fixtures. Each requires an absent output directory. No repository argument, service, credentials, Unity installation or agent is required.

```sh
lab="$(mktemp -d)"
python3 -B tools/editor-lab/recheck_review.py "$lab/merge"
python3 -B tools/editor-lab/recheck_review.py "$lab/image" --scenario image
python3 -B tools/editor-lab/recheck_review.py "$lab/apply" --scenario apply
python3 -B tools/editor-lab/recheck_review.py "$lab/discard" --scenario discard
```

Pass `--binary` to select the development executable and `--still` to copy a disposable Scene PNG into the offline capture cache. The saved view is read-only. The runner uses isolated preferences, disables network Git transports and hooks, and retains the fixture inside the evidence directory. Never point it at a real game. The checks request explicit test draws. They cannot measure interactive frame rate.

The merge replay switches width, attempts to revert a file while its revision changes, rechecks, closes during a confirmation and reopens. It confirms a single-file revert, checks the surviving change again and merges. The Python verifier reads the actual history to check the two parents, tree and changed paths.

The Quick Edit runs derive one Unity Systems task from the normal blueprint and supply a finished fixture result. One cancels Discard before Apply. The other introduces an untracked file, verifies that removal was refused, moves the fixture file to a recovery location, refreshes and confirms Discard. Both exercise the desktop command handler followed by native pointer events. These fixtures do not test an agent turn, Unity compilation, a live phone or the cloud.

The image run compares two committed versions of a test icon and switches between the pair, each individual image and the changed pixels. It replaces the working file with a different version and refreshes. The original difference must remain visible. It restores the fixture before merging, compares the full tree and confirms that any subsequent decision record leaves the asset intact.

The media reader resolves each side by commit and path. It permits at most 256 MiB of source data per side including up to 64 distinct glTF resources in the model folder. Unavailable and unsupported resources report an error. A missing cached Git LFS object can be supplied by an existing checkout only when the declared size and SHA-256 match. Preview never requests a download.

## Observe Unity menu history and review a saved scene

This is an opt-in check for an **unversioned disposable copy** of the North Pier lab. The helper lives in `tools/editor-lab/ReviewEvidence.cs`. Copy it to that lab’s `Assets/Editor` folder before opening the project. It runs only in a marked interactive Editor. Start at zero rotation on both lanterns in the clean, saved scene. Prepare the lights and save any URP metadata changes through the Editor first. Use a development binary with debug assertions and a fresh profile.

```sh
proof="$(mktemp -d)"
python3 -B tools/editor-lab/menu_review.py "$lab" "$proof/menu" --pid "$editor_pid"
python3 -B tools/editor-lab/recheck_review.py "$proof/merge" --scenario scene --scene-pair "$proof/menu"
```

The first command needs an active desktop window for its native drag and save shortcut. If testing synchronization with the window inactive, use a separate fresh run with `--observe`. This explicitly uses a bridge transaction and bridge save while GPUI observes the results. Record the two paths separately. The test helper invokes Undo and Redo via Unity’s menu on the Editor thread, then reopens the saved scene. An unknown result requires reconciliation before another operation.

The second command accepts a verified pair of files saved by Unity. It refuses changed inputs, checks the exact selected instance and the other sibling’s identity in the fixture evidence, and exercises the raw diff, width toggle and local Git merge in a new repository. Check the resulting tree, scene and metadata. A subsequent interactive Unity import of the merged files is a separate verification step. Never put the helper into a production project or the distributed package.

## Forge catalog, texture review and Workspace object retrieval

Use the same disposable pier sample and saved capture as the existing Forge replay. Each output directory must be new. Use the Mac development build with assertions and keep the Git LFS executable on PATH.

```sh
MAGS_CHECK_DRAW=1 python3 -B tools/editor-lab/forge_variants.py "$SAMPLE" "$STILL" "$E/channels" --binary "$MAGS" --tile-only
MAGS_CHECK_DRAW=1 python3 -B tools/editor-lab/forge_variants.py "$SAMPLE" "$STILL" "$E/catalog" --binary "$MAGS" --catalog-only
MAGS_CHECK_DRAW=1 python3 -B tools/editor-lab/forge_variants.py "$SAMPLE" "$STILL" "$E/weave" --binary "$MAGS" --texture-only
python3 -B tools/editor-lab/lfs_transfer.py "$E/transfer" --binary "$MAGS"
cargo test --locked -p studio-core --lib gitops::lfs_fetch -- --include-ignored
cargo test --locked -p studio-mesh --test base_maps -- --include-ignored --nocapture
```

The tile case changes the displayed RGBA plane, compares three repairs and restarts before approval. Check both action bounds, the exact Git change, the original output dimensions and the reopened receipt. The catalog case requires two app processes sharing one new repository. It confirms four separate approvals and one replacement. The texture case creates two UV channels and a patterned embedded base color. The LFS case prepares a local bare repository, uses the installed client and leaves both the real Git environment and working files untouched. The GPU test requires a real adapter and fails on CPU fallback.

For Unity validation, use only a new disposable North Pier lab with glTFast and the existing Forge tests. Run baseline EditMode first. From the texture case's final approval receipt, read the exact committed GLB, verify SHA-256 and place those bytes at the same relative approved model path in the lab. Preserve any previous Unity sidecar. Put the expected lowercase digest in `Library/MagsTexture.sha256`. Add `forge/ForgeTextureTests.cs` to its EditMode assembly and `forge/ForgeTexturePlayTests.cs` to its PlayMode assembly. Use the current `PlayMode/PierPlayTests.cs`. Run with graphics enabled. Inspect `Library/MagsTexture.png`, repeat both suites, then check the attached Editor Console, compile, import identity, EditMode and PlayMode separately. The batch keyboard test uses a temporary settings clone because there is no focused Game view. It cannot establish interactive keyboard behavior.

## Inspect a Music layer, last build and delayed Unity dialog

Run the following with a macOS desktop compiled with debug assertions. Set `APP` to its absolute executable path, `STILL` to a local PNG from your disposable project and `OUT` to a fresh evidence directory. The scripts create marked labs with separate preferences and refuse to reuse their output directory.

```sh
python3 -B tools/editor-lab/music_sources.py "$OUT/music" --binary "$APP" --still "$STILL"
python3 -B tools/editor-lab/music_sources.py "$OUT/music-direct" --direct --binary "$APP" --still "$STILL"
python3 -B tools/editor-lab/run_last.py --binary "$APP" --out "$OUT/last-build"
for phase in delayed untitled identity camera
do
  python3 -B tools/editor-lab/save_as.py "$OUT/save-$phase" --binary "$APP" --case "$phase" || break
done
```

Music uses two local clips with different lengths and original file hashes. Both the Inspector and the cue action should open Detail.wav in Review, show the three-second waveform without autoplay and return to the selected melody layer. The Scene is a saved capture. F5 uses a disposable Studio, a real SQLite build record and an empty macOS app directory. The launch observer stops before the OS receives any request. No player or WebGL server runs.

The dialog fixtures use a simulated Unity peer. Check command identity, receipt count, readiness and heartbeat timestamps in the observations. The camera case also verifies a partially delivered frame on a local binary stream. For Timeline, add `--focus-cycle` to the existing `story_mix.py` replay to require pause on blur and explicit resume. A silent sink measures the decoder and transport only. Keep foreground tests separate from concurrent app launches and preserve the first failing receipt.

### Sustained Scene flight with a real Editor

Use a closed, disposable, already generated North Pier lab. Create an independent, cacheless project named Lab with the current bridge, saved scene and metadata, the empty disposable marker, Assets, Packages and ProjectSettings. Do not copy an open Editor, its Library or any real project. Choose the local 6000.5.10f1 arm64 binary, a GPUI build with debug assertions enabled and a fresh output folder outside the lab. This is a foreground test. Keep the Unity window open alongside MAGS.

1. Run the following commands from the repository root. The observer reads the exact pose retained for each camera render request. It refuses to open a different scene over dirty work.

~~~sh
fly=tools/editor-lab/fly
ticket=$(python3 -B "$fly/check.py" prepare "$lab" --history) || exit 1
"$unity" -projectPath "$lab" -logFile "$out/editor.log" \
  -executeMethod MagsFlyHistory.Observe -magsFlyTicket "$ticket" &
pid=$!
~~~

2. Wait for MAGS_FLY_HISTORY_READY, a fresh AgentBridge heartbeat and a clean North Pier scene. Check the attached PID. Exercise each layout once. Use an isolated HOME, disable global Git configuration, keep streaming enabled and leave the test window in the foreground. The native test selects a slower speed with a scroll event to cover the same small pier over 36 seconds. Omit MAGS_FLIGHT_DURATION for a nine-second diagnostic at the default speed.

~~~sh
python3 -B "$fly/check.py" ready "$lab" --pid "$pid" || exit 1
for mode in home lighting; do
  dir="$out/$mode"
  mkdir -p "$dir/home"
  env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin LANG=en_US.UTF-8 \
    HOME="$dir/home" XDG_CONFIG_HOME="$dir/home/preferences" \
    GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null MAGS_EDITOR=1 \
    MAGS_EDITOR_LAB="$lab" MAGS_EDITOR_START="$mode" MAGS_TRACE_STREAM=1 \
    MAGS_CHECK_INPUT=flight MAGS_FLIGHT_DURATION=4 \
    "$binary" > "$dir/input.log" 2>&1 || exit 1
  grep -q '^MAGS_FLIGHT_DONE$' "$dir/input.log" || exit 1
done
~~~

3. Seal the observation before reporting results. The stop command ends the diagnostic only. Check the Editor state, project file hashes and Console again before closing the disposable Editor. A failed or partial run must remain separate from a fresh run.

~~~sh
python3 -B "$fly/check.py" stop "$lab" --pid "$pid" || exit 1
for mode in home lighting; do
  dir="$out/$mode"
  python3 -B "$fly/flight.py" "$lab" --pid "$pid" --log "$dir/input.log" > "$dir/verified.json" || exit 1
  python3 -B "$fly/paints.py" "$dir/input.log" --minimum-fps 30 > "$dir/paints.json" || exit 1
done
python3 -B -m unittest discover -s "$fly" -p 'test_*.py'
~~~

The pose check matches Unity sequence, capture time and camera acknowledgement to GPUI observations. The paint check counts only distinct byte-changing frames, with one rolling window per millisecond. The threshold check retains its report on failure. It checks each moving phase and the complete hold. Keep the first and last gaps, age, input acknowledgement latency, dropped sequence numbers and peak process memory alongside the minimum frame rate. A changed GPUI paint is a software measurement. Physical input-to-display latency and uniform refresh timing require separate evidence.

## Linked model comparison

Run the signed development build with the local capture helper, which must check the child's exact executable before capturing its window. Give the test a fresh output folder.

```sh
python3 -Bu tools/editor-lab/linked_model.py --binary "$MAGS_TEST_APP" --capture "$MAGS_WINDOW_CAPTURE" --out "$E/linked-model"
```

The fixture keeps both GLB documents identical and changes only the adjacent mesh buffer. It checks camera orbit, zoom, measured geometry, both source hashes and the return to Scene. The two captures show the same camera on Current and Proposed. This is a disconnected review. Unity import, permissions, delivery and approval require separate evidence.

For held panel cancellation, add `--focus-loss` to the disposable Lighting rehearsal in `tool_drag.py`. It checks a real GPUI pane blur, a delayed release at the original hover point, four fresh drops and cold reopen. External window deactivation aborts the replay.
