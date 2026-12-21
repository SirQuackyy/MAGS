//! Read-only snapshot for a human import decision. The current version lives
//! in the role worktree, which can differ from the main project or HEAD.
use super::*;
use std::collections::BTreeMap;
use std::io::Read;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPlan {
    pub files: Vec<ImportChange>,
    pub recovery: Option<Recovery>,
    // Read-only resources referenced by the Current model and absent from the submission.
    current_model_links: BTreeMap<String, IncludedFile>,
    pub(super) current_model_importers: BTreeMap<String, IncludedFile>,
    id: i64,
    revision: i64,
    worktree: PathBuf,
    staged: String,
    pub(super) base: Option<super::import::Target>,
    // These importers stay in place and are never staged by the importer.
    // Presence and content both belong to the reviewed destination.
    pub(super) retained_metadata: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportChange {
    pub destination: String,
    pub current: Option<IncludedFile>,
    pub proposed: IncludedFile,
}

/// Per-asset importer disposition in a reviewed role worktree. This describes
/// the file operation, not any settings Unity might normalize on refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImporterPlan<'a> {
    Generate,
    Retain(&'a str),
    Included(&'a ImportChange),
}

impl ImportPlan {
    /// Match by complete destination. Similar names and list order cannot bind
    /// a texture to another asset's importer. Never look up files while drawing.
    pub fn importer_for(&self, index: usize) -> Option<ImporterPlan<'_>> {
        let target = &self.files.get(index)?.destination;
        if target.ends_with(".meta") {
            return None;
        }
        let name = format!("{target}.meta");
        let mut included = self.files.iter().filter(|row| row.destination == name);
        match (included.next(), self.retained_metadata.get(&name)) {
            (Some(change), None) if included.next().is_none() => {
                Some(ImporterPlan::Included(change))
            }
            (None, Some(digest)) => Some(ImporterPlan::Retain(digest)),
            (None, None) => Some(ImporterPlan::Generate),
            _ => None,
        }
    }

    pub fn current_model_links(&self) -> &BTreeMap<String, IncludedFile> {
        &self.current_model_links
    }

    pub fn base(&self) -> Option<(&str, &str)> {
        self.base
            .as_ref()
            .map(|v| (v.branch.as_str(), v.head.as_str()))
    }
}

impl ImportChange {
    pub fn action(&self) -> &'static str {
        match &self.current {
            None => "Add",
            Some(c) if c == &self.proposed => "Identical",
            Some(_) => "Replace",
        }
    }

    pub(super) fn importer(&self, files: &[ImportChange]) -> Option<String> {
        if self.destination.ends_with(".meta") {
            return None;
        }
        let path = format!("{}.meta", self.destination);
        // Explicitly reviewed sidecars already have their own ImportChange.
        (!files.iter().any(|file| file.destination == path)).then_some(path)
    }
}

