//! Read-only single-branch Push proposal. A tracking name does not establish
//! the push destination, or prove that its actual tip can be advanced.
use super::super::transfer::{push_scope, PushScope};
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushPreview {
    /// Defaults, redirects, implicit refs or helpers could change the target.
    Unbound,
    /// The same explicit branch currently has this exact committed tip.
    Current,
    /// The verified origin is ahead of the checkout.
    Behind,
    /// Two different linear paths meet at an older verified commit.
    Diverged,
    /// The origin moved, or a bounded linear update could not be established.
    Unverified,
    /// Committed objects only. Working files and index entries are excluded.
    FastForward {
        commits: usize,
        files: Vec<OriginChange>,
    },
}

// Deliberately conservative. Restrict the proposal to a single same-name
// branch on the already checked local origin. A custom receive-pack, remote
// helper, submodule or other push mode needs independent review in Git.
pub(super) fn binding(repo: &Repository, branch: &str) -> Option<PushScope> {
    let scope = push_scope(repo, branch)?;
    if !scope.notices.is_empty() {
        return None;
    }
    let cfg = repo.config().ok()?.snapshot().ok()?;
    let mut entries = cfg.entries(None).ok()?;
    let mut mode = false;
    let mut tags = false;
    let override_key = format!("branch.{branch}.pushremote");
    let mut n = 0;
    while let Some(entry) = entries.next() {
        let entry = entry.ok()?;
        n += 1;
        if n > 4096 || entry.name_bytes().len() > 8192 {
            return None;
        }
        let key = std::str::from_utf8(entry.name_bytes()).ok()?;
        if key == override_key || matches!(key, "remote.pushdefault" | "submodule.recurse") {
            return None;
        }
        match key {
            "remote.origin.url" | "remote.origin.fetch" => {}
            "push.default" if !mode => mode = true,
            "push.followtags" if !tags => tags = true,
            other if other.starts_with("remote.origin.") || other.starts_with("push.") => {
                return None
            }
            _ => {}
        }
    }
    Some(scope)
}

pub(super) fn read(
    plan: &OriginReview,
    root: &Path,
    bare: &Path,
    (store, origin): (&Source, &[Oid]),
    tracking_distance: Option<usize>,
    checkout_distance: Option<usize>,
    comparison: &mut Option<Divergence>,
) -> PushPreview {
    use PushPreview::*;
    if plan.push_binding.is_none() {
        return Unbound;
    }
    match checkout_distance {
        Some(0) => return Current,
        Some(_) => return Behind,
        None => {}
    }
    let Some(&tip) = origin.first() else {
        return Unverified;
    };
    if tracking_distance.is_none() {
        return Unverified;
    }
    let path = root.join(".git");
    if directory(&path) != Some(plan.git_id) || !supported_store(&path, &plan.branch) {
        return Unverified;
    }
    let Ok(repo) = Repository::open(root) else {
        return Unverified;
    };
    let Ok(head) = Oid::from_str(&plan.local) else {
        return Unverified;
    };
    let source = Source {
        repo,
        identity: plan.git_id,
        tip: head,
    };
    let Ok(db) = source.repo.odb() else {
        return Unverified;
    };
    let mut id = head;
    for distance in 0..=32 {
        if !direct_object(&path, source.identity.0, id) || verified_commit(&db, id).is_err() {
            return Unverified;
        }
        if id == tip {
            if distance == 0 || tracking_distance != Some(0) {
                return Unverified;
            }
            // Read the exact two committed trees. A truncation, link, gitlink
            // or missing object prevents publication of the whole proposal.
            return match net::changes(plan, root, bare, &source, &plan.cached) {
                Ok(Some(files)) => FastForward {
                    commits: distance,
                    files,
                },
                _ => Unverified,
            };
        }
        if let Some(remote) = origin.iter().position(|seen| *seen == id) {
            // Neither tip was on the opposite path. Both paths consist
            // solely of single-parent commits back to the shared ancestor.
            if distance == 0 || remote == 0 {
                return Unverified;
            }
            *comparison = fork::review(plan, root, bare, &source, store, id, (distance, remote));
            return Diverged;
        }
        let Ok(c) = source.repo.find_commit(id) else {
            return Unverified;
        };
        if c.parent_count() != 1 {
            return Unverified;
        }
        let Ok(parent) = c.parent_id(0) else {
            return Unverified;
        };
        id = parent;
    }
    Unverified
}
