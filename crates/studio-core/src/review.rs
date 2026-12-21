//! Tier-2 per-asset review gate: accept & import, reject, send back.

pub mod forge;
pub mod unity_comparison;
pub mod submission;
pub mod resources;
pub(crate) mod blobs;
mod import;
pub use import::{ImportFailure, ImportReceipt};
pub(crate) use import::{cleanup as cleanup_import, commit_new};
pub use import::recovery::{recover_receipt, Recovery};
pub(crate) use import::recovery::{require_clear, require_clear_root};
mod plan;
pub use plan::{import_plan, ImportChange, ImportPlan, ImporterPlan};

use crate::blueprint::AssetKind;
use crate::db::{Db, ReviewItem, ReviewStatus};
use crate::guard::resolve_in_root;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const QUEUE_TOAST_TITLE: &str = "Assets awaiting review";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum ReviewDecision {
    Accept,
    Reject { reason: String },
    SendBack { feedback: String },
}

pub fn sha256_file(p: &Path) -> Result<String> {
    let mut file = std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?;
    let mut hash = sha2::Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Files moved alongside the primary output. Paths are single filenames in its directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncludedFile {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

pub const IMPORT_FILES: &str = "studioImportFilesV1";
const EXCLUDE_ALTERNATE_MODELS: &str = "studioExcludeAlternateModelFormats";

fn mesh_file(path: &str) -> bool {
    matches!(AssetKind::from_path(path), Some(AssetKind::Model | AssetKind::Animation))
}

fn adjacent(src: &Path, exclude_alternate_models: bool, declared: &[String]) -> Result<Vec<IncludedFile>> {
    let stem = src.file_stem().and_then(|s| s.to_str()).context("invalid submission name")?;
    let primary = src.file_name().and_then(|name| name.to_str()).context("invalid submission name")?;
    let dir = src.parent().context("missing staging directory")?;
    let linked_importers: BTreeSet<_> = declared.iter().map(|name| format!("{name}.meta")).collect();
    let mut required: BTreeSet<_> = declared.iter().map(String::as_str).collect();
    let mut names = BTreeSet::from([primary.to_lowercase()]);
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path == src {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let required_link = required.remove(name);
        let linked_importer = linked_importers.contains(name);
        if !required_link && !linked_importer {
            if entry.file_type()?.is_dir()
                || !(name.starts_with(&format!("{stem}.")) || name.starts_with(&format!("{stem}_")))
            {
                continue;
            }
            if exclude_alternate_models && path.file_stem() == src.file_stem() && mesh_file(name) {
                continue;
            }
            if matches!(path.extension().and_then(|e| e.to_str()), Some("json" | "png"))
                && name.contains(".preview")
            {
                continue;
            }
        }
        if !entry.file_type()?.is_file() || name.contains(['/', '\\']) || !names.insert(name.to_lowercase()) {
            bail!("invalid or ambiguous included asset: {name}");
        }
        files.push(IncludedFile { name: name.into(), bytes: entry.metadata()?.len(), sha256: sha256_file(&path)? });
    }
    if let Some(name) = required.first() {
        bail!("missing glTF resource: {name}");
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

// Derive the list in the trusted submission path. Never accept a caller's list.
pub(crate) fn submission_report(root: &Path, rel: &str, report: &serde_json::Value) -> Result<serde_json::Value> {
    let mut report = report.clone();
    if let Some(obj) = report.as_object_mut() {
        obj.remove(IMPORT_FILES);
        obj.remove(EXCLUDE_ALTERNATE_MODELS);
    }
    let atlas: Option<IncludedFile> = report.get("recordedSpriteAtlas")
        .cloned().map(serde_json::from_value).transpose()?;
    let (src, _) = resolve_in_root(root, rel)?;
    // Some history-only records have no local source. They cannot be imported without verification.
    if src.try_exists()? {
        if !src.symlink_metadata()?.is_file() {
            bail!("invalid staged asset");
        }
        let exclude_alternate_models = mesh_file(rel);
        let files = adjacent(&src, exclude_alternate_models, &resources::submission_siblings(&src)?)?;
        if atlas.as_ref().is_some_and(|atlas| !files.contains(atlas)) {
            bail!("Recorded atlas manifest changed before review");
        }
        if exclude_alternate_models || !files.is_empty() {
            let report = report.as_object_mut().context("missing review report")?;
            if exclude_alternate_models {
                report.insert(EXCLUDE_ALTERNATE_MODELS.to_owned(), serde_json::Value::Bool(true));
            }
            if !files.is_empty() {
                report.insert(IMPORT_FILES.to_owned(), serde_json::to_value(files)?);
            }
        }
    } else if atlas.is_some() {
        bail!("Recorded atlas is missing");
    }
    Ok(report)
}

pub fn included_files(item: &ReviewItem) -> Result<Vec<IncludedFile>> {
    let Some(value) = item.auto_report.get(IMPORT_FILES) else {
        return Ok(Vec::new());
    };
    let files: Vec<IncludedFile> = serde_json::from_value(value.clone())?;
    for f in &files {
        if f.name.contains(['/', '\\']) || !matches!(Path::new(&f.name).components().next(), Some(std::path::Component::Normal(_))) {
            bail!("invalid included file name");
        }
    }
    Ok(files)
}

pub fn verify_included_files(item: &ReviewItem) -> Result<Vec<IncludedFile>> {
    let (src, _) = resolve_in_root(&item.worktree, &item.path)?;
    let expected = included_files(item)?;
    let exclude_alternate_models =
        item.auto_report.get(EXCLUDE_ALTERNATE_MODELS) == Some(&serde_json::Value::Bool(true));
    if adjacent(&src, exclude_alternate_models, &resources::submission_siblings(&src)?)? != expected {
        bail!("included files changed or lack review hashes, request a new submission");
    }
    Ok(expected)
}

fn verified_pending(db: &Db, id: i64) -> Result<(ReviewItem, PathBuf, Vec<IncludedFile>)> {
    let item = db.review_item(id)?.context("review item not found")?;
    if item.status != ReviewStatus::Pending {
        bail!("review is no longer pending");
    }
    let (src, _) = resolve_in_root(&item.worktree, &item.path)?;
    if !src.symlink_metadata()?.is_file() || sha256_file(&src)? != item.sha256 {
        bail!("staged file changed after submission, request a new submission");
    }
    let files = verify_included_files(&item)?;
    Ok((item, src, files))
}

/// Destination under `Assets/_Project/<kind>/<idea>/…` for a staged path.
pub fn destination_for(kind: AssetKind, idea: &str, staged_rel: &str) -> Result<String> {
    let prefix = format!("_Staging/{idea}/{}/", kind.staging_dir());
    let tail = staged_rel.strip_prefix(&prefix).with_context(|| format!("`{staged_rel}` is not under `{prefix}`"))?;
    if tail.split('/').any(|c| c == ".." || c.is_empty()) {
        bail!("invalid staged path `{staged_rel}`");
    }
    Ok(format!("{}/{idea}/{tail}", kind.destination_dir()))
}

/// Accept: move the staged file into `Assets/` inside the owning worktree and
/// commit it on the role branch. Unity imports it on its next refresh (the
/// engine also asks a live Editor to `asset_refresh`).
pub fn accept(db: &Db, id: i64) -> Result<(ReviewItem, String)> {
    accept_inner(db, id, None)
}

/// Bind the desktop decision to the role worktree contents shown in Review.
pub fn accept_compared(db: &Db, id: i64, expected: &ImportPlan) -> Result<(ReviewItem, String)> {
    accept_inner(db, id, Some(expected))
}

fn accept_inner(db: &Db, id: i64, expected: Option<&ImportPlan>) -> Result<(ReviewItem, String)> {
    let (item, _, files) = verified_pending(db, id)?;
    let dest_rel = destination_for(item.kind, &item.idea_id, &item.path)?;
    db.import_pending(&item, &dest_rel, None,
        || import::commit(&item, expected),
        |dir| import::cleanup(&item, &files, dir),
    )?;
    Ok((db.review_item(id)?.context("review item not found")?, dest_rel))
}

pub fn reject(db: &Db, id: i64, reason: &str) -> Result<ReviewItem> {
    require_clear(&verified_pending(db, id)?.0)?;
    db.decide_review(id, ReviewStatus::Rejected, Some(reason), None)?;
    db.review_item(id)?.context("review item not found")
}

pub fn send_back(db: &Db, id: i64, feedback: &str) -> Result<ReviewItem> {
    require_clear(&verified_pending(db, id)?.0)?;
    db.decide_review(id, ReviewStatus::SentBack, Some(feedback), None)?;
    db.review_item(id)?.context("review item not found")
}

/// Turn injected into the owning agent's loop on "Send Back for Improvement".
pub fn feedback_prompt(item: &ReviewItem, feedback: &str) -> String {
    format!(
        "TIER-2 REVIEW: SENT BACK FOR IMPROVEMENT\n\
         Asset: `{path}` (kind {kind:?}, manifest id {asset}, revision {rev})\n\
         Human reviewer feedback:\n> {fb}\n\n\
         Automated gate report at submission:\n```json\n{report}\n```\n\
         Revise the asset in place under _Staging (same path), re-run the relevant checks, and call \
         submit_for_review again. Do not touch other assets unless the feedback asks you to.",
        path = item.path,
        kind = item.kind,
        asset = item.asset_id.as_deref().unwrap_or("-"),
        rev = item.revision,
        fb = feedback.replace('\n', "\n> "),
        report = serde_json::to_string_pretty(&item.auto_report).unwrap_or_default(),
    )
}

pub fn rejection_prompt(item: &ReviewItem, reason: &str) -> String {
    format!(
        "TIER-2 REVIEW: REJECTED\nAsset `{}` was rejected by the human reviewer: {reason}\n\
         Do not resubmit it. Record the reason in your MEMORY.md with memory_append if it reveals a reusable \
         convention, then finish with a summary.",
        item.path
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::Role;

    #[test]
    fn accept_moves_and_commits() {
        let repo = crate::worktree::tests::init_repo();
        let wt = repo.path();
        let idea = "idea-0003-crate";
        let staged = format!("_Staging/{idea}/models/props/crate.glb");
        std::fs::create_dir_all(wt.join(format!("_Staging/{idea}/models/props"))).unwrap();
        std::fs::write(wt.join(&staged), b"glb").unwrap();
        std::fs::write(wt.join(format!("_Staging/{idea}/models/props/crate_albedo.png")), b"png").unwrap();
        let db = Db::open_in_memory().unwrap();
        let sha = sha256_file(&wt.join(&staged)).unwrap();
        let id = db
            .insert_review_item(
                idea,
                Some("crate"),
                AssetKind::Model,
                Role::Modeling3d,
                wt,
                &staged,
                &serde_json::json!({"triangles": 900}),
                true,
                "",
                &[],
                &sha,
            )
            .unwrap();
        let (item, dest) = accept(&db, id).unwrap();
        assert_eq!(dest, "Assets/_Project/Art/Models/idea-0003-crate/props/crate.glb");
        assert_eq!(item.status, ReviewStatus::Imported);
        assert!(wt.join(&dest).is_file());
        assert!(wt.join("Assets/_Project/Art/Models/idea-0003-crate/props/crate_albedo.png").is_file());
        assert!(wt.join(format!("{dest}.meta")).is_file(), "deterministic meta written");
        let log = crate::worktree::git(wt, &["log", "--oneline", "-1"]).unwrap();
        assert!(log.contains("Accept"));
        assert!(db.accepted_assets(idea).unwrap().contains("crate"));
        assert!(accept(&db, id).is_err(), "double accept rejected");
        assert!(feedback_prompt(&item, "less shiny").contains("less shiny"));
    }

    #[test]
    fn review_set_survives_restart_and_only_the_corrected_revision_can_be_imported() {
        let repo = crate::worktree::tests::init_repo();
        let wt = repo.path();
        let data = tempfile::tempdir().unwrap();
        let db_path = data.path().join("review.sqlite");
        let staged = "_Staging/pier/models/lamp.glb";
        let main = wt.join(staged);
        let side = main.with_file_name("lamp_emission.png");
        let extra = main.with_file_name("lamp_glass.png");
        let dest = wt.join("Assets/_Project/Art/Models/pier/lamp.glb");
        std::fs::create_dir_all(main.parent().unwrap()).unwrap();
        std::fs::write(&main, b"draft").unwrap();
        std::fs::write(&side, b"orange").unwrap();
        let submit = |db: &Db| {
            db.insert_review_item(
                "pier",
                Some("lamp"),
                AssetKind::Model,
                Role::Modeling3d,
                wt,
                staged,
                &serde_json::json!({"studioImportFilesV1":[]}),
                true,
                "",
                &[],
                &sha256_file(&main).unwrap(),
            )
            .unwrap()
        };
        let db = Db::open(&db_path).unwrap();
        let first = submit(&db);
        assert_eq!(send_back(&db, first, "soften the glass").unwrap().status, ReviewStatus::SentBack);
        std::fs::write(&main, b"corrected").unwrap();
        let id = submit(&db);
        drop(db);
        let db = Db::open(&db_path).unwrap();
        let row = db.review_item(id).unwrap().unwrap();
        assert_eq!(row.revision, 2);
        assert_eq!(included_files(&row).unwrap()[0].name, "lamp_emission.png");
        assert!(accept(&db, first).is_err());
        assert!(db.decide_review(first, ReviewStatus::Pending, None, None).is_err());
        assert!(reject(&db, first, "old").is_err());
        std::fs::write(&side, b"violet").unwrap();
        assert!(accept(&db, id).is_err());
        assert!(reject(&db, id, "wrong revision").is_err());
        std::fs::remove_file(&side).unwrap();
        assert!(accept(&db, id).is_err());
        std::fs::write(&side, b"orange").unwrap();
        std::fs::write(&extra, b"unreviewed").unwrap();
        assert!(accept(&db, id).is_err());
        std::fs::remove_file(&extra).unwrap();
        std::fs::write(&main, b"new main").unwrap();
        assert!(accept(&db, id).is_err());
        assert!(main.exists() && side.exists() && !dest.exists());
        assert!(db.accepted_assets("pier").unwrap().is_empty());
        std::fs::write(&main, b"corrected").unwrap();
        std::fs::write(wt.join("other.txt"), b"another change").unwrap();
        crate::worktree::git(wt, &["add", "other.txt"]).unwrap();
        let mut legacy = row.clone();
        legacy.auto_report = serde_json::json!({});
        assert!(verify_included_files(&legacy).is_err());
        let mut malformed = row.clone();
        malformed.auto_report[IMPORT_FILES][0]["name"] = serde_json::json!("../outside.png");
        assert!(included_files(&malformed).is_err());
        let mut handles = vec![];
        for _ in 0..2 {
            let peer = Db::open(&db_path).unwrap();
            handles.push(std::thread::spawn(move || accept(&peer, id).is_ok()));
        }
        assert_eq!(handles.into_iter().map(|h| h.join().unwrap()).filter(|b| *b).count(), 1);
        assert_eq!(std::fs::read(&dest).unwrap(), b"corrected");
        assert_eq!(std::fs::read(dest.with_file_name("lamp_emission.png")).unwrap(), b"orange");
        assert_eq!(db.review_item(id).unwrap().unwrap().status, ReviewStatus::Imported);
        assert!(db.accepted_assets("pier").unwrap().contains("lamp"));
        assert!(accept(&db, id).is_err());
        assert_eq!(crate::worktree::git(wt, &["diff", "--cached", "--name-only"]).unwrap().trim(), "other.txt");
        let committed = crate::worktree::git(wt, &["show", "--pretty=", "--name-only", "HEAD"]).unwrap();
        assert!(committed.contains("lamp.glb") && committed.contains("lamp_emission.png") && !committed.contains("other.txt"));
    }

    #[test]
    fn alternate_model_exports_stay_staged_while_companions_import() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        let rel = "_Staging/pier/models/lamp.fbx";
        let primary = root.join(rel);
        let parent = primary.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        for name in ["lamp.fbx", "lamp.glb", "lamp.license.json", "lamp_lod1.fbx"] {
            std::fs::write(parent.join(name), name.as_bytes()).unwrap();
        }
        let db = Db::open(&root.join("review.sqlite")).unwrap();
        let id = db.insert_review_item(
            "pier", None, AssetKind::Model, Role::Modeling3d, root, rel,
            &serde_json::json!({(EXCLUDE_ALTERNATE_MODELS): false}), true, "", &[],
            &sha256_file(&primary).unwrap(),
        ).unwrap();
        let pending = db.review_item(id).unwrap().unwrap();
        let names = |item: &ReviewItem| -> Vec<String> {
            verify_included_files(item).unwrap().into_iter().map(|f| f.name).collect()
        };
        assert_eq!(names(&pending), ["lamp.license.json", "lamp_lod1.fbx"]);

        let mut legacy = pending.clone();
        legacy.auto_report = serde_json::json!({(IMPORT_FILES): adjacent(&primary, false, &[]).unwrap()});
        assert_eq!(names(&legacy), ["lamp.glb", "lamp.license.json", "lamp_lod1.fbx"]);

        std::fs::write(parent.join("lamp.glb"), b"changed alternate export").unwrap();
        assert!(verify_included_files(&legacy).is_err());
        let (accepted, _) = accept(&db, id).unwrap();
        let destination = root.join(accepted.destination.unwrap());
        let destination = destination.parent().unwrap();
        assert!(!destination.join("lamp.glb").exists());
        assert_eq!(std::fs::read(parent.join("lamp.glb")).unwrap(), b"changed alternate export");
        assert!(destination.join("lamp.license.json").is_file());
        assert!(destination.join("lamp_lod1.fbx").is_file());
    }

    #[test]
    fn gltf_review_commits_declared_siblings_with_unrelated_names() -> Result<()> {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        let relative = "_Staging/pier/models/Crate.gltf";
        let model = root.join(relative);
        let buffer = model.with_file_name("Geometry Data.bin");
        let image = model.with_file_name("Paint.png");
        let meta = model.with_file_name("Paint.png.meta");
        let unrelated = model.with_file_name("Unused.png");
        std::fs::create_dir_all(model.parent().unwrap())?;
        std::fs::write(&model, br#"{"asset":{"version":"2.0"},"buffers":[{"uri":"Geometry%20Data.bin","byteLength":4}],"images":[{"uri":"Paint.png"}]}"#)?;
        std::fs::write(&buffer, b"mesh")?;
        std::fs::write(&image, b"skin")?;
        std::fs::write(&meta, b"importer")?;
        std::fs::write(&unrelated, b"unused")?;
        let db = Db::open_in_memory()?;
        let id = db.insert_review_item(
            "pier", None, AssetKind::Model, Role::Modeling3d, root, relative,
            &serde_json::json!({(IMPORT_FILES): []}), true, "", &[],
            &sha256_file(&model)?,
        )?;
        let row = db.review_item(id)?.unwrap();
        let names: Vec<_> = verify_included_files(&row)?.into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["Geometry Data.bin", "Paint.png", "Paint.png.meta"]);
        let mut prior_manifest = row.clone();
        prior_manifest.auto_report.as_object_mut().unwrap().remove(IMPORT_FILES);
        assert!(verify_included_files(&prior_manifest).is_err());

        std::fs::write(&buffer, b"swap")?;
        assert!(accept(&db, id).is_err());
        std::fs::write(&buffer, b"mesh")?;
        std::fs::remove_file(&image)?;
        assert!(accept(&db, id).is_err());
        std::fs::write(&image, b"skin")?;
        let plan = import_plan(&row)?;
        let (imported, destination) = accept_compared(&db, id, &plan)?;
        assert_eq!(imported.status, ReviewStatus::Imported);
        let imported_dir = root.join(destination);
        for (name, expected) in [("Geometry Data.bin", b"mesh".as_slice()), ("Paint.png", b"skin"), ("Paint.png.meta", b"importer")] {
            assert_eq!(std::fs::read(imported_dir.with_file_name(name))?, expected);
        }
        let changed = crate::worktree::git(root, &["show", "--format=", "--name-only", "HEAD"])?;
        assert!(changed.contains("Geometry Data.bin") && changed.contains("Paint.png"));
        assert!(!changed.contains("Unused.png"));
        assert!(unrelated.is_file());
        Ok(())
    }

    #[test]
    fn gltf_submission_refuses_missing_nested_and_aliased_resources() -> Result<()> {
        let project = tempfile::tempdir()?;
        let model = project.path().join("Crate.gltf");
        for uri in ["Missing.bin", "Nested/Geometry.bin", "Crate.gltf", "crate.gltf", "../Geometry.bin"] {
            std::fs::write(&model, serde_json::to_vec(&serde_json::json!({
                "asset":{"version":"2.0"},"buffers":[{"uri":uri,"byteLength":4}]
            }))?)?;
            assert!(resources::submission_siblings(&model).is_err(), "{uri}");
        }
        #[cfg(unix)]
        {
            std::fs::write(&model, br#"{"asset":{"version":"2.0"},"buffers":[{"uri":"Linked.bin","byteLength":4}]}"#)?;
            std::os::unix::fs::symlink("Crate.gltf", model.with_file_name("Linked.bin"))?;
            assert!(resources::submission_siblings(&model).is_err());
        }
        Ok(())
    }

    #[test]
    fn destination_rejects_escapes() {
        assert!(destination_for(AssetKind::Audio, "i", "_Staging/i/audio/../x.wav").is_err());
        assert!(destination_for(AssetKind::Audio, "i", "_Staging/j/audio/x.wav").is_err());
        assert_eq!(destination_for(AssetKind::Audio, "i", "_Staging/i/audio/x.wav").unwrap(), "Assets/_Project/Audio/i/x.wav");
    }
}
