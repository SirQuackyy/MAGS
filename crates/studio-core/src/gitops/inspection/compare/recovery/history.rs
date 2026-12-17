//! Read-only inspection of private conflict copies, independent of today's
//! index and working tree. The manifest is untrusted. Never use one of its
//! paths to locate a file, even when its adjacent checksum also matches.
use super::super::{preview_bytes, StagePreview};
use super::*;
use serde::Deserialize;
use std::time::SystemTime;

const MAX_MANIFEST: usize = 64 * 1024;
const MAX_BACKUPS: usize = 128;
const MAX_DIRECTORY_ENTRIES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Issue {
    #[error("Missing file or folder")]
    Missing,
    #[error("Contents do not match the recorded hashes")]
    Mismatch,
    #[error("The receipt is invalid or incomplete")]
    Invalid,
    #[error("Linked, shared or unreadable storage")]
    Unsafe,
    #[error("The receipt changed. Refresh the list.")]
    Replaced,
    #[error("Recovery history needs a private local Git folder on a supported platform.")]
    Unavailable,
}

type Checked<T> = std::result::Result<T, Issue>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub selected: String,
    pub head: String,
    pub branch: Option<String>,
    pub digest: String,
    pub bytes: usize,
    pub count: usize,
}

#[derive(Clone, Debug)]
pub struct Entry {
    folder: PathBuf,
    // Pin the supplemental resolution separately. It is never a file path
    // source, and a corrupt result must not hide the three original versions.
    resolution: Checked<Option<String>>,
    pub modified: Option<SystemTime>,
    pub summary: Checked<Summary>,
}

pub struct Catalog {
    pub entries: Vec<Entry>,
    pub limited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    format: String,
    head: String,
    branch: Option<String>,
    selected: String,
    #[serde(rename = "indexSha256")]
    index: String,
    versions: Vec<Identity>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub path: String,
    pub role: String,
    pub stage: usize,
    pub mode: u32,
    pub blob: String,
    pub bytes: usize,
    file: String,
    pub sha256: String,
    pub lfs_pointer: bool,
}

pub struct Inspected {
    pub identity: Identity,
    pub preview: Checked<StagePreview>,
}

fn meta(path: &Path) -> Checked<fs::Metadata> {
    path.symlink_metadata().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Issue::Missing,
        _ => Issue::Unsafe,
    })
}

fn private_dir(path: &Path) -> Checked<()> {
    let m = meta(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o077 != 0 {
            return Err(Issue::Unsafe);
        }
    }
    if !cfg!(unix) || !m.is_dir() || !directory(path) {
        return Err(Issue::Unsafe);
    }
    Ok(())
}

fn private_file(path: &Path, cap: usize) -> Checked<Vec<u8>> {
    let m = meta(path)?;
    if !m.is_file() {
        return Err(Issue::Unsafe);
    }
    if m.len() > cap as u64 {
        return Err(Issue::Mismatch);
    }
    read_file(path, cap, true).map_err(|_| Issue::Unsafe)
}

fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn full_oid(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && Oid::from_str(id).is_ok_and(|v| v.to_string() == id)
}

fn record(folder: &Path) -> Checked<(Summary, Vec<Identity>)> {
    private_dir(folder)?;
    let bytes = private_file(&folder.join(MANIFEST), MAX_MANIFEST)?;
    let digest = sha256_hex(&bytes);
    if private_file(&folder.join(PROOF), 100)? != format!("{digest}  {MANIFEST}\n").as_bytes() {
        return Err(Issue::Mismatch);
    }
    let doc: Record = serde_json::from_slice(&bytes).map_err(|_| Issue::Invalid)?;
    let asset = doc.selected.strip_suffix(".meta").unwrap_or(&doc.selected);
    let metadata = format!("{asset}.meta");
    if doc.format != "mags-git-conflict-v1"
        || !safe_key(asset)
        || !safe_key(&doc.selected)
        || super::super::details::label(doc.selected.as_bytes()) != doc.selected
        || !full_oid(&doc.head)
        || !hex(&doc.index)
        || doc
            .branch
            .as_deref()
            .is_some_and(|b| b.is_empty() || super::super::details::label(b.as_bytes()) != b)
        || !(1..=6).contains(&doc.versions.len())
    {
        return Err(Issue::Invalid);
    }
    let mut flags = [0u8; 2];
    let mut total = 0;
    for v in &doc.versions {
        let (kind, side) = if v.path == asset {
            ("asset", 0)
        } else if v.path == metadata {
            ("metadata", 1)
        } else {
            return Err(Issue::Invalid);
        };
        let role = ROLES.get(v.stage).ok_or(Issue::Invalid)?;
        let bit = 1u8 << v.stage;
        if v.role != *role
            || v.file != format!("{kind}-{role}.bin")
            || !matches!(v.mode, 0o100644 | 0o100755)
            || !full_oid(&v.blob)
            || v.blob.len() != doc.head.len()
            || !hex(&v.sha256)
            || v.bytes > PER_FILE
            || total + v.bytes > TOTAL
            || flags[side] & bit != 0
            || flags[side] & 1 != 0
            || (v.stage == 0 && (flags[side] != 0 || v.path == doc.selected))
        {
            return Err(Issue::Invalid);
        }
        flags[side] |= bit;
        total += v.bytes;
    }
    if !doc.versions.iter().any(|v| v.path == doc.selected) {
        return Err(Issue::Invalid);
    }
    Ok((
        Summary {
            selected: doc.selected,
            head: doc.head,
            branch: doc.branch,
            digest,
            bytes: total,
            count: doc.versions.len(),
        },
        doc.versions,
    ))
}

