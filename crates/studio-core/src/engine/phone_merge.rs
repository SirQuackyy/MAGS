//! A paired phone can approve an exact, clean local merge after the normal merge
//! queue. The phone sends a digest, never a ref, path, patch or Git arguments.
use super::*;
use crate::worktree::{git, integration_branch};
use anyhow::ensure;
use git2::{Delta, FileMode, Repository, RepositoryState};
use serde::Serialize;
use std::path::Path;

const LIMIT: usize = 1500000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileChange {
    path: String,
    status: &'static str,
    before: Option<String>,
    after: Option<String>,
    bytes: u64,
    patch: Option<String>,
    binary: bool,
    insertions: usize,
    deletions: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Offer {
    id: String,
    title: String,
    branch: String,
    base: String,
    head: String,
    source: String,
    checked: i64,
    tasks: usize,
    qa: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checks: Option<Vec<super::merge_checks::Check>>,
    files: Vec<FileChange>,
}

fn encode(plan: &Offer) -> Result<String> {
    let body = serde_json::to_string(plan)?;
    ensure!(body.len() <= LIMIT, "Review a large change on the Mac");
    Ok(body)
}

fn branch_head(repo: &Repository, idea: &str) -> Result<String> {
    Ok(repo
        .find_reference(&format!("refs/heads/{}", integration_branch(idea)))?
        .peel_to_commit()?
        .id()
        .to_string())
}

fn clean(root: &Path, repo: &Repository) -> Result<()> {
    ensure!(
        repo.state() == RepositoryState::Clean && !repo.is_bare() && !repo.is_worktree(),
        "Finish the current Git operation on Mac"
    );
    // Users who configured merge checks must keep their normal local hook flow.
    for name in ["pre-merge-commit", "prepare-commit-msg", "commit-msg"] {
        let hook = git(root, &["rev-parse", "--git-path", &format!("hooks/{name}")])?;
        ensure!(
            !root.join(hook.trim()).exists(),
            "Run configured Git hooks on Mac"
        );
    }
    // CLI applies the repo's actual LFS clean filter. Inspect both the index and worktree.
    ensure!(
        git(
            root,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "--untracked-files=no"
            ]
        )?
        .is_empty(),
        "Save local edits on Mac first"
    );
    Ok(())
}

