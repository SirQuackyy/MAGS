//! Device-local preferences. Never follow a file symlink, rotate an invalid
//! primary into the good backup, or replace data read by a different instance.
use super::*;
use anyhow::{anyhow, bail};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[cfg(test)]
pub(super) mod durability;

type Hash = [u8; 32];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Source {
    #[default]
    New,
    // Rotation will replace the backup too. A stale window must own the
    // exact bytes (or observed absence) of both publications.
    Current(Hash, Option<Hash>),
    Backup(Option<Hash>, Hash),
    Damaged(Hash),
    BackupBlocked,
    Blocked,
}

impl Source {
    pub(super) fn repairable(self) -> bool {
        matches!(self, Self::Backup(..) | Self::Damaged(_))
    }
    pub(super) fn note(self) -> Option<&'static str> {
        match self {
            Self::Backup(..) => Some("Using the last good backup. Repair keeps the damaged file."),
            Self::Damaged(_) => {
                Some("File damaged. Reset keeps the damaged file and uses defaults.")
            }
            Self::BackupBlocked => Some("Loaded the layout. Its backup cannot be verified. Preserve the backup separately before reloading."),
            Self::Blocked => Some("Unreadable or newer format. Left untouched."),
            _ => None,
        }
    }
}

pub(super) trait Preference: Default + Serialize + DeserializeOwned {
    const LIMIT: usize;
    fn validate(&self) -> Result<()>;
    fn migrate(&mut self) {}
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    version: u8,
    sha256: String,
    json: String,
}

fn bytes(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() <= limit as u64 => {}
        _ => bail!("Unsafe or oversized preferences file"),
    }
    let mut b = Vec::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut b)?;
    ensure!(b.len() <= limit, "Preferences changed while reading");
    Ok(Some(b))
}

fn checksum(b: &[u8]) -> String {
    hash(b).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}

// Keep the v1 wire format readable by earlier desktops. A recognized old
// document can omit fields, but a new field must not silently disappear when
// an earlier desktop saves. This includes nested tool and window preferences.
fn wire_shape<T: Preference>(prefs: &T) -> Result<Value> {
    // Serialization omits optional defaults to keep older desktops compatible.
    // A desktop that did emit them still wrote a valid v1 document. Expand
    // only those keys on the typed shape, never on the bytes we back up.
    fn tool(value: &mut Value) {
        if let Some(v) = value.as_object_mut() {
            v.entry("tabs").or_insert_with(|| json!([]));
            v.entry("contextTabs").or_insert_with(|| json!([]));
            v.entry("leading").or_insert(Value::Bool(false));
        }
    }
    let mut shape = serde_json::to_value(prefs)?;
    if let Some(rows) = shape.get_mut("rows").and_then(Value::as_array_mut) {
        for row in rows {
            tool(&mut row["tool"]);
            let Some(v) = row.as_object_mut() else {
                bail!("Invalid saved layout")
            };
            v.entry("wideAssets").or_insert(Value::Bool(false));
            v.entry("toolAssets").or_insert(Value::Bool(false));
            v.entry("projectUnderTool").or_insert(Value::Bool(false));
            v.entry("consoleFront").or_insert(Value::Bool(false));
            v.entry("previews").or_insert_with(|| json!([null, null]));
        }
    } else if let Some(v) = shape.as_object_mut() {
        if let Some(tools) = v.get_mut("tools").and_then(Value::as_array_mut) {
            tools.iter_mut().for_each(tool);
        }
        v.entry("wideAssets").or_insert(Value::Bool(false));
        v.entry("toolAssets").or_insert(Value::Bool(false));
        v.entry("projectUnderTool").or_insert(Value::Bool(false));
        v.entry("consoleFront").or_insert_with(|| json!([false, false, false]));
        v.entry("previews")
            .or_insert_with(|| json!([[null, null], [null, null], [null, null]]));
    }
    Ok(shape)
}

fn known_keys(value: &Value, shape: &Value) -> bool {
    match (value, shape) {
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .all(|(k, x)| b.get(k).is_some_and(|y| known_keys(x, y))),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| known_keys(x, y))
        }
        // Serde also accepts positional structs. Never infer a tab order
        // or field ownership from such an undocumented legacy encoding.
        (_, Value::Object(_)) => false,
        _ => true,
    }
}

