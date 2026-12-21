//! Read three existing committed versions on demand. The common ancestor,
//! local branch and tracking ref are checked on both sides of decoding.
//! No fetch, local index lookup, filters, worktree access or write.
use super::super::{compare::compare_objects, CompareError, Comparison, Conflict, Stage};
use super::{risk, BranchPreview, TransferFile, TransferRisk};
use git2::{BranchType, Oid, Repository};
use std::path::Path;
use CompareError::*;

impl TransferFile {
    pub fn can_compare(&self) -> bool {
        self.exact
            && !self.path.contains(['\\', ':'])
            && self
                .path
                .split('/')
                .all(|p| !matches!(p, "" | "." | "..") && !p.eq_ignore_ascii_case(".git"))
    }
}

// A missing tree object is a failure. Only an actual missing entry in an
// existing tree can be shown as an absent file.
fn from_tree(repo: &Repository, tip: Oid, path: &str) -> Result<Option<Stage>, CompareError> {
    let mut tree = repo
        .find_commit(tip)
        .and_then(|c| c.tree())
        .map_err(|_| Unavailable)?;
    let mut parts = path.split('/').peekable();
    while let Some(name) = parts.next() {
        let next = {
            let Some(item) = tree.get_name(name) else {
                return Ok(None);
            };
            if item.name_bytes() != name.as_bytes() {
                return Err(Unsupported);
            }
            let mode = item.filemode();
            if parts.peek().is_none() {
                if !matches!(mode, 0o100644 | 0o100755) {
                    return Err(Unsupported);
                }
                return Ok(Some(Stage {
                    regular: true,
                    exact: true,
                    path: path.to_owned(),
                    id: item.id().to_string(),
                    mode: mode as u32,
                }));
            }
            if mode != 0o040000 {
                return Err(Unsupported);
            }
            item.id()
        };
        tree = repo.find_tree(next).map_err(|_| Unavailable)?;
    }
    Err(Unsupported)
}

impl BranchPreview {
    pub fn compare(
        &self,
        root: &Path,
        branch: &str,
        head: &str,
        index: usize,
    ) -> Result<(Conflict, Comparison), CompareError> {
        self.read(root, branch, head, index, |_, _| ())
            .map(|(target, preview, ())| (target, preview))
    }

    /// In addition to committed content, check only local status for the
    /// chosen path and its possible Unity companion. Recheck both refs
    /// around the whole operation. No working bytes are used for previews.
    pub fn compare_with_risk(
        &self,
        root: &Path,
        branch: &str,
        head: &str,
        index: usize,
    ) -> Result<(Conflict, Comparison, TransferRisk), CompareError> {
        self.read(root, branch, head, index, risk::inspect)
    }

