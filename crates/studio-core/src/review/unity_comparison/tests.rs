use super::*;

use crate::roles::Role;
use serde_json::json;
use std::fs;

const STAGED: &str = "_Staging/fixture/sprites/Torch.png";
const TARGET: &str = "Assets/_Project/Art/Sprites/fixture/Torch.png";

fn submit(root: &Path, db: &Db) -> Result<ReviewItem> {
    let sha = sha256_file(&root.join(STAGED))?;
    let id = db.insert_review_item(
        "fixture",
        Some("torch"),
        AssetKind::Sprite,
        Role::UiDesign2d,
        root,
        STAGED,
        &json!({}),
        true,
        "",
        &[],
        &sha,
    )?;
    db.review_item(id)?.context("Missing test submission")
}

fn reply(input: &Input, width: u64) -> Value {
    json!({
        "type":"Texture2D", "width":width, "height":width, "mipLevels":1,
        "metadata":"e".repeat(64), "path":"Assets/_Project/forge/Candidate.png",
        "usable":true, "unityVersion":forge::SCRATCH_EDITOR,
        "importer":"UnityEditor.TextureImporter", "sha256":input.sha256,
    })
}

#[test]
fn records_each_side_and_refuses_file_importer_and_revision_changes() -> Result<()> {
    let repo = crate::worktree::tests::init_repo();
    let root = repo.path().canonicalize()?;
    let db = Db::open_in_memory()?;
    fs::create_dir_all(root.join(STAGED).parent().unwrap())?;
    fs::create_dir_all(root.join(TARGET).parent().unwrap())?;
    fs::write(root.join(STAGED), b"revised pixels")?;
    fs::write(root.join(TARGET), b"current pixels")?;
    fs::write(root.join(format!("{TARGET}.meta")), b"current settings")?;
    fs::write(root.join(format!("{STAGED}.meta")), b"proposed settings")?;
    let row = submit(&root, &db)?;
    let plan = import_plan(&row)?;
    let shot = prepare(&db, &row, &plan)?;
    let current = shot.current.as_ref().unwrap();
    assert_eq!(
        current.metadata.as_deref(),
        Some(b"current settings".as_slice())
    );
    assert_eq!(
        shot.proposed.metadata.as_deref(),
        Some(b"proposed settings".as_slice())
    );
    let current_reply = reply(current, 16);
    let mut proposed_reply = reply(&shot.proposed, 8);
    proposed_reply["nativeMemoryBytes"] = json!(1536);
    assert!(record(
        &db,
        &row,
        &plan,
        &shot,
        Some(&proposed_reply),
        &current_reply
    )
    .is_err());
    let report = record(
        &db,
        &row,
        &plan,
        &shot,
        Some(&current_reply),
        &proposed_reply,
    )?;
    let current_properties = report.current.unwrap().properties;
    assert_eq!(current_properties["width"], 16);
    assert!(current_properties.get("nativeMemoryBytes").is_none());

    let saved = read(&db, &row, &plan)?.unwrap();
    assert_eq!(saved.proposed.properties["width"], 8);
    assert_eq!(saved.proposed.properties["nativeMemoryBytes"], 1536);
    for unavailable in [json!(0), json!(-1), json!("1536"), json!(u64::MAX)] {
        proposed_reply["nativeMemoryBytes"] = unavailable;
        let report = record(&db, &row, &plan, &shot, Some(&current_reply), &proposed_reply)?;
        assert!(report.proposed.properties.get("nativeMemoryBytes").is_none());
    }
    assert_eq!(
        db.review_item(row.id)?.unwrap().status,
        ReviewStatus::Pending
    );

    fs::write(root.join(TARGET), b"changed pixels")?;
    assert!(read(&db, &row, &plan)?.is_none());
    fs::write(root.join(TARGET), b"current pixels")?;
    fs::write(root.join(format!("{STAGED}.meta")), b"altered settings!")?;
    assert!(read(&db, &row, &plan)?.is_none());
    assert!(record(
        &db,
        &row,
        &plan,
        &shot,
        Some(&current_reply),
        &proposed_reply
    )
    .is_err());
    fs::write(root.join(format!("{STAGED}.meta")), b"proposed settings")?;
    assert!(read(&db, &row, &plan)?.is_some());
    let next = submit(&root, &db)?;
    assert_ne!(next.id, row.id);
    assert!(read(&db, &next, &import_plan(&next)?)?.is_none());
    assert!(read(&db, &row, &plan)?.is_none());
    assert!(record(
        &db,
        &row,
        &plan,
        &shot,
        Some(&current_reply),
        &proposed_reply
    )
    .is_err());
    Ok(())
}