/// Read only bounded manifest metadata. Defer decoding and hashing the actual
/// copies until a single receipt is selected.
pub fn scan(root: &Path) -> Checked<Catalog> {
    if !cfg!(unix) {
        return Err(Issue::Unavailable);
    }
    let root = root.canonicalize().map_err(|_| Issue::Unavailable)?;
    local_repo(&root).map_err(|_| Issue::Unavailable)?;
    let mut dirs = Vec::new();
    let mut limited = false;
    for (i, item) in fs::read_dir(root.join(".git"))
        .map_err(|_| Issue::Unavailable)?
        .enumerate()
    {
        if i >= MAX_DIRECTORY_ENTRIES {
            limited = true;
            break;
        }
        let item = item.map_err(|_| Issue::Unavailable)?;
        let name = item.file_name();
        let Some(token) = name.to_str().and_then(|s| s.strip_prefix(PREFIX)) else {
            continue;
        };
        if token.len() != 16 || !token.bytes().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let folder = item.path();
        let when = folder
            .symlink_metadata()
            .ok()
            .and_then(|m| m.modified().ok());
        dirs.push((when, folder));
    }
    dirs.sort_unstable_by(|a, b| b.cmp(a));
    limited |= dirs.len() > MAX_BACKUPS;
    let entries = dirs
        .into_iter()
        .take(MAX_BACKUPS)
        .map(|(modified, folder)| {
            let summary = record(&folder).map(|(s, _)| s);
            Entry {
                resolution: resolution(&folder).map(|doc| doc.map(|data| sha256_hex(&data))),
                folder,
                modified,
                summary,
            }
        })
        .collect();
    Ok(Catalog { entries, limited })
}

impl Catalog {
    /// Recheck the outstanding journal, index and blob to open only the
    /// matching copy. Do not fall back to an unrelated or newer export.
    pub fn position_for_interruption(
        &self,
        root: &Path,
        proof: &super::resolve::InterruptionProof,
    ) -> Checked<usize> {
        let root = root.canonicalize().map_err(|_| Issue::Unavailable)?;
        if super::resolve::interruption(&root).1.as_ref() != Some(proof) {
            return Err(Issue::Replaced);
        }
        let git = root.join(".git");
        let (position, entry) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, entry)| {
                entry.folder.parent() == Some(git.as_path())
                    && entry.folder.file_name().and_then(|v| v.to_str())
                        == Some(proof.folder.as_str())
            })
            .ok_or(if self.limited {
                Issue::Unavailable
            } else {
                Issue::Missing
            })?;
        let summary = entry.summary.as_ref().map_err(|issue| *issue)?;
        if summary.digest != proof.manifest
            || summary.selected != proof.path
            || summary.head != proof.head
            || sha256_hex(&private_file(&entry.folder.join("resolution.json"), 8192)?)
                != proof.journal
        {
            return Err(Issue::Replaced);
        }
        Ok(position)
    }

    /// A second export of the same conflict can have an identical manifest.
    /// Do not silently substitute it if the requested private copy disappeared.
    pub fn position_for_receipt(&self, receipt: &Receipt) -> Checked<usize> {
        let (at, entry) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, entry)| entry.folder == receipt.directory)
            .ok_or(if self.limited {
                Issue::Unavailable
            } else {
                Issue::Missing
            })?;
        let summary = entry.summary.as_ref().map_err(|issue| *issue)?;
        if summary.digest != receipt.sha256() {
            return Err(Issue::Replaced);
        }
        Ok(at)
    }
}

