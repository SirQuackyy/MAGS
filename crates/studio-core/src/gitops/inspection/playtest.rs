//! Read the Git checkout actually open in Unity. A branch name, the selected
//! workflow and an old Workspace scan are not evidence for a new test run.
use git2::{Repository, RepositoryState, StatusOptions};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlaytestRevision {
    Clean(String),
    Dirty,
    Changed,
    #[default]
    Unverified,
}

/// Local only. Do not infer a parent repository or accept sparse checkouts,
/// unexamined submodules, interrupted operations or hidden index changes.
/// Ignored files and Unity's in-memory state are outside this Git observation.
pub fn playtest_revision(root: &Path) -> PlaytestRevision {
    read(root).unwrap_or_default()
}

fn read(root: &Path) -> Option<PlaytestRevision> {
    let root = root.canonicalize().ok()?;
    let repo = Repository::open(&root).ok()?;
    if repo.workdir()?.canonicalize().ok()? != root || repo.state() != RepositoryState::Clean {
        return None;
    }
    let head = repo.head().ok()?.peel_to_commit().ok()?.id();
    let index = repo.index().ok()?;
    if index.has_conflicts()
        || index
            .iter()
            .any(|e| e.mode == 0o160000 || e.flags_extended != 0 || e.flags & 0xc000 != 0)
    {
        return None;
    }
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(false)
        .include_ignored(false);
    // Count entries directly, including paths not representable in UTF-8.
    let statuses = repo.statuses(Some(&mut opts)).ok()?;
    if !statuses.is_empty() {
        return Some(PlaytestRevision::Dirty);
    }
    if repo.state() != RepositoryState::Clean || repo.head().ok()?.target()? != head {
        return Some(PlaytestRevision::Changed);
    }
    Some(PlaytestRevision::Clean(head.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{playtest_revision, Path, PlaytestRevision::*, Repository};

    #[test]
    fn playtest_revision_is_full_local_head_only_on_a_clean_exact_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(playtest_revision(root), Unverified);
        let repo = Repository::init(root).unwrap();
        assert_eq!(playtest_revision(root), Unverified);
        let asset = root.join("cue");
        std::fs::write(&asset, "first").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("cue")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let id = repo
            .commit(Some("HEAD"), &author, &author, "local", &tree, &[])
            .unwrap();
        assert_eq!(playtest_revision(root), Clean(id.to_string()));
        repo.set_head_detached(id).unwrap();
        assert_eq!(playtest_revision(root), Clean(id.to_string()));
        let child = root.join("child");
        std::fs::create_dir(&child).unwrap();
        assert_eq!(playtest_revision(&child), Unverified);
        let extra = child.join("extra");
        std::fs::write(&extra, "untracked").unwrap();
        assert_eq!(playtest_revision(root), Dirty);
        std::fs::remove_file(&extra).unwrap();
        std::fs::write(&asset, "edited").unwrap();
        assert_eq!(playtest_revision(root), Dirty);
        index.add_path(Path::new("cue")).unwrap();
        index.write().unwrap();
        assert_eq!(playtest_revision(root), Dirty);
    }
}
