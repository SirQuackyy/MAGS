# Merge recovery in MAGS 51

Open **Workflows → Merge blocked** on the desktop or **Review → the blocked workflow** in Companion. The desktop that owns the checkout handles repairs. A paused, cancelled, discarded, deleted or merged workflow cannot start recovery.

## What to do next

1. Choose **Inspect conflicts**. Files appear on the same page. Expand a filename to see the path and content IDs.
2. Choose **Fix with agent**. You can add context first or let the agent use the workflow, task graph, source and current branches. You can leave while it works. A queued request still needs to reach the desktop.
3. If the agent asks a question, reply with the behavior you want. A question cannot be applied. When a draft is ready, choose **Review proposed changes**. Each file shows which version is proposed and why. For local edits, the diff shows what the draft adds to the integrated task version. For a branch conflict, it shows changes from the current branch. Check any local files marked for backup only.
4. Use **Ask a question or request changes** to discuss or revise the draft. The proposal stays separate from your checkout until you confirm **Accept edits and recheck**. The desktop verifies the exact versions again, backs up uncommitted work before setting it aside, applies the reviewed resolution to the role branch and runs normal integration checks. Both parent commits remain in Git. Completed tasks keep their progress.
5. Check any remaining blockers. A workflow can have several conflicting branches. Review the final merge separately after the checks pass. A completed QA task can still report a failed verdict.

## Other options

* **Refresh** downloads the latest report. **Recheck merge** checks the completed commits without authorizing edits, starting another task or granting final approval.
* **More options → Prepare a backup without an agent** proposes setting the local edits aside. This requires confirmation and keeps those edits separately for recovery. Use **Fix with agent** if you want compatible edits combined into the result.
* **More options → Second opinion** asks another online desktop or a cloud reviewer for advice. A cloud job receives a bounded list of filenames and categories and the synced checkpoint. Its report appears with cloud tasks. It can incur usage. Only the owning desktop applies repairs.
* The review syncs file identifiers, proposed text diffs, explanations and recent conversation to the paired workspace. The model can inspect relevant source under the configured agent permissions. Avoid putting secrets in feedback. MAGS keeps the edit instructions on the owning desktop and rebuilds the proposed bytes before applying. Protected Unity files, binary conflicts, staged changes and oversized or ambiguous replacements can require local attention.
* To inspect a recovery backup, run `git show --stat <commit>`. To recover into a separate folder, use `git worktree add --detach <new-folder> <commit>`. The backup is retained under `refs/mags/recovery/<workflow>/<commit>` and in a named stash.
* If a request is interrupted, reconnect and inspect again. Changes to files, branch tips, workflow state or the paired session can invalidate a review. A failed revision may leave the earlier draft available. Check its contents again before accepting.