impl Entry {
    pub fn same_copy(&self, other: &Self) -> bool {
        self.folder == other.folder
            && self.summary == other.summary
            && self.resolution == other.resolution
    }
    pub fn inspect(&self, root: &Path) -> Checked<Vec<Inspected>> {
        let root = root.canonicalize().map_err(|_| Issue::Unavailable)?;
        if self.folder.parent() != Some(root.join(".git").as_path()) {
            return Err(Issue::Unsafe);
        }
        local_repo(&root).map_err(|_| Issue::Unavailable)?;
        let expected = self.summary.as_ref().map_err(|e| *e)?;
        let (now, versions) = record(&self.folder)?;
        if &now != expected {
            return Err(Issue::Replaced);
        }
        let mut results: Vec<Inspected> = versions
            .into_iter()
            .map(|identity| {
                let preview = inspect_one(&self.folder, &identity);
                Inspected { identity, preview }
            })
            .collect();
        if let Some(merged) = self.merged_result(expected) {
            results.push(merged);
        }
        if &record(&self.folder)?.0 != expected {
            return Err(Issue::Replaced);
        }
        Ok(results)
    }
}

// A version-one receipt selects a side already in the original manifest.
// Only bounded local metadata is read until the user opens this backup.
fn resolution(folder: &Path) -> Checked<Option<Vec<u8>>> {
    private_dir(folder)?;
    let merged = folder.join("reviewed-merge.txt");
    let has_file = !matches!(meta(&merged), Err(Issue::Missing));
    let raw = match private_file(&folder.join("resolution.json"), 8192) {
        Err(Issue::Missing) if !has_file => return Ok(None),
        other => other?,
    };
    let header: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| Issue::Invalid)?;
    if header["version"] == 1 && !has_file {
        return Ok(None);
    }
    Ok(Some(raw))
}

impl Entry {
    fn merged_result(&self, expected: &Summary) -> Option<Inspected> {
        // The v2 journal is for exactly three versions of one document.
        if expected.count != 3 || !resolve::supported(&expected.selected) {
            return None;
        }
        let mut id = Identity {
            path: expected.selected.clone(),
            role: "merged".into(),
            stage: 0,
            mode: 0o100644,
            blob: String::new(),
            bytes: 0,
            file: String::new(),
            sha256: String::new(),
            lfs_pointer: false,
        };
        let read = || -> Checked<Option<(Vec<u8>, String)>> {
            let raw = resolution(&self.folder)?;
            let pinned = self.resolution.as_ref().map_err(|e| *e)?;
            if raw.as_ref().map(|bytes| sha256_hex(bytes)).as_ref() != pinned.as_ref() {
                return Err(Issue::Replaced);
            }
            let Some(raw) = raw else {
                return Ok(None);
            };
            let checked = resolve::archived_merge(&self.folder, &expected.digest, &raw)
                .ok_or(Issue::Mismatch)?;
            if resolution(&self.folder)?.as_deref() != Some(raw.as_slice()) {
                return Err(Issue::Replaced);
            }
            Ok(Some(checked))
        };
        let preview = match read() {
            Ok(None) => return None,
            Ok(Some((bytes, blob))) => {
                id.blob = blob;
                id.bytes = bytes.len();
                id.sha256 = sha256_hex(&bytes);
                preview_bytes(&bytes).map_err(|_| Issue::Invalid)
            }
            Err(issue) => Err(issue),
        };
        Some(Inspected {
            identity: id,
            preview,
        })
    }
}

