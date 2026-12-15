//! Prepare the offline GPUI receipt input lab from a marked sample folder.
//! The output directory must not exist. No Studio, agent or Unity is started.
use anyhow::{ensure, Context, Result};
use std::{fs, path::PathBuf};
use studio_core::{blueprint::AssetKind, db::Db, review, worktree::git};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let source = args
        .next()
        .context("Missing sample directory")?
        .canonicalize()?;
    let dest = args.next().context("Missing output directory")?;
    ensure!(
        args.next().is_none()
            && source.join(".mags-disposable").is_file()
            && !source.join("ProjectSettings").exists(),
        "Expected a disposable sample"
    );
    ensure!(
        git2::Repository::discover(dest.parent().context("Missing parent")?).is_err(),
        "Choose a location outside any checkout"
    );
    fs::create_dir(&dest)?;
    let root = dest.canonicalize()?;
    let model = "_Staging/pier/models/Lantern.glb";
    let sprite = "_Staging/pier/sprites/Beacon.png";
    let previous = "Assets/_Project/Art/Sprites/pier/Beacon.png";
    for (from, to) in [
        (model, model),
        (
            "_Staging/pier/models/Lantern_reference.png",
            "_Staging/pier/models/Lantern_reference.png",
        ),
        (
            "_Staging/pier/models/Lantern_sound.wav",
            "_Staging/pier/models/Lantern_sound.wav",
        ),
        ("Assets/01  Pier before.png", previous),
        ("Assets/02  Beacon lit.png", sprite),
        (
            "Assets/01  Pier before.png",
            "_Staging/pier/sprites/Beacon_reference.png",
        ),
    ] {
        let input = source.join(from);
        ensure!(
            input.canonicalize()?.starts_with(&source) && input.symlink_metadata()?.is_file(),
            "Unsafe input"
        );
        let target = root.join(to);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::copy(input, target)?;
    }
    git(&root, &["init", "-q", "-b", "art/beacon"])?;
    fs::write(root.join(".gitignore"), "/_Staging/\n/.mags-*\n")?;
    fs::write(root.join(".mags-disposable"), "Offline review lab\n")?;
    git(&root, &["add", "--", "Assets", ".gitignore"])?;
    git(
        &root,
        &[
            "-c",
            "user.name=MAGS Lab",
            "-c",
            "user.email=lab@example.invalid",
            "commit",
            "-q",
            "-m",
            "Original artwork",
        ],
    )?;
    let database = root.join(".mags-lab.sqlite");
    let db = Db::open(&database)?;
    let add = |name: &str, rel: &str, kind: AssetKind| -> Result<i64> {
        db.insert_review_item(
            "pier",
            Some(name),
            kind,
            kind.owner(),
            &root,
            rel,
            &serde_json::json!({}),
            false,
            "Offline lab. No Unity import checks were run.",
            &[],
            &review::sha256_file(&root.join(rel))?,
        )
    };
    add("lamp", model, AssetKind::Model)?;
    let id = add("beacon", sprite, AssetKind::Sprite)?;
    let item = db.review_item(id)?.context("Missing sample")?;
    review::accept_compared(&db, id, &review::import_plan(&item)?)?;
    drop(db);
    let reopened = Db::open(&database)?;
    let row = reopened.review_item(id)?.context("Lost row")?;
    let receipt = review::ImportReceipt::read(&reopened, &row)?.context("Lost receipt")?;
    ensure!(
        receipt.commit == git(&root, &["rev-parse", "HEAD"])?.trim()
            && receipt.sha256 == review::sha256_file(&root.join(previous))?
            && receipt.files == 2
            && receipt.replaced == 1
            && git(&root, &["status", "--porcelain"])?.is_empty(),
        "Import verification failed"
    );
    println!(
        "Reviewed {} files, {} replacement, {} → {}",
        receipt.files, receipt.replaced, receipt.parent, receipt.commit
    );
    fs::write(
        root.join(".mags-receipt.json"),
        serde_json::to_vec(&(row, receipt))?,
    )?;
    Ok(())
}
