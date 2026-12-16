//! Crash fence for the two separate Git publication steps. A pending operation
//! is *only* inspected after restart. Never guess who owns a surviving lock,
//! replace the real index from a backup, or issue a second ref transaction.
use super::{base, Base, Failure, Preview, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const PENDING: &str = "mags-save.pending";
const BEFORE: &str = "before.index";
const AFTER: &str = "candidate.index";
const RECEIPT: &str = "candidate.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Prepared,
    RefUpdated,
    IndexPersisted,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    branch: String,
    parent: String,
    tree: String,
    commit: String,
    before_sha256: String,
    after_sha256: String,
}

fn digest(path: &Path) -> Result<String> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(Failure::Inspect);
    }
    crate::review::sha256_file(path).map_err(|_| Failure::Inspect)
}

fn inspect(root: &Path, current: &Base, dir: &Path) -> Option<Failure> {
    let info = dir.join(RECEIPT);
    if !dir.symlink_metadata().ok()?.is_dir()
        || !info
            .symlink_metadata()
            .ok()
            .is_some_and(|m| m.is_file() && m.len() < 8192)
    {
        return None;
    }
    let r: Receipt = serde_json::from_slice(&fs::read(info).ok()?).ok()?;
    if r.branch != current.branch
        || digest(&dir.join(BEFORE)).ok()? != r.before_sha256
        || digest(&dir.join(AFTER)).ok()? != r.after_sha256
    {
        return None;
    }
    let repo = git2::Repository::open(root).ok()?;
    let commit = repo
        .find_commit(git2::Oid::from_str(&r.commit).ok()?)
        .ok()?;
    if commit.parent_count() != 1
        || commit.parent_id(0).ok()?.to_string() != r.parent
        || commit.tree_id().to_string() != r.tree
        || base(root).ok()?.ne(current)
    {
        return None;
    }
    if current.head == r.parent && current.index == r.before_sha256 {
        Some(Failure::Prepared)
    } else if current.head == r.commit && current.index == r.after_sha256 {
        Some(Failure::Persisted)
    } else if current.head == r.commit && current.index == r.before_sha256 {
        Some(Failure::Advanced)
    } else {
        None
    }
}

pub(super) fn clear(root: &Path, current: &Base) -> Result<()> {
    let dir = current.git_dir.join(PENDING);
    match dir.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(inspect(root, current, &dir).unwrap_or(Failure::Inspect)),
    }
}

fn create(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|_| Failure::Inspect)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn save_copy(source: &Path, target: &Path) -> Result<String> {
    let hash = digest(source)?;
    let mut src = File::open(source).map_err(|_| Failure::Inspect)?;
    let mut dest = create(target).map_err(|_| Failure::Inspect)?;
    io::copy(&mut src, &mut dest)
        .and_then(|_| dest.sync_all())
        .map_err(|_| Failure::Inspect)?;
    if digest(target)? != hash {
        return Err(Failure::Inspect);
    }
    Ok(hash)
}

pub(super) struct Session<'a> {
    plan: &'a Preview,
    dir: PathBuf,
    owner: String,
    lock: Option<NamedTempFile>,
    after: Option<String>,
    receipt_hash: Option<String>,
}

