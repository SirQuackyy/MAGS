# Following work from approval to merge

Expand a task in the desktop workflow or open its detail on a paired phone. **Output verified** means MAGS saved an output receipt for the approved task. Final integration is a separate decision. A legacy task with no receipt still shows its recorded status and summary.

## What holds a slot

Workers acquire shared agent capacity before claiming a task. A reviewer, a draft and a task use the same pool. A worker owns a separate claim for its checkout and overlapping writes. The scheduler uses the workflow graph, age, project impact and resource claims when selecting eligible tasks. Local project policy continues to control parallelism. Background cleanup releases sessions only after the last active borrower leaves.

A task waiting for asset review, a dependency, a manual resume or a resource retry needs no worker. A saved result releases the worker after its final checkpoint. If the worker disappears before completion, MAGS parks unfinished work, keeps the checkpoint and leaves existing results intact. Pausing, cancelling and deleting a workflow remain distinct actions.

**Waiting for Codex** means the provider returned a usage limit. The affected turn gives up its agent permit while keeping its thread and checkout so another writer cannot alter its work. The desktop saves the wait and the affected usage window. During a timed wait, it checks account availability about once a minute and also listens for rate-limit updates. A matching reset wakes the waiting turn and it must reacquire capacity. If there is no reliable numeric window, MAGS retries with increasing delays of up to 15 minutes. A date in an error message can shorten that delay. The phone displays the scheduled retry and updates from the desktop feed. No manual resume or new workflow is required just because a usage window reset.

An owner pause or budget hold still applies. Other pools, missing windows and stale account reads cannot clear a hold. After a restart the project owner restores a saved timed wait, and the existing recovery path requeues interrupted work. Planning recovery follows the project's Autopilot and stop-on-failure settings. A sleeping or closed desktop cannot execute a turn. It checks again after waking or reopening. An account read does not launch an agent or purchase credits.

## What goes into a task

New approvals store a SHA-256 digest of the plan and the exact Git base. The task reads its approved predecessor commits in a private checkout when isolation is required. A sibling's current role branch cannot substitute for the declared predecessor. The handoff contains the task identity, selected artifacts, checks and output revision. A changed predecessor, unplanned history or a changed accepted asset stops the affected handoff for revalidation. MAGS keeps existing work for inspection.

### Reproducing a specific revision

When an investigation must start on an exact commit, include its Git ID in the request. Review the full starting commit shown under **Task contracts**. The first root task carries it as `contract.executionBase`. An empty value keeps the usual project checkout. A reference to a historical failure alone does not select a checkout.

MAGS resolves an unambiguous 12 to 40 digit hexadecimal ID from the request before review. Approval requires the full ID in the local project history or a local Studio branch. Every task starts from that revision plus its approved predecessor outputs. Read-only workflow references are allowed. An imported change, prepared overlay or existing branch at a different revision stops approval. A workflow cannot publish until the starting commit is part of the destination history. Existing approvals keep their original inputs.

The optional blueprint field `contract` also accepts these fields.

```json
{
  "targets": ["Assets/Gameplay/Score.cs", "Assets/Gameplay/Tests/"],
  "requiredFiles": ["Assets/Gameplay/Score.cs"],
  "checks": ["changed-files", "compile", "edit-mode"]
}
```

A directory ends with a slash. An exact file also covers its Unity metadata. A narrower target cannot override a role restriction. An empty target list inherits role permissions. A required file must be present and nonempty. Use `changed-files` to require a content change. `play-mode` is also supported. A writing task must provide a deliverable, an accepted output or applicable validation evidence. A missing required asset submission stops completion.

Every input is required by default. To authorize a fallback, commit a policy to `.gamedev-agent/asset-fallbacks.json` before approval. The top level is the workflow ID, followed by the asset IDs. For example, this policy allows a skipped sound and requires the exact fallback rig and importer. Replace the example hashes with the full SHA-256 digests of the approved bytes.

```json
{
  "idea-0042-example": {
    "ambience": {"mode": "optional"},
    "rig": {
      "mode": "approved-placeholder",
      "path": "Assets/Reviewed/Rig.fbx",
      "sha256": "<64 hexadecimal characters>",
      "importer_sha256": "<64 hexadecimal characters>"
    }
  }
}
```

