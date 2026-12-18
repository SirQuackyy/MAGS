//! Explicit operator recovery for a rejected staging evidence review.
//! Does not run a worker, alter a blueprint or accept a repair.
use anyhow::{ensure, Result};
use std::path::Path;
use studio_core::db::Db;
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!(
        matches!(args.len(), 5 | 6),
        "usage: retry_evidence_review PROJECT IDEA REVIEW (--preview | TICKET REVISION)"
    );
    let root = Path::new(&args[1]);
    let path = root.join(".gamedev-studio/studio.db");
    ensure!(path.is_file(), "Missing project database");
    let repo = git2::Repository::open(root)?;
    let (db, apply) = if args.len() == 5 {
        ensure!(args[4] == "--preview", "Expected --preview");
        (Db::open_read_only(&path)?, None)
    } else {
        ensure!(
            args[4] != "--preview" && args[5].len() == 64,
            "Use the current preview digest"
        );
        (Db::open(&path)?, Some((args[4].as_str(), args[5].as_str())))
    };
    println!(
        "{}",
        db.retry_evidence_review(&repo, &args[2], &args[3], apply)?
    );
    Ok(())
}
