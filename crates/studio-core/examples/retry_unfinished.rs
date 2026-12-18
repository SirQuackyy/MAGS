//! Submit a recovery request to the existing scheduler without opening a second Studio.
use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use std::path::Path;
use studio_core::db::Db;
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!((5..=7).contains(&args.len()),
        "usage: retry_unfinished PROJECT IDEA (--preview TASK | REQUEST_ID REVISION [TASK [EVIDENCE_SHA256]])");
    let dir = Path::new(&args[1]).join(".gamedev-studio");
    let path = dir.join("studio.db");
    ensure!(path.is_file(), "Missing project database");
    let idea = &args[2];
    if args[3] == "--preview" {
        ensure!(args.len() == 5, "Specify exactly one task");
        let db = Db::open_read_only(&path)?;
        println!(
            "{}",
            serde_json::to_string(&db.branch_retry_plan(idea, &args[4])?)?
        );
        return Ok(());
    }
    if let Some(hash) = args.get(6) {
        ensure!(
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "Invalid digest"
        );
        let mut file = dir.clone();
        for part in ["recovery-evidence", hash.as_str(), "manifest.json"] {
            file.push(part);
            ensure!(
                !file.symlink_metadata()?.is_symlink(),
                "Evidence may not use symlinks"
            );
        }
        ensure!(
            file.is_file() && file.metadata()?.len() <= 1048576,
            "Invalid evidence file"
        );
        let bytes = std::fs::read(file)?;
        ensure!(
            Sha256::digest(&bytes)
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect::<String>()
                == *hash,
            "Manifest digest mismatch"
        );
        let body: serde_json::Value = serde_json::from_slice(&bytes)?;
        ensure!(
            body["idea"] == idea.as_str() && body["task"] == args[5].as_str(),
            "Evidence belongs to a different task"
        );
    }
    let db = Db::open(&path)?;
    ensure!(!db.manually_paused(idea, None)?, "Manually paused");
    let changed = if let Some(task) = args.get(5) {
        db.retry_failed_branch(
            idea,
            task,
            &args[3],
            &args[4],
            args.get(6).map(String::as_str),
        )?
    } else {
        db.retry_failed_revision(idea, Some((&args[3], &args[4])))?
    };
    ensure!(changed > 0, "No eligible tasks or stale revision");
    println!("Queued {changed} unfinished tasks");
    Ok(())
}
