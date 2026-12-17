//! Preview a complete Git save point in a temporary index and object store.
//! Approval is bound to this worktree, branch, parent, index, working files
//! and Git's exact post-filter tree. No push, checkpoint or approval follows.
mod helpers;
mod journal;
use git2::{Repository, RepositoryState};
use journal::Phase;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_PATHS: usize = 1024;
const MAX_CONTENT: u64 = 512 * 1024 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const MAX_PATCH: usize = 24 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("No changes to commit.")]
    Empty,
    #[error("The branch, index or files changed. Refresh the preview before saving.")]
    Changed,
    #[error("The Git index is locked. Finish the other operation first.")]
    Busy,
    #[error("Resolve conflicts or finish the current Git operation first.")]
    Unmerged,
    #[error("A previous document resolution needs inspection. Open Workspace to check its index and recovery copies. No save was attempted.")]
    Resolution,
    #[error("Resolve partially staged changes in Git before making a full save point.")]
    Mixed,
    #[error("Use Git for detached branches, links, submodules and nonstandard index formats.")]
    Unsupported,
    #[error("Review this large change in Git. The editor supports 1,024 paths and 512 MiB per save point.")]
    Size,
    #[error("Git could not prepare this save point. Check local permissions, filters and available space.")]
    Git,
    #[error("Git uses an unsupported helper or LFS setting. Review filters, attributes and the local LFS installation in Git.")]
    Helper,
    #[error("A previous save needs inspection. Check the Git directory’s mags-save.pending journal and index.lock in Git. No retry was made.")]
    Inspect,
    #[error("The previous save stopped with the original branch and index. Inspect mags-save.pending and index.lock in the Git directory before continuing.")]
    Prepared,
    #[error("The branch contains the reviewed commit but the index is still the old one. Inspect mags-save.pending in the Git directory. Do not commit again.")]
    Advanced,
    #[error("The branch and index match the prior save. Inspect mags-save.pending in the Git directory before continuing. No duplicate commit was made.")]
    Persisted,
}
impl Failure {
    pub fn needs_inspection(self) -> bool {
        matches!(
            self,
            Self::Inspect | Self::Prepared | Self::Advanced | Self::Persisted | Self::Resolution
        )
    }
}
type Result<T> = std::result::Result<T, Failure>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Base {
    branch: String,
    head: String,
    git_dir: PathBuf,
    index: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub staged: bool,
    pub status: &'static str,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub patch: Vec<String>,
}

pub struct Preview {
    root: PathBuf,
    base: Base,
    tree: String,
    files: Vec<Change>,
}
impl Preview {
    pub fn branch(&self) -> &str {
        &self.base.branch
    }
    pub fn head(&self) -> &str {
        &self.base.head
    }
    pub fn tree(&self) -> &str {
        &self.tree
    }
    pub fn files(&self) -> &[Change] {
        &self.files
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn base(root: &Path) -> Result<Base> {
    let repo = Repository::open(root).map_err(|_| Failure::Unsupported)?;
    if repo.is_bare()
        || repo
            .workdir()
            .and_then(|p| p.canonicalize().ok())
            .as_deref()
            != Some(root)
    {
        return Err(Failure::Unsupported);
    }
    if !repo.path().join("mags-resolve.pending").symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(Failure::Resolution);
    }
    if repo.state() != RepositoryState::Clean
        || repo.index().map_err(|_| Failure::Git)?.has_conflicts()
    {
        return Err(Failure::Unmerged);
    }
    let head = repo.head().map_err(|_| Failure::Unsupported)?;
    if !head.is_branch() {
        return Err(Failure::Unsupported);
    }
    let branch = head
        .shorthand()
        .map_err(|_| Failure::Unsupported)?
        .to_string();
    let head = head.target().ok_or(Failure::Unsupported)?.to_string();
    let git_dir = repo.path().canonicalize().map_err(|_| Failure::Git)?;
    let index = git_dir.join("index");
    if !index.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(Failure::Unsupported);
    }
    let index = crate::review::sha256_file(&index).map_err(|_| Failure::Git)?;
    Ok(Base {
        branch,
        head,
        git_dir,
        index,
    })
}

