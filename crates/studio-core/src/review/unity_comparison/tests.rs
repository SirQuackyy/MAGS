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
    let proposed_reply = reply(&shot.proposed, 8);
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
    assert_eq!(report.current.unwrap().properties["width"], 16);
    assert_eq!(report.proposed.properties["width"], 8);
    assert_eq!(
        read(&db, &row, &plan)?.unwrap().proposed.properties["width"],
        8
    );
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
    record(&db, &row, &plan, &snapshot, Some(&left_reply), &right_reply)?;
    fs::write(root.join(format!("{TARGET}.meta")), b"different!!")?;
    assert!(read(&db, &row, &plan)?.is_none());
    let extra = root.join(STAGED).with_file_name("Torch.extra.json");
    fs::write(extra, b"dependency")?;
    let linked = submit(&root, &db)?;
    assert!(!supported(&import_plan(&linked)?));
    Ok(())
}
