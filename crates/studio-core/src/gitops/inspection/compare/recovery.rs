//! Explicit, local, read-back verified copies of Git index conflict versions.
//! A path names an index entry only. Output names are internal constants. No
//! materialization into Assets, working-tree reads, filters or network calls.
pub mod history;
pub mod resolve;
use super::{check, CompareError, Conflict};
use crate::golden::sha256_hex;
use git2::{ObjectType, Oid, Repository};
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const PER_FILE: usize = 32 * 1024 * 1024;
const TOTAL: usize = 128 * 1024 * 1024;
const MAX_INDEX: usize = 64 * 1024 * 1024;
const PREFIX: &str = "mags-recovery-";
const MANIFEST: &str = "manifest.json";
const PROOF: &str = "manifest.sha256";
const ROLES: [&str; 4] = ["indexed", "base", "ours", "theirs"];

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum Failure {
    #[error("The branch or Git index changed. Check Workspace and compare again.")]
    Changed,
    #[error("Recovery requires a private, local Git directory and regular indexed files.")]
    Unsupported,
    #[error("Recovery is limited to 32 MiB per version and 128 MiB in total.")]
    Limit,
    #[error("The source object could not be verified. Compare it again in Git.")]
    Source,
    #[error("Could not create or verify the private recovery copy.")]
    Storage,
}

type Result<T> = std::result::Result<T, Failure>;
use Failure::*;

impl From<CompareError> for Failure {
    fn from(error: CompareError) -> Self {
        match error {
            CompareError::Stale => Changed,
            CompareError::Unsupported => Unsupported,
            CompareError::Unavailable => Source,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Version {
    path: String,
    role: &'static str,
    stage: i32,
    mode: u32,
    blob: String,
    bytes: usize,
    file: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    root: PathBuf,
    branch: Option<String>,
    head: String,
    target: Conflict,
    paired: Option<Conflict>,
    index: String,
    versions: Vec<Version>,
}

#[derive(Debug, Clone, Serialize)]
struct Copy {
    #[serde(flatten)]
    version: Version,
    sha256: String,
    lfs_pointer: bool,
}

#[derive(Debug, Clone)]
pub struct Receipt {
    directory: PathBuf,
    copies: Vec<Copy>,
    manifest: Vec<u8>,
    digest: String,
}

fn directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
        && path.canonicalize().is_ok_and(|p| p == path)
}

fn read_file(path: &Path, limit: usize, private: bool) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata().map_err(|_| Storage)?;
    if !meta.is_file()
        || meta.len() > limit as u64
        || path.canonicalize().map_err(|_| Storage)? != path
    {
        return Err(Storage);
    }
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err(Storage);
        }
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut data = Vec::new();
    File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut data))
        .map_err(|_| Storage)?;
    if data.len() as u64 != meta.len() {
        return Err(Storage);
    }
    Ok(data)
}

fn index_digest(git: &Path) -> Result<String> {
    read_file(&git.join("index"), MAX_INDEX, false)
        .map(|b| sha256_hex(&b))
        .map_err(|_| Unsupported)
}

fn local_repo(root: &Path) -> Result<Repository> {
    let git = root.join(".git");
    if !directory(root) || !directory(&git) {
        return Err(Unsupported);
    }
    let repo = Repository::open(root).map_err(|_| Source)?;
    if repo
        .workdir()
        .and_then(|v| v.canonicalize().ok())
        .as_deref()
        != Some(root)
        || repo.path().canonicalize().ok().as_ref() != Some(&git)
        || repo.commondir().canonicalize().ok().as_ref() != Some(&git)
    {
        return Err(Unsupported);
    }
    Ok(repo)
}

fn safe_key(path: &str) -> bool {
    !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|s| !matches!(s, "" | "." | "..") && !s.eq_ignore_ascii_case(".git"))
}