#[test]
fn retained_settings_match_both_sides_and_linked_groups_are_excluded() -> Result<()> {
    let repo = crate::worktree::tests::init_repo();
    let root = repo.path().canonicalize()?;
    let db = Db::open_in_memory()?;
    fs::create_dir_all(root.join(STAGED).parent().unwrap())?;
    fs::create_dir_all(root.join(TARGET).parent().unwrap())?;
    fs::write(root.join(STAGED), b"proposed")?;
    fs::write(root.join(TARGET), b"current")?;
    fs::write(root.join(format!("{TARGET}.meta")), b"retain this")?;
    let row = submit(&root, &db)?;
    let plan = import_plan(&row)?;
    let snapshot = prepare(&db, &row, &plan)?;
    let left = snapshot.current.as_ref().unwrap();
    assert_eq!(left.metadata, snapshot.proposed.metadata);
    let left_reply = reply(left, 16);
    let right_reply = reply(&snapshot.proposed, 4);
    record(
        &db,
        &row,
        &plan,
        &snapshot,
        Some(&left_reply),
        &right_reply,
    )?;
    fs::write(root.join(format!("{TARGET}.meta")), b"different!!")?;
    assert!(read(&db, &row, &plan)?.is_none());
    let extra = root.join(STAGED).with_file_name("Torch.extra.json");
    fs::write(extra, b"dependency")?;
    let linked = submit(&root, &db)?;
    assert!(!supported(&import_plan(&linked)?));
    Ok(())
}

const MODEL: &str = "_Staging/fixture/models/Lantern.gltf";
const IMPORTED_MODEL: &str = "Assets/_Project/Art/Models/fixture/Lantern.gltf";
const BUFFER: &str = "Lantern.bin";
const SOURCE: &[u8] =
    br#"{"asset":{"version":"2.0"},"buffers":[{"uri":"Lantern.bin","byteLength":4}]}"#;

#[test]
fn generated_linked_sidecar_keeps_review_identity_without_replaying_importer_settings() -> Result<()> {
    let repo = crate::worktree::tests::init_repo();
    let root = repo.path().canonicalize()?;
    let db = Db::open_in_memory()?;
    let current = root.join(IMPORTED_MODEL);
    let staged = root.join(MODEL);
    fs::create_dir_all(current.parent().unwrap())?;
    fs::create_dir_all(staged.parent().unwrap())?;
    let template = br#"{"asset":{"version":"2.0"},"images":[{"uri":"Paint%20Swatch.png"}]}"#;
    fs::write(&current, template)?;
    fs::write(&staged, template)?;
    fs::write(current.with_file_name("Paint Swatch.png"), b"left")?;
    fs::write(staged.with_file_name("Paint Swatch.png"), b"new!")?;
    let resource = format!("{}/Paint Swatch.png", IMPORTED_MODEL.rsplit_once('/').unwrap().0);
    let metadata = current.with_file_name("Paint Swatch.png.meta");
    let original = crate::unity_meta::meta_for_file(&crate::unity_meta::deterministic_guid(&resource));
    fs::write(&metadata, &original)?;
    let id = db.insert_review_item(
        "fixture", None, AssetKind::Model, Role::Modeling3d, &root, MODEL,
        &json!({}), true, "", &[], &sha256_file(&staged)?,
    )?;
    let row = db.review_item(id)?.unwrap();
    let plan = import_plan(&row)?;
    assert!(matches!(plan.importer_for(1), Some(ImporterPlan::Retain(_))));
    let snapshot = prepare(&db, &row, &plan)?;
    let measured = |side: &Input, width: u64| {
        let mut reply = model_reply(side, 1.85);
        reply["linkedTextures"] = json!({
            "Paint Swatch.png":{"type":"Texture2D","width":width,"height":width,"bound":true}
        });
        reply
    };
    let left = snapshot.current.as_ref().unwrap();
    assert!(!left.resources.contains_key("Paint Swatch.png.meta"));
    assert!(!snapshot.proposed.resources.contains_key("Paint Swatch.png.meta"));
    let current_reply = measured(left, 16);
    let proposed_reply = measured(&snapshot.proposed, 32);
    let mut foreign = proposed_reply.clone();
    foreign["linkedTextures"]["Foreign.png"] = proposed_reply["linkedTextures"]["Paint Swatch.png"].clone();
    assert!(record(&db, &row, &plan, &snapshot, Some(&current_reply), &foreign).is_err());
    let saved = record(&db, &row, &plan, &snapshot, Some(&current_reply), &proposed_reply)?;
    assert_eq!(saved.proposed.properties["linkedTextures"]["Paint Swatch.png"]["width"], 32);
    fs::write(metadata, format!("{original}TextureImporter:\n  textureShape: 2\n"))?;
    assert!(read(&db, &row, &import_plan(&row)?)?.is_none());
    Ok(())
}