impl<'a> Session<'a> {
    pub(super) fn start(plan: &'a Preview) -> Result<Self> {
        let git = &plan.base.git_dir;
        let dir = git.join(PENDING);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                Failure::Inspect
            } else {
                Failure::Git
            }
        })?;
        let owner = uuid::Uuid::new_v4().to_string();
        let source = serde_json::json!({
            "operation":owner, "branch":plan.branch(), "parent":plan.head(),
            "tree":plan.tree(), "before_sha256":plan.base.index,
        })
        .to_string();
        let mut marker = create(&dir.join("source.json")).map_err(|_| Failure::Inspect)?;
        marker
            .write_all(source.as_bytes())
            .and_then(|_| marker.sync_all())
            .map_err(|_| Failure::Inspect)?;
        drop(marker);
        let mut session = Self {
            plan,
            dir,
            owner: source,
            lock: None,
            after: None,
            receipt_hash: None,
        };
        sync_dir(&session.dir)?;
        sync_dir(git)?;
        let path = git.join("index.lock");
        let file = match create(&path) {
            Ok(f) => f,
            Err(e) => {
                session.clean()?;
                return Err(if e.kind() == io::ErrorKind::AlreadyExists {
                    Failure::Busy
                } else {
                    Failure::Git
                });
            }
        };
        let mut lock = NamedTempFile::from_parts(
            file,
            tempfile::TempPath::try_from_path(path).map_err(|_| Failure::Inspect)?,
        );
        // Drop must never delete a foreign replacement or a lock involved in
        // an interrupted publication. Explicit, ownership-checked cleanup only.
        lock.disable_cleanup(true);
        session.lock = Some(lock);
        if save_copy(&git.join("index"), &session.dir.join(BEFORE))? != plan.base.index {
            session.clean()?;
            return Err(Failure::Changed);
        }
        sync_dir(&session.dir)?;
        Ok(session)
    }

    fn owned(&self) -> Result<()> {
        if !self.dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            || !self
                .dir
                .join("source.json")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == self.owner.len() as u64)
            || fs::read_to_string(self.dir.join("source.json"))
                .ok()
                .as_ref()
                != Some(&self.owner)
        {
            return Err(Failure::Inspect);
        }
        if self
            .receipt_hash
            .as_ref()
            .is_some_and(|h| digest(&self.dir.join(RECEIPT)).as_ref() != Ok(h))
        {
            return Err(Failure::Inspect);
        }
        if let Some(file) = &self.lock {
            let original = file
                .as_file()
                .try_clone()
                .and_then(same_file::Handle::from_file)
                .map_err(|_| Failure::Inspect)?;
            if !file.path().symlink_metadata().is_ok_and(|m| m.is_file())
                || same_file::Handle::from_path(file.path()).map_err(|_| Failure::Inspect)?
                    != original
                || self
                    .after
                    .as_ref()
                    .is_some_and(|h| digest(file.path()).as_ref() != Ok(h))
            {
                return Err(Failure::Inspect);
            }
        }
        Ok(())
    }

    pub(super) fn record(&mut self, index: &Path, id: &str) -> Result<()> {
        self.owned()?;
        let path = self.dir.join(AFTER);
        let after = save_copy(index, &path)?;
        let mut input = File::open(path).map_err(|_| Failure::Inspect)?;
        let lock = self.lock.as_mut().ok_or(Failure::Inspect)?;
        io::copy(&mut input, lock.as_file_mut())
            .and_then(|_| lock.as_file().sync_all())
            .map_err(|_| Failure::Inspect)?;
        let r = Receipt {
            branch: self.plan.base.branch.clone(),
            parent: self.plan.base.head.clone(),
            tree: self.plan.tree.clone(),
            commit: id.to_string(),
            before_sha256: self.plan.base.index.clone(),
            after_sha256: after.clone(),
        };
        let mut info = create(&self.dir.join(RECEIPT)).map_err(|_| Failure::Inspect)?;
        let bytes = serde_json::to_vec(&r).map_err(|_| Failure::Inspect)?;
        info.write_all(&bytes)
            .and_then(|_| info.sync_all())
            .map_err(|_| Failure::Inspect)?;
        self.receipt_hash = Some(crate::golden::sha256_hex(&bytes));
        self.after = Some(after);
        sync_dir(&self.dir)?;
        sync_dir(&self.plan.base.git_dir)?;
        self.owned()
    }

    pub(super) fn check(&self, expected: Failure) -> Result<()> {
        self.owned()?;
        let current = base(&self.plan.root).map_err(|_| Failure::Inspect)?;
        if inspect(&self.plan.root, &current, &self.dir) != Some(expected) {
            return Err(Failure::Inspect);
        }
        Ok(())
    }

    pub(super) fn persist(&mut self) -> Result<()> {
        // A fully staged index can already contain the exact cache tree and
        // metadata the candidate would install. Either way, verify the new ref
        // and the original index before touching the owned lock.
        let expected = if self.after.as_ref() == Some(&self.plan.base.index) {
            Failure::Persisted
        } else {
            Failure::Advanced
        };
        self.check(expected)?;
        self.owned()?;
        let git = &self.plan.base.git_dir;
        self.lock
            .take()
            .ok_or(Failure::Inspect)?
            .persist(git.join("index"))
            .map_err(|_| Failure::Inspect)?;
        sync_dir(git)?;
        self.check(Failure::Persisted)
    }

    fn clean(mut self) -> Result<()> {
        self.owned()?;
        if let Some(lock) = self.lock.take() {
            lock.close().map_err(|_| Failure::Inspect)?;
        }
        for name in [RECEIPT, AFTER, BEFORE, "source.json"] {
            match fs::remove_file(self.dir.join(name)) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(_) => return Err(Failure::Inspect),
            }
        }
        fs::remove_dir(&self.dir).map_err(|_| Failure::Inspect)?;
        sync_dir(&self.plan.base.git_dir)
    }

    pub(super) fn finish(self, result: Result<String>) -> Result<String> {
        if !matches!(result, Err(e) if e.needs_inspection()) {
            self.clean()?;
        }
        result
    }
}
