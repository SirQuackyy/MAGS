//! The desktop reviews one script at a time using the project-wide ID allocator.
use super::*;
use anyhow::ensure;
use std::{fs, io::Write};

#[derive(Debug, PartialEq, Eq)]
pub struct Line {
    pub line: usize,
    pub text: String,
    pub tag: String,
    pub above: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Script {
    pub path: String,
    pub lines: Vec<Line>,
    before: String,
    after: String,
}

#[derive(Debug, Default)]
pub struct Review {
    pub scripts: Vec<Script>,
    pub manual: Vec<(String, usize, String)>,
}

pub fn plan(root: &Path) -> Review {
    let (mut sources, edit) = missing_id_edit(root);
    let mut by_file = BTreeMap::<String, Vec<lines::IdInsertion>>::new();
    for line in edit.inserted {
        by_file.entry(line.file.clone()).or_default().push(line);
    }

    let mut scripts = Vec::new();
    for (path, after) in edit.files {
        let Some(before) = sources.remove(&path) else {
            continue;
        };
        if crate::gitops::inspection::lfs_pointer(before.as_bytes()).is_some() {
            continue;
        }
        let raw: Vec<_> = before.lines().collect();
        let lines = by_file
            .remove(&path)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| {
                Some(Line {
                    line: item.line,
                    text: raw.get(item.line.checked_sub(1)?)?.to_string(),
                    tag: format!("#id:{}", item.id),
                    above: item.mode == "lineAbove",
                })
            })
            .collect();
        scripts.push(Script {
            path,
            lines,
            before,
            after,
        });
    }
    Review {
        scripts,
        manual: edit.manual,
    }
}

pub fn apply(root: &Path, shown: &Script) -> Result<usize> {
    let current = plan(root);
    ensure!(
        current.scripts.iter().any(|script| script == shown),
        "The script or its proposed IDs changed. Review the script again."
    );
    let (path, normalized) = crate::guard::resolve_in_root(root, &shown.path)?;
    ensure!(
        normalized == shown.path
            && normalized.starts_with("Assets/")
            && path.symlink_metadata()?.is_file()
            && crate::guard::normalize_canonical_path(path.canonicalize()?) == path,
        "The reviewed script is no longer a regular Project file"
    );
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing script folder")?)?;
    temp.as_file()
        .set_permissions(path.metadata()?.permissions())?;
    temp.write_all(shown.after.as_bytes())?;
    temp.as_file().sync_all()?;
    // Validate again after preparing the atomic replacement.
    ensure!(
        path.symlink_metadata()?.is_file()
            && crate::guard::normalize_canonical_path(path.canonicalize()?) == path
            && fs::read_to_string(&path)? == shown.before,
        "The script changed. Review it again."
    );
    temp.persist(&path).map_err(|error| error.error)?;
    Ok(shown.lines.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_only_the_selected_script_and_refuses_stale_or_claimed_ids() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("Assets")).unwrap();
        let first = root.join("Assets/First.ink");
        let second = root.join("Assets/Second.ink");
        let source = "Hello. #speaker:Ann\r\n-> END\r\n";
        fs::write(&first, source).unwrap();
        fs::write(&second, "Watch that lantern.\n-> END\n").unwrap();
        let review = plan(root);
        let shown = &review.scripts[0];
        assert_eq!(shown.path, "Assets/First.ink");
        assert_eq!(shown.lines[0].text, "Hello. #speaker:Ann");
        assert_eq!(fs::read_to_string(&first).unwrap(), source);
        let tag = &shown.lines[0].tag;
        fs::write(&second, format!("Claimed line {tag}\n-> END\n")).unwrap();
        assert!(apply(root, shown).is_err());
        fs::write(&second, "Watch that lantern.\n-> END\n").unwrap();
        fs::write(&first, "Howdy. #speaker:Ann\r\n-> END\r\n").unwrap();
        assert!(apply(root, shown).is_err());
        fs::write(&first, source).unwrap();
        assert_eq!(apply(root, shown).unwrap(), 1);
        assert_eq!(
            fs::read_to_string(&first).unwrap(),
            format!("Hello. #speaker:Ann {tag}\r\n-> END\r\n")
        );
        assert_eq!(
            fs::read_to_string(&second).unwrap(),
            "Watch that lantern.\n-> END\n"
        );
        assert!(apply(root, shown).is_err());
    }
}