fn model_reply(input: &Input, width: f64) -> Value {
    json!({
        "type":"GameObject", "meshes":1, "uniqueMeshes":1, "importedTriangles":4,
        "importedVertices":12, "widthMetres":width, "metadata":"e".repeat(64),
        "path":"Assets/_Project/forge/Candidate.gltf",
        "usable":true, "unityVersion":forge::SCRATCH_EDITOR, "sha256":input.sha256,
        "importer":"GLTFast.Editor.GltfImporter", "package":"com.unity.cloud.gltfast",
        "packageVersion":forge::SCRATCH_GLTFAST, "resources":resource_hashes(&input.resources),
    })
}

#[test]
fn identical_models_bind_distinct_linked_sets_and_metadata() -> Result<()> {
    let repo = crate::worktree::tests::init_repo();
    let root = repo.path().canonicalize()?;
    let db = Db::open_in_memory()?;
    let current = root.join(IMPORTED_MODEL);
    let staged = root.join(MODEL);
    fs::create_dir_all(current.parent().unwrap())?;
    fs::create_dir_all(staged.parent().unwrap())?;
    fs::write(&current, SOURCE)?;
    fs::write(&staged, SOURCE)?;
    fs::write(current.with_file_name(BUFFER), b"left")?;
    fs::write(staged.with_file_name(BUFFER), b"new!")?;
    fs::write(
        current.with_file_name("Lantern.bin.meta"),
        b"current linked importer",
    )?;
    fs::write(
        staged.with_file_name("Lantern.bin.meta"),
        b"updated linked importer",
    )?;
    // Approval companions such as licenses are tracked by the review plan but
    // are not Unity inputs unless referenced by the model.
    fs::write(staged.with_file_name("Lantern.license.json"), b"{}")?;
    let sha = sha256_file(&staged)?;
    let id = db.insert_review_item(
        "fixture",
        Some("lantern"),
        AssetKind::Model,
        Role::Modeling3d,
        &root,
        MODEL,
        &json!({}),
        true,
        "",
        &[],
        &sha,
    )?;
    let row = db.review_item(id)?.unwrap();
    let plan = import_plan(&row)?;
    let snapshot = prepare(&db, &row, &plan)?;
    let left = snapshot.current.as_ref().unwrap();
    assert_eq!(left.sha256, snapshot.proposed.sha256);
    assert_eq!(left.resources[BUFFER], b"left");
    assert_eq!(snapshot.proposed.resources[BUFFER], b"new!");
    assert_eq!(
        left.resources["Lantern.bin.meta"],
        b"current linked importer"
    );
    assert_eq!(
        snapshot.proposed.resources["Lantern.bin.meta"],
        b"updated linked importer"
    );
    assert_eq!(snapshot.proposed.resources.len(), 2);
    let left_reply = model_reply(left, 0.925);
    let right_reply = model_reply(&snapshot.proposed, 1.85);
    assert!(record(
        &db,
        &row,
        &plan,
        &snapshot,
        Some(&right_reply),
        &left_reply
    )
    .is_err());
    record(
        &db,
        &row,
        &plan,
        &snapshot,
        Some(&left_reply),
        &right_reply,
    )?;
    assert_eq!(
        read(&db, &row, &plan)?
            .unwrap()
            .proposed
            .properties["widthMetres"],
        1.85
    );
    fs::remove_file(current.with_file_name(BUFFER))?;
    assert!(prepare(&db, &row, &import_plan(&row)?).is_err());
    assert!(read(&db, &row, &plan)?.is_none());
    fs::write(current.with_file_name(BUFFER), b"left")?;
    fs::write(staged.with_file_name(BUFFER), b"oops")?;
    assert!(record(
        &db,
        &row,
        &plan,
        &snapshot,
        Some(&left_reply),
        &right_reply
    )
    .is_err());
    fs::write(staged.with_file_name(BUFFER), b"new!")?;
    fs::write(
        staged.with_file_name("Lantern.bin.meta"),
        b"altered linked importer",
    )?;
    assert!(read(&db, &row, &plan)?.is_none());
    fs::write(
        staged.with_file_name("Lantern.bin.meta"),
        b"updated linked importer",
    )?;
    let mut legacy = row.clone();
    legacy.auto_report[IMPORT_FILES].as_array_mut().unwrap().retain(|value| value["name"] != BUFFER);
    assert!(verify_included_files(&legacy).is_err());
    assert!(read(&db, &row, &plan)?.is_some());
    Ok(())
}