An agent response cannot create that permission. Accepted asset records bind the source, review revision, content hash, importer and companion files. Phone approval validates the worktree assignment before publishing the offer and again during the decision. The result, summary and task completion commit together in SQLite. Interrupted legacy workflows retain their existing checkouts. A missing or ambiguous predecessor checkpoint requires inspection.

## What makes a merge eligible

The queue builds a private candidate, checks the combined tree and records the branch, destination, candidate commit and tree, policy, tools, sources and run evidence. The green integration ref advances only after validation. A historical completion timestamp alone cannot authorize a merge. The project writer checks the expected destination and local changes before applying, and the remote PR path also checks the expected remote base and candidate. If the project advances, use **Recheck merge** to test a new candidate. The completed tasks stay saved.

Scene replay verifies the reviewed base, both sides and file modes. A project-level check compares Unity metadata, GUID owners, serialized references, local object IDs and assembly GUID references even for clean text merges. This scan covers recognizable text formats. Native binary contents, every possible prefab override and the runtime behavior of a game still require appropriate native checks.

Executable checks use a disposable export of the exact candidate, including tracked files under Tests. Compile runs for Unity projects. QA requires both EditMode and PlayMode reports. The verifier checks the case counts, named tests and generated coverage methods against the pinned input and output. Unknown required checks, missing test inputs, empty reports, missing logs and changed results block verification.

### What deferred means

A deferred test could not run in this environment. For example, a multiplayer fixture might require independent players, or a headset test might need a physical device. MAGS reports deferred cases separately from passes. They do not stop tasks, merge reviews or automatic conflict repair. The desktop log lists the affected checks and their reasons. Companion shows the count in the merge review. A separate multiplayer or hardware run can still be necessary before shipping.

A producer repair returns a pinned change and its independent review to the original workflow. New repair cards keep both task contracts. The original feature owns its test plan, including scenarios that depend on work still waiting for the repair. The repair cannot publish directly to main or open a publication path through a missing link.

An older automatically approved handoff may contain a copy of the entire parent test plan. To recognize it, MAGS rebuilds the original two-task draft from the pinned review request and verifies both approved revisions, the original producer commit, the link and the evidence digest. Only an exact copy with held downstream tasks qualifies. The inherited Unity suites still run. The receipt lists the named feature scenarios under the parent as external checks. The parent must still satisfy every original binding. Manual approvals retain their literal names, and changed evidence stops verification.

The Unity report must include the case and an explicit opt-in or a recognized unavailable prerequisite. Failures, unexplained skips, skipped known bugs, missing named tests and inconsistent reports still block. A test name containing “multiplayer” has no special status. Blueprint profiler captures and external input-replay scenarios are listed as deferred by the batch verifier. An executable NUnit replay, compilation failure or explicit QA hold keeps its normal requirements.

Evidence stays under `.gamedev-studio/verification/<commit>/`. Preserve it until application or rerun checks. The engine rechecks the evidence and deferred count before application. After a verifier upgrade, an idle desktop with Autopilot enabled can retry a completed workflow blocked by the older executable checks. This recovery respects holds and never dispatches a task, applies a merge or opens a PR.

## Requests with an uncertain outcome

The Studio image and ElevenLabs audio integrations journal a request digest and quantity before dispatch. A confirmed response records the output hashes. A lost reply, interrupted write or uncertain response blocks duplicate submission of that request. The desktop and Companion report unconfirmed requests even if the workflow was cancelled. Check provider history and preserve the returned artifacts before any new request. The journal is project-local. It cannot establish a remote charge amount, recover a provider response by itself or enforce exactly-once delivery across machines.

## Offline comparisons

Use a saved SQLite snapshot. These commands read local data without starting workers.

```sh
python3 -B tools/execution_replay.py --db /path/to/snapshot.sqlite --workers 4
python3 -B tools/execution_eval.py /path/to/snapshot.sqlite
python3 -B -m unittest discover -s tools -p 'test_execution_*.py'
```

