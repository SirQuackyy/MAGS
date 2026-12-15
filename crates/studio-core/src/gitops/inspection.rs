//! Local-only Git evidence. No refresh from origin, no smudge filters, no
//! implicit parent-repository discovery and no assumption about cloud storage.
use git2::{BranchType, Repository};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepositoryStatus {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<(usize, usize)>,
    pub conflicts: Option<usize>,
    pub pointers: Option<usize>,
    pub inspected: usize,
    pub total: usize,
    pub detached: bool,
}

fn lfs_pointer(content: &[u8]) -> bool {
    let Ok(body) = std::str::from_utf8(content) else {
        return false;
    };
    let mut lines = body.lines();
    if lines.next() != Some("version https://git-lfs.github.com/spec/v1") {
        return false;
    }
    let mut oid = false;
    let mut size = false;
    for line in lines {
        if let Some(value) = line.strip_prefix("oid sha256:") {
            if oid || value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                return false;
            }
            oid = true;
        } else if let Some(value) = line.strip_prefix("size ") {
            if size || value.parse::<u64>().is_err() {
                return false;
            }
            size = true;
        } else if !line.starts_with("ext-") {
            return false;
        }
    }
    oid && size
}

pub fn inspect(root: &Path) -> Option<RepositoryStatus> {
    let root = root.canonicalize().ok()?;
    let repo = Repository::open(&root).ok()?;
    if repo.workdir()?.canonicalize().ok()? != root {
        return None;
    }
    let mut result = RepositoryStatus::default();
    if let Ok(head) = repo.head() {
        result.detached = !head.is_branch();
        result.head = head.target().map(|id| id.to_string());
        if head.is_branch() {
            result.branch = head.shorthand().ok().map(str::to_owned);
            result.upstream = (|| {
                let branch = repo
                    .find_branch(result.branch.as_deref()?, BranchType::Local)
                    .ok()?;
                let upstream = branch.upstream().ok()?;
                repo.graph_ahead_behind(head.target()?, upstream.get().target()?)
                    .ok()
            })();
        }
    } else {
        result.branch = repo.find_reference("HEAD").ok().and_then(|r| {
            r.symbolic_target()
                .ok()??
                .strip_prefix("refs/heads/")
                .map(str::to_owned)
        });
    }
    if let Ok(index) = repo.index() {
        result.total = index.len();
        result.conflicts = index
            .conflicts()
            .ok()
            .and_then(|rows| rows.collect::<Result<Vec<_>, _>>().ok().map(|v| v.len()));
        if let Ok(db) = repo.odb() {
            let mut count = 0;
            for entry in index.iter().take(4096) {
                // Avoid dereferencing untrusted workspace links, large binary
                // blobs, submodules, and missing promisor data.
                if matches!(entry.mode, 0o100644 | 0o100755) {
                    let Ok((length, _)) = db.read_header(entry.id) else {
                        break;
                    };
                    if length <= 1024 {
                        let Ok(blob) = db.read(entry.id) else { break };
                        if lfs_pointer(blob.data()) {
                            count += 1;
                        }
                    }
                }
                result.inspected += 1;
            }
            result.pointers = Some(count);
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_parent_or_remote_inference() {
        let dir = tempfile::tempdir().unwrap();
        assert!(inspect(dir.path()).is_none());
        let repo = Repository::init(dir.path()).unwrap();
        let child = dir.path().join("other");
        std::fs::create_dir(&child).unwrap();
        assert!(inspect(&child).is_none());
        let value = inspect(dir.path()).unwrap();
        assert_eq!((value.head, value.upstream), (None, None));
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 88\n",
            "ab".repeat(32)
        );
        std::fs::write(dir.path().join("mesh"), pointer).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("mesh")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let id = repo
            .commit(Some("HEAD"), &author, &author, "local", &tree, &[])
            .unwrap();
        let value = inspect(dir.path()).unwrap();
        assert_eq!(value.head, Some(id.to_string()));
        assert_eq!(value.pointers, Some(1));
        assert_eq!(value.conflicts, Some(0));
        assert_eq!(value.upstream, None);
        repo.set_head_detached(id).unwrap();
        let value = inspect(dir.path()).unwrap();
        assert!(value.detached && value.branch.is_none());
    }
}
