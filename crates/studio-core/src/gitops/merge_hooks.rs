//! A reviewed merge uses a precomputed tree and an atomic ref update. It
//! cannot reproduce Git's hook inputs safely by running the scripts itself.
use super::*;

/// Keep this message free of local paths. Companion maps it to the stable
/// "hooks" restriction instead of transmitting Git configuration.
pub(crate) const REQUIRED: &str = "This project has Git approval hooks. Merge the reviewed revision with your usual local Git workflow so those checks can run. MAGS left the project unchanged.";

pub(crate) fn check(root: &Path) -> Result<()> {
    // Ask Git for its effective location. This accounts for core.hooksPath,
    // per-worktree overrides, relative paths and shared worktree metadata.
    let raw = git(root, &["rev-parse", "--git-path", "hooks"])?;
    let path = raw.strip_suffix('\n').unwrap_or(&raw);
    anyhow::ensure!(
        !path.is_empty() && !path.contains(['\r', '\n', '\0', '\u{fffd}']),
        "Cannot identify the Git hooks directory. Check the project configuration before merging."
    );
    // Git documents /dev/null as explicitly disabling all hooks. Looking for
    // entries under it instead would fail with ENOTDIR on Unix.
    if path == "/dev/null" {
        return Ok(());
    }
    let dir = root.join(path);
    // Only checks that can block creation/publication of a merge. A post-merge
    // notification or a Git LFS post-checkout hook is not an approval check.
    for name in [
        "pre-merge-commit",
        "prepare-commit-msg",
        "commit-msg",
        "reference-transaction",
    ] {
        // A hook may be a script, a symlink or a platform-specific wrapper.
        // Never follow it or silently interpret inspection failures as absence.
        match std::fs::symlink_metadata(dir.join(name)) {
            Ok(_) => bail!(REQUIRED),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => bail!("Cannot inspect Git approval hooks. Check their location and permissions before merging."),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honors_custom_paths_and_explicit_opt_out_without_reading_scripts() -> Result<()> {
        let tmp = crate::worktree::tests::init_repo();
        let root = tmp.path();
        let dir = root.join("Library/hooks with spaces");
        std::fs::create_dir_all(&dir)?;
        let path = dir.to_str().unwrap();
        git(root, &["config", "core.hooksPath", path])?;
        for file in ["commit-msg.sample", "pre-push", "post-checkout"] {
            std::fs::write(dir.join(file), b"")?;
        }
        check(root)?;
        std::fs::write(dir.join("commit-msg"), b"")?;
        assert_eq!(check(root).unwrap_err().to_string(), REQUIRED);
        git(root, &["config", "core.hooksPath", "/dev/null"])?;
        check(root)?;
        #[cfg(unix)]
        {
            git(root, &["config", "core.hooksPath", path])?;
            std::fs::remove_file(dir.join("commit-msg"))?;
            std::os::unix::fs::symlink("absent", dir.join("pre-merge-commit"))?;
            assert_eq!(check(root).unwrap_err().to_string(), REQUIRED);
            git(
                root,
                &[
                    "config",
                    "core.hooksPath",
                    "Library/hooks with spaces/pre-push",
                ],
            )?;
            assert!(check(root)
                .unwrap_err()
                .to_string()
                .contains("Cannot inspect"));
        }
        Ok(())
    }
}
