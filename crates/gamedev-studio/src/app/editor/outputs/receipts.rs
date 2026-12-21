//! Show the persisted decision separately from the bytes visible today.
//! History for legacy/phone rows can be valid without a desktop Git receipt.
use super::*;
use super::file_report::Selection;
use std::io::Write;
use studio_core::review_diff::{revision_media, REVIEW_MEDIA_LIMIT};
use std::collections::HashMap;
use studio_core::db::Db;
use studio_core::review::ImportFailure;

type Saved = HashMap<i64, ImportReceipt>;
pub(super) const UNKNOWN: &str = "Decision unconfirmed. Refresh history before retrying.";

pub(super) fn message(error: &anyhow::Error) -> String {
    error
        .downcast_ref::<ImportFailure>()
        .map(ToString::to_string)
        .unwrap_or_else(|| UNKNOWN.to_owned())
}

pub(super) fn read(db: Option<&Db>, rows: &[ReviewItem]) -> Saved {
    let Some(db) = db else { return Saved::new() };
    rows.iter()
        .filter_map(|r| {
            let receipt = ImportReceipt::read(db, r).ok()??;
            Some((r.id, receipt))
        })
        .collect()
}

pub(super) fn inspect_selection(
    item: &Item,
    receipt: Option<&ImportReceipt>,
    follow_archive: bool,
    active: impl Fn() -> bool,
) -> Result<Selection> {
    let Some(receipt) = receipt else {
        return file_report::inspect_selection(item, active);
    };
    if follow_archive {
        return inspect_archive(item, receipt, &active);
    }
    let current = file_report::inspect_selection(item, &active);
    let needs_archive = match &current {
        Ok(Selection::Loaded(file)) => file.caption.as_deref() == Some(RECORDED_MEDIA_UNAVAILABLE),
        _ => true,
    };
    if !active() || !needs_archive {
        return current;
    }
    match inspect_archive(item, receipt, &active) {
        Ok(archived) => Ok(archived),
        // A media failure must not hide a verified working file's details.
        Err(_) if matches!(&current, Ok(Selection::Loaded(_))) => current,
        Err(error) => Err(error),
    }
}

fn inspect_archive(
    item: &Item,
    receipt: &ImportReceipt,
    active: &impl Fn() -> bool,
) -> Result<Selection> {
    ensure!(active(), "Selection changed");
    let row = item.review.as_deref().context("Missing import revision")?;
    ensure!(item.root == row.worktree, "Wrong role checkout");
    receipt.verify_commit(row)?;
    let primary = Path::new(&receipt.destination);
    let included = studio_core::review::included_files(row)?;
    ensure!(receipt.files == included.len() + 1, "Import files do not match the receipt");
    let selected = if item.rel == primary {
        None
    } else {
        Some(included.iter().find(|file| primary.with_file_name(&file.name) == item.rel)
            .context("The file is outside the imported set")?)
    };
    let dir = tempfile::Builder::new().prefix("mags-import-preview-").tempdir()?;
    let root = dir.path().canonicalize()?;
    let mut budget = REVIEW_MEDIA_LIMIT;
    let mut save = |path: &Path, sha: &str, bytes: Option<u64>| -> Result<()> {
        ensure!(active(), "Selection changed");
        if let Some(bytes) = bytes {
            ensure!(bytes <= budget, "Committed preview exceeds the review size limit");
        }
        let data = revision_media(&item.root, &receipt.commit, path, None, None, budget)?;
        let actual_sha = Sha256::digest(&data).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        ensure!(
            bytes.is_none_or(|expected| expected == data.len() as u64) && actual_sha == sha,
            "Committed file does not match the reviewed digest"
        );
        ensure!(active(), "Selection changed");
        budget -= data.len() as u64;
        let target = root.join(path);
        std::fs::create_dir_all(target.parent().context("Missing archive folder")?)?;
        std::fs::OpenOptions::new().write(true).create_new(true).open(target)?.write_all(&data)?;
        Ok(())
    };
    let (sha, size) = selected.map_or((receipt.sha256.as_str(), None), |f| (f.sha256.as_str(), Some(f.bytes)));
    save(&item.rel, sha, size)?;
    if matches!(item.extension().as_str(), "glb" | "gltf" | "fbx") {
        for file in &included {
            let relative = primary.with_file_name(&file.name);
            if relative != item.rel {
                save(&relative, &file.sha256, Some(file.bytes))?;
            }
        }
    }
    let mut review = row.clone();
    review.worktree = root.clone();
    let snapshot = Item {
        root,
        review: Some(Box::new(review)),
        ..item.clone()
    };
    ensure!(active(), "Selection changed");
    let mut loaded = inspect_active(&snapshot, active)?;
    loaded.archive = Some(dir);
    Ok(Selection::Loaded(loaded))
}

