//! Explicit, local pose feedback. A saved key identifies a single verified cell.
use super::{CellId, Revision};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const MAX_NOTES: usize = 64;
const MAX_TEXT_BYTES: usize = 512;
const MAX_FILE_BYTES: u64 = 96 * 1024;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    pub revision: Revision,
    pub cell: CellId,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Note {
    pub key: Key,
    pub text: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Collection {
    notes: Vec<Note>,
}

pub(super) fn path(root: &Path, scope: impl Serialize) -> Option<PathBuf> {
    let mut hash = Sha256::new();
    let project = root.as_os_str().as_encoded_bytes();
    hash.update((project.len() as u64).to_le_bytes());
    hash.update(project);
    hash.update(serde_json::to_vec(&scope).ok()?);
    let digest: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(
        studio_core::config::studio_config_dir()?
            .join("pose-notes")
            .join(format!("{digest}.json")),
    )
}

fn valid_key(key: &Key) -> bool {
    let safe_hash = |text: &str| text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    key.revision.file < 128
        && key.cell.0 < 128
        && key.cell.1 < 128
        && safe_hash(&key.revision.sha)
        && key.revision.model_sha.as_deref().is_none_or(safe_hash)
}

pub(super) fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_TEXT_BYTES && !text.contains(['\r', '\n', '\0'])
}

pub(super) fn load(path: &Path) -> Result<Vec<Note>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE_BYTES,
        "Invalid pose notes file"
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "Pose notes file is too large"
    );
    let collection: Collection = serde_json::from_slice(&bytes)?;
    ensure!(
        collection.notes.len() <= MAX_NOTES,
        "Too many saved pose notes"
    );
    for (index, note) in collection.notes.iter().enumerate() {
        ensure!(
            valid_key(&note.key)
                && valid_text(&note.text)
                && collection.notes[..index]
                    .iter()
                    .all(|previous| previous.key != note.key),
            "Invalid saved pose note"
        );
    }
    Ok(collection.notes)
}

pub(super) fn update(
    path: &Path,
    key: Key,
    previous: Option<&str>,
    replacement: Option<String>,
) -> Result<()> {
    ensure!(valid_key(&key), "Invalid pose reference");
    ensure!(
        replacement.as_deref().is_none_or(valid_text),
        "Enter a note of up to 512 bytes"
    );
    let directory = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("No pose notes folder"))?;
    fs::create_dir_all(directory)?;
    // Lock a separate file because the data file is replaced atomically.
    let lock_path = path.with_extension("lock");
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    lock.try_lock()?;
    let mut notes = load(path)?;
    let index = notes.iter().position(|note| note.key == key);
    ensure!(
        index.map(|index| notes[index].text.as_str()) == previous,
        "This note changed in another window. Reopen the preview before editing it."
    );
    match (index, replacement) {
        (Some(index), Some(text)) => notes[index].text = text,
        (None, Some(text)) => {
            ensure!(
                notes.len() < MAX_NOTES,
                "This result already has 64 saved pose notes"
            );
            notes.push(Note { key, text });
        }
        (Some(index), None) => {
            notes.remove(index);
        }
        (None, None) => return Ok(()),
    }
    let bytes = serde_json::to_vec(&Collection { notes })?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "Pose notes file is too large"
    );
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(sample: usize) -> Key {
        Key {
            revision: Revision {
                file: 1,
                sha: "a".repeat(64),
                geometry: [2; 32],
                model_sha: Some("b".repeat(64)),
            },
            cell: (2, sample),
        }
    }

    #[test]
    fn motion_notes_restore_exact_keys_and_reject_stale_updates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.json");
        assert!(load(&path).unwrap().is_empty());
        update(&path, key(1), None, Some("Check toe".into())).unwrap();
        update(&path, key(2), None, Some("Good".into())).unwrap();
        assert!(update(&path, key(1), None, Some("Old edit".into())).is_err());
        assert!(update(&path, key(1), Some("Check toe"), Some(" ".into())).is_err());
        let reopened = load(&path).unwrap();
        assert!(reopened[0].key == key(1) && reopened[1].key == key(2));
        assert_eq!(reopened[0].text, "Check toe");
        update(&path, key(1), Some("Check toe"), None).unwrap();
        let reopened = load(&path).unwrap();
        assert!(reopened.len() == 1 && reopened[0].key == key(2));
    }

    #[test]
    fn motion_notes_refuse_to_replace_an_invalid_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.json");
        let original = b"{ broken";
        fs::write(&path, original).unwrap();
        assert!(update(&path, key(1), None, Some("Check toe".into())).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
    }
}