pub fn prepare(
    root: &Path,
    branch: Option<&str>,
    head: Option<&str>,
    target: &Conflict,
    paired: Option<&Conflict>,
) -> Result<Plan> {
    // Unix permissions are enforced below. Do not claim privacy on a host
    // where private ACLs have not yet been established.
    if !cfg!(unix) {
        return Err(Unsupported);
    }
    let root = root.canonicalize().map_err(|_| Unsupported)?;
    let repo = local_repo(&root)?;
    let git = root.join(".git");
    let index = index_digest(&git)?;
    let selected = target
        .exact_path()
        .filter(|s| safe_key(s))
        .ok_or(Unsupported)?;
    let asset = selected.strip_suffix(".meta").unwrap_or(selected);
    if !safe_key(asset) {
        return Err(Unsupported);
    }
    let metadata = format!("{asset}.meta");
    let other = if selected == asset {
        metadata.as_str()
    } else {
        asset
    };
    check(&repo, target, branch, head)?;
    if let Some(pair) = paired {
        if pair.exact_path() != Some(other) {
            return Err(Changed);
        }
        check(&repo, pair, branch, head)?;
    }
    let mut entries = repo.index().map_err(|_| Source)?;
    entries.read(true).map_err(|_| Source)?;
    let db = repo.odb().map_err(|_| Source)?;
    let mut versions = Vec::new();
    let mut bytes_total = 0;
    for (key, category) in [(asset, "asset"), (metadata.as_str(), "metadata")] {
        for (stage, &role) in ROLES.iter().enumerate() {
            let Some(entry) = entries.get_path(Path::new(key), stage as i32) else {
                continue;
            };
            if entry.path != key.as_bytes() || !matches!(entry.mode, 0o100644 | 0o100755) {
                return Err(Unsupported);
            }
            // A companion with unreviewed conflict entries must be shown
            // explicitly before it can become part of this receipt.
            if (key == selected && stage == 0) || (key == other && paired.is_some() != (stage != 0))
            {
                return Err(Changed);
            }
            let (bytes, kind) = db.read_header(entry.id).map_err(|_| Source)?;
            if kind != ObjectType::Blob {
                return Err(Unsupported);
            }
            if bytes > PER_FILE || bytes_total + bytes > TOTAL {
                return Err(Limit);
            }
            bytes_total += bytes;
            versions.push(Version {
                path: key.into(),
                role,
                stage: stage as i32,
                mode: entry.mode,
                blob: entry.id.to_string(),
                bytes,
                file: format!("{category}-{role}.bin"),
            });
        }
    }
    if !versions.iter().any(|v| v.path == selected) || index_digest(&git)? != index {
        return Err(Changed);
    }
    check(&repo, target, branch, head)?;
    Ok(Plan {
        root,
        branch: branch.map(str::to_owned),
        head: head.ok_or(Changed)?.into(),
        target: target.clone(),
        paired: paired.cloned(),
        index,
        versions,
    })
}

fn write_new(folder: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    if !directory(folder) {
        return Err(Storage);
    }
    let mut open = OpenOptions::new();
    open.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut file = open.open(folder.join(name)).map_err(|_| Storage)?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| Storage)
}

