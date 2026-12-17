# MAGS Companion for iPhone

Build 74 brings the project inbox and the focused review screens into one workspace. The design uses the project's real tasks, files and devices. An unavailable preview or missing result stays unavailable.

## A quick tour

| To do this | Start here | What to expect |
| --- | --- | --- |
| Inspect a new asset | Inbox → Review asset | Rotate a supported model, switch angles, compare revisions, inspect the task graph or open the output. The confirmation shows the Mac, branch, paths and impact of import. |
| Request a change | Review asset → Request changes | Explain the change. Rejecting an asset is a separate decision. |
| Start work | + → New work | Attach a file, choose planning or a direct cloud task, and check the destination before sending. A Mac can show conflicting work on another project. |
| See all work | Runs → All | One row per run combines the saved project record with live progress. Use Active for ongoing work, Review for decisions, Issues for blocked, failed or paused work and History for finished work. Search by title, computer or status. |
| Check a problem | Runs → Issues | Open the affected run and choose Actions at the top right. Review any failure, retry and recovery options there. Use the account recovery link for saved worker results. |
| Plan later | Runs → Backlog | Add an idea, change its priority or start planning. Backlog is separate from work that already has a run. |
| Check a plan | Runs → Review → a plan | Read the ordered steps and dependencies, open details, ask for a revision or confirm approval. |
| Follow progress | Runs → a run | Select a node in Tasks. Activity filters to that task. The conversation and chronological timeline use the same underlying events. |
| Message the person or agent doing the work | Activity → a running task | The paperclip references a specific project file. A compatible Mac must still have an active turn for that task. A message cannot authorize a purchase, start a new turn, or approve a plan. |
| Review a merge | Runs → Review → a completed run → Changes | Check the reported results, follow a blocker or open the verified change set. Select a text file, then Show code changes. Switch files, wrap lines or comment on that revision. |
| Recover a connection | Project options → Connections | Check the last sync, paired Macs and unconfirmed requests. Check the receipt before starting the same work again. Removing an entry from phone history does not cancel work. |
| Find something | Search in the project header | Search the current project across runs, jobs, files, tools and requests. Use the local search on Runs and Tools to narrow the results. |
| Set up frequently used tools | Tools → Edit | Choose and order pins. Use the availability filter to narrow the list. Tools keeps access to panels, jobs and artifacts, and the shared library. |
| Explore project files | Files → Browse | Change the display, navigate folders, look at previews or inspect Changes and History. |
| Set up this iPhone | Project options → Customize | Set the starting tab, color scheme, list spacing, previews, log expansion, graph, grid and wrapping. Reset restores the view preferences. |

Studio appearance uses light project pages and dark review pages. System, Light and Dark override it. The tab bar preserves a separate navigation history for each destination. The plus button opens a sheet and keeps the current place.

## What gets saved

- Request history uses a protected local file under the existing account and project journal. It keeps the request identifier, brief title, fingerprint, destination and last known status. A pending request is never automatically submitted again.
- Asset comparison needs two verified versions opened on this phone. The previous version is available only while its project objects remain accessible. Comparison does not reconstruct an unseen version.
- Change comments sync to the current account and project, scoped to the Mac, immutable review manifest and file change. They are separate from task instructions and GitHub review comments.
- A queued message is awaiting a Mac receipt. A confirmed message means the active turn accepted the instruction. Completion is reported separately in Activity.
- Results marked deferred still need the named checks. Older desktops can report a combined result. Companion never infers separate passing Unity stages from an aggregate.

## Compatibility and verification

Build the mobile project with Xcode using the MAGSCompanion scheme. The new desktop message path requires both the updated Studio host and its matching workflow bridge. The relay must support the message and comment operations. Older bridges can still handle their existing requests. The phone offers task messaging only when the Mac advertises support. The running desktop rechecks the task revision, pause state, thread and expected turn before delivery.

The simulator-only launch argument `--check-workspace` selects in-memory sample data. It has no production credentials. The UI test target navigates the sample workspace without approving, importing or submitting work. The test fixture is excluded from iPhone builds.

For release acceptance, use a test project on a registered iPhone and paired Mac. Check VoiceOver reading order, large text, rotation, reduced motion, device reconnect and account changes. Confirm that abandoning an import changes nothing. Try a changed task before sending, a dropped receipt, a stale review, a deferred check and a blocked merge. Inspect the resulting Mac and project state before treating any remote action as complete.