Replay compares stable plan order, FIFO and critical path with aging. It simulates each completed dependency prefix independently using observed thread spans, which can include waits and retries. Excluded rows and status counts are reported. These are scheduling simulations, not measured production speedups. To test contention use `--fixture` with a JSON object containing `capacity` and `tasks`. Each task specifies `id`, `ms` and optionally `deps`, `claims`, `download_ms`, `import_ms` and `startup_ms`. Claims are acquired as a bundle. For example, two tasks can each claim one unit of `gpu` while a capacity of one serializes them.

The A/B report counts both arms, including incomplete and uncertain outcomes. It separates recorded token totals from unobserved costs. Its latency sample requires an identical pinned base and a recorded PlayMode check. Latency ends at recorded verification and excludes later human approval. It does not certify equivalent game scenarios, test quality or tool access. No private training traces are collected.

## Live provider test for hosted repair

The ignored test `live_provider_draft_is_staged_behind_a_new_verification_gate` uses the real read-only repair proposer on a disposable C# compilation fixture. It makes a provider request through the explicitly supplied signed-in Codex executable. Set `MAGS_LIVE_REPAIR_CODEX` to that executable and, optionally, `MAGS_LIVE_REPAIR_EVIDENCE` to a new directory for the before and after source plus the repair record.

```sh
cargo test --locked -p studio-core --lib \
  engine::merge_repair::hosted::tests::live_provider_draft_is_staged_behind_a_new_verification_gate \
  -- --exact --ignored
```

The test exercises the native patch materializer, repair staging, and receipt gate. It checks that only the owned implementation path changes, the project branch stays pinned, and old or failing receipts cannot release the repaired candidate. The isolation signal and replacement receipt are fixture data. A real Unity run on exported source is separate evidence and does not supply a production receipt to this test.

For a live verifier receipt on the exact staged repair, run the ignored `real_hosted_receipt_releases_the_live_provider_repair` test. It reuses the named EditMode fixture and the native worker's archive and signing path. The failed-check isolation input is still fixture data.

Set `MAGS_LIVE_REPAIR_CODEX` as above. Set `MAGS_LIVE_RECEIPT_PYTHON` to the MAGS-Infra account tooling interpreter, `MAGS_LIVE_RECEIPT_BROKER` to its `engine_live_receipt_fixture.py`, `MAGS_LIVE_RECEIPT_EDITOR` to the assigned QA Editor binary, `MAGS_LIVE_RECEIPT_SEED` to an imported QA fixture with pinned Unity settings and packages, and `MAGS_LIVE_RECEIPT_EVIDENCE` to a fresh directory. Point `MAGS_LIVE_RECEIPT_PROJECT_ROOT` at the locally bound Cloud Orchard QA checkout and set `MAGS_LIVE_RECEIPT_QA_REPOSITORY` to its registered GitHub repository ID. The operator's existing AWS IAM session must match the deployed stack. The broker uses a disposable QA feed and verifier enrollment and retires both. It uses the deployed verifier and receipt handlers through IAM and does not exercise browser sign-in.

```sh
cargo test --locked -p studio-core --lib \
  engine::merge_repair::hosted::tests::real_hosted_receipt_releases_the_live_provider_repair \
  -- --exact --ignored
```

After the run, invoke the same broker with `inspect` and an empty JSON object on stdin. It checks the archived receipt against the coordinator state and native verification record, and confirms the disposable feed, key, and worker reservation have been released.

The ignored `native_scheduler_repairs_a_live_isolated_failure` test checks
the complete handoff from the dispatcher to automatic repair. Use the same
Cloud Orchard fixture configuration, with `MAGS_LIVE_RECEIPT_BROKER` pointing
to MAGS-Infra's `engine_live_scheduler_fixture.py`. It uses the real native
dispatcher with a disposable local Git remote. The assigned Unity worker
fails the original candidate, verifies the pinned baseline, and independently
confirms the failure. The native scheduler consumes that decision and invokes
the repair provider. The dispatcher verifies the replacement under generation
2 of the same job and returns the confirmed coordinator receipt. The test
checks that native integration resumes with that receipt and the destination
branch stays pinned. The broker retires its temporary verifier. The QA test
uses operator IAM, with no desktop installation or GitHub publication.