impl Plan {
    pub fn bytes(&self) -> usize {
        self.versions.iter().map(|v| v.bytes).sum()
    }
    pub fn count(&self) -> usize {
        self.versions.len()
    }
    pub fn present(&self, metadata: bool) -> Vec<&'static str> {
        self.versions
            .iter()
            .filter(|v| v.file.starts_with("metadata-") == metadata)
            .map(|v| v.role)
            .collect()
    }
    fn recheck(&self) -> Result<()> {
        let fresh = prepare(
            &self.root,
            self.branch.as_deref(),
            Some(&self.head),
            &self.target,
            self.paired.as_ref(),
        )?;
        if fresh != *self {
            return Err(Changed);
        }
        Ok(())
    }
    pub fn export(&self) -> Result<Receipt> {
        self.recheck()?;
        let repo = local_repo(&self.root)?;
        let db = repo.odb().map_err(|_| Source)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(PREFIX).rand_bytes(16);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let temp = builder
            .tempdir_in(self.root.join(".git"))
            .map_err(|_| Storage)?;
        let folder = temp.path();
        if !directory(folder) {
            return Err(Storage);
        }
        let mut copies = Vec::new();
        for v in &self.versions {
            let id = Oid::from_str(&v.blob).map_err(|_| Source)?;
            if db.read_header(id).map_err(|_| Source)? != (v.bytes, ObjectType::Blob) {
                return Err(Source);
            }
            let object = db.read(id).map_err(|_| Source)?;
            let bytes = object.data();
            if bytes.len() != v.bytes
                || Oid::hash_object_ext(ObjectType::Blob, bytes, id.object_format())
                    .map_err(|_| Source)?
                    != id
            {
                return Err(Source);
            }
            write_new(folder, &v.file, bytes)?;
            copies.push(Copy {
                version: v.clone(),
                sha256: sha256_hex(bytes),
                lfs_pointer: bytes.len() <= 1024 && super::lfs_pointer(bytes).is_some(),
            });
        }
        let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "format":"mags-git-conflict-v1","head":self.head,"branch":self.branch,
            "selected":self.target.exact_path(),"indexSha256":self.index,
            "versions":copies,
        }))
        .map_err(|_| Storage)?;
        let digest = sha256_hex(&manifest);
        write_new(folder, MANIFEST, &manifest)?;
        write_new(folder, PROOF, format!("{digest}  {MANIFEST}\n").as_bytes())?;
        let receipt = Receipt {
            directory: folder.to_owned(),
            copies,
            manifest,
            digest,
        };
        receipt.verify()?;
        self.recheck()?;
        #[cfg(unix)]
        File::open(folder)
            .and_then(|f| f.sync_all())
            .map_err(|_| Storage)?;
        let _published = temp.keep();
        Ok(receipt)
    }
}

