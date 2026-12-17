# How MAGS recovers a workflow

The desktop that owns the project lease coordinates integration. An account can have several online Macs. Each Mac advertises its registered local copies. Select a Mac with a copy of the project before sending a command. A desktop can be online while its project session is reconnecting. A pause or apply request succeeds when the named runner acknowledges the exact request.

## When a dependency is ready

Before starting a dependent task MAGS merges its inputs in its worktree. A conflict confined to supported role journals can be repaired locally. With several common Git ancestors the resolver checks each actual common base. Both ordered histories must survive. Edits or deletions to previous entries, ambiguous anchors, source conflicts and unknown metadata need a separate review. Existing failures qualify for a retry only when a clean rehearsal of the pinned inputs succeeds and the workflow is eligible. A saved fingerprint prevents repeated retries of identical inputs.

## How completed work gets another chance

When Autopilot is enabled the runner revisits completed work about every 12 seconds. A slow verification can take longer. The runner considers approved, eligible work in this order.

1. Finish a verified merge if automatic merging is enabled, the destination is clean, QA allows it and every upstream requirement has cleared. Within a group, prefer work that releases the most consumers immediately, then the most downstream work, then the number of affected workflows and the original sequence.
2. Recheck changed inputs or outdated evidence when a Unity slot is available. This reuses completed task results. Unity validation still waits its turn behind an active batch.
3. Consider a bounded repair for an eligible conflict or edit when automatic conflict resolution is enabled and agent capacity is available. The repair is tied to the draft and input revisions. An unchanged failure cannot repeatedly spend model calls.

Generated coverage workflows can use the automatic merge policy even though they appear under Quick Edit. A normal Quick Edit still needs Apply. Pauses, review drafts, team restrictions, QA holds and protected local files retain their usual safeguards. A fresh checkout or binary can invalidate older evidence.

## If a run stops

Open Workflows and select the workflow. Inspect the current task in Graph, Timeline or Output. **Previous attempt** holds the earlier diagnosis during a retry. If the note history is ambiguous, reconcile only the conflicting notes in the named worktree, preserve the two histories, commit the reviewed result, then use **Retry failed tasks**. For conflicting local files, review and save your changes on the owning Mac before rechecking. A failing test needs a fix and new evidence. A skipped peer test still needs an independent peer run.

## Signing a local Mac build

Local packaging automatically selects a single valid Apple Development identity and checks the signature against the existing app. If several identities are available, set `MAGS_LOCAL_SIGN_IDENTITY` to the matching one. The installer checks the designated requirement before opening an update. A new Mac without an identity can use ad-hoc builds, but changing ad-hoc binaries can cause new Keychain prompts.

The background runner retries account discovery every 18 seconds. An inaccessible Keychain returns an error without opening a dialog. Automatic reconnects also stay silent. On an older installation, use **Settings → MAGS account → Resume session** once on the Mac to authorize the new signer. Only an explicit account action can request a Keychain decision. Keep all credentials in macOS.
