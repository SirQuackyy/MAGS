//! Read-only, per-path overwrite warnings. A status check is a snapshot,
//! never permission to update a worktree or assume a cloud binding.
use git2::{Repository, RepositoryState, Status, StatusOptions};
use std::{io::ErrorKind, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalRisk {
    NoReportedChange,
    Staged,
    Working,
    StagedAndWorking,
    Conflict,
    Untracked,
    Ignored,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferRisk {
    pub file: LocalRisk,
    pub companion: Option<LocalRisk>,
    pub operation: bool,
}

pub(super) fn inspect(repo: &Repository, path: &str) -> TransferRisk {
    let companion = path.strip_prefix("Assets/").and_then(|asset| {
        if let Some(p) = asset.strip_suffix(".meta") {
            (!p.is_empty()).then(|| format!("Assets/{p}"))
        } else {
            Some(format!("{path}.meta"))
        }
    });
    TransferRisk {
        file: local(repo, path),
        companion: companion.as_deref().map(|key| local(repo, key)),
        operation: repo.state() != RepositoryState::Clean
            || [
                "mags-save.pending",
                "mags-resolve.pending",
                "index.lock",
                "HEAD.lock",
            ]
            .iter()
            .any(|file| {
                !repo
                    .path()
                    .join(file)
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound)
            }),
    }
}

fn local(repo: &Repository, path: &str) -> LocalRisk {
    use LocalRisk::*;
    let Some(root) = repo.workdir() else {
        return Unknown;
    };
    if path.contains(['\\', ':'])
        || path
            .split('/')
            .any(|s| matches!(s, "" | "." | "..") || s.eq_ignore_ascii_case(".git"))
    {
        return Unsupported;
    }
    // A directory tree or symlink can mask a destructive path/type change.
    // Never resolve or recurse through either for a worktree comparison.
    let mut here = root.to_owned();
    let mut present = true;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        here.push(part);
        match here.symlink_metadata() {
            Ok(m)
                if (parts.peek().is_some() && m.is_dir())
                    || (parts.peek().is_none() && m.is_file()) =>
            {
                ()
            }
            Ok(_) => return Unsupported,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                present = false;
                break;
            }
            Err(_) => return Unknown,
        }
    }

    let Ok(mut index) = repo.index() else {
        return Unknown;
    };
    if index.read(true).is_err() {
        return Unknown;
    }
    let file = Path::new(path);
    for stage in 1..=3 {
        if let Some(entry) = index.get_path(file, stage) {
            return if entry.path == path.as_bytes() {
                Conflict
            } else {
                Unknown
            };
        }
    }
    let indexed = index.get_path(file, 0);
    if indexed.as_ref().is_some_and(|v| {
        v.path != path.as_bytes()
            || !matches!(v.mode, 0o100644 | 0o100755)
            || v.flags_extended != 0
            || v.flags & 0xc000 != 0
    }) {
        return Unsupported;
    }
    // Literal pathspecs, no index refresh or recursive untracked scan.
    let mut opts = StatusOptions::new();
    opts.disable_pathspec_match(true)
        .pathspec(path)
        .include_untracked(true)
        .include_ignored(true)
        .include_unreadable(true)
        .recurse_untracked_dirs(false)
        .exclude_submodules(true)
        .update_index(false)
        .no_refresh(true);
    let Ok(status) = repo.statuses(Some(&mut opts)) else {
        return Unknown;
    };
    let mut flags = Status::CURRENT;
    for row in status.iter() {
        if row.path_bytes() != path.as_bytes() {
            return Unknown;
        }
        flags |= row.status();
    }
    if flags.contains(Status::CONFLICTED) {
        return Conflict;
    }
    if flags.contains(Status::WT_UNREADABLE) {
        return Unknown;
    }
    if flags.contains(Status::IGNORED) {
        return Ignored;
    }
    let staged = flags.intersects(
        Status::INDEX_NEW
            | Status::INDEX_MODIFIED
            | Status::INDEX_DELETED
            | Status::INDEX_TYPECHANGE
            | Status::INDEX_RENAMED,
    );
    let working = flags.intersects(
        Status::WT_NEW
            | Status::WT_MODIFIED
            | Status::WT_DELETED
            | Status::WT_TYPECHANGE
            | Status::WT_RENAMED,
    );
    match (staged, working) {
        (true, true) => StagedAndWorking,
        (true, false) => Staged,
        (false, _) if present && indexed.is_none() => Untracked,
        (false, true) => Working,
        (false, false) if flags == Status::CURRENT && present == indexed.is_some() => {
            NoReportedChange
        }
        _ => Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::details::ROW_LIMIT;
    use super::super::preview;
    use super::*;
    use std::fs;

    #[test]
    fn deletions_and_type_changes_after_the_last_visible_row_count_on_both_sides() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let contents = repo.blob(b"ordinary document").unwrap();
        let linked = repo.blob(b"elsewhere").unwrap();
        let commit = |prior: Option<git2::Oid>, side: &str| {
            let mut b = repo.treebuilder(None).unwrap();
            if prior.is_none() {
                b.insert("Z-delete", contents, 0o100644).unwrap();
                b.insert("Z-link", contents, 0o100644).unwrap();
            } else {
                for i in 0..ROW_LIMIT {
                    b.insert(format!("New-{side}-{i:03}"), contents, 0o100644)
                        .unwrap();
                }
                b.insert("Z-link", linked, 0o120000).unwrap();
            }
            let tree = repo.find_tree(b.write().unwrap()).unwrap();
            let before = prior.map(|id| repo.find_commit(id).unwrap());
            repo.commit(
                None,
                &who,
                &who,
                side,
                &tree,
                &before.iter().collect::<Vec<_>>(),
            )
            .unwrap()
        };
        let base = commit(None, "base");
        let local = commit(Some(base), "ours");
        let remote = commit(Some(base), "theirs");
        let plan = preview(&repo, local, remote).unwrap();
        assert_eq!(
            (plan.incoming, plan.outgoing),
            (ROW_LIMIT + 2, ROW_LIMIT + 2)
        );
        assert_eq!(plan.files.len(), 2 * ROW_LIMIT);
        assert!(plan.files.iter().all(|f| f.change == "Added"));
        for risk in [plan.incoming_risk, plan.outgoing_risk] {
            assert_eq!((risk.deleted, risk.type_changed, risk.modified), (1, 1, 0));
        }
    }

    #[test]
    fn inspects_untracked_ignored_staged_working_and_paired_risks_without_refreshing_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let repo = Repository::init(root).unwrap();
        let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let mut index = repo.index().unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        for file in [
            "Assets/Study.png",
            "Assets/Study.png.meta",
            "Notes.txt",
            "Other.txt",
        ] {
            fs::write(root.join(file), "committed").unwrap();
            index.add_path(Path::new(file)).unwrap();
        }
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        repo.commit(Some("HEAD"), &who, &who, "Fixture", &tree, &[])
            .unwrap();
        fs::write(root.join("Assets/Study.png.meta"), "local import notes").unwrap();
        fs::write(root.join("Notes.txt"), "local changes").unwrap();
        index.add_path(Path::new("Notes.txt")).unwrap();
        index.write().unwrap();
        fs::write(root.join("Untracked.txt"), "not in the index").unwrap();
        fs::write(root.join(".gitignore"), "/Ignored.txt\n").unwrap();
        fs::write(root.join("Ignored.txt"), "private notes").unwrap();
        let before = fs::read(repo.path().join("index")).unwrap();
        let picture = inspect(&repo, "Assets/Study.png");
        assert_eq!(picture.file, LocalRisk::NoReportedChange);
        assert_eq!(picture.companion, Some(LocalRisk::Working));
        let meta = inspect(&repo, "Assets/Study.png.meta");
        assert_eq!(meta.file, LocalRisk::Working);
        assert_eq!(meta.companion, Some(LocalRisk::NoReportedChange));
        assert_eq!(local(&repo, "Untracked.txt"), LocalRisk::Untracked);
        assert_eq!(local(&repo, "Ignored.txt"), LocalRisk::Ignored);
        assert_eq!(local(&repo, "Notes.txt"), LocalRisk::Staged);
        assert_eq!(local(&repo, "Other.txt"), LocalRisk::NoReportedChange);
        assert_eq!(local(&repo, "Missing.txt"), LocalRisk::NoReportedChange);
        assert_eq!(local(&repo, "../Elsewhere"), LocalRisk::Unsupported);
        fs::write(root.join("Notes.txt"), "edited after staging").unwrap();
        assert_eq!(local(&repo, "Notes.txt"), LocalRisk::StagedAndWorking);
        fs::write(repo.path().join("mags-save.pending"), b"foreign").unwrap();
        assert!(inspect(&repo, "Notes.txt").operation);
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
        assert_eq!(
            fs::read(repo.path().join("mags-save.pending")).unwrap(),
            b"foreign"
        );
    }

    #[cfg(unix)]
    #[test]
    fn linked_parents_and_file_directory_changes_cannot_be_reported_as_clean() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        fs::create_dir(dir.path().join("Real")).unwrap();
        symlink("Real", dir.path().join("Assets")).unwrap();
        for key in [
            "Assets",
            "Assets/Note.txt",
            "Real",
            "Real/../Other",
            ".git/info",
            "A//B",
        ] {
            assert_eq!(local(&repo, key), LocalRisk::Unsupported, "{key}");
        }
    }
}
