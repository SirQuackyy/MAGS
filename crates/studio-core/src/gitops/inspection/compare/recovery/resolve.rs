//! Resolve one ordinary document in the Git index. A side or manual text
//! result must match the regular working file byte for byte. Manual results
//! require separate approval and an effective Git attribute check. Never run
//! a clean/smudge filter or overwrite a working file.
use super::{
    directory, local_repo, prepare, read_file, safe_key, write_new, Conflict, Failure, Plan, PREFIX,
};
use crate::gitops::inspection::{inspect_workspace, RepositoryStatus};
use crate::golden::sha256_hex;
use git2::{Index, IndexEntry, Oid, Repository, RepositoryState};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};
#[cfg(all(test, unix))]
mod tests;

const MAX_DOC: usize = 64 * 1024;
const MAX_INDEX: usize = 8 * 1024 * 1024;
const MERGED: &str = "reviewed-merge.txt";
const PENDING: &str = "mags-resolve.pending";
const BEFORE: &str = "before.index";
const AFTER: &str = "candidate.index";

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Issue {
    #[error("Use Git to resolve this file. Only small regular text documents with three matching paths are supported.")]
    Unsupported,
    #[error("The file differs from both sides. You can review a completed text merge or finish it in Git.")]
    Different,
    #[error(
        "Check for remaining conflict markers, filters or non-text data. Finish this merge in Git."
    )]
    UnsafeMerge,
    #[error("The conflict, branch or working file changed. Check Workspace and compare again.")]
    Stale,
    #[error("Git is busy or a save is pending. No index entry was replaced.")]
    Busy,
    #[error("Could not verify a private recovery copy. No index entry was replaced.")]
    Copy,
    #[error("An earlier staging operation needs inspection. Check .git/mags-resolve.pending and index.lock. No retry was made.")]
    Pending,
}
type Result<T> = std::result::Result<T, Issue>;
use Issue::*;

