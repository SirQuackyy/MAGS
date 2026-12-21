//! Resolve an existing player without creating, switching or repairing a checkout.
//! A build event carries a path, not permission to run it in another project.
use super::{BuildTarget, Studio};
use crate::worktree::{integration_branch, WORKTREES_DIR};
use anyhow::{ensure, Context, Result};
use std::path::{Component, Path, PathBuf};

pub(super) fn checkout(root: &Path, relative: &Path) -> Result<PathBuf> {
    let Ok(tail) = relative.strip_prefix(WORKTREES_DIR) else {
        return Ok(root.to_owned());
    };
    let name = tail
        .iter()
        .next()
        .and_then(|p| p.to_str())
        .context("Missing build checkout")?;
    let idea = name
        .strip_prefix("integration-")
        .filter(|v| !v.is_empty())
        .context("Only a checked-out integration can supply an idea build")?;
    let path = root.join(WORKTREES_DIR).join(name);
    let repo = git2::Repository::open(root)?;
    let registration = repo.find_worktree(name)?;
    registration.validate()?;
    let linked = git2::Repository::open(&path)?;
    let head = linked.head()?;
    let common = repo.commondir().canonicalize()?;
    let branch = format!("refs/heads/{}", integration_branch(idea));
    ensure!(
        registration.path().canonicalize()? == path.canonicalize()?
            && linked.is_worktree()
            && linked
                .workdir()
                .context("Missing build checkout")?
                .canonicalize()?
                == path.canonicalize()?
            && linked.commondir().canonicalize()? == common
            && linked.path().canonicalize()? == common.join("worktrees").join(name)
            && head.is_branch()
            && head.name()? == branch
            && head.target().is_some()
            && head.target() == repo.find_reference(&branch)?.target(),
        "The integration checkout changed. Check the build before running it."
    );
    Ok(path)
}

