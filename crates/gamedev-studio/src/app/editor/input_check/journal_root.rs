//! The Workspace receipt replay changes project twice. Reconstructing an
//! Editor rereads MAGS_EDITOR_LAB, which still points at the startup hub.
//! Only the marked two-Studio replay may carry its selected root through a
//! reset. Recheck both paths, the live owner and the offline fixture guards.
use std::path::{Path, PathBuf};

fn marked(path: &Path) -> bool {
    path.canonicalize().is_ok_and(|p| p == path)
        && [".mags-disposable", ".mags-thread-fixture"]
            .iter()
            .all(|name| {
                path.join(name)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == 0)
            })
        && path
            .join("Assets")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
        && path
            .join("Assets")
            .read_dir()
            .is_ok_and(|mut entries| entries.next().is_none())
        && [
            ".git",
            "ProjectSettings",
            ".mags-workspace.json",
            "Library/AgentBridge/heartbeat.json",
        ]
        .iter()
        .all(|p| {
            path.join(p)
                .symlink_metadata()
                .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
        })
}

fn permitted(home: &Path, startup: &Path, target: &Path, owner: Option<&Path>) -> bool {
    owner == Some(target)
        && startup == home.join("ThreadLab")
        && (target == home.join("Alpha/Pier") || target == home.join("Beta/Pier"))
        && marked(startup)
        && marked(target)
}

fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("thread-switch")
        && std::env::var("MAGS_WORKSPACE_JOURNAL").as_deref() == Ok("1")
}

pub(super) fn accepts(startup: Option<&Path>, target: &Path, owner: Option<&Path>) -> bool {
    let (Some(startup), Some(home)) = (startup, std::env::var_os("HOME")) else {
        return false;
    };
    enabled()
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
        && permitted(Path::new(&home), startup, target, owner)
}

// Keep all other disconnected drivers on their original startup root.
pub(in crate::app::editor) fn restore(
    next: &mut Option<PathBuf>,
    selected: Option<&Path>,
    owner: Option<&Path>,
) -> bool {
    if next.as_deref() == selected || !enabled() {
        return true;
    }
    retain(next, selected, |startup, target| {
        accepts(startup, target, owner)
    })
}

fn retain(
    startup: &mut Option<PathBuf>,
    selected: Option<&Path>,
    check: impl FnOnce(Option<&Path>, &Path) -> bool,
) -> bool {
    let Some(root) = selected.filter(|target| check(startup.as_deref(), target)) else {
        return false;
    };
    *startup = Some(root.to_owned());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let hub = home.join("ThreadLab");
        let a = home.join("Alpha/Pier");
        let b = home.join("Beta/Pier");
        for root in [&hub, &a, &b] {
            fs::create_dir_all(root.join("Assets")).unwrap();
            for m in [".mags-disposable", ".mags-thread-fixture"] {
                fs::write(root.join(m), []).unwrap();
            }
        }
        (temp, home, hub, a, b)
    }

    #[test]
    fn same_leaf_and_a_prior_live_studio_never_authorize_the_next_binding() {
        let (_temp, home, hub, a, b) = fixture();
        for (to, from) in [(&a, &hub), (&b, &a), (&a, &b)] {
            let mut reset = Some(hub.clone());
            for owner in [None, Some(from.as_path()), Some(to.as_path())] {
                let accepted = retain(&mut reset, Some(to), |start, target| {
                    permitted(&home, start.unwrap(), target, owner)
                });
                assert_eq!(accepted, owner == Some(to.as_path()));
                assert_eq!(reset.as_ref(), Some(if accepted { to } else { &hub }));
            }
        }
        assert!(!permitted(&home, &b, &a, Some(&a)));
        assert!(!permitted(&home, &hub, &hub, Some(&hub)));
    }

    #[test]
    fn recheck_markers_and_refuse_unexpected_project_contents() {
        let (_temp, home, hub, a, _b) = fixture();
        for root in [&hub, &a] {
            let m = root.join(".mags-thread-fixture");
            fs::write(&m, b"changed").unwrap();
            assert!(!permitted(&home, &hub, &a, Some(&a)));
            fs::remove_file(&m).unwrap();
            assert!(!permitted(&home, &hub, &a, Some(&a)));
            fs::write(&m, []).unwrap();
            for name in [
                "Assets/real.txt",
                ".git",
                "ProjectSettings",
                ".mags-workspace.json",
                "Library/AgentBridge/heartbeat.json",
            ] {
                let file = root.join(name);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, []).unwrap();
                assert!(!permitted(&home, &hub, &a, Some(&a)));
                fs::remove_file(file).unwrap();
            }
        }
        assert!(permitted(&home, &hub, &a, Some(&a)));
    }

    #[cfg(unix)]
    #[test]
    fn reject_dangling_project_links_and_redirected_siblings() {
        use std::os::unix::fs::symlink;
        let (_temp, home, hub, a, b) = fixture();
        symlink("missing", a.join("ProjectSettings")).unwrap();
        assert!(!permitted(&home, &hub, &a, Some(&a)));
        fs::remove_file(a.join("ProjectSettings")).unwrap();
        fs::rename(&a, home.join("retired")).unwrap();
        symlink(b, &a).unwrap();
        assert!(!permitted(&home, &hub, &a, Some(&a)));
    }
}