struct Candidate<'a> {
    root: &'a Path,
    temp: tempfile::TempDir,
    private: bool,
    detached: Option<PathBuf>,
    objects: PathBuf,
    settings: Vec<String>,
    lfs: Option<PathBuf>,
}
impl<'a> Candidate<'a> {
    fn new(root: &'a Path, base: &Base, private: bool) -> Result<Self> {
        let repo = Repository::open(root).map_err(|_| Failure::Changed)?;
        let temp = tempfile::Builder::new()
            .prefix("mags-save-point-")
            .tempdir()
            .map_err(|_| Failure::Git)?;
        fs::copy(base.git_dir.join("index"), temp.path().join("index"))
            .map_err(|_| Failure::Git)?;
        let objects = repo
            .commondir()
            .join("objects")
            .canonicalize()
            .map_err(|_| Failure::Git)?;
        let mut candidate = Self {
            root,
            temp,
            private,
            detached: None,
            objects,
            settings: Vec::new(),
            lfs: Self::lfs_program(root),
        };
        candidate.settings = candidate.audit()?;
        candidate.init_scratch(&base.head)?;
        Ok(candidate)
    }
    fn index(&self) -> PathBuf {
        self.temp.path().join("index")
    }
    fn command(&self) -> Result<Command> {
        let mut cmd = helpers::git(self.root)?;
        cmd.env("GIT_INDEX_FILE", self.index());
        if let Some(dir) = &self.detached {
            cmd.env("GIT_DIR", dir)
                .env(
                    "GIT_COMMON_DIR",
                    self.objects.parent().ok_or(Failure::Unsupported)?,
                )
                .env("GIT_WORK_TREE", self.root);
        }
        Ok(cmd)
    }
    fn run(&self, args: &[&str], cap: usize) -> Result<Vec<u8>> {
        let mut cmd = self.command()?;
        if self.private || matches!(args.first(), Some(&"add" | &"check-attr")) {
            self.isolate(&mut cmd)?;
        } else if args.contains(&"commit") && self.audit()? != self.settings {
            return Err(Failure::Changed);
        }
        self.pin_lfs(&mut cmd)?;
        cmd.args(args);
        output(cmd, cap)
    }
    fn text(&self, args: &[&str]) -> Result<String> {
        String::from_utf8(self.run(args, MAX_OUTPUT)?).map_err(|_| Failure::Unsupported)
    }
    fn stage(&self, files: &[Change]) -> Result<String> {
        let lfs = self.attributes(files)?;
        self.text(&["add", "-A"])?;
        self.check_lfs(&lfs, false)?;
        Ok(self.text(&["write-tree"])?.trim().to_owned())
    }
}

// A manual document resolution stores the exact UTF-8 bytes that were
// reviewed. Query effective attributes in the real worktree *and* index,
// without running filters. Anything except plain LF text uses Git instead.
pub(super) fn permits_raw_document(root: &Path, path: &str) -> bool {
    let check = |cached: bool| -> Option<()> {
        let mut cmd = helpers::git(root).ok()?;
        cmd.env_remove("GIT_INDEX_FILE")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args(["-c", "core.hooksPath=/dev/null", "check-attr", "-z"]);
        if cached {
            cmd.arg("--cached");
        }
        let attributes = [
            "filter", "working-tree-encoding", "ident", "merge", "conflict-marker-size",
            "text", "eol", "crlf",
        ];
        cmd.args(attributes).args(["--", path]);
        // Requiring one answer per requested field also rejects silent or
        // incomplete results. Git interprets "unspecified" explicitly.
        let raw = output(cmd, 16 * 1024).ok()?;
        let mut fields = std::str::from_utf8(&raw).ok()?.split_terminator('\0');
        for expected in attributes {
            if fields.next()? != path || fields.next()? != expected {
                return None;
            }
            match (expected, fields.next()?) {
                (_, "unspecified") | ("text", "set" | "auto") | ("eol", "lf") => (),
                _ => return None,
            }
        }
        if fields.next().is_some() {
            return None;
        }
        Some(())
    };
    check(false).is_some() && check(true).is_some()
}