#[test]
fn renamed_current_texture_keeps_its_own_importer_and_invalidates_stale_receipts() -> Result<()> {
    let repo = crate::worktree::tests::init_repo();
    let root = repo.path().canonicalize()?;
    let db = Db::open_in_memory()?;
    let current = root.join(IMPORTED_MODEL);
    let staged = root.join(MODEL);
    fs::create_dir_all(current.parent().unwrap())?;
    fs::create_dir_all(staged.parent().unwrap())?;
    let old = "OldLantern.png";
    let new = "NewLantern.png";
    let write_model = |path: &Path, resource: &str| -> Result<()> {
        fs::write(path, json!({"asset":{"version":"2.0"},"images":[{"uri":resource}]}).to_string())?;
        fs::write(path.with_file_name(resource), resource)?;
        Ok(())
    };
    write_model(&current, old)?;
    write_model(&staged, new)?;
    let old_meta = current.with_file_name("OldLantern.png.meta");
    fs::write(&old_meta, b"old texture importer")?;
    let row = db.review_item(db.insert_review_item(
        "fixture", Some("lantern"), AssetKind::Model, Role::Modeling3d, &root, MODEL,
        &json!({}), true, "", &[], &sha256_file(&staged)?,
    )?)?.unwrap();
    let plan = import_plan(&row)?;
    assert!(plan.files.iter().all(|file| file.proposed.name != old));
    let snapshot = prepare(&db, &row, &plan)?;
    let left = snapshot.current.as_ref().unwrap();
    assert_eq!(left.resources[old], old.as_bytes());
    assert_eq!(left.resources["OldLantern.png.meta"], b"old texture importer");
    assert_eq!(snapshot.proposed.resources[new], new.as_bytes());
    assert_eq!(left.resources.len(), 2);
    assert_eq!(snapshot.proposed.resources.len(), 1);

    let left_reply = model_reply(left, 1.);
    let right_reply = model_reply(&snapshot.proposed, 2.);
    record(&db, &row, &plan, &snapshot, Some(&left_reply), &right_reply)?;
    assert!(read(&db, &row, &plan)?.is_some());

    fs::write(&old_meta, b"new texture importer")?;
    let refreshed = import_plan(&row)?;
    assert!(read(&db, &row, &refreshed)?.is_none());
    assert!(snapshot.verify_current(&db, &row, &plan).is_err());
    assert!(accept_compared(&db, row.id, &plan).is_err());
    assert_eq!(fs::read(old_meta)?, b"new texture importer");
    assert_eq!(db.review_item(row.id)?.unwrap().status, ReviewStatus::Pending);
    Ok(())
}
