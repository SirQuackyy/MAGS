# Companion and desktop parity

**16 December 2026 · engine-redesign · Companion 0.4.0 build 63**

Local integration `340b239d44616862a27bd951dd9f98ad0a12c22d` includes the upstream application through `dd8498097ffe78178e9c48e986548a95801af18d` and local mobile work through `d4a04b0b0c7638c9c28251365801814d1425e0fe`. The combined transport retains explicit stale-decision handling as well as quota and retry limits. The restored contracts cover failure to acknowledge a decision, a stale task surviving restart, isolation from unrelated receipts and file recovery. On this Mac the Swift scripts produced 44 PASS lines and the agent request checks passed. Node passed six checks. An unsigned arm64 iOS Simulator build succeeded and included the desktop tool map. Local evidence is under `pass97/swift63.log` and `pass97/simulator63/`.

Physical-device pairing, background behavior, signed install, live service decisions and independent offline desktop jobs still need separate verification. No service request or signing operation was part of this run.

## Previous build 62 coverage

Local integration `0446d8f1f31c225bf9e8308a3b084a3592acad08` incorporates the mobile workflow branch through `a7de837365d8ed80b93bc98136037638bbf4af31`. The iOS sources matched that commit. The local run covered 42 Swift groups and six JavaScript tests, followed by an unsigned arm64 simulator build and a byte comparison of the desktop and app tool maps. See `combined64/swift62.log` and `combined64/phone62/verified.exit`.

The desktop core tests at `b40a8fe` reject replaced verification records, branch and policy changes, outstanding reviews, local merge hooks and stale tickets. A private file revert invalidates both approval paths until it passes the queue again. This is local evidence. Independent phone installation, live paired review and service delivery remain open.

## Previous build 61 coverage

Integration `8cd13d2e88f105bb935d345cf5802e7bee7bd970` includes `c76f581a353a05efc2959f03e11cdc5cb364b20b`. The iOS sources matched that pinned revision. The local Swift checks passed 42 cases and JavaScript passed six. The unsigned arm64 simulator build carried version 61 and the same tool map as the desktop. The checks do not establish paired phone approval, installation or cloud delivery. See `combined64/swift61.log` and `combined64/phone61/verified.exit`.

## Previous build 60 coverage

Local integration `be897dbb7f18f3df02615fce7e0c2ae582861cda` includes workflow recovery and Companion through `3a9c92e89122e2ee0da45f6b5744d86e4719d867`. Build 60 passed an unsigned arm64 simulator compile with the same 191 tool IDs as the desktop. The offline checks recorded 42 Swift passes and six JavaScript passes. Physical pairing, signed-device execution, live approvals, remote builds and phone parity with the new editor panels remain open.

## Previous build 59 coverage

Local merge `f3d943fea64a84416d897730e7bd3528e3d32d7c` includes the mobile branch through `b2c36d49ee9fcaf38548dbff2c517b9115515490`. The workflow board incorporates specialist output assignments, diagnostics and recovery for failed work. The combined source passed an unsigned simulator build for Apple Silicon. Its 66-destination map matched the desktop byte for byte. The Swift contract runners produced 42 pass reports and the six JavaScript cases passed. See `pages62/swift.log` and `pages62/phone/simulator.log`.

No new device build was signed or distributed. Physical device, cloud, paired review and the newer desktop catalog, texture and LFS controls still need independent phone evidence.

## Previous build 57 coverage

The integrated phone code matches `8b4e2dca13d7e077a6eced0c3f18fcfec8e64a9b`. Build 57 refreshes a review after a save point. An interrupted recheck resumes without replaying a task or approving a merge. Automatic conflict resolution remains off by default. Build 56 identifies why a review is restricted. It includes the current project commit in integration checks. Refreshing a changed candidate produces a new review. The earlier approval cannot authorize the replacement. The owning checkout protects staged work and overlapping edits. Unrelated unstaged changes survived the tested local merge.

The unsigned arm64 simulator build reported 57 and contained the same tool map as the desktop. The local Swift runners printed 42 pass reports and the separate JavaScript suites passed six tests. Disposable repositories exercised the desktop and phone paths, stale branches, changed checks, local edits, private notes, exact merge parents and revert. A simulator compile and contract checks leave physical-device interaction, actual pairing, offline service behavior and signing unverified.

## Previous build 55 coverage