fn decode<T: Preference>(b: &[u8]) -> Result<Option<T>> {
    let Ok(doc) = serde_json::from_slice::<Value>(b) else {
        return Ok(None);
    };
    ensure!(
        doc.get("version").and_then(Value::as_u64) == Some(1),
        "Unsupported preferences version"
    );
    if let Some(revision) = doc.get("presetRevision") {
        ensure!(
            revision.as_u64().is_some_and(|v| v <= 2),
            "Unsupported preset revision"
        );
    }
    // A well-formed but unrecognized shape may belong to a newer client.
    let mut value: T = serde_json::from_slice(b)?;
    ensure!(
        known_keys(&doc, &wire_shape(&value)?),
        "Unknown preference fields"
    );
    value.migrate();
    Ok(value.validate().is_ok().then_some(value))
}

fn backup<T: Preference>(path: &Path) -> Result<Option<(T, Hash)>> {
    let Some(data) = bytes(&path.with_extension("json.bak"), T::LIMIT * 6 + 256)? else {
        return Ok(None);
    };
    let copy: Backup = serde_json::from_slice(&data)?;
    ensure!(
        copy.version == 1
            && copy.json.len() <= T::LIMIT
            && checksum(copy.json.as_bytes()) == copy.sha256,
        "Damaged layout backup"
    );
    let value =
        decode::<T>(copy.json.as_bytes())?.ok_or_else(|| anyhow!("Invalid layout backup"))?;
    Ok(Some((value, hash(&data))))
}

#[cfg(test)]
pub(super) fn read_verified_backup<T: Preference>(path: &Path) -> Result<Option<T>> {
    Ok(backup::<T>(path)?.map(|(value, _)| value))
}

fn inspect<T: Preference>(path: &Path, raw: Option<&[u8]>) -> Result<(T, Source)> {
    if let Some(b) = raw {
        if let Some(value) = decode::<T>(b)? {
            // Keep the valid primary usable even if another process wrote a
            // newer or damaged backup. Block publication over that sidecar.
            let source = match backup::<T>(path) {
                Ok(copy) => Source::Current(hash(b), copy.map(|(_, digest)| digest)),
                Err(_) => Source::BackupBlocked,
            };
            return Ok((value, source));
        }
    }
    if let Some((value, digest)) = backup::<T>(path)? {
        return Ok((value, Source::Backup(raw.map(hash), digest)));
    }
    Ok((
        T::default(),
        raw.map_or(Source::New, |b| Source::Damaged(hash(b))),
    ))
}

pub(super) fn read<T: Preference>(path: &Path) -> Result<(T, Source)> {
    inspect(path, bytes(path, T::LIMIT)?.as_deref())
}

fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn require_source<T: Preference>(path: &Path, expected: Source) -> Result<()> {
    ensure!(
        read::<T>(path)?.1 == expected,
        "Layout or backup changed. Reload before saving."
    );
    Ok(())
}

