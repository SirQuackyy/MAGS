//! Rewind only the reviewed paths of one clean, registered agent worktree.
//! A pending ref outlives the process and stays in place on any uncertainty,
//! including a lost response from the subsequent thread operation.
use super::*;
use git2::{build::CheckoutBuilder, Index, Signature};
use std::io::Write;

impl Review {
    fn verify_head(&self, repo: &Repository, expected: &str) -> Result<()> {
        let head = repo.head()?;
        let reference = format!("refs/heads/{}", self.branch);
        ensure!(
            head.is_branch()
                && head.name()? == reference
                && head.target() == Some(expected.parse()?)
                && repo.find_reference("HEAD")?.symbolic_target()? == Some(reference.as_str())
                && repo.find_reference(&self.checkpoint_ref)?.target()
                    == Some(self.snapshot.parse()?)
                && repo
                    .workdir()
                    .context("Missing checkout.")?
                    .canonicalize()?
                    == self.path
                && repo.state() == RepositoryState::Clean
                && absent(&self.path.join("Temp/UnityLockfile")),
            "The task branch, checkpoint or Editor state changed."
        );
        Ok(())
    }

    fn original(&self, repo: &Repository) -> Result<Vec<u8>> {
        self.verify_head(repo, &self.head)?;
        let bytes = bounded(&repo.path().join("index"), MAX_INDEX)?;
        ensure!(
            identity(repo, &self.path)? == self.identity && sha256_hex(&bytes) == self.index,
            "The project or index changed after review."
        );
        Ok(bytes)
    }

    fn verify_files(&self, restored: bool) -> Result<()> {
        for change in &self.changes {
            let expect = if restored {
                &change.after
            } else {
                &change.before
            };
            ensure!(
                matches_file(&self.path, &change.path, expect.as_deref()),
                "File content changed. Inspect the task checkout before continuing."
            );
        }
        Ok(())
    }

    fn verify_refs(&self, repo: &Repository) -> Result<()> {
        ensure!(
            retained(repo, &self.pending, self.id, &self.snapshot).as_ref() == Some(&self.recovery),
            "A restore receipt changed. Inspect this worktree in Git."
        );
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn publish(&self, fresh: &Self) -> Result<()> {
        self.publish_if(fresh, || true).map(|_| ())
    }

    pub(crate) fn publish_if(&self, fresh: &Self, allowed: impl FnOnce() -> bool) -> Result<bool> {
        ensure!(
            self == fresh && self.blocked.is_none(),
            "Restore review is stale or blocked."
        );
        let repo = Repository::open(&self.path)?;
        let reference = format!("refs/heads/{}", self.branch);
        ensure!(
            idle(&repo, &self.path, &reference)
                && missing_ref(&repo, &self.pending)
                && missing_ref(&repo, &self.recovery),
            "Git is busy or a restore was already attempted."
        );
        let mut refs = repo.transaction()?;
        refs.lock_ref("HEAD")?;
        refs.lock_ref(&reference)?;
        refs.lock_ref(&self.checkpoint_ref)?;
        let original = self.original(&repo)?;
        let parent = repo.find_commit(self.parent.parse()?)?;
        let desired = repo.find_commit(self.snapshot.parse()?)?;
        let temp = tempfile::Builder::new()
            .prefix("mags-restore-")
            .tempdir_in(repo.path())?;
        let staged = temp.path().join("index");
        fs::write(&staged, original)?;
        let mut next = Index::open(&staged)?;
        next.read_tree(&parent.tree()?)?;
        next.write()?;
        let prepared = bounded(&staged, MAX_INDEX)?;
        self.verify_files(false)?;
        self.original(&repo)?;
        // A slow review can outlive the project visit that confirmed it.
        // Ask once, after locking and verifying files but before the first
        // durable write. After that boundary finish and verify the receipt.
        if !allowed() {
            return Ok(false);
        }
        // Do not overwrite either ref. A second click, a lost acknowledgment
        // and a different restore in this checkout must all stop here.
        let marker = repo.blob(self.recovery.as_bytes())?;
        repo.reference(&self.pending, marker, false, "MAGS restore in progress")?;
        repo.reference(
            &self.recovery,
            self.head.parse()?,
            false,
            "MAGS prior task commit",
        )?;
        self.verify_refs(&repo)?;
        let lock = repo.path().join("index.lock");
        let mut out = fs::OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .open(&lock)?;
        let owned = Handle::from_file(out.try_clone()?)?;
        out.write_all(&prepared)?;
        out.sync_all()?;
        drop(out);
        self.original(&repo)?;
        self.verify_files(false)?;
        if !self.changes.is_empty() {
            let mut co = CheckoutBuilder::new();
            co.safe()
                .update_index(false)
                .remove_untracked(false)
                .remove_ignored(false)
                .overwrite_ignored(false)
                .disable_filters(true)
                .disable_pathspec_match(true);
            for change in &self.changes {
                co.path(change.path.as_str());
            }
            repo.checkout_tree(desired.as_object(), Some(&mut co))?;
        }
        self.original(&repo)?;
        self.verify_files(true)?;
        self.verify_refs(&repo)?;
        ensure!(
            Handle::from_path(&lock)? == owned && bounded(&lock, MAX_INDEX)? == prepared,
            "Git's lock was replaced. Inspect the task checkout."
        );
        fs::rename(&lock, repo.path().join("index"))?;
        refs.set_target(
            &reference,
            parent.id(),
            Some(&Signature::now("MAGS", "studio@localhost")?),
            "MAGS reviewed checkpoint restore",
        )?;
        refs.commit()?;
        self.verify_installed()?;
        Ok(true)
    }

    pub(crate) fn verify_installed(&self) -> Result<()> {
        let repo = Repository::open(&self.path)?;
        self.verify_head(&repo, &self.parent)?;
        self.verify_refs(&repo)?;
        let ids = identity(&repo, &self.path)?;
        let parent = repo.find_commit(self.parent.parse()?)?;
        ensure!(
            ids[..3] == self.identity[..3]
                && absent(&repo.path().join("index.lock"))
                && repo
                    .diff_tree_to_index(Some(&parent.tree()?), None, None)?
                    .deltas()
                    .len()
                    == 0,
            "Restored index could not be verified. Inspect the task checkout."
        );
        self.verify_files(true)
    }

    pub(crate) fn acknowledge(&self) -> Result<()> {
        let repo = Repository::open(&self.path)?;
        let mut refs = repo.transaction()?;
        refs.lock_ref(&self.pending)?;
        self.verify_installed()?;
        refs.remove(&self.pending)?;
        refs.commit()?;
        Ok(())
    }
}
