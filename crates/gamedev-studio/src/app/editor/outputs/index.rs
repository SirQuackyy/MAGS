//! Bounded, read-only discovery shared by Project and Review. Keep work off
//! the UI thread. A cancelled job must never produce a publishable index.
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub(super) struct Budget {
    pub(super) files: usize,
    pub(super) entries: usize,
}

pub(super) const PROJECT: Budget = Budget {
    files: 32_000,
    entries: 100_000,
};
pub(super) const REVIEW: Budget = Budget {
    files: 1_200,
    entries: 16_000,
};
const MAX_COMPONENTS: usize = 64;

pub(super) struct Index {
    pub(super) paths: Vec<(&'static str, PathBuf)>,
    pub(super) partial: bool,
}

pub(super) fn scan(
    root: &Path,
    folders: &[(&str, &'static str)],
    budget: Budget,
    active: impl Fn() -> bool,
) -> Option<Index> {
    let mut paths = Vec::new();
    let mut partial = false;
    let mut remaining = budget.entries;
    'sources: for &(dir, source) in folders {
        let mut queue = VecDeque::from([PathBuf::from(dir)]);
        while let Some(folder) = queue.pop_front() {
            if !active() {
                return None;
            }
            if folder.components().count() > MAX_COMPONENTS {
                partial = true;
                continue;
            }
            let path = root.join(&folder);
            match path.canonicalize() {
                Ok(real) if real == path => {}
                // A project need not have a staging, design or screenshot directory.
                Err(e) if e.kind() == ErrorKind::NotFound && folder == Path::new(dir) => continue,
                _ => {
                    partial = true;
                    continue;
                }
            }
            let Ok(entries) = std::fs::read_dir(path) else {
                partial = true;
                continue;
            };
            for entry in entries {
                if !active() {
                    return None;
                }
                if remaining == 0 {
                    partial = true;
                    break 'sources;
                }
                remaining -= 1;
                let Ok(entry) = entry else {
                    partial = true;
                    continue;
                };
                let name = entry.file_name();
                if name.to_string_lossy().starts_with('.') {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    partial = true;
                    continue;
                };
                if kind.is_symlink() {
                    continue;
                }
                let rel = folder.join(name);
                if kind.is_dir() {
                    queue.push_back(rel);
                } else if kind.is_file() && !rel.extension().is_some_and(|e| e == "meta") {
                    if paths.len() == budget.files {
                        partial = true;
                        break 'sources;
                    }
                    paths.push((source, rel));
                }
            }
        }
    }
    if !active() {
        return None;
    }
    paths.sort_unstable_by(|(a, x), (b, y)| (*a == "Project", x).cmp(&(*b == "Project", y)));
    active().then_some(Index { paths, partial })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const ASSETS: &[(&str, &str)] = &[("Assets", "Project")];

    #[test]
    fn deep_assets_are_discoverable_and_excess_depth_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut folder = PathBuf::from("Assets");
        for _ in 1..MAX_COMPONENTS {
            folder.push("d");
        }
        fs::create_dir_all(root.join(&folder)).unwrap();
        fs::write(root.join(&folder).join("a.glb"), []).unwrap();
        let list = scan(&root, ASSETS, PROJECT, || true).unwrap();
        assert_eq!(list.paths, [("Project", folder.join("a.glb"))]);
        assert!(!list.partial);
        fs::create_dir(root.join(&folder).join("d")).unwrap();
        let shorter = scan(&root, ASSETS, PROJECT, || true).unwrap();
        assert!(shorter.partial);
        assert_eq!(shorter.paths, list.paths);
    }

    #[test]
    fn exact_file_budget_excludes_sidecars_and_visit_budget_counts_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        for f in ["z.png", "a.png", "a.png.meta", ".hidden"] {
            fs::write(root.join("Assets").join(f), []).unwrap();
        }
        let run = |files, entries| scan(&root, ASSETS, Budget { files, entries }, || true).unwrap();
        let all = run(2, 4);
        assert_eq!(all.paths.len(), 2);
        assert_eq!(all.paths[0].1, Path::new("Assets/a.png"));
        assert!(!all.partial);
        assert!(run(2, 3).partial);
        let small = run(1, 4);
        assert!(small.partial);
        assert_eq!(small.paths.len(), 1);
    }

    #[test]
    fn switching_projects_cancels_even_a_single_wide_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        for f in 0..10 {
            fs::write(root.join("Assets").join(format!("{f}.png")), []).unwrap();
        }
        let ticks = std::cell::Cell::new(0);
        let result = scan(&root, ASSETS, PROJECT, || {
            ticks.set(ticks.get() + 1);
            ticks.get() < 4
        });
        assert!(result.is_none());
        assert_eq!(ticks.get(), 4);
    }
}
