//! The last clean scene reported by the owning attached Unity Editor.
use crate::app::editor::{draft_context::scene_path, outputs::project_path};
use anyhow::Result;
use std::path::Path;
use studio_core::db::Db;

const KEY: &str = "editor:last-saved-scene:v1";

fn available(root: &Path, raw: &str) -> Option<String> {
    let path = scene_path(raw)?;
    project_path(root, Path::new(&path)).ok()?;
    Some(path)
}

pub(super) fn restore(db: &Db, root: &Path) -> Result<Option<String>> {
    Ok(db.meta_get(KEY)?.and_then(|path| available(root, &path)))
}

pub(super) fn remember(db: &Db, root: &Path, previous: Option<&str>, path: &str) -> Result<bool> {
    if previous == Some(path) {
        return Ok(false);
    }
    let Some(path) = available(root, path) else {
        return Ok(false);
    };
    db.meta_set(KEY, &path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn restores_only_the_owning_projects_existing_scene_after_reopen() -> Result<()> {
        let projects = tempfile::tempdir()?;
        let pier = projects.path().join("Pier");
        let foundry = projects.path().join("Foundry");
        let scene = "Assets/Pier.unity";
        for root in [&pier, &foundry] {
            fs::create_dir_all(root.join("Assets"))?;
            fs::write(root.join(scene), "fixture scene")?;
        }
        let database = pier.join("studio.db");
        {
            let db = Db::open(&database)?;
            assert!(remember(&db, &pier, None, scene)?);
            assert!(!remember(&db, &pier, Some(scene), scene)?);
            assert!(!remember(&db, &pier, Some(scene), "Assets/../Pier.unity")?);
            assert!(!remember(&db, &pier, Some(scene), "Assets/Missing.unity")?);
        }
        let db = Db::open(&database)?;
        assert_eq!(restore(&db, &pier)?.as_deref(), Some(scene));
        assert_eq!(restore(&Db::open(&foundry.join("studio.db"))?, &foundry)?, None);

        fs::remove_file(pier.join(scene))?;
        assert_eq!(restore(&db, &pier)?, None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(foundry.join(scene), pier.join(scene))?;
            assert_eq!(restore(&db, &pier)?, None);
        }
        Ok(())
    }
}
