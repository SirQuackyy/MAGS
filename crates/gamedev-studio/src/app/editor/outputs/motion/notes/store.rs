//! Typed storage for recorded animation sheet cells.
use super::{CellId, Revision};
use crate::app::editor::review_notes;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(super) use review_notes::{path, valid_text};
pub(super) type Note = review_notes::Note<Key>;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    pub revision: Revision,
    pub cell: CellId,
}

fn valid_key(key: &Key) -> bool {
    let safe_hash = |text: &str| text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    key.revision.file < 128
        && key.cell.0 < 128
        && key.cell.1 < 128
        && safe_hash(&key.revision.sha)
        && key.revision.model_sha.as_deref().is_none_or(safe_hash)
}

pub(super) fn load(path: &Path) -> Result<Vec<Note>> {
    review_notes::load(path, valid_key)
}

pub(super) fn update(
    path: &Path,
    key: Key,
    previous: Option<&str>,
    replacement: Option<String>,
) -> Result<()> {
    review_notes::update(path, key, previous, replacement, valid_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
