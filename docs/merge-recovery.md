# Merge recovery in MAGS 50

Open **Workflows → Merge blocked** on the desktop or **Review → the blocked workflow** in Companion. Recovery is available for finished, approved, blocked workflows on the paired desktop. A paused, cancelled, discarded, deleted or already merged workflow cannot start recovery.

## What to do next

1. Tap **Inspect conflicts**. The comparison opens in place. Search by filename, or expand a row to see its path and content IDs.
2. Choose **Fix with agent** to get a proposal. The owning desktop handles the request. You can leave the page while it works. A queued request still needs to reach the desktop, and an accepted request can still be running.
3. If the agent offers a repair, choose **Review proposed changes** and check each file before confirming. If it flags unique edits, choose **Review files** instead. Combine any edits you need in the working folder on the owning desktop before rechecking.
4. After checks pass, review the final merge separately. Expand **Completed tasks** to read any failed QA verdict.

## Other options

* The **Refresh** button downloads the newest published report. **Recheck merge** repeats the integration checks against the completed task commits. It cannot start another task, reset attempts, or grant final approval.
* **Inspect conflicts** compares the owning checkout with task branches. The phone gets relative filenames, content identifiers, comparison categories and review status. Raw local logs, uncommitted source text, absolute paths and arbitrary Git commands stay out of the repair protocol. Multiple task versions are labelled separately.
* **Fix with agent** starts a separate read-only reviewer. For uncommitted work, a proposed backup plan sets edits aside so the completed branches can be checked. Use **More options → Prepare a backup without an agent** if you already know the edits should be set aside. The backup requires confirmation. The agent may recommend manual review when edits look unique. Backing up these files keeps them available for later reconciliation. It does not integrate their contents.
* For supported text conflicts between completed task branches, the agent can propose one of the two existing versions for each affected file. Review the choices before applying. MAGS retains both parent commits and runs the normal branch audit and merge gates. If changes need to be combined within a file, the agent should request manual editing. Unity object files, binary merges, staged changes, private paths and oversized inputs require local attention.
* **More options → Second opinion** lets you consult another online desktop or a cloud reviewer. Another desktop reviews the comparison. A cloud job receives a bounded list of filenames and categories and the synced checkpoint. Its report appears with the cloud tasks. It can incur usage. Only the owning desktop can change its checkout. A second opinion is advisory.
* A reviewed backup lives under `refs/mags/recovery/<workflow>/<commit>` in the project repository. The backup commit contains tracked edits, additions and deletions. Git also records a named stash. To inspect a backup use `git show --stat <commit>`. To recover into a separate folder use `git worktree add --detach <new-folder> <commit>`. Compare it before applying changes back to active work.
* Interrupted requests keep recorded progress and reviewed backups. Inspect again after reconnecting. If Git state, file content, task status or the paired session changed, load a new comparison. A repair never grants final merge approval.
* Push delivery uses the paired account's review, failure and activity preferences. Successful checks and remaining blockers are distinct from final QA acceptance. A completed QA task can still report a failed verdict.
