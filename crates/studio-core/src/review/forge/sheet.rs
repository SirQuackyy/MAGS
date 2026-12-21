//! The PNG and its manifest form one immutable human review.
use super::*;
use crate::anim2d::{SheetDoc, valid_name};
use std::{collections::HashSet, io::Cursor};

pub(super) const REPORT: &str = "manualSheet";

#[derive(Serialize, Deserialize)]
pub(super) struct Sheet {
    name: String,
    manifest_sha256: String,
}

impl Sheet {
    pub(super) fn read(item: &ReviewItem) -> Result<Option<Self>> {
        let Some(value) = item.auto_report.get(REPORT) else {
            return Ok(None);
        };
        let sheet: Self = serde_json::from_value(value.clone())?;
        ensure!(
            item.kind == AssetKind::Sprite && valid_name(&sheet.name),
            "Invalid sheet review"
        );
        Ok(Some(sheet))
    }

    pub(super) fn path(&self, origin: &Origin, atlas_sha256: &str) -> Result<String> {
        let source = origin.source.to_str().context("Non-Unicode file name")?;
        let key = digest(&serde_json::to_vec(&(
            source.replace('\\', "/"),
            &origin.sha256,
            atlas_sha256,
            &self.manifest_sha256,
        ))?);
        Ok(format!(
            "_Staging/{SERIES}/{}/{}-{key}/{}_sheet.png",
            AssetKind::Sprite.staging_dir(),
            self.name,
            self.name
        ))
    }

    pub(super) fn verify_companions(&self, files: &[IncludedFile]) -> Result<()> {
        ensure!(
            matches!(files, [json] if json.name == format!("{}_sheet.json", self.name)
                && json.sha256 == self.manifest_sha256 && json.bytes <= LIMIT),
            "The review requires its verified sheet manifest"
        );
        Ok(())
    }
}

pub(super) fn approved_manifest(
    root: &Path,
    item: &ReviewItem,
    receipt: &ImportReceipt,
) -> Result<Option<(PathBuf, IncludedFile)>> {
    let Some(sheet) = Sheet::read(item)? else {
        return Ok(None);
    };
    let mut files = included_files(item)?;
    sheet.verify_companions(&files)?;
    ensure!(
        receipt.files == files.len() + 1,
        "The receipt lost a sheet file"
    );
    let file = files.remove(0);
    let path = Path::new(&receipt.destination).with_file_name(&file.name);
    let data = crate::review_diff::revision_media(root, &receipt.commit, &path, None, None, LIMIT)?;
    ensure!(
        data.len() as u64 == file.bytes && digest(&data) == file.sha256,
        "The approved manifest failed SHA-256 verification"
    );
    Ok(Some((path, file)))
}

/// Recheck the selected local approval and today's project files before
/// asking the attached Editor to preview or install clips.
pub fn reviewed_sheet_inputs(
    root: &Path,
    origin: &Origin,
    receipt: &ImportReceipt,
    controller: bool,
) -> Result<serde_json::Value> {
    let q = checked_approval(root, origin, receipt, ApprovalScope::Catalog)?;
    let item = q.db.review_item(receipt.id)?.ok_or(ApprovalChanged)?;
    let base = import::target(&q.root)?.context("Select the branch that approved this sheet")?;
    let repo = git2::Repository::open(&q.root)?;
    ensure!(
        base.branch == receipt.branch
            && (base.head == receipt.commit
                || repo.graph_descendant_of(
                    git2::Oid::from_str(&base.head)?,
                    git2::Oid::from_str(&receipt.commit)?,
                )?),
        "The approval is outside the history of this project branch"
    );
    let (manifest, record) =
        approved_manifest(&q.root, &item, receipt)?.context("Select an approved sprite sheet")?;
    attached_sheet_inputs(&q.root, receipt, &manifest, &record, controller)
}

