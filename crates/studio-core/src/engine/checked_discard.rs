//! Discard one exact Quick Edit. The published integration may lag a reviewed
//! private revert. Never create a checkout to inspect it, or force-remove one.
use super::*;
use anyhow::ensure;
use git2::{Oid, Repository, RepositoryState, WorktreeLockStatus};
use worktree::{git, integration_branch, role_branch};

#[derive(Debug, PartialEq, Eq)]
struct Checkout {
    name: String,
    reference: String,
    tip: Oid,
    path: Option<PathBuf>,
}

fn absent(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

fn active_branches(root: &Path) -> Result<Vec<String>> {
    let raw = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(raw
        .split_terminator('\0')
        .filter_map(|line| line.strip_prefix("branch ").map(str::to_owned))
        .collect())
}

impl Checkout {
    fn verify(&self, repo: &Repository, root: &Path) -> Result<()> {
        let name = &self.name;
        ensure!(
            repo.find_reference(&self.reference)?.target() == Some(self.tip),
            "The {name} branch changed. Review the Quick Edit again."
        );
        let Some(path) = &self.path else {
            return Ok(());
        };
        let entry = repo.find_worktree(name)?;
        entry.validate()?;
        let expected = root.join(worktree::WORKTREES_DIR).join(name);
        ensure!(
            entry.is_locked()? == WorktreeLockStatus::Unlocked
                && entry.path() == expected
                && path == &expected
                && path.symlink_metadata()?.is_dir()
                && path
                    .parent()
                    .context("Missing checkout folder")?
                    .symlink_metadata()?
                    .is_dir()
                && path.join(".git").symlink_metadata()?.is_file()
                && path.canonicalize()?
                    == root
                        .canonicalize()?
                        .join(worktree::WORKTREES_DIR)
                        .join(name),
            "The {name} worktree is locked or its location changed. Inspect it before discarding."
        );
        let linked = Repository::open(path)?;
        let current = linked.head()?;
        ensure!(
            linked.is_worktree()
                && linked.commondir().canonicalize()? == repo.commondir().canonicalize()?
                && linked.path().canonicalize()? == repo.commondir().canonicalize()?.join("worktrees").join(name)
                && linked.workdir().context("Missing checkout")?.canonicalize()? == path.canonicalize()?
                && linked.state() == RepositoryState::Clean
                && current.is_branch() && current.name()? == self.reference
                && current.target() == Some(self.tip)
                && absent(&linked.path().join("index.lock"))?
                && absent(&linked.path().join("mags-save.pending"))?
                && absent(&path.join("Temp/UnityLockfile"))?,
            "The {name} worktree is busy, switched branches or changed ownership. Preserve it before discarding."
        );
        // Git status can hide edits behind assume-unchanged and skip-worktree.
        // Refuse such indexes and nested repositories instead of overriding Git.
        let index = linked.index()?;
        ensure!(
            !index.has_conflicts()
                && index.iter().all(|e| e.flags & 0x8000 == 0
                    && e.flags_extended & 0x6000 == 0
                    && e.mode != 0o160000),
            "The {name} index has hidden changes or a submodule. Inspect it before discarding."
        );
        ensure!(
            git(
                path,
                &[
                    "--no-optional-locks",
                    "-c",
                    "core.fsmonitor=false",
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                    "-z"
                ]
            )?
            .is_empty(),
            "The {name} worktree has local changes. Preserve them before discarding."
        );
        // Non-forced Git worktree removal still erases ignored files. In a
        // disposable checkout only tolerate the exact shared PackageCache link.
        let ignored = git(
            path,
            &[
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "--no-empty-directory",
                "-z",
            ],
        )?;
        for item in ignored.split_terminator('\0') {
            let link = path.join("Library/PackageCache");
            let shared = root.join("Library/PackageCache");
            ensure!(
                matches!(item, "Library/" | "Library/PackageCache")
                    && path.join("Library").symlink_metadata()?.is_dir()
                    && std::fs::read_dir(path.join("Library"))?.all(|entry|
                        entry.is_ok_and(|child| child.file_name() == "PackageCache"))
                    && link.is_symlink() && shared.is_dir()
                    && link.canonicalize()? == shared.canonicalize()?,
                "The {name} worktree contains ignored local files. Preserve them before discarding."
            );
        }
        Ok(())
    }
}

impl Studio {
    pub fn discard_reviewed_quick(&self, idea: &str, base: &str, head: &str) -> Result<()> {
        self.discard_quick(idea, Some((base, head)))
    }

    // Other local callers (including A/B and the Unity chat) must not bypass
    // checkout validation by invoking the generic discard entry point.
    pub(super) fn discard_quick(&self, idea: &str, shown: Option<(&str, &str)>) -> Result<()> {
        ensure!(
            !idea.is_empty()
                && idea.len() <= 128
                && idea
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                && self.db.meta_get(&format!("quick-edit:{idea}"))?.is_some()
                && self.db.idea(idea)?.is_some(),
            "Select a Quick Edit to discard."
        );
        let _queue = self.write_guard(&format!("queue-{idea}"))?;
        let _project = self.write_guard("project")?;
        let _checkout = self
            .checkout_lock
            .try_lock()
            .context("Another checkout is being prepared.")?;
        // Reserve just this workflow instead of holding the scheduler mutex
        // throughout Git status and checkout removal.
        ensure!(
            self.executing.lock().insert(idea.to_owned()),
            "Wait for the Quick Edit to finish before discarding."
        );
        let _reservation = slots::on_exit(|| {
            self.executing.lock().remove(idea);
        });
        ensure!(
            !self.running.lock().iter().any(|(id, _)| id == idea),
            "Wait for the Quick Edit to finish before discarding."
        );
        let root = &self.paths.root;
        let repo = Repository::open(root)?;
        let revision = || -> Result<_> {
            ensure!(
                self.db.meta_get(&format!("discarded:{idea}"))?.is_none()
                    && self.db.meta_get(&main_merge_key(idea))?.is_none(),
                "This Quick Edit has already been applied or discarded."
            );
            let (branch, project, integration): (String, String, String) =
                serde_json::from_str(&self.phone_pin(idea)?)?;
            let displayed = self
                .pending_revert_head(idea)?
                .unwrap_or_else(|| integration.clone());
            ensure!(
                !branch.starts_with("studio/")
                    && repo.state() == RepositoryState::Clean
                    && shown.is_none_or(|(base, head)| project == base && displayed == head),
                "The project or Quick Edit changed. Refresh and review it again."
            );
            let private = self.db.meta_get(&format!("private-head:{idea}"))?;
            ensure!(
                shown.is_some()
                    || (displayed == integration
                        && private.as_ref().is_none_or(|v| *v == displayed)),
                "The Quick Edit changed. Open its current review before discarding."
            );
            Ok((branch, project, integration, displayed, private))
        };
        let before = revision()?;
        let reviewed: Oid = before.3.parse()?;
        let mut names = vec![
            (format!("integration-{idea}"), integration_branch(idea)),
            (
                format!("candidate-{idea}"),
                format!("studio/{idea}/candidate"),
            ),
        ];
        for role in crate::roles::ALL_ROLES {
            names.push((format!("{}-{idea}", role.dir()), role_branch(idea, role)));
        }
        for (node, _, _) in self.db.tasks(idea)? {
            ensure!(
                node.status != TaskStatus::Running,
                "A Quick Edit task is still running."
            );
            if let Some(name) = self.db.meta_get(&format!("task-tree:{idea}:{}", node.id))? {
                ensure!(
                    name == WorktreeManager::task_name(idea, node.role, &node.id),
                    "The task checkout changed. Inspect it before discarding."
                );
                names.push((name.clone(), format!("studio/{idea}/{name}")));
            }
        }
        let active = active_branches(root)?;
        let mut plan = Vec::new();
        for (name, branch) in names {
            let integration = branch == integration_branch(idea);
            let candidate = branch == format!("studio/{idea}/candidate");
            let reference = format!("refs/heads/{branch}");
            let path = self.worktrees.path_for(&name);
            let present =
                !absent(&path)? || !absent(&repo.commondir().join("worktrees").join(&name))?;
            let tip = match repo.find_reference(&reference) {
                Ok(r) => r
                    .target()
                    .context("A Quick Edit branch is symbolic. Inspect it before discarding.")?,
                Err(e)
                    if e.code() == git2::ErrorCode::NotFound
                        && !present
                        && !integration
                        && !(candidate && before.4.is_some()) =>
                {
                    continue
                }
                Err(e) => return Err(e.into()),
            };
            let users = active.iter().filter(|r| **r == reference).count();
            ensure!(
                users == usize::from(present)
                    && (present || integration || (candidate && before.4.is_some())),
                "The {name} branch is missing its checkout or open elsewhere. Inspect it before discarding."
            );
            ensure!(
                tip == reviewed || repo.graph_descendant_of(reviewed, tip)?,
                "The {name} worktree has commits outside this review. Preserve them before discarding."
            );
            if candidate {
                ensure!(
                    before.4.as_deref().unwrap_or(&before.2) == tip.to_string(),
                    "The private candidate changed. Refresh the review before discarding."
                );
            }
            plan.push(Checkout {
                name,
                reference,
                tip,
                path: present.then_some(path),
            });
        }
        // Lock each exact ref and re-read the entire set before removing even
        // one checkout. If Git refuses a late change, all refs remain available.
        let mut tx = repo.transaction()?;
        for item in &plan {
            tx.lock_ref(&item.reference)?;
        }
        ensure!(
            revision()? == before && active_branches(root)? == active,
            "Quick Edit changed during discard."
        );
        for item in &plan {
            item.verify(&repo, root)?;
        }
        for item in &plan {
            if let Some(path) = &item.path {
                item.verify(&repo, root)?;
                git(
                    root,
                    &[
                        "-c",
                        "core.fsmonitor=false",
                        "worktree",
                        "remove",
                        "--",
                        path.to_str().context("Invalid checkout path")?,
                    ],
                )?;
                ensure!(absent(path)?, "Git did not remove the reviewed checkout.");
            }
        }
        let after = active_branches(root)?;
        ensure!(revision()? == before, "Quick Edit changed during discard.");
        for item in &plan {
            ensure!(
                !after.contains(&item.reference)
                    && repo.find_reference(&item.reference)?.target() == Some(item.tip),
                "A reviewed branch moved or is open elsewhere. Its changes have been retained."
            );
            tx.remove(&item.reference)?;
        }
        tx.commit()?;
        self.finish_discard(idea, plan.iter().filter(|c| c.path.is_some()).count())
    }
}
