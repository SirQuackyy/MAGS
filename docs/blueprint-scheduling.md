# Blueprint planning and approval

Open **Backlog → Automation rules**. Enable **Autopilot** to work through queued requests. **Prepare blueprints ahead of execution** allows read-only planning while another workflow runs or waits. It is enabled by default. Turn it off to limit look-ahead. Planning can use provider credits.

**Auto-approve** lets MAGS start an eligible plan. With this off, the team or project owner reviews plans manually. A manual review from the desktop or Companion still checks declared prerequisites. Direct requests submitted with both Autopilot and auto-approval enabled are included. Older standalone drafts remain manual. Team approval, asset review, Unity checks and final project approval keep their own policies.

See [Execution and verification](execution-evidence.md) for task contracts, usage resets, worker slots and evidence required before merge.

## How work is scheduled

The queue explains which input a card is waiting for, whether it is under revision, and whether it is ready for an execution slot. A waiting plan takes no execution slot. MAGS can prepare up to four plans at a time within the configured agent limit. Drafting and all assigned reviewers use the same worker pool as implementation. **Workflows executing at once** applies to automatic execution. Set it above one to allow independent workflows to execute together. **Concurrent agents** bounds agents across workflows.

A completed task, review, project merge or settings change can unblock another card. The runner also checks every three seconds. If a prerequisite is still missing, independent work can proceed. Missing, ambiguous or circular references hold only the affected workflows. Pauses, budget holds, rate limits, stop-on-failure and project ownership remain in effect.

## Declaring dependencies

In a request, use a separate line such as `Depends on: #3, #5/public-api`. The numbers are permanent backlog IDs. You can also give a workflow a heading such as `GAME-01 — Shared controls` and refer to `GAME-01`, `GAME-01/public-api`, or `GAME-01 through GAME-03`. Use exact task IDs. A reference in ordinary discussion does not establish a dependency. Use queue numbers to avoid duplicate names.

When generating a backlog from the GDD, the planner supplies keys and direct prerequisites. The selection is queued in one operation. Include every required proposal in that selection. The planner is asked to place shared primitives early and keep independent work separate. A narrower task dependency requires an explicit task ID. Existing requirements stay in place.

- A whole workflow must be merged into the current project's history. Completing its last task or assembling a private integration branch is insufficient.
- A task can unlock another workflow before the producer is finished if the task and its prerequisites have verified completion checkpoints, no unresolved review, and compatible committed changes. MAGS builds the consumer's initial integration from those commits. It never copies the producer's live checkout.
- Before the consumer can merge into the project or open a PR, the producer must pass its own merge and include the pinned input. A missing, undone or incompatible change needs review.
- A non-feature job with no branch must finish successfully. Quick edits and executable jobs never run as speculative blueprint preparation.

## Starting source work while verification runs

Open **Settings → Source dependencies** and save a mode. The default is **Strict**. In a reviewed task contract, use `"waitFor": ["source:#12/core-types"]` when the task only needs the committed C# source of that producer. A normal `#12/core-types` waits for the completed task. A `read:#12/core-types` reference supplies no code. A whole-workflow `#12` still waits for the project merge.

| Mode | Earliest start for an eligible source consumer |
| --- | --- |
| Strict | The producer finishes all required checks and saves its delivery receipt. |
| Balanced | The pinned producer passes compilation. Its remaining tests may still be running. |
| Accelerated | MAGS checks the producer's clean history, allowed paths, required files and metadata, then pins the exact source. Compilation may still be queued. |

Early starts require two approved Unity Systems tasks at the same project base with disjoint, explicit write targets. The producer must request `changed-files` and an executable check. Only regular C# files and their metadata under Assets are eligible. Deletions, other file types, asset dependencies, handoff reviews and QA wait for a sealed result. The desktop uses its own Unity compile milestone for Balanced. A cloud prediction cannot satisfy an executable requirement.

The consumer works in its own checkout. If it finishes first, MAGS waits before running its verification or marking it done. A failed or interrupted verifier withdraws the early start. MAGS keeps the consumer's work and checks the saved pins on resume. A different revision needs revalidation. A producer pause or QA hold also blocks downstream use of that input. Final project approval, producer merge and executable checks apply in all modes.

## How review works

