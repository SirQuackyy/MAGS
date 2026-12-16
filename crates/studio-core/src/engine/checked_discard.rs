//! The Quick Edit review may be open while another worker edits the candidate.
//! Validate all removable worktrees before deleting the first one.
use super::*;
use anyhow::ensure;
use git2::{Repository, RepositoryState};
use worktree::{git, integration_branch, role_branch};

impl Studio {
    pub fn discard_reviewed_quick(&self, idea: &str, base: &str, head: &str) -> Result<()> {
        ensure!(
            self.is_quick_edit(idea) && self.db.idea(idea)?.is_some(),
            "Select a Quick Edit to discard."
        );
        ensure!(
            self.db.meta_get(&format!("discarded:{idea}"))?.is_none(),
            "This Quick Edit was already discarded."
        );
        let repo = Repository::open(&self.paths.root)?;
        let candidate = git2::Oid::from_str(head)?;
        let check_revision = || -> Result<()> {
            let (_, project, integration): (String, String, String) =
                serde_json::from_str(&self.phone_pin(idea)?)?;
            ensure!(
                project == base && integration == head,
                "The project or Quick Edit changed. Refresh and review it again."
            );
            Ok(())
        };
        check_revision()?;
        let suffix = format!("-{idea}");
        for (name, path, valid) in self.worktrees.list()? {
            let Some(prefix) = name.strip_suffix(&suffix) else {
                continue;
            };
            let branch = if prefix == "integration" {
                integration_branch(idea)
            } else if let Ok(role) = prefix.parse::<Role>() {
                role_branch(idea, role)
            } else {
                continue;
            };
            ensure!(
                valid
                    && path == self.worktrees.path_for(&name)
                    && !path.is_symlink()
                    && !path.parent().is_some_and(|p| p.is_symlink()),
                "The {prefix} worktree location changed. Check it before discarding."
            );
            let linked = Repository::open(&path)?;
            let current = linked.head()?;
            ensure!(linked.state() == RepositoryState::Clean && current.is_branch()
                && current.shorthand()? == branch
                && git(&path, &["status","--porcelain","--untracked-files=normal","--ignore-submodules=none"])?.is_empty(),
                "The {prefix} worktree has local changes or switched branches. Resolve them before discarding.");
            let tip = current.peel_to_commit()?.id();
            ensure!(tip == candidate || repo.graph_descendant_of(candidate,tip)?,
                "The {prefix} worktree has commits outside this review. Preserve them before discarding.");
        }
        check_revision()?;
        self.discard(idea)
    }
}