// Output limits alone cannot bound a silent hook or a helper retaining the
// stdout pipe after its parent exits. Neither condition may block the UI job.
fn output(mut cmd: Command, cap: usize) -> Result<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Failure::Git)?;
    let stream = child.stdout.take().ok_or(Failure::Git)?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let deadline = Instant::now() + Duration::from_secs(90);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stream
            .take(cap as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Git)
            .and_then(|_| {
                if bytes.len() > cap {
                    Err(Failure::Size)
                } else {
                    Ok(bytes)
                }
            });
        let _ = tx.send(result);
    });
    let read = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(Err(Failure::Git));
    while read.is_ok() && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    read
                } else {
                    Err(Failure::Git)
                }
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(read.err().unwrap_or(Failure::Git))
}

fn working(root: &Path, status: &str) -> Result<Vec<Change>> {
    let mut files = Vec::new();
    let mut size = 0u64;
    for entry in status.split_terminator('\0') {
        let path = entry.get(3..).ok_or(Failure::Unsupported)?;
        let flags = &entry.as_bytes()[..2];
        if path.is_empty()
            || path.chars().any(char::is_control)
            || !Path::new(path)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(Failure::Unsupported);
        }
        let staged = !matches!(flags[0], b' ' | b'?');
        if staged && flags[1] != b' ' {
            return Err(Failure::Mixed);
        }
        if files.len() >= MAX_PATHS {
            return Err(Failure::Size);
        }
        let dest = root.join(path);
        let (bytes, sha256) = match fs::symlink_metadata(&dest) {
            Ok(m) if m.is_file() && dest.canonicalize().ok().as_ref() == Some(&dest) => {
                size = size.saturating_add(m.len());
                if size > MAX_CONTENT {
                    return Err(Failure::Size);
                }
                let digest = crate::review::sha256_file(&dest).map_err(|_| Failure::Changed)?;
                (Some(m.len()), Some(digest))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && flags.contains(&b'D') => {
                (None, None)
            }
            _ => return Err(Failure::Unsupported),
        };
        let status = if bytes.is_none() {
            "Delete"
        } else if matches!(flags[0], b'?' | b'A') {
            "Add"
        } else {
            "Modify"
        };
        files.push(Change {
            path: path.to_string(),
            staged,
            status,
            bytes,
            sha256,
            patch: Vec::new(),
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn snapshot(root: &Path, origin: &Base) -> Result<Vec<Change>> {
    if base(root)? != *origin {
        return Err(Failure::Changed);
    }
    let probe = Candidate::new(root, origin, true)?;
    let status = probe.text(&[
        "status",
        "--porcelain=v1",
        "--no-renames",
        "--untracked-files=all",
        "-z",
    ])?;
    let files = working(root, &status)?;
    if base(root)? != *origin {
        return Err(Failure::Changed);
    }
    Ok(files)
}

fn same_files(before: &[Change], after: &[Change]) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            a.path == b.path
                && a.status == b.status
                && a.staged == b.staged
                && a.sha256 == b.sha256
                && a.bytes == b.bytes
        })
}

pub fn prepare(path: &Path) -> Result<Preview> {
    let root = path.canonicalize().map_err(|_| Failure::Unsupported)?;
    let base = base(&root)?;
    journal::clear(&root, &base)?;
    let mut files = snapshot(&root, &base)?;
    if files.is_empty() {
        return Err(Failure::Empty);
    }
    let scratch = Candidate::new(&root, &base, true)?;
    let tree = scratch.stage(&files)?;
    let paths = scratch.text(&[
        "diff",
        "--cached",
        "--no-ext-diff",
        "--no-textconv",
        "--name-only",
        "-z",
        "--no-renames",
        &base.head,
    ])?;
    let paths = paths.split_terminator('\0').collect::<Vec<_>>();
    if paths.is_empty() {
        return Err(Failure::Empty);
    }
    if paths.len() != files.len() {
        return Err(Failure::Mixed);
    }
    let patch = scratch.run(
        &[
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--unified=2",
            &base.head,
        ],
        MAX_OUTPUT,
    )?;
    let text = String::from_utf8_lossy(&patch);
    let hunks = text.split("\ndiff --git ").collect::<Vec<_>>();
    if hunks.len() != paths.len() {
        return Err(Failure::Git);
    }
    for (path, hunk) in paths.into_iter().zip(hunks) {
        let idx = files
            .binary_search_by(|f| f.path.as_str().cmp(path))
            .map_err(|_| Failure::Changed)?;
        let mut len = 0;
        for line in hunk.lines().skip(1) {
            let f = &mut files[idx];
            len += line.len();
            if len > MAX_PATCH || f.patch.len() >= 180 {
                f.patch
                    .push("… Preview shortened. Inspect the full file in Git.".to_owned());
                break;
            }
            f.patch.push(line.to_owned());
        }
    }
    if !same_files(&files, &snapshot(&root, &base)?) {
        return Err(Failure::Changed);
    }
    drop(scratch);
    journal::clear(&root, &base)?;
    Ok(Preview {
        root,
        base,
        tree,
        files,
    })
}

impl Preview {
    /// A local save and Tier 1 approval are separate transactions. Never
    /// approve a different checkout following a successful save.
    pub(crate) fn require_published(&self, active: &Path, id: &str) -> Result<()> {
        if active.canonicalize().ok().as_ref() != Some(&self.root) {
            return Err(Failure::Changed);
        }
        let current = base(&self.root)?;
        if current.head != id || current.git_dir != self.base.git_dir
            || current.branch != self.base.branch || id == self.head()
        {
            return Err(Failure::Changed);
        }
        journal::clear(&self.root, &current)?;
        let repo = Repository::open(&self.root).map_err(|_| Failure::Changed)?;
        let oid = git2::Oid::from_str(id).map_err(|_| Failure::Changed)?;
        let commit = repo.find_commit(oid).map_err(|_| Failure::Changed)?;
        if commit.tree_id().to_string() != self.tree
            || commit.parent_count() != 1
            || commit.parent_id(0).map_err(|_| Failure::Changed)?.to_string() != self.base.head
            || !snapshot(&self.root, &current)?.is_empty()
        {
            return Err(Failure::Changed);
        }
        Ok(())
    }

    /// Re-stage in a private index using the real object store only after
    /// confirmation. Standard Git commits keep configured signing and hooks.
    pub fn commit(&self, active: &Path) -> Result<String> {
        self.commit_until(active, |_| false)
    }

    fn commit_until(&self, active: &Path, stop: impl Fn(Phase) -> bool) -> Result<String> {
        if active.canonicalize().ok().as_ref() != Some(&self.root) {
            return Err(Failure::Changed);
        }
        let current = base(&self.root)?;
        journal::clear(&self.root, &current)?;
        if current != self.base {
            return Err(Failure::Changed);
        }
        let mut session = journal::Session::start(self)?;
        let result = self.publish(&mut session, stop);
        session.finish(result)
    }

    fn publish(
        &self,
        session: &mut journal::Session<'_>,
        stop: impl Fn(Phase) -> bool,
    ) -> Result<String> {
        let verify = || {
            if !same_files(&self.files, &snapshot(&self.root, &self.base)?) {
                return Err(Failure::Changed);
            }
            Ok(())
        };
        verify()?;
        let mut candidate = Candidate::new(&self.root, &self.base, false)?;
        if candidate.stage(&self.files)? != self.tree {
            return Err(Failure::Changed);
        }
        verify()?;
        // Create the candidate on an isolated detached HEAD. This still uses
        // normal Git filters, signing and commit hooks. Even a hook that stages
        // additional bytes cannot advance the user's branch before verification.
        let policy = [
            "config",
            "--null",
            "--get-regexp",
            r"^(core\.(bare|hookspath|repositoryformatversion)|user\..*|commit\..*|gpg\..*)$",
        ];
        let settings = candidate.run(&policy, MAX_OUTPUT)?;
        let detached = candidate.temp.path().join("detached");
        fs::create_dir(&detached).map_err(|_| Failure::Git)?;
        fs::write(detached.join("HEAD"), format!("{}\n", self.base.head))
            .map_err(|_| Failure::Git)?;
        candidate.detached = Some(detached);
        if candidate.run(&policy, MAX_OUTPUT)? != settings {
            return Err(Failure::Unsupported);
        }
        // Use the identity policy we just compared. A separate unbounded Git
        // subprocess here could resolve to a different checkout or executable.
        let configured = |key: &[u8]| {
            settings.split(|&b| b == 0).any(|row| {
                row.strip_prefix(key)
                    .is_some_and(|v| !v.trim_ascii().is_empty())
            })
        };
        let mut args = if configured(b"user.name\n") && configured(b"user.email\n") {
            vec![]
        } else {
            vec!["-c", "user.name=MAGS", "-c", "user.email=studio@localhost"]
        };
        args.extend(["commit", "-q", "-m", "Save point from MAGS"]);
        candidate.text(&args)?;
        let id = candidate.text(&["rev-parse", "HEAD"])?.trim().to_owned();
        let repo = Repository::open(&self.root).map_err(|_| Failure::Git)?;
        let commit = repo
            .find_commit(git2::Oid::from_str(&id).map_err(|_| Failure::Git)?)
            .map_err(|_| Failure::Git)?;
        if commit.tree_id().to_string() != self.tree
            || commit.parent_count() != 1
            || commit.parent_id(0).map_err(|_| Failure::Git)?.to_string() != self.base.head
            || candidate.text(&["write-tree"])?.trim() != self.tree
        {
            return Err(Failure::Changed);
        }
        candidate.detached = None;
        verify()?;
        candidate.check_lfs(&candidate.attributes(&self.files)?, true)?;
        session.record(&candidate.index(), &id)?;
        verify()?;
        if stop(Phase::Prepared) {
            return Err(Failure::Inspect);
        }
        session.check(Failure::Prepared)?;
        let branch = format!("refs/heads/{}", self.base.branch);
        // Once update-ref is dispatched, a lost acknowledgement is ambiguous.
        // Leave both index versions and the lock intact even if Git reports an
        // error. A fresh review will only reconcile the recorded evidence.
        candidate
            .text(&[
                "update-ref",
                "--no-deref",
                "-m",
                "commit: Save point from MAGS",
                &branch,
                &id,
                &self.base.head,
            ])
            .map_err(|_| Failure::Inspect)?;
        if stop(Phase::RefUpdated) {
            return Err(Failure::Inspect);
        }
        session.persist()?;
        if stop(Phase::IndexPersisted) {
            return Err(Failure::Inspect);
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{git, tests::init_repo};
    const SOURCE: &str = "Assets/_Project/Scripts/A.cs";

    #[test]
    fn exact_diff_preserves_index_until_confirmation_and_commits_only_once() {
        let dir = init_repo();
        let root = dir.path();
        assert!(matches!(prepare(root), Err(Failure::Empty)));
        fs::write(root.join(SOURCE), "class A { int version; }\n").unwrap();
        fs::write(root.join("new file.txt"), "new text\n").unwrap();
        git(root, &["add", "new file.txt"]).unwrap();
        fs::write(root.join("image.bin"), [0, 1, 2]).unwrap();
        fs::create_dir(root.join("Library")).unwrap();
        fs::write(root.join("Library/ignore"), "private").unwrap();
        let initial = fs::read(root.join(".git/index")).unwrap();
        let plan = prepare(root).unwrap();
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), initial);
        assert_eq!(plan.files().len(), 3);
        assert_eq!(plan.branch(), "main");
        assert!(plan
            .files()
            .iter()
            .any(|f| f.path == "new file.txt" && f.staged));
        assert!(plan
            .files()
            .iter()
            .any(|f| f.patch.iter().any(|l| l.starts_with("+class A"))));
        assert!(plan
            .files()
            .iter()
            .any(|f| f.patch.iter().any(|l| l.contains("Binary files"))));
        let sha = plan.commit(root).unwrap();
        assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap().trim(), sha);
        assert_eq!(
            git(root, &["rev-parse", "HEAD^"]).unwrap().trim(),
            plan.head()
        );
        assert_eq!(
            git(root, &["rev-parse", "HEAD^{tree}"]).unwrap().trim(),
            plan.tree()
        );
        assert_eq!(plan.commit(root), Err(Failure::Changed));
        assert!(git(root, &["status", "--porcelain"])
            .unwrap()
            .trim()
            .is_empty());
        assert_eq!(fs::read(root.join("Library/ignore")).unwrap(), b"private");
    }
    #[test]
    fn stale_branch_dirty_content_and_index_cannot_commit() {
        let dir = init_repo();
        let root = dir.path();
        fs::write(root.join(SOURCE), "new\n").unwrap();
        let plan = prepare(root).unwrap();
        let initial = fs::read(root.join(".git/index")).unwrap();
        fs::write(root.join(SOURCE), "NEW\n").unwrap();
        assert_eq!(plan.commit(root), Err(Failure::Changed));
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), initial);
        fs::write(root.join(SOURCE), "new\n").unwrap();
        git(root, &["checkout", "-qb", "another"]).unwrap();
        assert_eq!(plan.commit(root), Err(Failure::Changed));
        let plan = prepare(root).unwrap();
        git(root, &["add", SOURCE]).unwrap();
        let staged = fs::read(root.join(".git/index")).unwrap();
        assert_eq!(plan.commit(root), Err(Failure::Changed));
        fs::write(root.join(SOURCE), "changed after staging\n").unwrap();
        assert!(matches!(prepare(root), Err(Failure::Mixed)));
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), staged);
        assert_eq!(
            git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
            plan.head()
        );
    }
    #[test]
    fn racing_editor_and_existing_git_lock_never_lose_staging() {
        let dir = init_repo();
        let root = dir.path();
        fs::remove_file(root.join(SOURCE)).unwrap();
        let plan = prepare(root).unwrap();
        assert_eq!(plan.files()[0].status, "Delete");
        let lock = root.join(".git/index.lock");
        fs::write(&lock, "other editor").unwrap();
        assert_eq!(plan.commit(root), Err(Failure::Busy));
        assert_eq!(fs::read(&lock).unwrap(), b"other editor");
        fs::remove_file(&lock).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let execute = || {
            barrier.wait();
            plan.commit(root)
        };
        let outcomes = std::thread::scope(|scope| {
            let t = scope.spawn(execute);
            [execute(), t.join().unwrap()]
        });
        assert_eq!(outcomes.iter().filter(|v| v.is_ok()).count(), 1);
        assert_eq!(
            git(root, &["rev-list", "--count", "HEAD"]).unwrap().trim(),
            "2"
        );
        assert!(git(root, &["status", "--porcelain"])
            .unwrap()
            .trim()
            .is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn a_hook_cannot_extend_the_reviewed_commit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = init_repo();
        let root = dir.path();
        fs::write(root.join(SOURCE), "reviewed\n").unwrap();
        let hook = root.join(".git/hooks/pre-commit");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(
            &hook,
            "#!/bin/sh\necho surprise > added.txt\ngit add added.txt\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let initial = fs::read(root.join(".git/index")).unwrap();
        let plan = prepare(root).unwrap();
        assert_eq!(plan.commit(root), Err(Failure::Changed));
        assert_eq!(
            git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
            plan.head()
        );
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), initial);
        assert!(!root.join(".git/index.lock").exists());
    }
    #[cfg(unix)]
    #[test]
    fn failed_hook_preserves_the_branch_and_original_index() {
        use std::os::unix::fs::PermissionsExt;
        let dir = init_repo();
        let root = dir.path();
        fs::write(root.join(SOURCE), "reviewed\n").unwrap();
        let hook = root.join(".git/hooks/pre-commit");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let initial = fs::read(root.join(".git/index")).unwrap();
        let plan = prepare(root).unwrap();
        assert_eq!(plan.commit(root), Err(Failure::Git));
        assert_eq!(
            git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
            plan.head()
        );
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), initial);
        assert!(!root.join(".git/index.lock").exists());
    }
}

#[cfg(test)]
mod safety;
