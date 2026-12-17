//! Explicit retrieval of a single indexed LFS object. The download runs in a
//! temporary checkout with no project filters, hooks or credential helpers.
//! Only a verified cache entry can be installed, never a working file.
use super::inspection::{check_cached_pointer, CacheCheck, Pointer};
use git2::Repository;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq)]
pub struct Plan {
    root: PathBuf,
    // Keep the original directories alive during review. A replacement can
    // have an identical path, branch, index, HEAD, URL and pointer bytes.
    checkout: Arc<same_file::Handle>,
    git: Arc<same_file::Handle>,
    bare: Option<Arc<same_file::Handle>>,
    target: Pointer,
    branch: String,
    head: git2::Oid,
    origin: String,
    pub label: String,
    client: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("Check this pointer and its branch again before downloading.")]
    Changed,
    #[error("Use Git LFS directly for this repository or remote configuration.")]
    Unsupported,
    #[error("Git LFS is unavailable. Install it and check again.")]
    NoClient,
    #[error("Another object transfer is in progress. Check the cache again.")]
    Busy,
    #[error("Transfer failed. Check access to origin or use your Git client for sign-in.")]
    Download,
    #[error("The downloaded object did not match its expected size and SHA-256.")]
    Mismatch,
    #[error("The cache changed or could not be written. Check the local object again.")]
    Cache,
}

type Result<T> = std::result::Result<T, Failure>;

fn origin_label(origin: &str) -> Result<String> {
    if origin
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '?' | '#' | '@' | '%' | '\\'))
    {
        return Err(Failure::Unsupported);
    }
    if let Some(path) = origin.strip_prefix("file://") {
        let path = Path::new(path);
        if !path.is_absolute()
            || origin.starts_with("file:////")
            || path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(Failure::Unsupported);
        }
        return Ok("Local bare repository".into());
    }
    let (host, project) = origin
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .ok_or(Failure::Unsupported)?;
    if host.is_empty()
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
        || project.split('/').any(|p| matches!(p, "" | "." | ".."))
        || !project
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_/.".contains(&c))
    {
        return Err(Failure::Unsupported);
    }
    Ok(format!("{host} · anonymous HTTPS"))
}

fn directory(path: &Path) -> Result<Arc<same_file::Handle>> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(Failure::Unsupported);
    }
    same_file::Handle::from_path(path)
        .map(Arc::new)
        .map_err(|_| Failure::Unsupported)
}

// A private temporary checkout deliberately omits global URL rewrites.
// Refuse ambiguous routes instead of silently contacting an unreviewed URL.
fn single_origin(cfg: &git2::Config) -> Result<String> {
    let mut entries = cfg.entries(None).map_err(|_| Failure::Unsupported)?;
    let mut count = 0;
    let origin = cfg
        .get_string("remote.origin.url")
        .map_err(|_| Failure::Unsupported)?;
    let mut seen = false;
    while let Some(entry) = entries.next() {
        count += 1;
        let entry = entry.map_err(|_| Failure::Unsupported)?;
        let key = std::str::from_utf8(entry.name_bytes()).map_err(|_| Failure::Unsupported)?;
        if count > 4096
            || (key.starts_with("url.")
                && key.ends_with(".insteadof")
                && (!entry.has_value() || origin.as_bytes().starts_with(entry.value_bytes())))
        {
            return Err(Failure::Unsupported);
        }
        if key == "remote.origin.url" {
            if seen
                || entry.level() != git2::ConfigLevel::Local
                || !entry.has_value()
                || entry.value_bytes().len() > 4096
                || entry.value_bytes() != origin.as_bytes()
            {
                return Err(Failure::Unsupported);
            }
            seen = true;
        }
    }
    seen.then_some(origin).ok_or(Failure::Unsupported)
}

fn local_source(origin: &str) -> Result<Option<Arc<same_file::Handle>>> {
    let Some(raw) = origin.strip_prefix("file://") else {
        return Ok(None);
    };
    let path = Path::new(raw);
    let handle = directory(path)?;
    let location = path.canonicalize().map_err(|_| Failure::Unsupported)?;
    let bare = Repository::open_bare(path).map_err(|_| Failure::Unsupported)?;
    if !bare.is_bare()
        || bare.config().and_then(|cfg| cfg.get_bool("core.bare")).ok() != Some(true)
        || bare.commondir().canonicalize().ok().as_ref() != Some(&location)
        || bare.path().canonicalize().ok().as_ref() != Some(&location)
        || directory(path)? != handle
    {
        return Err(Failure::Unsupported);
    }
    Ok(Some(handle))
}

