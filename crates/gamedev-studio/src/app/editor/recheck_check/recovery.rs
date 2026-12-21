//! Only inside fixture()'s new, disconnected Git checkout. Simulate another
//! author, never a merge outcome. The parent sends each measured GPUI click once.
use super::*;
use std::io::Write;
use std::path::Path;

const OTHER: &str = "Project-note.txt";
const DIRTY: &str = "Local-draft.txt";
const DRAFT: &[u8] = b"Keep this unpublished draft.\n";
const INITIAL: &str = "class Limit { public const int Goal = 3; }\n";
const CONFLICT: &str = "class Limit { public const int Goal = 6; }\n";

fn create(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(bytes)?;
    Ok(())
}

fn advance_project(root: &Path, conflict: bool) -> Result<String> {
    let limit = root.join(LIMIT);
    ensure!(
        limit.canonicalize()? == limit
            && fs::read_to_string(&limit)? == if conflict { INITIAL } else { CONFLICT }
    );
    if conflict {
        create(&root.join(OTHER), b"Independent project change.\n")?;
    }
    fs::write(limit, if conflict { CONFLICT } else { INITIAL })?;
    git(root, &["add", "--", LIMIT, OTHER])?;
    git(
        root,
        &[
            "-c",
            "user.name=MAGS",
            "-c",
            "user.email=studio@localhost",
            "commit",
            "-q",
            "-m",
            if conflict {
                "Concurrent project edit"
            } else {
                "Resolve scoring choice, keep project note"
            },
            "--",
            LIMIT,
            OTHER,
        ],
    )?;
    Ok(git(root, &["rev-parse", "HEAD"])?.trim().to_owned())
}

pub(super) fn before_click(
    i: usize,
    studio: &Studio,
    id: &str,
    trace: &Value,
    base: &mut String,
    candidate: &mut String,
) -> Result<()> {
    let root = &studio.paths.root;
    let private = studio.worktrees.path_for(&format!("candidate-{id}"));
    let published = studio.worktrees.path_for(&format!("integration-{id}"));
    let draft = private.join(DIRTY);
    let library = root.join("Library");
    let saved = library.join(DIRTY);
    let meta = |name: &str| studio.db.meta_get(&format!("{name}:{id}"));
    let old_base = base.clone();
    ensure!(
        root.canonicalize()? == *root
            && root.join(".mags-disposable").is_file()
            && private.canonicalize()? == private
            && private.starts_with(root)
            && published.canonicalize()? == published
            && published.starts_with(root)
            && git(root, &["remote"])?.is_empty()
            && git(root, &["symbolic-ref", "--short", "HEAD"])?.trim() == "main"
            && git(root, &["status", "--porcelain", "--untracked-files=no"])?.is_empty()
            && studio.main_merge_commit(id).is_none()
            && meta("merge-recheck")?.is_none(),
        "wrong checkout, unexpected changes or premature merge"
    );
    let green = git(&published, &["rev-parse", "HEAD"])?.trim().to_owned();
    ensure!(
        trace["files"] == json!([LIMIT, TALLY])
            && trace["head"] == green
            && git(&private, &["rev-parse", "HEAD"])?.trim() == green
            && git(
                &published,
                &["status", "--porcelain", "--untracked-files=all"]
            )?
            .is_empty(),
        "the last reviewed integration was displaced"
    );
    let mut evidence = Value::Null;
    if i == 0 || i == 4 {
        let t = if i == 0 {
            studio.checked_merge_target(id)?
        } else {
            checked(studio, id)?
        };
        ensure!(
            t.base == old_base
                && t.branch == "main"
                && t.head == green
                && trace["base"] == old_base
                && trace["available"] == true
                && trace["retry"] == false
                && trace["destination"]
                    == json!({"branch":"main","base":old_base,"head":green,"checked":t.checked_ms})
                && meta("merge-blocked")?.is_none()
        );
        if i == 0 {
            // The old button is already painted. Its handler must check again.
            *base = advance_project(root, true)?;
            ensure!(studio.checked_merge_target(id).is_err() && old_base != *base);
        } else {
            ensure!(fs::read(&saved)? == DRAFT && !draft.try_exists()?);
            *candidate = t.head;
        }
    } else {
        ensure!(
            trace["available"] == false
                && trace["retry"] == true
                && trace["destination"].is_null()
                && studio.checked_merge_target(id).is_err()
        );
        if i == 1 {
            ensure!(
                trace["failure"] == "moved"
                    && meta("merge-blocked")?.is_none()
                    && meta("merge-done")?.is_some(),
                "stale Merge did not refuse the moved branch"
            );
        } else {
            let reason =
                meta("merge-blocked")?.ok_or_else(|| anyhow::anyhow!("missing failed check"))?;
            let rows: Value = serde_json::from_str(
                &meta("merge-evidence")?.ok_or_else(|| anyhow::anyhow!("missing gate evidence"))?,
            )?;
            let (cause, gate) = if i == 2 {
                ("conflict", "conflicts")
            } else {
                ("dirty", "integration")
            };
            let row = json!({"gate":gate,"state":"blocked","count":1});
            ensure!(
                trace["failure"] == cause
                    && meta("merge-done")?.is_none()
                    && meta("phone-merge-pin")?.is_none()
                    && rows["binding"] == studio_core::golden::sha256_hex(reason.as_bytes())
                    && rows["rows"]
                        .as_array()
                        .is_some_and(|list| list.contains(&row)),
                "the requested check did not fail closed"
            );
            evidence = json!({"gate":row, "checked":rows["checked"]});
            if i == 2 {
                ensure!(
                    reason.contains("project-base")
                        && reason.contains(LIMIT)
                        && rows["pin"] == serde_json::to_string(&("main", &old_base, &green))?
                );
                *base = advance_project(root, false)?;
                create(&draft, DRAFT)?;
            } else {
                ensure!(
                    i == 3
                        && reason.contains("Save changes in the candidate checkout")
                        && draft.canonicalize()? == draft
                        && fs::read(&draft)? == DRAFT
                );
                fs::create_dir_all(&library)?;
                ensure!(library.canonicalize()? == library);
                // Retain the untracked bytes outside the candidate before retrying.
                ensure!(fs::symlink_metadata(&saved)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound));
                fs::rename(&draft, &saved)?;
                ensure!(fs::read(&saved)? == DRAFT);
            }
        }
    }
    println!(
        "MAGS_CHECK_RECOVERY {}",
        json!({"index":i,"before":old_base,
        "after":base,"published":green,"blocked":evidence})
    );
    Ok(())
}
