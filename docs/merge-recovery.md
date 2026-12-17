# Merge recovery in MAGS 57

Open **Workflows → Merge blocked** on the desktop or **Review → the blocked workflow** in Companion. The desktop that owns the checkout handles repairs. A paused, cancelled, discarded, deleted or merged workflow cannot start recovery.

## What to do next

1. Choose **Inspect conflicts**. Files appear on the same page. Expand a filename to see the path and content IDs.
2. Choose **Fix with agent**. You can add context first or let the agent use the workflow, task graph, source and current branches. You can leave while it works. A queued request still needs to reach the desktop.
3. If the agent asks a question, reply with the behavior you want. A question cannot be applied. When a draft is ready, choose **Review proposed changes**. Each file shows which version is proposed and why. For local edits, the diff shows what the draft adds to the integrated task version. For a branch conflict, it shows changes from the current branch. Check any local files marked for backup only.
4. Use **Ask a question or request changes** to discuss or revise the draft. The proposal stays separate from your checkout until you confirm **Accept edits and recheck**. The desktop verifies the exact versions again, backs up uncommitted work before setting it aside, applies the reviewed resolution to the affected role or integration branch and runs normal integration checks. Both parent commits remain in Git. Completed tasks keep their progress.
5. Check any remaining blockers. A workflow can have several conflicting branches. Review the final merge separately after the checks pass. A completed QA task can still report a failed verdict.

## One review for overlapping task branches

**Fix with agent** checks every remaining completed task tip for the affected role in dependency order. MAGS builds a temporary comparison in the Git object database without moving a branch. For each overlap, the agent gets the source blob IDs from all contributing tasks and must supply an explicit decision or ask a question. Unresolved deletions, renames, binary files and protected Unity objects may need manual attention. A failed revision keeps the previous proposal available when the inputs still match.

A combined review lists its tasks. The code preview focuses on the files needing a decision. Clean changes also enter the candidate for compilation. If you are looking at an older single-task draft, choose **Rebuild with remaining tasks** to request a fresh combined proposal. This costs an agent turn. The pending proposal does not grant permission to apply the replacement.

On acceptance, MAGS checks the task audits, heads, checkout and proposed bytes again. The role receives one commit with all the original task parents. A different role, new branch changes or a final integration gate can still require another decision. MAGS never runs a completed task to resolve a merge.

## When completed roles conflict

After collecting each role’s tasks, MAGS merges the role branches into the workflow’s integration branch. If a QA branch overlaps with changes already accepted from another role, **Incoming role** identifies the source. The comparison shows the current integration on the left. Choose **Fix with agent** to prepare a proposal across the remaining conflicting roles. Review the file decisions before accepting them. Role and task branches stay intact.

Build 55 checks for saved empty conflict inspections at startup and restores the file list when it can reproduce the conflict from the current branches. Companion 54 can use the restored list. Companion 55 also labels the incoming role and distinguishes an incomplete response from a clean comparison. A previous QA verdict stays visible until fresh validation is available.

## When the project changed during a workflow

Build 56 checks the selected project branch after integrating the completed roles. If the branches diverged, MAGS brings the current project commit into the managed integration checkout before running the final checks. Your project checkout stays on its existing commit until you approve the merge. A conflict with the project is labelled `project-base`. For supported text files you can use **Fix with agent**, inspect the patch and request revisions. Project approval remains separate.

When you save project changes, MAGS invalidates the old approval. On launch and every 12 seconds while idle, it checks for new commits on the same project or integration branch. A clean checkout and preserved history let it update the integration and repeat the checks. A new diff gets a new approval. Changing branches, replacing history or editing the managed checkout requires review. Interrupted checks record their revisions so they can resume after reopening.

In Companion, open **Review** and select your workflow. **View checks and next steps** opens the report for that desktop. If the review is restricted, check the reason there. **Review changes and merge** appears when the owning desktop offers a verified diff. A changed branch, expired session or altered review invalidates approval.

Unrelated unstaged edits can stay in place when the integration already includes the target. Staged changes, overlapping edits and local files in the path of new files still prevent phone approval. Additions to recognized private role notes are disclosed by role, added lines and Git blob ID. Their contents stay on the desktop. Credential-like assignments are masked in the preview. An approval includes the entire identified commit, including the disclosed notes and masked lines. Inspect those on the desktop before approving if needed.

## Synced settings

On iPhone, tap the cloud icon and open **Desktop & cloud settings**. Use the selector at the top to choose a computer or **Cloud**. On desktop, save changes in Settings. Each computer publishes its supported settings to its paired workspaces. Machine settings apply across its projects. Changes on one computer do not set the same values on a different computer.