pub fn prepare(root: &Path, target: &Pointer) -> Result<Plan> {
    let root = root.canonicalize().map_err(|_| Failure::Changed)?;
    let checkout = directory(&root)?;
    let git = directory(&root.join(".git"))?;
    if check_cached_pointer(&root, target) != CacheCheck::Missing {
        return Err(Failure::Changed);
    }
    let repo = Repository::open(&root).map_err(|_| Failure::Changed)?;
    let cfg = repo
        .config()
        .and_then(|mut cfg| cfg.snapshot())
        .map_err(|_| Failure::Unsupported)?;
    if root.join(".lfsconfig").symlink_metadata().is_ok()
        || [
            "lfs.url",
            "remote.origin.lfsurl",
            "lfs.storage",
            "remote.lfsdefault",
            "lfs.standalonetransferagent",
        ]
        .iter()
        .any(|k| !matches!(cfg.get_entry(k),Err(e) if e.code()==git2::ErrorCode::NotFound))
    {
        return Err(Failure::Unsupported);
    }
    let head = repo.head().map_err(|_| Failure::Changed)?;
    if !head.is_branch() {
        return Err(Failure::Changed);
    }
    let branch = head.name().map_err(|_| Failure::Changed)?.to_owned();
    let head = head.target().ok_or(Failure::Changed)?;
    let origin = single_origin(&cfg)?;
    let label = origin_label(&origin)?;
    let bare = local_source(&origin)?;
    if directory(&root)? != checkout || directory(&root.join(".git"))? != git {
        return Err(Failure::Changed);
    }
    let client = studio_proc::Tool::GitLfs
        .resolve(None)
        .filter(|p| p.is_absolute())
        .ok_or(Failure::NoClient)?;
    Ok(Plan {
        root,
        checkout,
        git,
        bare,
        target: target.clone(),
        branch,
        head,
        origin,
        label,
        client,
    })
}

// One stable lock file per checkout. Never unlink it or replay a transfer
// because a lock is held. Only a successful acquisition owns the unlock.
struct TransferLock(fs::File);

impl TransferLock {
    fn acquire(git: &Path) -> Result<Self> {
        let lock = git.join("mags-lfs-transfer.lock");
        if lock.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(Failure::Cache);
        }
        let guard = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock)
            .map_err(|_| Failure::Cache)?;
        match guard.try_lock() {
            Ok(()) => Ok(Self(guard)),
            Err(fs::TryLockError::WouldBlock) => Err(Failure::Busy),
            Err(fs::TryLockError::Error(_)) => Err(Failure::Cache),
        }
    }
}

impl Drop for TransferLock {
    fn drop(&mut self) {
        // A concurrent fork can retain this open file description until exec.
        // Release it on every exit even if another descriptor is still open.
        if let Err(error) = self.0.unlock() {
            tracing::warn!("Could not release the Git LFS transfer lock: {error}");
        }
    }
}

