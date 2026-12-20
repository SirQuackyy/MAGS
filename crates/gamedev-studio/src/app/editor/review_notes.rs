//! Local review feedback storage with caller-validated identities.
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

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Note<Key> {
    pub key: Key,
    pub text: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Collection<Key> {
    notes: Vec<Note<Key>>,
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

pub(super) fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_TEXT_BYTES && !text.contains(['\r', '\n', '\0'])
}

pub(super) fn load<Key>(path: &Path, valid_key: impl Fn(&Key) -> bool) -> Result<Vec<Note<Key>>>
where
    Key: serde::de::DeserializeOwned + Eq,
{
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
    let collection: Collection<Key> = serde_json::from_slice(&bytes)?;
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

struct NotesLock(File);

impl Drop for NotesLock {
    fn drop(&mut self) {
        // A fork may retain the open file description until its child execs.
        // Explicitly unlock on every exit, including rejected stale updates.
        let _ = self.0.unlock();
    }
}

pub(super) fn update<Key>(
    path: &Path,
    key: Key,
    previous: Option<&str>,
    replacement: Option<String>,
    valid_key: impl Fn(&Key) -> bool,
) -> Result<()>
where
    Key: Serialize + serde::de::DeserializeOwned + Eq,
{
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
    let _lock = NotesLock(lock);
    let mut notes = load(path, &valid_key)?;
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn notes_lock_releases_while_another_descriptor_is_still_open() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notes.lock");
        let lock = File::create(&path).unwrap();
        lock.try_lock().unwrap();
        let retained = lock.try_clone().unwrap();
        let competitor = OpenOptions::new().write(true).open(&path).unwrap();

        assert!(competitor.try_lock().is_err());
        drop(NotesLock(lock));
        competitor.try_lock().unwrap();
        drop(retained);
    }
}