/// Bind a workflow sheet to a specific Tier 2 revision and an integrated
/// approval commit before proposing any change to the attached Unity project.
pub fn reviewed_role_sheet_inputs(
    root: &Path,
    db: &Db,
    id: i64,
    revision: i64,
    controller: bool,
) -> Result<serde_json::Value> {
    use crate::roles::Role;
    let item = db.review_item(id)?.context("Select a Tier 2 sheet approval")?;
    ensure!(
        item.revision == revision
            && matches!((item.role, item.kind),
                (Role::UiDesign2d, AssetKind::Sprite)
                | (Role::AnimationRigging, AssetKind::Animation)),
        "The selected workflow sheet approval changed"
    );
    let receipt = ImportReceipt::read(db, &item)?.context("Accept the sheet in Tier 2 first")?;
    receipt.verify_commit(&item)?;
    let base = import::target(root)?.context("Open the integrated project branch")?;
    let repo = git2::Repository::open(root)?;
    let role = git2::Repository::open(&item.worktree)?;
    ensure!(
        repo.commondir().canonicalize()? == role.commondir().canonicalize()?,
        "The role approval belongs to a different project repository"
    );
    let approved = git2::Oid::from_str(&receipt.commit)?;
    ensure!(
        repo.find_commit(approved).is_ok()
            && (base.head == receipt.commit
                || repo.graph_descendant_of(git2::Oid::from_str(&base.head)?, approved)?),
        "Integrate the exact role approval commit into this project branch first"
    );

    let layout = crate::tool_preview::review_atlas(root, &item)?
        .and_then(|atlas| atlas.animation_sheet)
        .context("Select an approval with a recorded animation sheet manifest")?;
    let relative = Path::new(&receipt.destination);
    let manifest = relative.with_extension("json");
    let manifest_name = manifest.file_name().context("Missing sheet manifest name")?;
    let files = included_files(&item)?;
    ensure!(
        receipt.files == files.len() + 1
            && relative.file_name().and_then(|name| name.to_str()) == Some(layout.image.as_str()),
        "The approved files do not describe the recorded sheet"
    );
    let record: IncludedFile = serde_json::from_value(item.auto_report["recordedSpriteAtlas"].clone())?;
    ensure!(
        manifest_name == std::ffi::OsStr::new(&record.name) && files.iter().any(|file| file == &record),
        "The approved files lack the recorded sheet manifest"
    );
    for (path, hash, size) in [
        (relative, receipt.sha256.as_str(), None),
        (manifest.as_path(), record.sha256.as_str(), Some(record.bytes)),
    ] {
        let data = crate::review_diff::revision_media(root, &receipt.commit, path, None, None, LIMIT)?;
        ensure!(
            size.is_none_or(|bytes| bytes == data.len() as u64) && digest(&data) == hash,
            "The approval commit does not contain the exact reviewed sheet files"
        );
    }
    attached_sheet_inputs(root, &receipt, &manifest, &record, controller)
}

fn attached_sheet_inputs(
    root: &Path,
    receipt: &ImportReceipt,
    manifest: &Path,
    record: &IncludedFile,
    controller: bool,
) -> Result<serde_json::Value> {
    let atlas = read_source(root, Path::new(&receipt.destination))?;
    let json = read_source(root, manifest)?;
    ensure!(
        digest(&atlas) == receipt.sha256 && digest(&json) == record.sha256,
        "The approved sheet files changed in Project. Review the current files."
    );
    validate(&atlas, &json)?;
    let relative = manifest
        .to_str()
        .context("Non-Unicode manifest path")?
        .replace('\\', "/");
    Ok(serde_json::json!({
        "sheet": receipt.destination,
        "sheetSha256": receipt.sha256,
        "manifest": relative,
        "manifestSha256": record.sha256,
        "controller": controller,
    }))
}

fn validate(atlas: &[u8], manifest: &[u8]) -> Result<SheetDoc> {
    ensure!(
        [atlas, manifest]
            .iter()
            .all(|bytes| !bytes.is_empty() && bytes.len() as u64 <= LIMIT),
        "Each sheet file must be between 1 byte and 32 MiB"
    );
    let doc: SheetDoc = serde_json::from_slice(manifest)?;
    ensure!(
        doc.version == 1
            && valid_name(&doc.name)
            && doc.image == format!("{}_sheet.png", doc.name)
            && doc.pixels_per_unit.is_finite()
            && doc.pixels_per_unit > 0.0
            && matches!(doc.filter_mode.as_str(), "point" | "bilinear")
            && !doc.frames.is_empty()
            && !doc.animations.is_empty(),
        "Invalid sheet manifest"
    );
    let dimensions = image::ImageReader::with_format(Cursor::new(atlas), image::ImageFormat::Png)
        .into_dimensions()?;
    ensure!(
        dimensions == (doc.width, doc.height) && doc.width <= 8192 && doc.height <= 8192,
        "Atlas dimensions changed"
    );
    let mut names = HashSet::new();
    for frame in &doc.frames {
        let bottom = frame
            .y
            .checked_add(frame.h)
            .filter(|&end| end <= doc.height);
        ensure!(
            valid_name(&frame.name)
                && names.insert(frame.name.as_str())
                && frame.w > 0
                && frame.h > 0
                && frame
                    .x
                    .checked_add(frame.w)
                    .is_some_and(|end| end <= doc.width)
                && bottom.is_some_and(
                    |end| frame.unity_rect == [frame.x, doc.height - end, frame.w, frame.h]
                )
                && frame.pivot.iter().all(|v| (0.0..=1.0).contains(v)),
            "Invalid sheet frame"
        );
    }
    let mut actions = HashSet::new();
    for action in &doc.animations {
        ensure!(
            valid_name(&action.name)
                && actions.insert(action.name.as_str())
                && action.fps.is_finite()
                && action.fps > 0.0
                && !action.frames.is_empty()
                && action
                    .frames
                    .iter()
                    .all(|frame| names.contains(frame.as_str())),
            "Invalid sheet animation"
        );
    }
    Ok(doc)
}