impl Plan {
    pub fn is_local_fixture(&self, root: &Path) -> bool {
        self.bare.is_some()
            && root == self.root
            && root.parent().is_some_and(|parent| {
                self.origin == format!("file://{}", parent.join("origin.git").display())
            })
    }
    /// Identifies the reviewed URL without displaying an endpoint or path.
    /// The directory handles still have to match before cache installation.
    pub fn origin_id(&self) -> String {
        crate::golden::sha256_hex(self.origin.as_bytes())
    }
    pub fn target(&self) -> &Pointer {
        &self.target
    }
    pub fn branch(&self) -> &str {
        self.branch.trim_start_matches("refs/heads/")
    }
    pub fn head(&self) -> git2::Oid {
        self.head
    }
    fn recheck(&self) -> Result<()> {
        if prepare(&self.root, &self.target).as_ref() != Ok(self) {
            return Err(Failure::Changed);
        }
        Ok(())
    }
    pub fn fetch(&self) -> Result<()> {
        self.recheck()?;
        let git = self.root.join(".git");
        let _guard = TransferLock::acquire(&git)?;
        self.recheck()?;
        let temp = tempfile::tempdir().map_err(|_| Failure::Download)?;
        let workspace = temp.path().join("object");
        let repo = Repository::init_opts(
            &workspace,
            git2::RepositoryInitOptions::new().external_template(false),
        )
        .map_err(|_| Failure::Download)?;
        repo.remote("origin", &self.origin)
            .map_err(|_| Failure::Download)?;
        let oid = &self.target.sha256;
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {}\n",
            self.target.bytes
        );
        let mut cmd = studio_proc::std_command(&self.client);
        cmd.current_dir(&workspace).arg("smudge").env_clear();
        for key in ["PATH", "SYSTEMROOT", "WINDIR", "PATHEXT"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        for key in [
            "HOME",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "TMPDIR",
            "TEMP",
            "TMP",
        ] {
            cmd.env(key, temp.path());
        }
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", temp.path().join("no-global-config"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = studio_proc::spawn_std(&mut cmd).map_err(|_| Failure::NoClient)?;
        let written = child
            .stdin
            .take()
            .is_some_and(|mut input| input.write_all(pointer.as_bytes()).is_ok());
        let until = Instant::now() + Duration::from_secs(90);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() && written => break,
                Ok(Some(_)) => return Err(Failure::Download),
                Ok(None) if written && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(40))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Failure::Download);
                }
            }
        }
        self.recheck()?;
        let mut from = repo.path().to_path_buf();
        let mut to = git;
        for part in ["lfs", "objects", &oid[..2], &oid[2..4]] {
            from.push(part);
            to.push(part);
            if let Err(e) = fs::create_dir(&to) {
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(Failure::Cache);
                }
            }
            if !to.symlink_metadata().is_ok_and(|m| m.is_dir())
                || to.canonicalize().ok().as_ref() != Some(&to)
            {
                return Err(Failure::Cache);
            }
        }
        from.push(oid);
        let mut input = fs::File::open(from)
            .map_err(|_| Failure::Download)?
            .take(self.target.bytes + 1);
        let mut output = tempfile::NamedTempFile::new_in(&to).map_err(|_| Failure::Cache)?;
        let mut buf = vec![0; 65536];
        let mut total = 0;
        let mut digest = Sha256::new();
        loop {
            let n = input.read(&mut buf).map_err(|_| Failure::Download)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            digest.update(&buf[..n]);
            output.write_all(&buf[..n]).map_err(|_| Failure::Cache)?;
        }
        if total != self.target.bytes
            || digest
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                != *oid
        {
            return Err(Failure::Mismatch);
        }
        output.as_file().sync_all().map_err(|_| Failure::Cache)?;
        self.recheck()?;
        output
            .persist_noclobber(to.join(oid))
            .map_err(|_| Failure::Cache)?;
        if check_cached_pointer(&self.root, &self.target) != CacheCheck::Matched {
            return Err(Failure::Cache);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_credentials_or_ambiguous_endpoints() {
        for url in [
            "http://example.org/repo",
            "https://token@example.org/repo",
            "https://example.org/repo?secret=x",
            "https://example.org/../repo",
            "https://example.org//example",
            "git@host:repo",
            "file://host/repo",
            "ext::other",
            "https://example.org/repo\nnext",
        ] {
            assert_eq!(origin_label(url), Err(Failure::Unsupported));
        }
        assert_eq!(
            origin_label("https://example.org/artist/game.git").unwrap(),
            "example.org · anonymous HTTPS"
        );
    }

    #[test]
    fn reject_a_second_fetch_url_or_url_rewrites_before_client_lookup() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config");
        let check = |more: &str| {
            fs::write(
                &path,
                format!("[remote \"origin\"]\nurl = file:///first.git\n{more}"),
            )
            .unwrap();
            single_origin(&git2::Config::open(&path).unwrap())
        };
        assert_eq!(check(""), Ok("file:///first.git".into()));
        assert_eq!(
            check("pushurl = file:///publish.git"),
            Ok("file:///first.git".into())
        );
        assert_eq!(check("url = file:///second.git"), Err(Failure::Unsupported));
        assert_eq!(
            check("[url \"file:///replacement.git\"]\ninsteadOf = file:///first.git"),
            Err(Failure::Unsupported)
        );
        assert_eq!(check("url"), Err(Failure::Unsupported));
        assert_eq!(
            check("[url \"file:///unrelated.git\"]\ninsteadOf = git://other.example.invalid/"),
            Ok("file:///first.git".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn inherited_descriptor_cannot_hold_or_release_a_later_transfer_lock() {
        let git = tempfile::tempdir().unwrap();
        let acquire = || TransferLock::acquire(git.path());
        let mut inherited = None;
        let failed: Result<()> = (|| {
            let guard = acquire()?;
            // Model a parallel fork without starting a child or touching an origin.
            inherited = Some(guard.0.try_clone().unwrap());
            assert!(matches!(acquire(), Err(Failure::Busy)));
            Err(Failure::Download)
        })();
        assert_eq!(failed, Err(Failure::Download));
        let next = acquire().expect("release on error even before the inherited close");
        drop(inherited.unwrap());
        assert!(matches!(acquire(), Err(Failure::Busy)));
        drop(next);
        assert!(acquire().is_ok());
    }

    #[test]
    fn transfer_lock_preserves_the_existing_file_and_scopes_exclusion_to_its_checkout() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let path = a.path().join("mags-lfs-transfer.lock");
        fs::write(&path, b"retained").unwrap();
        let owner = TransferLock::acquire(a.path()).unwrap();
        assert!(matches!(
            TransferLock::acquire(a.path()),
            Err(Failure::Busy)
        ));
        let independent = TransferLock::acquire(b.path()).unwrap();
        drop(owner);
        assert_eq!(fs::read(&path).unwrap(), b"retained");
        assert!(TransferLock::acquire(a.path()).is_ok());
        assert!(matches!(
            TransferLock::acquire(b.path()),
            Err(Failure::Busy)
        ));
        drop(independent);
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires git-lfs with file transfer support"]
    fn isolated_bare_origin_only_populates_verified_cache() {
        let home = tempfile::tempdir().unwrap();
        let local = home.path().join("local");
        let remote = home.path().join("origin.git");
        let repo = Repository::init(&local).unwrap();
        Repository::init_bare(&remote).unwrap();
        let url = format!("file://{}", remote.display());
        repo.remote("origin", &url).unwrap();
        let payload = b"north pier lamp";
        let oid = crate::golden::sha256_hex(payload);
        let relative = format!("lfs/objects/{}/{}/{}", &oid[..2], &oid[2..4], oid);
        let upstream = remote.join(&relative);
        fs::create_dir_all(upstream.parent().unwrap()).unwrap();
        let target = Pointer {
            path: "Lantern.glb".into(),
            sha256: oid.clone(),
            bytes: payload.len() as u64,
        };
        let file = local.join(&target.path);
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {}\n",
            target.bytes
        );
        fs::write(&file, &pointer).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(&target.path)).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Lab", "test@example.invalid").unwrap();
        let head = repo
            .commit(Some("HEAD"), &sig, &sig, "pointer", &tree, &[])
            .unwrap();
        let plan = prepare(&local, &target).unwrap();
        let cache = repo.path().join(relative);
        let staged = fs::read(repo.path().join("index")).unwrap();
        fs::write(&file, b"unsaved local work").unwrap();
        fs::write(
            local.join(".lfsconfig"),
            "[lfs]\nurl = https://example.invalid/elsewhere\n",
        )
        .unwrap();
        assert_eq!(plan.fetch(), Err(Failure::Changed));
        fs::remove_file(local.join(".lfsconfig")).unwrap();
        repo.remote_set_url("origin", "https://example.invalid/changed")
            .unwrap();
        assert_eq!(plan.fetch(), Err(Failure::Changed));
        repo.remote_set_url("origin", &url).unwrap();
        repo.branch("preview", &repo.find_commit(head).unwrap(), false)
            .unwrap();
        let first = repo.head().unwrap().name().unwrap().to_string();
        repo.set_head("refs/heads/preview").unwrap();
        assert_eq!(plan.fetch(), Err(Failure::Changed));
        repo.set_head(&first).unwrap();
        fs::write(&upstream, b"bad object").unwrap();
        let active = TransferLock::acquire(repo.path()).unwrap();
        assert_eq!(plan.fetch(), Err(Failure::Busy));
        drop(active);
        assert!(matches!(
            plan.fetch(),
            Err(Failure::Download | Failure::Mismatch)
        ));
        assert!(!cache.exists());
        fs::write(upstream, payload).unwrap();
        plan.fetch().unwrap();
        assert_eq!(fs::read(&cache).unwrap(), payload);
        assert_eq!(check_cached_pointer(&local, &target), CacheCheck::Matched);
        assert_eq!(plan.fetch(), Err(Failure::Changed));
        fs::write(&cache, b"changed").unwrap();
        assert_eq!(plan.fetch(), Err(Failure::Changed));
        assert_eq!(fs::read(&cache).unwrap(), b"changed");
        assert_eq!(fs::read(&file).unwrap(), b"unsaved local work");
        assert_eq!(repo.head().unwrap().target(), Some(head));
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), staged);
    }
}

#[cfg(all(test, unix))]
mod workspace;
