//! Private, per-checkout browser preferences. An entry is a bookmark, never
//! authority to open a path. Only the current local index supplies files.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Scale {
    Small,
    #[default]
    Medium,
    Large,
}

impl Scale {
    pub(super) fn size(self) -> (f32, f32) {
        match self {
            Self::Small => (84., 64.),
            Self::Medium => (108., 75.),
            Self::Large => (152., 118.),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Settings {
    pub(super) favorites: BTreeSet<PathBuf>,
    // Older path-only bookmarks continue to work in offline media folders.
    #[serde(default)]
    pub(super) unity: BTreeMap<String, PathBuf>,
    #[serde(skip)]
    pub(super) verified: BTreeMap<PathBuf, String>,
    pub(super) scale: Scale,
}
const MAX: usize = 512;
const MAX_BYTES: u64 = 256 * 1024;
pub(super) fn allowed(path: &Path) -> bool {
    path.starts_with("Assets") && path.components().count()>1 && path.to_str().is_some()
        && path.components().all(|p| matches!(p, std::path::Component::Normal(n) if !n.to_string_lossy().starts_with('.')))
}

pub(super) fn valid_guid(id: &str) -> bool {
    id.len() == 32
        && id.bytes().all(|c| c.is_ascii_hexdigit())
        && id != "00000000000000000000000000000000"
}

// Only read the identity header. Never interpret or write Unity serialization.
// Every read passes the same containment and symlink checks as the preview.
pub(in crate::app::editor) fn identity(root: &Path, path: &Path) -> Option<String> {
    if !allowed(path) {
        return None;
    }
    outputs::project_path(root, path).ok()?;
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(".meta");
    let path = outputs::project_path(root, Path::new(&sidecar)).ok()?;
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(1024)
        .read_to_end(&mut buf)
        .ok()?;
    let id = buf.split(|&c| c == b'\n').take(8).find_map(|line| {
        let text = std::str::from_utf8(line).ok()?;
        text.strip_prefix("guid: ").map(str::trim_end)
    })?;
    valid_guid(id).then(|| id.to_ascii_lowercase())
}

// Offline projects lack AssetDatabase.GUIDToAssetPath. Only relocate a missing
// favorite when the entire bounded index contains one matching sidecar. Never
// guess by basename or contents, or overrule a connected Editor.
const OFFLINE_SCAN_LIMIT: usize = 4096;
pub(super) fn resolve(
    snapshot: &BTreeMap<String, PathBuf>,
    locations: Option<&BTreeMap<String, PathBuf>>,
    files: &[PathBuf],
    complete_offline: bool,
    active: impl Fn() -> bool,
    read: impl Fn(&Path) -> Option<String>,
) -> Option<BTreeMap<PathBuf, String>> {
    let mut resolved = BTreeMap::new();
    let mut missing = BTreeSet::new();
    for (id, last) in snapshot {
        if !active() {
            return None;
        }
        let candidate = match locations {
            Some(table) => table.get(id),
            None => Some(last),
        };
        if let Some(path) =
            candidate.filter(|p| files.binary_search(p).is_ok() && read(p).as_ref() == Some(id))
        {
            resolved.insert(path.clone(), id.clone());
        } else {
            missing.insert(id);
        }
    }
    if locations.is_some()
        || !complete_offline
        || missing.is_empty()
        || files.len() > OFFLINE_SCAN_LIMIT
    {
        return Some(resolved);
    }
    let mut matches = BTreeMap::new();
    for path in files {
        if !active() {
            return None;
        }
        if let Some(id) = read(path).filter(|id| missing.contains(id)) {
            matches
                .entry(id)
                .and_modify(|p| *p = None)
                .or_insert(Some(path));
        }
    }
    for (id, path) in matches {
        if !active() {
            return None;
        }
        // An external import could have completed during the scan.
        if let Some(path) = path.filter(|p| read(p).as_ref() == Some(&id)) {
            resolved.insert(path.clone(), id);
        }
    }
    Some(resolved)
}

impl Settings {
    pub(super) fn count(&self) -> usize {
        self.unity.len() + self.favorites.len()
    }
    pub(super) fn pinned(&self, p: &Path) -> bool {
        self.verified.contains_key(p) || self.favorites.contains(p)
    }
    pub(super) fn forget(&mut self, path: &Path, id: Option<&str>) -> bool {
        if let Some(id) = id {
            if self.unity.get(id).map(PathBuf::as_path) != Some(path) {
                return false;
            }
            self.unity.remove(id);
            self.verified.retain(|_, g| g != id);
            true
        } else {
            self.favorites.remove(path)
        }
    }
    pub(super) fn pin(&mut self, path: &Path, id: Option<&str>) -> bool {
        if let Some(g) = self.verified.get(path).cloned() {
            if Some(g.as_str()) != id {
                return false;
            }
            return self.forget(path, Some(&g));
        }
        if self.favorites.contains(path) || id.is_none() {
            return self.toggle(path);
        }
        let id = id.unwrap();
        if !valid_guid(id)
            || !allowed(path)
            || (self.count() >= MAX && !self.unity.contains_key(id))
        {
            return false;
        }
        self.verified.retain(|_, g| g != id);
        self.verified.insert(path.to_owned(), id.to_owned());
        self.unity.insert(id.to_owned(), path.to_owned());
        true
    }
    pub(super) fn reconcile(
        &mut self,
        snapshot: &BTreeMap<String, PathBuf>,
        resolved: BTreeMap<PathBuf, String>,
    ) -> bool {
        // A star changed during the scan must win over the older snapshot.
        let mut changed = false;
        for (id, old) in snapshot {
            if self.unity.get(id) != Some(old) {
                continue;
            }
            if self.verified.get(old) == Some(id) {
                self.verified.remove(old);
            }
        }
        for (path, id) in resolved {
            if snapshot.get(&id).is_none() || self.unity.get(&id) != snapshot.get(&id) {
                continue;
            }
            if self
                .verified
                .get(&path)
                .is_some_and(|current| current != &id)
            {
                continue;
            }
            if self.unity[&id] != path {
                self.unity.insert(id.clone(), path.clone());
                changed = true;
            }
            if self.favorites.remove(&path) {
                changed = true;
            }
            self.verified.insert(path, id);
        }
        changed
    }

    pub(super) fn path(root: &Path) -> Option<PathBuf> {
        let key: String = Sha256::digest(root.as_os_str().as_encoded_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Some(studio_core::config::studio_config_dir()?.join(format!("assets-{key}.json")))
    }
    pub(super) fn read(path: &Path) -> Option<Self> {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let mut data: Self =
            serde_json::from_reader(std::fs::File::open(path).ok()?.take(MAX_BYTES + 1)).ok()?;
        data.favorites.retain(|p| allowed(p));
        data.unity.retain(|id, p| valid_guid(id) && allowed(p));
        (data.count() <= MAX).then_some(data)
    }
    pub(super) fn toggle(&mut self, rel: &Path) -> bool {
        if self.favorites.remove(rel) {
            return true;
        }
        if self.count() >= MAX || !allowed(rel) {
            return false;
        }
        self.favorites.insert(rel.to_owned())
    }
    pub(super) fn save(&self, path: &Path) -> Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("No preferences directory"))?;
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "Favorites file too large");
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        std::io::Write::write_all(tmp.as_file_mut(), &bytes)?;
        tmp.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_favorites_are_scoped_bounded_and_relative() {
        let root = tempfile::tempdir().unwrap();
        assert_ne!(
            Settings::path(&root.path().join("a")),
            Settings::path(&root.path().join("b"))
        );
        let prefs = root.path().join("prefs/test.json");
        let mut data = Settings::default();
        for path in [
            "Assets",
            "/Users/test.png",
            "../Assets/x",
            "Assets/../hidden",
            "Library/x",
            "Assets/.hidden",
        ] {
            assert!(!data.toggle(Path::new(path)));
        }
        for path in ["Assets/a/one.png", "Assets/b/one.png"] {
            assert!(data.toggle(Path::new(path)));
        }
        data.scale = Scale::Large;
        data.save(&prefs).unwrap();
        assert_eq!(Some(&data), Settings::read(&prefs).as_ref());
        assert!(data.toggle(Path::new("Assets/b/one.png")));
        assert_eq!(data.favorites.len(), 1);
        for i in 1..MAX {
            assert!(data.toggle(&PathBuf::from(format!("Assets/{i}"))));
        }
        assert!(!data.toggle(Path::new("Assets/overflow")));
        std::fs::write(
            &prefs,
            br#"{"favorites":["../bad","Assets/one.png"],"scale":"Medium"}"#,
        )
        .unwrap();
        assert_eq!(Settings::read(&prefs).unwrap().favorites.len(), 1);
        std::fs::write(&prefs, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(Settings::read(&prefs).is_none());
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    const GUID: &str = "1234567890abcdef1234567890abcdef";
    const OTHER: &str = "abcdef1234567890abcdef1234567890";

    #[test]
    fn moved_favorite_never_attaches_to_a_reused_path_and_unpin_wins() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Settings::default();
        let old = Path::new("Assets/Amber.mat");
        let new = Path::new("Assets/Lighting/Glow.mat");
        assert!(s.pin(old, Some(GUID)));
        let prefs = d.path().join("state.json");
        s.save(&prefs).unwrap();
        let mut s = Settings::read(&prefs).unwrap();
        assert!(!s.pinned(old));
        assert_eq!(s.count(), 1);
        let prev = s.unity.clone();
        assert!(s.reconcile(&prev, BTreeMap::from([(new.into(), GUID.into())])));
        assert!(!s.pinned(old) && s.pinned(new));
        assert!(s.pin(old, Some(OTHER)));
        assert!(s.pinned(old) && s.pinned(new));
        let prev = s.unity.clone();
        assert!(s.pin(new, Some(GUID)));
        s.reconcile(
            &prev,
            BTreeMap::from([(new.into(), GUID.into()), (old.into(), OTHER.into())]),
        );
        assert!(s.pinned(old) && !s.pinned(new));
        assert_eq!(s.count(), 1);
    }
    #[test]
    fn unresolved_id_does_not_adopt_replacement_or_malformed_id() {
        let mut s = Settings::default();
        let old = Path::new("Assets/Amber.mat");
        assert!(!s.pin(old, Some("bad")));
        assert!(s.pin(old, Some(GUID)));
        let prev = s.unity.clone();
        s.reconcile(&prev, BTreeMap::new());
        assert!(!s.pinned(old));
        assert!(s.pin(old, Some(OTHER)));
        assert!(s.forget(old, Some(GUID)));
        assert_eq!(s.verified.get(old).unwrap(), OTHER);
    }
    #[test]
    fn offline_recovery_requires_one_current_match_and_a_complete_index() {
        let old = PathBuf::from("Assets/A.mat");
        let new = PathBuf::from("Assets/B.mat");
        let files = [old.clone(), new.clone(), PathBuf::from("Assets/C.mat")];
        let snapshot = BTreeMap::from([(GUID.into(), old.clone())]);
        let lookup = |p: &Path| Some(if p == old { OTHER } else { GUID }.to_owned());
        let moved = resolve(&snapshot, None, &files[..2], true, || true, lookup).unwrap();
        assert_eq!(moved, BTreeMap::from([(new.clone(), GUID.into())]));
        assert!(resolve(&snapshot, None, &files, true, || true, lookup)
            .unwrap()
            .is_empty());
        assert!(
            resolve(&snapshot, None, &files[..2], false, || true, lookup)
                .unwrap()
                .is_empty()
        );
        assert!(resolve(
            &snapshot,
            Some(&BTreeMap::new()),
            &files[..2],
            true,
            || true,
            lookup
        )
        .unwrap()
        .is_empty());
        let live = BTreeMap::from([(GUID.into(), new.clone())]);
        assert_eq!(
            resolve(&snapshot, Some(&live), &files, false, || true, lookup).unwrap(),
            moved
        );
        assert!(resolve(&snapshot, None, &files[..2], true, || false, lookup).is_none());
        let count = std::cell::Cell::new(0);
        let replaced = resolve(
            &snapshot,
            None,
            &files[..2],
            true,
            || true,
            |p| {
                if p == new {
                    count.set(count.get() + 1);
                    if count.get() > 1 {
                        return None;
                    }
                }
                lookup(p)
            },
        )
        .unwrap();
        assert!(replaced.is_empty());
    }

    #[test]
    fn very_large_offline_projects_only_read_the_recorded_path() {
        let files: Vec<_> = (0..=OFFLINE_SCAN_LIMIT)
            .map(|i| PathBuf::from(format!("Assets/{i:05}.png")))
            .collect();
        let snapshot = BTreeMap::from([(GUID.into(), files[0].clone())]);
        let reads = std::cell::Cell::new(0);
        let result = resolve(
            &snapshot,
            None,
            &files,
            true,
            || true,
            |p| {
                reads.set(reads.get() + 1);
                assert_eq!(p, files[0]);
                None
            },
        )
        .unwrap();
        assert!(result.is_empty());
        assert_eq!(reads.get(), 1);
    }
}