    fn read<T>(
        &self,
        root: &Path,
        branch: &str,
        head: &str,
        index: usize,
        inspect: impl FnOnce(&Repository, &str) -> T,
    ) -> Result<(Conflict, Comparison, T), CompareError> {
        let file = self.files.get(index).ok_or(Stale)?;
        let tracked_ref = self.tracked_ref.as_deref().ok_or(Unsupported)?;
        if !file.can_compare() || branch.is_empty() || tracked_ref.is_empty() {
            return Err(Unsupported);
        }
        let root = root.canonicalize().map_err(|_| Unavailable)?;
        let verify = || {
            let repo = Repository::open(&root).map_err(|_| Unavailable)?;
            if repo.workdir().and_then(|p| p.canonicalize().ok()).as_ref() != Some(&root) {
                return Err(Unsupported);
            }
            let (local, remote) = {
                let actual = repo.head().map_err(|_| Stale)?;
                if !actual.is_branch() || actual.shorthand().ok() != Some(branch) {
                    return Err(Stale);
                }
                let local = actual.target().ok_or(Stale)?;
                let sender = repo
                    .find_branch(branch, BranchType::Local)
                    .map_err(|_| Stale)?;
                let upstream = sender.upstream().map_err(|_| Stale)?;
                let remote = upstream.get().target().ok_or(Stale)?;
                if super::push_scope(&repo, branch) != self.push_scope
                    || local.to_string() != head
                    || sender.get().target() != Some(local)
                    || upstream.get().name_bytes() != tracked_ref.as_bytes()
                    || remote.to_string() != self.upstream
                {
                    return Err(Stale);
                }
                (local, remote)
            };
            let base = repo.merge_base(local, remote).map_err(|_| Stale)?;
            if base.to_string() != self.base {
                return Err(Stale);
            }
            Ok((repo, [base, local, remote]))
        };
        let (repo, [base, local, remote]) = verify()?;
        let target = Conflict {
            base: from_tree(&repo, base, &file.path)?,
            local: from_tree(&repo, local, &file.path)?,
            incoming: from_tree(&repo, remote, &file.path)?,
        };
        let [before, ours, theirs] = target.stages();
        let selected = if file.incoming { theirs } else { ours };
        if before.map(|s| &s.id) != file.before.as_ref()
            || selected.map(|s| &s.id) != file.after.as_ref()
            || target.exact_path() != Some(file.path.as_str())
            || before == selected
        {
            return Err(Stale);
        }
        let data = compare_objects(&repo, &target)?;
        let local_status = inspect(&repo, &file.path);
        verify()?;
        Ok((target, data, local_status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitops::inspection::{inspect_workspace, StagePreview};
    use std::fs;

    #[test]
    fn reads_tracked_commits_only_and_denies_changed_or_rebound_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let repo = Repository::init(root).unwrap();
        let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let commit = |data: &[u8], previous: Option<Oid>| {
            let mut builder = repo.treebuilder(None).unwrap();
            builder
                .insert("Level.txt", repo.blob(data).unwrap(), 0o100644)
                .unwrap();
            let t = repo.find_tree(builder.write().unwrap()).unwrap();
            let p = previous.map(|id| repo.find_commit(id).unwrap());
            repo.commit(
                None,
                &who,
                &who,
                "change",
                &t,
                &p.iter().collect::<Vec<_>>(),
            )
            .unwrap()
        };
        let base = commit(b"Day", None);
        let ours = commit(b"Noon", Some(base));
        let theirs = commit(b"Evening", Some(base));
        repo.reference("refs/heads/level", ours, true, "fixture")
            .unwrap();
        repo.set_head("refs/heads/level").unwrap();
        repo.remote("origin", "https://example.invalid/unavailable")
            .unwrap();
        for named in ["level", "other"] {
            repo.reference(
                &format!("refs/remotes/origin/{named}"),
                theirs,
                true,
                "fixture",
            )
            .unwrap();
        }
        let mut local = repo.find_branch("level", BranchType::Local).unwrap();
        local.set_upstream(Some("origin/level")).unwrap();
        let work = root.join("Level.txt");
        fs::write(&work, "uncommitted edit").unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("Level.txt")).unwrap();
        idx.write().unwrap();
        let original = fs::read(repo.path().join("index")).unwrap();
        fs::write(&work, "unsaved draft").unwrap();
        let plan = inspect_workspace(root)
            .unwrap()
            .details
            .unwrap()
            .transfer
            .unwrap();
        let read = |i| plan.compare(root, "level", &ours.to_string(), i);
        for i in [0, 1] {
            let (target, data) = read(i).unwrap();
            assert_eq!(target.exact_path(), Some("Level.txt"));
            for (stage, expected) in data.stages.iter().zip(["Day", "Noon", "Evening"]) {
                assert!(
                    matches!(stage,StagePreview::Text{lines,..} if lines.len()==1 && lines[0]==expected)
                );
            }
        }
        let (_, _, risk) = plan
            .compare_with_risk(root, "level", &ours.to_string(), 0)
            .unwrap();
        assert_eq!(risk.file, super::super::LocalRisk::StagedAndWorking);
        assert_eq!(risk.companion, None);
        assert!(!risk.operation);
        assert!(matches!(read(2), Err(Stale)));
        assert!(matches!(
            plan.compare(root, "wrong", &ours.to_string(), 0),
            Err(Stale)
        ));
        assert!(matches!(
            plan.compare(root, "level", &base.to_string(), 0),
            Err(Stale)
        ));
        // The file and both refs can stay identical while the configured
        // destination changes. Even two custom URLs have distinct bindings.
        let mut config = repo.config().unwrap();
        let url = "remote.origin.pushurl";
        config.set_str(url, "file:///first.git").unwrap();
        assert!(matches!(read(0), Err(Stale)));
        let custom = inspect_workspace(root)
            .unwrap()
            .details
            .unwrap()
            .transfer
            .unwrap();
        assert!(custom.compare(root, "level", &ours.to_string(), 0).is_ok());
        config.set_str(url, "file:///replacement.git").unwrap();
        assert!(matches!(
            custom.compare(root, "level", &ours.to_string(), 0),
            Err(Stale)
        ));
        config.remove(url).unwrap();
        assert!(read(0).is_ok());
        local.set_upstream(Some("origin/other")).unwrap();
        assert!(matches!(read(0), Err(Stale)));
        assert!(matches!(
            plan.compare_with_risk(root, "level", &ours.to_string(), 0),
            Err(Stale)
        ));
        local.set_upstream(Some("origin/level")).unwrap();
        repo.reference("refs/remotes/origin/level", base, true, "fixture")
            .unwrap();
        assert!(matches!(read(0), Err(Stale)));
        assert_eq!(original, fs::read(repo.path().join("index")).unwrap());
        assert_eq!(fs::read(&work).unwrap(), b"unsaved draft");
    }

    #[test]
    fn missing_nested_paths_differ_from_links_and_unavailable_objects() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let mut folder = repo.treebuilder(None).unwrap();
        let oid = repo.blob(b"local").unwrap();
        folder.insert("Link", oid, 0o120000).unwrap();
        folder.insert("Note", oid, 0o100644).unwrap();
        let mut top = repo.treebuilder(None).unwrap();
        top.insert("Nested", folder.write().unwrap(), 0o040000)
            .unwrap();
        let tree = repo.find_tree(top.write().unwrap()).unwrap();
        let tip = repo.commit(None, &who, &who, "nested", &tree, &[]).unwrap();
        assert_eq!(
            from_tree(&repo, tip, "Nested/Note").unwrap().unwrap().id,
            oid.to_string()
        );
        assert_eq!(from_tree(&repo, tip, "Nested/Missing").unwrap(), None);
        assert_eq!(from_tree(&repo, tip, "Nested/Link"), Err(Unsupported));
        assert_eq!(from_tree(&repo, tip, "Nested/Link/Note"), Err(Unsupported));
        assert_eq!(from_tree(&repo, oid, "Nested/Note"), Err(Unavailable));
    }

    #[test]
    fn display_names_never_enable_lossy_or_unsafe_paths() {
        let mut f = TransferFile {
            exact: true,
            path: "Assets/Scene/Lighting.mat".into(),
            incoming: true,
            change: "Added",
            before: None,
            after: None,
        };
        assert!(f.can_compare());
        f.exact = false;
        assert!(!f.can_compare());
        f.exact = true;
        for path in [".git/path", "foo/../bar", "foo\\bar", "foo//bar", "D:/foo"] {
            f.path = path.into();
            assert!(!f.can_compare());
        }
    }
}
