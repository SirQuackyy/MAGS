//! Standalone check of the production scan budgets on a real filesystem.
//! Run explicitly so ordinary Cargo tests do not create 100,001 directory entries.
#[path = "../../crates/gamedev-studio/src/app/editor/outputs/index.rs"]
mod index;

use std::{env, fs, path::PathBuf, time::Instant};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("Unable to remove the disposable index test directory: {error}");
        }
    }
}

fn main() -> std::io::Result<()> {
    let root = env::temp_dir()
        .canonicalize()?
        .join(format!("mags-index-{}", std::process::id()));
    // Never open or recursively remove a directory that already existed.
    fs::create_dir(&root)?;
    let _scratch = Scratch(root.clone());
    let assets = root.join("Assets");
    fs::create_dir(&assets)?;
    let check = |count, partial, budget| {
        let start = Instant::now();
        let result = index::scan(&root, &[("Assets", "Project")], budget, || true).unwrap();
        println!(
            "{} indexed, partial={}, elapsed={:?}",
            result.paths.len(),
            result.partial,
            start.elapsed()
        );
        assert_eq!(result.paths.len(), count);
        assert_eq!(result.partial, partial);
        assert!(result.paths.windows(2).all(|pair| pair[0].1 < pair[1].1));
    };
    let budget = index::PROJECT;
    for i in 0..budget.files {
        fs::write(assets.join(format!("{i:05}.txt")), [])?;
    }
    check(budget.files, false, budget);
    check(index::REVIEW.files, true, index::REVIEW);
    let extra = assets.join("extra.txt");
    fs::write(&extra, [])?;
    check(budget.files, true, budget);
    fs::remove_file(extra)?;
    for i in 0..budget.entries - budget.files {
        fs::write(assets.join(format!("{i:05}.meta")), [])?;
    }
    check(budget.files, false, budget);
    fs::write(assets.join("extra.meta"), [])?;
    let result = index::scan(&root, &[("Assets", "Project")], budget, || true).unwrap();
    assert!(result.partial);
    assert!(result.paths.len() <= budget.files);
    println!(
        "{} entries correctly flagged as partial",
        budget.entries + 1
    );
    Ok(())
}
