//! Preview a complete Git save point in a temporary index and object store.
//! Approval is bound to this worktree, branch, parent, index, working files
//! and Git's exact post-filter tree. No push, checkpoint or approval follows.
use git2::{Repository, RepositoryState};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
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
    #[error("Resolve partially staged changes in Git before making a full save point.")]
    Mixed,
    #[error("Use Git for detached branches, links, submodules and nonstandard index formats.")]
    Unsupported,
    #[error("Review this large change in Git. The editor supports 1,024 paths and 512 MiB per save point.")]
    Size,
    #[error("Git could not prepare this save point. Check local permissions, filters and available space.")]
    Git,
    #[error("The commit outcome needs inspection. Check the branch and index before starting another save point.")]
    Inspect,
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
        if private {
            fs::create_dir(temp.path().join("objects")).map_err(|_| Failure::Git)?;
            fs::create_dir(temp.path().join("hooks")).map_err(|_| Failure::Git)?;
        }
        let objects = repo
            .commondir()
            .join("objects")
            .canonicalize()
            .map_err(|_| Failure::Git)?;
        Ok(Self {
            root,
            temp,
            private,
            detached: None,
            objects,
        })
    }
    fn index(&self) -> PathBuf {
        self.temp.path().join("index")
    }
    fn run(&self, args: &[&str], cap: usize) -> Result<Vec<u8>> {
        let mut cmd = studio_proc::std_command(studio_proc::Tool::Git.default_program());
        for k in [
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_WORK_TREE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        ] {
            cmd.env_remove(k);
        }
        cmd.current_dir(self.root)
            .env("GIT_INDEX_FILE", self.index())
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .arg("--literal-pathspecs")
            .args(["-c", "core.splitIndex=false"]);
        if let Some(dir) = &self.detached {
            cmd.env("GIT_DIR", dir)
                .env(
                    "GIT_COMMON_DIR",
                    self.objects.parent().ok_or(Failure::Unsupported)?,
                )
                .env("GIT_WORK_TREE", self.root);
        }
        if self.private {
            // Preview must not publish loose data, run commit hooks or
            // install LFS objects in the project's own cache.
            let objects =
                std::env::join_paths([&self.objects]).map_err(|_| Failure::Unsupported)?;
            cmd.env("GIT_OBJECT_DIRECTORY", self.temp.path().join("objects"))
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects)
                .arg("-c")
                .arg(format!(
                    "core.hooksPath={}",
                    self.temp.path().join("hooks").display()
                ))
                .arg("-c")
                .arg(format!(
                    "lfs.storage={}",
                    self.temp.path().join("lfs").display()
                ));
        }
        let mut child = cmd
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| Failure::Git)?;
        let mut bytes = Vec::new();
        let read = child
            .stdout
            .take()
            .ok_or(Failure::Git)?
            .take(cap as u64 + 1)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() > cap {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failure::Size);
        }
        if !child.wait().map_err(|_| Failure::Git)?.success() {
            return Err(Failure::Git);
        }
        Ok(bytes)
    }
    fn text(&self, args: &[&str]) -> Result<String> {
        String::from_utf8(self.run(args, MAX_OUTPUT)?).map_err(|_| Failure::Unsupported)
    }
    fn stage(&self) -> Result<String> {
        self.text(&["add", "-A"])?;
        Ok(self.text(&["write-tree"])?.trim().to_owned())
    }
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
    let mut files = snapshot(&root, &base)?;
    if files.is_empty() {
        return Err(Failure::Empty);
    }
    let scratch = Candidate::new(&root, &base, true)?;
    let tree = scratch.stage()?;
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
    Ok(Preview {
        root,
        base,
        tree,
        files,
    })
}

impl Preview {
    /// Re-stage in a private index using the real object store only after
    /// confirmation. Standard Git commits keep configured signing and hooks.
    pub fn commit(&self, active: &Path) -> Result<String> {
        if active.canonicalize().ok().as_ref() != Some(&self.root) || base(&self.root)? != self.base
        {
            return Err(Failure::Changed);
        }
        let index = self.base.git_dir.join("index");
        let lock_path = self.base.git_dir.join("index.lock");
        let lock = File::create_new(&lock_path).map_err(|_| Failure::Busy)?;
        let mut lock = tempfile::NamedTempFile::from_parts(
            lock,
            tempfile::TempPath::try_from_path(&lock_path).map_err(|_| Failure::Busy)?,
        );
        let verify = || {
            if !same_files(&self.files, &snapshot(&self.root, &self.base)?) {
                return Err(Failure::Changed);
            }
            Ok(())
        };
        verify()?;
        let mut candidate = Candidate::new(&self.root, &self.base, false)?;
        if candidate.stage()? != self.tree {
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
            r"^(core\.(bare|hookspath)|user\..*|commit\..*|gpg\..*)$",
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
        let mut args = super::identity_args(&self.root);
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
        let mut source = File::open(candidate.index()).map_err(|_| Failure::Git)?;
        std::io::copy(&mut source, &mut lock).map_err(|_| Failure::Git)?;
        lock.flush()
            .and_then(|_| lock.as_file().sync_all())
            .map_err(|_| Failure::Git)?;
        verify()?;
        let branch = format!("refs/heads/{}", self.base.branch);
        if candidate
            .text(&[
                "update-ref",
                "--no-deref",
                "-m",
                "commit: Save point from MAGS",
                &branch,
                &id,
                &self.base.head,
            ])
            .is_err()
        {
            return Err(if base(&self.root).ok().as_ref() == Some(&self.base) {
                Failure::Git
            } else {
                Failure::Inspect
            });
        }
        let mut expected = self.base.clone();
        expected.head = id.clone();
        if base(&self.root).ok().as_ref() != Some(&expected) {
            return Err(Failure::Inspect);
        }
        lock.persist(index).map_err(|_| Failure::Inspect)?;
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