fn publish(
    path: &Path,
    data: &[u8],
    replace: bool,
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("Missing preferences directory"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(data)?;
    #[cfg(test)]
    durability::point(path, "written");
    tmp.as_file().sync_all()?;
    #[cfg(test)]
    durability::point(path, "synced");
    // Re-read after staging, while holding the cooperative writer lock.
    check()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    #[cfg(test)]
    durability::point(path, "installed");
    sync_dir(dir)?;
    #[cfg(test)]
    durability::point(path, "durable");
    ensure!(
        bytes(path, data.len())?.as_deref() == Some(data),
        "Saved layout changed. Reload before saving."
    );
    Ok(())
}

fn rotate<T: Preference>(path: &Path, b: &[u8], expected: Source) -> Result<Hash> {
    let exists = matches!(expected, Source::Current(_, Some(_)));
    let copy = Backup {
        version: 1,
        sha256: checksum(b),
        json: std::str::from_utf8(b)?.into(),
    };
    let encoded = serde_json::to_vec(&copy)?;
    publish(&path.with_extension("json.bak"), &encoded, exists, || {
        require_source::<T>(path, expected)
    })?;
    Ok(hash(&encoded))
}

struct LayoutLock(fs::File);

impl LayoutLock {
    fn acquire(path: &Path) -> Result<Self> {
        let lock_path = path.with_extension("lock");
        if let Ok(m) = fs::symlink_metadata(&lock_path) {
            ensure!(m.is_file(), "Invalid layout lock");
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock()
            .map_err(|_| anyhow!("Another window is saving layouts"))?;
        Ok(Self(lock))
    }
}

impl Drop for LayoutLock {
    fn drop(&mut self) {
        // A concurrent fork can retain the open file description until exec.
        // End ownership explicitly on every exit, including stale saves.
        let _ = self.0.unlock();
    }
}

// Return the previous confirmed settings for layout-only Undo. A failed
// directory flush can leave the new file installed. A future stale revision
// check will then refuse to replay the change.
pub(super) fn commit<T: Preference>(
    path: &Path,
    expected: Source,
    next: &T,
    repair: bool,
) -> Result<(T, Source)> {
    next.validate()?;
    ensure!(
        !matches!(expected, Source::Blocked | Source::BackupBlocked)
            && expected.repairable() == repair,
        "Review layout recovery before saving"
    );
    let data = serde_json::to_vec_pretty(next)?;
    ensure!(
        data.len() <= T::LIMIT && decode::<T>(&data)?.is_some(),
        "Invalid layout"
    );
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("Missing preferences folder"))?;
    fs::create_dir_all(dir)?;
    let _lock = LayoutLock::acquire(path)?;
    let old = bytes(path, T::LIMIT)?;
    let (previous, current) = inspect::<T>(path, old.as_deref())?;
    ensure!(
        expected == current,
        "Layouts changed. Reload before saving."
    );
    let mut checked = current;
    let mut backup_hash = match current {
        Source::Backup(_, h) | Source::Current(_, Some(h)) => Some(h),
        _ => None,
    };
    let damaged = path.with_extension("json.damaged");
    if let Some(b) = &old {
        if repair {
            // Never discard or overwrite the user's damaged original.
            match bytes(&damaged, T::LIMIT)? {
                Some(prior) => ensure!(prior == *b, "A different damaged copy is already kept"),
                None => publish(&damaged, b, false, || require_source::<T>(path, current))?,
            }
        } else if b != &data {
            backup_hash = Some(rotate::<T>(path, b, current)?);
            checked = Source::Current(hash(b), backup_hash);
        }
    }
    if old.as_ref() != Some(&data) {
        publish(path, &data, old.is_some(), || {
            if repair && old.is_some() {
                ensure!(
                    bytes(&damaged, T::LIMIT)? == old,
                    "Damaged layout copy changed"
                );
            }
            require_source::<T>(path, checked)
        })?;
    }
    if backup_hash.is_none() {
        // First publication can be interrupted after the primary was saved.
        // An explicit unchanged save completes the missing backup without
        // replacing that primary or publishing unconfirmed settings.
        backup_hash = Some(rotate::<T>(
            path,
            &data,
            Source::Current(hash(&data), None),
        )?);
    }
    let saved = Source::Current(hash(&data), backup_hash);
    require_source::<T>(path, saved)?;
    Ok((previous, saved))
}

#[cfg(all(test, unix))]
#[test]
fn inherited_descriptor_neither_delays_reopen_nor_releases_the_next_layout_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layouts.json");
    let mut prefs = Layouts::default();
    let inherited = {
        let owner = LayoutLock::acquire(&path).unwrap();
        // try_clone shares the open file description just like a fork.
        let descriptor = owner.0.try_clone().unwrap();
        assert!(prefs.write(&path, false).is_err());
        assert!(!path.exists());
        descriptor
    };
    prefs.write(&path, false).expect("owner already released");
    let bytes = fs::read(&path).unwrap();
    let next = LayoutLock::acquire(&path).unwrap();
    drop(inherited);
    prefs.active = Mode::Playtest;
    assert!(prefs.write(&path, false).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    drop(next);
    prefs.write(&path, false).unwrap();
    assert_eq!(Layouts::load(&path), prefs);
}