fn changes(
    root: &Path,
    repo: &Repository,
    base: git2::Oid,
    head: git2::Oid,
) -> Result<Vec<FileChange>> {
    let old = repo.find_commit(base)?.tree()?;
    let new = repo.find_commit(head)?.tree()?;
    let mut options = git2::DiffOptions::new();
    options.max_size(2 * 1024 * 1024).context_lines(3);
    let diff = repo.diff_tree_to_tree(Some(&old), Some(&new), Some(&mut options))?;
    ensure!(
        (1..=600).contains(&diff.deltas().len()),
        "No changes or too many files"
    );
    let mut files = Vec::new();
    let mut budget = LIMIT;
    let mut paths = std::collections::HashSet::new();
    for (i, d) in diff.deltas().enumerate() {
        let status = match d.status() {
            Delta::Added => "added",
            Delta::Deleted => "deleted",
            Delta::Modified => "modified",
            _ => bail!("Resolve special changes on Mac"),
        };
        let file = if d.status() == Delta::Deleted {
            d.old_file()
        } else {
            d.new_file()
        };
        let path = file
            .path()
            .and_then(Path::to_str)
            .context("Invalid Git path")?;
        ensure!(
            path.len() <= 500
                && !path.contains('\\')
                && !path.chars().any(char::is_control)
                && path
                    .split('/')
                    .all(|p| !p.is_empty() && !p.starts_with('.'))
                && paths.insert(path.to_lowercase()),
            "Unsafe paths"
        );
        for side in [d.old_file(), d.new_file()] {
            ensure!(
                matches!(side.mode(), FileMode::Unreadable | FileMode::Blob),
                "Links, executable files and submodules require the Mac"
            );
        }
        if d.status() == Delta::Added {
            ensure!(
                matches!(std::fs::symlink_metadata(root.join(path)),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                "An untracked or ignored file is in the way"
            );
        }
        for dir in root
            .join(path)
            .ancestors()
            .skip(1)
            .take_while(|p| *p != root)
        {
            if let Ok(meta) = std::fs::symlink_metadata(dir) {
                ensure!(
                    meta.is_dir() && !meta.is_symlink(),
                    "Cannot merge through a link"
                )
            }
        }
        let before = (!d.old_file().id().is_zero()).then(|| d.old_file().id().to_string());
        let after = (!d.new_file().id().is_zero()).then(|| d.new_file().id().to_string());
        let bytes = repo.odb()?.read_header(file.id())?.0 as u64;
        let (patch, insertions, deletions, binary) = match git2::Patch::from_diff(&diff, i)? {
            Some(mut patch) if !patch.delta().flags().is_binary() => {
                let (_, plus, minus) = patch.line_stats()?;
                let bytes = patch.to_buf()?;
                ensure!(bytes.len() <= budget, "Review large changes on Mac");
                budget -= bytes.len();
                (
                    Some(std::str::from_utf8(&bytes)?.to_owned()),
                    plus,
                    minus,
                    false,
                )
            }
            _ => (None, 0, 0, true),
        };
        files.push(FileChange {
            path: path.to_owned(),
            status,
            before,
            after,
            bytes,
            patch,
            binary,
            insertions,
            deletions,
        });
    }
    Ok(files)
}

impl Studio {
    pub(super) fn phone_pin(&self, idea: &str) -> Result<String> {
        let repo = Repository::open(&self.paths.root)?;
        let branch = repo.head()?;
        ensure!(branch.is_branch(), "Detached HEAD");
        let base = branch.peel_to_commit()?.id().to_string();
        Ok(serde_json::to_string(&(
            branch.shorthand().context("Invalid branch")?,
            base,
            branch_head(&repo, idea)?,
        ))?)
    }

    fn merge_offer(&self, idea: &str) -> Result<Offer> {
        ensure!(
            !idea.is_empty()
                && idea.len() <= 128
                && idea
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
            "Invalid workflow"
        );
        let row = self.db.idea(idea)?.context("Unknown workflow")?;
        let checked = self
            .db
            .meta_get(&format!("merge-done:{idea}"))?
            .context("Checks still running")?;
        ensure!(self.db.meta_get(&format!("merge-blocked:{idea}"))?.is_none()
                && !self.db.manually_paused(idea,None)?
                && self.db.meta_get(&format!("mags-cancelled:{idea}"))?.is_none()
                && self.db.meta_get(&format!("mags-deleted:{idea}"))?.is_none(), "Workflow blocked or paused");
        let pin = self.phone_pin(idea)?;
        ensure!(
            self.db.meta_get(&format!("phone-merge-pin:{idea}"))?
                == Some(format!("{checked}:{pin}")),
            "Branches changed since the checks"
        );
        ensure!(
            row.gate == GateState::Approved
                && self.db.meta_get(&main_merge_key(idea))?.is_none()
                && self
                    .db
                    .meta_get(&format!("main-merge-undone:{idea}"))?
                    .is_none()
                && self.db.meta_get(&format!("discarded:{idea}"))?.is_none(),
            "Inactive workflow"
        );
        // Owner override is local only. A phone must never act as a team reviewer.
        if self.team_settings().enabled && !self.is_quick_edit(idea) {
            ensure!(
                self.team_feature_pr(idea)
                    .is_some_and(|r| r.approved() && r.override_ms.is_none()),
                "Team approval required"
            );
        }
        let tasks = self.db.tasks(idea)?;
        ensure!(
            !tasks.is_empty() && tasks.iter().all(|(n, _, _)| n.status == TaskStatus::Done),
            "Open or failed tasks"
        );
        ensure!(
            !self.db.review_items(None)?.iter().any(|r| r.idea_id == idea
                && matches!(r.status, ReviewStatus::Pending | ReviewStatus::SentBack)),
            "Resolve pending reviews first"
        );
        let qa = tasks
            .iter()
            .filter(|(n, _, _)| n.role == Role::QaTelemetry)
            .map(|(n, _, s)| {
                s.clone()
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or_else(|| n.title.clone())
            })
            .collect();
        let (branch, base, head): (String, String, String) = serde_json::from_str(&pin)?;
        ensure!(
            !branch.starts_with("studio/") && branch.len() <= 180,
            "Use the game branch"
        );
        let root = &self.paths.root;
        let repo = Repository::open(root)?;
        let (b, h) = (git2::Oid::from_str(&base)?, git2::Oid::from_str(&head)?);
        ensure!(
            repo.graph_descendant_of(h, b)?,
            "Resolve diverged branches on Mac"
        );
        clean(root, &repo)?;
        let files = changes(root, &repo, b, h)?;
        let title = row.blueprint.map(|b| b.title).unwrap_or(row.title);
        ensure!(
            !title.trim().is_empty() && title.len() <= 400 && !title.chars().any(char::is_control),
            "Invalid title"
        );
        Ok(Offer {
            id: idea.to_owned(),
            title,
            branch,
            base,
            head,
            source: integration_branch(idea),
            checks: self.checks_for_offer(idea,&checked,&pin),
            checked: checked.parse()?,
            tasks: tasks.len(),
            qa,
            files,
        })
    }

    pub fn phone_merges(&self) -> Value {
        let mut local = 0;
        let mut items = Vec::new();
        let mut remaining = 2200000;
        let ideas=self.db.with(|c|{
            let mut q=c.prepare("SELECT i.id FROM ideas i JOIN meta m ON m.key='merge-done:'||i.id WHERE i.gate='approved' AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN ('main-merge:'||i.id,'discarded:'||i.id,'main-merge-undone:'||i.id)) ORDER BY i.seq DESC LIMIT 1000")?;
            let ids=q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        }).unwrap_or_default();
        for (index, id) in ideas.into_iter().enumerate() {
            if self.main_merge_commit(&id).is_some() {
                continue;
            }
            if index < 16 && items.len() < 6 {
                if let Ok(body) = self.merge_offer(&id).and_then(|plan| encode(&plan)) {
                    let size = body.len();
                    if size <= remaining {
                        remaining -= size;
                        items.push(json!({"id":id,"body":body}));
                        continue;
                    }
                }
            }
            local += 1;
        }
        json!({"items":items,"local":local})
    }
}

impl Studio {
    pub(super) fn approve_phone_merge(
        &self,
        idea: &str,
        expected: &str,
        ticket: &str,
    ) -> Result<()> {
        if self.db.meta_get(ticket)?.is_some() {
            return Ok(());
        }
        let plan = match self.merge_offer(idea) {
            Ok(plan)
                if encode(&plan).is_ok_and(|v| crate::phone_assets::digest(&v) == expected) =>
            {
                plan
            }
            _ => {
                self.db.meta_set(ticket, "stale")?;
                return Ok(());
            }
        };
        self.team_merge_check(idea)?;
        let root = &self.paths.root;
        let title = plan.title.clone();
        let message = format!("Merge {title} ({idea}) from MAGS");
        let record = self
            .db
            .commit_phone_merge(idea, &title, plan.checked, ticket, || {
                // Construct a two-parent commit with exactly the reviewed tree.
                // Git may only fast-forward to that commit. It cannot auto-resolve
                // a changed base, include the index, or overwrite an ignored file.
                let repo = Repository::open(root)?;
                let tree = repo
                    .find_commit(git2::Oid::from_str(&plan.head)?)?
                    .tree_id()
                    .to_string();
                let mut args = gitops::identity_args(root);
                args.extend([
                    "commit-tree",
                    &tree,
                    "-p",
                    &plan.base,
                    "-p",
                    &plan.head,
                    "-m",
                    &message,
                ]);
                let prepared = git(root, &args)?.trim().to_owned();
                let commit = repo.find_commit(git2::Oid::from_str(&prepared)?)?;
                ensure!(
                    commit.tree_id().to_string() == tree
                        && commit.parent_count() == 2
                        && commit.parent_id(0)?.to_string() == plan.base
                        && commit.parent_id(1)?.to_string() == plan.head,
                    "Unexpected merge commit"
                );
                clean(root, &repo)?;
                let branch = repo.head()?;
                ensure!(
                    branch.is_branch()
                        && branch.shorthand()? == plan.branch
                        && branch.peel_to_commit()?.id().to_string() == plan.base
                        && branch_head(&repo, idea)? == plan.head,
                    "Review changed branches"
                );
                let mut args = gitops::identity_args(root);
                args.extend([
                    "merge",
                    "--ff-only",
                    "--no-edit",
                    "--no-autostash",
                    "--no-overwrite-ignore",
                    &prepared,
                ]);
                git(root, &args)?;
                ensure!(
                    repo.head()?.peel_to_commit()?.id().to_string() == prepared,
                    "Merge not applied"
                );
                Ok(prepared)
            })?;
        if let Some(commit) = record {
            // Keep this action local and exact. The desktop's normal follow-ups
            // can add a separate decision-record commit and post a GitHub comment.
            self.mark_merged_docs_stale(idea, &title);
            self.toast(
                "Merged from Companion",
                &format!("{title} — use Undo merge on this Mac to revert it."),
            );
            let message = format!("merged into your branch ({})", &commit[..8]);
            self.log(Level::Info, "git", format!("{idea}: {message}"));
            self.emit(StudioEvent::MainMerge {
                idea: idea.into(),
                ok: true,
                message,
                commit: Some(commit),
                undone: false,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::TaskNode;
    use crate::worktree::{commit_all, tests::init_repo};
    use std::fs;
    const SCRIPT: &str = "Assets/_Project/Scripts/A.cs";
    const EXTRA: &str = "Assets/_Project/Scripts/Orchard.cs";

    async fn fixture() -> (tempfile::TempDir, Arc<Studio>, String) {
        let dir = init_repo();
        fs::write(
            dir.path().join(".gitignore"),
            "/worktrees/\n/.gamedev-studio/\n/Library/\n/_Staging/\n",
        )
        .unwrap();
        commit_all(dir.path(), "ignore local state").unwrap();
        let (tx, _rx) = crate::events::channel();
        let studio = Studio::open(dir.path(), StudioConfig::default(), tx)
            .await
            .unwrap();
        let id = studio
            .db
            .create_idea(
                "Collect ten pears",
                "A ten-pear round",
                "Full-Feature",
                None,
            )
            .unwrap();
        studio.db.set_gate(&id, GateState::Approved).unwrap();
        let task = TaskNode {
            id: "review".into(),
            title: "Verified ten pears".into(),
            detail: String::new(),
            deps: vec![],
            consumes_assets: vec![],
            attempts: 1,
            status: TaskStatus::Done,
            role: Role::QaTelemetry,
        };
        studio.db.save_tasks(&id, &[task], None).unwrap();
        let wt = studio.worktrees.ensure_integration(&id).unwrap();
        fs::write(
            wt.path.join(SCRIPT),
            "class A { public const int Goal = 10; }\n",
        )
        .unwrap();
        fs::write(wt.path.join(EXTRA), "class Orchard {}\n").unwrap();
        commit_all(&wt.path, "ten pears").unwrap();
        let at = crate::db::now_ms();
        let pin = studio.phone_pin(&id).unwrap();
        studio
            .db
            .meta_set(&format!("phone-merge-pin:{id}"), &format!("{at}:{pin}"))
            .unwrap();
        studio
            .db
            .meta_set(&format!("merge-done:{id}"), &at.to_string())
            .unwrap();
        (dir, studio, id)
    }

    #[tokio::test]
    async fn desktop_review_rejects_moved_source_target_and_replaced_gate() {
        let (dir, s, id) = fixture().await;
        let target = s.checked_merge_target(&id).unwrap();
        assert_eq!(s.review_diff(&id).unwrap().head, target.head);
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        fs::write(wt.path.join(EXTRA), "class ChangedAfterReview {}").unwrap();
        commit_all(&wt.path, "changed after review").unwrap();
        assert!(s.merge_to_main(&id).is_err());
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        assert!(!dir.path().join(EXTRA).exists());
        let new_check = target.checked_ms + 1;
        let pin = s.phone_pin(&id).unwrap();
        s.db.meta_set(
            &format!("phone-merge-pin:{id}"),
            &format!("{new_check}:{pin}"),
        )
        .unwrap();
        s.db.meta_set(&format!("merge-done:{id}"), &new_check.to_string())
            .unwrap();
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        let current = s.checked_merge_target(&id).unwrap();
        fs::write(dir.path().join("Another.txt"), "human edit").unwrap();
        commit_all(dir.path(), "move target").unwrap();
        assert!(s.merge_reviewed_target(&id, &current).is_err());
        assert!(!dir.path().join(EXTRA).exists());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn desktop_review_applies_the_displayed_commit_and_can_revert() {
        let (dir, s, id) = fixture().await;
        let target = s.checked_merge_target(&id).unwrap();
        s.merge_reviewed_target(&id, &target).unwrap();
        let repo = Repository::open(dir.path()).unwrap();
        // Capturing a decision can add a documentation commit after the merge.
        let recorded = git2::Oid::from_str(&s.main_merge_commit(&id).unwrap()).unwrap();
        let merge = repo.find_commit(recorded).unwrap();
        let tip = repo.head().unwrap().peel_to_commit().unwrap().id();
        assert!(tip == recorded || repo.graph_descendant_of(tip, recorded).unwrap());
        assert_eq!(merge.parent_id(0).unwrap().to_string(), target.base);
        assert_eq!(merge.parent_id(1).unwrap().to_string(), target.head);
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        s.undo_merge(&id).unwrap();
        assert!(!dir.path().join(EXTRA).exists());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn reviewed_merge_is_bound_to_both_commits_and_undo_works() {
        let (dir, s, id) = fixture().await;
        let plan = s.merge_offer(&id).unwrap();
        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.qa, vec!["Verified ten pears"]);
        assert!(plan.files[0]
            .patch
            .as_ref()
            .unwrap()
            .contains("+class A { public const int Goal = 10; }"));
        let body = encode(&plan).unwrap();
        let pending = s.phone_merges();
        assert_eq!(pending["items"][0]["body"], body);
        let hash = crate::phone_assets::digest(&body);
        s.approve_phone_merge(&id, &"e".repeat(64), "stale")
            .unwrap();
        assert_eq!(s.db.meta_get("stale").unwrap().as_deref(), Some("stale"));
        assert!(!dir.path().join(EXTRA).exists());
        for _ in 0..2 {
            s.clone()
                .companion_request(
                    "test".into(),
                    "merge".into(),
                    String::new(),
                    id.clone(),
                    hash.clone(),
                )
                .await
                .unwrap();
        }
        let head = s.main_merge_commit(&id).unwrap();
        assert_eq!(
            s.db.meta_get("mags-desktop-run:test").unwrap().as_deref(),
            Some("started")
        );
        assert_eq!(
            git(dir.path(), &["show", "--format=%P", "-s", "HEAD"])
                .unwrap()
                .trim(),
            format!("{} {}", plan.base, plan.head)
        );
        assert_eq!(
            git(dir.path(), &["rev-parse", "HEAD"]).unwrap().trim(),
            head
        );
        assert!(dir.path().join(EXTRA).exists());
        assert_eq!(s.phone_merges()["items"], json!([]));
        s.undo_merge(&id).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(SCRIPT)).unwrap(),
            "class A {}\n"
        );
        assert!(!dir.path().join(EXTRA).exists());
        assert!(s.merge_offer(&id).is_err());
    }

    #[tokio::test]
    async fn protect_local_edits_untracked_files_and_failed_tasks() {
        let (dir, s, id) = fixture().await;
        let body = encode(&s.merge_offer(&id).unwrap()).unwrap();
        let hash = crate::phone_assets::digest(&body);
        let root = dir.path();
        fs::write(root.join(SCRIPT), "unsaved").unwrap();
        s.approve_phone_merge(&id, &hash, "dirty").unwrap();
        assert_eq!(fs::read_to_string(root.join(SCRIPT)).unwrap(), "unsaved");
        assert_eq!(s.db.meta_get("dirty").unwrap().as_deref(), Some("stale"));
        fs::write(root.join(SCRIPT), "class A {}\n").unwrap();
        fs::write(root.join(EXTRA), "untracked").unwrap();
        s.approve_phone_merge(&id, &hash, "untracked").unwrap();
        assert_eq!(fs::read_to_string(root.join(EXTRA)).unwrap(), "untracked");
        fs::remove_file(root.join(EXTRA)).unwrap();
        assert!(s.merge_offer(&id).is_ok());
        s.db.set_task_status(&id, "review", TaskStatus::Failed)
            .unwrap();
        s.approve_phone_merge(&id, &hash, "failed").unwrap();
        assert!(!root.join(EXTRA).exists());
        assert!(s.main_merge_commit(&id).is_none());
    }

    #[tokio::test]
    async fn neither_changed_head_nor_a_moved_branch_gets_an_offer() {
        let (dir, s, id) = fixture().await;
        let pin = s.phone_pin(&id).unwrap();
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        fs::write(wt.path.join(EXTRA), "changed").unwrap();
        commit_all(&wt.path, "new feature commit").unwrap();
        assert!(s.merge_offer(&id).is_err());
        assert_ne!(s.phone_pin(&id).unwrap(), pin);
        let (other, s, id) = fixture().await;
        git(other.path(), &["checkout", "-b", "other"]).unwrap();
        assert!(s.merge_offer(&id).is_err());
        git(other.path(), &["checkout", "main"]).unwrap();
        assert!(s.merge_offer(&id).is_ok());
        fs::write(other.path().join("New.txt"), "new").unwrap();
        commit_all(other.path(), "local save").unwrap();
        assert!(s.merge_offer(&id).is_err());
        assert!(!dir.path().join(EXTRA).exists());
    }

    #[tokio::test]
    async fn phone_checks_are_safe_for_reports_and_cannot_be_reused_as_approval() {
        use crate::engine::merge_checks::{Check, Gate};
        let (_dir, s, id) = fixture().await;
        let pin = s.phone_pin(&id).unwrap();
        let old = s.merge_offer(&id).unwrap();
        assert!(old.checks.is_none());
        let original = encode(&old).unwrap();
        s.blocked_checks(
            &id,
            "plugin gate(s) failed at /Users/hidden/project with private-token".into(),
            vec![Check::passed(Gate::Tasks), Check::blocked(Gate::Plugins)],
            None,
        );
        let report = s.companion_reports();
        let blocked = &report["project"]["mergeChecks"][0];
        assert_eq!(blocked["id"], id);
        assert_eq!(blocked["state"], "blocked");
        assert_eq!(blocked["rows"][1]["gate"], "plugins");
        assert!(blocked.get("head").is_none());
        assert!(!report.to_string().contains("private-token"));
        assert!(!report.to_string().contains("/Users/hidden"));
        assert!(s.merge_offer(&id).is_err());
        s.approve_phone_merge(&id, &crate::phone_assets::digest(&original), "no-override")
            .unwrap();
        assert_eq!(
            s.db.meta_get("no-override").unwrap().as_deref(),
            Some("stale")
        );
        s.db.meta_set(&format!("merge-blocked:{id}"), "old failure /private/log")
            .unwrap();
        let previous = &s.companion_merge_checks()[0];
        assert_eq!(previous["rows"][0]["gate"], "queue");
        assert!(previous["checked"].is_null());
        s.db.meta_delete(&format!("merge-blocked:{id}")).unwrap();
        s.remember_checks(
            &id,
            old.checked,
            Some(pin),
            None,
            vec![
                Check::passed(Gate::Tasks),
                Check::measured(Gate::Licenses, Some(2), 0),
                Check::measured(Gate::Visuals, None, 0),
                Check::passed(Gate::Revisions),
            ],
        );
        let body = encode(&s.merge_offer(&id).unwrap()).unwrap();
        assert_ne!(body, original);
        let ready = &s.companion_merge_checks()[0];
        assert_eq!(ready["base"], old.base);
        assert_eq!(ready["head"], old.head);
        assert_eq!(ready["state"], "ready");
        assert_eq!(ready["rows"][1]["state"], "warning");
        assert_eq!(ready["rows"][2]["state"], "unavailable");
        assert_eq!(
            ready["rows"],
            serde_json::from_str::<Value>(&body).unwrap()["checks"]
        );
        // A workflow cannot be newly paused once complete. Simulate a hold
        // already in place when the final review finished.
        s.db.meta_set(&format!("mags-pause:{id}"), "1").unwrap();
        assert!(s.merge_offer(&id).is_err());
        s.db.meta_delete(&format!("mags-pause:{id}")).unwrap();
        assert!(s.merge_offer(&id).is_ok());
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        fs::write(wt.path.join(EXTRA), "class PearsChanged {}").unwrap();
        commit_all(&wt.path, "after checks").unwrap();
        assert_eq!(s.companion_merge_checks()[0]["state"], "stale");
        assert!(s.merge_offer(&id).is_err());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn finished_queue_delivers_current_checks_with_the_verified_diff() {
        let (_dir, s, id) = fixture().await;
        s.clone().check_finished_merge(&id).await.unwrap();
        let plan = s.merge_offer(&id).unwrap();
        let value = serde_json::to_value(&plan).unwrap();
        let report = &s.companion_reports()["project"]["mergeChecks"][0];
        assert_eq!(report["head"], plan.head);
        assert_eq!(report["base"], plan.base);
        assert_eq!(report["checked"], plan.checked);
        assert!(value["checks"].as_array().unwrap().len() >= 8);
        assert_eq!(value["checks"], report["rows"]);
        assert!(!value["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["state"] == "blocked"));
        let hash = crate::phone_assets::digest(&encode(&plan).unwrap());
        s.approve_phone_merge(&id, &hash, "merged-once").unwrap();
        let merged = s.main_merge_commit(&id).unwrap();
        s.approve_phone_merge(&id, &hash, "merged-once").unwrap();
        assert_eq!(s.main_merge_commit(&id), Some(merged));
        assert!(s.companion_merge_checks().is_empty());
        s.shutdown().await;
    }
}