impl Receipt {
    pub fn count(&self) -> usize {
        self.copies.len()
    }
    pub fn sha256(&self) -> &str {
        &self.digest
    }
    pub fn verify(&self) -> Result<PathBuf> {
        let folder = &self.directory;
        if !directory(folder) || !directory(folder.parent().ok_or(Storage)?) {
            return Err(Storage);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if folder.metadata().map_err(|_| Storage)?.mode() & 0o077 != 0 {
                return Err(Storage);
            }
        }
        let path = folder.join(MANIFEST);
        if read_file(&path, self.manifest.len(), true)? != self.manifest
            || read_file(&folder.join(PROOF), 100, true)?
                != format!("{}  {MANIFEST}\n", self.digest).as_bytes()
        {
            return Err(Storage);
        }
        for copy in &self.copies {
            let data = read_file(&folder.join(&copy.version.file), copy.version.bytes, true)?;
            if data.len() != copy.version.bytes || sha256_hex(&data) != copy.sha256 {
                return Err(Storage);
            }
        }
        Ok(path)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::conflict_fixture;
    use super::*;
    use std::os::unix::fs::{symlink, MetadataExt};

    #[test]
    fn private_verified_copies_include_stage_zero_metadata_and_leave_edits_alone() {
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 71\n",
            "a".repeat(64)
        );
        let (dir, repo, branch, head, target) =
            conflict_fixture([Some(b"\0base"), None, Some(pointer.as_bytes())]);
        let path = dir.path().join("Pier.txt.meta");
        fs::write(&path, b"paired import settings").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("Pier.txt.meta")).unwrap();
        index.write().unwrap();
        fs::write(&path, b"uncommitted replacement").unwrap();
        let initial = fs::read(repo.path().join("index")).unwrap();
        let plan = prepare(dir.path(), Some(&branch), Some(&head), &target, None).unwrap();
        assert_eq!(plan.present(false), ["base", "theirs"]);
        assert_eq!(plan.present(true), ["indexed"]);
        let receipt = plan.export().unwrap();
        let manifest = receipt.verify().unwrap();
        let folder = manifest.parent().unwrap();
        assert_eq!(
            folder.parent(),
            Some(repo.path().canonicalize().unwrap().as_path())
        );
        assert_eq!(folder.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(manifest.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(receipt.count(), 3);
        let bytes = fs::read(&manifest).unwrap();
        assert_eq!(sha256_hex(&bytes), receipt.sha256());
        let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(doc["versions"][1]["lfs_pointer"], true);
        assert_eq!(
            fs::read(folder.join("metadata-indexed.bin")).unwrap(),
            b"paired import settings"
        );
        assert_eq!(
            fs::read(folder.join("asset-theirs.bin")).unwrap(),
            pointer.as_bytes()
        );
        assert_eq!(fs::read(&path).unwrap(), b"uncommitted replacement");
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), initial);
        assert_eq!(
            fs::read(dir.path().join("Pier.txt")).unwrap(),
            b"untouched marker"
        );
        fs::write(folder.join("asset-base.bin"), b"\0fake").unwrap();
        assert_eq!(receipt.verify(), Err(Storage));
        fs::write(folder.join("asset-base.bin"), b"\0base").unwrap();
        fs::remove_file(folder.join("asset-base.bin")).unwrap();
        symlink(&path, folder.join("asset-base.bin")).unwrap();
        assert_eq!(receipt.verify(), Err(Storage));
        assert_eq!(fs::read(&path).unwrap(), b"uncommitted replacement");
    }

    #[test]
    fn stale_source_and_unsafe_git_paths_do_not_publish() {
        let (dir, repo, branch, head, target) =
            conflict_fixture([Some(b"old"), Some(b"ours"), Some(b"theirs")]);
        let prep = || prepare(dir.path(), Some(&branch), Some(&head), &target, None);
        let plan = prep().unwrap();
        let index = repo.path().join("index");
        let saved = fs::read(&index).unwrap();
        let mut changed = repo.index().unwrap();
        changed.add_path(Path::new("Pier.txt")).unwrap();
        changed.write().unwrap();
        assert_eq!(plan.export().unwrap_err(), Changed);
        fs::write(&index, &saved).unwrap();
        let redirect = dir.path().join("elsewhere");
        fs::rename(&index, &redirect).unwrap();
        symlink(&redirect, &index).unwrap();
        assert_eq!(plan.export().unwrap_err(), Unsupported);
        assert_eq!(fs::read(&redirect).unwrap(), saved);
        assert!(fs::read_dir(repo.path()).unwrap().all(|p| !p
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(PREFIX)));
        for bad in [
            "",
            "../x",
            "Assets/.git/index",
            "a:b",
            "x\\y",
            "/abs",
            "a//b",
            ".",
            "a/../file",
        ] {
            assert!(!safe_key(bad));
        }
    }
    #[test]
    fn rejects_changed_metadata_and_a_tampered_receipt_and_never_reuses_existing_output() {
        let (dir, repo, branch, head, target) =
            conflict_fixture([None, Some(b"ours"), Some(b"theirs")]);
        let prep = || prepare(dir.path(), Some(&branch), Some(&head), &target, None);
        let initial = prep().unwrap();
        fs::write(dir.path().join("Pier.txt.meta"), b"new metadata").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("Pier.txt.meta")).unwrap();
        index.write().unwrap();
        assert_eq!(initial.export().unwrap_err(), Changed);
        let fresh = prep().unwrap();
        let one = fresh.export().unwrap();
        let two = fresh.export().unwrap();
        assert_ne!(one.directory, two.directory);
        fs::write(one.directory.join(MANIFEST), b"{}").unwrap();
        assert_eq!(one.verify(), Err(Storage));
        assert!(two.verify().is_ok());
        fs::write(two.directory.join(PROOF), b"invalid").unwrap();
        assert_eq!(two.verify(), Err(Storage));
    }
}
