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
    #[serde(skip)]
    proof_record: String,
    #[serde(skip)]
    pin_record: String,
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

fn clean(root: &Path, repo: &Repository, base: git2::Oid, head: git2::Oid) -> Result<()> {
    ensure!(
        repo.state() == RepositoryState::Clean && !repo.is_bare() && !repo.is_worktree(),
        "Finish the current Git operation on Mac"
    );
    gitops::merge_hooks::check(root)?;
    gitops::preserve_worktree(root, base, head)
}

// Mirror the relay's conservative assignment filter. Withhold values even
// when a source identifier looks like a credential. Never change Git content.
fn preview_text(text: &str) -> std::borrow::Cow<'_, str> {
    static FILTER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    FILTER.get_or_init(|| regex::Regex::new(r#"(?i)\b(?:secret|token|credentials?|authorization|private[-_ ]key|signature)["']?\s*[:=]\s*["']?[a-z0-9._~-]{8}[^\r\n]*"#).unwrap())
        .replace_all(text, "[private assignment hidden]")
}

fn changes(
    root: &Path,
    repo: &Repository,
    base: git2::Oid,
    head: git2::Oid,
) -> Result<(Vec<FileChange>, Vec<String>)> {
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
    let mut notices = Vec::new();
    let mut masked = 0;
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
        let note = crate::roles::ALL_ROLES
            .into_iter()
            .find(|r| path == format!(".gamedev-agent/{}/MEMORY.md", r.dir()));
        ensure!(
            path.len() <= 500
                && !path.contains('\\')
                && !path.chars().any(char::is_control)
                && (note.is_some()
                    || path
                        .split('/')
                        .all(|p| !p.is_empty() && !p.starts_with('.')))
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
        if let Some(role) = note {
            // Only additive, regular, UTF-8 notes in a known role directory.
            // The exact blobs are bound to the same approval as the public diff.
            ensure!(
                status != "deleted" && bytes <= 1024 * 1024,
                "Restricted role notes"
            );
            let blob = repo.find_blob(file.id())?;
            ensure!(
                !blob.is_binary() && std::str::from_utf8(blob.content()).is_ok(),
                "Restricted role notes"
            );
            let patch = git2::Patch::from_diff(&diff, i)?.context("Restricted role notes")?;
            let (_, plus, minus) = patch.line_stats()?;
            ensure!(
                plus > 0 && minus == 0 && plus <= 500,
                "Restricted role notes"
            );
            notices.push(format!(
                "Private desktop notes · {} · +{plus} lines · blob {}",
                role.dir(),
                file.id()
            ));
            continue;
        }
        let (patch, insertions, deletions, binary) = match git2::Patch::from_diff(&diff, i)? {
            Some(mut patch) if !patch.delta().flags().is_binary() => {
                let (_, plus, minus) = patch.line_stats()?;
                let bytes = patch.to_buf()?;
                ensure!(bytes.len() <= budget, "Review large changes on Mac");
                budget -= bytes.len();
                (
                    Some({
                        let raw = std::str::from_utf8(&bytes)?;
                        let safe = preview_text(raw);
                        if safe != raw {
                            masked += 1;
                        }
                        safe.into_owned()
                    }),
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
    ensure!(!files.is_empty(), "No public project changes");
    if masked > 0 {
        notices.push(format!(
            "Private assignments hidden in {masked} file(s). Approval includes the full changes."
        ));
    }
    Ok((files, notices))
}

impl Studio {
    // A save point or integration can advance during a review. Refresh only
    // on the same branch and only when both histories are preserved.
    // Never call the task scheduler, auto-merge or publish a PR from recovery.
    pub(super) async fn refresh_integrations(self: &Arc<Self>) {
        let ids=self.db.with(|c|{
            let mut q=c.prepare("SELECT i.id FROM ideas i WHERE i.gate='approved'
                AND EXISTS(SELECT 1 FROM meta WHERE key IN ('merge-done:'||i.id,'merge-recheck:'||i.id))
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('main-merge:'||i.id,'main-merge-undone:'||i.id,'merge-blocked:'||i.id,'mags-cancelled:'||i.id,'mags-deleted:'||i.id,'discarded:'||i.id))
                ORDER BY i.seq DESC LIMIT 40")?;
            let ids=q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        }).unwrap_or_default();
        for id in ids {
            if self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return;
            }
            if self.advanced_integration(&id).unwrap_or(false) {
                if let Err(err) = self.clone().check_finished_merge(&id).await {
                    self.log(
                        Level::Warn,
                        "merge",
                        format!("Updated integration for {id} requires review: {err}"),
                    );
                    if self.cfg.read().autopilot.auto_resolve_conflicts
                        && self
                            .db
                            .meta_get(&format!("merge-blocked:{id}"))
                            .ok()
                            .flatten()
                            .is_some()
                        && self.executing.lock().insert(id.clone())
                    {
                        let _slot=self.executing_reservation(&id);
                        self.clone().resolve_new_block(&id).await;
                    }
                }
            }
        }
    }
    fn advanced_integration(&self, id: &str) -> Result<bool> {
        if self.db.manually_paused(id, None)? {
            return Ok(false);
        }
        let checked = self.db.meta_get(&format!("merge-done:{id}"))?;
        let interrupted = checked.is_none();
        let old = if let Some(checked) = checked {
            self.db
                .meta_get(&format!("phone-merge-pin:{id}"))?
                .context("No pin")?
                .strip_prefix(&format!("{checked}:"))
                .context("No matching pin")?
                .to_owned()
        } else {
            self.db
                .meta_get(&format!("merge-recheck:{id}"))?
                .context("No interrupted check")?
        };
        let (branch, base, old_head): (String, String, String) = serde_json::from_str(&old)?;
        let (current, target, head): (String, String, String) =
            serde_json::from_str(&self.phone_pin(id)?)?;
        if current != branch
            || (target == base && head == old_head && !interrupted && self.verified(id).is_ok())
            || branch.starts_with("studio/")
        {
            return Ok(false);
        }
        let root = self.worktrees.ensure_integration(id)?.path;
        let repo = Repository::open(&root)?;
        let h = head.parse()?;
        Ok(repo.is_worktree()
            && repo.state() == RepositoryState::Clean
            && repo.head()?.shorthand()? == integration_branch(id)
            && (head == old_head || repo.graph_descendant_of(h, old_head.parse()?)?)
            && (target == base || repo.graph_descendant_of(target.parse()?, base.parse()?)?)
            && head != target
            && !repo.graph_descendant_of(target.parse()?, h)?
            && git(
                &root,
                &["status", "--porcelain=v1", "--untracked-files=all"],
            )?
            .is_empty())
    }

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
        self.require_upstream_merges(idea)?;
        let proof_record = self.db.meta_get(&format!("verified-v1:{idea}"))?.context("Recheck this workflow")?;
        let target = self.checked_merge_target(idea)?;
        ensure!(self.db.meta_get(&format!("verified-v1:{idea}"))?.as_ref() == Some(&proof_record),
            "The workflow was rechecked while preparing this offer");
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
        ensure!(
            self.db
                .meta_get(&format!("merge-blocked:{idea}"))?
                .is_none()
                && !self.db.manually_paused(idea, None)?
                && self
                    .db
                    .meta_get(&format!("mags-cancelled:{idea}"))?
                    .is_none()
                && self.db.meta_get(&format!("mags-deleted:{idea}"))?.is_none(),
            "Workflow blocked or paused"
        );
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
        let mut qa: Vec<String> = tasks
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
        clean(root, &repo, b, h)?;
        let (files, notices) = changes(root, &repo, b, h)?;
        if !notices.is_empty() {
            let mut notice = notices.join("\n");
            if let Some(first) = qa.first_mut() {
                notice.push_str("\n\n");
                notice.push_str(first);
                *first = notice;
            } else {
                qa.push(notice);
            }
        }
        let title = row.blueprint.map(|b| b.title).unwrap_or(row.title);
        ensure!(
            !title.trim().is_empty() && title.len() <= 400 && !title.chars().any(char::is_control),
            "Invalid title"
        );
        ensure!(head == target.head && branch == target.branch && base == target.base && checked == target.checked_ms.to_string(),
            "The merge changed during review");
        Ok(Offer {
            proof_record,
            pin_record: format!("{checked}:{pin}"),
            id: idea.to_owned(),
            title,
            branch,
            base,
            head,
            source: integration_branch(idea),
            checks: self.checks_for_offer(idea, &checked, &pin),
            checked: checked.parse()?,
            tasks: tasks.len(),
            qa,
            files,
        })
    }

    // Expose stable codes only. Git errors can contain absolute paths or private text.
    pub(super) fn merge_restriction(&self, idea: &str) -> Option<&'static str> {
        let err = self.merge_offer(idea).and_then(|p| encode(&p)).err()?;
        Some(match err.to_string().as_str() {
            "Resolve diverged branches on Mac" => "diverged",
            "Branches changed since the checks" => "changed",
            "Staged changes" => "staged",
            "Overlapping local edits" => "overlap",
            "An untracked or ignored file is in the way" => "untracked",
            "Team approval required" => "team",
            "Resolve pending reviews first" => "reviews",
            gitops::merge_hooks::REQUIRED => "hooks",
            "Finish the current Git operation on Mac" => "operation",
            "Review large changes on Mac"
            | "Review a large change on the Mac"
            | "No changes or too many files" => "size",
            "Workflow blocked or paused" => "paused",
            _ => "restricted",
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
        let _write=self.write_guard("project")?;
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
            .commit_phone_merge(idea, &title, plan.checked, ticket, &plan.proof_record, &plan.pin_record, || {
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
                clean(
                    root,
                    &repo,
                    git2::Oid::from_str(&plan.base)?,
                    git2::Oid::from_str(&plan.head)?,
                )?;
                let branch = repo.head()?;
                ensure!(
                    branch.is_branch()
                        && branch.shorthand()? == plan.branch
                        && branch.peel_to_commit()?.id().to_string() == plan.base
                        && branch_head(&repo, idea)? == plan.head,
                    "Review changed branches"
                );
                super::evidence::advance(root,&plan.branch,&plan.base,&prepared)?;
                Ok(prepared)
            })?;
        if let Some(commit) = record {
            self.docs_on_merge(idea,&title,&commit);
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
        studio.worktrees.ensure(Role::QaTelemetry,&id).unwrap();
        let wt = studio.worktrees.ensure_integration(&id).unwrap();
        fs::write(
            wt.path.join(SCRIPT),
            "class A { public const int Goal = 10; }\n",
        )
        .unwrap();
        fs::write(wt.path.join(EXTRA), "class Orchard {}\n").unwrap();
        commit_all(&wt.path, "ten pears").unwrap();
        studio.clone().merge_queue(&id,false).await;
        // The offer can display a legacy report without any diagnostic rows,
        // but application still needs independent native verification.
        studio.db.meta_delete(&format!("merge-evidence:{id}")).unwrap();
        (dir, studio, id)
    }

    #[tokio::test]
    async fn reviewed_desktop_and_phone_require_the_same_live_upstream_merge() {
        let (_dir, s, idea) = fixture().await;
        let producer = s.db.create_idea("Harvest", "Dependency", "Full-Feature", None).unwrap();
        let target = s.checked_merge_target(&idea).unwrap();
        let inputs = json!([[producer, "orchard", target.base]]);
        s.db.meta_set(&format!("blueprint-inputs:{idea}"), &inputs.to_string()).unwrap();
        assert!(s.checked_merge_target(&idea).is_err());
        assert!(s.merge_offer(&idea).is_err());
        assert!(s.merge_reviewed_target(&idea, &target).is_err());
        s.db.meta_set(&main_merge_key(&producer), &json!({"commit": target.base}).to_string()).unwrap();
        // Adding a dependency invalidates the checked policy even if both commits
        // still match. A refreshed offer must require fresh candidate evidence.
        assert!(s.merge_offer(&idea).is_err());
        assert!(s.merge_reviewed_target(&idea, &target).is_err());
        s.clone().check_finished_merge(&idea).await.unwrap();
        let target = s.checked_merge_target(&idea).unwrap();
        assert!(s.merge_offer(&idea).is_ok());
        s.db.meta_set(&format!("main-merge-undone:{producer}"), "yes").unwrap();
        assert!(s.merge_offer(&idea).is_err());
        assert!(s.merge_reviewed_target(&idea, &target).is_err());
        assert!(s.main_merge_commit(&idea).is_none());
        assert_eq!(git(&s.paths.root, &["rev-parse", "HEAD"]).unwrap().trim(), target.base);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn quick_discard_checks_every_worktree_and_the_displayed_revision_first() {
        let (_dir, s, idea) = fixture().await;
        let target = s.checked_merge_target(&idea).unwrap();
        let discard = || s.discard_reviewed_quick(&idea, &target.base, &target.head);
        assert!(discard().is_err(), "a feature is not a Quick Edit");
        s.db.meta_set(&format!("quick-edit:{idea}"), "1").unwrap();
        let wt = s.worktrees.ensure_integration(&idea).unwrap().path;
        let role = s.worktrees.ensure(Role::UnitySystems, &idea).unwrap().path;
        let candidate = s.worktrees.candidate(&idea).unwrap();
        let task = s.worktrees.ensure_task(Role::QaTelemetry, &idea, "review").unwrap();
        s.db.meta_set(&format!("task-tree:{idea}:review"), &task.name).unwrap();
        let note = task.path.join("Uncommitted.txt");
        fs::write(&note, "local task edit").unwrap();
        assert!(discard().is_err());
        assert!(candidate.path.exists() && wt.exists() && role.exists());
        fs::remove_file(note).unwrap();
        let local = role.join("Local.cs");
        fs::write(&local, "class Local {}").unwrap();
        assert!(discard().is_err());
        assert!(wt.join(SCRIPT).is_file() && local.is_file());
        git(&role, &["add", "Local.cs"]).unwrap();
        assert!(discard().is_err());
        commit_all(&role, "Separate work").unwrap();
        assert!(discard().unwrap_err().to_string().contains("outside this review"));
        assert!(wt.join(SCRIPT).is_file() && local.is_file());
        git(&wt, &["merge", "--ff-only", &worktree::role_branch(&idea, Role::UnitySystems)]).unwrap();
        assert!(discard().is_err(), "the candidate has advanced");
        let revised = git(&wt, &["rev-parse","HEAD"]).unwrap();
        assert!(s.discard_reviewed_quick(&idea, &target.head, revised.trim()).is_err());
        s.discard_reviewed_quick(&idea, &target.base, revised.trim()).unwrap();
        assert!(!wt.exists() && !role.exists() && !candidate.path.exists() && !task.path.exists());
        for branch in [&candidate.branch, &task.branch, &worktree::integration_branch(&idea),
                       &worktree::role_branch(&idea, Role::UnitySystems)] {
            assert!(git(&s.paths.root, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]).is_err());
        }
        assert_eq!(git(&s.paths.root, &["rev-parse","HEAD"]).unwrap().trim(), target.base);
        assert!(discard().is_err());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn quick_discard_protects_private_candidate_hidden_edits_and_worktree_locks() {
        let (_dir, s, idea) = fixture().await;
        let shown = s.checked_merge_target(&idea).unwrap();
        s.db.meta_set(&format!("quick-edit:{idea}"), "1").unwrap();
        let candidate = s.worktrees.candidate(&idea).unwrap();
        let integration = s.worktrees.ensure_integration(&idea).unwrap();
        let role = s.worktrees.ensure(Role::QaTelemetry, &idea).unwrap();
        let root = &s.paths.root;
        let refuse = || {
            assert!(s.discard_reviewed_quick(&idea, &shown.base, &shown.head).is_err());
            assert!(s.discard(&idea).is_err(), "generic discard must use the same guard");
            assert!(integration.path.join(SCRIPT).exists() && role.path.exists() && candidate.path.exists());
            assert!(s.db.meta_get(&format!("discarded:{idea}")).unwrap().is_none());
            assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap().trim(), shown.base);
        };
        let note = candidate.path.join("Draft.cs");
        fs::write(&note, "private note").unwrap();
        refuse();
        git(&candidate.path, &["add", "Draft.cs"]).unwrap();
        refuse();
        git(&candidate.path, &["rm", "--cached", "-q", "Draft.cs"]).unwrap();
        fs::remove_file(&note).unwrap();
        let staging = candidate.path.join("_Staging");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("art.psd"), b"unsaved").unwrap();
        refuse();
        assert_eq!(fs::read(staging.join("art.psd")).unwrap(), b"unsaved");
        fs::remove_file(staging.join("art.psd")).unwrap();
        git(&candidate.path, &["update-index", "--assume-unchanged", SCRIPT]).unwrap();
        let local = candidate.path.join(SCRIPT);
        let original = fs::read(&local).unwrap();
        fs::write(&local, "hidden").unwrap();
        refuse();
        assert_eq!(fs::read(&local).unwrap(), b"hidden");
        fs::write(local, original).unwrap();
        git(&candidate.path, &["update-index", "--no-assume-unchanged", SCRIPT]).unwrap();
        let path = candidate.path.to_str().unwrap();
        git(root, &["worktree", "lock", path]).unwrap();
        refuse();
        git(root, &["worktree", "unlock", path]).unwrap();
        git(&candidate.path, &["checkout", "-q", "--detach"]).unwrap();
        refuse();
        git(&candidate.path, &["checkout", "-q", &candidate.branch]).unwrap();
        let busy = s.write_guard(&format!("queue-{idea}")).unwrap();
        refuse();
        drop(busy);
        fs::write(&note, "independent work").unwrap();
        commit_all(&candidate.path, "private work after review").unwrap();
        refuse();
        assert_eq!(fs::read_to_string(&note).unwrap(), "independent work");
        s.shutdown().await;
    }

    #[tokio::test]
    async fn quick_discard_requires_the_displayed_private_revert_and_preserves_unrelated_work() {
        let (_dir, s, idea) = fixture().await;
        let shown = s.checked_merge_target(&idea).unwrap();
        s.db.meta_set(&format!("quick-edit:{idea}"), "1").unwrap();
        let (revised, _) = s.review_revert_checked_file(&idea, EXTRA, &shown).unwrap();
        let candidate = s.worktrees.candidate(&idea).unwrap();
        let integration = s.worktrees.ensure_integration(&idea).unwrap();
        let other = s.worktrees.ensure(Role::QaTelemetry, "unrelated-idea").unwrap();
        fs::write(other.path.join("mine.txt"), b"another worker").unwrap();
        let unsaved = s.paths.root.join(SCRIPT);
        fs::write(&unsaved, "project edit").unwrap();
        assert!(s.discard_reviewed_quick(&idea, &shown.base, &shown.head).is_err());
        assert!(s.discard(&idea).is_err(), "an unpublished revert needs explicit review");
        assert!(integration.path.join(EXTRA).exists() && !candidate.path.join(EXTRA).exists());
        let refreshed = s.review_diff(&idea).unwrap();
        assert_eq!(refreshed.head, revised);
        s.discard_reviewed_quick(&idea, &refreshed.base, &refreshed.head).unwrap();
        assert!(!candidate.path.exists() && !integration.path.exists());
        assert_eq!(fs::read_to_string(unsaved).unwrap(), "project edit");
        assert_eq!(fs::read(other.path.join("mine.txt")).unwrap(), b"another worker");
        assert_eq!(git(&s.paths.root, &["rev-parse", "HEAD"]).unwrap().trim(), shown.base);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn desktop_review_rejects_moved_source_target_and_replaced_gate() {
        let (dir, s, id) = fixture().await;
        let target = s.checked_merge_target(&id).unwrap();
        assert_eq!(s.review_diff(&id).unwrap().head, target.head);
        assert!(target.checks.is_empty());
        let mut invented = target.clone();
        invented.checks.push(CheckedRun {
            stage: "Compile".into(),
            result: "Passed".into(),
            log_sha256: "b".repeat(64),
            editor_sha256: "c".repeat(64),
            results_sha256: None,
        });
        assert!(s.merge_reviewed_target(&id, &invented).is_err());
        assert_eq!(s.checked_merge_target(&id).unwrap(), target);
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        fs::write(wt.path.join(EXTRA), "class ChangedAfterReview {}").unwrap();
        commit_all(&wt.path, "changed after review").unwrap();
        assert!(s.merge_to_main(&id).is_err());
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        assert!(!dir.path().join(EXTRA).exists());
        let new_check = target.checked_ms + 1;
        let pin = s.phone_pin(&id).unwrap();
        s.db.meta_set(&format!("phone-merge-pin:{id}"), &format!("{new_check}:{pin}")).unwrap();
        s.db.meta_set(&format!("merge-done:{id}"), &new_check.to_string()).unwrap();
        // A timestamp and pin alone cannot certify an unrecognized change.
        assert!(s.checked_merge_target(&id).is_err());
        assert!(s.merge_offer(&id).is_err());
        assert!(s.merge_to_main(&id).is_err());
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        assert!(!dir.path().join(EXTRA).exists());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn desktop_review_rejects_a_changed_project_branch() {
        let (dir, s, id) = fixture().await;
        let current = s.checked_merge_target(&id).unwrap();
        fs::write(dir.path().join("Another.txt"), "human edit").unwrap();
        commit_all(dir.path(), "move target").unwrap();
        assert!(s.merge_reviewed_target(&id, &current).is_err());
        assert!(!dir.path().join(EXTRA).exists());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn changed_proof_or_pin_never_advances_a_phone_merge_after_offer_validation() -> Result<()> {
        let (dir, s, id) = fixture().await;
        let offer = s.merge_offer(&id)?;
        let body = encode(&offer)?;
        assert!(!body.contains("proofRecord") && !body.contains("pinRecord"));
        for (i, key) in ["verified-v1", "phone-merge-pin"].iter().enumerate() {
            let record = format!("{key}:{id}");
            let before = s.db.meta_get(&record)?.unwrap();
            let ticket = format!("test:changed-proof:{i}");
            s.db.meta_set(&record, "replaced")?;
            let apply = || s.db.commit_phone_merge(
                &id, &offer.title, offer.checked, &ticket, &offer.proof_record, &offer.pin_record,
                || panic!("A stale decision must not touch Git"),
            );
            assert!(apply()?.is_none());
            assert_eq!(s.db.meta_get(&ticket)?.as_deref(), Some("stale"));
            s.db.meta_set(&record, &before)?;
            assert!(apply()?.is_none(), "A retry must respect the original denial");
            assert_eq!(git(dir.path(), &["rev-parse", "HEAD"])?.trim(), offer.base);
        }
        assert!(s.main_merge_commit(&id).is_none());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn hooks_installed_after_review_block_desktop_and_phone_before_publication() -> Result<()> {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let shown = s.checked_merge_target(&id)?;
        let body = encode(&s.merge_offer(&id)?)?;
        let digest = crate::phone_assets::digest(&body);
        let hooks = root.join("Library/local merge checks");
        fs::create_dir_all(&hooks)?;
        git(root, &["config", "core.hooksPath", "Library/local merge checks"])?;
        for name in ["pre-merge-commit", "prepare-commit-msg", "commit-msg", "reference-transaction"] {
            let hook = hooks.join(name);
            fs::write(&hook, "#!/bin/sh\necho unexpected > Library/hook-ran\nexit 1\n")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
            }
            assert_eq!(s.merge_restriction(&id), Some("hooks"));
            let ticket = format!("test:hook:{name}");
            s.approve_phone_merge(&id, &digest, &ticket)?;
            assert_eq!(s.db.meta_get(&ticket)?.as_deref(), Some("stale"));
            let err = s.merge_reviewed_target(&id, &shown).unwrap_err();
            assert_eq!(err.to_string(), gitops::merge_hooks::REQUIRED);
            assert_eq!(git(root, &["rev-parse", "HEAD"])?.trim(), shown.base);
            assert!(!root.join(EXTRA).exists() && !root.join("Library/hook-ran").exists());
            assert!(s.main_merge_commit(&id).is_none());
            fs::remove_file(hook)?;
        }
        s.merge_reviewed_target(&id, &shown)?;
        assert!(root.join(EXTRA).is_file());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn desktop_rechecks_restrictions_and_staged_edits_before_merging() {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let shown = s.checked_merge_target(&id).unwrap();
        for key in ["mags-cancelled", "merge-blocked", "mags-deleted"] {
            let flag = format!("{key}:{id}");
            s.db.meta_set(&flag, "1").unwrap();
            assert!(s.merge_reviewed_target(&id, &shown).is_err());
            s.db.meta_delete(&flag).unwrap();
        }
        let ignore = root.join(".gitignore");
        let change = fs::read_to_string(&ignore).unwrap() + "# unsaved local choice\n";
        fs::write(&ignore, &change).unwrap();
        git(root, &["add", ".gitignore"]).unwrap();
        assert!(s.merge_reviewed_target(&id, &shown).is_err());
        assert_eq!(git(root, &["show", ":.gitignore"]).unwrap(), change);
        assert!(!root.join(EXTRA).exists());
        git(root, &["restore", "--staged", ".gitignore"]).unwrap();
        s.merge_reviewed_target(&id, &shown).unwrap();
        assert_eq!(fs::read_to_string(ignore).unwrap(), change);
        assert!(!git(root, &["show", "HEAD:.gitignore"]).unwrap().contains("unsaved local choice"));
        let repo = Repository::open(root).unwrap();
        let sha = s.main_merge_commit(&id).unwrap().parse().unwrap();
        let merge = repo.find_commit(sha).unwrap();
        assert_eq!(merge.parent_id(0).unwrap().to_string(), shown.base);
        assert_eq!(merge.parent_id(1).unwrap().to_string(), shown.head);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn review_waits_for_the_one_running_check_and_reads_the_exact_candidate() {
        let (dir, studio, id) = fixture().await;
        let old = studio.checked_merge_target(&id).unwrap();
        fs::write(dir.path().join("separate.txt"), "independent edit").unwrap();
        commit_all(dir.path(), "advance merge target").unwrap();
        let base = git(dir.path(), &["rev-parse", "HEAD"]).unwrap();
        assert!(studio.checked_merge_target(&id).is_err());
        assert!(studio.executing.lock().insert(id.clone()));
        let running = studio.executing_reservation(&id);
        let (review, checked) = tokio::join!(
            studio.clone().check_finished_merge_from_review(&id),
            async {
                let busy = studio.clone().check_finished_merge(&id).await.unwrap_err();
                assert_eq!(busy.to_string(), "Workflow already executing");
                drop(running);
                studio.clone().check_finished_merge(&id).await.unwrap();
                studio.checked_merge_target(&id).unwrap()
            }
        );
        review.unwrap();
        assert_eq!(checked.base, base.trim());
        assert_ne!(checked.head, old.head);
        assert!(studio.checked_merge_target(&id).unwrap() == checked);
        assert!(studio.main_merge_commit(&id).is_none());
        studio.shutdown().await;
    }

    #[tokio::test]
    async fn review_waiting_for_checks_surfaces_a_block_and_never_retries_it() {
        let (_dir, studio, id) = fixture().await;
        let blocked = format!("merge-blocked:{id}");
        let receipt = format!("merge-done:{id}");
        assert!(studio.executing.lock().insert(id.clone()));
        let running = studio.executing_reservation(&id);
        let (review, ()) = tokio::join!(
            studio.clone().check_finished_merge_from_review(&id),
            async {
                studio.db.meta_delete(&receipt).unwrap();
                studio.db.meta_set(&blocked, "Candidate failed verification").unwrap();
                drop(running);
            }
        );
        assert_eq!(review.unwrap_err().to_string(), "Candidate failed verification");
        assert!(studio.db.meta_get(&receipt).unwrap().is_none());
        assert!(studio.checked_merge_target(&id).is_err());
        studio.shutdown().await;
    }

    #[tokio::test]
    async fn revert_recheck_and_apply_bind_the_displayed_file_and_surviving_diff() {
        let (dir, s, id) = fixture().await;
        let shown = s.checked_merge_target(&id).unwrap();
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        s.clone().check_finished_merge(&id).await.unwrap();
        assert!(s.review_revert_checked_file(&id, EXTRA, &shown).is_err());
        let current = s.checked_merge_target(&id).unwrap();
        let (after_revert, _) = s.review_revert_checked_file(&id, EXTRA, &current).unwrap();
        assert!(wt.path.join(EXTRA).exists(), "Published input stays intact until rechecked");
        assert_eq!(s.review_diff(&id).unwrap().head, after_revert);
        assert!(!s.worktrees.candidate(&id).unwrap().path.join(EXTRA).exists());
        assert!(s.merge_offer(&id).is_err());
        assert!(s.checked_merge_target(&id).is_err());
        assert!(s.merge_reviewed_target(&id, &current).is_err());
        s.clone().check_finished_merge(&id).await.unwrap();
        let checked = s.checked_merge_target(&id).unwrap();
        assert_eq!(checked.head, after_revert);
        assert!(!wt.path.join(EXTRA).exists());
        let diff = s.review_diff(&id).unwrap();
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, SCRIPT);
        assert_eq!(diff.head, checked.head);
        assert!(s.main_merge_commit(&id).is_none());
        assert!(!fs::read_to_string(dir.path().join(SCRIPT)).unwrap().contains("Goal = 10"));
        s.merge_reviewed_target(&id, &checked).unwrap();
        assert!(!dir.path().join(EXTRA).exists());
        assert!(fs::read_to_string(dir.path().join(SCRIPT)).unwrap().contains("Goal = 10"));
        s.shutdown().await;
    }

    #[tokio::test]
    async fn interrupted_recheck_resumes_once_without_applying_or_retrieving_tasks() {
        let (dir, s, id) = fixture().await;
        let reviewed = s.checked_merge_target(&id).unwrap();
        let key = format!("merge-recheck:{id}");
        s.db.meta_set(&key, &s.phone_pin(&id).unwrap()).unwrap();
        s.db.meta_delete(&format!("merge-done:{id}")).unwrap();
        s.db.meta_delete(&format!("phone-merge-pin:{id}")).unwrap();
        assert!(s.merge_reviewed_target(&id, &reviewed).is_err());
        s.refresh_integrations().await;
        let fresh = s.checked_merge_target(&id).unwrap();
        assert_eq!(fresh.head, reviewed.head);
        assert_eq!(fresh.base, reviewed.base);
        assert!(s.db.meta_get(&key).unwrap().is_none());
        s.refresh_integrations().await;
        assert_eq!(fresh, s.checked_merge_target(&id).unwrap());
        assert!(s.main_merge_commit(&id).is_none());
        assert!(!dir.path().join(EXTRA).exists());
        let tasks = s.db.tasks(&id).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].0.attempts, 1);
        assert_eq!(tasks[0].0.status, TaskStatus::Done);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn cancelled_recheck_preserves_the_existing_receipt() {
        let (_dir, s, id) = fixture().await;
        let shown = s.checked_merge_target(&id).unwrap();
        let key = format!("mags-cancelled:{id}");
        s.db.meta_set(&key, "1").unwrap();
        assert!(s.can_recheck_finished_merge(&id).is_err());
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        s.db.meta_delete(&key).unwrap();
        assert_eq!(s.checked_merge_target(&id).unwrap(), shown);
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
        let revert = repo.head().unwrap().peel_to_commit().unwrap().id();
        assert_eq!(s.main_merge_revert(&id).unwrap(), Some(revert.to_string()));
        assert!(s.checked_merge_target(&id).unwrap_err().to_string().contains("reverted"));
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        assert!(s.merge_offer(&id).is_err());
        assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().id(), revert);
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
    async fn unrelated_edits_survive_and_staged_edits_block_approval() {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let ignore = root.join(".gitignore");
        let change = fs::read_to_string(&ignore).unwrap() + "# local preference\n";
        fs::write(&ignore, &change).unwrap();
        let plan = s.merge_offer(&id).unwrap();
        let hash = crate::phone_assets::digest(&encode(&plan).unwrap());
        git(root, &["add", ".gitignore"]).unwrap();
        assert_eq!(s.merge_restriction(&id), Some("staged"));
        git(root, &["restore", "--staged", ".gitignore"]).unwrap();
        s.approve_phone_merge(&id, &hash, "test-unrelated").unwrap();
        assert!(root.join(EXTRA).exists());
        assert_eq!(fs::read_to_string(&ignore).unwrap(), change);
        assert!(!git(root, &["show", "HEAD:.gitignore"])
            .unwrap()
            .contains("local preference"));
    }

    #[tokio::test]
    async fn every_stale_approval_combination_fails_before_desktop_or_phone_apply()->Result<()>{
        let (dir,s,id)=fixture().await;
        let root=dir.path();
        let verified=s.verified(&id)?;
        let project=format!("refs/heads/{}",verified.inputs.branch);
        let green=format!("refs/heads/{}",worktree::integration_branch(&id));
        let initial=s.config();
        let alternate=git(root,&["rev-parse",&format!("{}^{{tree}}",verified.head)])?;
        let mut args=gitops::identity_args(root);
        args.extend(["commit-tree",alternate.trim(),"-p",&verified.head,"-m","advanced"]);
        let other=git(root,&args)?;
        for mask in 0..16{
            let head=if mask&1!=0{other.trim()}else{&verified.head};
            let base=if mask&2!=0{other.trim()}else{&verified.inputs.base};
            git(root,&["update-ref",&green,head])?;
            git(root,&["update-ref",&project,base])?;
            s.cfg.write().autopilot.enabled=initial.autopilot.enabled^(mask&4!=0);
            s.cfg.write().unity.version=if mask&8!=0{"other".into()}else{initial.unity.version.clone()};
            assert_eq!(s.verified(&id).is_ok(),mask==0,"mask {mask}");
            assert_eq!(s.merge_offer(&id).is_ok(),mask==0,"phone {mask}");
            if mask!=0{assert!(s.merge_to_main(&id).is_err());}
            assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),base);
            assert!(!root.join(EXTRA).exists());
        }
        git(root,&["update-ref",&green,&verified.head])?;
        git(root,&["update-ref",&project,&verified.inputs.base])?;
        *s.cfg.write()=initial;
        s.merge_to_main(&id)?;
        assert_eq!(git(root,&["rev-parse","HEAD^{tree}"])?.trim(),verified.tree);
        Ok(())
    }

    #[tokio::test]
    async fn hidden_candidate_edits_do_not_replace_the_last_verified_ref()->Result<()>{
        let (_dir,s,id)=fixture().await;
        let old=s.verified(&id)?;
        let candidate=s.worktrees.candidate(&id)?;
        fs::write(candidate.path.join(SCRIPT),"class Hidden {}\n")?;
        commit_all(&candidate.path,"unplanned change")?;
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        assert!(s.verified(&id).is_err());
        assert_eq!(git(&s.paths.root,&["rev-parse",&worktree::integration_branch(&id)])?.trim(),old.head);
        assert_eq!(fs::read_to_string(s.paths.root.join(SCRIPT))?,"class A {}\n");
        Ok(())
    }

    #[tokio::test]
    async fn project_updates_are_checked_before_the_phone_can_approve() {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let stale = s.merge_offer(&id).unwrap();
        fs::write(root.join("project.txt"), "new project work").unwrap();
        commit_all(root, "advance project").unwrap();
        let base = git(root, &["rev-parse", "HEAD"]).unwrap();
        assert!(s.merge_offer(&id).is_err());
        s.refresh_integrations().await;
        let fresh = s.merge_offer(&id).unwrap();
        assert_ne!(fresh.head, stale.head);
        assert_eq!(fresh.base, base.trim());
        assert_eq!(fresh.files.len(), 2);
        assert!(!root.join(EXTRA).exists());
        let wt = s.worktrees.ensure(Role::QaTelemetry,&id).unwrap();
        let note = wt.path.join(".gamedev-agent/qa-telemetry/MEMORY.md");
        fs::create_dir_all(note.parent().unwrap()).unwrap();
        fs::write(&note, "Local details stay private.\n").unwrap();
        commit_all(&wt.path, "append private notes").unwrap();
        assert!(s.merge_offer(&id).is_err());
        s.refresh_integrations().await;
        let body = encode(&s.merge_offer(&id).unwrap()).unwrap();
        assert!(body.contains("Private desktop notes") && !body.contains("Local details"));
        assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap(), base);
        fs::write(&note, "replace private notes.\n").unwrap();
        assert!(preview_text("token = some.long.variable;").contains("hidden"));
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
