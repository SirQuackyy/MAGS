//! A preview of tracked commits only. No contact with a remote, credentials,
//! smudge filters, project writes or assumptions about an archive branch.
mod compare;
mod push;
pub(super) use push::push_scope;
pub use push::{PushNotice, PushScope};
mod risk;
use super::details::{label, ROW_LIMIT};
use git2::{Delta, DiffOptions, Oid, Repository};
pub use risk::{LocalRisk, TransferRisk};

pub(super) fn path_risk(repo: &Repository, path: &str) -> TransferRisk {
    risk::inspect(repo, path)
}

#[derive(Debug, Clone, PartialEq)]
pub struct BranchPreview {
    pub(super) push_scope: Option<PushScope>,
    pub tracked_ref: Option<String>,
    pub upstream: String,
    pub base: String,
    pub incoming: usize,
    pub outgoing: usize,
    pub incoming_risk: BranchRisk,
    pub outgoing_risk: BranchRisk,
    pub files: Vec<TransferFile>,
}

/// Whole committed delta, before truncating the list of visible paths.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BranchRisk {
    pub deleted: usize,
    pub type_changed: usize,
    pub modified: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TransferFile {
    exact: bool,
    pub path: String,
    pub incoming: bool,
    pub change: &'static str,
    pub before: Option<String>,
    pub after: Option<String>,
}

