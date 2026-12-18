# MAGS storage management

## Current behavior and first change

Tests for JoltArena reached merge verification with its completed changes saved. Unity then failed during package extraction with ENOSPC. Git had no conflicting files. Rechecking reused the stored work but started another scratch import on the same disk.

The first verifier implementation budgets space before exporting a pinned revision. It includes expanded Git LFS sizes and a starting allowance for Unity imports, tries an explicitly configured `MAGS_VERIFICATION_SCRATCH` directory before system scratch, and reports the required capacity if neither has enough room. Hosted offers report capacity across the same scratch candidates and the export must meet the lease's minimum space. MAGS checks the selected directory's identity while exporting and running Unity. If the path disappears or points to a replacement, it stops the check and leaves the replacement untouched. The estimate is a starting point for measurement. Unity, other projects and macOS can still consume storage while verification runs. Reports and verification receipts remain in the project's existing store. When storage runs out during verification of a pinned output, MAGS backs off and resumes checking the saved revision once scratch and archive space are available. A focused test covers fallback, a volume filling during allocation and reporting free space. Require a native external-volume and low-space integration run before deploying the new verifier. Separately, sync skips new replica-cache writes while the checkpoint volume is below the configured free-space floor. Existing verified cache reads and ordinary checkpoint processing still work.

## What MAGS can reclaim