fn inspect_one(folder: &Path, v: &Identity) -> Checked<StagePreview> {
    private_dir(folder)?;
    let category = if v.file.starts_with("metadata-") {
        "metadata"
    } else {
        "asset"
    };
    let role = ROLES.get(v.stage).ok_or(Issue::Invalid)?;
    let path = folder.join(format!("{category}-{role}.bin"));
    let bytes = private_file(&path, v.bytes)?;
    let blob = Oid::from_str(&v.blob).map_err(|_| Issue::Invalid)?;
    if bytes.len() != v.bytes
        || sha256_hex(&bytes) != v.sha256
        || Oid::hash_object_ext(ObjectType::Blob, &bytes, blob.object_format())
            .map_err(|_| Issue::Invalid)?
            != blob
        || v.lfs_pointer != (bytes.len() <= 1024 && super::super::lfs_pointer(&bytes).is_some())
    {
        return Err(Issue::Mismatch);
    }
    preview_bytes(&bytes).map_err(|_| Issue::Invalid)
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::super::tests::conflict_fixture;
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn fixture() -> (tempfile::TempDir, Receipt) {
        let (dir, _repo, branch, head, target) =
            conflict_fixture([Some(b"base"), Some(b"mine"), Some(b"\0binary")]);
        let receipt = prepare(dir.path(), Some(&branch), Some(&head), &target, None)
            .unwrap()
            .export()
            .unwrap();
        (dir, receipt)
    }

    #[test]
    fn requested_copy_must_match_the_exact_folder_and_manifest_even_with_a_twin() {
        let (dir, _repo, branch, head, target) =
            conflict_fixture([Some(b"base"), Some(b"mine"), Some(b"other")]);
        let root = dir.path();
        let plan = prepare(root, Some(&branch), Some(&head), &target, None).unwrap();
        let original = plan.export().unwrap();
        let twin = plan.export().unwrap();
        assert_eq!(original.sha256(), twin.sha256());
        let catalog = scan(root).unwrap();
        assert_eq!(catalog.entries.len(), 2);
        let first = catalog.position_for_receipt(&original).unwrap();
        let second = catalog.position_for_receipt(&twin).unwrap();
        assert_ne!(first, second);
        let mut changed: serde_json::Value = serde_json::from_slice(&original.manifest).unwrap();
        changed["branch"] = "changed".into();
        rewrite(&original.directory, &changed);
        let catalog = scan(root).unwrap();
        assert_eq!(
            catalog.position_for_receipt(&original),
            Err(Issue::Replaced)
        );
        assert!(catalog.position_for_receipt(&twin).is_ok());
        fs::rename(&original.directory, root.join(".git/removed-copy")).unwrap();
        let catalog = scan(root).unwrap();
        assert_eq!(catalog.position_for_receipt(&original), Err(Issue::Missing));
        assert_eq!(catalog.position_for_receipt(&twin), Ok(0));
        twin.verify().unwrap();
    }

    #[test]
    fn past_copies_preview_verified_data_after_the_index_conflict_is_gone() {
        let (dir, receipt) = fixture();
        let root = dir.path();
        let repo = Repository::open(root).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("Pier.txt")).unwrap();
        index.write().unwrap();
        assert!(!index.has_conflicts());
        let saved = fs::read(repo.path().join("index")).unwrap();
        let entries = scan(root).unwrap().entries;
        assert_eq!(entries.len(), 1);
        let summary = entries[0].summary.as_ref().unwrap();
        assert_eq!(summary.selected, "Pier.txt");
        assert_eq!(summary.digest, receipt.sha256());
        let records = entries[0].inspect(root).unwrap();
        assert_eq!(records.len(), 3);
        assert!(
            matches!(&records[1].preview, Ok(StagePreview::Text{lines,..}) if lines==&["mine"])
        );
        assert!(matches!(
            records[2].preview,
            Ok(StagePreview::Binary { .. })
        ));
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), saved);
        assert_eq!(
            fs::read(root.join("Pier.txt")).unwrap(),
            b"untouched marker"
        );
        receipt.verify().unwrap();
    }

    #[test]
    fn distinguishes_missing_tampered_linked_and_swapped_copies_without_following_them() {
        let (dir, receipt) = fixture();
        let entry = scan(dir.path()).unwrap().entries.remove(0);
        let payload = receipt.directory.join("asset-ours.bin");
        fs::write(&payload, b"fake").unwrap();
        fs::remove_file(receipt.directory.join("asset-base.bin")).unwrap();
        let symlinked = receipt.directory.join("asset-theirs.bin");
        fs::remove_file(&symlinked).unwrap();
        symlink(dir.path().join("Pier.txt"), &symlinked).unwrap();
        let a = entry.inspect(dir.path()).unwrap();
        assert!(matches!(a[0].preview, Err(Issue::Missing)));
        assert!(matches!(a[1].preview, Err(Issue::Mismatch)));
        assert!(matches!(a[2].preview, Err(Issue::Unsafe)));
        let (other, _) = fixture();
        assert!(matches!(entry.inspect(other.path()), Err(Issue::Unsafe)));
        fs::write(receipt.directory.join(PROOF), b"bad").unwrap();
        assert!(matches!(entry.inspect(dir.path()), Err(Issue::Mismatch)));
        fs::remove_file(receipt.directory.join(MANIFEST)).unwrap();
        assert_eq!(
            scan(dir.path()).unwrap().entries[0].summary,
            Err(Issue::Missing)
        );
    }

    fn rewrite(folder: &Path, doc: &serde_json::Value) {
        let bytes = serde_json::to_vec(doc).unwrap();
        fs::write(folder.join(MANIFEST), &bytes).unwrap();
        fs::write(
            folder.join(PROOF),
            format!("{}  {MANIFEST}\n", sha256_hex(&bytes)),
        )
        .unwrap();
    }

    #[test]
    fn refuses_forged_filenames_duplicate_stages_and_replaced_receipts() {
        let (dir, receipt) = fixture();
        let root = dir.path();
        let entry = scan(root).unwrap().entries.remove(0);
        let original: serde_json::Value = serde_json::from_slice(&receipt.manifest).unwrap();
        for change in ["path", "file", "role", "stage", "mode", "sha256", "bytes"] {
            let mut doc = original.clone();
            doc["versions"][0][change] = match change {
                "mode" => serde_json::json!(0o120000),
                "bytes" => serde_json::json!(PER_FILE + 1),
                "stage" => serde_json::json!(8),
                _ => serde_json::json!("../asset-base.bin"),
            };
            rewrite(&receipt.directory, &doc);
            assert_eq!(scan(root).unwrap().entries[0].summary, Err(Issue::Invalid));
        }
        let mut duplicate = original.clone();
        duplicate["versions"][1] = original["versions"][0].clone();
        rewrite(&receipt.directory, &duplicate);
        assert_eq!(scan(root).unwrap().entries[0].summary, Err(Issue::Invalid));
        let mut swapped = original;
        swapped["versions"][0]["blob"] = swapped["versions"][1]["blob"].clone();
        rewrite(&receipt.directory, &swapped);
        assert!(matches!(entry.inspect(root), Err(Issue::Replaced)));
        let fresh = scan(root).unwrap().entries.remove(0);
        assert!(!entry.same_copy(&fresh));
        assert!(matches!(
            fresh.inspect(root).unwrap()[0].preview,
            Err(Issue::Mismatch)
        ));
    }

    #[test]
    fn identical_receipts_stay_distinct_and_lfs_remains_a_pointer() {
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 43\n",
            "a".repeat(64)
        );
        let (dir, _, branch, head, target) =
            conflict_fixture([None, Some(pointer.as_bytes()), Some(b"local")]);
        let plan = prepare(dir.path(), Some(&branch), Some(&head), &target, None).unwrap();
        let first = plan.export().unwrap();
        let initial = scan(dir.path()).unwrap().entries.remove(0);
        let second = plan.export().unwrap();
        assert_eq!(first.sha256(), second.sha256());
        let fresh = scan(dir.path()).unwrap();
        assert_eq!(fresh.entries.len(), 2);
        assert_eq!(
            fresh
                .entries
                .iter()
                .filter(|e| e.same_copy(&initial))
                .count(),
            1
        );
        let checked = initial.inspect(dir.path()).unwrap();
        assert!(matches!(
            &checked[0].preview,
            Ok(StagePreview::Lfs { bytes: 43, .. })
        ));
        assert!(!dir.path().join(".git/lfs").exists());
    }

    #[test]
    fn reports_unsafe_folders_and_caps_the_listing() {
        let (dir, receipt) = fixture();
        let root = dir.path();
        fs::set_permissions(&receipt.directory, fs::Permissions::from_mode(0o755)).unwrap();
        let git = root.join(".git");
        symlink(
            &receipt.directory,
            git.join(format!("{PREFIX}1234567890123456")),
        )
        .unwrap();
        fs::create_dir(git.join("mags-recovery-other")).unwrap();
        let list = scan(root).unwrap();
        assert_eq!(list.entries.len(), 2);
        assert!(list.entries.iter().all(|r| r.summary == Err(Issue::Unsafe)));
        for i in 0..MAX_BACKUPS {
            fs::create_dir(git.join(format!("{PREFIX}{i:016}"))).unwrap();
        }
        let list = scan(root).unwrap();
        assert!(list.limited);
        assert_eq!(list.entries.len(), MAX_BACKUPS);
    }
}