impl Browser {
    pub(super) fn latest_receipt(&self) -> Option<(&Item, &ImportReceipt)> {
        let receipt = self
            .latest_import
            .and_then(|id| self.receipts.get(&id))
            .or_else(|| self.receipts.values().max_by_key(|r| (r.recorded_ms, r.id)))?;
        let item = self.files.iter().find(|it| {
            it.id() == Some(receipt.id)
                && it
                    .review
                    .as_ref()
                    .is_some_and(|row| row.status == ReviewStatus::Imported)
        })?;
        Some((item, receipt))
    }
}

pub(super) fn shortcut(it: &Item, receipt: &ImportReceipt) -> gpui::Stateful<Div> {
    col()
        .id("open-import-receipt")
        .flex_none()
        .px_2()
        .py_2()
        .gap_1()
        .bg(rgb(0x1b3337))
        .cursor_pointer()
        .hover(|d| d.bg(rgb(0x274650)))
        .child(
            row()
                .child(div().text_color(rgb(OK)).child("Last import"))
                .child(div().flex_1())
                .child(label(receipt.commit.chars().take(8).collect::<String>())),
        )
        .child(div().truncate().child(format!("›  {}", it.name())))
}

pub(super) fn details(
    receipt: &ImportReceipt,
    loaded: Option<&Loaded>,
    cx: &mut Context<StudioApp>,
) -> Div {
    let commit = receipt.commit.clone();
    let short = |s: &str| s.chars().take(10).collect::<String>();
    col()
        .flex_none()
        .p_2()
        .gap_1()
        .rounded_md()
        .bg(rgb(0x202e3d))
        .child(
            row()
                .child(div().text_color(rgb(0x9ec9ff)).child("Import receipt"))
                .child(div().flex_1())
                .child(label(format!("#{}  ·  r{}", receipt.id, receipt.revision))),
        )
        .child(div().truncate().child(receipt.branch.clone()))
        .child(format!(
            "{}  →  {}",
            short(&receipt.parent),
            short(&receipt.commit)
        ))
        .child(label(format!(
            "{} files  ·  {} replaced",
            receipt.files, receipt.replaced
        )))
        .child(match loaded {
            Some(l) if l.archive.is_some() => div()
                .text_color(rgb(OK))
                .child("Committed copy matches receipt"),
            Some(l) if l.sha == receipt.sha256 => div()
                .text_color(rgb(OK))
                .child("Primary file matches receipt"),
            Some(_) => div()
                .text_color(rgb(WARN))
                .child("Primary file has changed"),
            None => label("Current file unverified"),
        })
        .child(row().child(
            tool("copy-receipt", "Copy commit SHA", false).on_click(cx.listener(
                move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(commit.clone()));
                },
            )),
        ))
}