Companion saves each edit automatically. If the phone loses connectivity, it retains edits for that account and workspace and retries when it is active and connected. If the computer is offline, the cloud holds changes until that desktop reconnects. A pending value is shown separately from its confirmation. If an edit conflicts with a newer value, check the current value before changing it again. No paths, credentials, plug-in grants or command approval rules are synced.

**Cloud** settings belong to this workspace. **Pause new cloud jobs** stops the runner taking new project jobs. **Concurrent jobs** limits new starts within service capacity. Zero uses the service default. **Allow new cloud videos** controls new cloud render requests. Changes leave running work alone. The same controls appear in **Project sync** on desktop. Cloud settings do not enable paid execution, bypass approvals or change spending limits.

## Reading a proposal

Choose **Show code changes** from a proposed file. The left side is the task version for uncommitted edits, or the current role branch for branch conflicts. The right side is the agent’s proposed result. Switch between a unified view and two columns. The line numbers, highlighted words and change arrows help locate each edit. Use the file picker to compare other changes. Companion also has search, text size, wrapping and context controls. The preview is read-only. Go back to the review to ask a question, request changes or confirm the draft.

## Automatic conflict resolution

On the desktop that runs your workflows, open **Settings → Automation**, turn on **Auto-resolve new merge conflicts** and save. The setting starts off and applies to new scheduler conflicts across projects on that desktop. It can use provider credits and run project code in Unity. Use it with trusted projects. Existing reviews still require your decision.

For a supported task conflict or local edit, MAGS asks the agent for a draft, checks the exact source revisions and backs up local work before applying a verified repair. It reruns the integration checks and can address a different blocker on the next pass. It stops for questions, stale or repeating conflicts, missing evidence, failed QA, or permission and budget restrictions. Team approval rules still apply. No completed task is sent back to the scheduler.

An automatic review can combine source edits, handle a file modified on one branch and deleted on another, or select a complete existing version of a supported Unity asset. For Unity metadata, MAGS checks the established project GUID and looks for references to a discarded GUID before accepting the choice. It preserves both original commits. The agent cannot write new Unity object bytes through this operation.

When a proposed fix fails compilation or tests, MAGS can ask for one revised patch on the same revisions. It stops if that proposal repeats the same result. Refreshing the same conflict, restarting the app or tapping recheck again does not request another paid decision on unchanged inputs. Use **Add context** or **Fix with agent** to request a new decision. Unsupported paths, special Git entries, renames and changes over the review limit can require desktop resolution. The phone shows a reason and lists the paths it can safely disclose.

When **Autopilot** is enabled, successful integration lets the backlog continue. **Auto-merge into my project** controls the separate final merge. Leave that off to review the final result yourself.

## Unity progress

Automatic repair in a Unity project requires batch mode and a matching Editor. To check manual drafts too, turn on **Also run Unity compilation and tests on manual drafts before review** in **Settings → Automation**. MAGS creates a temporary project from the proposed sources and runs compilation, EditMode and PlayMode in order. Each stage updates the review. The check has no fixed overall time limit. Provider stalls, cancellation, Editor failures and changed inputs can still interrupt it. The owner keeps logs and XML under `.gamedev-studio/repair-checks/` in the project.

Missing cases, unexplained skips, incomplete reports and failing tests prevent automatic acceptance. [Deferred external checks](execution-evidence.md#what-deferred-means) appear separately and allow review to continue. You can still inspect a manual proposal and its evidence. These checks cover the proposed task combination. Final integration checks and project-specific acceptance such as independent multiplayer, target hardware or visual QA remain separate.

## Other options

* **Refresh** downloads the latest report. **Recheck merge** checks the completed commits without authorizing edits, starting another task or granting final approval.
* **More options → Prepare a backup without an agent** proposes setting the local edits aside. This requires confirmation and keeps those edits separately for recovery. Use **Fix with agent** if you want compatible edits combined into the result.
* **More options → Second opinion** asks another online desktop or a cloud reviewer for advice. A cloud job receives a bounded list of filenames and categories and the synced checkpoint. Its report appears with cloud tasks. It can incur usage. Only the owning desktop applies repairs.
* The review syncs file identifiers, proposed text diffs, explanations and recent conversation to the paired workspace. The model can inspect relevant source under the configured agent permissions. Avoid putting secrets in feedback. MAGS keeps the edit instructions on the owning desktop and rebuilds the proposed bytes before applying. Protected Unity files, binary conflicts, staged changes and oversized or ambiguous replacements can require local attention.
* To inspect a recovery backup, run `git show --stat <commit>`. To recover into a separate folder, use `git worktree add --detach <new-folder> <commit>`. The backup is retained under `refs/mags/recovery/<workflow>/<commit>` and in a named stash.
* If a request is interrupted, reconnect and inspect again. Changes to files, branch tips, workflow state or the paired session can invalidate a review. A failed revision may leave the earlier draft available. Check its contents again before accepting.
