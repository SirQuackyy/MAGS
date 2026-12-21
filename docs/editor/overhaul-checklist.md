# MAGS desktop overhaul checklist

**14–20 December 2026 · engine-redesign · local development**

The approved backlog has **28 milestones**. All 28 have evidence. M01 has completed the local connection checks. Its failure cases use a synthetic peer. Cross-platform acceptance remains open. The 28 milestone sections below contain 133 locally verified and 42 open action groups. The page, profession and output sections cross-reference the same work from different perspectives. A partial milestone can have a single tested component or a working local flow. The count describes coverage only.

The reference is the graphite and cobalt design. Keep Studio as the default layout inside the flagged editor and preserve the current shell until parity. Place the user’s current work in the center. Put navigation and inputs on the left, properties and decisions on the right, and related files, diagnostics or timing underneath. Use the same project, selection and revision when moving between them.

## Checklist coverage by area

The table counts each action group once. A group can need several platform or device checks. The percentages measure verified coverage. They do not estimate time remaining.

| Area | Milestones | Verified | Open | Coverage |
| --- | --- | ---: | ---: | ---: |
| Asset review, tools, Project and Timeline | M12, M14, M15, M16 | 50 of 57 | 7 | 88% |
| Home, workflows, Merge and Quick Edit | M10, M11, M13 | 14 of 17 | 3 | 82% |
| Workspace, conflicts, cloud and Companion | M17, M18, M19, M20, M21 | 19 of 26 | 7 | 73% |
| Baseline, Unity connection, Scene transport and Play | M00, M01, M02, M03, M04 | 9 of 15 | 6 | 60% |
| Editor state, layouts, authoring, keyboard and QA | M05, M05K, M06, M07, M08, M08K, M09, M09K | 32 of 46 | 14 | 70% |
| Build Profiles, acceptance and rollout | M22, M23, M24 | 9 of 14 | 5 | 64% |
| **Total** | **28 milestones** | **133 of 175** | **42** | **76.0%** |

## Phone and desktop

[Phone workflows, limits and acceptance by feature](phone-parity.md) track Companion build 63 and the earlier review routes. Each desktop task needs a usable phone route. Compare the selected project, role, inputs, cost, preview, result and recovery on both devices. A catalog entry or a plan draft does not establish execution parity.

## What to do first

Complete the editor components and check each changed workflow. Reserve sustained Scene measurements and the combined end-to-end pass for the integrated build. Keep the legacy shell and all existing review and budget gates available throughout.

1. **P0 · Make every proposed change inspectable** (M12 · M14–M16). Open the exact artifact from a tool, task, console or review. Preserve the source, recipe, role, destination, current revision, selected variant and verified files. Separate preview, staging, approval and applying the result.
2. **P1 · Restore the reference layouts** (M05–M09 · M05K · M08K). Match the compact Studio proportions, reflow Playtest and provide a wide Review canvas. Stop moving controls under the pointer. Test keyboard-only and mouse-only operation at laptop and external-display sizes.
3. **P1 · Finish one feature from request to revert** (M10–M13). Track one target from Home through a critiqued Blueprint, worktrees, reviewed variants, final QA, tested candidate and reversible local merge. Keep Quick Edit as the separate one-task path.
4. **P1 · Expose specialist workflows without extra modes** (M14–M16 · M22). Offer task-based workspace presets and contextual tools. Keep the same selection and history when moving between modeling, audio, code and testing. Resolve capabilities before showing actions as available.
5. **P1 · Protect work across devices** (M17–M21). Use one Workspace. Separate Git, archive, checkpoint, device and job receipts. Preview each write and provide conflict recovery. Preserve scope, budget and exactly-once handling across offline transitions.
6. **P2 · Prove platform and migration parity** (M09K · M22–M24). Test every shortcut context, 66 destinations, 191 tool contracts, eight roles, physical displays, native platforms and a signed device. Rehearse install and rollback before switching defaults.
7. **Final · Verify sustained 30 fps with the complete editor** (M01–M04 · M07–M09). Trace the first input, every rolling second and the worst gap. Scrub the Inspector, drag the Scene handles, orbit, fly and change tool layouts. Test split Game separately. Keep stale or uncertain edits from being replayed.

## Checks already supported by evidence

The 17 December desktop checkpoint passed 2,196 locked Rust tests with 20 ignored, 280 GPUI paints and seven native input suites. See the [ledger](ledger.md) for the exact product commit and separate test results. A later fresh local Timeline run passed all 121 cases, including the corrected closed-scene setup. Earlier Editor shutdown stalls remain tracked.

- [x] In GPUI, save, rename, restore, reset and undo a layout change. Swap conflicting Scene keys, save and reopen, and inspect skipped Unity profile rows.
- [x] Use a multi-scene Hierarchy fixture with duplicate names. Retain the selected object when search results reorder and refuse selection when the match disappears.
- [x] Build a disposable Unity Timeline with two audio rates and three signals. Check the actual subject in each frame, reopen the saved scene, inspect the tracks again and verify that the saved files stay unchanged.
- [x] Inspect all six Build Profiles against an attached Editor without dispatching a build. Verify scene order, missing modules and stale epoch denial.

- [x] In two offline desktop windows, browse four Forge approvals on two pages, reject a selection superseded in the second window and return to the correct source. A separate same-revision race produced one commit.
- [x] Show an embedded opaque base-color texture in Forge, compare solid, textured and wireframe views, keep the orbit and verify the approved bytes in the attached Unity Editor.
- [x] In Workspace, inspect one missing Git LFS object, invalidate its review by changing rows, download from a local bare origin and verify the cache with the working file and index intact.