// The native input lab consumes only an exported snapshot from a new local
// test repository. No commands, database writes or decisions occur in GPUI.
#[cfg(debug_assertions)]
pub(super) fn fixture(root: &Path) -> Result<(Vec<ReviewItem>, Saved)> {
    let file = root.join(".mags-receipt.json");
    ensure!(
        root.join(".mags-disposable").is_file()
            && !root.join("ProjectSettings").exists()
            && file.symlink_metadata()?.is_file()
            && file.metadata()?.len() < 65536,
        "Not a receipt lab"
    );
    let (row, receipt): (ReviewItem, ImportReceipt) =
        serde_json::from_slice(&std::fs::read(file)?)?;
    ensure!(
        row.worktree.canonicalize()? == root
            && row.status == ReviewStatus::Imported
            && receipt.matches(&row),
        "Invalid receipt fixture"
    );
    let pending = review_fixture(root)?;
    ensure!(row.id != pending.id, "Duplicate fixture");
    Ok((vec![pending, row], HashMap::from([(receipt.id, receipt)])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::{review, worktree::git};

    #[test]
    fn archive_recovers_exact_commit_and_included_file_without_restoring_checkout() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        git(&root, &["init", "-q", "--template=", "-b", "main"])?;
        git(&root, &["config", "user.name", "Preview Fixture"])?;
        git(&root, &["config", "user.email", "fixture@example.invalid"])?;
        git(&root, &["commit", "--allow-empty", "-qm", "Base"])?;
        let rel = "_Staging/pier/sprites/beacon.png";
        let stage = root.join(rel);
        std::fs::create_dir_all(stage.parent().unwrap())?;
        image::RgbaImage::from_pixel(3, 4, image::Rgba([21, 32, 43, 255])).save(&stage)?;
        std::fs::write(stage.with_file_name("beacon.license.json"), b"{\"license\":\"CC0\"}")?;
        let original = std::fs::read(&stage)?;
        let digest = review::sha256_file(&stage)?;
        let db = Db::open_in_memory()?;
        let id = db.insert_review_item(
            "pier", None, AssetKind::Sprite, studio_core::Role::UiDesign2d, &root, rel,
            &serde_json::json!({}), true, "", &[], &digest,
        )?;
        let (row, dest) = review::accept(&db, id)?;
        let receipt = ImportReceipt::read(&db, &row)?.unwrap();
        let item = Item {
            root: root.clone(),
            rel: dest.into(),
            source: "Review",
            review: Some(Box::new(row.clone())),
            expected_sha: None,
        };
        let current = inspect_selection(&item, Some(&receipt), false, || true)?;
        assert!(matches!(current, Selection::Loaded(file) if file.archive.is_none()));

        let mut changed = original.clone();
        changed[0] ^= 1;
        std::fs::write(root.join(&item.rel), &changed)?;
        let archived = inspect_selection(&item, Some(&receipt), false, || true)?;
        let Selection::Loaded(archived) = archived else { panic!("Missing archived output") };
        assert!(archived.archive.is_some() && archived.photo.is_some());
        assert_eq!(std::fs::read(&archived.path)?, original);
        assert_eq!(std::fs::read(root.join(&item.rel))?, changed);
        let private_path = archived.path.clone();
        drop(archived);
        assert!(!private_path.exists());

        let attachment = item.attachment(&review::included_files(&row)?[0]);
        std::fs::remove_file(root.join(&attachment.rel))?;
        let archived = inspect_selection(&attachment, Some(&receipt), true, || true)?;
        assert!(matches!(archived, Selection::Loaded(file)
            if file.archive.is_some() && file.json_report.is_some()));
        assert!(!root.join(&attachment.rel).exists());

        let mut wrong = receipt.clone();
        wrong.parent = "a".repeat(40);
        assert!(inspect_selection(&item, Some(&wrong), false, || true).is_err());
        assert!(inspect_selection(&item, Some(&receipt), true, || false).is_err());
        assert_eq!(git(&root, &["rev-parse", "HEAD"])?.trim(), receipt.commit);
        Ok(())
    }
}
