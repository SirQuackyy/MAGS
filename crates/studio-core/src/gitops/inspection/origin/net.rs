//! Walk only the differing trees in the already-verified direct store.
//! No blob reads from the origin, checkout, ref updates, or Git subprocess.
use super::super::transfer::{path_risk, TransferRisk};
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const MAX_TREE_BYTES: usize = 256 * 1024;
const MAX_PATHS: usize = 32;
const MAX_DEPTH: usize = 16;
const TREE: i32 = 0o040000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginChange {
    pub path: String,
    pub change: &'static str,
    pub before: Option<(i32, String)>,
    pub after: Option<(i32, String)>,
    pub risk: TransferRisk,
}

type Entry = (i32, Oid);

struct Walk<'a> {
    source: &'a Source,
    path: &'a Path,
    trees_left: usize,
    entries_left: usize,
    bytes_left: usize,
    files: Vec<(String, Option<Entry>, Option<Entry>)>,
}

impl Walk<'_> {
    fn entries(&mut self, id: Option<Oid>) -> Result<BTreeMap<String, Entry>, OriginIssue> {
        use OriginIssue::{Unreadable, Unsupported};
        let mut names = BTreeMap::new();
        let Some(id) = id else { return Ok(names) };
        self.trees_left = self.trees_left.checked_sub(1).ok_or(Unsupported)?;
        if !direct_object(self.path, self.source.identity.0, id) {
            return Err(Unsupported);
        }
        let db = self.source.repo.odb().map_err(|_| Unreadable)?;
        let (size, kind) = db.read_header(id).map_err(|_| Unreadable)?;
        if kind != ObjectType::Tree || size > MAX_TREE_BYTES {
            return Err(Unreadable);
        }
        self.bytes_left = self.bytes_left.checked_sub(size).ok_or(Unsupported)?;
        let data = db.read(id).map_err(|_| Unreadable)?;
        if data.data().len() != size
            || Oid::hash_object_ext(ObjectType::Tree, data.data(), id.object_format())
                .map_err(|_| Unreadable)?
                != id
        {
            return Err(Unreadable);
        }
        let tree = self.source.repo.find_tree(id).map_err(|_| Unreadable)?;
        self.entries_left = self
            .entries_left
            .checked_sub(tree.len())
            .ok_or(Unsupported)?;
        for item in tree.iter() {
            let raw = item.name_bytes();
            let name = label(raw);
            if raw != name.as_bytes()
                || name.contains(['/', '\\', ':'])
                || matches!(name.as_str(), "" | "." | "..")
                || name.eq_ignore_ascii_case(".git")
                || name.ends_with(['.', ' '])
                || item.id().is_zero()
                || names
                    .insert(name, (item.filemode_raw(), item.id()))
                    .is_some()
            {
                return Err(Unsupported);
            }
        }
        Ok(names)
    }

    fn visit(
        &mut self,
        prefix: &str,
        before: Option<Oid>,
        after: Option<Oid>,
        depth: usize,
    ) -> Result<(), OriginIssue> {
        use OriginIssue::Unsupported;
        if depth > MAX_DEPTH {
            return Err(Unsupported);
        }
        let old = self.entries(before)?;
        let new = self.entries(after)?;
        let mut folded = BTreeSet::new();
        for name in old
            .keys()
            .chain(new.keys().filter(|name| !old.contains_key(*name)))
        {
            // An exact Git name may still alias a different file on macOS.
            if !folded.insert(name.to_lowercase()) {
                return Err(Unsupported);
            }
            let a = old.get(name).copied();
            let b = new.get(name).copied();
            if a == b {
                continue;
            }
            let path = format!("{prefix}{name}");
            if label(path.as_bytes()) != path {
                return Err(Unsupported);
            }
            if a.iter().chain(b.iter()).all(|(mode, _)| *mode == TREE) {
                self.visit(
                    &format!("{path}/"),
                    a.map(|v| v.1),
                    b.map(|v| v.1),
                    depth + 1,
                )?;
            } else if self.files.len() < MAX_PATHS
                && a.iter()
                    .chain(b.iter())
                    .all(|(mode, _)| matches!(*mode, 0o100644 | 0o100755))
            {
                self.files.push((path, a, b));
            } else {
                // Do not mistake gitlinks, symlinks or file/directory swaps
                // for safe files, and never return a partial list as complete.
                return Err(Unsupported);
            }
        }
        Ok(())
    }
}

pub(super) fn preview(
    plan: &OriginReview,
    root: &Path,
    path: &Path,
    source: &Source,
    ahead: Option<usize>,
) -> Result<Option<Vec<OriginChange>>, OriginIssue> {
    if !ahead.is_some_and(|n| n > 0) {
        return Ok(None);
    }
    changes(plan, root, path, source, &plan.local)
}

pub(super) fn changes(
    plan: &OriginReview,
    root: &Path,
    path: &Path,
    source: &Source,
    from: &str,
) -> Result<Option<Vec<OriginChange>>, OriginIssue> {
    use OriginIssue::*;
    let old = Oid::from_str(from).map_err(|_| Unsupported)?;
    let tree = |id| {
        source
            .repo
            .find_commit(id)
            .map(|c| c.tree_id())
            .map_err(|_| Unreadable)
    };
    let mut walk = Walk {
        source,
        path: source.repo.path(),
        trees_left: 128,
        entries_left: 8192,
        bytes_left: 2 * 1024 * 1024,
        files: vec![],
    };
    match walk.visit("", Some(tree(old)?), Some(tree(source.tip)?), 0) {
        Ok(()) => {}
        Err(Unsupported) => return Ok(None),
        Err(e) => return Err(e),
    }
    let repo = Repository::open(root).map_err(|_| Changed)?;
    if local(&repo)
        .as_ref()
        .is_none_or(|(current, target)| current != plan || target != path)
    {
        return Err(Changed);
    }
    let proof = |(mode, id): Entry| (mode, id.to_string());
    let mut changes = Vec::with_capacity(walk.files.len());
    for (path, before, after) in walk.files {
        let change = match (before, after) {
            (None, Some(_)) => "Added",
            (Some(_), None) => "Deleted",
            (Some((a, x)), Some((b, y))) if a != b && x == y => "Mode changed",
            (Some((a, _)), Some((b, _))) if a != b => "Content and mode changed",
            (Some(_), Some(_)) => "Modified",
            _ => return Err(Unreadable),
        };
        changes.push(OriginChange {
            risk: path_risk(&repo, &path),
            path,
            change,
            before: before.map(proof),
            after: after.map(proof),
        });
    }
    Ok(Some(changes))
}
