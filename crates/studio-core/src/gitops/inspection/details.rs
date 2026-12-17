//! Small, local evidence for an open Workspace. Never check out a revision,
//! open file contents for display, invoke Git, or resolve a remote.
use git2::{Index, IndexEntry, Oid, Repository, Status, StatusOptions};

pub const ROW_LIMIT: usize = 100;
const HISTORY_LIMIT: usize = 32;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Details {
    pub interrupted: Option<super::recovery::resolve::Interrupted>,
    pub interruption_proof: Option<super::recovery::resolve::InterruptionProof>,
    pub transfer: Option<super::BranchPreview>,
    pub push_scope: Option<super::PushScope>,
    pub origin: Option<super::OriginReview>,
    pub history: Option<Vec<Revision>>,
    pub changes: Option<(usize, Vec<Change>)>,
    pub conflicts: Option<Vec<Conflict>>,
    pub pointers: Vec<Pointer>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Revision {
    pub id: String,
    pub summary: String,
    pub parents: Vec<String>,
    pub parent_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub path: String,
    pub staged: &'static str,
    pub working: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stage {
    pub(super) regular: bool,
    pub(super) exact: bool,
    pub mode: u32,
    pub path: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    pub base: Option<Stage>,
    pub local: Option<Stage>,
    pub incoming: Option<Stage>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pointer {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

// Labels are display-only. Never use truncated or lossy names to address a file.
pub(super) fn label(raw: &[u8]) -> String {
    let bounded = &raw[..raw.len().min(2048)];
    let text = String::from_utf8_lossy(bounded);
    let mut chars = text.chars().map(|c| match c {
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '�',
        c if c.is_control() => ' ',
        c => c,
    });
    let mut value: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() || bounded.len() != raw.len() {
        value.push('…');
    }
    value
}

fn history(repo: &Repository, mut id: Oid) -> Option<Vec<Revision>> {
    let mut out = Vec::new();
    for _ in 0..HISTORY_LIMIT {
        let commit = repo.find_commit(id).ok()?;
        out.push(Revision {
            id: id.to_string(),
            summary: label(commit.summary_bytes().unwrap_or_default()),
            parents: commit.parent_ids().take(2).map(|v| v.to_string()).collect(),
            parent_count: commit.parent_count(),
        });
        if commit.parent_count() == 0 {
            break;
        }
        id = commit.parent_id(0).ok()?;
    }
    Some(out)
}

fn describe(flags: Status, index: bool) -> &'static str {
    if flags.contains(Status::CONFLICTED) {
        return "Conflict";
    }
    let options = if index {
        [
            (Status::INDEX_NEW, "Added"),
            (Status::INDEX_MODIFIED, "Modified"),
            (Status::INDEX_DELETED, "Deleted"),
            (Status::INDEX_RENAMED, "Renamed"),
            (Status::INDEX_TYPECHANGE, "Type changed"),
        ]
    } else {
        if flags.contains(Status::WT_UNREADABLE) {
            return "Unreadable";
        }
        [
            (Status::WT_NEW, "Untracked"),
            (Status::WT_MODIFIED, "Modified"),
            (Status::WT_DELETED, "Deleted"),
            (Status::WT_RENAMED, "Renamed"),
            (Status::WT_TYPECHANGE, "Type changed"),
        ]
    };
    options
        .into_iter()
        .find(|(bit, _)| flags.contains(*bit))
        .map_or("—", |(_, text)| text)
}

pub(super) fn status_rows(repo: &Repository) -> Option<git2::Statuses<'_>> {
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .include_unreadable(true)
        .recurse_untracked_dirs(false)
        .include_ignored(false)
        .exclude_submodules(true)
        .update_index(false)
        .no_refresh(true);
    repo.statuses(Some(&mut opts)).ok()
}

pub(super) fn changes(repo: &Repository) -> Option<(usize, Vec<Change>)> {
    Some(change_labels(&status_rows(repo)?))
}

pub(super) fn change_labels(rows: &git2::Statuses<'_>) -> (usize, Vec<Change>) {
    (rows.len(), display_changes(rows, ROW_LIMIT))
}

pub(super) fn display_changes(rows: &git2::Statuses<'_>, limit: usize) -> Vec<Change> {
    rows.iter()
        .take(limit)
        .map(|row| {
            let flags = row.status();
            Change {
                path: label(row.path_bytes()),
                staged: describe(flags, true),
                working: describe(flags, false),
            }
        })
        .collect()
}

fn stage(entry: IndexEntry) -> Stage {
    let path = label(&entry.path);
    Stage {
        exact: path.as_bytes() == entry.path,
        regular: matches!(entry.mode, 0o100644 | 0o100755),
        mode: entry.mode,
        path,
        id: entry.id.to_string(),
    }
}

impl Details {
    pub(super) fn read(repo: &Repository, head: Option<&str>) -> Self {
        let history = head
            .and_then(|s| Oid::from_str(s).ok())
            .and_then(|id| history(repo, id));
        let (interrupted, interruption_proof) = repo
            .workdir()
            .map(super::recovery::resolve::interruption)
            .unwrap_or_default();
        Self {
            interrupted,
            interruption_proof,
            history,
            ..Self::default()
        }
    }
}

pub(super) fn conflicts(index: &Index, details: Option<&mut Details>) -> Option<usize> {
    let mut count = 0;
    let mut out = Vec::new();
    for entry in index.conflicts().ok()? {
        let row = entry.ok()?;
        count += 1;
        if details.is_some() && out.len() < ROW_LIMIT {
            out.push(Conflict {
                base: row.ancestor.map(stage),
                local: row.our.map(stage),
                incoming: row.their.map(stage),
            });
        }
    }
    if let Some(details) = details {
        details.conflicts = Some(out);
    }
    Some(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitops::inspection::{inspect, inspect_workspace, lfs_pointer};
    use std::fs;
    use std::path::Path;

    #[test]
    fn browsing_local_changes_preserves_index_head_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let repo = Repository::init(root).unwrap();
        let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 972\n",
            "ab".repeat(32)
        );
        let mut index = repo.index().unwrap();
        for (name, data) in [("Model.pointer", pointer.as_str()), ("Note.txt", "base")] {
            fs::write(root.join(name), data).unwrap();
            index.add_path(Path::new(name)).unwrap();
        }
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let first = repo
            .commit(Some("HEAD"), &who, &who, "Initial import", &tree, &[])
            .unwrap();
        let parent = repo.find_commit(first).unwrap();
        let second = repo
            .commit(
                Some("HEAD"),
                &who,
                &who,
                "Review material",
                &tree,
                &[&parent],
            )
            .unwrap();
        fs::write(root.join("Note.txt"), "staged").unwrap();
        index.add_path(Path::new("Note.txt")).unwrap();
        index.write().unwrap();
        fs::write(root.join("Note.txt"), "new working copy").unwrap();
        fs::write(root.join("Draft.txt"), "private draft").unwrap();
        let bytes = fs::read(repo.path().join("index")).unwrap();
        assert!(inspect(root).unwrap().details.is_none());
        let status = inspect_workspace(root).unwrap();
        assert_eq!(status.head, Some(second.to_string()));
        let data = status.details.unwrap();
        let history = data.history.unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].summary, "Review material");
        assert_eq!(history[0].parents, [first.to_string()]);
        assert_eq!(data.pointers.len(), 1);
        assert_eq!(
            data.pointers[0],
            Pointer {
                path: "Model.pointer".into(),
                sha256: "ab".repeat(32),
                bytes: 972
            }
        );
        let (total, rows) = data.changes.unwrap();
        assert_eq!(total, 2);
        assert!(rows
            .iter()
            .any(|v| v.path == "Draft.txt" && v.working == "Untracked"));
        assert!(rows
            .iter()
            .any(|v| v.path == "Note.txt" && v.staged == "Modified" && v.working == "Modified"));
        assert_eq!(data.conflicts, Some(Vec::new()));
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), bytes);
        assert_eq!(
            fs::read_to_string(root.join("Note.txt")).unwrap(),
            "new working copy"
        );
        assert_eq!(repo.head().unwrap().target(), Some(second));
    }

    #[test]
    fn missing_side_is_not_a_zero_digest_and_conflict_survives_inspection() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let mut index = repo.index().unwrap();
        let name = Path::new("Note.txt");
        fs::write(dir.path().join(name), "unresolved").unwrap();
        index.add_path(name).unwrap();
        let mut entry = index.get_path(name, 0).unwrap();
        index.remove_path(name).unwrap();
        let base = repo.blob(b"base").unwrap();
        let incoming = repo.blob(b"incoming").unwrap();
        for (stage, id) in [(1, base), (3, incoming)] {
            entry.id = id;
            entry.flags = (entry.flags & !0x3000) | (stage << 12);
            index.add(&entry).unwrap();
        }
        index.write().unwrap();
        let bytes = fs::read(repo.path().join("index")).unwrap();
        let status = inspect_workspace(dir.path()).unwrap();
        assert_eq!(status.conflicts, Some(1));
        let mut conflicts = status.details.unwrap().conflicts.unwrap();
        assert_eq!(conflicts.len(), 1);
        let item = conflicts.pop().unwrap();
        assert_eq!(item.base.unwrap().id, base.to_string());
        assert!(item.local.is_none());
        assert_eq!(item.incoming.unwrap().id, incoming.to_string());
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), bytes);
        assert!(repo.index().unwrap().has_conflicts());
    }

    #[test]
    fn bounded_names_and_no_ambiguous_lfs_claims() {
        assert_eq!(label(b"note\n\x1b.txt"), "note  .txt");
        assert_eq!(label("⚓".repeat(4096).as_bytes()).chars().count(), 241);
        let record = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 3\n",
            "ef".repeat(32)
        );
        for other in ["size 3\n", "other\n", "oid sha256:00\n"] {
            assert!(lfs_pointer(format!("{record}{other}").as_bytes()).is_none());
        }
        assert!(lfs_pointer(record.replace("size 3", "size +3").as_bytes()).is_none());
    }
}