The desktop now includes the committed phone changes through `29286c5e5db662a74790e097cb7a483084c54d1f`. Review supports code comparison, a combined proposal for remaining task conflicts and integration-checkout recovery. Automatic conflict resolution and validation of manually requested Unity drafts default to off. Final approval remains a separate decision.

The Mac simulator build carried version 55 and the same tool map as the desktop. Local Swift checks covered scoped preference patches, stale snapshots, lost receipts, file identity and review scope. Six JavaScript tests passed. The disconnected desktop comparison fixture covered 14 native input states. See [the integration record](ledger.md#impact54).

Still open are a signed physical-device run, paired live approvals, offline cloud execution and the new Forge geometry, audit and dependency controls on phone. The simulator build was unsigned. No device installation or service deployment took place.

## Earlier build 52 coverage

Build 51 added reviewable merge drafts and follow-up questions. Build 52 adds search and per-file diffs in Companion. On the desktop, open **Workflows → Merge blocked → Review proposed changes**. Use **Find file** for a folder, name or extension. **Changes only** keeps the edited lines and section markers. **Full patch** restores context. Return to the full file list before confirming a repair. That confirmation is separate from the final project merge.

The integrated iOS source matched `89bed9dcdfd4d41a98145746306a695a372315ad`. The unsigned arm64 simulator app reported build 52 with the checked desktop tool map. The 39 Swift pass reports and six JavaScript tests were run at build 51. The only subsequent iOS changes were the workflow board and build number. The paired-device action and provider tests remain open. [Local results and limits](ledger.md#project51)

## Earlier build 50 coverage

Build 50 brings the guided merge review from `0739273b27f3c3960e409010fb70bc96d1511847`. Use the workflow’s merge review to see what is waiting, inspect the current checks and follow a submitted recovery request. A pending response stays pending. Inspection and rechecking cannot approve or merge the workflow. The owning Mac must validate the current proposal before a merge.

The integrated iOS source matched build 50. Local Swift and JavaScript checks and unsigned simulator compilation passed. A physical iPhone, live routing and paired approval still need verification. The Project asset move tested on Mac requires an attached Editor. This run provides no phone evidence for that action.

## Earlier build 49 coverage

Build 49 brings [merge recovery](../merge-recovery.md) from `9f63a376fdd2b5f1d5d97eb966257dd793464e91` and the recheck correction at `44a9876a3745bde13deb3d0b744954cf16487c26`. Open **Review → Merge checks → Merge recovery** for a finished, approved workflow that is blocked on merge. Inspect the conflict, review any proposed changes and apply a current plan on the owning Mac. Rechecking cannot grant approval or start another task. Refresh after a stale comparison or an uncertain response.

The integrated iOS tree matched the build 49 source. Swift and JavaScript contract tests and an unsigned arm64 simulator build passed. Physical delivery, push, live service routing and approval across a paired device and Mac remain open.

## Earlier build 48 coverage

Build 48 includes Companion 47 at `ac275d72372258175db85a6377cf62134e03dd5b` and the narration correction at `25ba850883d82ba9e53f594cd35c8273c6cfe276`. The merge retained the multi-workflow video composer, audio settings, task selection, Unity sources and local or cloud render options. These routes still require their configured capabilities and approvals.

Use the same project, checkpoint, workflow and role across devices. A phone action can run on the phone, on a selected paired Mac or through a supported service. Show the executor before sending anything. A panel entry is a way to find work. It cannot confer permission to execute it.

## Review a workflow on iPhone

1. Open **Review**. **iPhone** holds offered decisions. **Waiting** includes blocked merges and work waiting for a desktop. **Mac** identifies restricted or incomplete reviews. **Recent** shows earlier work. You can also enter the saved review from **Workflows** or a live run with a matching checkpoint.
2. For a blueprint, inspect dependencies and constraints. Approve the reviewed plan, request a revision with a note or reject it. A plan approval starts work. It does not approve the eventual merge or an asset.
3. For a blocked merge, read the first failing check, its suggested next step and the checked commits when available. Refresh after corrective work. A skipped check, unavailable result and warning are separate outcomes. Checkpoint reports are read-only even when they show a pass.
4. For an offered merge, choose **Review merge**. Check the Mac, target branch, integration, QA, checks and revisions. **Review changed files** opens the only file directly or a searchable list for larger changes. Inspect text patches, Git file IDs and available verified binary previews. Filters never narrow the merge.
5. **Approve and merge…** asks for confirmation. The selected Mac rechecks the exact offer, local state, queue and both Git revisions. The action can create one local merge commit. Publication is separate. Undo merge remains on the Mac.
6. When delivery is uncertain, inspect **Recent requests** on that Mac. The app records the decision ID before sending. Reopening the same review cannot create a new request after a lost response. A matching stale rejection releases the lock. Expiry, a failed acknowledgement or a different operation does not. A permanently missing receipt may need reconciliation on the Mac.

Project reports carry bounded check categories, outcomes and counts for up to 40 active completed workflows. A blocked report may have no pinned commits when integration was never constructed. A ready proposal is a separate immutable review object. Legacy proposals can have an aggregate check only. Neither a cached report nor a displayed task outcome can authorize a merge.

## Find the right action

**Tools → Studio panels** uses the desktop map. Search by panel, selection, preview, inspector or tool ID. Open related panels without losing the path back. **Preview project files** suggests formats for that discipline. Search all files when needed. Previews use checkpoint bytes. Unity inspection, media output support and editing depend on the file and the workspace.

If the workspace offers a tool, select its role to inspect its inputs and execution route. For an unlisted tool, **Draft a plan** preserves the tool name and preview requirements. Review the goal, select the destination and confirm in the composer. Existing drafts and attachments stay intact. Preparing a plan does not execute the tool, grant rights, or prove the service supports it.

## Coverage and remaining acceptance

| Work | Available in this branch | Remaining acceptance |
| --- | --- | --- |
| Home, Agent and plans | Choose a workflow destination, attach a checkpoint file, inspect the graph and request changes | Signed-device workflow from creation through a verified revision and assignment |
| Workflow and Review | Per-task outcomes, holds, retries, merge checks, exact merge offer and guarded confirmation | Paired-device loss and recovery during real approval, busy or sleeping Mac, two reviewers and competing branch updates |
| Asset decisions | Existing verified previews, staged imports, feedback and rejection | Compare every output family with desktop, including large or missing sidecars and restricted imports |
| Studio tools | Shared 66 destinations and 191 tool identifiers, role forms when offered, contextual drafts and related file search | Run each supported role and tool against actual capabilities. Record denial, setup, output and replay separately. No blanket tool availability claim |
| Files and Workspace | Existing checkpoint browsing, repository editor, history, changes and scoped conflict handling | Independent Git, LFS, archive, service and job status on a real paired device, including offline and recovery cases |
| Scene, Game and input | Checkpoint previews and supported inspection actions. Local offline level generation and route playtest | Live Unity viewport, hierarchy and inspector, touch manipulation, native Undo, captured Game input, audio, pause, step and measured motion |
| Specialized authoring | Find related files and tools for lighting, materials, models, audio, animation and cutscenes | Direct manipulations and before/after previews matching each desktop control, including timeline, bake and camera actions |
| Build, account and team | Available workspace reports, setup, permission and account views | Remote build profiles, toolchain setup, team restrictions, local-only secrets and device-specific controls. Keep administrative access scoped |
| Desktop shell | Mobile navigation, search and task-focused screens | Mobile interactions for remaining editor actions, hardware keyboard and accessibility passes. Test phone and tablet layouts separately |

## Verification boundary

Local simulator and contract tests are tracked in [the evidence ledger](ledger.md). Neither a development build nor an offline preview establishes signed-device behavior. The prior distribution workflow still references build 6. The local source export includes the shared map and level generator without running that workflow. It does not distribute an app.

**Next live test**  In a disposable paired workspace, start one workflow and approve its blueprint from the phone. Cause a task conflict, read the blocked check, repair the fixture and rerun checks. Change the branch after loading the first offer. Confirm refusal. Review the new diff, interrupt delivery after acceptance and restart Companion. Verify the one receipt, both parents, exact resulting tree, no push and normal desktop revert. Repeat with the desktop offline for a separately supported cloud job.

### Blueprint prerequisites and merge decisions

The desktop and the paired merge route both check the recorded upstream merges. The integration test withdraws a producer after the first review, requests a new phone offer and attempts the original desktop approval. Both refuse the operation and the project stays at its original commit. This is engine evidence. The Companion 57 sources are unchanged in this integration. Device delivery, sign-in and the loss of an acknowledgement during a real paired review remain open.