- [x] Inspect saved references and Unity’s direct links before replacing a local Forge model. Verify that all three prefabs and a separately saved scene still resolve to the same imported mesh after replacement and reopening. [Local Unity evidence](ledger.md#impact54)
- [x] Switch UV sets, filter tiled or collapsed faces and run the local mesh auditor under four tier budgets. Pin a tool, restart, navigate from Favorites, remove the pin and reopen from Recent.
- [x] Keep Scene visible while switching between inline, unified and side-by-side code comparisons. Switch between Compare, Before, After and Changed pixels on a reviewed PNG. The local Companion 59 integration passed the simulator build and contract checks. [Device limits](phone-parity.md)

- [x] On Mac, choose **Project → Variants**, compare GLB, PNG or WAV takes and stage a copy. Resume after restart and approve the selected bytes on the named local branch. Check the separate Unity import result in Edit Mode. [Forge evidence](ledger.md#forge53)

- [x] Project on Mac now shows a responsive grid with three sizes, folder navigation, type filters and per-checkout favorites. The offline test reopened the app, found the pinned lantern and unpinned it. The grid and selection refreshed after an external image replacement.
- [x] The dock showed a colored GLB alongside a saved Scene. Pointer input changed the orbit and zoom. Review kept that angle, showed wireframe and returned the new view to Project. The shared playback command controlled a silent WAV only in Project focus. The video test scrubbed a sampled clip, stepped and sought in Review, returned at the same sample and paused on switching to Console.
- [x] The optional saved Scene shows the age of a local capture and identifies it as offline and read-only. A disconnected Mac fixture kept it visible during Review. This does not measure live Scene performance.

- [x] The MAGS branch was isolated from game projects. The original local head and subsequent committed Companion changes are retained.
- [x] Batch EditMode passed two original cases. The updated interactive run passed five EditMode and two PlayMode cases. A live Console response also reached the desktop.
- [x] In the disposable project, two identically named lanterns were picked separately. One drag produced one native Undo. Save and reopen, 100 direct edit/Undo cycles and 50 reconnects have evidence.
- [x] Split Game captured the final HUD, one trigger and nonzero listener samples. Releasing input, pause, step, resume and stop were exercised.
- [x] Image comparison, GLB geometry, WAV waveform, text, GIF frames, macOS video samples and imported Unity thumbnails were tested at different layers.
- [x] A disposable review test kept an unrelated Git edit separate, rejected changed inputs and imported the corrected set once under competing decisions.
- [x] All 66 stable destinations and eight roles are present in the inventory. The last full paint matrix exercised both shells. All 191 tool IDs were listed from the local MCP executable.
- [x] The locked Rust workspace at 4ee36f4812d12519bf5aeeee9505e61c8e0225ed ran 1,515 passing tests with 0 failures and 16 ignored. The Companion contract and unsigned build checks are separate.
- [x] Project Find opened the requested prefab and its Unity thumbnail. Escape restored the search. Console Find opened an existing stack trace and left the scene clean.
- [x] The merge fixture rejected invalidated review evidence and verified the resulting merge commit against its two expected parents.
- [x] Native keyboard and pointer events played a saved storyboard, stepped over a cut and returned from a missing shot. Music mute, solo and all four intensity arrows were exercised with unlinked stems. The controls did not exercise physical audio playback.
- [x] Eight continuous Scene actions produced changed 720p pixels tied to fresh input receipts in the Mac lab. Direct handles and Inspector scrubs were tested separately.
- [x] The 05b768b build kept every rolling second at or above 30 changed paints in both long sessions. The extra renderer test passed all eight docked actions and restored the starting camera image.
- [x] The tool dock moved beside and below the current Scene. A selected lantern stayed available while the tool expanded and collapsed.
- [x] Local Workspace navigation, conflict stages and a verified LFS object passed in an isolated Git fixture.
- [x] Both directions were previewed on divergent cached Git refs. The native fixture also compared three text versions and three textures without modifying the index, working files or LFS object.
- [x] The desktop submission journal held back a duplicate when the acknowledgement was lost across restart and ignored a late receipt for an earlier request. This was a local SQLite test.
- [x] New Companion request, sync and repository tests passed on the Mac. The unsigned arm64 simulator build succeeded. Physical delivery remains open.
- [x] In the offline Mac fixture, Project showed thumbnails and a local Git LFS pointer. Review opened the staged model, its replacement image and a new sound, then returned to the submission with all source hashes unchanged.
- [x] The core rejected an edited destination, a new file appearing after comparison, a missing companion and a repeated approval. Registered tool favorites and recent IDs passed local persistence checks.

- [x] In native Mac Review, switched two GLBs at 72° and 1.15× zoom, checked the measured dimensions, compared 3.00 s and 0.70 s waveforms and returned to Scene with unchanged files.
- [x] In a disposable Git worktree, kept unrelated staged edits separate, recovered a rejected commit and restored a lost SQLite confirmation without replay. Reopened the last import and its included file in a disconnected GPUI fixture.
- [x] Verified 28 local Swift contracts, six JavaScript tests and an unsigned arm64 Companion 43 simulator build.
- [x] Space controls the native audio decoder in focused Review. Left and Right switch versions. A silent WAV held its position while paused, resumed and stopped on switching. Space after returning to Scene did not restart it.
- [x] Two independent audio MCP servers submitted the same filename in separate task worktrees. After Send back and a server restart, the old plan failed, the correction imported once and the other file stayed queued. A separate scheduler fixture allowed one reservation. The live worker start remains open.

- [x] Verified 1,527 locked Rust tests passed with 16 ignored on 46a5c99. The iPhone simulator completed the 73-step route, and the saved layout matched desktop byte for byte.
- [x] Integrated the build 47 line and narration correction without changing the other checkout. Verified unsigned arm64 iPhone and simulator build 48 from the local source archive, including the panel map.
- [x] Verified blocked and ready review handling, stale decisions and uncertain delivery with a local transport. Both workspace and role requirements still apply.
- [x] Tested 33 Swift contract groups, the separate Agent request suite, three artifact groups, six JavaScript tests and 22 offline devlog tests on the combined sources.

- [x] Opened the same model or movie sample in Project and Review while keeping the saved Scene visible. Replayed 50 native observations across two launches in both the integrated and packaged Mac builds.
- [x] Reproduced two ways a project could stay locked after shutdown. Ran all four ownership tests 100 times after both changes. A live worker retains exclusive access.
- [x] Integrated Companion 49 and its recovery recheck correction. Verified the iOS source match, simulator compilation, all eight role inventories and both locked Rust workspace runs. [Results and boundaries](ledger.md#project49)
- [x] Integrated the build 50 guided merge review. Compared the iOS tree and ran the local contract and unsigned simulator checks.
- [x] In an attached Unity lab, moved a referenced prefab and reviewed a material rename in Project. Verified two instance links, clean scene, thumbnail, replacement at the old path and GUID tracking after reopening. [Live and fixture results](ledger.md#project50)
- [x] Integrated Companion 51 and 52. Exercised the native desktop patch, page switching, path filter and clearing pending confirmation in an isolated preview. [Replay and limitations](ledger.md#project51)

## Stop conditions for rollout

The default stream remains 1280 × 720. On the signed P190 candidate, 36 seconds of simultaneous right-click look and WASD each cleared a 43 changed-paint rolling floor in Studio and with Lighting docked. See [flight evidence](ledger.md#enforce-the-scene-flight-frame-floor-with-tools-open--p190). On f4cb3b9, Lighting stayed at or above 39 changed frames per rolling second across eight movements. The longest gap was 88 ms. Display sleep interrupted the Inspector run during Pan. It did not pass. In an earlier full-size test series the Lighting run fell to 20 during Move and the Inspector run held at least 36. The earlier long sessions on 05b768b cleared all 15 actions, with a floor of 37. Every compact run is evaluated separately. Local GPUI paints do not prove physical display timing.

Split Playtest on 44897fd received one confirmation each for Enter, Pause, Step, Resume and Stop. During W, Scene averaged 32.05 new frames per second with a floor of 31. Game averaged 27.7 with a floor of 26. The split test counts fresh frames without comparing image contents. Prior runs verified a trigger, final HUD and listener samples. Capture can stall when Game is hidden.

Of 74 bindings, 70 have partial Mac input evidence. The other 4 have exclusion, wrong-focus or disabled-state checks only. Coordinated Workspace writes, full conflict recovery and independent service receipts still require the redesigned flows. Live cloud, a signed phone, native Windows and native Linux remain open.

## All 28 work items

Each empty box needs a demonstration. The acceptance line is the original handoff test. Later design proposals are separated below.

### M00 · Baseline and preservation

**Partial** · Depends on the initial read-only audit · Reference pages 01–16

The Mac checkout, local Companion updates, remote heads and sibling worktrees were checked. Disposable labs use signed Unity 6000.5.10f1 arm64, URP 17.5 and Input System 1.20. Batch and live evidence are separate.

- [x] Reconcile the upstream main changes and the local mobile workflow commits in an isolated worktree. Keep stale decisions parked, guard daily quotas and preserve the desktop retry and merge checks.
- [ ] Repeat the baseline on every target OS and preserve a clean candidate snapshot before migration.
- [ ] Capture the remaining historical UI stalls with the same request traced across both processes.

The P157 macOS regression preserved a pending approval while an unopened project database was held by a reader. The signed desktop opened a fresh disposable project, exercised the Camera still control and recovered at the longer observation after a held reader. See `pass100/workspace-db-open-p157/verified.json`. The historical first-open error is still unassigned.

**Acceptance**  Clean baseline report, 66 tab comparison, tool/role inventory, failing tests separated from regressions.

**Evidence**  pass97/parity.txt · pass97/swift63.log · baseline-live.ndjson · batch.xml · role-inventory.json

### M01 · Connection diagnostics

**Mac checks complete · Live control and simulated faults** · Depends on M00 · Reference pages 02,06

Protocol 1 heartbeat, ping, graph, still, Console, tests and Play control reached the marked project. GPUI received Console and live EditMode responses.

- [x] Reproduce a stale heartbeat after a delayed native Save As. Verify a second 24-second dialog completes with one save and one refreshed snapshot. Confirm cancellation separately without another write.
- [x] Exercise wrong project, stale heartbeat, busy, unsupported command, a same-process epoch change and a PID restart through native GPUI with a synthetic protocol-1 Editor.
- [x] Retain UTC request timelines after a timeout, including the last confirmed step and desktop receipt. Reconnect to a delayed outbox reply or a separate terminal receipt without a second Undo.

**Acceptance**  Show timestamps through UI receipt. Simulate stale heartbeat, busy and wrong project. No batch fallback on gestures.

**Evidence**  pass100/history-c.log · pass100/history-c/receipt/report.json · pass100/history-c/receipt/recovered.json · pass100/unity100/rejection.log · pass100/components-b/result.json · combined64/nav69/missing-beat/input.log · combined64/nav69/resumed-beat/input.log · combined64/nav69/chooser2.log · input-c.log · legacy1.log

### M02 · Live Scene frames

**Partial** · Depends on M01 · Reference pages 02,06

In P190, two attached macOS runs held right-click while pressing WASD and turning the camera for 36 seconds each. Studio and Scene with Lighting docked each delivered at least 43 changed 720p GPUI paints in every rolling second. The subsequent 660-second Scene handle sweep and the separate 578-second Inspector sweep both passed on the same signed build. Their minimums were 34 and 40 changed paints in a rolling second. The original scene and prefab files matched after both runs. These results cover a 47-object disposable Unity project. Heavy-project, mixed-display and physical timing checks remain open. Split Game was measured independently and fell below 30 fps. See ledger P190–P191 and the sustained Scene measurement.

The default stream remains 1280 × 720. On f4cb3b9, Lighting stayed at or above 39 changed frames per rolling second across eight movements. The longest gap was 88 ms. Display sleep interrupted the Inspector run during Pan. It did not pass. In an earlier full-size test series the Lighting run fell to 20 during Move and the Inspector run held at least 36. The earlier long sessions on 05b768b cleared all 15 actions, with a floor of 37. Every compact run is evaluated separately. Local GPUI paints do not prove physical display timing.

- [x] On a disposable Unity project, hold the right mouse button while moving and turning. Match GPUI frame observations to Unity camera poses. In the earlier pass97 runs the lowest rolling second contained 38 changed paints in Studio and 40 with Lighting open over two 36-second holds. Keep the broader performance gate open.
- [ ] Investigate intermittent stalls and repeat with a large animated hierarchy. In the 11-minute macOS run with 768 extra renderers, P197 Look fell to 19 changed paints in one rolling second. In the P201 buffered trace repeat Look reached a floor of 44, and the other six non-Fly actions stayed at 39 or higher. Fly stopped recording motion after about 32 seconds despite continued frame delivery. Both runs failed the combined motion gate and restored the fixture. The P204 instrumented repeat stayed at 40 or more changed paints in every rolling second for 374 seconds and preserved Fly ownership through release. Longer recurrence testing, simultaneous turning and movement under load, an animated hierarchy and physical timing remain open. See [P204](ledger.md#trace-camera-input-ownership-during-the-loaded-scene-sweep--p204). See [P197](ledger.md#stress-scene-motion-with-768-extra-renderers--p197) and [P201](ledger.md#repeat-the-loaded-scene-motion-run-with-buffered-trace-delivery--p201).
- [ ] Verify mixed DPI, minimization, occlusion, color, orientation and project switching. Measure physical input to display latency.
- [x] Retain Still and Open in Unity for legacy and unsupported peers. Reassess split Game independently.

On X, 32 GPUI observations kept Scene read-only for legacy, saved, missing and retired peers. These simulated peers checked handoff routing with OS activation suppressed. The earlier live macOS K68 run confirmed one foreground change to the same attached Unity session after two presses. W measured Game separately from the Scene camera. The final HUD appeared only in Game, and both views fell below 30 fps. Physical input latency and cross-platform activation remain open.

**Acceptance**  Record 720p timing, memory, color and orientation. Cover Unity, resize and switch tabs. Demonstrate a labeled fallback.

**Evidence**  pass100/still-xb.log · combined64/nav72/studio73a-open/verified.log · pass100/split-helper/w-current-visual-only.json · pass100/split-lab/rates.json · pass100/still-wb.log · pass100/split-helper/retained-wb-and-historical.json · pass100/flight118/mixed4/poses.json · pass100/flight118/motion-summary.json · pass100/flight118/home/paint-exact.json · pass100/flight118/lighting/paint-exact.json · pass100/flight118/fly2/result.log · pass100/flight118/fly-guards/result.log · pass100/north116/fly/result.log · pass100/north116/fly-guards2/result.log · pass97/flight99/home/verified.json · pass97/flight99/lighting/verified.json · stream.log · soak.log · recheck.log · overnight/soak-01 · overnight/idle-short.log · overnight/watchdog-90 · overnight/recovery-120 · overnight/recovery-repeat-120 · overnight/isolated-120/summary.json · overnight/extended-dock/target.json · scene30/handles2/report.json · scene30/press1/report.json · scene30/final-motion/report.json · scene30/motion12/report.json · scene30/endurance/handles/report.json · scene30/endurance13/summary.json · scene30/endurance15/summary.json · scene30/docked15/report.json · scene30/load15/report.json · scene30/docked17/report.json · scene30/docked16-inactive/visibility.log · scene30/measurements23.json

### M03 · One reversible edit

**Partial** · Depends on M01 M02 · Reference pages 02,11

Two identically named non-collider prefabs were picked separately. Fifty pointer moves yielded one rotation and one Unity Undo. Cancellation, redo, prefab overrides, stale edits, external Light changes and save/reopen were exercised. Both Create Child shortcuts changed the correct parent, each reverted with one Unity Undo. Project focus prevented creation. On the Mac lab a long Scene drag committed one translation. Ctrl+Z restored the exact selection and clean state. Escape cancelled separate rotation and scale drags.

- [x] Observe Unity menu Undo and Redo on the same saved ID in the inactive GPUI window. Save through the bridge, reopen and verify both prefab instances.
- [x] Repeat with a foreground GPUI pointer drag. Cover unsaved scenes, parent changes and reload during drag. The save after Redo used a separate checked bridge operation. Foreground Ctrl+S remains a keyboard check.
- [x] Check independent edits during the gesture and confirm foreign Undo groups are never collapsed. In attached Unity EditMode, cancellation preserved a competing Inspector edit. A new successful drag and the independent edit each required their own Undo and Redo. Retested with a pending record, a flushed record and a substituted revision.

Early foreground runs stopped before a press, on a delayed read and after four preview samples. The Y run recorded 50 distinct proposals, one Begin and one Commit. Unity’s menu Undo and Redo changed the same saved non-collider from 25° to 0° and back to 25° in the active GPUI window. The sibling stayed unchanged. The foreground check then lost the live Scene before confirming Save. Two fresh Unity reads found revision 10 dirty, no pending command and the original scene bytes. One revision-bound bridge Save persisted the exact rotation. Reopen confirmed all 47 objects and a clean scene. This is separate from proving Ctrl+S on the same uninterrupted run.

Two attached EditMode cases covered unsaved temporary handles, real domain reload, expired tokens and denial of an earlier epoch. The attached 355-case suite included reparent, ancestor-transform and selection-change refusals in PreviewDragIsolationTests.

A subsequent live Mac run completed the full foreground sequence. One 50-move drag, Unity Undo, Redo and one Ctrl+S left the selected lantern at 25°. A fresh project then imported the saved scene with the same 47 IDs and no extra write. Both Editors closed normally with clean Console checks.

**Acceptance**  Selection matches. Exactly one Undo, correct redo, cancel, save, reopen, stale revision rejection and prefab override.

**Evidence**  pass100/m03-ac/replay/verified.json · pass100/m03-ac-import/verified.json · pass100/m03-action-y.json · pass100/m03-y/replay/input.log · pass100/m03-y/reconciliation.json · pass100/m03-y/reconciled-exit.json · pass100/m03-w-reload/verified.json · pass100/hierarchy355/verified.json · pass100/m03-w/closing.json · pass100/m03-w-b/closing.json · pass100/north108/EditMode.json · pass100/north108/sources.sha256 · scene58/fourth/verified.json · scene58/fourth/input.log · scene58/merged/verified.json · picking-final.log · persistence3.log · input-c.log · final9-child.log · scene30/handles2/input.log

### M04 · Real gameplay and transport decision

**Partial** · Depends on M02 M03 · Reference pages 06

Split Playtest on 44897fd received one confirmation each for Enter, Pause, Step, Resume and Stop. During W, Scene averaged 32.05 new frames per second with a floor of 31. Game averaged 27.7 with a floor of 26. The split test counts fresh frames without comparing image contents. Prior runs verified a trigger, final HUD and listener samples. Capture can stall when Game is hidden.

On the latest disposable Editor run, one background PlayMode keyboard test missed movement while other GPUI windows ran. Three isolated reruns passed. The separate live bridge probe crossed the trigger, released the device, paused, stepped one frame and stopped. Hiding Game left one Game frame in three seconds while Scene continued. Restoring it delivered 80 Game frames over the next three seconds. [Evidence and open questions](ledger.md#project51)

In the W split run, the player moved from Z −2 to 3.28 and the listener received nonzero samples. The Editor observer never saw W held. This remains a failed input check. During movement, both streams averaged 25.97 fps, each with 23 paints in the slowest rolling second. Scene and Game capture-to-paint p95 were 81 and 113 ms. These timings exclude physical input and display latency.

A separate X run observed the player’s Dynamic input buffer. It recorded 38 held samples and 135 releases or absence samples, one trigger crossing, nonzero listener samples, a Game-only counter and Step from 1259 to 1260. Scene and Game averaged 32.20 and 28.32 fps during a 1.801 s movement interval. The lowest rolling seconds were 28 and 25. The corresponding p95 frame ages were 77 and 47 ms. These software measurements leave sustained 30 fps, human input latency and audible playback open.

- [ ] Reproduce keyboard input during focus changes and compare isolated and concurrent runs. P191 met the matched 30 Scene + 15 Game rolling paint target after focus and during movement. Scene fell to 21 during activation. Compare the same frame with Unity and measure p95 physical display latency. See `pass100/render-load-p197-native/split-p191-rescored.json`.
- [ ] Test physical sound, gamepad, mouse, blur, hidden Game, reattachment mid-play and unsupported input. Decide whether to promote the transport.

On the attached Z build the split player entered Play, received a virtual W press and release, crossed one trigger, paused, advanced a single frame, resumed and stopped. Unity observed a nonzero listener signal. Both views dipped below 30 fps. Physical audio and hardware controls remain open.

**Acceptance**  Video, timings and play trace show one trigger and no input leaks. Set tested capability flags and revise estimates.

**Evidence**  pass100/split-event-z-lab/verified.json · pass100/split-event-z-lab/rates.json · pass100/split-player-lab/verified.json · pass100/split-player-lab/rates.json · pass100/split-lab/failure.json · pass100/split-lab/reconciliation.json · pass100/split-lab/rates.json · pass100/split-helper/w-current-visual-only.json · visibility2.log · audit-play.log · pier-play.mp4 · overnight/final9-hud.result · dock3-split.log · scene30/split-comparison.json · final16-split.log · final16-replay.log · scene30/ruler24-rate.json

### M05 · Editor state and commands

**Partial** · Depends on M00 · Reference pages 01–16

The opt-in GPUI editor reuses StudioApp, project routing, Tokio and the existing scheduler. Legacy and live-stream switches remain independent.

- [ ] Scope all asynchronous results to project, worktree, session and cloud binding. Change projects while calls are active.
- [ ] Verify one scheduler, one account session and one delivery for each action. Retain selection and drafts during panel moves.

A delayed Knowledge response arrived after switching from Beta to Alpha and back to Beta. The old field entity could no longer accept the result. The current note and query survived. This checks a local binding change with simulated responses. It does not establish account or remote job isolation.

Two disposable Studios exercised project switching and stale workflow controls. These local tests do not cover phone or account changes.

The desktop now drains pending reads during teardown. The signed AV fixture exited cleanly after the second Light selection, with all 394 project files unchanged.

**Acceptance**  Project switch drops stale results. Existing UI still works. No duplicate scheduler or account sign-in.

**Evidence**  pass100/independent-av-root.log · pass100/inspector-av/verified.json · pass100/picker-am.log · pass100/keys-owner-am.log · pass100/events-am.log · pass100/retry-am.log · pass100/projects-af/verified.json · matrix5.log · set-workspace.log

### M05K · Keyboard registry and editing

**Partial** · Depends on M05 · Reference pages 01–16

Menus, command search, tooltips and editor input use a shared registry. Text history, simulated composition, profile overrides and compatible read-only Unity bindings have local evidence.

- [x] Search by command or current shortcut, use mouse and keyboard filters, keep a marked input separate and discard a pending swap.
- [x] Edit shortcut drafts, swap conflicting bindings, protect Undo, discard, save, restart and reset. Import supported Unity rows and list individual skipped rows without changing the source profile.
A native Mac replay opened the command palette with Cmd+K and clicked over an underlying Music layer action. The open palette absorbed the click and the selected stem stayed the same after Escape. A filtered palette result also remained clickable. See pass100/music-dock-p16/verified.json.

- [ ] Exercise actual IMEs, non-US layouts, reserved chords, modal precedence and a second focused window on each OS.

The AZ native tab cycle and direct panel keys passed. A conflicting test for remapped panel keys failed on AZ. BA checks both inherited and explicit bindings, duplicate assignments and cancellation. Native verification of BA remains open.

The new column shortcut yields to saved custom bindings. The corrected shortcut ownership test passed in the locked workspace. Native hardware and alternate layouts remain open.

**Acceptance**  One invocation per key, correct field history, role and OS restrictions, discoverable shortcuts and profile persistence.

**Evidence**  impact54/studio100bd-tests.log · pass100/column-bc.log · pass100/tab-cycle-az.log · pass100/direct-keys-az.log · impact54/studio100ba-tests.log · combined64/studio68/shortcut_find.log · combined64/keyboard/second-replay.log · text1.log · profile-schema.log · test-float.log

### M06 · Docking and layouts

**Partial** · Depends on M05 M05K · Reference pages 02,06,15

Studio, Playtest and Review support resizing and restore. Three groups detach, reattach and restore. Four-window recovery passed at 2× with a simulated missing display. Lighting, Materials, Review and other tools can occupy a resizable side or lower dock while the Scene and current selection stay available. Expand and return without closing the tool.

- [x] Reopen a damaged layout from a verified backup. Swap the side panels, undo a divider drag, reattach a floating panel and restore the named layout. Display Hierarchy and Tools together and navigate to Lighting without hiding Workspace.
- [x] Remove a saved layout through an explicit confirmation. Check keyboard selection, cancellation, restart and layout-only Undo in the Mac fixture.
- [x] Support arbitrary tabs, splits, edge and center drop targets and separate Scene and Game windows.
- [x] Save named copies of Studio, Playtest or Review geometry, tool placement and floating bounds. Reopen by keyboard, rename, reject duplicate names, reset and undo a picker change independently of Unity Undo.
- [x] Migrate saved layouts, move tabs by keyboard across the supported pane groups and preserve state across changed external files and interrupted writes.
- [ ] Check per-project recovery of all preferences at 1×, mixed DPI and physical display loss.

A locally signed test copy restored a real floating pane after restart and redocked it by keyboard. The layout lock now releases explicitly on normal completion, recovery and early return. This preserves the stale-window check while another process starts.

Edge docking and separate Scene and Game previews are available behind the editor flag. The signed Mac replay transferred Lighting across four edges and between two dock groups, center-tabbed Materials, rejected duplicate and stale drops, cold-restored both groups and reopened the named Art desk layout with Materials frontmost. The saved Scene stayed visible. Physical monitor recovery remains open. See [P200](ledger.md#recheck-dock-tab-transfer-and-inventory-on-the-signed-macos-build--p200).

With all four custom groups in use, a single-tab dock can move to another edge and keep its saved identity. P296 moved Lighting from above Scene to its left and restored the exact split after restarting the signed Mac app. See [P296](ledger.md#move-a-single-tab-dock-at-capacity--p296).

Dragging an inactive tool into an occupied dock keeps the destination's visible tool, including after a cold restart. Native Mac input verified this with Lighting, VFX and a visible Scene still. See [P351](ledger.md#preserve-the-visible-tool-when-moving-another-tab--p351).

The compact tab storage reopened the existing four-dock workspace and preserved the split, tabs and Scene after a real drag and cold restart of the signed Mac app. See [P360](ledger.md#restore-an-existing-four-dock-workspace-after-storage-compaction--p360).

Any of the pinnable tools can use a custom dock. The signed Mac app moved Physics FX to a fifth dock beside Scene and restored all five positions on restart. A narrow window folded the dock tabs and widening it recovered the saved layout. Disk tests exercised all slots across all three presets and 24 named layouts. See [P361](ledger.md#split-a-fifth-dock-beside-scene-and-restore-narrow-layouts--p361).

Native Mac tests at 0246c102 moved Lighting to all four edges around a saved Scene, cancelled outside and reopened. Two center drops retained Lighting and Materials, rejected a duplicate and reopened the named Art desk layout. Scene and Game monitors passed 21 input probes over 13 states, including Escape and a cold restart. Physical monitor removal remains open.

Detached Scene and Game windows reopened at their recorded positions and independent sizes in a native Mac test with 13 states and 21 input probes. A changed project or a mismatched owner withholds detached frame paints. The lab used a saved Scene and an offline Game. Physical display loss remains open. P218 repeated the cold and named restore on a signed build. Escape closed Scene in the waiting state while the old still remained cached and hidden. See [P218](ledger.md#close-a-detached-preview-while-its-owners-project-is-unavailable--p218). P220 verified distinct default window origins, independent sizes and exact saved positions on the signed Mac lab. See [P220](ledger.md#give-detached-previews-separate-default-positions--p220).

Named layout snapshots now restore the front tab independently in each dock. Locked desktop tests covered reload, mode isolation, stale placement, and loading records written before this field existed. P205 verified a cold launch with Materials frontmost, a cross-panel move and named restore. P207 verified keyboard movement, layout Undo and the front tab after restart. See `pass100/layout-pages-p205/cross/result.json` and `pass100/motion-return-p207/keys/result.json`. Physical monitor changes remain open.

Tools can keep Scene visible above a separate Project and Console row. The signed Mac replay verified the full-width row, Console shortcut, resized height, layout Undo, named restore and cold restart across 40 observations. See [P222](ledger.md#restore-the-project-and-console-row-with-scene-visible--p222).

A new Tools column keeps Scene visible next to Materials. Native input covered 19 save and 35 reopen observations. A separate horizontal tools replay stopped on an owner change before opening the palette.

The native tab-order case and a separate restored-pair run passed including a cold reopen. Tool column persistence passed independently. Activation loss interrupted a keyboard movement case.

Tool tab cycling, direct keys and edge docking passed in the disconnected macOS desktop. Reopen, one tab-order run and the external layout writer interrupted before completion. The layout guard preserved the backup.

Tool-row persistence passed a fresh save and reopen after two interrupted attempts. The earlier tab-order and external layout writer tests remain failed until independently rerun.

Native input rejected an outdated layout backup, kept the draft, canceled without writing and verified a fresh explicit save with its backup. A separate tool-row save and cold reopen passed. The tab-order case stopped when the test window lost activation during a held move.

A fresh native tab-order replay passed all four edge drops, an outside cancellation, placement preview, keyboard movement, cancellation, layout Undo, cold reopen and named restore with Scene visible. Held drop ownership now expires on main pane blur and window deactivation. The new delayed release sequence is a separate check.

The first delayed-release replay stopped after a pane blur because the measurement still contained a previous drop surface. No late mouse-up was issued. The tab-order replay separately stopped on window deactivation. The successful earlier tab-order case is specific to BI.

The pre-fix replay reproduced a drop surface reported after pane blur. The harness stopped before issuing the delayed mouse release. Tab key and pointer checks remain independent of that failure.

The first run cleared the drop targets on blur and rejected a release at the previous hover location. All eight focus observations retained the same layout and preferences. It subsequently stopped on external window deactivation during an unrelated right-side drop.

The fresh replay of the same signed local executable passed pane blur, return and delayed release, outside cancellation, all four valid drops, a fresh process and restored Lighting below Scene. Neither the project nor its saved Scene changed. The overlay still needs a visual pass to keep its edge labels clear of the dragged title.

Lighting and Materials tab ordering, layout Undo and reopen passed in a separate fresh replay after the initial run stopped on external deactivation. Both used the same local executable. No changes were made to the project.

**Acceptance**  Round-trip layouts. Reset corrupt data. Restore offscreen panels. Verify keyboard flow, 1x and 2x DPI and click targets.

The 850-point replay verified stacked docking, cancellation and reopening with Scene visible. At full width, all five destination labels remain readable while a drag is held. The preview uses a saved Scene frame.

Saved tool tabs now reorder by pointer within the existing strip. The native replay kept Scene and the active tool visible, rejected a release after blur and restored the new order after restart.

Native cross-dock replay moved Lighting into the right pane while keeping Scene visible. It rejected a drop after focus loss, reopened both ordered tab groups and restored the earlier named layout. The disk recovery tests verified a two-dock backup and refused stale writes.

Manage Layouts now previews both docks before a keyboard transfer. Native input verified cancel, apply, restart and named restore. The locked macOS test suite also passed 24 forced writer terminations across staged writes, sync, installation and publication of the primary, backup and damaged copy. External file changes remain guarded by the saved revision.

The native project-scope replay used one disposable user profile for two projects. It saved separate preferences, reopened the first project and restored its named layout while the other project's file and the previous global settings stayed unchanged. P272 also saves the selected Project or Console tab per preset and inside named layouts. Locked tests cover old preferences, a same-preset named restore and two separate projects. Signed macOS input saved Console, switched to Project, restored Console from the named layout and confirmed Console on a cold restart. The independent check matched both stored preferences. See pass100/layout-lower-tabs-p272/mac/verified.json.

Named layouts also remember the active pinned tool. The picker shows which tool opens. The saved Art desk layout reopened Materials below a visible saved Scene after a cold start. Both ordered docks survived a cross-panel pointer move, an expired drop and a fresh process. The old snapshot format restores geometry without a saved tool. A separate keyboard replay previewed, canceled and applied a cross-dock move, then restarted and restored the same active tool. See pass100/named-active-tool-p04/cross/result.json, keyboard/result.json and restored.png-small.png.

Studio now has a Lower dock for pinned tools. With the lower row open, tools can move among Tool, Context and Lower through the tab strips or Manage Layouts. The active Lower tool and Project/Console exchange positions so that neither needs to cover Scene. If the lower row is hidden or too small, its tool tabs remain accessible from the main tool area. Native pointer input moved Lighting to Lower, rejected a release after focus loss, cold-reopened the saved group, and applied the prior named layout. The replay used a saved Scene capture and a disposable workspace. A separate native resize folded the row at 760 points and reopened it at 1310 points with Lighting and Scene visible. The stored layout bytes and revision stayed unchanged. See pass100/three-docks-p05b/lower-verified/verified.json, lower-cold.png-small.png and pass100/lower-resize-p05d/verified.json.

Studio now supports nested splits among Scene, Tool, Context and Lower. Manage Layouts previews the selected split, and the active divider can be resized in place. An optional tree in the existing layout stores the pane order and ratios. The automatic arrangement remains the default for old preferences. Native input moved Lighting above Context beside Scene, resized the divider, canceled a resize on focus loss and reopened the committed layout in a fresh process. A pointer drop then placed Lighting left of Context, where both panes had usable widths and Scene stayed visible. A separate 850-point replay used the automatic top and bottom drops while preserving the custom tree and named shelf. See pass100/nested-docks-p06f/verified.json, split-drop.png-small.png and pass100/nested-docks-p06g/recheck/verified.json.

Manage Layouts can split an eligible tab into one of four extra dock groups. A signed macOS replay previewed the split, committed it, reopened it in a fresh process and folded and unfolded it without touching the stored arrangement. A separate native replay dragged Materials into Lighting’s new dock and kept the split tree and named shelf unchanged. These cases used an offline saved Scene. See pass100/extra-docks-p07/layout-verified.json and pass100/extra-docks-p07c/drag-verified.json. Dragging a tab to a fitted pane edge now creates a split. The native test canceled one attempt, then dropped Lighting to the left of Scene and reopened the same split in a fresh process. Tab-strip transfers still work. See pass100/tab-edge-p08/verified.json and center/drag-verified.json. User-created docks can now open in native windows. The same page can switch tabs in place, return to its split and resume the saved active tool and window bounds after a fresh launch. See pass100/floating-docks-p09c/verified.json. The existing tab-switch and tab-reorder shortcuts follow the owning window. Native input covered both directions, repeated the docked shortcut, verified that the main window and a focused text field did not consume the detached shortcuts, and reopened the changed order. See pass100/tool-window-keys-p10/verified.json. Lighting and Materials now keep interactive previews in separate docks beside Scene. Either pane can open its full controls while the other retains the current preview. Native macOS input verified A/B and map selection across both docked panes and a floating Lighting pane. See pass100/parallel-tools-p11/verified.json. VFX contact sheets and individual frames can also stay in a separate dock, with the selected sample carried into the full VFX page. The native offline replay matched samples 3 and 8 to their captured image and retained the time and particle count. See pass100/vfx-dock-p12b/verified.json. Simultaneous authoring controls, other tool previews and physical display recovery remain open.

The real preference writer passed process-termination recovery for both preset layouts and named layouts containing custom dock trees, floating bounds and active tool IDs. The macOS fixture killed 48 writer subprocesses across first save, update and repair. Each reopened primary and backup was checked independently and a subsequent save succeeded. See pass100/layout-durability-p13/verified.json. The wider migration acceptance remains open.

On macOS, a pinned tab can move between the main workspace and a detached dock. The destination highlights while the pointer is held over its tab strip. Native input moved Materials into Dock 1 alongside Lighting and VFX, rejected a release over the workspace body, reopened Materials in the same bounds and order, and moved it back to the main Tool dock. Moving the last tab out closed the empty dock and removed its saved placement. The primary and backup stayed byte-identical on cancellation. See pass100/cross-window-p14h/verified.json, reopened-detached.png and returned-main.png. A separate native drag moved VFX from Dock 1 into Dock 2 beside Cutscenes while Lighting stayed active. Mixed-DPI monitors and cross-window input on Windows and Linux still need verification.

The larger-dock build accepted Lighting as the eighth tab and placed it seventh with the keyboard. The same saved layout reopened byte for byte in a fresh process. The latest cross-panel pointer replay also passed late-release rejection, cold reopen and named restore. Process tests terminated the actual layout writers at 48 publication points covering first save, update and repair across both stores. Native input separately verified stale backup rejection and two private project scopes. See pass100/layout-sweep-p38/verified.json and pass100/full-dock-p38/seventh-preview.png.

Synthetic monitor checks now cover a floating pane straddling two displays, stable equal overlaps, disconnected displays and an offscreen title bar. Reordering the reported displays does not change the chosen bounds. A physical mixed-DPI check remains open.

**Evidence**  pass100/tab-order-bl/move.log · pass100/tab-order-recheck-bl/result.json · pass100/tab-order-recheck-bl.log · pass100/dock-blur-recheck-bl/result.json · pass100/dock-blur-recheck-bl/move-blur.log · pass100/dock-blur-recheck-bl/reopen.log · pass100/dock-blur-recheck-bl-capture.log · pass100/dock-blur-bl/move-blur.log · pass100/dock-blur-bl/drag.png-small.png · pass100/dock-blur-bk/move-blur.log · pass100/dock-blur-bk.log · pass100/dock-blur-bj/move-blur.log · pass100/tab-order-bj/tabs-pair.log · impact54/studio100bj-tests.log · pass100/tab-order-bi/result.json · pass100/tab-order-bi.log · pass100/tab-order-bi/tabs-order.log · pass100/tab-order-bi/tabs-order-cold.log · pass100/layout-stale-bh.log · pass100/row-bh/verified.json · pass100/tab-order-bh/move.log · pass100/row-bg/verified.json · pass100/row-bf.log · pass100/tab-order-bd.log · pass100/layout-stale-bd.log · pass100/tab-cycle-bd.log · pass100/direct-keys-bd.log · pass100/edges-bd.log · pass100/row-bd.log · pass100/tab-order-bd.log · pass100/layout-stale-bd.log · pass100/tab-order-bc.log · pass100/dock-tabs-bc-run.log · pass100/direct-keys-bc.log · pass100/column-bc/verified.json · pass100/column-bc/tools-column-reopen.png-small.png · pass100/row-bc.log · pass100/tab-order-az.log · pass100/layout-stale-az.log · pass100/dock-tabs-az-run.log · pass100/tabs-az-disk.json · pass100/views-at/result.json · pass100/dock-tabs-at-run/result.json · pass100/dock-tabs-as-run/result.json · pass100/views-as/result.json · pass100/dock-tabs-as-run/tabs-cold-visited.png-small.png · pass100/tool-drag-aq-run/move.log · pass100/layout-wb.log · pass100/w-layout-lock-recheck.log · pass100/layout-storage-proof-x.log · pass97/layout98b.log · pass97/rail98b.log · combined64/studio66/layout_library.log · combined64/layouts64a-replay.log · dock2.log · recover3.log · scene30/input2/input.log

### M07 · Session recovery

**Partial** · Depends on M04 M05 · Reference pages 02,06

Shutdown now waits for background polling tasks to stop. The last Studio owner explicitly releases the scheduler lock even if another file descriptor remains open. The 400 repeated local checks cover a live worker, a duplicate descriptor, immediate recovery and the legacy desktop guard. See [the recovery evidence](ledger.md#reopen49).

The Scene worker and direct Project and lighting panels now share an outstanding-write check, even without a history subscriber. Reconnecting must reconcile the original receipt. Old and new packages were swapped in the lab. Fifty reconnects preserved the session and selection. A wrong owner, stale epoch and lost commit receipt were exercised. Losing the camera mid-drag now releases the gesture. A fresh begin succeeded without waiting for timeout. Three forced receiver suspensions recovered with fresh frames, bounded attempts and no edit replay. The upgraded Mac bridge negotiates camera deltas, geometry previews and selection projections independently. Old wire 2 and the original protocol 1 still have fallbacks.

Direct Terrain builds now validate the attached Editor identity and use the shared receipt barrier. A mailbox fixture held a picked-up build, refused a second build and a Scene commit, and cleared the hold from the original receipt without republishing either action. The disposable Unity Editor also rejected a stale build and published matching full and minimal receipts. The original macOS fallback test kept the Scene and destination controls visible and wrote no files when the older bridge lacked the safe build capability. The signed macOS app also showed the injected receipt hold before a successful dedicated-scene build in the real Editor. A separate signed launch added a second Terrain to that same saved scene, preserved the first TerrainData and produced no new Console errors. See [the Terrain receipt and destination evidence](ledger.md#guard-terrain-builds-with-the-shared-unity-receipt-barrier--p124).

- [ ] Add desktop reconciliation for every timed-out operation. Disable writes until the outcome is known.
- [ ] Repeat under package import, compilation, teardown, domain reload and interrupted migration. Validate Windows IPC and authorization.

Restore review compares the original and saved files, including UTF-8 line, binary offset and mode-only differences. File order and losses-first review use the same selected restore point. A stale local journal still needs a fresh native run.

**Acceptance**  Old bridge works with reduced features. Pass 50 reconnects, dropped acknowledgements, import, reload and unauthorized session tests.

**Evidence**  pass100/restore-details-proof/results.log · pass100/restore-details-proof/python.log · pass100/journal-az.log · reconnect2.log · lost-ack.log · migrate-old.log · migrate-new.log · overnight/interrupt1-check.log · overnight/final9-interrupt.result · scene30/nav-old-wire2.log · scene30/migrate11-preview.log · scene30/drag-release.log · scene30/verify15-migration.log · scene30/migrate16.log

### M08 · Scene authoring

**Partial** · Depends on M06 M07 · Reference pages 02,11

On 17 December the fresh attached North Pier suite passed 348 EditMode tests, including 14 filtered Inspector cases. Component edits now validate supplied pages before Undo. A changed Editor revision retires a pending offer even when the component stamp is unchanged. Script flag sets remain in Unity. Earlier bridge versions without single-choice proof keep readable values and disable enum writes.

A live Scene matched the selected lantern silhouette to its camera projection in seven observations. A 23-step handle replay covered local and global axes, center and pivot, and a non-uniform parent. Four binary frame layouts negotiated successfully. This does not cover mixed-DPI hardware or every renderer. See pass100/north101/outline.

The live hierarchy, mesh picking, Frame, transform fields, increment rotation, light intensity, creation, duplicate and explicit Save are partially wired. A direct bridge stress run restored 100 of 100 edits. Filtering, sibling labels, additive scene headings, branch navigation and double-click Frame were added. Only the two-lantern path has live keyboard evidence. The hidden camera supports orbit, pan, dolly, look, fly and reset. Projected W, E and R handles and Inspector scrubbing show non-serialized mesh copies during the drag. Unsupported selections update on release.

In an attached Editor, filtering the Hierarchy to two identically named lanterns, then Shift-selecting, compared exactly those instances. The Inspector marked X and Z as mixed. Ctrl and Cmd toggles and a separate Unity readback matched the selection. This covers comparison only.

Two same-named prefab lights can be reviewed together. A live nine-click replay canceled the first review, disabled the exact pair once, then restored both with one Ctrl+Z. Unity confirmed a clean scene and unchanged source files. The combined suite covered ancestor visibility and picking locks. General edits across mixed component types remain open.

- [x] Compare a Light intensity override with its prefab source on the second of two lanterns. Cancel, confirm a single-field revert, then undo the revert and the original change separately. Recheck the ordered hierarchy, source files and clean scene.
- [x] Group loaded scenes, fold and unfold, filter by scene and ancestor, reveal parent and selection, and preserve identity across reordered results in a protocol fixture.
- [ ] Verify handles under non-uniform parent transforms, clipping and mixed-DPI resizing. Add selection outline, multi-select and scene header controls.
- [x] Rename one selected prefab instance through F2 and the attached Editor, cancel a draft, Undo, Redo, save and reopen. Check the same-name sibling, pose, overrides and scene identity.
- [x] In the disposable Mac lab, verify Follow by keyboard, menu and palette. Confirm Center/Pivot and Global/Local with the attached Editor. Preserve identity, scene hashes and clean state.
- [ ] Complete reparent, reorder, lock, hide, mixed values, override comparison, reset, Save As across multiple loaded scenes and unsupported handoff.
- [x] In a disposable attached Editor, read the installed component catalog and properties, search for a project script, distinguish Rigidbody and Rigidbody 2D, and cancel a proposed addition. Verify one Box Collider field edit through GPUI and one Unity Undo, including the original signature, source hashes and dirty state.
- [x] From the Camera URP Volume Trigger, use GPUI Find to select the second of two same-name saved lanterns. Retain scene and source hashes. Reject stale signatures, wrong twins and shifted fields.
- [x] Navigate Add Component with 13 native key events across two pages. Enter opens review, repeated Enter does not add and Escape closes the review and picker.
The Inspector now shows exact Hash128 values and edits eligible top-level script hash fields. Native input rejected an invalid value, applied a valid hash to the selected object, and used Unity's Undo, Redo and Save through MAGS. Reopening the disposable scene retained the same object and digest. See pass100/inspector-hash-p17/verified.json. Existing managed-reference fields are browsable in read-only mode. Native GPUI followed two references to the same value and stopped at an ancestor cycle. See pass100/inspector-managed-p18/verified.json.

- [ ] Match the Unity Inspector across installed components and custom scripts. Verify ordered component and field pages, missing scripts, enable, edit, reset, add, remove, dependency checks, prefab overrides, multi-object editing, native drawers and one Undo per action. Preserve a labeled Unity handoff when a drawer cannot run in GPUI.

The signed macOS Inspector used native input to compare the exact empty and multiline TextMesh values against an attached Unity 6000.5.10f1 arm64 Editor. The bridge independently confirmed both members and an unchanged scene. Scene stayed docked with streaming disabled for this check. A separate simulated bridge replay omitted the action when comparison support was absent. See [P414](ledger.md#verify-mixed-textmesh-values-in-the-native-inspector--p414).

- [x] Cancel four real attached Move tokens before pointer release with V, Shift+V, Ctrl+Shift and Cmd+Shift. Recheck the original pose, revision, stream, scene and metadata.
- [x] In separate GPUI and Unity tests, confirm one reviewed Hierarchy leaf and restore the exact saved item with one Editor Undo. Keep Project asset deletion disabled.
- [x] Query the actual Unity camera for the lantern and board corners, deck surface and a sky miss at 1280 × 720 and 960 × 540. Require the same world coordinates, a single cancellation and no changes.
- [x] Reject a hidden or picking-locked object and protected ancestors before Delete. Invalidate reviews when protection changes. Restore referenced objects and separate neighboring Undo groups in the disposable Unity suite.
- [x] Read nested material properties and directly address a 4,096-item serialized array in the Unity suite. Guard entity identity, revision and the exact parent field.
- [x] Run local macOS gesture cycles through GPUI including surface and vertex snap, lease expiry and cancellation.

The signed macOS desktop passed the stationary lease case with the attached Unity 6000.5.10f1 arm64 Editor. Replayed input had kept the lease alive for 880 proposals during a stationary hold. The fix sent only 15 proposals during actual movement and Unity refused release after 14.39 seconds without movement. A short drag and a longer drag with new movement at eight seconds each committed once and each reverted through one Cmd+Z. The native Mesh Snap review marked the source and destination on Scene and kept the object unchanged until explicit Apply. Vertex and surface each applied once and reverted through one Cmd+Z. Escape and automatic review expiry both left the original pose unchanged. The separate cross-window focus run stopped on a macOS focus refusal. See pass100/gesture-lease-p24/verified.json and pass100/snap-surface-p27/native-verified.json.

The native enum picker used the latest option order and issued a single revision-bound edit. The duplicate-slot Inspector passed separately on T. A later run lost the active window before clearing the filter. Both runs used simulated Unity responses.

A separate package run compiled and passed 362 attached EditMode tests including the LayerMask changes. Four import warnings predated the suite. In the native desktop a simulated Editor reported a changed layer table. The old edit was refused, and one fresh edit preserved the sign bit. Gradient hover exposed the sampled HDR and alpha values.

The native Inspector toggled the exact Bell Box Collider once. One Ctrl+Z restored the enabled and trigger flags. Unity confirmed a clean scene, unchanged saved bytes and an empty queue. Structural changes still need a live check.

On 266e0c6b a fresh attached Unity session reviewed an Add and Remove on Bell. Cancelling each review had no effect. Confirming Add opened the exact Rigidbody returned by Unity at slot 3. Remove targeted that slot, then two Ctrl+Z operations undid the two writes. Independent reads confirmed the original enabled trigger, clean scene, unchanged source and empty queue. Separate attached EditMode passed 357 checks. The first post-suite identity guard stopped before input and remained enforced.

The Mac Editor imported the new Inspector curve reader. Its actual Unity assembly and three curve tests were checked before 360 EditMode passes. A separate GPUI replay with a simulated peer exercised three hover locations and refused a chart with a missing sample. The graph is read-only.

The 28c5fab9 native Inspector replay covered named script flags, stale handoffs, duplicate component slots, layer inspection and color drafts with a simulated Editor. The attached catalog and component tests ran in a separate Unity lab. The prerequisite navigation replay stayed blocked by Console warnings.

With a simulated peer, the Inspector distinguished two scripts named Lamp by assembly and refused a stale choice without editing either. The attached Editor separately verified the FixedJoint dependency on Rigidbody by keyboard and pointer. The clean Console readings supersede the earlier diagnostic run for this pin only.

The corrected Core RP drawer passed the attached rotation tests. Separate simulated desktop peers exercised paged field search, unsigned Renderer layer masks with duplicate names and scripted quaternion previews. The loaded component inventory does not establish parity for every drawer.

The same signed desktop and local Unity package passed all 393 EditMode and two virtual-input PlayMode cases on a 47-row fixture. All five Console checks were clean. The attached Inspector distinguished two same-named Lights through range and membership selection and checked the FixedJoint prerequisite by keyboard and pointer. Independent verification matched 394 saved inputs after clean exit. The 207 public component types include 110 offered on an empty object, 75 blocked, 13 abstract, seven obsolete and two hidden. One dynamic assembly was skipped. This census does not imply complete editing coverage.

A signed, matching desktop and Unity session passed all 393 EditMode tests and two virtual-input PlayMode tests. The Inspector completed 31 steps, consumed 15 ordered replies and closed the worker before comparing the two stored Light components. Five Console phases were clean. After shutdown, 394 files matched independently. Full component and custom drawer coverage remains open.

AZ exercised the UI child then Canvas review, paired URP camera and light additions, mixed group flags and prefab mask comparisons on a simulated bridge. BA adds six explicit AudioSource and filter combinations. AV live Unity classified 207 public types, offered 110, blocked 75 and accounted for 22 abstract, obsolete or hidden types. One dynamic assembly was skipped. Full Inspector parity remains open.

The attached Editor verified 31 steps through both prerequisite routes and five clicks comparing two exact same-named lights. The loaded component audit classified all 207 public types across 25 pages. Adding a type was offered for 109. The remaining types were blocked, abstract, obsolete or hidden. One dynamic assembly was skipped. Serialized array controls and paired Particle System setup still need native validation.

The new attached source passed 429 EditMode checks, including the particle pair cases. The native simulated Inspector separately inspected both routes for adding the emitter and its Renderer at slots eight and nine, with stale state refused.

The simulated Inspector distinguished two copies of the same script and edited array element 13 on slot 10. A separate 17-state script flags test issued one fresh edit. The empty-child fixture preserved a separate Canvas review.

A disconnected Inspector fixture completed 17 observations and ten clicks with exactly one fresh unsigned Renderer mask edit. This resolves the earlier interrupted replay. Live custom inspectors and native property drawers remain separate.

**Acceptance**  Show a continuous drag in Unity, exactly one Undo, and 100 edit cycles with duplicate names, multiple scenes, snap and cancel. Unsupported controls open in Unity.

In a fresh, attached North Pier scene the Inspector checks covered broken references, managed property drawers and nested component pages. The test for the two same-named lights waits for the hierarchy notification before requesting review. An edit offer still expires on a later hierarchy change. Custom drawers remain in Unity.

The multi-selection Inspector now compares visible component types, duplicate slot counts, enabled states and missing scripts. Batch Unity tests and a separate native desktop fixture passed. A separate attached Unity and desktop run verified the new comparison with unchanged selection, source hashes and dirty state. [P382](ledger.md#compare-shared-component-fields-beside-scene--p382) adds a read-only comparison of shared fields and prefab override indicators. Signed desktop input and the attached Unity Editor confirmed the exact mixed collider values without scene writes. General mixed-property editing remains open.

The group Inspector reviews Is Trigger across matching 3D colliders and Use Gravity across Rigidbodies. A signed native replay confirmed Review, Cancel and Apply using a simulated peer. A separate interactive Unity probe confirmed exact instance values, prefab override restoration, a clean scene after one Undo per edit and 315 unchanged source files. Generic mixed-property editing remains open. See pass100/group-boolean-cf/verified.json and pass100/group-boolean-editmode/interactive/verified.json. [P378](ledger.md#review-component-enabled-state-across-selected-prefab-instances--p378) adds Review, Cancel, Apply and Cmd+Z in the signed desktop against actual attached Unity for two saved MeshRenderer prefab instances.

**Evidence**  pass100/render-edit-bh/observations.json · pass100/render-edit-bh.log · pass100/element-bd.log · pass100/group-flags-bd.log · pass100/child-bd.log · pass100/independent-bd-root.log · pass100/particle-bd.log · pass100/particle-bd/preview.png-small.png · pass100/independent-bc-root.log · pass100/inspector-bc/inventory.json · pass100/inspector-bc/comparison/result.json · pass100/physics-edit-ba.log · pass100/child-az.log · pass100/urp-camera-az.log · pass100/urp-light-az.log · pass100/group-flags-az.log · pass100/prefab-mask-az.log · pass100/independent-av-root.log · pass100/inspector-at/verified.json · pass100/inspector-at/inspector-drain.json · pass100/independent-at-root.log · pass100/inspector-as/verified.json · pass100/independent-as-root.log · pass100/inspector-as/lights.png-small.png · pass100/physics-edit-as/observations.json · pass100/independent-aq-root.log · pass100/fields-aq.log · pass100/render-edit-aq.log · pass100/rotation-aq.log · pass100/scripts-an.log · pass100/scripts-an/preview.png-small.png · pass100/scripts-an/race.png-small.png · pass100/inspector-an/verified.json · pass100/flags-ak.log · pass100/handoff-ak.log · pass100/rendering-ak.log · pass100/inspector-ak/inventory.json · pass100/native-suites-af/EditMode.json · pass100/curve-af/observations.json · pass100/north-structure-ad-clean/verified.json · pass100/north-structure-ad/EditMode.json · pass100/north-structure-ad/post-suite-readonly.json · pass100/north-toggle-aa/verified.json · pass100/layer362/separate-tests.json · pass100/gradient-z/observations.json · pass100/layer-native-z/observations.json · pass100/flags-y.log · pass100/hierarchy355/verified.json · pass100/enum-wb.log · pass100/attached-t.log · pass100/attached-wb.log · pass100/north117/EditMode.json · pass100/north117/probe.log · pass100/north117/console-EditMode.json · pass100/north115/EditMode.json · pass100/north115/probe.log · pass100/lights-l/result.json · pass100/north110/EditMode.json · pass100/group-h/result.json · pass100/group-i/result.json · pass97/revert98/result.json · pass97/flight98/EditMode.json · combined64/ref77/studio77a-find/result.json · combined64/ref77/studio77a-keys-exclusive/result.json · combined64/nav74/studio75a-edit/result.json · combined64/nav74/panel75first.log · combined64/rename-unity/guard-follow.log · combined64/rename-unity/readback.log · combined64/hierarchy/RESULTS.md · 100-cycles-c.log · properties3.log · panels-final.log · hierarchy1.log · scene30/handles2/report.json · scene30/movement3/response.json · scene30/camera15/response.json

### M08K · Scene commands and native Undo

**Partial** · Depends on M05K M08 · Reference pages 02,11,15

Ctrl and Cmd Undo and Redo dispatched to Unity. Scene tool selection, session copy/paste and duplicate each have scoped evidence. Rect remains a fallback. All six fly directions and boost, alternate pan and dolly, focus loss, Esc and mouse-up were tested in the Mac window.

- [x] Use right-drag and WASD together in the live Scene, including diagonal movement and opposing keys. Test individual releases, right-button release while W is down, Escape and text focus.
- [x] In a live Unity lab, exercise Ctrl and Cmd Create Child, one Undo per operation, both Save As chords, cancel and reopening the original scene. Verify the same 47 stable IDs and original file hashes.
- [x] Use F2 in Hierarchy and Project. Exercise draft cancellation and Unity Undo for a prefab, then use Return and Escape during a Project asset move review.
- [x] In the Mac lab, align the saved Pier to a fresh Scene frame using Ctrl+Shift+F and Cmd+Shift+F. Check one Unity Undo per action, pose and dirty-state restoration, and no writes from Inspector focus, held keys or IME input.
- [x] Exercise Ctrl and Cmd New/Open Scene in GPUI with a scripted modern Editor. Check explicit cancellation, bounded dialog requests and refusal on the older bridge.
- [x] Verify Unity's actual scene picker and all-scenes Save, Discard and Cancel flows, including reimport and activation changes. P193 exercised Unity's Open picker and both dirty scenes. Cancel retained the in-memory edits, Don't Save preserved the saved hashes, and Save persisted both edits after a fresh launch. P195 refused a target changed during the native prompt, reimported it with unchanged bytes and separately rejected a stale active-scene request. P292 queued activation while the actual native dirty-scene prompt was visible. Unity deferred activation until Cancel, then activated Harbour with both dirty objects and all scene files preserved. See [P193](ledger.md#save-discard-or-cancel-across-two-dirty-scenes--p193), [P195](ledger.md#reject-a-changed-scene-target-and-an-outdated-active-scene--p195) and [P292](ledger.md#queue-scene-activation-while-the-native-save-prompt-is-open--p292).
- [ ] Finish every scene action behind Q W E R T Y, pivot and global/local controls, clipboard types, selection and snapping.
- [x] Invoke Unity’s Edit menu after one bridge transaction. Observe the selected angle and dirty flag in MAGS through Undo, Redo and save without reselection.
- [ ] Test a new edit after Undo, Ctrl+Y on Windows/Linux and no writes in wrong focus. Repeat menu history with an active native drag.

**Acceptance**  One gesture equals one Undo. Verify Ctrl+Z, Ctrl+Shift+Z and macOS Command equivalents in both directions. No accidental save point or stale write.

**Evidence**  pass97/flight98/lighting/input.log · pass97/flight98/home/input.log · combined64/studio77a-modern-after-reference/observations.json · combined64/studio77a-legacy-after-reference/observations.json · combined64/nav74/studio75a-align/verified.json · combined64/nav74/studio75a-align-cmd/verified.json · combined64/nav69/dev69g/child.log · combined64/nav69/confirmed.log · combined64/nav69/final-check.log · combined64/nav69/return.log · combined64/assetkey/dev69a.log · combined64/rename-unity/native1/input.log · scene58/fourth.log · scene58/fourth/verified.json · input-c.log · clip1.log · panels-final.log · scene30/fly1/input.log

### M09 · Playtest and QA

**Partial** · Depends on M08 · Reference pages 06

The 17 December North Pier rerun passed both virtual-input PlayMode tests. Physical audio, controller, window focus and complete HUD comparisons remain separate.

The split views stay visible over a bounded, selectable event ruler. A pointer click and Right, Left, Right selected event IDs 1, 2, 1 and 2. The selection survived Stop. Confirmed Unity replies, unconfirmed requests and local inputs have separate markers. Inspecting an event sends no Unity control. This is an observation history. It does not rewind the simulation or store a video.

- [x] Attach recorded frames and QA failures to their exact event and candidate. Verify inspection during capture loss and after a reload.
- [ ] Pair virtual devices, release on every exit path and distinguish camera fallback from final HUD.
- [x] Diff eligible temporary tweaks after Stop and apply chosen values through a fresh Undo group. Bind QA to the exact candidate.

The attached replay retained paired Scene and Game captures after Stop. A separate offline QA replay checked the event and test links in both directions and refused a changed Git revision. The QA replay used synthetic results.

A native desktop replay kept the original Game and Scene frames attached to the selected event across capture loss and Retry, including enlargement. It checked the QA failure against a local Git candidate and refused stale inspection. The images, QA result and reconnect were simulated in one window.

The live macOS North Pier fixture crossed its trigger once using native W input. EditMode reported one pass and the intended fixture failure under the clean Git candidate. The QA report opened the W release, and that event reopened the same QA report. The two recorded frame previews retained identical RGB pixels across an actual capture timeout, script reload and native Retry. Live view reconnected to the same Unity PID. This verifies in-session inspection across a Unity reload.

A live Tweak change now carries the Editor epoch from the rendered control. With Unity domain reload enabled and disabled, the attached Editor refused old writes in both directions and restored the runtime value on Stop. Native macOS input changed a field from 3 to 4 beside the live Scene, reviewed the exact delta after Stop and discarded it. The disposable candidate stayed clean. See pass100/tweak-scope-p31/verified.json.

The signed Tweak panel showed two proposed changes under the exact clean Play source Git revision. Native Apply changed only the selected lantern and kept the sibling pending. Cmd+Z restored the lantern through Unity with no scene-file write. The same disposable Git candidate passed its targeted attached EditMode test. A changed working tree blocked Apply before dispatch, and the expired review could still be discarded. A separate live bridge run refused a runtime clone and a changed original, recovered a dropped receipt by reading Unity, and restored two fields with one Undo.

**Acceptance**  Pass split target on reference machine. No repeated inputs. Distinguish runtime and persistent changes. No HUD claim for preview.

Saved QA output now opens its exact Golden comparison or recorded Soak run beside Scene. Golden verifies archived baseline, capture and difference bytes. Soak reads history in the background, scopes sample files to the current project and rejects stale Stop actions. Native Soak recording input and live-run verification remain open. See `pass100/golden-evidence-p175/core.log` and `pass100/combined-review-p176/mcp.log`.

The North Pier PlayMode run uses virtual input. Unity reported temporary allocation warnings during the 330-case run. Physical controller and audio checks remain open.

**Evidence**  pass100/tweak-identity-p32/native-verified.json · pass100/tweak-identity-p32/review-verified.json · pass100/tweak-identity-p32/observations.json · pass100/qa-capture-p29/verified.json · pass100/qa-capture-p29/linked-after-reload.png · pass100/qa-capture-p29/reopened-qa.png · pass100/qa-capture-p29/reopened-event.png · pass100/qa-capture-p29/closing.json · pass100/qa-reload-ad/verified.json · pass100/split-event-z-lab/review-pixels.json · pass100/qa-z-lab/verified.json · pass100/north117/PlayMode.json · pass100/north117/console-PlayMode.json · pass100/north115/PlayMode.json · pass100/north114/console-PlayMode.json · pages62/mesh/unity/retest.log · pages62/mesh/unity/attached-PlayMode.json · split4.log · split4-check.json · split4-small.png · scene30/split-comparison.json · final16-split.log · final16-replay.log · ruler24.log · scene30/ruler24-rate.json

### M10 · Home, project switching and Codex

**Partial** · Depends on M05 M06 · Reference pages 01,02,16

Current Home, project setup, composer and route entry points remain available. The isolated lab deliberately has no signed-in Codex session.

- [x] Build the project picker, recent scene, backlog, knowledge and health state in the dock. Add explicit scene, asset and diagnostic pins with a revision.
- [ ] Run Ideation, CodeOnly, AssetOnly, FullFeature and QuickEdit. Switch projects mid-turn, restore threads, ordered modules and notes without duplicate submission.

The Projects dock and explicit Scene, Asset and diagnostic pins are implemented. The first native check stopped before the duplicate pin when the verifier compared JSON field order. A clean run with the corrected verifier is required.

Two local Studio instances preserved their own threads, ordered modules, notes and draft state through a synthetic stream switch. The next Home replay reached Console and refused a fixture with no version file. The project picker and live turn checks remain open.

Native Home input exercised the project picker and three explicit pins, checked stale asset metadata and tested draft Undo and Redo. A second interaction switched local Studio bindings and restored Chat history with synthetic streams. Neither run submitted a task. Populated recent projects and delayed Knowledge results still need combined input coverage.

The populated Projects dock showed the last scene, queue, setup status and distinct parent labels for same-name projects. Real mouse input returned to the Scene, Backlog and Knowledge panels. Scene, asset and diagnostic pins were checked independently with revision guards. Two disposable Studio bindings were switched directly by the fixture. The production scheduler was not started and the Switch button was not exercised on a running task.

The native Resume Draft case passed on AZ after the earlier field focus failure. The handoff checks the active editor and marked text before moving focus.

The P307 local Studio fixture submitted separate Code Only and Asset Only requests, rejected Code Only and reopened the project. Asset Only revision kept the original route and specialist suggestion. Neither workflow dispatched work. See [P307](ledger.md#keep-the-saved-workflow-route-through-blueprint-revision--p307).

P312 switched between two disposable desktop Studios while a scripted Ideation turn was active. The original project recovered the completed reply and pitch. The active destination showed neither, and no workflow started. See [P312](ledger.md#keep-an-in-flight-ideation-turn-with-its-project-after-switching--p312).

P413 repeated these fixture routes, the exact Full Feature merge and revert, and Quick Edit Apply, Undo and Discard with the production router and scripted provider. The scoped Code Only rejection and Asset Only revision were verified before dispatch. Separate accepted runs verified Code Only delivery and that Asset Only waits for staged review before QA and merges the checked candidate after approval. The Asset Only fixture seeds the pending review at submission. Native input and provider delivery remain open. See [P413](ledger.md#inspect-recorded-token-usage-beside-scene-and-repeat-local-workflow-journeys--p413).

**Acceptance**  Route all five task classes. Change projects during a turn. Reopen in-progress thread without double submit.

**Evidence**  pass100/resume-av.log · pass100/resume-az.log · pass100/projects-af/verified.json · pass100/home-test-af/observations.json · pass100/home-test-ad/observations.json · pass100/thread-switch-ad/verified.json · pass100/thread-switch-ac/verified.json · pass100/home-test-ac/input.log · pass100/home-test-z/input.log · matrix5.log · role-inventory.json

### M11 · Blueprint and workflow

**Partial** · Depends on M10 · Reference pages 03,04

Current project engine, routing, eight lanes, tiered gates and existing workflow destinations are preserved. The redesigned end-to-end flow remains unverified.

Reviewed task completion now checks the owning role and worktree, remaining pending or sent-back items, the task state and cancellation in one SQLite update. Two database connections exercised a single completion, a held dependency, release and cancellation.

A per-project scheduler lease now protects queued and running tasks across desktop instances. Process contention, release after exit and older paired-session ownership passed locally.

- [x] In local engine tests, require a saved upstream merge for both desktop and Companion offers. Undo that dependency after review and refuse the stale operation without moving the project.
- [ ] Run a multi-workflow Blueprint against a paired device. Check planning limits, independent reviews, approval settings, missing inputs and cancellation during a dependency change. Present versioned constraints, critiques, acceptance criteria, dirty source and exact agent HEAD. Test approve, revise and reject.
- [ ] Link DAG, accessible task table, activity, files, cost and retries. Show actual dependency merges, QA last, pauses and recovery after restart.

The native table and graph followed the same task through 19 states, a missing input, a two-parent local Git merge, stale selection refusal, QA ordering and thread navigation. The workflow itself was simulated. Dispatch, budget, device and restart acceptance remain separate.

The signed macOS task panel also refused a missing output pin. With the original pins restored in a fresh disposable project, it matched QA's saved input to its two ordered Git parents and showed QA's exact output revision. Git and SQLite matched before and after. See [P337](ledger.md#inspect-the-exact-git-inputs-consumed-by-qa--p337).

A native review in two isolated Studios with the same checkpoint number refused the stale owner. A separate disposable engine test used a real Git checkout and a child process exit to verify retained recovery history and no automatic second restore. The native review issued zero restores or agent requests.

**Acceptance**  Change constraints, reject and approve. Show dependency and final QA order. Retry only eligible tasks after restart.

**Evidence**  pass100/restore-as/verified.json · combined64/studio100as-restore.log · pass100/workflow-ad/verified.json · impact54/pages62-combined.log · pages62/swift.log · scene58/planning-parents.txt · impact54/planning-suite2.log · impact54/plan-workspace2.log · matrix5.log · set-workspace.log · review36/integrated6.log

The native task panel opened exact required and declared asset reviews, returned with Escape, and showed a missing submission beside a pending review. It refused a previously displayed output link when the approved plan revision changed. See `pass100/task-assets-p52/verified.json` and `pass100/task-assets-p53/verified.json`. The paired-device Workflow checks remain open.

### M12 · Review before import

**Partial** · Depends on M11 · Reference pages 05

Review compares a submission to the exact role checkout. Use the image divider or switch between Current and Proposed for reviewed GLB models and audio. The Inspector lists bytes, hashes, replacements, linked files and source geometry. When the submission audit agrees with the verified Proposed model, the Inspector shows both models' headroom against the recorded triangle limit. Reopen Last import to see the branch, parent and commit, copy the SHA or inspect an included file. A rejected commit restores unchanged destinations. Restore receipt verifies an existing commit without making another one. The queue, preview and confirmation identify the submission. Refresh follows the corrected revision in its original worktree. Separate audio MCP processes submitted the same filename from two task branches. Only the corrected submission was imported.

- [x] Read coordinates, RGB and alpha on each side of the wipe in a native offline review. Check all four samples against independent PNG decodes and verify the files are unchanged.
- [x] Pin matched samples, pan, replace B with a third file and refuse stale click, copy and clear callbacks. Compare three private copy receipts to the original PNGs.
- [x] For an unsupported pending source, verify the exact byte count and hash, inspect an included image, return to the report and refuse same-size replacements and missing files.
- [ ] Extend A/B to linked dependencies, imported Unity properties and budget changes. Preserve direct access from each generating tool and its task.
- [ ] Verify archived decisions and cloud revisions through the live review UI. Confirm a dependent worker starts exactly once after acceptance.
- [ ] Run the recovery controls in a disposable attached Studio with a live workflow. Check Send back, revision, automatic policy and explicit acceptance separately.

The native dependency-order and sync impact views passed on AZ. Both show what changes before a decision. These local cases do not establish remote acceptance.

Native material review compared five exact channel buffers across seven captures and restored the model orbit. A separate variant replay stayed on Home instead of opening Review. That failed run remains open.

Signed native linked-model Review verified both buffers, side labels, source counts and triangle headroom, preserved orbit and zoom, and returned to Scene with exact original bytes. See `pass100/linked-review-p46-window/verified.json`, `pass100/linked-review-p47/verified.json` and `pass100/linked-review-p48/verified.json`. P410 verified imported dimensions and exact texture bindings for both glTF versions with a renamed dependency, retained the measurements after restart and left the review pending. See [P410](ledger.md#verify-both-renamed-model-textures-through-reviews-isolated-unity-check--p410). Import properties for other asset types and review entry from every tool and task remain open.

Forge History compares the recorded Unity properties of adjacent approved versions on the same branch and destination. Both revisions, importer hashes and the missing-measurement case passed in the native offline replay using the two prior attached-Editor receipts. See `pass100/forge-history-comparison-p57/verified.json`. Before approval, a staged replacement can now show exact prior Current and Proposed measurements when the bytes, importer and approval lineage agree. Native Forge showed both recorded revisions and an explicit missing measurement for a new variant. See `pass100/forge-pending-measurements-p58/staged-glacier.png` and `staged-copper.png`. An independently launched disposable Unity project imported the exact pending Copper model through glTFast and reported 384 triangles. The approved asset and branch stayed unchanged. See `pass100/staged-gltf-probe-p58/verified.json`. The native **Check in scratch Unity** action then imported Copper r5 and showed the measured model properties with the scratch importer identity. The check left the review pending, kept the approved asset and commit unchanged and removed the temporary project. The batch-disabled replay preserved the approval controls. Native PNG and WAV checks displayed importer properties and reopened those exact records in a new desktop process. A native branch switch hid the saved report until the reviewed branch was restored. The Core queue refused a result for a discarded and restaged revision even when the bytes matched. Two signed native Forge lab desktops then exercised a competing decision during live Unity import. The second window discarded the first revision and staged identical bytes as a new row. The successful late Unity reply wrote no measurement against either row. The owner hid stale actions and reloaded the new pending revision. The ordinary desktop retains one project scheduler. See `pass100/forge-scratch-race-p68/lab-native/verified.json`. See `pass100/forge-scratch-action-p61/verified.json` and `pass100/forge-scratch-retained-p62/verified.json`. The staged decisions now stay above the preview scroll. Native input canceled both kinds of confirmation in the standard dock, hid approval on Original, then imported the exact Copper PNG through the lower dock. The same build staged and discarded a WAV from the anchored controls. See `pass100/forge-decision-bar-p65/verified.json`. A subsequent native replay kept the full texture in view alongside confirmation and Scene in the short lower dock. Preview controls jumped to the mip choices, and Preview returned to the image with the selected mip preserved. See `pass100/forge-compact-preview-p67/verified.json`.

Asset Forge changed the model import order by impact, restored the manifest order and opened the exact sound. A subsequent Review test could not return to Scene, so the full sequence remains open. The new variant driver now checks the active foreground owner and exact content digests.

Asset Forge kept the selected impact order across the exact submitted sound and back. Both orderings, seven GPUI states and all four unchanged source files passed. Approval still uses the original ordered manifest.

Current and Proposed reconstruct separate model folders from the exact reviewed manifest. Each linked sibling must be unique, under the combined byte cap and match both length and SHA-256. The same glTF with two different mesh buffers produced distinct measured geometry. Signed native Review also identified the unchanged geometry buffer and the changed texture by their hashes while Scene stayed visible. See [P405](ledger.md#identify-changed-dependencies-before-approving-a-model--p405). Missing, changed, linked, ambiguous and pointer-only inputs were rejected. A missing Current side cannot borrow the proposed buffer. Signed native input also verified separate Current-only and Proposed-only textures after a dependency rename, with both model previews and the offline Scene visible. The Core check rejected an approval after a same-size edit to the old texture. See [P406](ledger.md#keep-current-only-model-resources-in-review--p406).

The native comparison rendered model widths 1.85, 0.925 and 1.85 metres across Proposed, Current and Proposed. The GLB file stayed identical. Orbit, zoom, return to Scene and all four file hashes passed in a disconnected fixture.

The linked-model preview again used distinct external buffers for the two sides. Orbit, zoom, returning to the proposal and leaving the input files unchanged passed.

The saved Workflow VFX event opens its recorded contact sheet and timed samples beside Scene through a project-owned receipt. Native input verified exact selection, refusal after replacement and Escape back to the same event. This path is read-only. The same history action opens a verified Timeline camera set. A native fixture used the actual Unity camera frames and checked refusal of a replaced contact sheet. The role-scoped publisher also verified overlapping two-frame and four-frame requests through the attached Editor.

Completed managed submission results can open the exact pending review by ID, revision and hash. The signed native replay used two real local role-scoped sprite submissions and a saved event fixture. The first opened Beacon r1. After identical bytes superseded it under r2, the old event stayed in Timeline and displayed the stale reason. The nested model result shapes passed in Core. The signed P74 standard dock kept the actions above the scroll area, opened r2, returned on Escape without refocusing, and showed the stale r1 reason beside the offline Scene pane. A real local external-model MCP call returned a pending FBX with an included license. Its native saved-result replay opened the exact model, changed its viewpoint with the Front control and previewed the read-only license. The Recorder test covers its JSON-plus-thumbnail response. Image-to-model native replay, live Scene and other generating tools remain open. See `pass100/recorded-submission-p71/verified.json`, `pass100/recorded-submission-p74/verified.json` and `pass100/recorded-model-p72/verified.json`.

A signed native Image to 3D replay opened the exact pending FBX beside a live Unity Scene, changed the model view, returned on Escape and reopened Asset Forge from the saved event. The job envelope was a controlled fixture with a real local submission receipt. The attached compile and independent Console check passed. The replay also exposed an alternate same-stem model in the import plan. New submissions now keep that export outside the approval while continuing to verify existing companions and older reviews. The final signed desktop showed the corrected one-file plan beside live Scene, returned with Escape, and refused the old event after an identical-byte resubmission. See `pass100/recorded-img3d-p75/verified.json`, `pass100/recorded-img3d-p75/verified-final.json` and `impact54/studio100p75-review.log`.

The signed P78 local replay reopened exact imported and sent-back 3D revisions from their producer task and Workflow history. It showed a real role-branch import receipt and the recorded feedback. Missing assets and a same-size replacement were labeled, and restoring the exact bytes restored the preview. Git, review rows and paused tasks were unchanged by reopening. Signed P80 recovered the exact earlier GLB from its actual Git commit with a newer revision checked out. It also reopened a later committed GLB and its license after both working paths were temporarily removed. Review left both paths empty and returned to the matching working preview once the fixture restored the files. Attached reimport and cloud or phone review remain open. See `pass100/committed-review-p80/verified.json`. See `pass100/review-history-p78/verified.json`.

Desktop Sprite Tools opens the exact recorded PNG and offers **Submit for Review** for the producing task’s assigned sprite assets. In the native disposable workflow, replaced staging bytes were refused and the restored bytes created one exact pending revision. Two fresh local role-tool retries recovered that same receipt. Submission, review and import remain separate actions. The atlas preview selects frames by outline beside Scene and shows their Unity rectangles. The disposable macOS replay blocked an altered manifest and imported the restored PNG and JSON together. The attached Scene and Unity import remain open for this output. See `pass100/desktop-sprite-submit-p94/verified.json` and `pass100/recorded-atlas-p95-native/native-imported-verification.json`.

The local production approval route started the dependent task once in a duplicate-approval race. In a second run, a failure after Git committed left the task pending until Studio reopened and restored the receipt. Two concurrent restore attempts retained the original commit and started the dependent task once. The local scripted worker received the exact reviewed PNG in its bound checkout. The full locked Core suite passed 1,342 with ten ignored. Companion and live cloud acceptance remain open. See `pass100/approval-dispatch-p81/verified.json`.

Companion approval now resumes after the exact asset and its request ticket are committed but the producer has yet to settle. A restart previously stalled with an unrelated paused QA task. The fixed scheduler verified the exact imported commit, started one dependent and preserved the QA hold. A stale offer and repeated requests made no second import or worker turn. See `pass100/companion-dispatch-p82/verified.json`. This used local Git, SQLite and the real desktop request handler with a scripted worker.

An interrupted Send Back returns its exact submission to Review with the original feedback and a restart note. The desktop shows it before import details in both shells. Companion receives it in the existing offer feedback. Bulk acceptance and autopilot skip submissions with prior feedback. Local tests interrupted the durable decision before and after worker admission. They preserved partial edits, refused old offers and started no new turn on reopen. Native input opened the still-pending preview, moved it beside Scene and returned to the full feedback. See `pass100/companion-send-back-p83/verified.json`.

A fresh Companion Send Back after recovery now records the turn under the producing task. The scripted revision published r2, left the unrelated reviewer edit uncommitted, refused approval of r1 and refused r2 approval while the checkout was dirty. After the fixture cleared its own untracked note, explicit r2 approval released one dependent, which completed with the exact approved Git blob. Separately, Unity 6000.5.10f1 read the same source SHA-256 and confirmed the default 8 × 8 import and 6 × 6 sprite import from a 6 × 6 PNG. One live EditMode and one live PlayMode test passed. See `pass100/companion-resubmit-p84/verified.json`.

A published resubmission remains previewable while its revision turn is unconfirmed. Desktop accept, reject and Send Back and a competing Companion request could not decide it during the hold. The baseline had permitted a Companion commit before the terminal response. The fixed flow published one exact import and the dependent finished after a confirmed terminal response. Dropping the worker connection held the pending resubmission until Studio reopened, restored the existing submission for an individual decision with a recovery note and started no replacement turn. Native desktop input kept the preview beside Scene and returned to Review. See `pass100/companion-review-hold-p85/verified.json`.

Standard Review now measures self-contained PNG, WAV and embedded GLB proposals in isolated local Unity. Current and Proposed each use their own scratch copy, with the exact reviewed importer metadata where present. The native pending PNG comparison showed Current source 60 × 58 and measured 64 × 64, and Proposed source 100 × 96 and measured 128 × 128. A restart recovered the report. Changing only importer metadata hid it, and restoring the original bytes restored the same report without another check. The Review and Scene split remained reachable. No import decision or project commit occurred. Linked dependencies, live cloud and cross-platform coverage remain open. See `pass100/review-unity-measure-p86/verified.json`.

Standard Review also measures linked glTF and GLB buffers and textures from the exact reviewed file set for each side. The native glTF replay showed 0.925 m Current and 1.850 m Proposed even though the primary model bytes matched. Each imported model had 384 triangles. A same-size replacement hid the comparison, returning the exact bytes restored it and restart reopened it. The comparison also remained reachable beside the disconnected Scene. The separate linked GLB scratch check passed. Both worktrees stayed clean and pending. Import-budget comparison and navigation acceptance across all generating tools are still open. See `pass100/review-linked-unity-p87/verified.json`.

The Review Inspector compares Unity instance triangles against the verified source audit limit. Native input showed 3,456 Current triangles and 384 Proposed triangles against the actual 3,000 triangle prop limit, with only 384 stored triangles on either side. A mismatched source audit hid the budget while retaining the measurements. The signed desktop reopened the result, returned from a tool-produced turntable image and showed the budget beside Scene. A native gate fixture also exposed a separately named sibling buffer omitted from the submission manifest. Add that linkage and retain the tool-wide navigation acceptance. See `pass100/review-instanced-budget-p88/verified.json`.

The role-scoped glTF submission now includes referenced sibling buffers and textures even when their names differ from the model. A native replay opened the linked image, refused a same-size buffer replacement, restored the reviewed bytes, and committed exactly those three source files. The decision controls stayed visible below the linked preview, and the receipt reopened the same set beside Scene. Unity initially imported the generated PNG as a cubemap. AgentBridge `0.11.0-preview.2` now defaults eligible GUID-only PNG and JPEG model textures to 2D on first import. A repeat of the exact committed files loaded 384 triangles and the original 16 × 16 material texture without a manual importer change. The test preserved the GUID and authored settings, including a separately configured cube. Native package update and the local Unity update and rollback passed. Tool-wide handoffs remain open. See `pass100/review-gltf-references-p89/verified.json` and `pass100/review-texture-default-p90/verified.json`.

A linked texture-only revision now renders the verified base-color maps in Current and Proposed. Native Review switched between the exact 16 × 16 and 32 × 32 PNGs while the model and geometry buffer stayed byte-identical. Both local Unity imports measured 384 triangles and reported the exact linked PNG as a material-bound Texture2D. Same-size replacement hid the comparison until the original bytes were restored. The result reopened in the new desktop and remained visible beside the disconnected Scene with the revision still pending. See `pass100/review-linked-texture-ab-p91/verified.json`. Direct access across all generating tools and their tasks remains open.

The producing 2D task now opens exact saved output from Sprite Tools. Real local role calls verified eight operations and eleven copied PNGs, including four ordered slice frames. Native input opened the outlined result from the task Timeline, enabled sharp pixel display, kept it beside the disconnected Scene, blocked a same-size replacement, restored the recorded image, and returned to the same event on Escape. The saved output remained read-only and no submission was created. Native tiling input remains unverified in this run. See `pass100/sprite-tool-output-p92/verified.json`.

The standard role submission can now bind a sprite proposal to its exact recorded preview and selected output index. The local Tier 2 path checks both files, the approved workflow, and the sprite asset assignment. Two concurrent calls and a retry retained one pending row. Native Review displayed the pending sprite, canceled import, blocked changed source bytes and reopened the same row after exact restoration. The desktop button to submit from the saved preview and coordinated atlas staging remain open. See `pass100/sprite-submit-final-p93/verified.json`.

**Acceptance**  Send back one variant. Reject stale approval. Accept the corrected asset once and verify downstream work unblocks.

**Evidence**  pass100/recorded-cutscene-cc02/verified.json · pass100/recorded-cutscene-cc02/preview.png-small.png · pass100/cutscene-mcp-fresh-cc02/verified.json · pass100/recorded-capture-rc04/verified.json · pass100/recorded-capture-rc04/preview.png-small.png · pass100/linked-model-bl/verified.json · pass100/linked-model-bk/verified.json · pass100/linked-model-bk/input.log · pass100/model-bk-proof/run4.log · pass100/model-bk-proof/listener.log · pass100/model-bk-proof/python.log · pass100/dependency-order-bg.log · pass100/dependency-order-bg/preview.png-small.png · pass100/dependency-order-bc.log · impact54/studio100bc-paint.log · pass100/variant-owners-be.log · pass100/maps-ba.log · pass100/maps-ba/normal.png-small.png · impact54/studio100ba-paint.log · pass100/dependency-order-az.log · pass100/sync-impact-az.log · combined64/dev69e-pixels.log · combined64/dev69e-probe/input.log · sets1.log · review2.log · media3.log · gallery7.log · thumbnail-final.log · scene30/browser35/input.log · scene30/review29-core.log · review36/integrated6.log · scene30/variants37/input.log · scene30/received37/input.log · scene30/compared37/input.log · review36/all37.log · review36/scoped-green.log · review36/audio38.log · review36/integrated39.log · review36/all38.log

### M13 · Merge and Quick Edit

**Partial** · Depends on M09 M12 · Reference pages 07,13

A verified native comparison displayed local quaternion axes without moving anything in Unity. Before, After, Overlay, orbit, reset, raw diff and merge were checked against the same candidate and selected row. The earlier independent import used the identical scene bytes.

Companion exposes blocked checks from the saved report. An offered merge includes the verified changes, QA and revision evidence. A matching live Mac must revalidate approval. A stale or uncertain response cannot be blindly replayed. Real device to Mac confirmation remains open.

Desktop Apply and Merge now pin the integration SHA, branch, target HEAD and queue proof. Disposable Git tests checked stale approvals, both resulting parents and Undo. Use **Refresh** to reread the existing result. **Recheck merge** reruns integration checks when eligible and returns to the new diff. Explicit Apply or Merge is still required. Confirmation becomes invalid when the review or queue receipt changes.

[Merge recovery](../merge-recovery.md) lets a person inspect blocked checks and review a proposed repair on a paired project. The owning checkout validates a current plan before changes. Rechecking and final merge approval are separate actions. Recovery remains human-only in the tool inventory. Build 52 includes guided review, questions, draft edits and searchable files. Local contracts and unsigned simulator compilation passed. A paired device run remains open.

Use **Find file** to filter a proposed repair by path. The desktop keeps the original file indices, separates local edits bound for backup and shows old and new line numbers. Changes only and Full patch never change the proposed bytes. Returning to the full file list is required before confirmation. Changing display mode, page or file search clears any pending confirmation.

- [x] Use the Mac review window to check the exact merge candidate, two parents, changed working image and stale revert guard. Verify Quick Edit Apply and refusal to discard a dirty worktree.
- [x] Check stale phone proof and pin inside the write transaction. Verify private file revert, recheck and reviewed merge. Protect the private Quick Edit checkout and respect repository hooks in disposable Git tests.
- [x] In a disconnected GPUI fixture, compare code in the Workflows dock. Move between pages, filter by file, change comparison layout and return with Escape. Confirm that earlier approval intent was cleared.

Architecture checks use separate Git snapshots, including the named integration when another branch is checked out. Unverifiable configured snapshots block the check.

The signed Mac P305 replay reverted one local merge through Workflow details, matched the pre-merge Git tree and retained the exact revert SHA in History after restarting. The 22 shared merge tests rejected old desktop and phone offers after that decision. Physical-device input and interrupted Git/SQLite reconciliation remain open. See [P305](ledger.md#keep-reverted-merges-in-workflow-history--p305).

- [x] Reject an obsolete file revert, recheck after removing one change from integration and compare the surviving code diff with the merged file. Test cancellation, staged work, unrelated unstaged work and both commit parents in disposable Git fixtures.
- [x] Exercise **Recheck merge** through native input. Toggle full width, return beside Scene, reject a stale revert, close during confirmation, reopen, revert one file and recheck. Compare the surviving text change, both merge parents and the full Git tree.
- [x] Use Compare, Before, After and Changed pixels in final review. Change the working PNG, refresh and confirm the same 48 × 72 region. Verify both merge parents, the complete candidate tree, the image at the current branch tip and the separate decision record.
- [x] Load model buffers and textures from the same Git revision as their model. Verify SHA-256 and size before previewing local Git LFS bytes. Test wrong bytes, links, missing objects, oversized reads, later edits and temporary file cleanup.
- [x] Compare a saved single-axis rotation on one of two identically named prefab instances. Inspect the raw diff, restore the dock, verify the exact tree and parents, then open the merged scene in a second Unity project and verify both instances.
- [x] Exercise compound rotations, ambiguous changes and additional media through native input. Verify the resulting commit and the imported outcome.
- [x] Test conflicts, failed checks, branch movement and recovery through desktop input. Keep publication separate.
- [x] Apply a one-task Unity Systems fixture through the checked diff. Separately cancel Discard, refuse a dirty worktree, preserve its file, refresh and confirm removal without moving the project.
- [x] Run the actual Quick Edit task through compilation, failure and recovery. Bind the compile receipt to the visible candidate and exercise both decisions without a planning gate.

Two identically named lanterns kept distinct object and component identities through native review, local merges and a fresh Unity import. The embedded texture and second UV set were present in the imported model. The Console reported one legacy Input Manager warning. See pass100/s-import/verified.json and the 17 December ledger.

A blocked review now distinguishes an out-of-date target, a project conflict and changes in the private checkout. It names a single conflict only when that exact name appears in the current review. Raw details remain available on hover. Rechecking still requires a separate explicit merge.

In separate disposable Quick Edit projects a real Unity compiler rejected CS0103 and accepted a corrected revision. Both Apply and Discard matched the reviewed Git diff, source blob and sealed log. Each refused stale evidence. Codex replies were scripted. The later native run below also checked the displayed compile receipt.

The native Quick Edit panel opened and dismissed simulated compiler receipts against a disposable Git diff. The replay rejected a changed selection without a decision. A synthetic receipt alone cannot complete the live failed-to-corrected review criterion.

The checked review now carries the preceding rejected compile alongside the current candidate. The independent Git fixtures passed Apply and Discard. A separate opt-in compiler workflow rejected CS0103, corrected the script and passed compilation, then timed out loading the review before a decision. The failed attempt remains unspent.

Two new disposable projects completed the whole Quick Edit task with no planning gate. In each, the installed Unity Editor rejected the first script with CS0103 and compiled the scripted correction. Native GPUI input opened the failed and corrected receipts, verified the displayed revision and canceled the first Discard prompt. Apply made one verified local merge. The separate Discard case removed the edit without a merge. Each independent check read Git, SQLite and both sealed logs. The provider was scripted. No live account or phone action was involved.

Rapid clicks on Apply and Merge each produced a single submission in isolated native tests. The stale revert path checked the displayed commit and both parents before continuing.

A rapid pair of clicks on Apply and Merge produced one submission per action in isolated GPUI sessions. The displayed integration and both parent commits were independently checked.

**Acceptance**  Tests match candidate SHA. Failed checks shown. Merge in disposable branch, then revert. Quick path skips plan.

The first compound rotation on the saved lantern received a late Unity hierarchy notification. The fixture stopped before Save. Three matching reads and one Undo confirmed a clean scene and the original scene digest. No second commit was sent to that fixture.

A fresh local merge then showed the exact non-collider lantern moving from (0°, 25°, 0°) to (20°, 25°, 0°). The summary presents a local axis and angle for a complete compound rotation. The raw values remain available. A second Editor imported the merged scene and verified both same-named instances. Additional media and ambiguous cases remain open.

**Evidence**  pass100/apply-burst-aq/input.log · pass100/merge-burst-aq/input.log · pass100/apply-burst-an/input.log · pass100/merge-burst-an/input.log · pass100/discard-an.log · pass100/quick-am-results.json · pass100/active-am-Apply/independent.log · pass100/active-am-Discard/independent.log · pass100/active-am-capture/Apply.png · pass100/active-am-capture/Discard.png · pass100/active-ak-Apply/run.log · pass100/receipt-ak.log · pass100/receipt-af/verified.json · pass100/quick-receipts-z3.json · pass100/blocker-test/recheck.log · pass100/notice-python.log · pass100/branch-w/verified.json · pass100/s-import/verified.json · pass100/twins-t/verified.json · pass100/texture-t/verified.json · pass100/rotation-q/preview.png · pass100/rotation-q.log · pass100/rotation-q/input.log · pass100/compound2-imported/verified.json · pass100/compound2-review.log · pass100/compound-source/recovered.json · combined64/studio69c/four.log · combined64/studio69c/scene.log · impact54/core62c.log · scene58/review1.log · scene58/verify-merged.log · scene58/planned-scene.log · impact54/planned-merge.log · impact54/planned-image.log · impact54/planned-apply.log · impact54/planned-discard.log · impact54/combined-image-lens.log · impact54/combined-image-merge.log · impact54/combined-image-image.log · impact54/combined-image-apply.log · impact54/combined-image-discard.log · impact54/final-recheck.log · impact54/verify57.log · impact54/merge57-parents.txt · impact54/merge-parents.txt · checked3-workspace.log · ledger.md · review36/integrated6.log · phone48/rerun.log · phone48/adapter2.log · project49/combined-swift/test.log · project49/combined-parallel.log · project49/fix-passed.log · project51/packaged/input.log · project51/serial.log · project51/phone52/simulator.log

### M14 · Tool discovery and direct use

**Partial** · Depends on M05 M06 · Reference pages 02,10,16

Each of the 191 tools has a short “What to check” guide. The palette also searches those guides when names and aliases find no match. Try “joint weights” for the mesh auditor or “clipped subtitle” for localization QA. “Stack trace” retains the original Unity Console route. The guide describes what to inspect and makes no claim about the result.

Secondary tool docks offer the owning controls, favorites and related panels for all 65 pinnable destinations. These routes cover 190 registered tools. Home retains the remaining tool. Specialized docks show local results for Lighting, Materials, VFX, Cutscenes, Music, Surface Audio, Terrain, Scene Dressing, Store Kit, Golden tests, Accessibility, Soak, Heatmaps, Crashes, and Credits. Signed fixtures exercised two crash stacks and the Credits proposal and original beside Scene with another tool in view. The signed Mac paint sweep covered 528 combinations across 66 destinations. See P280, P282 and P283 in the [ledger](ledger.md). P276 used native input against Unity 6000.5.10f1 to switch the Accessibility simulation beside live Scene and Golden tests. Opening a panel never executes its tool. Route coverage alone does not verify every tool’s inputs or outputs. P208 verified opening and closing the paired Materials preview alongside Lighting and Scene after a cold restart. The fixture showed the empty state. P288 verified the recorded Build Profiles diagnostics for Android and P289 verified Coverage gap navigation with distinct source files, both through signed Mac input beside Scene.

Signed P297–P299 input showed the 107-step generated route beside Scene while Lighting was active and opened version-1 saved level maps in Project. Pointer, Return, Space, modifier and wrong-focus checks passed with matching project and index identity. The 396-observation GPUI paint sweep passed. P300 built and reopened disposable 3D and 2D levels through the live Unity bridge, with stale, dirty and duplicate destination checks. Signed Mac input built a fresh blockout with all NavMesh markers reachable while Scene remained open. P301 verified the Levels Workflow output review. P302 showed the stale-file reason in the review canvas and reopened the original map with Refresh. P303 verified the exact saved map and Unity NavMesh report beside live Scene, including Refresh after replacement and Escape back to Levels. Complete comparison coverage across the other tools remains open.

P343 signed macOS input verified Enemy AI draft isolation, stale-write refusal, building the exact tree in Unity and watching the matching agent beside live Scene. After Stop watching and Play Mode exit, the Unity error Console was clear. General scene overlays and trace replay remain open. See [P343](ledger.md#inspect-the-exact-running-enemy-ai-tree-beside-scene--p343).

P344 verified cloth range input and project reset in disposable offline fixtures. A separate signed run reviewed eight real Blender shards beside live Scene, built both Unity prefabs and matched their saved Rigidbody masses to the reviewed 358.4 kg total. P362 added native shard selection beside the saved Scene and refused a stale FBX at the build action. The separate attached Editor refused changes to all five reviewed inputs and verified the saved pair in Play Mode with eight convex rigidbodies. P363 used native Mac input to orbit both reviewed FBX models together beside the saved Scene and refused a same-size replacement with the original modification time. See [P363](ledger.md#orbit-exact-physics-fx-models-beside-scene--p363). Cloth and ragdoll Play Mode and interrupted prefab write recovery remain open. See [P344](ledger.md#review-physics-fx-plans-and-build-the-exact-unity-prefabs--p344) and [P362](ledger.md#review-exact-physics-fx-inputs-and-play-the-resulting-prefab--p362).

P345 verified paged A/B Tweak comparison beside Scene. Native attached Edit Mode input applied each reviewed preset, refused externally replaced data, and reloaded the revision explicitly. The saved scene stayed unchanged and the error Console was clear. See [P345](ledger.md#compare-exact-presets-and-refuse-stale-tweak-apply--p345).

P346 verified saved Feel Tuner comparison at a shared playhead and cleared the reference on project switch. Native input with Unity attached then applied the profile beside live Scene and independently matched the three saved movement parameters. Play Mode response verification remains open. See [P346](ledger.md#compare-movement-drafts-on-the-same-jump-clock--p346).

Saved image generations expose their response-ordered original variants from Workflow. Signed Mac input switched variants beside Scene, rejected changed bytes on Refresh and returned to the exact event without staging or approval. See [P310](ledger.md#switch-between-the-exact-generated-images-beside-scene--p310).

Saved Blend and Mirror repairs retain the actual source and repaired texture as two repeating grids. The local MCP verified both outputs and the role restrictions. Signed Mac input zoomed the Mirror comparison beside Scene, rejected a replacement and recovered the exact saved pixels. See [P311](ledger.md#review-the-exact-texture-repeat-before-and-after-repair--p311).

Tools on iPhone now uses the same 66 destinations and 191 tool IDs. The workspace directory supplies role forms. A panel can suggest files by format, open the checkpoint preview, and prepare a contextual plan. Restricted tools remain restricted.

The palette resolves 191 registered tool IDs and common terms such as graybox, lightmaps and foley. Favorite and recent tools reopen their original panels without dispatch. Only tool IDs persist. Tool-specific controls, manual actions and result handoffs still vary by destination. The [per-tool integration audit](tool-integration-review.md) covers all 66 destinations and specifies a result preview and next action for each of the 191 tools. Native checks exercised the shared ability form, combat comparison and camera diagram. Per-tool execution and result acceptance remain open. A fresh network-disabled inventory comparison matched the 191 tool guides, 444 role grants and three generated files. See [P353](ledger.md#verify-the-complete-tool-integration-inventory--p353). The Inspector now labels and scopes supported panel output sets. A native Music handoff opened the selected stem in Review and returned to the same selection with Scene visible. The pinned Surface Audio dock separates imported and staged takes and opens the exact selected waveform. Native input verified the offline build error, return to Materials and clearing the selection when switching fixtures. See pass100/surface-audio-p19/verified.json. **Use selected Project file** fills an empty compatible path input while preserving text Undo. Shader Check passed the native handoff and Undo/Redo. See pass100/project-file-cr/verified.json. Saved Codex tool results can open the owning tool and return to the same recorded event. The native Unity Console fixture verified the exact round trip, original SQLite event and unchanged worktree. See pass100/recorded-tool-cv/verified.json. Project switches retire read-only Review results and their pending reads, even when the two Studio instances share the visible preview root. The native fixture also verified that returning to the previous Studio leaves its earlier Review visit retired. See pass100/output-switch-cy/verified.json. Refresh now rereads the selected item within a tool’s result set. Project outputs switches to the full catalog explicitly. A native material replay verified all seven files, the unchanged Normal-map hash, the visible saved Scene, and return to the same draft. See pass100/material-review-db/verified.json. P213 replayed all 191 IDs through the Mac palette, checked a freshly painted pin control and kept the saved Scene on all 56 tool-bearing destinations. Home now shows game_context_snapshot in the Inspector slot. Draft insertion and Undo and Redo passed after moving review guidance below editable controls. Tool execution remains a separate check.

- [x] Use Ctrl+K and Cmd+K to find and pin a tool. Restart, open its assigned panel, unpin and restart again. Confirm the recent item opens the same tool and that only tool IDs are persisted.
- [x] Run the local mesh auditor without Codex from Forge. Match findings to the displayed GLB, switch between four tiers and clear the prior findings on selection change.
- [x] Run a local texture seam check and compare narrow blend, wide blend and mirror in a repeating grid. Stage a single texture, restart, approve and verify its original dimensions without Codex.
- [ ] Complete validated forms and disabled reasons. Keep every tool individually callable under its original grants. P219 shares conditional requirements between preview and request construction for 13 more tools. Seven role-scoped direct calls verified the tested prerequisites and outputs with the network disabled. See [P219](ledger.md#show-prerequisites-as-users-draft-tool-inputs--p219). P221 confirmed conditional mode and draft retention through an offline reconnect with actual macOS keyboard and pointer input. See [P221](ledger.md#retain-tool-drafts-during-a-same-owner-reconnect--p221).
- [ ] Attach a preview or a clear read-only report to every result and run every eligible direct action with Codex offline. P230 verified compiled schemas and role grants for all 191 tools. P232 ran six offline direct calls across Terrain, Accessibility, Model Audit and Localization without changing the inputs. P233 and P235–P237 add exact comparison previews for Accessibility and Sketch Level. Offline MCP probes verified each tool's exact archived comparisons. Signed P237 input verified Sketch Level import, review beside Scene, explicit Apply, Save, one Undo and reopen. Signed P238 Accessibility and Sketch Workflow replays verified original pixels beside Scene, Refresh rejecting replacements and return to the originating event. P238 stages agent cleanup for explicit visual review with revision checks and one local Undo. Signed P239 verified the Sketch import comparison and decisions before scrolling, live mapping changes, navigation back to the comparison and Cancel preserving the saved sketch. Signed P240 retest clicked each archived UI resolution wireframe beside Scene, rejected a replacement and returned to the originating Workflow event. P241 verified native action inspection, Discard, Apply, Save and Revert beside Scene. P242 verified ordered wireframes from both permitted roles without writing flow or Assets. P243 verified that offline wiring and a failed flow save leave the asset tree untouched. P301 opened the exact managed Levels result and its route beside Scene, rejected changed archive bytes and returned to the originating event. The attached repeat build showed Unity’s refusal and preserved the original project files. See [P301](ledger.md#review-a-saved-generated-level-and-report-unity-build-outcomes--p301).

The direct mesh auditor now shows the selected file, digest and budget. It explains loading, missing, oversized, unsupported and Git LFS states and binds clicks to the reviewed take. No tool grants changed. Signed macOS pointer input also opened a pending model's Current and Proposed resource comparison beside Scene. The reviewed fixture inputs remained untouched and the review remained pending. See [P403](ledger.md#compare-source-model-budgets-beside-scene-before-approval--p403). Signed Mac pointer input also opened both saved audit results from Workflow Activity beside Scene. See [P404](ledger.md#show-the-saved-model-audit-in-workflow--p404). Unity importer budget verification remains open.

The same shared tool form now places Preview inputs above long fields and keeps its validation reason visible in compact docks. Native input compared French and Japanese on the same localization entry, distinguished missing and empty translations, and changed the sample width beside Scene. The offline Materials path opened the selected Normal map from Inputs and returned to the same channel. See pass100/compact-tool-input-p45/verified.json, pass100/localization-preview-p44/verified.json and pass100/offline-tool-results-p39/verified.json. These are local previews and preserve the existing tool approval path. Signed P384 input compared proposed text with the attached Unity String Table beside Scene, refused a changed row without writing any files, then saved and reopened the reviewed French table. See [P384](ledger.md#compare-saved-unity-translations-before-applying--p384).

The installed role inventory now generates input schemas for each of the 191 tool IDs. Local validation and editable drafts retain the original permissions. The AC native replay reached Add to draft but lost text Undo while the composer was hidden.

An offline Ability form opened the Codex draft after insertion and passed Undo and Redo. In a separate six-click replay the local balance preview recalculated Slash damage for level 1, level 20 and an armored target. The draft stayed intact. No task, project change or external request occurred.

The direct procedural sound preview shares the generator signal. BA compares Raw and Mastered using the production audio path and limits monitoring gain. The fixture checks invalid inputs and take identity. No live speaker output is claimed.

The built-in access report checked 191 tools against eight roles across 66 destinations. Among 1,528 combinations, 1,084 had no grant, 274 were permitted by role and 170 needed further checks. The offline report does not establish live availability or successful dispatch.

The disconnected native role panel showed a restricted Save selector, confirmed the ability preview and preserved the draft. The matching schema matrix covers all eight roles. This test opened no provider or live job.

Access now links to the relevant local settings section and returns to the original input draft. The offline inventory exercised 1,528 tool and role pairs with 444 grants. A native fixture compared two silent effect previews and invalidated the earlier take. The new settings round trip still needs a focused run.

The read-only JSON inspector passed nested browsing, page movement, field restoration and rejection of two expired callbacks. The role panel opened Installed tools and returned to the same form with its restricted Save choice and unmodified draft.

The Inputs panel now exposes action-specific requirements. Native checks covered restricted Save, settings return, a nested report, an editable form and the combat comparison. The first camera replay failed to select the half-time and reverse controls. The sound replay stopped on a focus or input guard before completion.

The camera preview now puts its blend samples and Reverse above the diagram. Native input exercised 12 steps, including 75% ease-out weight at half-time, the reverse transition and landscape, square and portrait framing. The source draft stayed unchanged. The diagram models the selected framing and director timing locally. It does not claim a live camera feed.

Built VFX captures retain eight selectable frames with simulation times and particle counts, a contact sheet and an optional GIF encoded in the desktop. Review opens the selected PNG beside Scene. The native macOS fixture preserved the selected frame and its decoded hash through Refresh and returned with Escape. The saved Scene decoded to the supplied bytes even while newer indexed particle samples were present in the Bridge capture directory. The drawer labels the built prefab, and pending captures are scoped to the current Studio and draft. The VFX panel and docked preview play saved samples at their recorded intervals with Play, Pause, 0.5×, 1×, 2×, and direct selection. Both passed native offline input. The docked run kept Lighting and the saved Scene visible. Separate attached Unity runs produced eight nonblank frames in each of Built-in and active URP 17.5. The role-scoped VFX tool now publishes a separate verified contact sheet, frame set and optional GIF per request. Two overlapping 3D Modeling requests and a later 2D/UI request retained their own bytes. The Audio & Sound role was denied. Saved Workflow receipts show sample order and time beside Scene. Native macOS replay selected a fractional sample, refused its replaced PNG on Refresh and returned to the same Workflow event. The Cutscene receipt route passed its own replacement and return checks. See pass100/recorded-vfx-p104/{replay,cutscene}/verified.json. Recorded role captures also play verified samples at 0.5×, 1× and 2× in Review. Native input blocked playback when an unselected frame was changed, restored it, stepped while paused and returned to the contact sheet and the original event. See pass100/recorded-vfx-p105-caption/replay/verified.json.

The 2D Animation panel keeps the frame and action selectors above timing, generation and import. Native macOS input tested the disabled Previous button, frame stepping, selecting frame 4, exact source-file Review beside the saved Scene, same-frame return, and switching actions and sets. Browsing left the disposable checkout clean. The separate hold action changed frame 4 from 100 to 200 ms while preserving all sprite pixels. The signed source passed 1,062 locked desktop tests and 396 GPUI paint callbacks. No live Unity import or generation was run for this check. See pass100/animation-review-p30/verified.json.

2D Animation can now prepare a packed sheet in a local preview cache. The native fixture inspected the frame rectangle, pivot and hold at frame 2, then opened the exact PNG and JSON in Review beside the saved Scene. Review refused a replaced PNG, reloaded the original bytes and returned to the same frame. An empty set showed its error and left the prior set ready to inspect. The fixture retained every tracked source and Assets file. See pass100/sheet-preview-p33/verified.json.

The role tool can also open its recorded packed sheet from the producing Workflow task. The native fixture checked two frames, the Unity pivot, a shorter hold on the second frame and a replaced manifest. The compact preview kept Scene visible in its disconnected state. Play, Pause, Replay and keyboard stepping also passed native input with the cropped sprite and original atlas both visible. The producing task can also submit the verified PNG and JSON pair directly to Tier 2. A native macOS fixture refused changed bytes, preserved one pending revision across concurrent retries, played and stepped the pending clip, canceled once, and then imported both exact files in one disposable role commit. The attached Unity path requires the exact approval commit and both verified files. On macOS, an explicit install plan and confirmation created the clip and an optional Animator controller in the integrated disposable project. Targeted Unity EditMode and PlayMode each passed. Scene stayed visible with streaming disabled for the test. See `pass100/recorded-sheet-p97-native/verified.json`, `pass100/animation-playback-p98-native/verified.json`, `pass100/animation-submit-p99-native/verified.json` and `pass100/animation-install-p101-native/verified.json`.

The processed frame results also open from their Workflow event before packing. Native macOS input stepped both frames with Scene visible, verified the saved second pose after replacing a working PNG, and kept Review from responding to arrows while Scene had focus. The signed source passed 1,075 locked desktop tests and 396 GPUI paint checks. See pass100/animation-frames-p100k-native/verified.json.

Texture Upscale records one before-and-after comparison for each successful input. The local role test kept two same-named textures distinct and reported a corrupt input between them. Native Workflow review selected the second comparison beside Scene, refused a changed PNG and returned to the same event. See `pass100/recorded-upscale-p106-native/replay/verified.json`. A separate signed Materials replay ran the local nearest-neighbour scaler directly on two same-named textures, preserved both sources and opened the second result in Review while Scene stayed visible. See `pass100/direct-upscale-p107/replay/verified.json`. P158 verified private project preview, exact PNG/licence/provenance staging, cancel, restart recovery and one reviewed local commit using signed macOS input. See `pass100/upscale-stage-p158/verified.json`. Signed macOS pointer input also verified the exact Project PNG entering the Upscale dock, repeat selection deduplication, and comparison and exact output beside Scene without staging. See `pass100/project-upscale-p159/verified.json`. Unity import and optional GPU scaling remain open.

3D motion rendering now retains each clip’s ordered contact sheet in the producing Workflow. A local role-scoped render confirmed two colliding clip names, independent overlapping requests and exact PNG digests. Signed macOS input selected the second sheet beside the saved Scene, refused replacement bytes and returned to the same Workflow event. The original Git and SQLite fixture records matched after the replay. See [the motion contact sheet evidence](ledger.md#review-exact-3d-motion-contact-sheets-beside-scene--p127). P163 added angle and frame-time selection from the verified sheet beside Scene. Native input selected the side view at 0.750 s, returned to the full sheet, and rejected replacement bytes. See `pass100/motion-samples-p163/replay/verified.json`. P165 verified Project GLB → exact motion samples beside a saved Scene, including an animated clip and a static turntable. The asset bytes, Git head and approval queue matched after the native replay. See `pass100/project-motion-p165/verified.json`. Continuous scrubbing and Unity placement remain open.

Shader Preview retains the exact Unity render in the producing Workflow. A live URP run verified that Unity's PNG, the role response and the saved file matched. A separate signed macOS replay opened those pixels beside a saved Scene, refused a replacement and returned to the same event. Materials can render a selected material on the attached Edit Mode Editor without Codex. Signed macOS input opened that exact render beside a fresh Scene still and returned to the tool. Shader previews use a separate cache from offline Scene frames. Same-session A/B on a fixed built-in mesh verifies both captures beside Scene and shows cached compiler diagnostics per capture. A selected Project shader also opens Shader Check in Materials. The direct check reports local source lint and platform estimates with Unity compilation labeled unchecked. A recorded Shader Check in Workflow shows compiler status, lint and both estimates separately. Signed GPUI input replay verified the skipped compiler, the mobile and desktop estimates and the round trip to Materials using synthetic history. See `pass100/saved-shader-p116/verified-replay/verified.json`. Real bound object comparisons and broader render-pipeline verification remain open. See `pass100/shader-diagnostics-p111/{unity-verified.json,diagnostic-error.json,isolated-native.log,shader-pair.png}`. See `pass100/shader-preview-p108/{unity-verified.json,replay/verified.json}` and `pass100/direct-shader-p109/{unity-isolated-verified.json,isolated-native.log}`.

The Terrain panel opens local loose and archived texture candidates beside Scene. A signed macOS input run verified the single and tiled views, an unchanged saved Scene region and zero project writes during review. Import through the separate Use texture control passed an earlier native run. The live provider thumbnail remains untested. See `pass100/terrain-texture-p119/verified.json`.

P244 verified repeat selection of one sketch in separate staged turns and retained explicit Apply and Save. P246 verified the exact Narrative branch and finding beside Scene. P247 verified a Progression re-check that preserved selection and blocked the invalid route. P248 and P249 passed direct offline Tutorial and Items role checks. Signed Mac input also finished the Tutorial rehearsal and verified an exact Items weight save. See the P244–P249 entries in the evidence ledger.

The palette searches all 66 destination names and groups callable tools separately. Signed macOS input checked wrapping between offscreen results and opened Build Profiles while the saved Scene remained visible. See [P261–P262](ledger.md#keep-studio-pages-visible-when-tools-match-the-same-search--p261). Asset matches use Project’s bounded background index. Signed macOS input opened the exact image beside Scene and returned to Build Profiles using Escape. See [P263–P264](ledger.md#search-project-assets-without-blocking-the-palette--p263). Signed input then verified exact 1:1 display, replacement with a second same-named file from another folder, and direct return to the originating panel. See [P265–P266](ledger.md#reuse-asset-search-entries-when-the-palette-query-changes--p265).

The docked Environment day preview now fits all 24 hours beside Scene. Native input selected the last half hour and stepped across midnight in both directions. The marker and readouts matched each selection. The role probe verified spec validation, the daily samples and deterministic weather timing. Attached Unity Build and Live remain open. See [P338](ledger.md#scrub-a-full-environment-day-beside-scene--p338).

P339 tested the Environment panel across two native project switches. Each project reopened its own saved spec and the unsaved draft cleared. Build and Live are scoped to the initiating project. Attached Unity completion during a switch still needs verification. See [P339](ledger.md#keep-environment-drafts-and-unity-actions-with-their-project--p339).

P340 verified the direct Feel and Vehicle previews beside Scene. Native input compared jump arcs, edited and saved a torque point and opened the matching Hill Climb map. Build and Apply in attached Unity remain open. See [P340](ledger.md#fit-gameplay-previews-beside-scene--p340).

P347 added a scrubbable acceleration and gear estimate beside Scene. The signed native replay verified three shared playhead positions. A separate attached Unity run matched three serialized values after applying the Kart profile from the panel. Track Build and Play Mode controller response remain open. See [P347](ledger.md#scrub-estimated-acceleration-and-gears-beside-scene--p347).

P341 verified that both gameplay panels reset unsaved changes between projects and can reopen each project’s explicit saves beside Scene. See [P341](ledger.md#keep-feel-and-vehicle-drafts-with-their-project--p341).

P342 verified independent camera drafts, stale-source refusal, reload and attached Unity Build and Edit Mode preview beside Scene. The built-in rig path passed. Verify Cinemachine and Play Mode state blends before closing camera acceptance. See [P342](ledger.md#keep-cameras-previews-and-edits-with-the-selected-file--p342).

**Acceptance**  Inventory diff has no unexplained omissions. Manual mode runs without Codex. No role gains privileges through a bundle.

**Evidence**  pass100/vfx-mcp-vx03/verified.json · pass100/vfx-desktop-vx03/verified.json · pass100/paint-vx03.log · impact54/studio100vx03-tests.log · pass100/vfx-review-05/verified.json · pass100/vfx-review-05/preview.png-small.png · pass100/vfx-live-urp-05/verified.json · pass100/vfx-live-04/verified.json · pass100/paint-vfx05.log · impact54/studio100vfx05-tests.log · pass100/camera-rig-bj/input.log · pass100/camera-rig-bj/preview.png-small.png · pass100/camera-rig-bj.log · pass100/access-bh/verified.json · pass100/access-settings-bh/verified.json · pass100/tool-form-bh/verified.json · pass100/combat-bh/verified.json · pass100/camera-rig-bh.log · pass100/sound-bh/input.log · pass100/json-review-bg/verified.json · pass100/access-settings-bg/verified.json · pass100/bf-access-verified.json · pass100/sound-bd.log · combined64/studio100bf-inventory.log · pass100/access-be.log · pass100/access-be/preview.png-small.png · pass100/be-access-verified.json · pass100/bd-access-verified.json · combined64/studio100bd-inventory.log · pass100/sound-az.log · pass100/master-fixture-ba3.log · impact54/studio100ba-tests.log · pass100/tool-form-ad/verified.json · pass100/combat-ad/verified.json · combined64/studio100ac-inventory.log · pass100/tool-form-ac/input.log · pass100/exact-b4272d9c-metadata.log · impact54/studio66-tile.log · pages62/mesh/inventory.log · catalog60/inventory.log · catalog60/handoff.log · impact54/planned-pins.log · impact54/inventory57.log · impact54/combined-image-pins.log · descriptions.json · describe.log · role-inventory.json · routes3.log · material4.log · routes4.log · scene30/input2/input.log · tools30.log · role-inventory.json

P411 verified the saved Doctor Quick checks and Setup handoff beside the offline Scene from a signed Mac Workflow, with exact role-scoped local results and no Codex. See [P411](ledger.md#read-a-saved-setup-diagnostic-from-workflow-beside-scene--p411).

P412 verified saved starter-kit folder and dependency checks, Setup handoff and return to the recorded Workflow event beside the offline Scene. Its separate Review replay showed per-texture Current and Proposed labels bound to the saved Unity import measurements. See [P412](ledger.md#identify-texture-variants-and-review-saved-starter-kit-checks--p412).

P413 verified the recorded usage totals by role beside the offline Scene, opened Usage & budgets and returned to the selected Workflow event. A separate direct local call verified the allowed and denied role cases. See [P413](ledger.md#inspect-recorded-token-usage-beside-scene-and-repeat-local-workflow-journeys--p413).

### M15 · Project browser and Asset Forge

**Partial** · Depends on M08 M12 M14 · Reference pages 05,10

Project indexes up to 32,000 files or 100,000 visited entries on a worker. The scanner handles 64 folder components, reports partial results beyond limits and cancels when the owner goes away. The Review catalog has a separate limit and can open a specific file beyond its first page. Each Project page watches up to 80 items for changes. The grid handles small images, self-contained GLBs, PCM16 WAVs and unresolved LFS pointers. Selection adds image dimensions, a text excerpt, audio playback, orbit, GIF frames and silent MP4/MOV samples on Mac. Enter opens Review. Escape returns to Project. A clip's sample follows the selection only when the project path and file digest match. Supported imported assets can request a Unity thumbnail in Review when connected.

Local tests reached both scan limits and restored an image from a Git LFS object while it was selected. The notice changed to the decoded image and the grid refreshed. The lab issued the checkout with Git transports disabled.

Project now shows the imported Unity thumbnail in the dock and on the selected tile. On a capable attached Editor, choose **Move…**, enter a destination, then check the thumbnail, original path, new path and Unity ID. Escape cancels. **Move in Unity** uses a single reviewed plan. Newly starred Unity assets follow the GUID across moves. A material rename and a referenced prefab move passed on Mac with the live Scene still visible.

- [x] Run 285 native observations across six offline Forge suites. Check the enlarged image height, visible staging control, archived images and audio, four-entry history, competing approvals and stale replacement.
- [x] Inspect separate red, green, blue and alpha planes, then compare tile repairs. Resume the staged mirror after restart. Confirm within a 740-point window and verify the commit, original resolution and receipt.
- [x] Extend and toggle a Project selection in filtered order while keeping one primary preview. Refuse a grouped move. Compare red, green, blue and alpha in Forge, preserve the selected channel across A/B and keep the approved output in color.
- [x] On a Mac with Unity offline, follow a uniquely identified moved model and ignore the replacement at its old path. Leave ambiguous IDs unresolved. Recheck after restoring the original, unpin a missing model and reopen older path-only bookmarks. The offline lookup requires a complete index of at most 4,096 files. It only reads identity headers.
- [x] Download one reviewed object from a disposable local bare Git LFS origin to cache and verify the result while preserving local edits.
- [x] Compare opaque, masked and translucent embedded GLB base maps in Forge. Verify the material alpha, double-sided flag, binary chunk and approved bytes. Intersecting translucent surfaces use approximate ordering.
- [ ] Verify network Git LFS retrieval and authenticated access separately. Repeat favorite recovery on Windows and Linux and verify memory and external edits across platforms.
- [x] Stage a static GLB, compare its variants with matched orbit, zoom, wireframe and grid, cancel, resume and commit the verified selection once. Preserve unrelated staged work and the original.
- [x] Compare with the existing project copy before replacing it, including after a change to the source. Retain the Unity ID. Block stale branch, source, file and identity changes. Inspect or discard a verified pending copy if its source is unavailable.
- [x] Preview local image tints and quieter audio, then verify the approved PNG and WAV in the disposable Editor. Detect a missing GLB importer and recheck after the lab gains support.
- [x] Compare the saved text and attached Unity dependency lists for an approved model. Page through four results, replace it through explicit approval and verify the actual saved references after reimport and reopening.
- [x] Inspect GLB sets UV 0 through UV 3 when authored. Switch between two independently encoded sets in a native fixture, isolate out-of-tile and collapsed faces, enlarge the map and retain orbit and variant controls. Show missing data separately. Report open index edges, edges on more than two faces and collapsed geometry.
- [x] Open local Forge approvals beyond the recent list. Check commit, parent, digest and source mismatch. Compare the model at a matched orbit, zoom an earlier image, play and leave an earlier recording. Require a new decision when pending and historical bytes match.
- [x] Open **Asset Forge → Approved** with a moved original and deleted import. Orbit, compare and return without restoring either file. Refuse an unavailable local Git LFS object. Recover the verified object with one **Retry preview** in the same window.
- [x] Page four approvals by source. Inspect every row, navigate back and refresh without losing the page. Detect a newer revision committed by another editor, then follow the same source to its new page and inspect both revisions. The latest signed macOS fixture also repeated the stale selection and rapid-click checks. [P203](ledger.md#recheck-keyboard-routes-and-competing-forge-decisions--p203)
- [x] Render supported embedded opaque GLB base colors with the selected UV set, wrapping and texture transform. Switch between the texture, solid tint and wireframe at the same orbit. Approve one variant and compare its SHA-256, imported mesh, texture and two UV sets in Unity. Capture a real URP PlayMode frame twice.
- [x] Enlarge image and model previews beside Scene. Maintain camera, texture and wireframe settings through variant switches. Test a masked GLB with the second surface visible through the cutout on CPU and Metal.
- [ ] Add drag and drop, pivot editing, LOD, wider dependency coverage and move checks across supported types. Extend material support to normal maps, metallic and roughness channels and verify intersecting translucent objects with the Unity render. Check texture filtering at different distances.

**Manual Forge**  The flagged editor keeps the Scene beside the tool. The local review queue is separate from agent approvals. A confirmation commits the exact asset and necessary metadata on the named project branch. The attached Editor can then reimport and report the actual object. A receipt alone cannot verify rendering. See [how to repeat the run](../../tools/editor-lab/README.md#stage-and-approve-a-local-variant).

A GLB in Asset Review can switch between the model and its UV sets. Isolate collapsed or out-of-tile faces and return to the previous orbit. A local input replay checked the actual model digest, seven observations and four different window captures. Tiling can be intentional.

Material review displayed two UV sets and the normal, metallic and roughness channels. The local model test compared four exact channel buffers and returned to the previous orbit. No import occurred.

A drag from a selected, verified Project tile onto a visible folder proposes the same filename there. A native fixture captured the proposed path and source thumbnail and cancelled with Escape. No plan or move was sent. A separate attached replay verified keyboard review and material move, then tracked the same material through an external move after restart. The referenced prefab moved out and back with Unity identity and scene hashes intact. See pass100/project-folder-cg-preview/verified.json and pass100/project-move-live-cg/verified.json.

The native dock now keeps the camera while switching complete named detail levels. The source lantern rendered 224 or 12 triangles. A separate painted-image check verified the bottom-left sprite pivot at (0.25, 0.75) on a non-square image. No importer write or runtime distance change is implied.

Project now reviews a whole-image single PNG pivot against the imported Unity sprite. The signed native replay showed both positions beside Scene, invalidated Apply when the draft changed, and checked explicit Apply, toolbar Undo, Cmd+Shift+Z and Cmd+Z from Project. The attached Unity Editor kept the image and sprite IDs intact and restored the original metadata bytes. Multi-sprite atlases and further material and LOD comparisons remain open. See pass100/project-pivot-p28b/verified.json and enlarged-review.png.

The model viewer now respects authored texture filtering. Ten local renderer checks passed on the Mac, including real Metal output. The native viewer replay changed detail groups and kept the original GLB intact.

Performance → Import audit now opens three interactive geometry candidates beside Scene for a self-contained GLB. Native macOS input verified preview, Cancel, and explicit Apply with live Unity 6000.5.10f1. Unity confirmed the exact reviewed hashes and three prefab levels at 60%, 25%, and 6% screen height. Imported material and texture parity, other source formats, and the broader M15 action group remain open. See pass100/lod-review-p379/native-verified.json and preview-lod2.png.

The local GLB viewer passed 12 native observations and seven captures with synthetic material maps. Five channel buffers matched exactly, including alternate UVs, before returning to the original orbit. Imported Unity parity across platforms is still open.

Animation Review passed 22 native observations in a disposable two-clip GLB. The test checked the rendered pose, both scrub gestures, exact partial endpoint, paused stepping, fallback rate and rejection of old clip and model actions. These are review samples. Unity animation authoring has separate tests.

The native Project row retained its selection through reopen. Sprite comparison and edge review passed on fixture assets. Provider-backed generation and physical device review remain open.

Material map inspection passed 12 native observations and compared five exact channel buffers. Orbit was restored. No real asset was imported.

Reimport and sprite repair now capture the displayed receipt, Unity epoch, Forge visit and exact correction digest. Tests rejected a newer approval with the same bytes, changed destination, changed commit, replaced selection, reconnect and changed repair hash. Attached Unity correction remains a separate test.

Asset Forge steps through reference PNG mip levels on the same RGBA or individual channel across A/B. The enlarged preview kept Stage visible at 740 points with a saved Scene beside it. The native replay preserved source hashes and unrelated staging. A separate regression replay verified tile repair, staged restart and import at original resolution. See pass100/forge-mip-cj/mip-result.json and pass100/forge-tile-cj.log. Signed native Forge also staged the full-resolution Copper variant from Alpha mip 1, preserved a canceled approval, and restored the same pending revision after restart. One approval committed the exact staged PNG with a single receipt. The saved Scene stayed visible alongside the preview. See pass100/forge-mip-stage-p156/verified.json.

2D Animation now stages the exact packed PNG and manifest as one human Forge review. Native macOS input reopened the staged take after restart, blocked a same-size substitution, kept the saved Scene visible and restored an intentionally interrupted receipt without another commit. The existing two-window native Forge replay passed all 30 observations across ten staged pages. The attached Unity fixture then verified sprite slicing, the approved clip durations, optional controller creation and runtime frame holds. The native desktop installed both clips from the approved pair with the optional controller off. No additional Git commit was created. See pass100/sheet-unity-p35/verified.json and p35d-installed-with-scene.png. See pass100/sheet-forge-p34/verified.json and p34d-approved-atlas.png in that folder.

Audio Review now seeks silently from the waveform, carries the cue across A/B, and clamps it to both clips' duration. The native fixture verified ten steps and unchanged assets. An acoustic output check remains open. See pass100/audio-cue-cp/cues.json. Asset Forge retains the same cue while decoding each separate take. The signed native replay exercised six observations across Soft and Original and kept Git, staging and the source clip unchanged. See pass100/forge-audio-cq-confirmed/audio-cue-result.json.

The material preview shows its attached Editor's cached compiler messages beside the thumbnail. A live native test displayed the exact Metal compiler error of a broken fixture shader, refused a stale material hash and kept the scene and 339 source files unchanged. The platform and revision stay tied to the same attached Editor. See pass100/material-status-ck/interactive-first-message/verified.json.

**Acceptance**  Move a referenced prefab, inspect missing LFS data, send a model to staging and approve a verified variant.

**Evidence**  pass100/verify-bl-proof/tests.log · pass100/verify-bl-proof/meta.log · pass100/maps-bd.log · pass100/maps-bd/normal.png-small.png · pass100/asset-row-az.log · pass100/sprite-az.log · pass100/edges-az.log · pass100/clip-grid-at/verified.json · pass100/clip-grid-at/scrubbed.png-small.png · pass100/clip-grid-at/settle.png-small.png · pass100/maps-as/verified.json · pass100/maps-as/occlusion.png-small.png · pass100/lod-am.log · pass100/lod-am/fine.png-small.png · pass100/lod-am/coarse.png-small.png · pass100/lod-ak/verified.json · pass100/pivot-ak-visual.log · pass100/folder-drop-ak.log · pass100/asset-move-af/observations.json · pass100/asset-drift-af/observations.json · pass100/map-preview-z/verified.json · pass100/model-uv-wb/verified.json · pass100/uv-round-wb.log · impact54/dev69i-full.log · impact54/dev69i-catalog.log · combined64/dev69i-native.log · combined64/dev69c/forge.log · combined64/dev69c/forge/tile-resume.log · combined64/dev69a/project_selection.log · combined64/dev69a/forge.log · combined64/studio66-metal.log · impact54/studio66-blend.log · combined64/cutout2.log · pages62/RESULTS.md · impact54/maps63-pages.log · impact54/maps63-input.log · pages62/mesh/orbit2.log · pages62/mesh/unity/attached.png · retry61/RESULTS.md · impact54/retry61-input.log · retry61/report.log · catalog60/test2.log · forge59/RESULTS.md · impact54/forge59b-input.log · forge59/metal2.log · forge59/seed.log · impact54/planned-forge.log · impact54/RESULTS.md · impact54/reopened.xml · impact54/book57.log · impact54/combined-image-forge.log · thumb-ui2.log · gallery7.log · sets1.log · lower4.log · lower4-review-small.png · final9-lower.log · gallery9.log · sets5.log · scene30/browser35/input.log · project31.log · project49/RESULTS.md · project49/limits.log · project49/deep-lfs/first.log · project50/native-final.log · project50/clean/edit.xml · project50/final-console.json · forge53/RESULTS.md · forge53/approved.log · forge53/reopen-play.json

Signed macOS input dropped two same-named Finder images into Forge and opened both beside Scene. Save to Style Bible copied the exact bytes under separate names. Repeating Save recognized both existing copies and left the Git revision and workflow counts unchanged. See [P335](ledger.md#keep-finder-references-in-forge-and-save-without-collisions--p335).

### M16 · Lighting and cutscene Timeline

**Partial** · Depends on M09 M14 M15 · Reference pages 11,12

The attached Timeline rerun passed 121 EditMode cases. The new tests cover references from a closed scene, a prefab and hidden fields in loaded scenes, plus replacement rollback. The original scene rows and asset hashes matched. See the ledger for earlier failures and the one legacy Input Manager warning.

The attached Timeline suite passed 102 EditMode cases after matching both fixture controllers’ blend lengths. A separate fixed-camera URP lighting comparison left the scene clean. The first Apply and Restore trial left the lab dirty after Undo. The fixed version restored the exact serialized Light and Transform and returned to clean in a new clone. An attached Timeline voice change invalidated a stale draft. Refresh, Undo, Redo and one Save aligned the voice and line at 875 ms while preserving the 300 ms marker. See pass100/animation101/test102, pass100/north102/exercise and pass100/read-cue-e/verified.json.

The Music dock shows the original selected stem and its waveform beside an active tool. Native macOS input selected Bed.wav from the cue, opened that exact file in read-only Review, then returned to Materials and the same stem with Escape. The second stem retained its own waveform. The existing Inspector and direct Music entry points also opened the selected source paused. See pass100/music-dock-p16/verified.json.

A docked or detached Cutscenes panel can load a saved storyboard, browse its shots and show the exact saved cut while Materials stays active. The native macOS replay selected Beacon at 2.417 seconds, matched the rendered board to the saved still, reached the missing-still state and returned to Beacon. The full Timeline opened on the selected shot. A change to the saved script invalidated the old click and refreshed the preview before any seek. See pass100/storyboard-dock-p15/verified.json. The preview uses saved media with a labeled saved Scene.

The Cutscenes dock can browse the selected shot’s audio cues, show the waveform and open the exact recording beside Scene. Signed macOS input verified both cues, Escape to the same cue with Materials active, and refusal of an older cue after the storyboard changed with the same file size and timestamp. See [P356](ledger.md#inspect-storyboard-cues-directly-from-the-cutscenes-dock--p356).

The full Cutscenes Timeline opens the exact selected recording in paused waveform Review beside Scene. The native Mac fixture scrubbed and auditioned it, returned by Escape to the original cue and playhead, repeated with another recording, and rejected a same-size replacement with the original modification timestamp. See `pass100/story-cue-review-p355/verified.json`. The adjacent Scene was a saved capture and physical audio measurement remains open.

Light intensity and Undo passed on a prefab fixture. The saved storyboard plays silently at a 30 fps timebase. Select a shot, step across the cut and see missing boards. Media keys also control video samples. Music shortcuts change lane mute, solo and intensity. Mix status accounts for links, gain and active lanes.

A fixed camera rendered both sun settings over 42 meshes. The native divider, Apply and Restore matched nine independent Unity observations. A separate preset check verified the scene stayed clean after Save and that an unsaved Restore remained dirty. The linked instance is checked separately.

The exact linked sun was reviewed with an existing intensity override, a separate bounce override and a sibling instance. With selection fixed, two named Unity Undo entries restored the original and left the scene clean. Switching selection before Undo remains unverified. A separate 113-case Timeline run checked Auto, Linear, Hold, custom curves and explicit animation lengths.

- [x] Read changed XYZ camera keys from Unity. Detect a second edit before confirmation, keep the draft untouched until review, then verify Undo, Redo, one save and reopen. Keep unsupported interpolation and hand-authored tracks intact.
- [x] Open the second Music layer from the Inspector, view its three-second source waveform paused beside a saved Scene, and return to the same cue and layer with Escape. The two decoded stems and project hashes were checked in the Mac fixture at `b2bfdc8`.
- [x] Inspect the loudest sample, first overloaded frame and overlapping voice cues. Jump to a selected region, invalidate a changed recording and reopen the mix through a silent output.
- [x] Compare built-in and saved lighting presets on the same local material study. Pin one side, lock exposure, adjust the sun and reset. The cached Scene and project files stayed unchanged.
- [x] Preview applied lighting presets through the same Unity camera at matched exposure. Verify linked instances, overrides, restore, application and separate baking.
- [x] Drag the saved storyboard playhead across cuts, inspect the scheduled blend range and cue markers, stop at the final frame, step backwards and handle a missing board. Verify that switching to the palette releases the timeline controls.
- [x] Use a shared storyboard playhead for five lanes with a silent local waveform. Navigate simultaneous cues, missing media, animation and exact subframe times in GPUI.
- [x] In a disposable Unity project, import a planned Timeline with two overlapping audio cues, mixed sample rates and three signals. Inspect four frames and three independent assertions before and after a restart. Save once. The regular cameras use hard cuts.
- [x] Edit cue boundaries in a draft, Undo and Redo the edit, and verify a reviewed local save. Reject a replacement with the same size and timestamp.
- [x] Place and retime XYZ camera keys from the native editor, use draft Undo and Redo, save, reopen and discard a reset. Replay the saved script into Unity and verify the Director pose at 1.233 seconds.
- [x] Test optional Animator links with a real controller in EditMode. Verify normal and override controllers, wrong parameter types, ambiguous paths, preserved manual reactions and the exact signal binding from the saved script.
- [x] Refuse replacement of same-named objects, orphaned playables, prefab instances and assets shared with an inactive director. Verify original identities, bytes and Undo state.
- [x] Edit exact key time and XYZ with a preview, reject collisions, exercise field and draft Undo, and preserve external script replacements.
- [x] Select Linear or Hold in the position graph, Undo, Redo, save and reopen. Sample the generated Unity curves and Director positions on both sides of a key, including backward seeks.
- [x] Review an Animator cue in the open script. Preserve its pending fields across document changes, block conflicting operations and verify the local script history.
- [x] Play an actual generated Timeline in a disposable Editor. Compare the linked target, another Lamp sharing its controller and an unlinked control. Verify one delivery per case and cleanup.
- [x] Read Trigger names and transition hints on exact controller targets in Unity EditMode. Check omitted entries and reject ambiguous targets and stale arguments.
- [x] Use the native GPUI picker against a reopened Unity controller. Show LightUp and its Idle to Lit transition, omit the Bool, recheck the chosen Trigger, review the draft and verify unchanged sources.
- [x] Recheck the exact camera, move binding, time and enabled state in the attached plain-camera fixture. Restore the Director time and camera state after a failed evaluation.
- [x] Reject replacement of an edited playable, a generated rig with an additional component or child, a copied scene and a listener whose target would be destroyed.
- [x] Build and reopen a saved Timeline using the animation role in a disposable Editor. Confirm the scene hierarchy, source files, requested time and visual framing. The first comparison found a one-pixel difference in the close shot. See the shutdown incident in the ledger.
- [x] Navigate the diamond Trigger marker and simultaneous Audio and Dialogue events using real GPUI keys. Click Go to Shot to jump from 4.800 s to the exact Beacon cut at 2.400 s with Scene alongside.
- [x] Repeat the protected two-shot build with a role-scoped server and close both Editors cleanly. Render again after restart without a second Build. A second read in the reopened session matched both PNGs exactly. The cross-restart close shot still differed by one pixel.
- [x] Verify two Cinemachine 3.1.8 cameras through a 400 ms overlap. Check forward and reverse sampling at the cut and at 50% contribution, reject an incorrect incoming camera and restore output state after failure.
- [x] Check a linked and unlinked marker on its first observed crossing. Verify the receipt after returning to Edit Mode without issuing a second test.
The first source-length trim now preserves the artist clip while changing the Timeline clip. A separate Unity Timeline 1.8.13 fixture passed 125 EditMode cases with 56 scene rows and 186 protected files. The GPUI camera-cue fixture passed 14 observations including frame navigation without moving the selected key and discarding the local draft. See pass100/animation125/verified.json and pass100/frames-y.log.

- [x] Verify audible playback and bidirectional editing of supported tracks. Keep unsupported clips intact and preserve Codex history. See [P400](ledger.md#verify-both-saved-voice-stems-in-actual-unity-timeline-playmode--p400) and [P401](ledger.md#verify-cutscenes-stale-review-and-codex-history--p401).
- [x] Open the selected output device with its supported buffer, advance a silent mix, change gains, stop and reopen it. Verify Space, pause, resume and release on focus change in GPUI.
- [x] Check the mix with audible stems, changed files, alternate bindings and a physical output device. P160 verified play and resume on the Mac’s built-in CoreAudio output, Space pause and hold, focus loss without auto-resume, and same-size same-mtime source invalidation. See `pass100/story-voice-device-p160/verified.json`. P161 added Solo cue beside Scene and verified that the exact saved cue plays when a different clip is unavailable. Native Space replay began at 2.534 s, stopped at 6.534 s, and refused playback after a same-size, same-mtime source replacement. See `pass100/story-solo-p161/verified.json`. P162 replayed Shift+V on the signed Mac app, held the playhead under palette focus, and refused stale audio. See `pass100/story-solo-p161/remap/verified.json`. P399 measured both stems on the selected virtual output, verified the physical built-in route separately, and confirmed that changing devices pauses the audition without changing the default output. See [P399](ledger.md#choose-and-verify-a-cutscenes-audition-output--p399). Physical listening and other operating systems remain untested.

Camera review can include selected axes while keeping script timing and interpolation. Twenty native observations exercised selective preview, staleness, Back and Discard using a simulated peer. Adjacent-frame inspection and moving a selected key are separate controls.

An offline native Cutscenes run exercised one-frame changes and previous or next camera-key timing on an Animator trigger. The in-memory script stayed local. A separate Music check stopped when Tab could not return to the mix after closing a field.

A native in-memory Animator trigger moved a frame at a time and to adjacent camera keys. Music navigation passed 39 observations, including focus restoration on Cancel, mute, solo, intensity, simulated composition and stale response refusal. Physical playback and live Animator authoring still require their own evidence.

On 89a4a7bc the disconnected Cutscenes replay checked 21 states, including a single included key and stale omitted keys. The offline Lighting replay checked 14 clicks and five read-only proposal requests. Its start control was disabled. The installed Editor compiled the bake code. Actual lightmap generation remains open.

The native camera graph passed 20 observations with simulated Unity replies. A separate attached preset review captured four matched 960 × 540 frames, including an unsaved Restore. The empty GI scene check refused the built-in lighting reference before a bake.

The native key-copy replay previewed a new camera pose and tested one local Undo. Six separate live Unity lighting proposals and two read-only desktop proposals left all scene files unchanged. The separate Baked Draft run completed once in 12.6 seconds and generated one lightmap. All 11 output hashes and the scene hash matched after clean exit. Animator playback remains separate.

The separate saved-controller run at cf9d5e98 verified Beacon’s Idle → Lit transition, 0.25 second duration, normalized offset 0.125 and interruption order. Thirteen GPUI clicks covered 12 observed states without changing the source. Runtime Animator playback remains open.

Unity 6000.5.10f1 arm64 passed three attached PlayMode cases on saved Timeline cues, including a fixed 0.25 s Animator blend with 35 intermediate poses and an unbound object that stayed idle. The compile and Console checks were separate. Multi-layer acceptance and bidirectional track editing remain open. See [saved Timeline cue playback](ledger.md#verify-a-saved-timeline-cue-during-an-animator-blend--p227).

Signed native Animator Review read the attached controller beside Scene, showed its intended spec path and saved a new spec only after a separate click. Closing the review wrote nothing. The new spec matched the attached controller's state and clip. Existing spec, controller and metadata hashes stayed stable. See [attached controller checks](ledger.md#review-an-attached-unity-controller-before-saving-a-spec--p128). Multi-layer import and runtime transitions still need acceptance.

The disconnected storyboard replay moved a camera key, cancelled a gesture and stepped through localized subtitles. Attached partial motion edits require separate evidence.

The camera graph passed 18 local interval observations including two-key easing, exact quarter points and unchanged script data. The Scene pane used a saved capture. The separate attached Timeline length-only test preserved the animation, authored track and scene, checked Undo and Redo, and refused stale state.

The original AT input run passed 59 of 60 cases. An isolated repeat of the interrupted camera drag on the identical signed desktop, in a fresh project with the same six-second hold, passed all 28 observations including the height preview, Undo, Redo and Discard. No saved inputs changed. The cause of the original interruption remains unresolved. The 280 paint and six broader native checks passed separately.

The first camera-height rehearsal on this candidate lost its pending drag before release during the capture hold. The verifier rejected the trace. All four saved asset and design files matched the earlier passing fixture, and no height change was committed. Keep the first failure alongside any later repeat.

Native cue alignment, storyboard strip, easing, sample grid and key drag passed on AZ. The whole-path verifier rejected translated neighbours after Redo. The capture is retained for independent review. The original result remains a failure.

Camera pose duplication, one Undo, stale refusal and silent seam preview passed on disconnected GPUI. Timeline can retime three or more keys and space them by distance. The initial retiming checker failed on a second edit. All 27 recorded states matched using the applied draft as the next source. A new input run is due.

By distance passed 33 native camera observations with one Undo, unchanged coordinates and stale refusal. A separate whole-path replay passed. These were local drafts with a saved Scene frame.

The clip grid passed 22 observations including two rejected foreign drags. Voice, dialogue and boards passed 33. A camera drag canceled on window blur. The retiming verifier now checks the applied draft at full precision. Prior captured states passed the new verifier, with a fresh run still pending.

Two fresh native runs verified 27 precise retiming states including the applied camera key, one Undo and stale refusal. A separate 28-state drag checked discard after the earlier blur interruption.

The standalone sound form completed a new offline rehearsal, including an edit that expired the previous preview. It did not run a generator or establish audible device output.

**Acceptance**  Cancel restores lights. Audio cue round-trips and scrubs. Unsupported clips remain intact.

North Pier produced two matched-camera preset frames. A repeated Apply made a second profile while preserving the first. The separate unsaved probe test rejected an old review, added four light probes and a reflection probe, then used one Unity Undo to restore all 47 original rows. All 95 source assets and metadata retained their hashes.

**Evidence**  pass100/sound-bj.log · pass100/sound-bj/input.log · pass100/retime-bg.log · pass100/retime-bf.log · pass100/drag-control-bf.log · pass100/clip-grid-bd.log · pass100/cue-align-bd.log · pass100/drag-control-bd/input.log · pass100/retime-bd.log · pass100/retime-bf-tests.log · pass100/retime-bc-readback.log · pass100/distance-bd.log · pass100/distance-bd/preview.png-small.png · pass100/whole-path-bc.log · pass100/pose-ba.log · pass100/seam-bc/verified.json · pass100/retime-bc.log · pass100/retime-bc-readback.log · pass100/retime-bf-tests.log · pass100/cue-align-az.log · pass100/filmstrip-az.log · pass100/ease-az.log · pass100/clip-grid-az.log · pass100/whole-path-az.log · pass100/at-drag-repeat/result.json · pass100/key-drag-at.log · pass100/key-drag-at-review.json · pass100/ease-as/result.json · pass100/ease-as/preview.png-small.png · pass100/motion-parts-aq/verified.json · pass100/key-drag-aq.log · pass100/subtitles-aq.log · pass100/light-local.json · pass100/matched-aj/settings-matched/verified.json · pass100/matched-aj/preset-ui/verified.json · pass100/linked-j/check/verified.json · pass100/bake-study-output-ao/reconciled.json · pass100/blends-am/verified.json · pass100/blends-am/blend.png-small.png · pass100/pose-am.log · pass100/pose-am/preview.png-small.png · pass100/bake-study-al/review/verified.json · pass100/bake-study-al/native/preview.png-small.png · pass100/graph-ak.log · pass100/matched-aj/settings-matched/verified.json · pass100/matched-aj/reconciled.json · pass100/bake-study-ai/verified-before-close.log · pass100/key-filter-af/result.json · pass100/bake-read-af/verified.json · pass100/native-suites-af/compile.json · pass100/animator-timing-ad.log · pass100/music-navigation-ad/verified.json · pass100/animator-timing-ac.log · pass100/music-navigation-ac/input.log · pass100/channels-wb.log · pass100/channels-wb/input.log · pass100/animation105/test100/EditMode.json · pass100/animation105/test100/console-final.json · pass100/animation105/closed.exit · pass100/north115/settings/verified.json · pass100/north115/probes/verified.json · pass100/linked-j/check/verified.json · pass100/animation103/test100/EditMode.json · pass100/sun-g/verified.json · pass100/north105/settings/verified.json · pass97/read97e/verified.json · pass97/unity97b/test97b/EditMode.json · combined64/animation96/test96b/EditMode.json · combined64/actor96/picker96a/verified.json · combined64/cinema95/guards-2/edit.json · combined64/cinema95/proved-final/blend.png · combined64/playback96/Lab/Library/MagsTimelinePlayback/result.json · combined64/studio95a-scrub/input.log · combined64/actor95/picker95a/verified.json · combined64/animation95/test95a/EditMode.json · combined64/animation95/compared.json · combined64/actor92/picker92a/verified.json · combined64/studio91a-curves/result.json · combined64/studio91a-precise/result.json · combined64/animation92/test92a/EditMode.json · combined64/playback92/Lab/Library/MagsTimelinePlayback/result.json · combined64/studio90a-retention/verified.json · combined64/dev69a/mix.log · combined64/studio67/story_trim.log · combined64/studio66/lighting_trial.log · combined64/studio66/lighting_saved.log · combined64/framing/pixel-comparison.txt · impact54/route.log · impact54/silent-mix.log · properties3.log · final9-timing.log · final9-movie.log · final9-mix.log · overnight/final9-checks.result · forge53/scrub3/input.log · forge53/shot3/step-3-small.png

### M17 · One Workspace

**Partial** · Depends on M05 M06 · Reference pages 08

The docked Workspace shows first-parent commits, staged and working changes, conflict stages and local pointer receipts. A matched cache digest establishes only local file integrity. Service and device evidence must be verified separately.

- [x] Navigate Git & LFS, Sync & devices, Cloud jobs and Projects in one Workspace. Check keyboard focus and protect the hidden Git browser, index and working files on a local-only repository.
- [x] Reproduce unknown service settings and late responses with local doubles. Check all 68 edits against the desktop request and Companion decoder. Keep the live route open for validation.
- [x] Display a separate LFS cache receipt after a verified one-object transfer. Preserve the selected pointer across review and confirmation. Invalidate the action on row change.
- [x] Open the exact Project pointer on a later Workspace page. Reject a wrong digest, size, missing index entry and conflicting stages before a separately confirmed local transfer.
- [ ] Complete archive and accepted digest inspection in Workspace and verify device, service and job reports on a paired project.
- [x] Show source and freshness of each fact. Verify local-only, unpaired, stale, behind and disconnected combinations across projects. Native verification used two real local Git projects and a credential-free adapter fixture. See pass100/workspace-freshness-p23/verified.json.

The desktop distinguished contradictory device and job reports in a synthetic Workspace peer. The isolated local Git impact and sync input checks also passed. These runs do not establish live cloud access.

**Acceptance**  One panel shows local-only, behind, unpaired and disconnected states without implying missing acknowledgements.

**Evidence**  pass100/contradictions-wb.log · pass100/workspace-w2.log · pass100/impact-w2.log · pass97/workspace98final/input.jsonl · pass97/workspace98final.log · combined64/hierarchy/m17-harness/integration-final.log · combined64/hierarchy/m17-harness/companion-final.log · combined64/studio66/project_lfs.log · pages62/workspace-final/input.log · pages62/download.png · pick1-workspace-small.png · set-workspace.log · scene30/workspace15/input.log

### M18 · Workspace operations

**Partial** · Depends on M07 M17 · Reference pages 08

The offline Workspace replay reached Sync once through the normal control and exercised five simulated outcomes. A pending second click could not start a new attempt. A checkpoint confirmation is independent of device delivery.

Transfer compares incoming and outgoing committed files against a shared Git base. It distinguishes divergence, missing upstream, dirty files and unknown Unity state. No fetch, pull, push, sync or restore was executed by this preview.

The native transfer view compared 12 Git blob digests across four rows. A synthetic protocol-1 peer reported active scene, selected scene and unavailable scene scope independently. These were read-only previews.

A 24-step desktop replay downloaded one LFS object, observed an independent failure on the other and required a fresh Missing check and explicit retry for the second file. Both source and cache identity for the first object were unchanged during repair. A separate offline panel replay blocked a duplicate click and displayed five simulated outcomes. The file origin, simulated service and connected service are distinct scopes.

- [x] Check isolated Git and LFS previews, external helper refusal, replaced locks, lost save acknowledgements and an already staged index in disposable Git tests.
- [x] Review a missing LFS object by its branch, commit, full digest, size and origin. Refuse changed targets, unsupported configuration, damaged download and cache replacement. Independently recheck the saved object.
- [x] Open Git save point from Workspace or the palette. Inspect text and binary changes, cancel, refuse a changed file and confirm the new candidate. Check the actual parent, tree and committed LFS pointer with a private preview cache.
- [x] Preview each Fetch, Pull, Push, Sync and Restore operation with project, branch, changed files and data loss risk. Verified through native GPUI with disposable local Git origins and fixture checkpoint data. See pass100/workspace-operations-p20/verified.json.
- [ ] Guard dirty Unity state, branch head, binding and accepted digest. Keep ordinary Git and LFS history separate from the snapshot archive.
- [x] Prove independent outcomes and safe retry after a partial result. Native local LFS replay preserved the first verified object and required an explicit retry of only the second. Separate fixture Sync receipts stayed independent of the watch and ignored pending repeats. See pass100/workspace-operations-p20/partial-verified.json.

The offline sync impact panel displayed its proposed checkpoint and refused a changed branch even at the same commit. The review, cancellation and stale cases started no adapter.

The save-point review kept confirmation in view at 1180 × 740. It refused an external same-length change, required a new review and verified the resulting Git LFS pointer and local object. Separate read-only checks displayed distinct push and pull impacts and refused conflicted or locked worktrees.

Local conflict restart, both conflict choices and isolated origin pull and push passed on AZ. The AZ journal navigation failed. A later BF replay passed local pagination and ownership with synthetic acknowledgements. See `pass100/journal-bf/verified.json`. No service was changed.

Local Git now separates committed fork comparisons from Fetch effects on tracking history. Sync checks current changed files and exact index stages. Two disposable Studios with matching checkpoint numbers verified review, cancellation and stale-owner refusal. Live remote checkpoint details and service acknowledgements remain open.

A local bare origin with two outgoing and one incoming commit verified the distinct Fetch and fork previews against the same receipt without publishing. The Sync preview refused a same-length change with the same Git status. Checkpoint filters have separate tests with real Git and SQLite. Native filtered restore stopped after the removal click. No restore ran.

Sync keeps the compact 100-file summary and pages the entire verified inventory up to 4,096 rows, including a jump to a removal outside that summary. Eighteen snapshot and three paging tests plus seven Python tests passed. The earlier unfiltered two-project Restore test canceled twice with Git unchanged. Filtered Restore and a native 107-row Sync run remain open.

Filtered Restore now keeps Review all files beside Cancel. Nine clicks across two local projects with the same checkpoint ID produced three reviews, two cancellations, a rejected stale owner, zero restoration and unchanged Git. Two separate 107-row Sync runs timed out waiting for the risk control.

A third 107-row paging rehearsal stopped before the risk jump. Filtered Restore completed separately with both projects unchanged.

The 107-file Sync preview reached the deletion on page 21 and navigated Last and First. A second preview refused confirmation after switching to a branch at the same commit. The 12 recorded states show zero adapter attempts. The accepted cloud manifest, remote changes and delivery remain unverified.

**Acceptance**  Fetch, pull, push and sync show separate receipts. A stale branch or unsaved scene prevents an incoming overwrite.

With a local bare origin, the checked branch could match its cached tracking ref while the origin contained two more commits. Check again retired the old result even with unchanged local refs. The branch, working files, index and object store stayed unchanged. Remote network transfers and authenticated writes require separate verification.

**Evidence**  pass100/sync-pages-bi/manual.jsonl · pass100/sync-pages-bi/sync-preview.png-small.png · pass100/sync-pages-bi.log · pass100/sync-pages-bh/stderr.log · pass100/restore-filter-bh/verified.json · pass100/restore-filter-bg/verified.json · pass100/restore-filter-be.log · pass100/sync-pages-bg/stderr.log · pass100/sync-pages-bf/stderr.log · pass100/sync-pages-bf-proof/run.log · pass100/sync-pages-bf-proof/ui2.log · pass100/sync-pages-bf-proof/python.log · pass100/restore-bd.log · pass100/journal-bd.log · pass100/origin-tracking-bd.log · pass100/origin-fork-bd.log · pass100/sync-content-bd.log · pass100/restore-be-proof/python.log · pass100/restore-filter-be.log · pass100/restore-ba/verified.json · pass100/fetch-be-proof/run.log · combined64/studio100bd-lfs.log · pass100/conflict-restart-az.log · pass100/conflict-ours-az.log · pass100/conflict-theirs-az.log · pass100/origin-pull-az.log · pass100/origin-push-az.log · pass100/journal-az.log · pass100/saved-aq.log · pass100/saved-aq/input.log · pass100/origin-push-aq.log · pass100/origin-pull-aq.log · pass100/origin-lock-aq.log · pass100/origin-conflict-aq.log · pass100/sync-impact-ak.log · pass100/sync-details-ak.log · pass100/workspace-q.log · pass100/workspace-q/devices.png · pass100/origin-o/verified.json · pass100/origin-n/verified.json · pass100/partial-l/verified.json · pass100/sections-l/manual.jsonl · pass100/dirty-h2.log · pass100/transfer-h2.log · combined64/hierarchy/savepoint-regression.log · combined64/studio66/reviewed_save.log · combined64/studio66/reviewed_lfs.log · pages62/fetch-final.log · pages62/workspace-final.log · integration20-workspace.log · scene30/workspace20/input.log · scene30/workspace20/transfer-small.png

### M19 · Conflict resolution

**Partial** · Depends on M18 · Reference pages 09

Workspace compares the base, local and incoming Git stages. The desktop fixture covered text and PNG versions. Core fixtures covered absent versions, LFS pointers, binary hashes, asset and metadata pairing, size limits and stale inputs. For supported text conflicts, Workspace can stage the reviewed local or incoming bytes after taking a private backup. The native tests left working files unchanged. Separate core checks terminated a child on both sides of the index rename and inspected the result twice without replay. After a competing index change and insertion of an earlier conflict, the desktop refused the stale operation, found the original file by path and reopened its updated versions. Workspace can also preserve both versions privately or stage reviewed text. It verifies the saved result independently of the base and both sides. When the result was damaged, the three originals remained readable. Binary pairs remain reviewable without overwriting working files.

- [x] Browse private recovery copies twice after a conflict clears. Detect changed and missing files, then restore the previous selection without staging.
- [x] Compare the three Git stages and metadata. Export six verified versions privately, leave the index and HEAD unchanged and refuse stale metadata without creating a backup.
- [x] Keep conflicts inside Workspace. Compare base, local and incoming hashes with text, binary and asset/meta previews.
- [x] Offer keep, merge and preserve-both choices where safe. Record recovery copies and journal stages before replacement. Verified in disposable local Git repositories. Keep binary and asset metadata pairs intact.
- [x] Make conditional writes. Reopen a stale conflict, simulate crashes and reconcile a lost acknowledgement without replay. Verified on local Git conflict stages. Remote sync recovery is tracked separately.

Disposable repositories verified one backed-up index change for each of Ours, Theirs and Merged Text. Simulated interrupted stages preserved the existing index and recovery journal on reopen.

**Acceptance**  Resolve text and binary races without data loss. Recover after a lost reply and crash. Stale base reopens the conflict.

**Evidence**  pass100/conflict-ours-aq.log · pass100/conflict-theirs-aq.log · pass100/conflict-restart-aq.log · pass100/archive-h2.log · pass100/native-f.log · pass100/reopen-e.log · impact54/studio100e-tests.log · pass100/native-d.log · pass100/review-d-comparison/input.log · pass100/review-d-pair/input.log · impact54/studio100d-tests.log · combined64/studio69c/recovery_history.log · combined64/studio68/recovery_save.log · combined64/studio68/recovery_stale.log · scene30/workspace20/notes-small.png · scene30/workspace20/texture-small.png · integration20-workspace.log

### M20 · Service controls and cloud jobs

**Partial** · Depends on M14 M17 · Reference pages 08,16

A local SQLite record reserves each desktop request before dispatch. Tests covered duplicate clicks, canonical tool arguments, lost replies across restart, invalid job IDs and late receipts. Workspace displays the age of checkpoint and job reports separately. The adapter still lacks receipt lookup by request fingerprint. Account, lease, cost, cancellation and live offline routing remain open.

- [x] Require a review before a manual cloud submission in the new editor. Test changed prompts, stale owners, receipts, queue versions and disconnected or replaced sessions locally. Keep request text and credentials out of the review summary.
- [ ] Show account and project scope, runtime, capability, lease, cost, budget, job identity, logs, cancel and review receipts.
- [ ] Test desktop local-first and Companion cloud-first. Only eligible unavailability allows fallback. Query the original receipt after uncertainty.
- [ ] Prove one independent cloud task with the desktop offline under separate authorization. Never rerun a denial or charge.

**Acceptance**  Verified independent job, cancelled task, unavailable runtime and uncertain completion display accurately. No double billing or leaked credentials.

**Evidence**  impact54/studio98b-tests.log · job_review unit tests · integration20-workspace.log · cloud_submission tests · no paid or live cloud actions

### M21 · Companion compatibility

**Partial** · Depends on M12 M19 M20 · Reference pages 04,05,07,08,09

Companion 63 passed an unsigned simulator build, 44 Swift PASS checks, the agent request contracts and six JavaScript checks. The compiled desktop tool map matched the app bundle. Companion 59 adds specialist assignments and failed-work diagnostics. It refreshes reviews after save points and retains project-base checks and reasons for restricted reviews. It includes earlier review routes, grouped conflict handling, code comparison and scoped preference sync. The integrated simulator build and local contract tests passed. Local verification covers the merge report, digest-bound approval, lost responses, cloud and desktop devlog request shapes, protected media selection and the 66-panel browser. The cloud transport was injected. Live service and signed-device behavior remain open.

- [x] Build Companion 63 for the unsigned arm64 iOS Simulator. Verify the tool map, stale decision isolation, quota handling and local contracts.
- [x] Use local Git and SQLite to reject modified primary files, companions and invalid LFS pointers. Race two phone tickets, simulate a lost receipt and verify only the original ticket can recover.
- [x] Build Companion 62 for an unsigned arm64 simulator and compare the packaged tool map with desktop. Run the local Swift and JavaScript contract suites.
- [ ] Pair a signed device in a disposable workspace. Exercise the [phone matrix](phone-parity.md) including a blocked merge, revised diff, approval, lost acknowledgement and one local commit after reconnect.
- [ ] Test independent jobs with the desktop offline and confirm one receipt per action.

Companion displays read-only Earlier and Later checkpoint history scoped to the selected task. The desktop bounds its report and rejects ambiguous checkpoint identities. The Rust producer and Swift reader used a shared fixture. Twenty-five offline Swift contract groups passed with the two phone changes, plus separate iOS SDK typechecks. No build number change, sign, install, real phone, service or restore was exercised here.

Companion verifies a canonical three-line LFS pointer against the exact proposed Git blob, then checks the asset size and SHA-256 before preview. Zero identities and duplicate offers are refused. Four local Git vectors and 27 Swift contract groups passed. Physical delivery and live approval are still open.

Companion holds an uncertain repair across restart, bound to its project, request and reviewed offer. The original Swift candidate passed 50 offline checks with injected transport. The separate simulator capture covers Playtest. Live device, merge and service evidence remain outstanding.

Companion reserves an approval after serialization and quota checks. It revalidates the active workspace, project, host session, checkpoint, revision and ticket at that boundary. An unsent request leaves no false hold. A lost reply still requires reconciliation. Local Swift checks passed 28 contract, 20 sync and four repair cases. The same iOS sources built in unsigned Release for an arm64 simulator. This did not install on a device, sign an IPA or contact a paired project.

The revised unsigned Companion build completed eight stages in a newly created private iPhone simulator. It refused changed integration and LFS content, held the original repair ticket after a lost response and kept the simulated Apply count at one. The private simulator was removed. Physical taps, pairing and cloud delivery remain unverified.

The local desktop Companion API exercised published asset offers, refused a stale digest and collapsed duplicate approval requests. Recovery used the same durable request ticket and branch commit after restart. The worker started once. See `pass100/companion-dispatch-p82/verified.json`. The signed paired-device and cloud gates remain open.

**Acceptance**  Signed device and desktop agree on hashes, selected workspace and retries. If services unavailable, record partial evidence explicitly.

**Evidence**  pass100/approval-bi-proof/build-approval.json · pass100/approval-bi-proof/screens-approval/verified.json · pass100/approval-bi-proof/screens-approval/lost.png · pass100/approval-bi-proof/contract.log · pass100/approval-bi-proof/sync.log · pass100/approval-bi-proof/repair.log · pass100/approval-bi-proof/build-release.json · pass100/phone-recovery-be.json · pass100/phone-sim-be/summary.json · pass100/phone-merge-be-git.json · pass100/phone-merge-be-contract.log · pass100/companion-checkpoints-at-evidence/README.txt · pass100/companion-checkpoints-at-evidence/unit.log · impact54/studio100at-tests.log · pass97/simulator63/simulator.exit · pass97/swift63.log · impact54/core62g.log · impact54/studio69c-tests.log · combined64/swift62.log · combined64/phone62/verified.exit · combined64/swift61.log · combined64/phone61/verified.exit · combined64/swift.log · pages62/swift.log · pages62/phone/simulator.log · impact54/swift57.log · impact54/phone57/simulator.log · scene30/companion20/contracts.log · scene30/companion20/build.log · scene30/companion28/contracts.log · scene30/companion28/build.log · review36/companion43/contracts.log · review36/companion43/build.log · phone48/contracts.log · phone48/adapter2.log · phone48/ios4.log · phone48/device.log

### M22 · Build Profiles, permissions and parity

**Partial** · Depends on M10 M14 M17 · Reference pages 14,15,16

The shared scene list now supports reviewed adjacent moves. A GPUI fixture checked Cancel, two swaps and independent rechecks. An attached Unity project separately verified list restoration, disabled slots and stale or invalid request rejection. Per-profile overrides remain in Unity. See pass100/order-d and pass100/north100/order-proof.

The dock keeps Scene visible while selecting a build destination. The six-target preview uses the engine’s output naming rules, labels examples in a disconnected workspace and distinguishes the active scene from inclusion in the build. The card labels the local or configured runner policy. All six target clicks passed in the Mac lab. Ctrl+B and Cmd+B opened the profile. Neither executed a build. The inventory still covers 66 destinations and eight roles.

- [x] Check the exact main or registered integration WebGL destination in core tests. Refuse foreign or missing output. Clear obsolete Run results on build start and failure. The independent macOS player launch passed in the live local run below.
- [x] Open the chooser by Ctrl+Shift+B and Cmd+Shift+B. Browse six targets without saving, check Android and WebGL once each, follow a missing scene to page two, cancel and persist only via Use target. Mac input against a protocol fixture.
- [x] Read installed player modules and ordered enabled scenes for six targets from an attached Editor. Exercise stale target results, old-peer fallback, scene paging and issue selection separately in a GPUI fixture.
- [x] Dispatch F5 through the recorded macOS build even while WebGL is selected. Refuse missing, foreign, replaced, in-progress and failed results. The test intercepted the final launch.
- [ ] Complete profile editing, runner and signing diagnostics, scene reordering, logs and release evidence. Test Build and Run separately from Publish.
- [ ] Complete setup, update, keys, local trust, budgets, per-role execution, model, tools, gates and autopilot. Audit every destination.

The disconnected Android replay distinguished saved settings from a simulated unsaved draft over eight painted states. The verified destination remained an app bundle. The replay read no credentials and produced no signed package.

A local native WebGL fixture checked the exact Git revision and manifest, then replaced the output and verified the stale result. This used synthetic build history. A real build, signing and device launch are separate checks. P354 rechecked an equivalent saved receipt directly from the paired Build Profiles dock. It detected a same-size byte replacement and recovered the match after exact restoration with Golden Tests and Scene still visible. See [P354](ledger.md#recheck-the-exact-build-receipt-in-a-paired-dock--p354).

A native Build history replay matched a disposable Git revision and synthetic SQLite WebGL artifact record. Replacing the manifest invalidated the visible receipt. It did not publish or sign a build.

Build scene inclusion carries the selected scene GUID and the current order stamp. The simulated stale request was rejected. The first native run stopped before acceptance. P393 verified native review, cancel, inclusion, clean restart and reversal in attached Unity, with the original settings bytes restored. See [P393](ledger.md#review-reopen-and-restore-the-shared-build-scene-list--p393).

The managed inclusion exercise recorded the requested change, stale and wrong-GUID refusals and restoration. The final on-disk hash differed after quitting Unity, so that run could only verify session state. P393 used a separate fixture replay and verified shared scene-list persistence across a clean restart.

Build artifact inspection checked a synthetic historical receipt against a local checkout, detected replacement and verified restoration. No Build, Run or Publish action was issued.

Both disconnected inclusion paths passed, including stale refusal. A separate read-only Unity persistence check stopped before launch when other Unity processes were detected. No ticket was consumed or inclusion command repeated.

Show in list followed the active scene at physical slot six to build index two and back in a synthetic inventory. All 13 checks passed with zero retries. A local Git and SQLite fixture measured 18 fewer bytes and one fewer file for matching builds. Changing the output suppressed the comparison until the exact bytes returned. No player build or signing occurred.

The signed desktop built a development player through the attached Unity 6000.5.10f1 arm64 Editor. Build Profiles kept the Scene pane visible, showed progress and offered Run last build after the validated receipt arrived. Build left the player stopped. Clicking Run started the standalone process and captured its first rendered fixture scene. Unity reported zero build errors and warnings. The normalized disposable checkout stayed clean through shutdown. The first attempt had already launched successfully, but Unity generated four URP and Player settings edits and the clean-source check refused it. The repeat used a separate commit containing only those generated updates.

The original live player bundle exceeded the earlier 128 MiB receipt limit. The later signed desktop rebuilt the player and recorded a digest for all 300 files. An independent streamed read matched its 293,367,045-byte manifest, and strict local bundle signing verification passed. Historical size-only receipts stay unverified. The earlier attached Console check showed the pre-existing Input Manager warning.

Publish confirmation now belongs to the current project and the exact review. The regression rejected a stale preview, a different project, a repeated confirmation and changes to version, notes or the upload recipe. These checks used local fixtures. Distribution signing, runner builds, release upload and other-platform launch remain open. The P257 review also checks the exact build contents. A same-size replacement expired the review in the locked desktop regression, and the focused core suite verified that a stale build never launched the test uploader. The signed P259 Mac replay used the typed destination, showed the updated fingerprint after a same-size replacement and preserved the settings file across both previews. See [P257](ledger.md#recheck-reviewed-build-bytes-before-launching-an-uploader--p257) and [P259](ledger.md#preview-the-configured-upload-before-saving-the-destination--p259).

**Live evidence**  pass100/local-player-p01/p01b-verified.json · p01b-bundle-check.json · p01b-output-manifest.json · p01b-built.png-small.png · p01b-player.png · p01-dirty-receipt.json · editor-closed.exit · pass100/local-player-p01/p02-verified.json · pass100/release-scope-p03b/native.log

**Acceptance**  All destination IDs and role lanes reachable. Build to temp, inspect diagnostics and verify publish requires separate intent.

**Evidence**  pass100/locate-active-bh/verified.json · pass100/build-footprint-bh/verified.json · pass100/inclusion-bg-run.log · pass100/inclusion-stale-bg.log · pass100/north-reopen-be.log · pass100/build-receipt-bd.log · pass100/build-receipt-bd/matched.png-small.png · pass100/build-receipt-bd/replaced.png-small.png · pass100/north-inclusion-be/closing.json · pass100/north-inclusion-be/inclusion-proof/passed.json · pass100/north-inclusion-be.log · pass100/inclusion-stale-bc.log · pass100/inclusion-bc.log · pass100/build-receipt-ad/verified.json · pass100/build-receipt-ac/verified.json · pass100/android-profile-z/verified.json · impact54/studio69h-tests.log · combined64/keyboard/build69-keys/input.log · combined64/keyboard/build69-pointer/input.log · combined64/unity/preflight.log · matrix5.log · panels-final.log · describe.log · routes2.log · scene30/key-test28/input.log

### M09K · Keyboard acceptance

**Partial** · Depends on M08K M09 M16 M22 · Reference pages 01–16

66 Mac rows have partial input evidence, including fallbacks and tool selection. The other 8 cover guards only. A refused event is not evidence that the intended operation runs. New checks cover creation and Undo, Project and Console search, silent shot timing, movie samples and Music controls. The evidence table distinguishes native input from physical device verification. Navigation tests cover K32 through K40 on macOS.

Space controls the native audio decoder in focused Review. Left and Right switch versions. A silent WAV held its position while paused, resumed and stopped on switching. Space after returning to Scene did not restart it.

- [x] Keep flight active through R, T and Y while W is down. Verify all six movement keys, boost and release by button, Escape and text focus in a foreground desktop window.
- [x] Select filtered Project items across 86 fixture files through Ctrl+A, Cmd+A, Edit and the palette. Verify paging, held keys, focus guards and a single primary preview in 38 steps.
- [x] Check simulated IME composition, a private clipboard, editor focus, Tab traversal, disabled Save As, unbound Git and policy commands, and offline Send and Quick Edit routing with a retained draft. [P203](ledger.md#recheck-keyboard-routes-and-competing-forge-decisions--p203)
- [ ] Test every binding through actual input in a valid, disabled and wrong-focus context. Verify repeat, key-up, blur, IME, dialogs and floating windows.
- [ ] Cover Timeline, Music, Codex and captured Game. Keep Ctrl/Cmd+K for palette, Shift+P with the primary modifier for Pause and Shift+S for Save As. Keep Git save point explicit.

Camera key dragging passed the native control and capture runs on AZ. The first interrupted drag on AT remains recorded. BA adds six remappable shortcuts for frames, cues and keys. Cross-platform and full focus coverage remain open.

P162 verified the Cutscenes Shift+V override with native key input. Space stayed idle after remapping. Palette focus and stale audio refused the mapped chord. See `pass100/story-solo-p161/remap/verified.json`.

One native keyboard replay passed 60 observations with an in-memory clipboard and simulated IME. A second passed 65 routing observations and eight offline snap and cancellation cases. The separate direct tool key run stopped at Undo when the window deactivated. Do not credit that interrupted sequence or a physical IME.

The native keyboard fixture recorded 60 observations including simulated IME, Tab navigation and unavailable Save As. Send and both Quick Edit bindings stopped at the offline guard with the draft retained.

Direct tab movement, wrong focus, menu and keyboard routing, Undo and cold reopen completed in the isolated native Lighting fixture.

A separate direct-shortcut attempt stopped at its very first pointer step on window deactivation. It did not reach a keyboard action.

Direct tab shortcuts, wrong focus, menu, palette, layout Undo and reopen passed in a separate fresh replay after the initial run stopped on external deactivation. Both used the same local executable. No changes were made to the project.

**Acceptance**  No wrong-context actions. Verify blur, repeats, profiles, IME, non-US keyboards, both Undo paths and all applicable desktop targets.

**Evidence**  pass100/direct-keys-bl/tabs.log · pass100/direct-keys-alone-bl/result.json · pass100/direct-keys-alone-bl.log · pass100/direct-keys-recheck-bl/move.log · pass100/direct-keys-bk.log · pass100/direct-keys-bk/result.json · pass100/keyboard-bk.log · pass100/keyboard-bi.log · pass100/guards-bi.log · pass100/direct-keys-bi/tabs-keys.log · pass100/key-drag-az.log · pass100/drag-control-az.log · pass100/key-drag-at.log · combined64/nav69/dev69g-solo/fly.log · combined64/nav69/dev69g-solo/fly-check.log · combined64/dev69e/keys/input.log · combined64/keyboard/shortcut-audit74.md · combined64/keyboard/acceptance/input.log · shortcut-evidence.csv · scene30/audiokeys37/input.log

### M23 · End-to-end acceptance

**Partial** · Depends on M13 M16 M21 M22 M09K · Reference pages 01–16

At `0b8df5c` the locked offline workspace run passed 1,645 tests with 19 ignored and zero failures. The real GPU comparison and local Git LFS client checks passed separately. Unity passed 10 EditMode and four PlayMode cases both in batch and through the attached Editor. The integrated Mac build painted 140 states per shell. Native input separately exercised Forge, file, scene and image review, Quick Edit, merge, palette, playback and return to Scene. The [evidence ledger](ledger.md#pages62) separates these checks from Unity, device and service acceptance.

- [x] Verify the Mac desktop at 9057da4. Pass 1,785 locked tests with 20 ignored, both shells across 280 paint checks and all 22 panel replays. Keep native input separate from rendering.
- [x] Run the locked Mac workspace on the Companion 62 integration at 39a6998. Record 1,772 passed, zero failed and 20 ignored. Check LFS, Metal, Python and inventory separately.
- [x] Run the locked Mac workspace at ec219da. Record 1,719 passed, zero failed and 19 ignored. Repeat interrupted Lighting and Timeline drag checks in isolated windows and retain both results.
- [x] Run the locked Mac workspace suite on 12b012f. Record 1,685 passed, zero failures and 19 ignored. Run four Metal and CPU material tests and 20 Git tests separately, including a local bare LFS origin.
- [ ] Complete one disposable north-pier feature from request through revisions, QA, local merge, revert and recovery. Compare against all 16 states.
- [ ] Repeat the full soak after the image-retirement fix. Run macOS, Windows, Linux, physical monitors, assistive input, real phone and separately authorized live service tests.

The P304 North Pier fixture passed the local request, revision, QA, exact-candidate merge, revert and restart path. Codex responses were scripted. Git, Studio worktrees and SQLite were live local operations. The signed Mac Blueprint preview and six paint configurations also passed. The complete 16-state comparison stays open. See [the North Pier evidence](ledger.md#verify-the-approved-north-pier-workflow-in-an-isolated-checkout--p304). On the newer signed Mac build, native input sent North Pier through the real router, revised the constraint in Blueprint beside Scene and reopened the same pending plan after restart with zero tasks started. The locked planning suite passed 14 tests. The same local workflow then passed native approval, ordered QA, stale merge refusal, recheck, merge, undo and cold History recovery. See [Blueprint](ledger.md#revise-and-reopen-a-real-desktop-blueprint--p320) and [Merge Review](ledger.md#refuse-a-stale-merge-recheck-merge-and-reopen-the-receipt--p320).

On 89a4a7bc a fresh Unity 6000.5.10f1 arm64 project with URP 17.5.0 and Input System 1.20.0 compiled without warnings or errors. The attached Editor passed 360 EditMode and two virtual-input PlayMode tests. Startup, compile, EditMode, PlayMode and shutdown Console checks were clean. All 47 rows and the source manifest matched before normal exit.

In a fresh project, 28c5fab9 passed 373 attached EditMode and two virtual-input PlayMode tests. The compiler had zero errors and warnings. Each of the five Console samples contained allocator notices from import. The lab closed with the 47-row source unchanged. The Console and remaining prerequisite procedures need a fresh run.

The earlier native sweep passed 68 of 83 workflows and all 280 separate paint checks. The later variant probe failed before orbit and the rest of that sequence did not execute. Keep the original failures alongside candidate reruns.

The focused desktop pass covered 21 cases, 13 passed and eight failed. All 280 editor and legacy paints passed separately. The import comparison failed to return to Scene and the remainder of that suite was skipped.

The broad native run passed 88 of 94 cases. Focused reruns on newer sources passed nine of 13 and eight of nine respectively. Both 280-paint matrices completed. The earlier audio input stopped safely on window blur, so that input run failed. Count paint and input independently.

On BG the complete local input matrix passed after the earlier audio interruption. It verified the displayed merge and both parents, Quick Edit Apply and Discard, dirty refusal, one Git LFS object with an unchanged checkout and the exact scene revision. The newer BH focused run passed 15 of 19 scenarios. Its four failures remain recorded separately.

All 280 BH paint checks and the packaged local input matrix passed separately from its focused rehearsals. The BI camera rehearsal retained the earlier half-time mismatch. The revised control layout is tested on a later revision.

BI passed 280 paints. Its separate audio replay lost window focus before opening the sound. BJ initially timed out waiting for an offline fake player. That exact test passed three isolated runs. The complete locked suite passed on the same sources with one test thread. No timeout or assertion changed. The reason for the original timeout remains unknown.

9 of 11 focused native cases passed on cffd56d9. Incomplete cases include dock-blur-bj, tab-order-bj.

The preceding build BJ passed 280 paints across the current and legacy shells. Separate native runs verified a disposable merge and both parents, Quick Edit Apply and Discard, Scene revision identity and a local Git LFS transfer.

8 of 9 focused native cases passed on 20e2e0bd. Incomplete cases include dock-blur-bk.

The preceding build BK passed 280 paints across the current and legacy shells. Separate native runs verified a disposable merge and both parents, Quick Edit Apply and Discard, Scene revision identity and a local Git LFS transfer.

The packaged BL build passed 280 paints. Native fixture checks covered both merge parents, stale revert, Quick Edit, Scene identity and one local LFS object.

3 of 6 focused native cases passed on 606613af. Incomplete initial runs include dock-blur-bl, direct-keys-bl, tab-order-bl. Separate reruns on the same executable passed 3 of 3 initially interrupted cases.

**Acceptance**  Evidence ledger lists commands, hashes, metrics, screenshots, failures, unsupported combinations and owners. Mock-only evidence is marked.

**Evidence**  pass100/pilot-bl.log · pass100/bl-focus-summary · impact54/studio100bl-paint/paint.log · combined64/studio100bl/four.log · combined64/studio100bl/scene.log · combined64/studio100bl/workspace.log · impact54/studio100bk-paint/paint.log · combined64/studio100bk/four.log · combined64/studio100bk/scene.log · combined64/studio100bk/workspace.log · pass100/pilot-bk.log · pass100/bk-focus-summary · impact54/studio100bj-paint/paint.log · combined64/studio100bj/four.log · combined64/studio100bj/scene.log · combined64/studio100bj/workspace.log · pass100/pilot-bj.log · pass100/bj-focus-summary · impact54/studio100bi-paint/paint.log · impact54/studio100bi-paint/replay/audio_keys/input.log · pass100/soak-bj-proof/first/studio100bj-tests.log · pass100/soak-bj-proof/1.log · pass100/soak-bj-proof/2.log · pass100/soak-bj-proof/3.log · impact54/studio100bj-tests.log · impact54/studio100bh-paint/paint.log · combined64/studio100bh/native.exit · combined64/studio100bh/four.log · pass100/pilot-bi.log · pass100/camera-rig-bi.log · pass100/cross-bg.exit · combined64/studio100bg/four.log · combined64/studio100bg/workspace.log · combined64/studio100bg/scene.log · pass100/pilot-bh.log · pass100/pilot-bd.log · pass100/pilot-bf.log · pass100/pilot-bg.log · impact54/studio100bd-paint/paint.log · impact54/studio100bg-paint/paint.log · impact54/studio100bd-paint/replay/audio_keys/input.log · pass100/pilot-bc.log · pass100/bc-focus-summary · impact54/studio100bc-paint.log · pass100/pilot-ba.log · pass100/ba-focus-summary · impact54/studio100ba-paint.log · pass100/inspector-ak/verified.json · pass100/inspector-ak/closed.exit · pass100/pilot-ak.log · pass100/native-suites-af/verified.json · pass100/native-suites-af/PlayMode.json · pass100/pilot-af.log · impact54/studio69c-tests.log · impact54/studio69c-paint/paint.log · combined64/studio69c-replay69.log · impact54/studio69-tests.log · combined64/studio69-verify.exit · impact54/studio68b-tests.log · combined64/studio68-alone.log · impact54/studio67-tests.log · combined64/studio67-replay.log · combined64/rename-unity/retest.log · impact54/studio66-tests.log · combined64/studio66-lfs.log · impact54/studio66-paint.log · combined64/RESULTS.md · impact54/maps63-tests.log · impact54/maps63-paint.log · pages62/mesh/python.log · pages62/mesh/unity/resume.log · impact54/retry61-tests.log · impact54/retry61-paint.log · retry61/replays.log · retry61/python.log · retry61/gallery36.log · impact54/forge59-tests.log · impact54/forge59-paint.log · forge59/replays.log · forge59/python.log · scene58/RESULTS.md · impact54/plan-workspace2.log · impact54/planned-paint.log · impact54/planned-lens.log · impact54/combined-image-tests.log · impact54/combined-image-paint/paint.log · impact54/combined-image-paint.log · set-workspace.log · matrix5.log · soak.log · recheck.log · integration17-workspace.log · overnight/final9-matrix.result · scene30/native15.log · scene30/test-f.log · scene30/python-all16.log · components34-workspace.log · scene30/matrix34.log · review36/integrated6.log · review36/paint37.log · review36/python1.log · project49/RESULTS.md · project49/regression6/paint.log

### M24 · Reversible rollout

**Partial** · Depends on M23 · Reference pages 01–16

The editor is opt-in. The legacy shell, still preview, reduced bridge path and isolated package rollback remain available.

- [x] Version and back up layouts and preferences. Rehearse install, upgrade, package diff, rollback and old-client compatibility without replacing custom files. Verified in a local scratch app directory and attached disposable Unity project. See pass100/bridge-migration-p21/verified.json.
- [ ] Require parity, performance and recovery evidence before promotion. Keep releases, deployment, publishing and spending separately authorized.

The editor remains opt-in. The signed BA lab bundle and locked suites passed. BA attached Unity, native interaction and paint are separate pending checks at this checkpoint. The existing desktop installation remains unchanged.

The old shell is retained. The isolated desktop passed the locked, role, Metal, restart, Git and LFS checks. Promotion still depends on native parity, live workflows, performance and recovery.

**Acceptance**  Install, upgrade and roll back locally. Keep unverified surfaces disabled. No releases, pushes or deployments without separate authorization.

**Evidence**  impact54/studio100bd-tests.log · combined64/studio100bd-python.log · combined64/studio100bd-restore.log · pass100/ba-check.exit · pass100/bundle-ba.exit · combined64/studio100ba-inventory.log · migrate-old.log · migrate-new.log · legacy1.log

## Design review across all 16 approved screens

The recovered PDF was compared against archived macOS recordings for all 16 pages in [P309](ledger.md#compare-all-16-approved-editor-states-with-archived-mac-evidence--p309). That comparison spans multiple revisions. The same-build native acceptance remains open. The demo game, example statuses and PDF navigation footer are excluded from the application.

### 01 · Home · M10 · M17

**Reference**  Project list, one recent scene, backlog and a scoped composer.

**Current evidence**  The signed Mac Projects dock shows branch, changed paths, work counts and setup blockers. The composer shows selected references beside the labeled offline Scene. A single native replay that restores the full context with an attached scene remains open.

- [ ] Resume the last safe context with scene, branch, local changes and work in progress. P317 verified scoped Git counts and notices beside Open. P318 verified native file selection and cancellation. P322 verified saved scene recovery and project isolation. P325 showed the saved scene, branch, dirty path, one pending plan and one queued request in the same cold re-open. Verify with an actual attached Unity Editor and a running task or awaiting asset decision.
- [x] Reopen a local-only project and resume a draft by keyboard. Switch projects during loading and verify the first project cannot populate the second. Signed Mac fixture P315 [ledger](ledger.md#save-and-resume-an-unsent-local-request--p315).
- [x] Show pending image attachments beside Scene before sending, distinguish duplicate filenames by folder and allow removal. Signed Mac AppKit drag replay P316 [ledger](ledger.md#show-attachments-in-the-request-before-sending--p316).

### 02 · Scene · M02 · M03 · M06 · M08

**Reference**  Compact global bar, tree over Workspace, viewport over Project, Inspector over Agent.

**Current evidence**  The attached local Editor verified a selection outline and a reversible rotation on the second of two identically named lanterns. The signed Mac app pinned the saved Beacon object in Inspector, selected Pier and refreshed Beacon’s Animator from the same Unity session. The pin showed the saved scene and object path while Scene stayed visible. Offline GPUI checks kept the saved Scene beside the active tool. Extended mixed-DPI measurements and sustained camera and gesture performance remain open.

- [ ] Keep the reference layout. Add searchable collapsible scene groups, a selection outline and a vertical tool strip with shortcuts. Pin Inspector to an object, reveal its path, and offer a typed alternative to any drag.
- [ ] Pick the second lantern, inspect its parent, rotate once and undo from either app. Prove keyboard focus, snap and clear target identity at 1× and 2×.

### 03 · Blueprint · M10 · M11

**Reference**  Target look, task owners, dependencies, acceptance criteria and review.

**Current evidence**  Native macOS input submitted North Pier through the production router, revised its exact constraint next to Scene and reopened that revision after restart. SQLite had one pending idea and no tasks before explicit approval. The same disposable workflow subsequently passed native approval and ordered QA with a scripted provider. Multi-route rehearsal with the live provider remains open. See [P320](ledger.md#revise-and-reopen-a-real-desktop-blueprint--p320).

- [ ] Lead with what changes, what stays untouched and which revision agents see. Put critique beside the affected task. Show changes since the prior draft and a concise list alternative to the graph.
- [ ] Revise one constraint without losing notes. Both the new version and the invalidated old approval must be obvious to a keyboard-only reviewer.

### 04 · Workflow · M11 · M20

**Reference**  Work queue, DAG, activity and role-specific deliverable.

**Current evidence**  A native fixture followed the same task through 19 table and graph states. P320 verified the same North Pier workflow across ordered role worktrees, stale merge refusal and cold History recovery. Separate Core runs exercised scoped Code Only and Asset Only delivery, with QA waiting for the seeded staged asset decision. The scheduler, Git and SQLite were local and provider responses were scripted. Live account limits, provider retries and all routes in a single native run stay open. See [P413](ledger.md#inspect-recorded-token-usage-beside-scene-and-repeat-local-workflow-journeys--p413).

- [ ] Keep Graph, Timeline and Changes synchronized to one task. Show owner, input revision, blocking dependency, last receipt and one safe next action. Open artifacts without leaving the task.
- [ ] Test failure, pause, restart and one eligible retry. Offer a readable list and preserve the selected task after recovery.

### 05 · Asset Review · M12 · M15

**Reference**  Current/proposed split, property changes, checks, note, decision and next item.

**Current evidence**  The grouped review keeps related files with their submission. Native GPUI input opened an included sound and returned to the same impact order. Current and Proposed rendered different mesh widths for identical model documents with different verified buffers. The signed P410 replay verified both versions in the disposable Unity importer and restored the cached comparison after restart. Import properties for additional asset formats, provider send-back and a live dependent task remain open.

- [ ] Open the exact submitted revision. Pair with a verified original, hold camera and exposure constant, show a property delta strip and keep the decision area visible. Keep companions grouped. Return to the same variant and note after inspection.
- [ ] Review model, texture and chime together. Block a changed digest. Demonstrate send-back, a corrected version and precisely one receipt. Provide keyboard alternatives to dragging the divider.

### 06 · Split Playtest · M04 · M09

**Reference**  Scene and Game fill the upper area, Inspector moves left, workflow and replay fill the lower area.

**Current evidence**  The attached Unity replay shows the Inspector at left, Scene and Game side by side, and Workflows and Playtests below. The replay captured the final HUD, a single trigger crossing, pause and step, and a nonzero listener signal. The archived narrow viewport shows letterboxing. Hidden Game stall recovery and sustained 30 fps remain open. See `pass100/split-event-z-lab/{pair.png,verified.json}`.

- [ ] Rehearse the page 6 layout from explicit Playtest selection through input capture and stop. Verify the owner, Escape hint and freshness on the relevant viewport. Verify event markers, timestamps and QA results directly below Game.
- [ ] Measure usable pixels and latency at laptop and monitor sizes. Reproduce one crossing, a missed trigger, pause, step, focus loss, a hidden Game and Stop. Never conceal a stalled feed.

### 07 · Merge · M13 · M23

**Reference**  Before and after values, text diff, candidate checks and branch destination.

**Current evidence**  Disposable Git checks verified the exact integration and both parents. The native desktop covered file reversion, refreshed checks and refusal of stale actions. Companion build 63 completed an eight-stage private simulator replay with a changed integration, invalid LFS content, one simulated submission and a lost response. A physical phone and a paired Mac remain open.

- [ ] Show base, candidate and target. Pair each check with a tested revision and provide a failure jump. Keep local merge, revert and remote publication separate.
- [x] Advance the branch during review. Expire previous checks, block the stale merge and test merge and revert in a disposable checkout. Signed native input verified the rechecked candidate, both merge parents and the restored pre-merge tree. See [P320](ledger.md#refuse-a-stale-merge-recheck-merge-and-reopen-the-receipt--p320).

### 08 · Workspace · M17 · M18 · M20

**Reference**  Branches and devices, history and checkpoints, services and cloud jobs.

**Current evidence**  The local Workspace checks verified branch divergence, one Git LFS object and safe paging through 107 changes. An unchanged commit on a different branch and changed file bytes under the same status both invalidated Sync. Hosted LFS, accepted checkpoint digests, jobs and real device delivery remain separate.

- [ ] Use one Workspace tab. Select a change once to trace its Git commit, archive, checkpoint digest, device acknowledgements and job receipts. Show last observation and pending operations separately.
- [ ] Disconnect a phone while a branch is current. Keep each status truthful. Test fetch without sync and sync without mutating the normal branch.

### 09 · Conflict recovery · M18 · M19

**Reference**  The same Workspace with base, local, remote and a proposed result.

**Current evidence**  The local Git fixtures compared all three conflict stages, verified asset metadata and private recovery copies, and reconciled a lost acknowledgement without replay. The Companion recovery tests were separate. Remote checkpoint reconciliation and physical device recovery still require paired testing.

- [ ] Keep project and service context while changing only the center pane. Let users compare both originals, preview the result and inspect the recovery copy. Keep assets and metadata together.
- [ ] Resolve text and binary examples by keyboard, simulate a crash and lost acknowledgement, and reject publication after the accepted digest changes.

### 10 · Project and Asset Forge · M14 · M15

**Reference**  Asset tree, thumbnail shelf, large orbit preview and variant controls.

**Current evidence**  The Project dock and Asset Forge share source selection. A model retains its viewing angle while the artist switches versions. The inspector reports vertices, triangles, material names, UV coverage, texture limits and the base center relative to the model origin. Generated model takes use vertex colors and material factors. Verified Review snapshots also show supported linked base-color maps. Final shader appearance requires the target renderer.

- [x] Keep the selected source, variant strip, orbit, scale reference and inspection visible through staging and a decision. Compare with Original or the imported copy.
- [x] Move a referenced prefab through Unity, compare two variants under matched conditions, inspect a missing LFS object and stage the selected revision without touching the original. These local checks used separate fixtures.
- [x] Check the saved scene and prefab links around a verified GLB replacement in a local Unity test project.
- [ ] Add matched Unity renders, including placement, materials, textures and LOD, before replacing an asset in a representative scene.

### 11 · Lighting · M08 · M16

**Reference**  Viewport gizmos, light properties, overrides and time-of-day previews.

**Current evidence**  Light intensity and Undo have evidence. The staged day/night and bake workflow is incomplete.

- [ ] Provide temporary lighting presets using the selected camera, numeric time entry and before/after wipe. Show affected instances, then separate instance change, prefab application and bake.
- [ ] Cancel a trial and verify the precise previous state. Test dirty scenes, overrides, locked exposure, unsupported renderers and keyboard adjustment.

### 12 · Cutscenes · M16 · M09K

**Reference**  Shot thumbnails, large monitor, Inspector, tracks, waveforms and playhead.

**Current evidence**  Desktop checks placed and retimed camera keys, rejected collisions, preserved artist-authored content and exercised Undo. Local Unity tests covered Director playback, a 400 ms Cinemachine overlap and optional Animator links. The local CoreAudio virtual route measured both exact audition tones. Actual Unity Timeline PlayMode verified the saved stems. Signed input exercised stale cue recovery and draft Undo/Redo beside Scene. Physical acoustic playback and full bidirectional track editing remain open. See [P399](ledger.md#choose-and-verify-a-cutscenes-audition-output--p399) and [P401](ledger.md#verify-cutscenes-stale-review-and-codex-history--p401).

- [ ] Use one playhead for shots, camera, animation, dialogue, audio and signals. Let users scrub a waveform to an exact event. Distinguish an editable source from rendered output and Codex history.
- [ ] Round-trip a timed cue through Unity. Exercise frame stepping, keyboard trim, mixed-rate clips and unsupported tracks without changing them.

### 13 · Quick Edit · M13 · M05K

**Reference**  Selected object, isolated change, inline diff and Apply or Discard.

**Current evidence**  Native fixture input covers a single Unity Systems task, Apply, cancellation and Discard with a modified worktree. The attached local compiler and both native decisions passed with a scripted agent. Live provider testing remains separate.

- [ ] Keep the selected target and working revision fixed. Show scope, property or code delta and compile result beside the scene. Let users audition changes such as volume without changing the original clip.
- [ ] Make a one-task edit, fail compilation, recover and discard. Then apply once on a fresh revision. Ensure no planning gate or merge is invoked accidentally.

### 14 · Build Profiles · M22 · M23

**Reference**  Platform, architecture, scene order, signing state, history and preflight.

**Current evidence**  Build Profiles shows target, scene inclusion, support and signing. Native fixtures followed the active scene across pages and inspected changes in output size and file count. A changed artifact hid the comparison. The local macOS development build and independent Run showed the first rendered scene. Native inclusion review and reversal preserved order and GUIDs through a clean Unity restart. Distribution signing and publication remain open.

- [ ] Show a single target summary and the first actionable blocker. Jump directly to missing module, license, scene or signing details. Keep build artifacts linked to their exact revision.
- [ ] Build to a temporary folder. Separate Build, Build and Run, and Publish. Verify release actions cannot be triggered through a default selection.

### 15 · Layouts · M06 · M09K

**Reference**  Preset thumbnails, dock targets, density, scale and restoration.

**Current evidence**  A held drag lost pane focus while the pointer was over a valid drop edge. Refocusing and releasing at the old edge left the saved layout unchanged. Four subsequent drops and a fresh process restored Lighting below Scene. Signed input moved Physics FX into a fifth dock beside Scene, cold-restored it, folded the dock at 780 points and restored all five tabs after widening. The saved layout and fixture files matched. Native checks also cover keyboard tab order, layout Undo, named restore and stale backup refusal. Physical monitor loss and mixed-DPI recovery remain open. See [P361](ledger.md#split-a-fifth-dock-beside-scene-and-restore-narrow-layouts--p361).

- [ ] Add live drop previews, a keyboard Move Panel menu and a one-step restore. Provide optional task layouts using the same panels. Remember zoom, scroll, pin, draft and focus for each project.
- [ ] Move each panel without a mouse. Unplug a display, change scaling, corrupt a layout and restore the last valid version without losing a draft.

### 16 · Agents and permissions · M10 · M14 · M20 · M22

**Reference**  Eight roles, execution route, allowed tools and distinct approval gates.

**Current evidence**  The inventory covers 66 destinations, 191 tools and eight roles. A restricted Save action explained its input requirements and retained the draft through a settings visit. Installed tools, local grants and service readiness are checked independently. Live cloud denial and device parity remain open.

- [ ] Show why an action is available, what it reads and writes, whether it leaves the device and whose policy controls it. Keep role settings and personal layout preferences independent.
- [ ] Disable a grant, request a denied cloud action and verify no fallback or second charge. Ensure a project file cannot grant itself machine trust.

## Professional workflows

These are task layouts and entry points. They confer no extra tool permissions.

### Level design and world building

Select a scene object → Frame → adjust → Play here → return to selection

- [ ] Scene outline, terrain, route and camera bookmarks, real scale and collision layers.
- [ ] Keep the same object, view and Inspector pin after exiting Play. Expose changes since last save.

### Game and systems design

Select a mechanic → change a parameter → simulate → compare runs → keep a value

- [ ] Editable table, distributions, curves, scenario, seed, affected objects and before/after values.
- [ ] Make a temporary change and keep just one field through Undo. Preserve the baseline run.

### Programming and technical design

Open a diagnostic → jump to symbol or object → inspect diff → test candidate → return

- [ ] File and symbol breadcrumbs, property diff, test output, thread context and exact worktree SHA.
- [ ] One navigation action takes a failure to its source. A new commit expires the old result.

### 3D modeling and technical art

Pick a source → create variant → compare geometry and appearance → inspect references → stage

- [x] Compare static GLB takes using the same orbit, wireframe, zoom and metre grid. Check base offset, UV coverage and material counts.
- [x] Inspect UV 0, index connectivity and unusable preview normals. Change the local audit tier without modifying the brief, source or approval state.
- [ ] Add pivot controls, further UV sets, LOD, authored normal overlays, material textures and matched Unity renders.
- [ ] Inspect the same camera angle on A and B. Flag missing dependencies and distinguish geometry from a final render.

### 2D art, UI and accessibility

Select a sprite or screen → preview sizes → inspect layout → compare → stage

- [ ] Pixel grid, alpha, channel masks, nine-slice, atlas bleed, safe areas, localization stress and keyboard focus order. UI Flow now previews a draft wireframe and named layout findings beside Scene. Native pointer input covered 1920×1080, 2560×1080 and stale-draft recovery. The Accessibility panel also compares a saved screenshot with each color-vision mode beside Scene. The draft focus preview passed native directional input, edge, reset, text-focus and empty-screen checks. Actual Unity typography, device sizes and runtime focus order remain open. See `pass100/ui-flow-layout-p135`, `pass100/accessibility-compare-p136` and `pass100/ui-flow-focus-p137`.
- [ ] Inspect smallest and largest supported sizes and a long translation. Confirm transparent edges and tab order.

### Animation and rigging

Load a rig → audition clip → scrub contacts → compare variants → send back

**Loop ends** compares recorded endpoints from one camera beside Scene. Change angles to update both poses, scrub the right pose or mark it with a session note. **Single pose** keeps that selection. This works on sampled sheets and cannot verify an unrecorded frame or a continuous Unity loop. See `pass100/loop-ends-p214/workflow/verified.json`.

- [ ] Skeleton, motion path, root motion, blend, loop seam, contact markers and exact-frame notes. Recorded motion sheets support angle selection and pointer scrubbing across discrete samples beside Scene. P198 and P199 verified Workflow and Project entry points. P202 verified the dock focus after scrubbing, stale-sheet refusal and return to the original Workflow event. In the signed macOS Project replay, native Escape returned to the same selected GLB and released its temporary sheet. P207 verified session notes on the second recorded sheet after switching tabs. Notes follow the sheet digest, clip layout and exact sample. P209 verified returning to a marked pose after closing Project Review and rebuilding the sheets for the same selected GLB. Changing the selected model cleared the note. The source hash is part of the Project note identity. P223 verified the exact model SHA-256 through local GLB rendering, a saved Workflow receipt and a pose reference from native GPUI input. P226 and P228 verified that local notes reopen against the same model and exact sample after restarting the signed Mac app. Workflow and direct Project entry both passed. Project also displayed the measured in-place seam. P294 added model-space root XYZ displacement at each recorded sample, verified through direct Project and role-scoped Workflow entry. P295 verified the optional top-down X/Z path on the signed Mac app. The exact recorded marker follows scrubbing and the path can be hidden while Scene stays visible. See [P295](ledger.md#follow-a-recorded-animation-root-path-beside-scene--p295). P367 linked the paused recorded Project pose to the exact attached Unity import key, with an explicit no-match path between keys. Live pose editing remains open. See [P294](ledger.md#inspect-sampled-root-displacement-beside-scene--p294). See [P223](ledger.md#record-the-exact-model-revision-used-for-animation-sheets--p223).
The signed Mac replay pinned the 0.250 s pose beside Scene and dragged the ruler to review the other pose at 0.750 s. The saved Scene image and pinned pose kept identical pixels. Changing cameras repainted both poses and kept their times. Clear A returned to single pose, Loop ends remained available, and Escape restored the original Project selection. See [P306](ledger.md#compare-two-recorded-animation-poses-beside-scene--p306).

- [x] Scrub a recorded motion sheet beside Scene, mark a pose, switch tabs, reverify the event and return to that pose. Keep the same sample on a different sheet free of the note. See `pass100/motion-return-p207/input/verified.json`.

P234 used signed Mac input to reopen a note on the side pose at 0.750 s after restarting MAGS. It verified Escape from the animation canvas and after Loop ends, text focus protection, return to the same Project selection and scratch cleanup. See [P234](ledger.md#return-from-the-animation-sheet-with-native-escape--p234).

- [x] Select a footfall, attach feedback to the clip revision and recover the same frame after switching tabs in the local macOS fixture. The signed macOS recorded-sheet replay restored the side pose at 0.750 s after changing tabs. Its ruler now marks the note and the copied reference includes the exact recorded sample and content digests. A separate disposable Unity rig sampled a saved foot key at 0.375 s and reopened its Animator with the clip hash unchanged. P267 read the exact saved clip keys from attached arm64 Unity and selected frame 9.00 at 0.375 s with signed native input beside Scene. P268 sampled the saved rig on an isolated transform copy. P269 rendered Front and Side beside Scene in the signed macOS app and added exact-key feedback. P270 verified compact-dock Previous and Next with both disabled boundaries, then saved and restored an exact-key note across a signed Mac restart. A follow-up native shortcut opened Console from Project and clicking Project returned to the same Unity key and saved note. P367 verified the Project sheet handoff to the exact imported clip revision and no-match handling. P368 verified the saved Workflow handoff, no exact key between keys, and the disabled comparison with a different Project asset selected. P369 restored the exact recorded pose and its local note after visiting the attached Unity key. It refused a changed capture during the return and recovered after restoring the original bytes. P370 used an imported GLB with an identifiable foot and the mesh for its ground reference. Unity returned the same plant position at 0.375 s and 0.750 s. Native MAGS input opened the 0.375 s side sample beside the attached Scene, matched Unity frame 22.50, switched through Console and recovered the same pose and note. [Local fixture evidence](ledger.md#verify-an-imported-footfall-and-restore-its-note-beside-scene--p370). See [P369](ledger.md#return-from-a-unity-key-to-the-recorded-pose--p369). See [P368](ledger.md#compare-saved-workflow-animation-samples-with-unity-keys--p368). See [P367](ledger.md#open-the-exact-unity-key-from-a-recorded-project-pose--p367). See [P270](ledger.md#keep-exact-key-navigation-and-feedback-inside-the-project-dock--p270). See [P267](ledger.md#read-the-exact-saved-unity-clip-keys-beside-scene--p267). See [P216](ledger.md#mark-and-reference-an-exact-recorded-pose--p216) and [P217](ledger.md#sample-and-reopen-a-saved-unity-foot-contact-key--p217).

### Lighting, VFX and environment

Select a light or effect → isolate → preview in context → compare exposure → apply

- [ ] Matched camera and exposure, time-of-day strip, particle loop, overdraw, linked instances and clear bake cost.
- [ ] Cancel restores prior values and does not bake. Explain whether an override affects the instance or prefab.

### Sound and music

Audition a candidate → compare with the current cue → loop → test in scene → decide

- [ ] Transport, waveform, loudness, peak, loop seam, spatial falloff and event timing. Offer safe level matching without rewriting originals.
- [ ] Switch samples without overlap or volume jumps. Stop reliably on blur and verify one in-game playback per trigger.

### Narrative, localization and cinematics

Select a line or shot → preview timing in context → change → scrub → round-trip

- [ ] Story branch, speaker, subtitle wrapping, voice timing, camera tracks, waveforms and signals. Voice Dubbing can compare the selected saved translation and audition each available project clip. Saved source and localized waveforms share a time scale beside Scene. Signed Mac input verified the missing-take state, exact refresh after replacement and refusal of a recording outside the project. See [P357](ledger.md#compare-saved-dubbing-recordings-on-one-time-scale--p357). Queued dubs show the exact staged waveform beside Scene before an explicit decision. Signed Mac input verified replacement of an outdated preview and individual Accept and Reject in a disposable project. See [P358](ledger.md#compare-the-exact-pending-dub-before-a-decision--p358). P359 refused a changed waveform, a replaced queue entry and a competing writer on signed macOS. After release, it accepted the reviewed bytes and rejected the other draft. See [P359](ledger.md#refuse-stale-voice-dubbing-decisions--p359). Synchronized playback, listening and physical-device verification remain open.
- [ ] Retain unsupported tracks and translated text. Switch language at the same playhead position.

### QA and accessibility testing

Replay a route → select a failed event → inspect frame and log → reproduce → attach evidence

- [ ] Candidate SHA, input ownership, test seed, HUD, expected and actual images, difference view, logs and frame age.
- [ ] Reach the first divergence without searching a log. Mark missing frames and unexecuted checks explicitly.

### Production and collaboration

Find the next blocker → inspect dependencies → request changes → follow one receipt

- [ ] Owner, why blocked, time, cost, task graph and table, affected files, approval status, device and service receipts.
- [ ] Return to the same task and revision after a decision. No duplicate actions on reconnect.

### Build, release and tools engineering

Choose target → review preflight → run locally → inspect output → archive evidence

- [ ] Target, scene list, module availability, signing identity status, footprint delta and revision-linked build log.
- [ ] Explain the first blocker and how to recover. Publishing needs its own explicit action.

## Preview standards for every output

Preserve the original file, generation settings, project, worktree, stable object identity, digest, destination, affected dependencies and review revision. Show what can be proven. Unverified previews carry a capability label. A file opened manually never acquires an approval action.

- [ ] **Images and textures · Partial**. Image wipe, pin, zoom, pan, 1:1, backgrounds and tiling. Signed macOS input verified RGBA and R/G/B/A in the still-image wipe beside Scene, with an unchanged original RGBA probe. See `pass100/review-channels-p153/verified.json`. Signed macOS input also verified the shared estimated source mip levels, crisp Pixels mode, original pixel probe and selection reset. See `pass100/source-mips-p154/verified.json`. Native Review displayed the retained Unity import dimensions, per-side mip counts and shared format in full and docked layouts. See \`pass100/review-mip-import-p155/verified.json\`. P394 measured the exact Current and Proposed Unity import memory and restored both readings beside a labeled offline Scene in signed macOS input. See `pass100/texture-native-memory-p394/verified.json`. P396 verified exact imported mip capture and navigation in signed macOS Review input, including keeping the pair beside labeled offline Scene. See `pass100/mip-first-layout-p396/verified-native.json`. P397 verified an assigned/current and candidate material wipe on the same saved Unity Scene mesh with the live Scene still visible.
- [ ] **Models and prefabs · Partial**. Interactive GLB geometry, grid and imported Unity reference thumbnail. Add matched material rendering, dependency graph, pivot and LOD overlays, collision and per-platform budgets.
- [ ] **Materials, shaders and lighting · Partial**. Light edit and Undo, loaded Unity material thumbnail, and verified comparable Unity captures with cached shader errors on built-in meshes. Signed macOS input verified matched-camera URP A/B on a saved single-slot static Scene mesh. P398 verified one-click compare, A, B and wipe dragging beside live Scene. Additional pipelines and renderer types remain open. See [P397](ledger.md#compare-materials-on-the-selected-unity-scene-mesh--p397) and [P398](ledger.md#compare-the-assigned-and-candidate-materials-in-one-action--p398).
- [ ] **Sprites, UI and fonts · Partial**. Image inspection and sampled animation. Add atlas region, pixel alignment, scaling, safe areas, missing glyphs, focus order and screen-size previews.
- [ ] **Rig and animation · Partial**. Viewer controls, GIF sequence stepping and an angle-preserving time ruler for recorded motion sheets from Workflow and Project. The preview stays beside Scene and snaps to the recorded samples. The numbered clip list identifies camera angles and sample counts. A session note can return to a specific clip, angle and time. The recorded root XYZ displacement is available from Project and managed Workflow sheets, with separate measured in-place loop ends. The optional root path plots those samples on the X/Z plane and follows the selected pose. Signed native P352 playback verified Pause, Arrow step, end hold, Scene focus, Escape and original-asset preservation with a saved Scene alongside. See [P352](ledger.md#play-recorded-animation-samples-beside-scene--p352). P364 verified imported Unity clip identities for animated GLB and FBX and an empty list for a static GLB in attached Edit Mode. See [P364](ledger.md#inspect-unity-imported-model-clips-beside-scene--p364). P365 verified revision-bound imported key timing beside the live Scene, with native frame navigation and cursor reset. See [P365](ledger.md#inspect-imported-unity-key-times-beside-scene--p365). P366 sampled distinct exact imported Unity poses with the live Scene visible and preserved the saved rig and asset bytes. See [P366](ledger.md#sample-imported-unity-poses-beside-scene--p366). P367 verified native Project handoff from a recorded sheet to an exact imported Unity pose, scroll and angle change beside live Scene. See [P367](ledger.md#open-the-exact-unity-key-from-a-recorded-project-pose--p367). P368 also verified the saved Workflow handoff with the matching model, wrong-source guard and between-key handling beside live Scene. See [P368](ledger.md#compare-saved-workflow-animation-samples-with-unity-keys--p368). P369 restored the exact angle, sample and local note from the Unity key panel. See [P369](ledger.md#return-from-a-unity-key-to-the-recorded-pose--p369). P370 checked one planted foot against imported ground geometry and restored its exact note after a dock switch. [Local fixture evidence](ledger.md#verify-an-imported-footfall-and-restore-its-note-beside-scene--p370). P371–P372 verified native narrow-dock playback, loop comparison, horizontal camera-angle scrolling, and pinning and clearing a reference with the attached Scene visible. [Compact-dock evidence](ledger.md#scroll-camera-angles-with-playback-and-loop-controls-fixed--p372). Rig validation, pose editing, retargeting and broader contact checks remain open.
- [ ] **VFX and particles · Partial**. The built prefab has a contact sheet and selectable timed frames beside Scene, with sample particle counts and optional GIF. Preset audition, explicit creation, preserved drafts and guarded saved-effect selection passed macOS input beside a saved Scene. See `pass100/vfx-desk-p168/verified.json`. Live URP burst capture verified one camera across two populated samples and an empty tail, with exact output when the time order was reversed. See `pass100/vfx-sampled-bounds-p169/verified.json`. Remaining work includes real-time controls, loop duration, spawn bounds, performance and unsupported effects.
- [ ] **Audio and music · Partial**. WAV waveform, loudness, peak, length and loop controls. Add synchronized A/B, seeking, solo/mute, spatial scene audition and verified playback on actual devices.
- [ ] **Movies, shots and cutscenes · Partial**. The macOS movie viewer offers up to 32 silent samples with timed jumps, Play, Pause and step. Storyboard drafts support shot trims, XYZ key timing and interpolation, optional Animator cues and verified camera previews. Add synchronized full-rate movie playback, sound, two-way track editing and non-Mac backends.
- [ ] **Scenes, terrain and levels · Partial**. Local authoritative camera and split Game frames. Scene Dressing reviews a seed-specific top-down map beside Scene. Native input stepped through two prop transforms and placed the exact prefabs in Unity with unchanged saved files. The separate Unity check proved one Undo and one Redo. Signed macOS input also clicked both map placements with Scene visible. Clicking the letterbox kept the second placement selected and Unity snapshots and files matched. See [P192](ledger.md#review-and-apply-scene-dressing-placements-beside-the-live-scene--p192) and [P196](ledger.md#select-a-proposed-scene-dressing-placement-directly-on-the-map--p196). Native macOS input with the live Scene also compared two different Unity prefab thumbnails from the selected plan and cleared the prior image on selection change. See [P383](ledger.md#preview-planned-prefabs-beside-scene--p383). In-scene ghosts, collision, navigation and path overlays remain open.
- [ ] **Code, data and configuration · Partial**. Code Health jumps to the flagged C# line in a read-only excerpt beside Scene and refuses stale results. Signed macOS input verified the excerpt, return and stale guard. Balance opens an editable Unity ScriptableObject table beside Scene. Signed macOS input verified an unsaved cell edit and unchanged asset bytes. See `pass100/balance-dock-p147/verified.json`. Signed macOS input verified the exact before-and-after validation preview, invalid draft handling and unchanged asset and CSV bytes. See `pass100/balance-validate-p148/verified.json`. Signed macOS input applied the exact reviewed draft in Unity, and one Unity Undo restored the value. Attached EditMode refused stale data and modified drafts. See `pass100/balance-apply-p149/verified.json`. The macOS Save dialog exported the exact loaded Unity CSV and cancellation created no file. See `pass100/balance-export-p150/verified.json`. Signed macOS input verified that manual Refresh protects a pending edit and reloads the open sheet after Unity Undo. See `pass100/balance-refresh-p151/verified.json`. The Unity Console opens the exact local C# line without covering Scene. Signed macOS input verified one attached compiler warning, one runtime stack frame and rejection after a later file edit. See `pass100/console-source-p152/verified.json`. Other diagnostic formats, automatic refresh, unit labels and expanded schema checks remain open.
- [ ] **Narrative and localization · Open**. Original tools remain accessible. Narrative has a read-only Ink branch map and a story-specific transcript beside Scene. The localization draft compares actual MAGS text wrapping against a one-, two-, or three-line subtitle limit. Visual QA can reopen an exact saved screen, locale and resolution in the paired dock while live Scene and Golden Tests remain visible. Signed macOS input verified attached Unity UI Toolkit capture for duplicate screen names, two locales and two resolutions, with Scene automatically recovering from one completed capture. Signed macOS input also switched from French uGUI/TextMeshPro at the actual Game view size to UI Toolkit at its requested sizes while live Scene stayed visible. Signed macOS input played both branches of an imported Ink story beside Scene and restarted between branches. See [P389](ledger.md#play-imported-ink-stories-beside-scene--p389). Signed macOS input opened the exact scanned voice take with its speaker, line and provenance, scrubbed its waveform and started loop playback beside Scene. See [P390](ledger.md#scrub-a-saved-voice-take-beside-scene--p390). Attached Unity verified both subtitle fonts and their rendered line counts. Signed macOS input switched between the measured subtitles on the same saved French capture beside live Scene. See [P391](ledger.md#inspect-the-typography-on-the-captured-subtitle--p391). Runtime cue alignment remains open.
- [ ] **Tests, reports and performance · Partial**. Existing logs, separate command timings and trigger evidence. Performance history now opens exact profiler and build runs beside Scene, including missing counters and stored verdicts. Seeded macOS input passed in `pass100/perf-runs-p138`. Signed macOS input verified that Golden Tests opens the exact baseline, capture and difference beside a saved Scene, returns to the prior comparison and blocks a changed capture. The focused core tests also refuse approval after a capture changes. See `pass100/golden-scene-p170/verified.json`. P279 focused and restored archived Soak history beside a saved Scene. P280 inspected synthetic telemetry hot spots beside the offline Scene pane and exported the exact displayed render after changing the input layer. Live Golden runs, traces and budget regressions linked to the precise attached build remain open.
- [ ] **Builds, archives and sync · Open**. Build and sync fixtures are separate from the requested panel. Show manifest, additions, removals, hashes, LFS availability, footprint and recovery plan before write.
- [ ] **Jobs, approvals and actions without a visual artifact · Open**. Role inventory and current controls remain available. Show requested inputs, target, affected files, dry-run diff when supported, estimate, route, permissions and terminal receipt. Display uncertainty without re-executing.
- [ ] **Unsupported or proprietary files · Partial**. Native metadata and included-image checks passed. Signed Mac Review opened an exact staged Blender copy with automatic scripts disabled, cleaned up after Quit and restored the pending item beside Scene. Other formats, authoring tools and desktop targets remain open. See [P409](ledger.md#return-from-a-blender-preview-and-explain-an-interrupted-import--p409).

## Research applied to MAGS

These are workflow proposals informed by the cited product manuals. They are separate from the signed-off mockup and local verification results.

- [Unity · Focused Inspectors](https://docs.unity3d.com/6000.0/Documentation/Manual/InspectorFocused.html). Unity lets a docked Inspector follow one target while selection changes elsewhere. Pin one object, component or asset. Give it a visible lock, exact scene path and Reveal. On project or epoch change, invalidate transient handles and explain why.
- [Unreal Engine · Content Drawer](https://dev.epicgames.com/documentation/unreal-engine/unreal-editor-interface). A temporary asset browser can become part of the persistent layout. Keep Project docked in Studio. Offer a temporary browser over Scene or Timeline, then restore focus and selection on dismissal. Let it stay open when pinned.
- [Unreal Engine · Reference Viewer](https://dev.epicgames.com/documentation/en-us/unreal-engine/reference-viewer-in-unreal-engine). The reference graph shows assets using a selection and assets it depends on. Show Used by and Requires on a variant before import. Make the graph optional and supply a navigable list with counts and missing references.
- [Godot · Workspace and bottom panels](https://docs.godotengine.org/en/stable/getting_started/introduction/first_look_at_the_editor.html). Godot shares lower space between debugging, animation and other contextual editors. Keep one lower panel stack. Suggest the relevant tab on a compile failure or play event, without moving keyboard focus or destroying the previous tab.
- [Blender · Task workspaces](https://docs.blender.org/manual/en/5.2/interface/window_system/workspaces.html). Blender groups editors into task-oriented layouts. Keep Studio, Playtest and Review as the primary presets. Let anyone save a task layout such as Rigging without changing their role, grants or the active project.
- [VS Code · Breadcrumbs and navigation](https://code.visualstudio.com/docs/editing/editingevolved). Keyboard-accessible paths let users move between folders, files and symbols. Add a project, scene and object path above the working area, with direct sibling jumps. Back restores the prior selection, zoom, cursor and draft.
- [Ableton Live · Browser and audition](https://www.ableton.com/en/live-manual/12/working-with-the-browser/). The browser supports filtering and auditioning content before choosing it. Audition sibling candidates at a safe level. Stop the previous sound on switching. Keep the current assignment unchanged until a separate decision.

## Destination checklist

Every row needs a real direct-use test, an authorized next step, disabled and missing-capability checks, a preview before writes and return-to-origin behavior. The mockup pages identify the intended home. A paint check is only evidence that GPUI could draw the destination.

| Stable ID | Existing destination | Approved home | Pages | Work |
|---|---|---|---|---|
| home | Home | Home / Projects | 01 | M10 |
| workflows | Workflows | Agent / Workflows | 03 04 | M11 |
| activity | Activity | Agent / Workflows | 03 04 | M11 |
| tools | All tools | Tools / Search | 02 10 | M14 |
| blueprint | Workflow details | Agent / Workflows | 03 04 | M11 |
| backlog | Backlog | Home / Projects | 01 | M10 |
| pitches | Pitches & issues | Home / Projects | 01 | M10 |
| design-doc | Design doc | Tools / Design | 01 04 | M14 M22 |
| knowledge | Knowledge | Tools / Design | 01 04 | M14 M22 |
| chat | Chat | Agent / Workflows | 03 04 | M11 |
| jam | Game jam | Home / Projects | 01 | M10 |
| narrative | Narrative | Tools / Design | 01 04 | M14 M22 |
| progression | Progression | Tools / Design | 01 04 | M14 M22 |
| ui-flow | UI flow | Tools / Design | 01 04 | M14 M22 |
| tutorial | Tutorial | Tools / Design | 01 04 | M14 M22 |
| balance | Balance | Tools / Design | 01 04 | M14 M22 |
| items | Items | Tools / Design | 01 04 | M14 M22 |
| abilities | Abilities | Tools / Design | 01 04 | M14 M22 |
| difficulty | Difficulty | Tools / Design | 01 04 | M14 M22 |
| checkpoints | Checkpoints | Workspace / Projects and history | 08 09 | M17 M19 |
| code-health | Code health | Tools / Engineering | 04 07 | M14 M22 |
| architecture | Architecture | Tools / Engineering | 04 07 | M14 M22 |
| coverage | Coverage | Tools / Engineering | 04 07 | M14 M22 |
| upgrades | Upgrades | Tools / Engineering | 04 07 | M14 M22 |
| tweak | Tweak | Tools / Gameplay | 02 06 | M09 M14 |
| feel-tuner | Feel tuner | Tools / Gameplay | 02 06 | M09 M14 |
| review | Review queue | Agent / Reviews | 05 07 | M12 M13 |
| forge | Asset Forge | Project / Asset Forge | 10 | M15 |
| materials | Materials | Project / Asset Forge | 10 | M15 |
| vfx | VFX | Project / Asset Forge | 10 | M15 |
| animator | Animator | Tools / Animation and sound | 12 | M16 |
| anim-2d | 2D animation | Tools / Animation and sound | 12 | M16 |
| cutscenes | Cutscenes | Tools / Animation and sound | 12 | M16 |
| physics-fx | Physics FX | Tools / Gameplay | 02 06 | M09 M14 |
| scene-dressing | Scene dressing | Tools / World | 02 11 | M14 M16 |
| music | Music | Tools / Animation and sound | 12 | M16 |
| surface-audio | Surface audio | Tools / Animation and sound | 12 | M16 |
| levels | Levels | Tools / World | 02 11 | M14 M16 |
| sketch-level | Sketch level | Tools / World | 02 11 | M14 M16 |
| terrain | Terrain | Tools / World | 02 11 | M14 M16 |
| lighting | Lighting | Tools / World | 02 11 | M14 M16 |
| environment | Environment | Tools / World | 02 11 | M14 M16 |
| vehicles | Vehicles | Tools / Gameplay | 02 06 | M09 M14 |
| cameras | Cameras | Tools / Gameplay | 02 06 | M09 M14 |
| enemy-ai | Enemy AI | Tools / Gameplay | 02 06 | M09 M14 |
| playtests | Playtests | Game / QA | 06 | M09 M22 |
| heatmaps | Heatmaps | Game / QA | 06 | M09 M22 |
| golden | Golden tests | Game / QA | 06 | M09 M22 |
| soak | Soak tests | Game / QA | 06 | M09 M22 |
| crashes | Crashes | Game / QA | 06 | M09 M22 |
| performance | Performance | Game / QA | 06 | M09 M22 |
| accessibility | Accessibility | Game / QA | 06 | M09 M22 |
| devices | Devices | Game / QA | 06 | M09 M22 |
| release | Release | Build / Release | 14 | M22 |
| ship | Ship & publish | Build / Release | 14 | M22 |
| store-kit | Store kit | Build / Release | 14 | M22 |
| game-ci | Game CI | Build / Release | 14 | M22 |
| licenses | Licenses | Build / Release | 14 | M22 |
| devlog | Devlog | Build / Release | 14 | M22 |
| localization | Localization | Build / Release | 14 | M22 |
| workspace | Projects | Workspace / Projects and history | 08 09 | M17 M19 |
| usage | Usage & budgets | Settings / System and tools | 15 16 | M22 |
| agent-review | Agent review | Agent / Reviews | 05 07 | M12 M13 |
| settings | Settings | Settings / System and tools | 15 16 | M22 |
| setup | Setup | Settings / System and tools | 15 16 | M22 |
| toolchain | Toolchain & keys | Settings / System and tools | 15 16 | M22 |

## Keyboard checklist

For every applicable platform record enabled, disabled and wrong-focus input, the active owner and exactly one action. Preserve Ctrl+Z and Ctrl+Shift+Z even on macOS alongside Cmd aliases. Ctrl+Y is the additional Windows and Linux redo alias. Unity Undo acts on the attached Editor. Git save points, jobs and decisions have separate operations.

| ID | Context and action | Windows / Linux | macOS | Expected behavior | Mac evidence |
|---|---|---|---|---|---|
| K01 | Edit · Undo | Ctrl+Z | Cmd+Z | Use the focused document history or the attached Unity Undo stack exactly once. Never revert Git. | partial · input-c.log, text1.log, picking-final.log, clip1.log · scene30/handles2/input.log · one drag Undo, rotation and scale cancelled · combined64/keyboard/acceptance/input.log |
| K02 | Edit · Redo | Ctrl+Shift+Z | Cmd+Shift+Z | Required on all desktop platforms. A new edit invalidates the prior redo branch. | partial · input-c.log and text1.log · combined64/keyboard/acceptance/input.log |
| K03 | Edit · Redo alias | Ctrl+Y | — | Additional Windows and Linux alias. Respect an existing local override. | guard only · combined64/studio67/keyboard_guards/input.log · Ctrl+Y does not dispatch global Redo on Mac. Windows and Linux alias still need a run. |
| K04 | Edit · Cut | Ctrl+X | Cmd+X | Only for supported text, object or asset targets. Asset cut is pending until paste succeeds. | partial · combined64/keyboard/acceptance/input.log · Selection cut using a private clipboard |
| K05 | Edit · Copy | Ctrl+C | Cmd+C | Copy selected text, references or objects according to focus. | partial · clip1.log · Ctrl and Cmd session reference · combined64/keyboard/acceptance/input.log |
| K06 | Edit · Paste | Ctrl+V | Cmd+V | Prefer the focused field. Validate type, parent, overwrite, project and destination. | partial · clip1.log · sibling paste and Project focus guard, properties3.log parent mismatch · combined64/keyboard/acceptance/input.log |
| K07 | Edit · Duplicate | Ctrl+D | Cmd+D | Duplicate the active selection through Unity. Preserve references and Undo where supported. | partial · panels-final.log and duplicate3.log |
| K08 | Edit · Select all | Ctrl+A | Cmd+A | Limit to active input, list or scene scope. | partial · text1.log field selection · combined64/keyboard/acceptance/input.log · combined64/dev69e/keys/input.log · Ctrl/Cmd+A and menu selection across 86 filtered Project files |
| K09 | Edit · Find | Ctrl+F | Cmd+F | Focus search in the active panel. Do not launch a project-wide action. | partial · hierarchy3.log and final9-lower.log · Hierarchy, Project and Console Find. Return from thumbnail, clear filter and expand stack. |
| K10 | Document · Save | Ctrl+S | Cmd+S | Save the active scene, prefab stage or focused document. No Git action. | partial · panels-final.log · scene Save only |
| K11 | Document · Save As | Ctrl+Shift+S | Cmd+Shift+S | Open destination chooser. Never commit or publish. Migrate the old SavePoint binding. | partial · combined64/nav69/chooser.log · combined64/nav69/chooser2.log · Ctrl and Cmd opened the native chooser. Confirmed the new scene and Cancel against Unity. Stale receipt checks use a fixture. |
| K12 | Document · New scene | Ctrl+N | Cmd+N | Prompt for unsaved changes. Route to the attached project. | partial · combined64/studio77a-modern-after-reference/observations.json + studio77a-legacy-after-reference/observations.json · GPUI Ctrl and Cmd input with scripted Editor and cancel. Legacy sent zero dialogs. Native Unity picker still open. |
| K13 | Document · Open scene | Ctrl+O | Cmd+O | Pick an eligible project asset and protect dirty scenes. | partial · combined64/studio77a-modern-after-reference/observations.json + studio77a-legacy-after-reference/observations.json · GPUI Ctrl and Cmd input with scripted Editor and cancel. Legacy sent zero dialogs. Native Unity picker still open. |
| K14 | Hierarchy / Project · Rename selection | F2 | Return / F2 | Begin inline rename. Return is a macOS alias. Preserve object ID or asset GUID. | partial · combined64/rename-unity/native1/input.log · Attached prefab rename, cancellation, native Undo and Redo. combined64/assetkey/dev69a.log · Project F2, Mac Return, draft and review Escape, extension and GUID preserved after path reuse. |
| K15 | Hierarchy / Project · Delete selection | Delete | Cmd+Delete | Use Unity object Undo or explicit asset deletion with recovery and confirmation as appropriate. No text-field leakage. | partial · combined64/studio79a-delete/observations.json · Offline GPUI confirmed once. Separate attached review, Delete and one Unity Undo restored all 47 identities. Project asset deletion remains unavailable. |
| K16 | Hierarchy / Project · Create empty GameObject | Ctrl+Shift+N | Cmd+Shift+N | Use only in the scene or hierarchy context. Respect selection and prefab restrictions. | partial · combined64/nav69/dev69g/child.log · Each modifier created one child with one Unity Undo. Project and Inspector rejected creation. All 47 stable IDs returned. |
| K17 | Hierarchy / Project · Select or extend range | Shift+Click | Shift+Click | Limit range to current list or tree. | partial · combined64/dev69a/project_selection/input.log · Project Shift-click range, filtered order, additive range and primary preview. Hierarchy group selection remains open. |
| K18 | Hierarchy / Project · Toggle selection | Ctrl+Click | Cmd+Click | Preserve active object and validate mixed values. | partial · combined64/dev69a/project_selection/input.log · Project Ctrl/Cmd-click toggle, empty selection and multiple-file move guard. Hierarchy group selection remains open. |
| K19 | Hierarchy / Project · Navigate rows / branches | Arrow keys | Arrow keys | Up and down select rows. Left and right collapse or expand. Respect text caret. | partial · hierarchy1.log and lower4.log · Collapsed children, four directions in Hierarchy and Up/Down wrapping on a single Project result. combined64/dev69e/keys/input.log covers arrows across Project pages. Right moved from the model to audio in project49/integrated/first.log. |
| K20 | Hierarchy / Project · Reveal / open selection | Double-click | Double-click | Frame scene objects or open the correct asset editor. | partial · hierarchy1.log · first lantern double-click Frame in 135 ms. Asset editor routing open. |
| K21 | Scene · View tool | Q | Q | Switch tools only while not flying, typing or playing. | partial · input-c.log tool state |
| K22 | Scene · Move tool | W | W | Show translation handles. Suspend while flying. | partial · input-c.log tool state · scene30/handles2/input.log · projected Unity handle and changed pixels |
| K23 | Scene · Rotate tool | E | E | Show rotation handles. Suspend while flying. | partial · input-c.log tool state and Inspector drag · scene30/handles2/input.log · projected Unity handle and changed pixels |
| K24 | Scene · Scale tool | R | R | Enable independent and uniform scale. | partial · input-c.log tool state · scene30/handles2/input.log · projected Unity handle and changed pixels · combined64/nav69/dev69g-solo/fly.log · Tool blocked during right-button flight |
| K25 | Scene · Rect tool | T | T | Operate on supported RectTransforms or supported 2D bounds. Show precise capability. | partial · input-c.log Unity fallback only · combined64/nav69/dev69g-solo/fly.log · Tool blocked during right-button flight |
| K26 | Scene · Combined transform tool | Y | Y | Expose move, rotate and scale in one gizmo. | partial · input-c.log tool selection and Inspector guidance only · combined64/nav69/dev69g-solo/fly.log · Tool blocked during right-button flight |
| K27 | Scene · Frame selection | F | F | Frame selected bounds, including a nested prefab. | partial · panels-final.log and panels1-small.png |
| K28 | Scene · Lock view to selection | Shift+F | Shift+F | Toggle following the selection. Clear on selection loss. | partial · combined64/nav72/studio72b-follow/verified.json · Shift+F, menu and palette passed 19 live steps, including Inspector and text exclusions. Disconnect preserved the 47 saved IDs and clean scene. |
| K29 | Scene · Center / pivot | Z | Z | Toggle handle position. Never consume Modified Z. | partial · combined64/nav72/studio72b-handles/verified.json · Z switched Center and Pivot on Unity-confirmed projections. Held and Inspector input left the modes unchanged. No Scene writes. |
| K30 | Scene · Global / local | X | X | Toggle handle orientation. Never consume cut. | partial · combined64/nav72/studio72b-handles/verified.json · X switched Global and Local in the same 23-step replay. Scale remained local and the nonuniform parent guard blocked unsafe World rotation. |
| K31 | Scene · Align selected to view | Ctrl+Shift+F | Cmd+Shift+F | Move the selected object to the editor camera pose. Undoable. Never modify a locked object. | partial · combined64/nav74/studio75a-align/verified.json and studio75a-align-cmd/verified.json · Both bindings moved the saved object once. One Unity Undo restored it. |
| K32 | Scene · Pan | MMB drag | MMB drag | Support trackpad or one-button alternative. Remappable for accessibility. | partial · scene30/movement2/input.log · 28 acknowledged camera inputs and 7 resets |
| K33 | Scene · Pan alternate | Alt+Ctrl+LMB drag | Option+Cmd+LMB drag | Use Option+Cmd on macOS. | partial · scene30/fly1/input.log · GPUI pointer, six fly keys, boost and release checks |
| K34 | Scene · Orbit | Alt+LMB drag | Option+LMB drag | Orbit around pivot. Respect 2D mode. | partial · scene30/movement2/input.log · 28 acknowledged camera inputs and 7 resets |
| K35 | Scene · Zoom / dolly | Wheel | Wheel | Two-finger zoom on trackpad. In fly mode change fly speed. | partial · scene30/movement2/input.log · 28 acknowledged camera inputs and 7 resets |
| K36 | Scene · Dolly alternate | Alt+RMB drag | Option+RMB drag | Hold modifier before starting drag. Do not enter fly. | partial · scene30/fly1/input.log · GPUI pointer, six fly keys, boost and release checks |
| K37 | Scene · Look / fly | RMB drag | RMB drag | In perspective capture relative mouse. Orthographic orbits and 2D pans. | partial · scene30/fly1/input.log · GPUI pointer, six fly keys, boost and release checks |
| K38 | Scene fly · Move forward / left / back / right | RMB+W/A/S/D | RMB+W/A/S/D | Track individual key states. Do not switch tools until release. | partial · scene30/fly1/input.log · GPUI pointer, six fly keys, boost and release checks |
| K39 | Scene fly · Descend / ascend | RMB+Q/E | RMB+Q/E | Clear movement on blur, capture loss and focus switch. | partial · scene30/fly1/input.log · GPUI pointer, six fly keys, boost and release checks |
| K40 | Scene fly · Boost movement | RMB+Shift | RMB+Shift | Return to prior speed on release. | partial · scene30/fly1/input.log · GPUI pointer, six fly keys, boost and release checks |
| K41 | Scene drag · Increment snap | Hold Ctrl | Hold Cmd | Use the current position, rotation or scale increment. Show increment in toolbar. | partial · panels-final.log · Ctrl 15 degree increments on Inspector · combined64/studio67/keyboard_guards/input.log · Positive increment snap control with a simulated grip. |
| K42 | Scene drag · Vertex snap | Hold V | Hold V | Use pointer-proximate source and destination vertices. End on key release. | partial · pass100/vertex-keys-p375/wire.ndjson · Attached macOS held V drag moved (−2, 0, 0) to (1, 1, 0). Early release and empty target kept the scene clean. One Cmd+Z restored the original. |
| K43 | Scene drag · Toggle vertex snap | Shift+V | Shift+V | Show state. Clear transient state on tool switch. | partial · pass100/vertex-keys-p375b/latched-undo-readback.json · Attached macOS Shift+V latched through key-up and committed one drag. Rotate blocked the latch. Cmd+Z restored the clean scene. P376 also sent Shift+V with Console focused and verified that the latch and Unity state stayed unchanged. |
| K44 | Scene drag · Surface snap | Ctrl+Shift+drag | Cmd+Shift+drag | Snap to a valid surface using supported hits. Never commit an invalid target. | partial · pass100/surface-chord-p376/verified-native.json · Attached macOS Cmd+Shift drag snapped the selected vertex to a verified surface. Early release cancelled and Unity rejected an empty target. One Cmd+Z restored the original. |
| K45 | Context · Cancel / release | Escape | Escape | Topmost modal, gesture, text edit or Game capture only. No cascading cancellation. | partial · input-c.log, split-final.log and panels-final.log · scene30/handles2/input.log · one drag Undo, rotation and scale cancelled. Escape returned model and clip inspection to Project in project49/integrated/first.log. P373 also verified Escape releases an uncommitted Mesh Snap lease beside the attached Scene with no Unity change. P377 separately verified cancellation on Console focus with the refresh ordered after Unity acknowledgement. |
| K46 | Editor · Enter / stop Play Mode | Ctrl+P | Cmd+P | Use play_mode. Suppress repeats. Disable during transitions. | partial · final9-split.log and overnight/final9-hud.result · Single Enter Play and Stop receipts. · combined64/keyboard/acceptance/input.log |
| K47 | Editor · Pause / resume | Ctrl+Shift+P | Cmd+Shift+P | Replace the old secondary command palette binding. Never toggle outside Play Mode. | partial · final9-split.log and panels-final.log · Pause, resume and disabled in Edit. |
| K48 | Editor · Step one frame | Ctrl+Alt+P | Cmd+Option+P | Only while paused. Await acknowledgement. Ignore repeat. | partial · final9-split.log · One Step receipt while paused. |
| K49 | Panel · Toggle maximize | Shift+Space | Shift+Space | Toggle only the focused dock and restore prior ratios. Respect Game and text focus. | partial · panels-final.log maximize and restore |
| K50 | Panel · Focus Scene | Ctrl+1 | Cmd+1 | Activate existing panel or reopen the tab. | partial · picking-final.log and dock2.log |
| K51 | Panel · Focus Game | Ctrl+2 | Cmd+2 | Focus the tab without implicitly entering Play Mode. | partial · split-final.log |
| K52 | Panel · Focus Inspector | Ctrl+3 | Cmd+3 | Respect a pinned Inspector. | partial · dock2.log and panels-final.log |
| K53 | Panel · Focus Hierarchy | Ctrl+4 | Cmd+4 | Reveal active selection. | partial · dock2.log and panels-final.log |
| K54 | Panel · Focus Project | Ctrl+5 | Cmd+5 | Preserve filter, size and scroll. | partial · dock2.log and panels-final.log |
| K55 | Panel · Focus Animation / Timeline | Ctrl+6 | Cmd+6 | Open the relevant animation tool. | partial · panels-final.log · Cutscenes |
| K56 | Panel · Focus Performance | Ctrl+7 | Cmd+7 | Open existing performance and profiler tools. | partial · panels-final.log · Performance |
| K57 | Panel · Focus Workspace | Ctrl+0 | Cmd+0 | Open the combined Workspace. Do not sync implicitly. | partial · panels-final.log · Workspace |
| K58 | Panel · Focus Console | Ctrl+Shift+C | Cmd+Shift+C | Respect selected Editor identity. | partial · input-c.log and legacy1.log · combined64/keyboard/acceptance/input.log |
| K59 | Panel · Cycle tabs | Ctrl+Tab | Ctrl+Tab | Reverse with Ctrl+Shift+Tab. Use physical Control on Mac, not Command. | partial · panels-final.log |
| K60 | Panel · Traverse controls | Tab | Tab | Reverse with Shift+Tab. Trap inside modal. Preserve text and code indentation where applicable. | partial · combined64/keyboard/acceptance/input.log · Window-local Tab and Shift+Tab traversal |
| K61 | Timeline · Play / pause preview | Space | Space | Only the active timeline. Never toggle Unity Play Mode globally. | partial · final9-timing.log and final9-movie.log · Space, palette and wrong tab. Silent storyboard timing and video samples. The Review audio clock was exercised separately in scene30/audiokeys37/input.log. Project playback and the Scene focus guard ran in project49/integrated/first.log. |
| K62 | Timeline · Previous / next frame | Left / Right | Left / Right | Scrub a single preview frame. In a field, move caret instead. | partial · final9-timing.log and final9-movie.log · Left and Right over shot boundaries, frame zero and a missing board. Video steps between samples. |
| K63 | Music · Mute / solo layer | M / S | M / S | Only for selected music layer without modifiers. Mod+S must never solo. | partial · final9-mix.log · Toggle mute and solo with selected layer focus, palette and wrong panel. Unlinked fixture. |
| K64 | Music · Adjust intensity | Arrow keys | Arrow keys | Respect existing panel ownership. Preserve text caret. | partial · final9-mix.log · All arrows in 0.05 increments with Music focus. Unlinked fixture. |
| K65 | Build · Build Profiles | Ctrl+Shift+B | Cmd+Shift+B | Open the build profile chooser. | partial · combined64/keyboard/build69-keys/input.log · Ctrl+Shift+B and Cmd+Shift+B · target browsing and read-only preflight · offline bridge |
| K66 | Build · Build and Run | Ctrl+B | Cmd+B | Preview target and prerequisites. Require valid build destination. Legacy profile uses BuildDev. | partial · scene30/key-test28/input.log · Ctrl+B and Cmd+B opened profiles. No build or launch. Composer did not route these keys. |
| K67 | MAGS · Find tool / command palette | Ctrl+K | Cmd+K | Preserve primary command search and show active shortcut labels. | partial · panels-final.log · Ctrl and Cmd palette · combined64/keyboard/acceptance/input.log |
| K68 | MAGS · Open in Unity | Ctrl+Shift+U | Cmd+Shift+U | Use correct attached project. Detect Linux input-method collision and offer remap. | partial · combined64/nav72/studio73a-open/verified.log · Cmd+Shift+U activated the same verified macOS Editor. A second keypress while pending, a held key and composer input issued no extra request. Offline launch and other platforms remain open. |
| K69 | MAGS · Run last build | F5 | F5 | Preserve legacy RunGame action. Never substitute Play Mode or cause a new build. | partial · combined64/studio70d-f5/verified.json · Eleven GPUI F5 inputs against disposable SQLite records. Verified and restored macOS results reached the observer while WebGL was selected. Held input and composer focus were suppressed. Stale or invalid outputs were refused. OS launch intercepted. |
| K70 | Codex composer · Send prompt | Enter | Enter | Only inside the composer when not composing IME text. Never approve an unrelated action. | partial · combined64/keyboard/acceptance/input.log · One Send reached the offline guard and retained the draft |
| K71 | Codex composer · Insert line break | Shift+Enter | Shift+Enter | Keep draft, selection and local history. | partial · text1.log · combined64/keyboard/acceptance/input.log |
| K72 | Codex composer · Quick Edit | Ctrl+Shift+Enter | Cmd+Shift+Enter | Preserve existing attachment, module and active-project validation. | partial · combined64/keyboard/acceptance/input.log · Ctrl and Cmd variants reached the Quick Edit guard once each |
| K73 | MAGS · Commit save point | Unbound | Unbound | Explicit palette or Workspace action with preview. Never map to Save As. | partial · combined64/studio66/reviewed_save.log · combined64/studio66/reviewed_lfs.log · Unbound. Native palette and Workspace review, Escape, stale refusal and one explicit local commit. |
| K74 | MAGS · Toggle autopilot | Unbound | Unbound | Explicit settings or palette action. Preserve old choice only in an opt-in legacy profile. | partial · combined64/keyboard/acceptance/input.log · Verified an unbound palette route and unchanged policy |
## Supporting records

[Evidence ledger](ledger.md) · [Dependencies](tickets.csv) · [Shortcut test details](shortcut-evidence.csv) · [Tool and role schema digests](role-inventory.json) · [Fixture runbook](../../tools/editor-lab/README.md)

[Detailed Studio placement, panel and tool handoffs](tool-workflows.md)