pub(super) fn preview(repo: &Repository, local: Oid, upstream: Oid) -> Option<BranchPreview> {
    let base = repo.merge_base(local, upstream).ok()?;
    let mut files = Vec::new();
    let from = repo.find_commit(base).ok()?.tree().ok()?;
    let mut changes = |tip: Oid, incoming: bool| -> Option<(usize, BranchRisk)> {
        let mut risk = BranchRisk::default();
        if tip == base {
            return Some((0, risk));
        }
        let to = repo.find_commit(tip).ok()?.tree().ok()?;
        let mut opts = DiffOptions::new();
        opts.skip_binary_check(true).include_typechange(true);
        let diff = repo
            .diff_tree_to_tree(Some(&from), Some(&to), Some(&mut opts))
            .ok()?;
        for (row, delta) in diff.deltas().enumerate() {
            match delta.status() {
                Delta::Deleted => risk.deleted += 1,
                Delta::Typechange => risk.type_changed += 1,
                Delta::Added => (),
                _ => risk.modified += 1,
            }
            if row >= ROW_LIMIT {
                continue;
            }
            let old = delta.old_file();
            let new = delta.new_file();
            let raw = new.path_bytes().or_else(|| old.path_bytes())?;
            let path = label(raw);
            files.push(TransferFile {
                exact: path.as_bytes() == raw,
                path,
                incoming,
                change: match delta.status() {
                    Delta::Added => "Added",
                    Delta::Deleted => "Deleted",
                    Delta::Modified => "Modified",
                    Delta::Typechange => "Type changed",
                    _ => "Changed",
                },
                before: (!old.id().is_zero()).then(|| old.id().to_string()),
                after: (!new.id().is_zero()).then(|| new.id().to_string()),
            });
        }
        Some((diff.deltas().len(), risk))
    };
    let (incoming, incoming_risk) = changes(upstream, true)?;
    let (outgoing, outgoing_risk) = changes(local, false)?;
    Some(BranchPreview {
        push_scope: None,
        tracked_ref: None,
        upstream: upstream.to_string(),
        base: base.to_string(),
        incoming,
        outgoing,
        incoming_risk,
        outgoing_risk,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::super::inspect_workspace;
    use super::*;
    use git2::Signature;
    use std::fs;
    use std::path::Path;

    #[test]
    fn workspace_keeps_push_scope_even_without_a_cached_delta_or_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let repo = Repository::init(root).unwrap();
        let who = Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let tree = repo
            .find_tree(repo.treebuilder(None).unwrap().write().unwrap())
            .unwrap();
        let head = repo
            .commit(Some("refs/heads/scene"), &who, &who, "base", &tree, &[])
            .unwrap();
        repo.set_head("refs/heads/scene").unwrap();
        repo.remote("mags-fixture", "file:///offline.git").unwrap();
        let mut cfg = repo.config().unwrap();
        cfg.set_str("branch.scene.pushremote", "mags-fixture")
            .unwrap();
        cfg.set_bool("remote.mags-fixture.mirror", true).unwrap();
        let inspect = |expected| {
            let state = inspect_workspace(root).unwrap();
            assert_eq!(state.upstream, expected);
            let details = state.details.unwrap();
            assert!(details.transfer.is_none());
            assert!(details
                .push_scope
                .unwrap()
                .notices
                .contains(&PushNotice::Mirror));
            assert_eq!(repo.head().unwrap().target(), Some(head));
            assert!(!repo.path().join("FETCH_HEAD").exists());
        };
        inspect(None);
        repo.reference("refs/remotes/mags-fixture/scene", head, true, "fixture")
            .unwrap();
        repo.find_branch("scene", git2::BranchType::Local)
            .unwrap()
            .set_upstream(Some("mags-fixture/scene"))
            .unwrap();
        inspect(Some((0, 0)));
    }

    #[test]
    fn compares_each_side_to_shared_base_without_including_working_changes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let who = Signature::now("Studio Lab", "lab@example.invalid").unwrap();
        let commit = |name: &str, parent: Option<Oid>, value: &[u8]| {
            let mut builder = repo.treebuilder(None).unwrap();
            builder
                .insert(name, repo.blob(value).unwrap(), 0o100644)
                .unwrap();
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            let p = parent.map(|id| repo.find_commit(id).unwrap());
            repo.commit(None, &who, &who, name, &tree, &p.iter().collect::<Vec<_>>())
                .unwrap()
        };
        let base = commit("Pier.cs", None, b"base");
        let local = commit("Pier.cs", Some(base), b"local");
        let remote = commit("Lighting.cs", Some(base), b"remote");
        let local_ref = "refs/heads/pier";
        let remote_ref = "refs/remotes/origin/pier";
        repo.reference(local_ref, local, true, "fixture").unwrap();
        repo.set_head(local_ref).unwrap();
        repo.remote("origin", "https://example.invalid/fixture")
            .unwrap();
        repo.reference(remote_ref, remote, true, "fixture").unwrap();
        repo.find_branch("pier", git2::BranchType::Local)
            .unwrap()
            .set_upstream(Some("origin/pier"))
            .unwrap();
        let work = dir.path().join("Draft.txt");
        fs::write(&work, b"working").unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("Draft.txt")).unwrap();
        idx.write().unwrap();
        let snapshot = fs::read(repo.path().join("index")).unwrap();
        let s = inspect_workspace(dir.path()).unwrap();
        assert_eq!(s.upstream, Some((1, 1)));
        let plan = s.details.unwrap().transfer.unwrap();
        assert_eq!((plan.incoming, plan.outgoing), (2, 1));
        assert_eq!(plan.base, base.to_string());
        assert_eq!(plan.upstream, remote.to_string());
        assert!(plan
            .files
            .iter()
            .any(|p| p.path == "Pier.cs" && p.incoming && p.after.is_none()));
        assert!(plan
            .files
            .iter()
            .any(|p| p.path == "Lighting.cs" && p.incoming && p.before.is_none()));
        assert!(plan
            .files
            .iter()
            .any(|p| p.path == "Pier.cs" && !p.incoming && p.change == "Modified"));
        assert!(!plan.files.iter().any(|p| p.path == "Draft.txt"));
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), snapshot);
        assert_eq!(fs::read(work).unwrap(), b"working");
        assert_eq!(repo.head().unwrap().target(), Some(local));
        assert_eq!(preview(&repo, base, remote).unwrap().outgoing, 0);
        assert!(preview(&repo, local, local).unwrap().files.is_empty());
        let foreign = commit("Other.cs", None, b"other");
        assert!(preview(&repo, local, foreign).is_none());
    }
}