fn current_path(root: &Path, relative: &str) -> Result<Option<(PathBuf, u64)>> {
    let (dest, normalized) = resolve_in_root(root, relative)?;
    anyhow::ensure!(
        normalized == relative && relative.starts_with("Assets/"),
        "Invalid import path"
    );
    let mut path = crate::guard::dunce_canonical(root);
    for part in Path::new(relative).components() {
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => bail!("Linked import destination"),
            Ok(meta) if path == dest && meta.is_file() => {
                return Ok(Some((path, meta.len())));
            }
            Ok(meta) if meta.is_dir() && path != dest => {}
            Ok(_) => bail!("Invalid import destination"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    bail!("Invalid import target")
}

fn current_file(root: &Path, relative: &str, name: &str) -> Result<Option<IncludedFile>> {
    let Some((path, bytes)) = current_path(root, relative)? else { return Ok(None) };
    Ok(Some(IncludedFile {
        name: name.to_owned(),
        bytes,
        sha256: sha256_file(&path)?,
    }))
}

fn bounded_current_file(
    root: &Path,
    destination: &str,
    name: &str,
    remaining: &mut u64,
) -> Result<Option<IncludedFile>> {
    let Some((path, bytes)) = current_path(root, destination)? else {
        return Ok(None);
    };
    *remaining = remaining.checked_sub(bytes).context("Current model resources exceed 128 MiB")?;
    let mut input = std::fs::File::open(path)?.take(bytes + 1);
    let mut digest = sha2::Sha256::new();
    let mut buf = [0; 65536];
    let mut read = 0u64;
    loop {
        let count = input.read(&mut buf)?;
        if count == 0 {
            break;
        }
        read += count as u64;
        digest.update(&buf[..count]);
    }
    anyhow::ensure!(read == bytes, "Current resource changed");
    let sha256 = digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(Some(IncludedFile { name: name.to_owned(), bytes, sha256 }))
}

/// Capture the old model's dependencies for inspection. Comparison requires
/// exact bytes, including existing importer settings, until the user decides.
#[derive(Default)]
struct CurrentModelResources {
    links: BTreeMap<String, IncludedFile>,
    importers: BTreeMap<String, IncludedFile>,
}

fn current_model_links(
    root: &Path,
    primary: &ImportChange,
    files: &[ImportChange],
) -> Result<CurrentModelResources> {
    let mut resources = CurrentModelResources::default();
    let Some(current) = &primary.current else { return Ok(resources) };
    let mut remaining = (128_u64 * 1024 * 1024).checked_sub(current.bytes)
        .context("Current model is too large")?;
    let (model, length) = current_path(root, &primary.destination)?.context("Current model missing")?;
    anyhow::ensure!(length == current.bytes, "Current model changed");
    let names = resources::submission_siblings(&model)?;
    let folder = primary.destination.rsplit_once('/').context("Invalid destination")?.0;
    for name in names {
        let destination = format!("{folder}/{name}");
        if files.iter().any(|file| file.destination == destination) {
            continue;
        }
        let folded = destination.to_lowercase();
        anyhow::ensure!(
            files.iter().all(|file| file.destination.to_lowercase() != folded),
            "Ambiguous current resource name"
        );
        let link = bounded_current_file(root, &destination, &name, &mut remaining)?
            .context("Current resource missing")?;
        let meta = format!("{name}.meta");
        if let Some(importer) = bounded_current_file(root, &format!("{folder}/{meta}"), &meta, &mut remaining)? {
            resources.importers.insert(name.clone(), importer);
        }
        resources.links.insert(name, link);
    }
    Ok(resources)
}

pub fn import_plan(item: &ReviewItem) -> Result<ImportPlan> {
    anyhow::ensure!(
        item.status == ReviewStatus::Pending,
        "Review no longer pending"
    );
    let (src, normalized) = resolve_in_root(&item.worktree, &item.path)?;
    anyhow::ensure!(
        normalized == item.path && src.symlink_metadata()?.is_file(),
        "Invalid submission"
    );
    let primary = IncludedFile {
        name: src
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid asset name")?
            .to_owned(),
        sha256: item.sha256.clone(),
        bytes: src.metadata()?.len(),
    };
    let dest = destination_for(item.kind, &item.idea_id, &item.path)?;
    let folder = dest.rsplit_once('/').context("Invalid destination")?.0;
    let mut files = Vec::new();
    for proposed in std::iter::once(primary).chain(included_files(item)?) {
        let destination = format!("{folder}/{}", proposed.name);
        let current = current_file(&item.worktree, &destination, &proposed.name)?;
        files.push(ImportChange {
            destination,
            current,
            proposed,
        });
    }
    let mut retained_metadata = std::collections::BTreeMap::new();
    for path in files.iter().filter_map(|change| change.importer(&files)) {
        if let Some(file) = current_file(&item.worktree, &path, &path)? {
            retained_metadata.insert(path, file.sha256);
        }
    }
    let current_resources = if mesh_file(&item.path) && src.extension()
        .and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("gltf") || ext.eq_ignore_ascii_case("glb"))
    {
        current_model_links(&item.worktree, &files[0], &files).unwrap_or_default()
    } else {
        Default::default()
    };
    let mut plan = ImportPlan {
        files,
        current_model_links: current_resources.links,
        current_model_importers: current_resources.importers,
        retained_metadata,
        recovery: None,
        id: item.id,
        revision: item.revision.into(),
        worktree: item.worktree.canonicalize()?,
        staged: item.path.clone(),
        base: super::import::review_target(item)?,
    };
    plan.recovery = super::import::recovery::inspect(item, &plan);
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::Role;
    use std::fs;

    #[test]
    fn importer_plan_follows_each_exact_destination_without_reopening_it() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        let db = Db::open_in_memory().unwrap();
        let staged = "_Staging/pier/models/tower.glb";
        let source = root.join(staged);
        let dir = root.join("Assets/_Project/Art/Models/pier");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, b"fixture").unwrap();
        for name in [
            "tower_a.png",
            "tower_aa.png",
            "tower_aa.png.meta",
            "tower_b.png",
        ] {
            fs::write(source.with_file_name(name), name).unwrap();
        }
        let retained = dir.join("tower_a.png.meta");
        fs::write(&retained, b"opaque test bytes").unwrap();
        let id = db
            .insert_review_item(
                "pier",
                Some("tower"),
                AssetKind::Model,
                Role::Modeling3d,
                root,
                staged,
                &serde_json::json!({}),
                true,
                "",
                &[],
                &sha256_file(&source).unwrap(),
            )
            .unwrap();
        let item = db.review_item(id).unwrap().unwrap();
        let mut plan = import_plan(&item).unwrap();
        let find = |name: &str| {
            plan.files
                .iter()
                .position(|x| x.proposed.name == name)
                .unwrap()
        };
        let a = find("tower_a.png");
        let aa = find("tower_aa.png");
        let side = find("tower_aa.png.meta");
        let b = find("tower_b.png");
        let expected = sha256_file(&retained).unwrap();
        fs::write(&retained, b"updated externally").unwrap();
        assert_eq!(plan.importer_for(a), Some(ImporterPlan::Retain(&expected)));
        assert_eq!(
            plan.importer_for(aa),
            Some(ImporterPlan::Included(&plan.files[side]))
        );
        assert_eq!(plan.importer_for(b), Some(ImporterPlan::Generate));
        assert_eq!(plan.importer_for(side), None);
        assert_eq!(plan.importer_for(usize::MAX), None);
        assert!(accept_compared(&db, id, &plan).is_err());
        assert!(source.exists() && !dir.join("tower.glb").exists());
        assert_eq!(fs::read(&retained).unwrap(), b"updated externally");
        plan.files.push(plan.files[side].clone());
        assert_eq!(plan.importer_for(aa), None);
    }

    #[test]
    fn a_current_only_resource_is_read_only_and_stales_the_comparison_if_replaced() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        let db = Db::open_in_memory().unwrap();
        let staged = "_Staging/pier/models/lamp.gltf";
        let proposed = root.join(staged);
        let current = root.join("Assets/_Project/Art/Models/pier/lamp.gltf");
        let old_buffer = current.with_file_name("previous.bin");
        let new_buffer = proposed.with_file_name("updated.bin");
        for (model, buffer, name) in [
            (&current, &old_buffer, "previous.bin"),
            (&proposed, &new_buffer, "updated.bin"),
        ] {
            fs::create_dir_all(model.parent().unwrap()).unwrap();
            fs::write(buffer, [0; 36]).unwrap();
            fs::write(model, serde_json::json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": 36, "uri": name}]
            }).to_string()).unwrap();
        }
        let id = db.insert_review_item(
            "pier", Some("lamp"), AssetKind::Model, Role::Modeling3d, root, staged,
            &serde_json::json!({}), true, "", &[], &sha256_file(&proposed).unwrap(),
        ).unwrap();
        let item = db.review_item(id).unwrap().unwrap();
        let plan = import_plan(&item).unwrap();
        assert_eq!(plan.current_model_links()["previous.bin"].bytes, 36);
        assert!(plan.files.iter().all(|file| file.proposed.name != "previous.bin"));
        fs::write(&old_buffer, [1; 36]).unwrap();
        assert!(accept_compared(&db, id, &plan).is_err());
        assert!(proposed.exists() && new_buffer.exists());
        assert_eq!(db.review_item(id).unwrap().unwrap().status, ReviewStatus::Pending);
        assert_eq!(fs::read(&old_buffer).unwrap(), [1; 36]);
    }

    #[test]
    fn approval_is_bound_to_absence_and_every_existing_destination_before_any_move() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        let db = Db::open_in_memory().unwrap();
        let staged = "_Staging/pier/models/lamp.glb";
        let src = root.join(staged);
        let companion = src.with_file_name("lamp_glow.png");
        let dest = root.join("Assets/_Project/Art/Models/pier/lamp.glb");
        let texture = dest.with_file_name("lamp_glow.png");
        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&src, b"mesh").unwrap();
        fs::write(&companion, b"cool").unwrap();
        fs::write(&texture, b"warm").unwrap();
        let id = db
            .insert_review_item(
                "pier",
                Some("lamp"),
                AssetKind::Model,
                Role::Modeling3d,
                root,
                staged,
                &serde_json::json!({}),
                true,
                "",
                &[],
                &sha256_file(&src).unwrap(),
            )
            .unwrap();
        let item = db.review_item(id).unwrap().unwrap();
        let first = import_plan(&item).unwrap();
        assert_eq!(
            first
                .files
                .iter()
                .map(ImportChange::action)
                .collect::<Vec<_>>(),
            ["Add", "Replace"]
        );
        fs::write(&texture, b"edit").unwrap();
        assert!(accept_compared(&db, id, &first).is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read(&texture).unwrap(), b"edit");
        fs::write(&texture, b"warm").unwrap();
        fs::write(&dest, b"new!").unwrap();
        assert!(accept_compared(&db, id, &first).is_err());
        let second = import_plan(&item).unwrap();
        fs::remove_file(&texture).unwrap();
        assert!(accept_compared(&db, id, &second).is_err());
        assert!(src.is_file() && companion.is_file());
        assert_eq!(
            db.review_item(id).unwrap().unwrap().status,
            ReviewStatus::Pending
        );
        fs::write(&texture, b"cool").unwrap();
        let final_plan = import_plan(&item).unwrap();
        assert_eq!(final_plan.files[1].action(), "Identical");
        accept_compared(&db, id, &final_plan).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"mesh");
        assert!(accept_compared(&db, id, &final_plan).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn linked_or_blocked_destination_is_never_reported_as_new() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("Assets")).unwrap();
        std::os::unix::fs::symlink(root.join("absent"), root.join("Assets/link")).unwrap();
        assert!(current_file(root, "Assets/link/file.png", "file.png").is_err());
        assert!(current_file(root, "Assets/link", "link").is_err());
        fs::write(root.join("Assets/plain"), "x").unwrap();
        assert!(current_file(root, "Assets/plain/child", "child").is_err());
        assert!(current_file(root, "Assets/../x", "x").is_err());
    }
}