Unity Systems, QA and specialists responsible for the proposed work independently review each candidate. A major finding can be advisory when implementation can safely address it. A blocker, an unsafe start, an unresolved dependency, a required outside decision or an incomplete review prevents automatic approval. Script and asset counts are estimates. They never block auto-approval. Existing count limits are ignored when settings load. Asset review, budget and concurrency rules still apply.

With automatic approval enabled, the planner revises actionable findings and all assigned reviewers check the result again. Review stops when there is nothing left to fix here, a draft repeats, two passes make no improvement, or six passes have run. MAGS retains the best reviewed candidate. A request for a declared prerequisite is routed to that workflow's planning context and future task turns. It cannot change the other workflow's approved scope or permissions.

The approval is bound to the reviewed plan and its available inputs. New prerequisite commits or messages trigger a fresh review. Persisted reviews from earlier builds get reassessed once when ready. Only a successful approval writes the task graph and consumes the review. Existing tasks, completed work and checkpoints are preserved.

When a plan needs your input, open the card to inspect **Before start** and **Advisory** findings. Edit the constraints to request another revision, or make an explicit manual decision. A blocked or missing provider response never counts as a successful review.

## Specialist handoffs

Each new production asset has one task owner. Model, rigging, animation, audio and visual tasks can work independently on separate files. Use `producesAssets` for the manifest IDs a task owns and `consumesAssets` for the inputs it needs. MAGS checks the role, adds the producer dependency and waits for the review decision. An advisory task such as an audio cue map can finish without producing media. The final QA task depends on all implementation tasks.

## When a task stops

Select the task in the workflow to see the reported error, a proposed fix, verification steps and the next action. When available, the read-only diagnosis agent checks the evidence. A local explanation is available when the service cannot run. The normal task worker carries out an authorized fix in its existing checkout.

With Autopilot off or stop-on-failure enabled, inspect the proposal and choose **Retry failed tasks** after addressing any required decisions. Turning off automation also cancels automatic retries that are waiting for a resource. Pauses, permissions, review decisions and budget holds remain in force.

With Autopilot enabled, a new fixable error can retry within the configured task limit. A repeated error or exhausted limit requests review. A busy Unity verification slot or known connection interruption uses a saved wait with increasing delays. MAGS checks availability again without spending an implementation retry. A real test or compiler error still needs a fix and a successful check.

## Waiting for another workflow’s task

A task can declare `contract.waitFor` in the reviewed blueprint. For example, `["#12/core-types", "#18/rig"]` means this task needs both verified outputs. Use `["#12"]` for a task that needs the project merge itself. Keep same-workflow prerequisites in `deps`. Leave `waitFor` empty on independent tasks.

When two producers work on the same file and the task needs one implementation plus a contract comparison, use `["read:#12/core-types", "#18/rig"]`. Both tasks must deliver verified revisions. The worker reads the exact contract via Git and receives only the implementation in its checkout. Both revisions remain in the receipt and both project merges remain required for publication. A read-only reference cannot substitute for a required imported dependency. If both implementations are required, keep both inputs and resolve overlapping work before publication.

The desktop checks the original workflow identities, holds, saved checkpoints or sealed deliveries before reserving a worker. A waiting task keeps its checkpoint and leaves the agent slot free. The desktop and Companion show the blocking queue numbers. The scheduler wakes when workers finish and checks again after a restart. A completed turn alone cannot release a consumer. A changed input, missing evidence, approval hold or conflicting source edit requires a fresh check. Publishing still requires the upstream project merges and the normal QA gates.

When the only blocker discovered during an approved task is a named producer, the final status can include a wait request.

```text
STATUS: BLOCKED
NOTES: WAIT_FOR: #12/core-types, #18/rig
```

With automatic recovery enabled, MAGS checks the referenced workflow numbers against the approved task description and validates the task IDs and dependency graph. A new request saves the attempt and waits for a read-only handoff. It cannot silently add a merge parent, expand write access or approve an output. An unknown ID, repeated request with no new input, or a cycle requires review. Manual holds, cancellations and provider permissions remain in effect.

For a failed task from an earlier desktop, the owner can stage a scoped recovery request in `task-input-recovery.json` in the desktop settings folder. MAGS matches the project, original workflow IDs and failure fingerprint, and requires a single matching failure. It restores that task and only its cancelled descendants in one transaction. A stale request cannot retry a later failure. The file is outside the game checkout.