| Data | Where it belongs | When it can leave local storage |
|---|---|---|
| Primary project, dirty or untracked edits, isolated files, stashes, unpublished commits, unsent sync journal | In place in the user's workstation storage | Explicit user decision. A worker or cleanup routine cannot evict these. |
| Active Unity and agent worktrees | A local filesystem. Git's common repository holds shared objects. | After Unity and workers release leases, pins are preserved, and staged, unstaged, untracked and locally excluded content is accounted for. Treat an uncertain result as live. |
| Clean completed worktree | A rebuildable checkout pinned to Git and Git LFS objects | Remove using Git's worktree mechanism after verifying the exact commit and all inputs are recoverable. Keep the branch and receipts. Metadata pruning is distinct from deleting files. See [Git worktree](https://git-scm.com/docs/git-worktree). |
| Unity Library artifacts and package downloads | Local scratch with a compatibility key covering Unity version, package lock, platform and relevant import settings | Rebuildable caches can be evicted while idle. Use verified immutable package sources with per-run writable state. Follow neither symlinks nor junctions during cleanup. |
| Git object and LFS caches | Shared per repo or in a secondary, disposable clone for cold work | Keep outstanding pull, merge, rollback and evidence pins. Prefer prefetching exact inputs. Evaluate partial clone only for disposable clones and test libgit2 interoperability, agent commands and disconnected behavior. See [Git partial clone](https://git-scm.com/docs/partial-clone). |
| MAGS transfer chunks and completed scratch | Separate bounded caches | Evict verified copies ahead of authoritative data. Keep leases, sync receipts and uncommitted uploads in a separate durable store. |
| Verification logs, approved snapshots and outputs | Small recent set locally. Encrypted object storage for explicitly eligible archives. | Only after a successful checksum-verified publication and durable index update. Keep recent summaries and restore identifiers on the Mac. |

## Admission and recovery

1. Track each volume and its underlying capacity pool. APFS volumes in the same container share free space. Track bytes and file counts, including reserved space, staging copies, expanded LFS objects, Unity imports, peak test outputs, rollback space and space for the OS and journal.
2. Admit a job only with a reservation and a lease bound to the job, pinned commit, worker, volume identity and expiry. Derive a starting estimate from the job inputs and revise it using measured high-water marks by project and Editor version. Check again before package extraction, large downloads and result publication. Leave enough reserve to write status after an ENOSPC.
3. Reclaim the oldest inactive, rebuildable cache entries through a local storage manager. Close or cancel only disposable transfers if capacity falls while work runs. Bound candidate selection by time and bytes. When there is little space, skip repacking Git or vacuuming SQLite. Both can briefly require substantial extra space. Keep one host-wide budget plus per-project and per-job limits.
4. Use a writable, owner-approved secondary scratch volume for a fresh pinned export. Record the volume identity and verify it when opening paths. Retrying from the same commit does not change the merge inputs. If an external volume disappears, fence the worker, retain its lease until it terminates, and reconcile its work from the journal before cleanup or retry.
5. For a cold copy, stream files to a partial path while computing checksums. Preserve mode and required metadata. Flush, verify the staged tree and publish by a same-filesystem rename or an atomic pointer update. Keep the old copy until a fresh restore or opening check succeeds and its manifest and pins are committed. A cross-volume move is copy, verify, switch, then retire. Never simulate it with direct renames or copy a live SQLite database without its backup API.
6. For cloud execution, require account policy, exact Unity version, license, trusted image digest, compatible OS and platform, and verified access to all pinned repository, LFS and project inputs. Privacy-held files stay on the Mac unless the owner approves their exact bytes. A cloud job that depends on a missing input stays blocked. Queue cloud Unity work through the assigned Editor. Persist progress under the existing job ID. An offline or saturated Editor should produce a distinct waiting state.
7. When local reclamation and eligible alternate placements are exhausted, persist **Waiting for storage**. Show the location, available and estimated required bytes, the affected step, and whether cloud execution is unavailable or missing particular inputs. Deduplicate notifications for an incident. Restart the pending verification when capacity returns. Retain the completed tasks and the Git changes. Manual Recheck probes capacity again without deleting evidence or rerunning completed producer work.

## Cloud storage

Use the existing project storage boundary and cloud work queue first. Add a storage coordinator only when host and worker reservations need a common admission decision or ownership of archived snapshots spans multiple workers. Its API issues short-lived reservation and upload grants under an account and project. It owns quota and manifests, and workers transfer bytes directly to Amazon S3. The coordinator should never proxy asset bytes or require a call for each chunk.

Use immutable, account-scoped hash keys and conditional writes. Use versioned or protected storage for durable archives, with a separate lifecycle for disposable data and abandoned multipart uploads. Keep a journal of upload IDs and part checksums and validate the completed object before committing the archive reference. Recover a lost response by reading the existing receipt and validating checksums instead of duplicating a job. For restore, fetch into scratch, verify all bytes and metadata, then publish locally. See [Amazon S3 conditional writes](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html), [multipart upload](https://docs.aws.amazon.com/AmazonS3/latest/userguide/mpuoverview.html), [object integrity](https://docs.aws.amazon.com/AmazonS3/latest/userguide/checking-object-integrity.html) and [lifecycle rules](https://docs.aws.amazon.com/AmazonS3/latest/userguide/intro-lifecycle-rules.html).

Schedule transfers fairly per account and device. Deduplicate repeated reads within authorized scope. Use bounded parallelism, chunk retries with jitter, and backpressure from observed throughput, quotas and throttling. Give sync metadata and health signals their own small capacity allowance so large assets cannot starve them. At admission estimate shipping time from bytes missing and recent uplink throughput, plus worker queue delay and import cost. For a slow link, prefer local or secondary-volume execution when feasible. Surface a slow or stalled upload with an actionable estimate.

Budget object storage, request volume, archive retrieval and transfer, plus worker scratch and Unity runtime. Keep active inputs immediately retrievable and set spend and storage ceilings by account and project. Failed or abandoned uploads still create costs until cleaned up. Reconcile allocation and usage after restarts. Audit archive writes, restores and deletion decisions without storing matched secret bytes in operational logs. See [Amazon S3 pricing](https://aws.amazon.com/s3/pricing/).

## Acceptance criteria before broad rollout

| Failure to inject | Required result |
|---|---|
| Disk full at admission, during export, during Unity import and during finalization | Preserve the candidate and prior verified evidence. Resume from the first missing verified step once space is available. No duplicate merge. |
| APFS pooled volumes, quota failure, free file entries exhausted | Refuse unsafe reservations and show the capacity dimension that blocks the job. |
| External drive unmounted or replaced during staging or launch | Stop the affected worker safely. Do not write through the mount path to the system volume. Reconcile using volume identity. |
| Process crash or power interruption at every archive and restore boundary | Preserve the original or a complete, validated destination. Retrying is idempotent. |
| Large LFS input, corrupted or unavailable object, unreachable Git remote | Match exact Git/LFS identities, stop before a partial checkout can become executable, and leave local data available. |
| Dirty, checked-out or pinned worktree with ignored files, open Editor, linked package cache or another worker | Skip eviction. Verify with simultaneous reclaim and checkouts. |
| Network loss, throttling, cloud quota, expired grant, missing license, and oversubscribed queues | Keep job IDs and local receipts. Back off, resume from the last verified transfer, or explain the wait. |
| Corrupt archive, unauthorized account, expired retention, or privacy hold | Never publish a restore or release local source based on the failed copy. |
| Pressure in one large workflow | Keep the Mac online. Allow independent jobs with valid reservations and lightweight workflow status to proceed. |
| Alert transport unavailable | Persist the incident for the next Mac/phone refresh. Rate-limit retries and send a push when delivery recovers. |

No storage allocator can guarantee uninterrupted execution during arbitrary hardware, network and cloud failures. The release gates are work preservation, bounded resource use, exact-input recovery and an explicit blocked state when no placement can run safely.

## One project workflow across Mac and cloud

Keep one run ID from request through merge, including a move to an eligible cloud worker. Record the exact project revision, inputs, toolchain and approvals. Keep device connection, data availability, execution, verification and merge approval distinct.

| Screen | What the user sees |
|---|---|
| **Inbox** | Decisions requiring a person, such as a held file, a storage shortfall, a paid cloud run, or a merge review. Each item opens the exact run and shows what the decision does. |
| **Runs** | A continuous timeline from request to result. Show which revision is pinned, where the current step runs, where it is waiting, and which evidence is available. Uploads, queuing, retries and rechecks stay on the same run. |
| **Files** | One project browser with the same logical paths. Use Local, In cloud, Available offline and Held on Mac only where they help the user act. Pin a working set for offline use. Restore old versions to a separate copy and show download estimates for large restores. |
| **Project Settings** | Defaults for local or cloud placement, offline pins, retention, budgets and approval roles. Show protected and reclaimable bytes separately. |

### Example

A user requests **Run JoltArena tests**. MAGS pins the candidate Git commit, expanded LFS inputs, Unity version and package lock. The run starts on the Mac if the required Editor and scratch budget are available. Otherwise MAGS tries safe reclamation and configured scratch. An eligible cloud move shows the estimated transfer, wait and any cost decision.

The run moves through **Uploading inputs**, **Waiting for the assigned Editor**, **Running PlayMode**, and **Checks passed**. Successful upload parts and completed steps can be reused on restart. A merge review appears when the Mac or authorized service publishes a review bound to the current project and candidate revisions. Test reports and outputs stay attached to the same run. A person can open them on the phone, download larger evidence, pin it for offline use, or start a new run using selected outputs by reference.

### Expansion order

1. **Storage-aware runs.** Ship preflight and explicit waits. Improve placement estimates using measured disk use and time in transfer, queue and compute. Track repeated checks and workflows that stop without actionable explanations.
2. **Reusable artifacts and offline access.** Publish evidence, previews and approved assets from runs into the same Files browser. Support verified on-demand restore and selective offline pins.
3. **Policy-based cloud fallback.** Start with pinned, read-only verification through the existing worker queue. Expand to editing once inputs, licenses, privacy decisions, approval and publish evidence can survive the round trip. Keep explicit cost and bandwidth limits.
4. **Team review and reproducibility.** Share revision-bound run reviews and evidence bundles. Persist who approved a release or paid run. Let later work consume verified outputs with the named producer and original revision visible.

Keep routine storage out of separate navigation. When intervention is needed, give the user a single path from the blocked run to the relevant decision.
