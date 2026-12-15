# Companion 43 and desktop recovery

## Find a workflow

Open **Workflows** and check the desktop name and four-character identifier. Each desktop publishes an independent feed in its paired workspace. The full feed identifier and the workflow ID identify a run. A Mac that misses its 75-second heartbeat window is offline. The last reported task can still be visible under that Mac.

**Recent activity** shows the latest 100 events retained for 14 days in the current workspace. Companion checks in while open. A phone becomes inactive after two minutes without a check-in, which also happens when iOS suspends it. Notification preferences are per phone. Touch and hold an alert to open the relevant decision or recent activity. Apple can delay alerts. Review the current status in MAGS before acting.

## Open a project on another desktop or in a second window

Each updated desktop lets one local MAGS process run a project at a time. A second process waits for the first to release the project. You can open a different project while it waits. The operating system releases the lock when the owner exits, including after a crash. Leave the scheduler.lock file in place. Each desktop can still run its own local projects in the same cloud workspace.

When upgrading from an older desktop, pause the workflow and wait for its workers to finish saving before switching. An older paired adapter can signal active work, but an old offline app has no project lock. Do not start a second copy against an offline legacy workspace while it is running tasks. Resume in the updated app to schedule only unfinished tasks whose dependencies are ready.

## Continue an interrupted task

1. If MAGS exits while its adapter is connected, the adapter checks the last observed attempt against the desktop database. It pauses matching workers and reports them to the service. Sleep or loss of connectivity alone does not authorize a second worker.
2. From **Workflows → Interrupted tasks and cloud pickups**, choose the source Mac, review the task brief and confirm **Pick up in cloud**. The cloud can see the shared project checkpoint. Unpublished edits in a Mac worktree remain local. A missing prerequisite should be reported before further work.
3. The first phone reserves a single job for that attempt. A second phone or a retry after a lost reply gets the same job. The desktop reclaims unreserved tasks on reconnect. Reserved tasks stay paused on the Mac.
4. Review any cloud files and reconcile local edits before selecting **Return**. The desktop continues the interrupted step. Cloud completion by itself does not approve a merge or mark a desktop dependency satisfied.

If the Mac and adapter both stop abruptly, reopen MAGS and check the last checkpoint. A process that never reported its exit cannot offer a verified pickup. Resolve any sign-in or project conflict shown in Project sync. A deliberate disconnect requires connecting again.

## Move work to a Mac

For a failed or safely cancelled project job, open its details and choose **Send to desktop**. Review the source and select an online local-first desktop. That desktop prepares a plan for approval and can use configured cloud tools for supported operations it cannot run locally. For queued jobs, cancel and wait for confirmation before transferring. Inspect any uncertain results and retained files first.

## Parallel execution

Independent tasks use distinct worker sessions, subject to the configured worker limit. A role with independent tasks gets separate worktrees. Local workers exchange short notes under the ignored `Library/MAGS-Team` directory. When the scheduler assigns a mailbox, the worker can write its own `outbox.txt` and read its peers’ notes from `inbox.json`. The inbox and other Library files remain protected. Neither file is eligible for integration. Dependencies and asset approvals gate consumers. The merge queue checks each task’s own files before integrating branches. On a conflict, preserve the task commits, reconcile the changes, then retry merge checks. Completed tasks do not need another run.

## Pause, resume and review a workflow

Use Workflows on a desktop or select the workflow under its owning desktop on the phone. Install the matching desktop and service adapter on each computer. The controls work through the selected desktop's current session. An offline computer keeps its saved state until it reconnects. A phone request is pending until that computer acknowledges it.

* **Pause workflow** stops new assignments and asks active task workers to stop and save. Wait for Paused before closing. Pausing a single task leaves independent branches available. A result that finished during the pause is retained.
* **Resume workflow** uses the scheduler in the version currently open. After upgrading, quit and reopen MAGS before resuming. The scheduler reads saved task states and dependencies, skips completed work and starts eligible workers up to the configured limit. An interrupted turn can continue from its checkout and checkpoint. An individual pause stays in force until **Resume task**. Cloud pickup, review and budget holds have separate controls.
* Open a task to read its assignment, dependencies, latest saved result or error, and available checkpoints. Older runs may have no saved summary. Review each task's result separately from the final workflow merge.
* **Cancel workflow** stops unfinished tasks. Once the workers stop, use **Delete** to remove the entry from desktop and synced history. Failed workflows with no active tasks can be removed directly. These operations preserve project files, Git history, recovery records and usage accounting. Deletion clears the list and does not reclaim Git worktree space.

## When a desktop appears busy

Check the task detail and the latest worker activity. MAGS can be preparing dependency branches before a worker thread starts. On updated desktops, automatic merges keep the Unity resolver inside MAGS. They combine role notes only when both workers appended independent entries. Conflicting edits to earlier notes and genuine asset conflicts still require review. To keep temporary test metadata out of new commits, MAGS skips untracked default Unity test sidecars only when no corresponding scene exists.

A native credential prompt for an optional tool can stay open during recovery. After a short wait MAGS continues scheduling work and leaves that prompt for the owner. If a running tool session was started while credentials were locked, that tool can require a new session after unlocking. Signing in to Codex and connecting the desktop to Companion are separate from unlocking media providers.

New Unity worktrees restore locally cached Git LFS files under `Assets` and `Packages` before their first import. This step leaves reused worktrees alone and requires Git LFS. Missing objects still require a fetch from the project’s configured LFS server.