impl From<Failure> for Issue {
    fn from(value: Failure) -> Self {
        match value {
            Failure::Changed | Failure::Source => Stale,
            Failure::Limit | Failure::Unsupported => Unsupported,
            Failure::Storage => Copy,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    copy: Plan,
    merge: Option<String>,
    result: Choice,
    text: String,
    digest: String,
}

#[derive(Debug, Clone, PartialEq)]
enum Choice {
    Ours,
    Theirs,
    Merged(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Staged {
    pub receipt: String,
    pub index: String,
    pub blob: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interrupted {
    Prepared,
    Installed,
    Unknown,
}

impl Interrupted {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Prepared => "A document resolution stopped with the original index.",
            Self::Installed => "Git has the reviewed index from a previous document resolution.",
            Self::Unknown => "The outcome of a document resolution could not be verified.",
        }
    }
}

pub fn supported(path: &str) -> bool {
    cfg!(unix)
        && safe_key(path)
        && path.len() <= 200
        && path.split('/').all(|s| {
            s.trim() == s
                && !s.starts_with('.')
                && !s.ends_with('.')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
        })
        && (!path.contains('/')
            || matches!(
                path.split('/').next(),
                Some("Docs" | "docs" | "Design" | "Documentation")
            ))
        && (path.ends_with(".txt") || path.ends_with(".md"))
}

fn absent(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn working(root: &Path, path: &str) -> Result<Vec<u8>> {
    if !supported(path) {
        return Err(Unsupported);
    }
    let file = root.join(path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.symlink_metadata().map_err(|_| Stale)?;
        if !m.is_file() || m.nlink() != 1 || m.mode() & 0o111 != 0 {
            return Err(Unsupported);
        }
    }
    read_file(&file, MAX_DOC, false).map_err(|_| Stale)
}

fn operation(repo: &Repository) -> Result<Option<String>> {
    let git = repo.path();
    let head = repo.head().map_err(|_| Stale)?;
    let branch = head.shorthand().map_err(|_| Unsupported)?;
    if !head.is_branch()
        || branch.split('/').any(|p| matches!(p, "" | "." | ".."))
        || branch.contains(['\\', ':'])
    {
        return Err(Stale);
    }
    if !absent(&git.join("mags-save.pending"))
        || !absent(&git.join("HEAD.lock"))
        || !absent(&git.join("packed-refs.lock"))
        || !absent(&git.join("refs/heads").join(format!("{branch}.lock")))
    {
        return Err(Busy);
    }
    match repo.state() {
        RepositoryState::Clean if absent(&git.join("MERGE_HEAD")) => Ok(None),
        RepositoryState::Merge => {
            let merge = read_file(&git.join("MERGE_HEAD"), 128, false).map_err(|_| Unsupported)?;
            let id = std::str::from_utf8(&merge)
                .map_err(|_| Unsupported)?
                .trim_end();
            let oid = Oid::from_str(id).map_err(|_| Unsupported)?;
            if oid.to_string() != id || repo.find_commit(oid).is_err() {
                return Err(Unsupported);
            }
            Ok(Some(sha256_hex(&merge)))
        }
        _ => Err(Unsupported),
    }
}

fn document(data: &[u8]) -> bool {
    !data.is_empty()
        && data.len() <= MAX_DOC
        && !data.starts_with(b"version https://git-lfs.github.com/spec/")
        && std::str::from_utf8(data).is_ok_and(|s| {
            s.lines().count() <= 1024
                && s.lines().all(|line| {
                    line.len() <= 240
                        && !["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
                            .iter()
                            .any(|m| line.trim_start().starts_with(m))
                })
                && !s.chars().any(|c| {
                    c.is_control() && c != '\n'
                        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
}

/// Locate the latest conflict by its exact path after a stale review. The
/// previous row number and proposed side are intentionally not accepted.
/// A replaced branch or missing conflict requires a new manual selection.
pub fn reopen(
    root: &Path,
    branch: &str,
    head: &str,
    path: &str,
) -> Result<(RepositoryStatus, usize)> {
    if !supported(path) {
        return Err(Unsupported);
    }
    let root = root.canonicalize().map_err(|_| Unsupported)?;
    let repo = local_repo(&root)?;
    clear(repo.path())?;
    let status = inspect_workspace(&root).ok_or(Stale)?;
    if status.branch.as_deref() != Some(branch)
        || status.head.as_deref() != Some(head)
        || status.detached
    {
        return Err(Stale);
    }
    let items = status
        .details
        .as_ref()
        .and_then(|d| d.conflicts.as_deref())
        .ok_or(Stale)?;
    let mut rows = items
        .iter()
        .enumerate()
        .filter(|(_, v)| v.exact_path() == Some(path));
    let (index, target) = rows.next().ok_or(Stale)?;
    if rows.next().is_some() {
        return Err(Stale);
    }
    super::check(&repo, target, Some(branch), Some(head)).map_err(|_| Stale)?;
    clear(repo.path())?;
    Ok((status, index))
}

pub fn review(root: &Path, branch: &str, head: &str, target: &Conflict) -> Result<Review> {
    inspect_document(root, branch, head, target, false)
}

/// Review a manually combined result already on disk. This operation never
/// stages it, runs a merge driver or creates an object in the repository.
pub fn review_merge(root: &Path, branch: &str, head: &str, target: &Conflict) -> Result<Review> {
    inspect_document(root, branch, head, target, true)
}

fn inspect_document(
    root: &Path,
    branch: &str,
    head: &str,
    target: &Conflict,
    edited: bool,
) -> Result<Review> {
    let path = target
        .exact_path()
        .filter(|p| supported(p))
        .ok_or(Unsupported)?;
    if branch.is_empty()
        || branch.len() > 240
        || target
            .stages()
            .iter()
            .any(|stage| stage.is_none_or(|s| s.mode != 0o100644))
    {
        return Err(Unsupported);
    }
    let root = root.canonicalize().map_err(|_| Unsupported)?;
    let repo = local_repo(&root)?;
    clear(repo.path())?;
    if !repo
        .path()
        .join("index")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_INDEX as u64)
    {
        return Err(Unsupported);
    }
    let merge = operation(&repo)?;
    let copy = prepare(&root, Some(branch), Some(head), target, None)?;
    if copy.versions.len() != 3
        || copy
            .versions
            .iter()
            .any(|v| v.path != path || v.bytes > MAX_DOC)
    {
        return Err(Unsupported);
    }
    let body = working(&root, path)?;
    let mut matched = None;
    for v in &copy.versions {
        let id = Oid::from_str(&v.blob).map_err(|_| Stale)?;
        let blob = repo.find_blob(id).map_err(|_| Stale)?;
        if !document(blob.content())
            || blob.size() != v.bytes
            || Oid::hash_object_ext(git2::ObjectType::Blob, blob.content(), id.object_format())
                .map_err(|_| Stale)?
                != id
        {
            return Err(Unsupported);
        }
        if v.stage >= 2 && blob.content() == body {
            matched = Some(v.stage as usize);
        }
    }
    if copy.versions[1].blob == copy.versions[2].blob {
        return Err(Unsupported);
    }
    let result = match (edited, matched) {
        (false, Some(2)) => Choice::Ours,
        (false, Some(3)) => Choice::Theirs,
        (false, _) => return Err(Different),
        (true, Some(_)) => return Err(Stale),
        (true, None) => {
            if !document(&body) || body.iter().all(|b| b.is_ascii_whitespace()) {
                return Err(UnsafeMerge);
            }
            let base = Oid::from_str(&copy.versions[0].blob).map_err(|_| Stale)?;
            let merged = Oid::hash_object_ext(git2::ObjectType::Blob, &body, base.object_format())
                .map_err(|_| Stale)?;
            if merged == base {
                return Err(UnsafeMerge);
            }
            allow_new_blob(&root, &repo, path, &merged.to_string())?;
            Choice::Merged(merged.to_string())
        }
    };
    if working(&root, path)? != body || operation(&repo)? != merge {
        return Err(Stale);
    }
    copy.recheck()?;
    Ok(Review {
        copy,
        merge,
        result,
        digest: sha256_hex(&body),
        text: String::from_utf8(body).map_err(|_| Unsupported)?,
    })
}

fn allow_new_blob(root: &Path, repo: &Repository, path: &str, blob: &str) -> Result<()> {
    let objects = repo.path().join("objects");
    let fanout = objects.join(&blob[..2]);
    let loose = fanout.join(&blob[2..]);
    if !directory(&objects)
        || (!absent(&fanout) && !directory(&fanout))
        || (!absent(&loose) && !loose.symlink_metadata().is_ok_and(|m| m.is_file()))
        || !absent(&objects.join("info/alternates"))
        || !absent(&objects.join("info/http-alternates"))
        || std::env::var_os("GIT_OBJECT_DIRECTORY").is_some()
        || std::env::var_os("GIT_ALTERNATE_OBJECT_DIRECTORIES").is_some()
        || !crate::gitops::save_review::permits_raw_document(root, path)
    {
        return Err(UnsafeMerge);
    }
    Ok(())
}

fn clear(git: &Path) -> Result<()> {
    if !absent(&git.join(PENDING)) {
        return Err(Pending);
    }
    if !absent(&git.join("index.lock")) {
        return Err(Busy);
    }
    Ok(())
}

fn unrelated(a: &Index, b: &Index, path: &str) -> bool {
    let unaffected = |e: &IndexEntry| e.path != path.as_bytes();
    let same = |a: IndexEntry, b: IndexEntry| {
        a.path == b.path
            && a.id == b.id
            && a.mode == b.mode
            && a.flags == b.flags
            && a.flags_extended == b.flags_extended
            && a.file_size == b.file_size
            && a.ctime == b.ctime
            && a.mtime == b.mtime
            && a.dev == b.dev
            && a.ino == b.ino
            && a.uid == b.uid
            && a.gid == b.gid
    };
    a.len() == b.len() + 2
        && a.iter()
            .filter(unaffected)
            .zip(b.iter().filter(unaffected))
            .all(|(a, b)| same(a, b))
}

fn candidate(plan: &Review, folder: &Path, original: &[u8]) -> Result<Vec<u8>> {
    write_new(folder, BEFORE, original)?;
    write_new(folder, AFTER, original)?;
    let old = Index::open(&folder.join(BEFORE)).map_err(|_| Copy)?;
    let path = Path::new(plan.path());
    let mut next = Index::open(&folder.join(AFTER)).map_err(|_| Copy)?;
    if old
        .iter()
        .any(|e| e.flags_extended != 0 || e.flags & 0xc000 != 0)
    {
        return Err(Unsupported);
    }
    let mut entry = old
        .get_path(path, if plan.ours() { 2 } else { 3 })
        .ok_or(Stale)?;
    if entry.path != plan.path().as_bytes() || entry.mode != 0o100644 {
        return Err(Stale);
    }
    if plan.edited() {
        entry.id = Oid::from_str(plan.blob()).map_err(|_| Stale)?;
    } else if entry.id.to_string() != plan.blob() {
        return Err(Stale);
    }
    entry.flags &= 0xfff;
    entry.ctime = git2::IndexTime::new(0, 0);
    entry.mtime = git2::IndexTime::new(0, 0);
    entry.file_size = 0;
    next.conflict_remove(path).map_err(|_| Copy)?;
    next.add(&entry).map_err(|_| Copy)?;
    next.write().map_err(|_| Copy)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder.join(AFTER), fs::Permissions::from_mode(0o600))
            .map_err(|_| Copy)?;
    }
    File::open(folder.join(AFTER))
        .and_then(|f| f.sync_all())
        .map_err(|_| Copy)?;
    let saved = Index::open(&folder.join(AFTER)).map_err(|_| Copy)?;
    if !unrelated(&old, &saved, plan.path())
        || !saved
            .get_path(path, 0)
            .is_some_and(|e| e.id == entry.id && e.mode == entry.mode && e.path == entry.path)
        || (1..=3).any(|stage| saved.get_path(path, stage).is_some())
    {
        return Err(Copy);
    }
    Ok(read_file(&folder.join(AFTER), MAX_INDEX, true)?)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    branch: String,
    head: String,
    merge: Option<String>,
    path: String,
    folder: String,
    manifest: String,
    blob: String,
    work: String,
    original: String,
    candidate: String,
}

impl Review {
    pub fn path(&self) -> &str {
        &self.copy.versions[0].path
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn sha256(&self) -> &str {
        &self.digest
    }
    pub fn blob(&self) -> &str {
        match &self.result {
            Choice::Ours => &self.copy.versions[1].blob,
            Choice::Theirs => &self.copy.versions[2].blob,
            Choice::Merged(blob) => blob,
        }
    }
    pub fn ours(&self) -> bool {
        matches!(self.result, Choice::Ours)
    }
    pub fn edited(&self) -> bool {
        matches!(self.result, Choice::Merged(_))
    }
    pub fn branch(&self) -> &str {
        self.copy.branch.as_deref().unwrap_or_default()
    }
    pub fn head(&self) -> &str {
        &self.copy.head
    }
    fn validate(&self, repo: &Repository) -> Result<()> {
        if self.merge != operation(repo)?
            || working(&self.copy.root, self.path())? != self.text.as_bytes()
        {
            return Err(Stale);
        }
        self.copy.recheck()?;
        Ok(())
    }
    pub fn stage(&self, root: &Path) -> Result<Staged> {
        self.stage_until(root, |_| false)
    }

    fn stage_until(&self, root: &Path, mut stop: impl FnMut(Phase) -> bool) -> Result<Staged> {
        let root = root.canonicalize().map_err(|_| Unsupported)?;
        if root != self.copy.root {
            return Err(Stale);
        }
        let repo = local_repo(&root)?;
        let git = repo.path();
        clear(git)?;
        self.validate(&repo)?;
        if self.edited() {
            allow_new_blob(&root, &repo, self.path(), self.blob())?;
        }
        let original = read_file(&git.join("index"), MAX_INDEX, false)?;
        if sha256_hex(&original) != self.copy.index {
            return Err(Stale);
        }
        let backup = self.copy.export()?;
        let folder = &backup.directory;
        let next = candidate(self, folder, &original)?;
        if self.edited() {
            write_new(folder, MERGED, self.text().as_bytes())?;
            if read_file(&folder.join(MERGED), MAX_DOC, true)? != self.text().as_bytes() {
                return Err(Copy);
            }
        }
        let record = Journal {
            version: if self.edited() { 2 } else { 1 },
            branch: self.branch().into(),
            head: self.head().into(),
            merge: self.merge.clone(),
            path: self.path().into(),
            folder: folder
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or(Copy)?
                .into(),
            manifest: backup.sha256().into(),
            blob: self.blob().into(),
            work: self.sha256().into(),
            original: self.copy.index.clone(),
            candidate: sha256_hex(&next),
        };
        let raw = serde_json::to_vec(&record).map_err(|_| Copy)?;
        write_new(folder, "resolution.json", &raw)?;
        sync(folder)?;
        clear(git)?;
        self.validate(&repo)?;
        backup.verify()?;
        let mut lock_options = OpenOptions::new();
        lock_options.create_new(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            lock_options.mode(0o600);
        }
        let lock = git.join("index.lock");
        let note = git.join(PENDING);
        write_new(git, PENDING, &raw).map_err(|_| Pending)?;
        sync(git).map_err(|_| Pending)?;
        let mut handle = lock_options.open(&lock).map_err(|_| Pending)?;
        let owned = same_file::Handle::from_file(handle.try_clone().map_err(|_| Pending)?)
            .map_err(|_| Pending)?;
        handle
            .write_all(&next)
            .and_then(|_| handle.sync_all())
            .map_err(|_| Pending)?;
        sync(git).map_err(|_| Pending)?;
        if self.edited() {
            allow_new_blob(&root, &repo, self.path(), self.blob()).map_err(|_| Pending)?;
            self.validate(&repo).map_err(|_| Pending)?;
            if read_file(&folder.join(MERGED), MAX_DOC, true).map_err(|_| Pending)?
                != self.text().as_bytes()
                || same_file::Handle::from_path(&lock).map_err(|_| Pending)? != owned
            {
                return Err(Pending);
            }
            // The only object write is the reviewed, bounded text. Git refs,
            // working files, metadata and the other index entries are untouched.
            let id = repo.blob(self.text().as_bytes()).map_err(|_| Pending)?;
            if id.to_string() != self.blob()
                || repo.odb().and_then(|db| db.read_header(id)).ok()
                    != Some((self.text().len(), git2::ObjectType::Blob))
                || repo.find_blob(id).map_err(|_| Pending)?.content() != self.text().as_bytes()
            {
                return Err(Pending);
            }
            // A newly added object must be durable before the index that
            // names it. Already packed objects may not have a loose file.
            let objects = git.join("objects");
            let fanout = objects.join(&self.blob()[..2]);
            let loose = fanout.join(&self.blob()[2..]);
            if !absent(&loose) {
                if !directory(&objects)
                    || !directory(&fanout)
                    || !loose.symlink_metadata().is_ok_and(|m| m.is_file())
                {
                    return Err(Pending);
                }
                sync(&loose)
                    .and_then(|_| sync(&fanout))
                    .and_then(|_| sync(&objects))
                    .map_err(|_| Pending)?;
            }
        }
        if stop(Phase::Prepared) {
            return Err(Pending);
        }
        self.validate(&repo).map_err(|_| Pending)?;
        backup.verify().map_err(|_| Pending)?;
        if self.edited() {
            allow_new_blob(&root, &repo, self.path(), self.blob()).map_err(|_| Pending)?;
            if read_file(&folder.join(MERGED), MAX_DOC, true).map_err(|_| Pending)?
                != self.text().as_bytes()
            {
                return Err(Pending);
            }
        }
        if read_file(&note, 8192, true).as_ref() != Ok(&raw)
            || read_file(&folder.join("resolution.json"), 8192, true).as_ref() != Ok(&raw)
            || read_file(&folder.join(BEFORE), MAX_INDEX, true).as_ref() != Ok(&original)
            || read_file(&folder.join(AFTER), MAX_INDEX, true).as_ref() != Ok(&next)
            || read_file(&lock, MAX_INDEX, true).as_ref() != Ok(&next)
            || self.validate(&repo).is_err()
            || same_file::Handle::from_path(&lock).map_err(|_| Pending)? != owned
        {
            return Err(Pending);
        }
        fs::rename(&lock, git.join("index")).map_err(|_| Pending)?;
        sync(git).map_err(|_| Pending)?;
        if stop(Phase::Installed)
            || interrupted(&root) != Some(Interrupted::Installed)
            || read_file(&note, 8192, true).as_ref() != Ok(&raw)
        {
            return Err(Pending);
        }
        fs::remove_file(&note).map_err(|_| Pending)?;
        sync(git).map_err(|_| Pending)?;
        Ok(Staged {
            receipt: record.manifest,
            index: record.candidate,
            blob: record.blob,
            path: record.path,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Prepared,
    Installed,
}

fn sync(dir: &Path) -> Result<()> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(|_| Copy)
}

/// Public fields are display evidence. The private fields also bind a
/// recovery link to the exact journal and private directory, not a list row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptionProof {
    pub state: Interrupted,
    pub path: String,
    pub head: String,
    pub blob: String,
    pub manifest: String,
    pub original_index: String,
    pub reviewed_index: String,
    pub working_sha256: String,
    pub candidate_lock: bool,
    project: String,
    #[cfg(unix)]
    git_id: (u64, u64),
    pub(super) folder: String,
    pub(super) journal: String,
}

/// Observe a pending operation without replay, checkout or lock cleanup.
pub fn interrupted(root: &Path) -> Option<Interrupted> {
    interruption(root).0
}

pub(in crate::gitops::inspection) fn interruption(
    root: &Path,
) -> (Option<Interrupted>, Option<InterruptionProof>) {
    if absent(&root.join(".git").join(PENDING)) {
        return (None, None);
    }
    match observe(root) {
        Some(proof) => (Some(proof.state.clone()), Some(proof)),
        None => (Some(Interrupted::Unknown), None),
    }
}

fn observe(root: &Path) -> Option<InterruptionProof> {
    let root = root.canonicalize().ok()?;
    let repo = local_repo(&root).ok()?;
    let git = repo.path();
    let raw = read_file(&git.join(PENDING), 8192, true).ok()?;
    let j: Journal = serde_json::from_slice(&raw).ok()?;
    let name = j.folder.strip_prefix(PREFIX)?;
    if !matches!(j.version, 1 | 2)
        || name.len() != 16
        || !name.bytes().all(|b| b.is_ascii_alphanumeric())
        || !supported(&j.path)
        || operation(&repo).ok()? != j.merge
    {
        return None;
    }
    let folder = git.join(&j.folder);
    let reviewed = working(&root, &j.path).ok()?;
    if sha256_hex(&reviewed) != j.work
        || verify_backup(&folder, &j, &raw)?.is_some_and(|merged| merged != reviewed)
    {
        return None;
    }
    // A surviving index can still name a missing or damaged loose object.
    // Prove both side choices as well as reviewed manual results against the
    // live object database before acknowledging either publication state.
    let id = Oid::from_str(&j.blob).ok()?;
    if repo.odb().ok()?.read_header(id).ok()? != (reviewed.len(), git2::ObjectType::Blob)
        || Oid::hash_object_ext(git2::ObjectType::Blob, &reviewed, id.object_format()).ok()? != id
        || repo.find_blob(id).ok()?.content() != reviewed
    {
        return None;
    }
    if read_file(&git.join(PENDING), 8192, true).ok()? != raw
        || sha256_hex(&working(&root, &j.path).ok()?) != j.work
        || operation(&repo).ok()? != j.merge
    {
        return None;
    }
    let matches_head = || {
        let head = repo.head().ok()?;
        (head.is_branch()
            && head.shorthand().ok()? == j.branch
            && head.target()?.to_string() == j.head)
            .then_some(())
    };
    matches_head()?;
    let index = sha256_hex(&read_file(&git.join("index"), MAX_INDEX, false).ok()?);
    let lock = git.join("index.lock");
    let checked_lock = || {
        if absent(&lock) {
            return Some(false);
        }
        (sha256_hex(&read_file(&lock, MAX_INDEX, true).ok()?) == j.candidate).then_some(true)
    };
    let candidate_lock = checked_lock()?;
    let state = if index == j.original {
        Interrupted::Prepared
    } else {
        if index != j.candidate || candidate_lock {
            return None;
        }
        let mut current = repo.index().ok()?;
        current.read(true).ok()?;
        let path = Path::new(&j.path);
        let item = current.get_path(path, 0)?;
        if item.path != j.path.as_bytes()
            || item.id.to_string() != j.blob
            || (1..=3).any(|i| current.get_path(path, i).is_some())
        {
            return None;
        }
        Interrupted::Installed
    };
    if read_file(&git.join(PENDING), 8192, true).ok()? != raw
        || sha256_hex(&read_file(&git.join("index"), MAX_INDEX, false).ok()?) != index
        || checked_lock()? != candidate_lock
        || operation(&repo).ok()? != j.merge
    {
        return None;
    }
    matches_head()?;
    #[cfg(unix)]
    let git_id = {
        use std::os::unix::fs::MetadataExt;
        let metadata = git.symlink_metadata().ok()?;
        (metadata.dev(), metadata.ino())
    };
    Some(InterruptionProof {
        project: sha256_hex(root.as_os_str().as_encoded_bytes()),
        #[cfg(unix)]
        git_id,
        state,
        path: j.path,
        head: j.head,
        blob: j.blob,
        manifest: j.manifest,
        original_index: j.original,
        reviewed_index: j.candidate,
        working_sha256: j.work,
        candidate_lock,
        folder: j.folder,
        journal: sha256_hex(&raw),
    })
}

// These checks also run when inspecting a past resolution. The saved index
// pair, copies and receipt describe one candidate. They cannot establish the
// current state of the repository or prove that the candidate was installed.
fn verify_backup(folder: &Path, j: &Journal, raw: &[u8]) -> Option<Option<Vec<u8>>> {
    if !matches!(j.version, 1 | 2)
        || folder.file_name()?.to_str()? != j.folder
        || !supported(&j.path)
        || !directory(folder)
    {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if folder.symlink_metadata().ok()?.mode() & 0o077 != 0 {
            return None;
        }
    }
    let manifest_raw = read_file(&folder.join("manifest.json"), 65536, true).ok()?;
    if !directory(&folder)
        || read_file(&folder.join("resolution.json"), 8192, true).ok()? != raw
        || sha256_hex(&read_file(&folder.join(BEFORE), MAX_INDEX, true).ok()?) != j.original
        || sha256_hex(&read_file(&folder.join(AFTER), MAX_INDEX, true).ok()?) != j.candidate
        || sha256_hex(&manifest_raw) != j.manifest
    {
        return None;
    }
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_raw).ok()?;
    let versions = manifest["versions"].as_array()?;
    if versions.len() != 3
        || manifest["format"] != "mags-git-conflict-v1"
        || manifest["selected"] != j.path
        || manifest["head"] != j.head
        || manifest["branch"] != j.branch
        || manifest["indexSha256"] != j.original
        || read_file(&folder.join("manifest.sha256"), 100, true).ok()?
            != format!("{}  manifest.json\n", j.manifest).as_bytes()
    {
        return None;
    }
    // A digest alone cannot prove these files describe the intended
    // one-entry transition. Recheck all three originals against the saved
    // unmerged index and the exact chosen blob against the candidate index.
    let path = Path::new(&j.path);
    let before = Index::open(&folder.join(BEFORE)).ok()?;
    let candidate = Index::open(&folder.join(AFTER)).ok()?;
    let chosen = candidate.get_path(path, 0)?;
    if !unrelated(&before, &candidate, &j.path)
        || before.get_path(path, 0).is_some()
        || (1..=3).any(|stage| candidate.get_path(path, stage).is_some())
        || chosen.path != j.path.as_bytes()
        || chosen.id.to_string() != j.blob
        || chosen.mode != 0o100644
    {
        return None;
    }
    let mut matched_sides = 0;
    for (i, v) in versions.iter().enumerate() {
        let role = ["base", "ours", "theirs"][i];
        let file = format!("asset-{role}.bin");
        let body = read_file(&folder.join(&file), MAX_DOC, true).ok()?;
        let entry = before.get_path(path, (i + 1) as i32)?;
        let digest = sha256_hex(&body);
        if !document(&body)
            || entry.mode != 0o100644
            || entry.path != j.path.as_bytes()
            || Oid::hash_object_ext(git2::ObjectType::Blob, &body, entry.id.object_format()).ok()?
                != entry.id
            || v["file"] != file
            || v["role"] != role
            || v["path"] != j.path
            || v["mode"].as_u64() != Some(entry.mode as u64)
            || v["stage"].as_u64() != Some((i + 1) as u64)
            || v["bytes"].as_u64() != Some(body.len() as u64)
            || v["blob"] != entry.id.to_string()
            || v["sha256"] != digest
            || v["lfs_pointer"] != false
        {
            return None;
        }
        if i != 0 && chosen.id == entry.id && j.work == digest {
            matched_sides += 1;
        }
    }
    if j.version == 2 {
        let merged = read_file(&folder.join(MERGED), MAX_DOC, true).ok()?;
        if matched_sides != 0
            || before.get_path(path, 1)?.id == chosen.id
            || !document(&merged)
            || sha256_hex(&merged) != j.work
            || Oid::hash_object_ext(git2::ObjectType::Blob, &merged, chosen.id.object_format())
                .ok()?
                != chosen.id
        {
            return None;
        }
        return Some(Some(merged));
    } else if matched_sides != 1 || !absent(&folder.join(MERGED)) {
        return None;
    }
    Some(None)
}

pub(super) fn archived_merge(
    folder: &Path,
    manifest: &str,
    raw: &[u8],
) -> Option<(Vec<u8>, String)> {
    let j: Journal = serde_json::from_slice(raw).ok()?;
    if j.version != 2 || j.manifest != manifest {
        return None;
    }
    let bytes = verify_backup(folder, &j, raw)??;
    Some((bytes, j.blob))
}