pub(super) fn require_new_destinations(root: &Path, destinations: &[String]) -> Result<()> {
    let repo = git2::Repository::open(root)?;
    let tree = repo.head()?.peel_to_tree()?;
    for dest in destinations {
        for relative in [dest.clone(), format!("{dest}.meta")] {
            let (path, normalized) = resolve_in_root(root, &relative)?;
            let mut parent = path.parent().context("Missing asset destination folder")?;
            while parent != root {
                match parent.symlink_metadata() {
                    Ok(info) => ensure!(info.is_dir(), "Invalid asset destination folder"),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
                parent = parent.parent().context("Invalid asset destination")?;
            }
            ensure!(
                relative == normalized
                    && tree
                        .get_path(Path::new(&relative))
                        .is_err_and(|e| e.code() == git2::ErrorCode::NotFound)
                    && path
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                "An asset destination or its Unity metadata already exists. Inspect it in Project."
            );
        }
    }
    Ok(())
}

/// Stage the exact files from a prepared visual preview as one Forge review.
pub fn stage_sprite_sheet(
    root: &Path,
    origin: &Origin,
    atlas: &[u8],
    atlas_sha256: &str,
    manifest: &[u8],
    manifest_sha256: &str,
) -> Result<Pending> {
    ensure!(
        origin
            .source
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("png")),
        "Choose a PNG source in Project"
    );
    let q = open(root)?;
    let base = import::target(&q.root)?.context("A named project branch is required")?;
    ensure!(
        import::recovery::journal(&q.root)?.is_none(),
        "Resolve the earlier import before staging"
    );
    ensure!(
        digest(&read_source(&q.root, &origin.source)?) == origin.sha256,
        "Source changed. Rebuild the sheet before staging."
    );
    ensure!(
        digest(atlas) == atlas_sha256 && digest(manifest) == manifest_sha256,
        "The prepared sheet changed. Rebuild the preview."
    );
    let doc = validate(atlas, manifest)?;
    let sheet = Sheet {
        name: doc.name,
        manifest_sha256: manifest_sha256.into(),
    };
    let rel = sheet.path(origin, atlas_sha256)?;
    let json = rel
        .strip_suffix(".png")
        .context("Invalid atlas name")?
        .to_owned()
        + ".json";
    let kind = AssetKind::Sprite;
    require_new_destinations(
        &q.root,
        &[
            destination_for(kind, SERIES, &rel)?,
            destination_for(kind, SERIES, &json)?,
        ],
    )?;
    require_no_pending(&q, origin, &rel)?;
    let dir = staging_directory(&q.root, &rel)?;
    let atlas_path = q.root.join(&rel);
    let json_path = q.root.join(&json);
    // An interrupted write can be resumed only with both of the same hashes
    // and no recorded pending review. Unrelated or changed files stay in place.
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let expected = if entry.path() == atlas_path {
            atlas_sha256
        } else if entry.path() == json_path {
            manifest_sha256
        } else {
            bail!("Unexpected file in sheet staging. Inspect it before retrying.");
        };
        ensure!(
            entry.file_type()?.is_file()
                && entry.metadata()?.len() <= LIMIT
                && sha256_file(&entry.path())? == expected,
            "The sheet staging folder contains changed bytes"
        );
    }
    for (path, bytes) in [(&atlas_path, atlas), (&json_path, manifest)] {
        if !path.try_exists()? {
            write_staged(&dir, path, bytes)?;
        }
    }
    let report = serde_json::json!({
        "manualVariant": origin,
        (REPORT): sheet,
        "stagedBranch": base.branch,
        "stagedHead": base.head,
        "previous": null,
    });
    let verified = submission_report(&q.root, &rel, &report)?;
    let files = serde_json::from_value::<Vec<IncludedFile>>(verified[IMPORT_FILES].clone())?;
    sheet.verify_companions(&files)?;
    let id = q.db.insert_review_item(
        SERIES,
        None,
        kind,
        kind.owner(),
        &q.root,
        &rel,
        &report,
        false,
        "Sprite sheet and manifest · human approval required",
        &[],
        atlas_sha256,
    )?;
    pending(&q, q.db.review_item(id)?.context("Missing sheet review")?)
}