impl Studio {
    /// Return the exact validated destination. A missing WebGL index or an
    /// invalid checkout is an error and must never fall through to player launch.
    pub fn checked_run_output(&self, output: &Path) -> Result<(BuildTarget, PathBuf)> {
        let root = &self.paths.root;
        let relative = output
            .strip_prefix(root)
            .context("The last build belongs to a different project")?;
        ensure!(
            !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_))),
            "Invalid build destination"
        );
        let canonical = root.canonicalize()?.join(relative);
        ensure!(
            output.canonicalize().ok().as_ref() == Some(&canonical),
            "The build moved or is linked. Check the output folder."
        );
        let project = checkout(root, relative)?;
        let builds = self.build_root(&project);
        let name = root.file_name().and_then(|n| n.to_str()).unwrap_or("Game");
        let bundle = output.extension().is_some_and(|e| e == "aab");
        let target = BuildTarget::ALL
            .into_iter()
            .find(|t| t.output_path(&builds, name, bundle) == output);
        // The older build_player entry point uses the configured folder
        // directly and never writes a per-target build-out key.
        let (legacy_id, legacy_file) = crate::unity_meta::host_build_target(name);
        let legacy = project
            .join(self.config().unity.build_output_dir)
            .join(legacy_file)
            == output;
        let target = if legacy {
            BuildTarget::parse(legacy_id)
        } else {
            target
        }
        .context("The last build does not match this project's output settings")?;
        if !legacy {
            let recorded = self.db.meta_get(&format!("build-out:{}", target.id()))?;
            ensure!(
                recorded.as_deref().map(Path::new) == Some(output),
                "This build result was replaced or could not be confirmed. Check the latest build."
            );
        }
        match target {
            BuildTarget::Webgl => {
                let index = canonical.join("index.html");
                ensure!(
                    index
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() > 0)
                        && index.canonicalize()? == index,
                    "Missing or linked WebGL index. Check the build."
                );
            }
            BuildTarget::Ios => ensure!(
                canonical.join("Unity-iPhone.xcodeproj").is_dir(),
                "Missing Xcode project"
            ),
            BuildTarget::Macos => ensure!(canonical.is_dir(), "Missing macOS player"),
            _ => ensure!(canonical.is_file(), "Missing player"),
        }
        Ok((target, canonical))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StudioConfig;
    use std::fs;
    use std::sync::Arc;

    async fn fixture() -> Result<(tempfile::TempDir, Arc<Studio>, crate::events::EventRx)> {
        let repo = crate::worktree::tests::init_repo();
        let (tx, rx) = crate::events::channel();
        let studio = Studio::open(repo.path(), StudioConfig::default(), tx).await?;
        Ok((repo, studio, rx))
    }

    fn record_webgl(s: &Studio, folder: &Path, text: &str) -> Result<()> {
        fs::create_dir_all(folder)?;
        fs::write(folder.join("index.html"), text)?;
        s.db.meta_set("build-out:webgl", folder.to_str().unwrap())?;
        Ok(())
    }

    #[tokio::test]
    async fn run_last_build_selects_the_exact_registered_integration_instead_of_main() -> Result<()>
    {
        let (_repo, s, _rx) = fixture().await?;
        let main = s.webgl_build_dir();
        record_webgl(&s, &main, "main")?;
        assert_eq!(
            s.checked_run_output(&main)?,
            (BuildTarget::Webgl, main.canonicalize()?)
        );
        let wt = s.worktrees.ensure_integration("idea-0042-port")?;
        let built = BuildTarget::Webgl.folder(&s.build_root(&wt.path));
        record_webgl(&s, &built, "integration")?;
        let (target, directory) = s.checked_run_output(&built)?;
        assert_eq!(target, BuildTarget::Webgl);
        assert_eq!(directory, built.canonicalize()?);
        assert_eq!(
            fs::read_to_string(directory.join("index.html"))?,
            "integration"
        );
        assert!(
            s.checked_run_output(&main).is_err(),
            "the older result is stale"
        );

        let linked = git2::Repository::open(&wt.path)?;
        let head = linked.head()?.peel_to_commit()?.id();
        linked.set_head_detached(head)?;
        assert!(s.checked_run_output(&built).is_err());
        assert!(linked.head_detached()?, "Run may not repair a checkout");
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn run_last_build_refuses_foreign_missing_relocated_or_unregistered_webgl() -> Result<()>
    {
        let (_repo, s, _rx) = fixture().await?;
        let other = tempfile::tempdir()?;
        let orphan = s.paths.root.join("worktrees/integration-fake/Builds/WebGL");
        let main = s.webgl_build_dir();
        for dir in [
            other.path().join("Builds/WebGL"),
            orphan,
            s.paths.root.join("Assets/WebGL"),
        ] {
            record_webgl(&s, &dir, "wrong project")?;
            assert!(s.checked_run_output(&dir).is_err());
        }
        assert!(!s
            .paths
            .root
            .join("worktrees/integration-fake/.git")
            .exists());

        record_webgl(&s, &main, "good")?;
        fs::remove_file(main.join("index.html"))?;
        assert!(s.checked_run_output(&main).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                other.path().join("Builds/WebGL/index.html"),
                main.join("index.html"),
            )?;
            assert!(s.checked_run_output(&main).is_err());
            fs::remove_file(main.join("index.html"))?;
            fs::remove_dir(&main)?;
            std::os::unix::fs::symlink(other.path().join("Builds/WebGL"), &main)?;
            assert!(s.checked_run_output(&main).is_err());
            fs::remove_file(&main)?;
        }
        record_webgl(&s, &main, "good")?;
        let mut config = s.config();
        config.unity.build_output_dir = "New Output".into();
        s.set_config(config);
        assert!(s.checked_run_output(&main).is_err());
        let fresh = s.webgl_build_dir();
        record_webgl(&s, &fresh, "new")?;
        assert_eq!(s.checked_run_output(&fresh)?.1, fresh.canonicalize()?);
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn run_last_build_preserves_desktop_mobile_and_legacy_player_layouts() -> Result<()> {
        let (_repo, s, _rx) = fixture().await?;
        let root = &s.paths.root;
        let name = root.file_name().unwrap().to_str().unwrap();
        for target in BuildTarget::ALL
            .into_iter()
            .filter(|t| *t != BuildTarget::Webgl)
        {
            let path = target.output_path(&s.build_root(root), name, true);
            fs::create_dir_all(path.parent().unwrap())?;
            match target {
                BuildTarget::Ios => fs::create_dir_all(path.join("Unity-iPhone.xcodeproj"))?,
                BuildTarget::Macos => fs::create_dir_all(&path)?,
                _ => fs::write(&path, b"local placeholder, never executed")?,
            }
            s.db.meta_set(
                &format!("build-out:{}", target.id()),
                path.to_str().unwrap(),
            )?;
            assert_eq!(s.checked_run_output(&path)?, (target, path.canonicalize()?));
        }
        let mut cfg = s.config();
        cfg.unity.build_output_dir = "Legacy".into();
        s.set_config(cfg);
        let (target, file) = crate::unity_meta::host_build_target(name);
        let path = root.join("Legacy").join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        if target == "macos" {
            fs::create_dir(&path)?;
        } else {
            fs::write(&path, b"fixture")?;
        }
        assert_eq!(s.checked_run_output(&path)?.0.id(), target);
        s.shutdown().await;
        Ok(())
    }
}
