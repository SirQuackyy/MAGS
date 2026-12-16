//! Read-only evidence for a local preview. Text matches are candidates. Only
//! the attached Editor can report Unity's imported dependencies.
use super::{guid_refs, TEXT_ASSET_EXT};
use anyhow::{ensure, Result};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Default)]
pub struct Matches {
    pub files: Vec<PathBuf>,
    pub checked: usize,
    pub count: usize,
    pub skipped: usize,
    pub limited: bool,
}

pub fn scan(root: &Path, guid: &str, cancel: impl Fn() -> bool) -> Result<Matches> {
    scan_with_limit(root, guid, cancel, 96 * 1024 * 1024, 100_000)
}

fn scan_with_limit(
    root: &Path,
    guid: &str,
    cancel: impl Fn() -> bool,
    mut remaining: u64,
    mut entries: usize,
) -> Result<Matches> {
    ensure!(
        guid.len() == 32
            && guid.bytes().all(|b| b.is_ascii_hexdigit())
            && !guid.starts_with("0000000000000000"),
        "Missing project GUID"
    );
    let root = root.canonicalize()?;
    let assets = root.join("Assets");
    ensure!(
        assets.symlink_metadata()?.is_dir() && assets.canonicalize()? == assets,
        "Invalid Assets folder"
    );
    let mut dirs = vec![assets];
    let mut report = Matches::default();
    let mut buf = Vec::new();
    'scan: while let Some(dir) = dirs.pop() {
        ensure!(!cancel(), "Usage scan cancelled");
        if !dir.canonicalize().is_ok_and(|p| p == dir) {
            report.skipped += 1;
            continue;
        }
        let Ok(children) = fs::read_dir(&dir) else {
            report.skipped += 1;
            continue;
        };
        for child in children {
            if entries == 0 || remaining == 0 {
                report.limited = true;
                break 'scan;
            }
            entries -= 1;
            if entries % 64 == 0 {
                ensure!(!cancel(), "Usage scan cancelled");
            }
            let Ok(child) = child else {
                report.skipped += 1;
                continue;
            };
            let path = child.path();
            let Ok(ty) = child.file_type() else {
                report.skipped += 1;
                continue;
            };
            if ty.is_symlink() {
                report.skipped += 1;
                continue;
            }
            if child.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if ty.is_dir() {
                if path.components().count() - root.components().count() < 64 {
                    dirs.push(path)
                } else {
                    report.limited = true
                }
                continue;
            }
            if !ty.is_file()
                || !path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| TEXT_ASSET_EXT.iter().any(|x| e.eq_ignore_ascii_case(x)))
            {
                continue;
            }
            if !path.canonicalize().is_ok_and(|p| p == path) {
                report.skipped += 1;
                continue;
            }
            let Ok(file) = fs::File::open(&path) else {
                report.skipped += 1;
                continue;
            };
            let max = remaining.min(8 * 1024 * 1024);
            if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= max) {
                report.skipped += 1;
                continue;
            }
            buf.clear();
            let read = file.take(max + 1).read_to_end(&mut buf);
            remaining = remaining.saturating_sub(buf.len() as u64);
            if read.is_err()
                || buf.len() as u64 > max
                || buf.contains(&0)
                || crate::gitops::inspection::lfs_pointer(&buf).is_some()
            {
                report.skipped += 1;
                continue;
            }
            let Ok(text) = std::str::from_utf8(&buf) else {
                report.skipped += 1;
                continue;
            };
            report.checked += 1;
            if guid_refs(text).any(|id| id.eq_ignore_ascii_case(guid)) {
                report.count += 1;
                if report.files.len() < 128 {
                    report.files.push(path.strip_prefix(&root)?.to_owned())
                }
            }
        }
    }
    report.files.sort();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "ad20ce801b13270ad8a2bec417b95fc3";
    #[test]
    fn candidates_deduplicate_and_exclude_binary_pointers_and_own_meta() {
        let temp = tempfile::tempdir().unwrap();
        let assets = temp.path().join("Assets");
        fs::create_dir_all(assets.join("UI")).unwrap();
        let data = format!("project://database/Assets/Lamp.png?guid={ID}");
        fs::write(assets.join("UI/Lamp.uxml"), format!("{data} {data}")).unwrap();
        fs::write(assets.join("Lamp.png.meta"), format!("guid: {ID}")).unwrap();
        fs::write(assets.join("UI/Other.uxml"), format!("{data}a")).unwrap();
        fs::write(assets.join("binary.asset"), format!("\0{data}")).unwrap();
        fs::write(
            assets.join("pointer.asset"),
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 100\n",
                "a".repeat(64)
            ),
        )
        .unwrap();
        let m = scan(temp.path(), ID, || false).unwrap();
        assert_eq!(m.files, vec![PathBuf::from("Assets/UI/Lamp.uxml")]);
        assert_eq!((m.count, m.checked, m.skipped, m.limited), (1, 2, 2, false));
        assert!(scan(temp.path(), ID, || true).is_err());
        assert!(scan(temp.path(), "bad", || false).is_err());
        assert!(
            scan_with_limit(temp.path(), ID, || false, 100, 1)
                .unwrap()
                .limited
        );
        assert!(
            scan_with_limit(temp.path(), ID, || false, 4, 100)
                .unwrap()
                .skipped
                >= 4
        );
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_linked_assets() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("Assets")).unwrap();
        fs::write(temp.path().join("Outside.uxml"), format!("guid={ID}")).unwrap();
        std::os::unix::fs::symlink(temp.path(), temp.path().join("Assets/Loop")).unwrap();
        std::os::unix::fs::symlink(
            temp.path().join("Outside.uxml"),
            temp.path().join("Assets/Linked.uxml"),
        )
        .unwrap();
        let report = scan(temp.path(), ID, || false).unwrap();
        assert_eq!((report.count, report.skipped), (0, 2));
    }
}
