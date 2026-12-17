//! Explicit, read-only preview of one canonical sibling bare origin.
//! Normal Workspace inspection never opens the configured origin. No Git
//! transport, checkout, credentials, filters, external helpers or ref writes.
use super::details::label;
use git2::{BranchType, ObjectType, Oid, Repository};
use std::path::{Path, PathBuf};

mod fork;
pub use fork::{Divergence, ForkPath};
mod guard;
mod net;
mod push;
pub use net::OriginChange;
pub use push::PushPreview;

// Stable on-disk directory identity is required for both repositories.
#[cfg(unix)]
fn directory(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata().ok()?;
    (meta.is_dir() && path.canonicalize().ok()? == path).then(|| (meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn directory(_: &Path) -> Option<(u64, u64)> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchMapping {
    AllHeads,
    CurrentBranch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginReview {
    pub branch: String,
    pub local: String,
    pub cached: String,
    pub origin_id: String,
    root_id: (u64, u64),
    git_id: (u64, u64),
    binding: String,
    fetch: FetchMapping,
    push_binding: Option<super::transfer::PushScope>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginSnapshot {
    pub tip: String,
    /// Some(0) means the exact same commit. None means different with
    /// ancestry unknown, never a recommendation to force-update a ref.
    pub linear_ahead: Option<usize>,
    pub recent: Vec<(String, String)>,
    /// The net tree delta only when HEAD == cached and the bare branch
    /// is a verified linear advance. None never implies zero changes.
    pub changes: Option<Vec<OriginChange>>,
    /// Complete net changes between the cached tracking commit and origin.
    /// None means unverified. Some(empty) can still accompany new commits.
    /// These paths would not be checked out by Fetch.
    pub tracking_files: Option<Vec<OriginChange>>,
    /// Independent of the tracking comparison. None means a linear update
    /// from the checked-out commit was not proved, never "up to date".
    pub pull: Option<PullPreview>,
    pub push: PushPreview,
    /// Present only if both bounded tree walks and both ownership checks agree.
    pub divergence: Option<Divergence>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullPreview {
    /// A hypothetical fast-forward of this branch only. No Git command runs.
    pub commits: usize,
    /// Complete net change set from HEAD, or None if unsafe to enumerate.
    /// This is not a prediction about arbitrary configured merge helpers.
    pub files: Option<Vec<OriginChange>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OriginIssue {
    #[error("Git has unresolved files. Review Conflicts, then refresh the local branch.")]
    Conflicts,
    #[error("Git is busy or recovery is pending. Inspect the operation before checking again.")]
    Busy,
    #[error("Cannot verify the checkout index. Inspect it in Git before checking again.")]
    Checkout,
    #[error("The project, branch, tracking ref or origin changed. Check the repository again.")]
    Changed,
    #[error("Preview needs a direct branch in a local sibling bare repository. Check this origin in Git.")]
    Unsupported,
    #[error("This origin branch is missing or unreadable. No tracking ref was removed.")]
    Missing,
    #[error("Could not verify this origin's Git objects. Inspect them in Git.")]
    Unreadable,
}

fn source(root: &Path, raw: &str) -> Option<PathBuf> {
    let text = raw.strip_prefix("file://").unwrap_or(raw);
    if !text.starts_with('/')
        || text.len() > 4096
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '#' | '?' | '@' | '%' | '\\' | ':'))
        || text[1..].split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return None;
    }
    let path = Path::new(text);
    (path != root
        && path.parent()? == root.parent()?
        && !path.file_name()?.to_str()?.starts_with('.'))
    .then(|| path.to_path_buf())
}

// Require one unambiguous local binding. Never select the first of multiple
// URLs, apply a rewrite, or guess which branch a custom refspec addresses.
fn binding(repo: &Repository, branch: &str) -> Option<(String, FetchMapping)> {
    let cfg = repo.config().ok()?;
    let keys = [
        "remote.origin.url".to_owned(),
        "remote.origin.fetch".to_owned(),
        format!("branch.{branch}.remote"),
        format!("branch.{branch}.merge"),
    ];
    let mut found = [false; 4];
    let mut entries = cfg.entries(None).ok()?;
    let mut count = 0;
    while let Some(entry) = entries.next() {
        count += 1;
        if count > 4096 {
            return None;
        }
        let entry = entry.ok()?;
        let key = std::str::from_utf8(entry.name_bytes()).ok()?;
        if key.starts_with("url.") && key.ends_with(".insteadof") {
            return None;
        }
        if let Some(i) = keys.iter().position(|k| k == key) {
            if found[i] || entry.level() != git2::ConfigLevel::Local {
                return None;
            }
            found[i] = true;
        }
    }
    let fetch = cfg.get_string(&keys[1]).ok()?;
    let mapping = if fetch == "+refs/heads/*:refs/remotes/origin/*" {
        FetchMapping::AllHeads
    } else if fetch == format!("+refs/heads/{branch}:refs/remotes/origin/{branch}") {
        FetchMapping::CurrentBranch
    } else {
        return None;
    };
    if !found.into_iter().all(|v| v)
        || cfg.get_string(&keys[2]).ok()? != "origin"
        || cfg.get_string(&keys[3]).ok()? != format!("refs/heads/{branch}")
    {
        return None;
    }
    let url = cfg.get_string(&keys[0]).ok()?;
    (repo.find_remote("origin").ok()?.url_bytes() == url.as_bytes()).then_some((url, mapping))
}

fn local(repo: &Repository) -> Option<(OriginReview, PathBuf)> {
    let root = repo.workdir()?.canonicalize().ok()?;
    let git = root.join(".git");
    if repo.path().canonicalize().ok()? != git
        || !git.join("config").symlink_metadata().ok()?.is_file()
    {
        return None;
    }
    let root_id = directory(&root)?;
    let git_id = directory(&git)?;
    let head = repo.head().ok()?;
    if !head.is_branch() {
        return None;
    }
    let branch = head.shorthand().ok()?;
    if branch.is_empty()
        || branch.len() > 120
        || label(branch.as_bytes()) != branch
        || !branch
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
    {
        return None;
    }
    let local_ref = format!("refs/heads/{branch}");
    let cached_ref = format!("refs/remotes/origin/{branch}");
    let local = head.target()?;
    let b = repo.find_branch(branch, BranchType::Local).ok()?;
    let up = b.upstream().ok()?;
    let cached = up.get().target()?;
    if head.name_bytes() != local_ref.as_bytes()
        || repo.find_reference("HEAD").ok()?.symbolic_target_bytes()? != local_ref.as_bytes()
        || repo.find_reference(&local_ref).ok()?.target()? != local
        || up.get().name_bytes() != cached_ref.as_bytes()
        || repo.find_reference(&cached_ref).ok()?.target()? != cached
    {
        return None;
    }
    let (url, fetch) = binding(repo, branch)?;
    let path = source(&root, &url)?;
    let origin_id = crate::golden::sha256_hex(url.as_bytes());
    let binding = crate::golden::sha256_hex(root.to_str()?.as_bytes());
    Some((
        OriginReview {
            branch: branch.into(),
            local: local.to_string(),
            cached: cached.to_string(),
            origin_id,
            root_id,
            git_id,
            binding,
            fetch,
            push_binding: push::binding(repo, branch),
        },
        path,
    ))
}

pub(super) fn prepare(repo: &Repository) -> Option<OriginReview> {
    local(repo).map(|(review, _)| review)
}

fn absent(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn supported_store(path: &Path, branch: &str) -> bool {
    // Refuse linked common stores, alternates, symbolic files and changed
    // directories before asking libgit2 to read refs or commit headers.
    let Some((device, _)) = directory(path) else {
        return false;
    };
    for name in [
        "objects",
        "objects/info",
        "objects/pack",
        "refs",
        "refs/heads",
    ] {
        let dir = path.join(name);
        if !absent(&dir) && directory(&dir).is_none_or(|v| v.0 != device) {
            return false;
        }
    }
    if ![
        "commondir",
        "gitdir",
        "objects/info/alternates",
        "objects/info/http-alternates",
        "shallow",
    ]
    .iter()
    .all(|name| absent(&path.join(name)))
    {
        return false;
    }
    for (name, limit) in [
        ("HEAD", 4096),
        ("config", 65536),
        ("packed-refs", 2 * 1024 * 1024),
    ] {
        let file = path.join(name);
        if name == "packed-refs" && absent(&file) {
            continue;
        }
        if !file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= limit)
        {
            return false;
        }
    }
    // No config includes, partial-clone packs or linked object stores. The
    // origin's config must not cause libgit2 to inspect another folder.
    if !plain_source_storage(path) {
        return false;
    }
    let mut head = path.join("refs/heads");
    let mut parts = branch.split('/').peekable();
    while let Some(part) = parts.next() {
        head.push(part);
        if absent(&head) {
            continue;
        }
        if parts.peek().is_some() {
            if directory(&head).is_none_or(|v| v.0 != device) {
                return false;
            }
        } else if !head
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 4096)
        {
            return false;
        }
    }
    true
}

fn plain_source_storage(path: &Path) -> bool {
    use std::io::Read;
    let mut config = Vec::new();
    if std::fs::File::open(path.join("config"))
        .and_then(|f| f.take(65_537).read_to_end(&mut config))
        .is_err()
        || config.len() > 65_536
    {
        return false;
    }
    config.retain(|b| !b.is_ascii_whitespace() && *b != b'\\');
    config.make_ascii_lowercase();
    if config.windows(b"[include".len()).any(|s| s == b"[include") {
        return false;
    }
    let packs = path.join("objects/pack");
    if absent(&packs) {
        return true;
    }
    let Ok(entries) = packs.read_dir() else {
        return false;
    };
    for (i, entry) in entries.enumerate() {
        let Ok(file) = entry else {
            return false;
        };
        if i >= 256
            || !file.file_type().is_ok_and(|t| t.is_file())
            || file.path().extension().is_some_and(|e| e == "promisor")
        {
            return false;
        }
    }
    true
}

fn direct_object(path: &Path, device: u64, id: Oid) -> bool {
    let hex = id.to_string();
    let dir = path.join("objects").join(&hex[..2]);
    if absent(&dir) {
        return true;
    }
    if directory(&dir).is_none_or(|v| v.0 != device) {
        return false;
    }
    let file = dir.join(&hex[2..]);
    absent(&file)
        || file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024)
}

fn verified_commit(db: &git2::Odb<'_>, id: Oid) -> Result<(), OriginIssue> {
    use OriginIssue::Unreadable;
    let (bytes, kind) = db.read_header(id).map_err(|_| Unreadable)?;
    if kind != ObjectType::Commit || bytes > 256 * 1024 {
        return Err(Unreadable);
    }
    let obj = db.read(id).map_err(|_| Unreadable)?;
    if obj.data().len() != bytes
        || Oid::hash_object_ext(ObjectType::Commit, obj.data(), id.object_format())
            .map_err(|_| Unreadable)?
            != id
    {
        return Err(Unreadable);
    }
    Ok(())
}

struct Source {
    repo: Repository,
    identity: (u64, u64),
    tip: Oid,
}

impl OriginReview {
    /// Credential-free identifier for disambiguating identically named projects.
    pub fn project_fingerprint(&self) -> &str {
        &self.binding
    }

    fn recheck(&self, root: &Path) -> Result<PathBuf, OriginIssue> {
        let root = root.canonicalize().map_err(|_| OriginIssue::Changed)?;
        let repo = Repository::open(&root).map_err(|_| OriginIssue::Changed)?;
        let (plan, path) = local(&repo).ok_or(OriginIssue::Changed)?;
        if plan != *self || directory(&root) != Some(self.root_id) {
            return Err(OriginIssue::Changed);
        }
        Ok(path)
    }
    fn open(&self, path: &Path) -> Result<Source, OriginIssue> {
        use OriginIssue::*;
        let identity = directory(path).ok_or(Unsupported)?;
        if identity.0 != self.root_id.0 || !supported_store(path, &self.branch) {
            return Err(Unsupported);
        }
        guard::idle_store(path, &self.branch)?;
        let repo = Repository::open_bare(path).map_err(|_| Unsupported)?;
        if !repo.is_bare()
            || repo.path().canonicalize().ok().as_deref() != Some(path)
            || repo.config().and_then(|c| c.get_bool("core.bare")).ok() != Some(true)
        {
            return Err(Unsupported);
        }
        let name = format!("refs/heads/{}", self.branch);
        let tip = {
            let r = repo.find_reference(&name).map_err(|_| Missing)?;
            if r.name_bytes() != name.as_bytes() {
                return Err(Unsupported);
            }
            r.target().ok_or(Unsupported)?
        };
        Ok(Source {
            repo,
            identity,
            tip,
        })
    }

    pub fn preview(&self, root: &Path) -> Result<OriginSnapshot, OriginIssue> {
        self.read(root, || {})
    }

    fn read(&self, root: &Path, between: impl FnOnce()) -> Result<OriginSnapshot, OriginIssue> {
        use OriginIssue::*;
        let path = self.recheck(root)?;
        let index = guard::checkout(root, self)?;
        let source = self.open(&path)?;
        let tip = source.tip.to_string();
        let db = source.repo.odb().map_err(|_| Unreadable)?;
        let mut id = source.tip;
        let mut recent = Vec::new();
        let mut linear_ahead = None;
        let mut checkout_distance = None;
        let mut checked = Vec::new();
        // Prove short, linear updates only. Stop at a merge, history boundary
        // or oversized commit rather than traversing a whole project graph.
        for distance in 0..=32 {
            if !direct_object(&path, source.identity.0, id) {
                return Err(Unsupported);
            }
            verified_commit(&db, id)?;
            checked.push(id);
            let c = source.repo.find_commit(id).map_err(|_| Unreadable)?;
            // Fetch may already have moved the tracking ref to the origin
            // while the checked-out branch is still behind it. The two
            // distances must come from one bounded, verified parent chain.
            let hex = id.to_string();
            if hex == self.local {
                checkout_distance = Some(distance);
            }
            if hex == self.cached {
                linear_ahead = Some(distance);
            }
            if linear_ahead.is_some() && checkout_distance.is_some() {
                break;
            }
            if linear_ahead.is_none() && recent.len() < 4 {
                recent.push((id.to_string(), label(c.summary_bytes().unwrap_or_default())));
            }
            if c.parent_count() != 1 {
                break;
            }
            id = c.parent_id(0).map_err(|_| Unreadable)?;
        }
        // A missing or rewritten tracking ancestor is not proof of a safe
        // Pull. Never recommend rebasing, merging or forcing either branch.
        let pull_ahead = linear_ahead.and(checkout_distance);
        let files = net::preview(self, root, &path, &source, pull_ahead)?;
        let tracking = |store: &Source, checkout: &Option<Vec<OriginChange>>| match linear_ahead {
            Some(0) => Ok(Some(Vec::new())),
            Some(_) if self.cached == self.local => Ok(checkout.clone()),
            Some(_) => net::changes(self, root, &path, store, &self.cached),
            None => Ok(None),
        };
        let tracking_files = tracking(&source, &files)?;
        let inspect = |store: &Source| {
            let mut divergence = None;
            let push = push::read(
                self,
                root,
                &path,
                (store, &checked),
                linear_ahead,
                checkout_distance,
                &mut divergence,
            );
            (push, divergence)
        };
        let (push, divergence) = inspect(&source);
        between();
        let check = self.open(&self.recheck(root)?).map_err(|_| Changed)?;
        if source.identity != check.identity || source.tip != check.tip {
            return Err(Changed);
        }
        let next = check.repo.odb().map_err(|_| Changed)?;
        for &id in &checked {
            if !direct_object(&path, check.identity.0, id) || verified_commit(&next, id).is_err() {
                return Err(Changed);
            }
        }
        // Re-open the source, verify each contributing tree again, and
        // compare the local risk categories before publishing any path.
        if files.is_some()
            && net::preview(self, root, &path, &check, pull_ahead).map_err(|_| Changed)? != files
        {
            return Err(Changed);
        }
        if tracking(&check, &files).map_err(|_| Changed)? != tracking_files {
            return Err(Changed);
        }
        let (next_push, next_divergence) = inspect(&check);
        if next_push != push || next_divergence != divergence {
            return Err(Changed);
        }
        if files.is_some()
            || tracking_files.is_some()
            || matches!(
                push,
                PushPreview::FastForward { .. } | PushPreview::Diverged
            )
        {
            let end = self.open(&self.recheck(root)?).map_err(|_| Changed)?;
            if end.identity != source.identity || end.tip != source.tip {
                return Err(Changed);
            }
        }
        // Reopening the index is essential even if no file changed between
        // the two trees. A late conflict elsewhere cancels the whole review.
        if guard::checkout(root, self).map_err(|_| Changed)? != index
            || self.recheck(root)? != path
            || guard::idle_store(&path, &self.branch).is_err()
        {
            return Err(Changed);
        }
        // Preserve the cached-ref delta contract. When HEAD differs from
        // tracking, the checkout delta must never be labelled as Fetch.
        let changes = if self.local == self.cached {
            files.clone()
        } else {
            None
        };
        let pull = pull_ahead.map(|commits| PullPreview {
            commits,
            files: if commits == 0 {
                Some(Vec::new())
            } else {
                files
            },
        });
        Ok(OriginSnapshot {
            tip,
            linear_ahead,
            recent,
            changes,
            tracking_files,
            pull,
            push,
            divergence,
        })
    }
}

#[cfg(all(test, unix))]
mod tests;
