//! An offer is an exact, transient description of a pending task or role asset.
//! The adapter relays it, but only the engine can re-check and import it.
use crate::db::{Db, ReviewItem, ReviewStatus};
use crate::review::{destination_for, sha256_file, verify_included_files};
use crate::worktree::{git, role_branch};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    path: String,
    hash: String,
    size: u64,
    destination: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Offer<'a> {
    #[serde(skip)]
    branch: String,
    id: String,
    revision: i64,
    idea: &'a str,
    role: &'a str,
    kind: crate::blueprint::AssetKind,
    asset_id: &'a Option<String>,
    head: String,
    notes: &'a str,
    feedback: &'a Option<String>,
    report: &'a serde_json::Value,
    files: Vec<Attachment>,
}

fn regular(path: &Path) -> Result<u64> {
    let info = std::fs::symlink_metadata(path)?;
    ensure!(
        info.is_file() && path.canonicalize()? == path,
        "Linked or missing asset"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(info.nlink() == 1, "Linked asset");
    }
    Ok(info.len())
}

// Check the durable assignment again inside the decision transaction. Never
// infer ownership from a client-provided branch or a worktree name alone.
pub(crate) fn assigned(c: &rusqlite::Connection, item: &ReviewItem) -> rusqlite::Result<bool> {
    let idea = &item.idea_id;
    let role = item.role.dir();
    let name = item
        .worktree
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("");
    let bound: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key='plan-v1:'||?1)",
        [idea],
        |r| r.get(0),
    )?;
    let legacy = name == format!("{role}-{idea}");
    if !bound && legacy {
        return Ok(true);
    }
    let mut st = c.prepare(
        "SELECT t.task_id,m.value,i.value FROM tasks t
        LEFT JOIN meta m ON m.key='task-tree:'||t.idea_id||':'||t.task_id
        LEFT JOIN meta i ON i.key='inputs-v1:'||t.idea_id||':'||t.task_id
        WHERE t.idea_id=?1 AND t.role=?2 AND t.status IN ('running','awaiting-review')",
    )?;
    let mut rows = st.query(rusqlite::params![idea, role])?;
    while let Some(row) = rows.next()? {
        let task: String = row.get(0)?;
        let tree: Option<String> = row.get(1)?;
        if match tree {
            Some(t) => {
                t != name
                    || t != crate::worktree::WorktreeManager::task_name(idea, item.role, &task)
            }
            None => !legacy,
        } {
            continue;
        }
        if !bound {
            return Ok(true);
        }
        let raw: Option<String> = row.get(2)?;
        if let (Some(id), Some(input)) = (
            &item.asset_id,
            raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()),
        ) {
            if input["task"] == task
                && input["outputs"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(id)))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn checked<'a>(root: &Path, item: &'a ReviewItem) -> Result<Offer<'a>> {
    ensure!(
        item.status == ReviewStatus::Pending && item.auto_pass && item.revision > 0 && item.id > 0,
        "Asset is not awaiting approval"
    );
    let idea = &item.idea_id;
    ensure!(
        !idea.is_empty()
            && idea.len() <= 96
            && idea
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "Invalid idea"
    );
    let root = root.canonicalize()?;
    let name = item
        .worktree
        .file_name()
        .and_then(|v| v.to_str())
        .context("Missing worktree")?;
    let branch = if name == format!("{}-{idea}", item.role.dir()) {
        role_branch(idea, item.role)
    } else {
        let suffix = name
            .strip_prefix(&format!("{}-task-", item.role.dir()))
            .context("Wrong asset role")?;
        ensure!(
            suffix.len() == 24 && suffix.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid task checkout"
        );
        format!("studio/{idea}/{name}")
    };
    let wt = root.join("worktrees").join(name);
    ensure!(
        item.worktree.canonicalize()? == wt && wt.canonicalize()? == wt,
        "Review on the owning Mac"
    );
    let repo = git2::Repository::open(&wt)?;
    ensure!(
        repo.is_worktree()
            && repo.path().canonicalize()?.parent() == Some(root.join(".git/worktrees").as_path())
            && repo.state() == git2::RepositoryState::Clean
            && repo.head()?.shorthand()? == branch,
        "Wrong worktree or branch"
    );
    crate::review::require_clear(item)?;
    let head = repo.head()?.peel_to_commit()?.id().to_string();
    let mut files = vec![];
    let mut total = 0;
    let src = wt.join(&item.path);
    ensure!(item.path.split('/').all(portable), "Unsafe staged path");
    destination_for(item.kind, idea, &item.path)?;
    regular(&src)?;
    // The original submission fixes the group before either client sees it.
    // A fresh offer cannot retroactively approve new or changed neighbors.
    let companions: Vec<_> = verify_included_files(item)?
        .into_iter()
        .map(|file| src.with_file_name(file.name))
        .collect();
    ensure!(companions.len() < 32, "Review this group on the Mac");
    let mut seen = std::collections::HashSet::new();
    for path in std::iter::once(src).chain(companions) {
        let rel = path
            .strip_prefix(&wt)?
            .to_str()
            .context("Invalid relative path")?
            .replace('\\', "/");
        ensure!(
            rel.split('/').all(portable) && rel.len() <= 440 && seen.insert(rel.to_lowercase()),
            "Invalid or ambiguous sidecar"
        );
        let ext = path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            matches!(
                ext.as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "tga"
                    | "tif"
                    | "tiff"
                    | "webp"
                    | "gif"
                    | "exr"
                    | "hdr"
                    | "psd"
                    | "svg"
                    | "wav"
                    | "ogg"
                    | "opus"
                    | "aiff"
                    | "flac"
                    | "mp3"
                    | "m4a"
                    | "mid"
                    | "midi"
                    | "fbx"
                    | "obj"
                    | "mtl"
                    | "glb"
                    | "gltf"
                    | "usdz"
                    | "dae"
                    | "json"
                    | "uss"
                    | "uxml"
                    | "mp4"
                    | "mov"
            ),
            "Review this file type on the Mac"
        );
        let size = regular(&path)?;
        total += size;
        ensure!(
            size > 0 && total <= 268435456,
            "Review this asset on the Mac"
        );
        let destination = destination_for(item.kind, idea, &rel)?;
        let dest = wt.join(&destination);
        for dir in dest.parent().unwrap().ancestors().take_while(|p| *p != wt) {
            if dir != wt.join("Assets") {
                let folder_meta = format!(
                    "{}.meta",
                    dir.strip_prefix(&wt)?
                        .to_str()
                        .context("Invalid folder")?
                        .replace('\\', "/")
                );
                let path = wt.join(&folder_meta);
                if std::fs::symlink_metadata(&path).is_ok() {
                    regular(&path)?;
                } else {
                    ensure!(
                        repo.index()?.get_path(Path::new(&folder_meta), 0).is_none()
                            && repo
                                .head()?
                                .peel_to_tree()?
                                .get_path(Path::new(&folder_meta))
                                .is_err(),
                        "Folder metadata was removed"
                    );
                }
            }
            if let Ok(meta) = std::fs::symlink_metadata(dir) {
                ensure!(
                    meta.is_dir() && dir.canonicalize()? == dir,
                    "Unsafe import folder"
                );
            }
        }
        for out in [&destination, &format!("{destination}.meta")] {
            ensure!(
                std::fs::symlink_metadata(wt.join(out)).is_err()
                    && repo.index()?.get_path(Path::new(out), 0).is_none()
                    && repo
                        .head()?
                        .peel_to_tree()?
                        .get_path(Path::new(out))
                        .is_err(),
                "Import would replace an existing asset"
            );
        }
        // The reviewed source remains recoverable until the commit succeeds.
        ensure!(
            repo.index()?.get_path(Path::new(&rel), 0).is_none(),
            "Tracked staging file requires Mac review"
        );
        let hash = sha256_file(&path)?;
        if files.is_empty() {
            ensure!(hash == item.sha256, "Staged bytes changed")
        }
        files.push(Attachment {
            path: rel,
            hash,
            size,
            destination,
        });
    }
    Ok(Offer {
        branch,
        id: item.id.to_string(),
        revision: item.revision,
        idea,
        role: item.role.dir(),
        kind: item.kind,
        asset_id: &item.asset_id,
        head,
        notes: &item.notes,
        feedback: &item.feedback,
        report: &item.auto_report,
        files,
    })
}

fn portable(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && !part.ends_with(['.', ' '])
        && !part
            .chars()
            .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
}

pub(crate) fn offer(root: &Path, item: &ReviewItem) -> Result<String> {
    let body = serde_json::to_string(&checked(root, item)?)?;
    ensure!(body.len() <= 16000, "Large review requires the Mac");
    Ok(body)
}

pub fn pending(root: &Path, db: &Db) -> serde_json::Value {
    let Ok(items) = db.review_items(Some(ReviewStatus::Pending)) else {
        return serde_json::Value::Null;
    };
    let mut remaining = 32000usize;
    let mut offered = vec![];
    let mut local = 0usize;
    for item in &items {
        if offered.len() < 12 && db.with(|c| assigned(c, item)).unwrap_or(false) {
            if let Ok(body) = offer(root, item) {
                let size = serde_json::to_vec(&body).unwrap_or_default().len() + 100;
                if size <= remaining {
                    remaining -= size;
                    offered.push(serde_json::json!({"id":item.id.to_string(),"body":body}));
                    continue;
                }
            }
        }
        local += 1;
    }
    serde_json::json!({"items":offered,"local":local})
}

pub(crate) fn digest(body: &str) -> String {
    Sha256::digest(body.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// Import exactly the advertised files, plus deterministic Unity metadata.
// No directory-wide git add, implicit sidecar rediscovery, or destination overwrite.
pub(crate) fn import(root: &Path, item: &ReviewItem, expected: &str) -> Result<String> {
    use std::io::Write;
    let plan = checked(root, item)?;
    ensure!(
        digest(&serde_json::to_string(&plan)?) == expected,
        "Asset changed during review"
    );
    let wt = item.worktree.canonicalize()?;
    let mut created: Vec<(String, String)> = vec![];
    let mut staged = false;
    let write = |rel: &str, data: &[u8], created: &mut Vec<(String, String)>| -> Result<()> {
        let p = wt.join(rel);
        let dir = p.parent().context("Missing import folder")?;
        ensure!(dir.canonicalize()? == dir, "Unsafe import folder");
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&p)?;
        if let Err(e) = file.write_all(data).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&p);
            return Err(e.into());
        }
        let hash = Sha256::digest(data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        created.push((rel.to_owned(), hash));
        Ok(())
    };
    let result = (|| -> Result<()> {
        for f in &plan.files {
            let src = wt.join(&f.path);
            ensure!(regular(&src)? == f.size, "File changed after approval");
            let data = std::fs::read(&src)?;
            ensure!(
                Sha256::digest(&data)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
                    == f.hash,
                "File changed after approval"
            );
            let mut folder = wt.clone();
            for part in Path::new(&f.destination).parent().unwrap().components() {
                folder.push(part);
                if !folder.exists() {
                    std::fs::create_dir(&folder)?;
                }
                ensure!(
                    folder.is_dir() && folder.canonicalize()? == folder,
                    "Unsafe asset folder"
                );
                let rel = folder
                    .strip_prefix(&wt)?
                    .to_str()
                    .context("Invalid folder")?
                    .replace('\\', "/");
                if rel != "Assets" {
                    let meta = format!("{rel}.meta");
                    if !wt.join(&meta).exists() {
                        let guid = crate::unity_meta::deterministic_guid(&rel);
                        write(
                            &meta,
                            crate::unity_meta::meta_for_folder(&guid).as_bytes(),
                            &mut created,
                        )?;
                    }
                }
            }
            write(&f.destination, &data, &mut created)?;
            let guid = crate::unity_meta::deterministic_guid(&f.destination);
            write(
                &format!("{}.meta", f.destination),
                crate::unity_meta::meta_for_file(&guid).as_bytes(),
                &mut created,
            )?;
        }
        let names = created.iter().map(|v| v.0.as_str()).collect::<Vec<_>>();
        let verify = || -> Result<()> {
            ensure!(
                git(&wt, &["rev-parse", "HEAD"])?.trim() == plan.head
                    && git(&wt, &["symbolic-ref", "--short", "HEAD"])?.trim() == plan.branch,
                "The role branch changed"
            );
            for (name, hash) in &created {
                let path = wt.join(name);
                regular(&path)?;
                ensure!(sha256_file(&path)? == *hash, "Changed during import");
            }
            Ok(())
        };
        verify()?;
        let mut add = vec!["--literal-pathspecs", "add", "--"];
        add.extend_from_slice(&names);
        git(&wt, &add)?;
        staged = true;
        verify()?;
        let message = format!(
            "Import reviewed {} for {} (review #{})",
            plan.files[0].destination, item.idea_id, item.id
        );
        let mut commit = vec![
            "--literal-pathspecs",
            "-c",
            "user.name=MAGS",
            "-c",
            "user.email=studio@localhost",
            "commit",
            "--only",
            "-q",
            "-m",
            &message,
            "--",
        ];
        commit.extend_from_slice(&names);
        git(&wt, &commit)?;
        Ok(())
    })();
    if let Err(e) = result {
        if git(&wt, &["rev-parse", "HEAD"]).is_ok_and(|v| v.trim() == plan.head) {
            if staged {
                let mut reset = vec!["--literal-pathspecs", "reset", "-q", "HEAD", "--"];
                reset.extend(created.iter().map(|v| v.0.as_str()));
                let _ = git(&wt, &reset);
            }
            for (name, hash) in created.iter().rev() {
                let path = wt.join(name);
                if regular(&path).is_ok() && sha256_file(&path).as_ref().ok() == Some(hash) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        return Err(e);
    }
    for f in &plan.files {
        let path = wt.join(&f.path);
        if regular(&path).is_ok() && sha256_file(&path).as_ref().ok() == Some(&f.hash) {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(plan.files[0].destination.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::ReviewDecision;
    use crate::{
        blueprint::AssetKind,
        roles::Role,
        worktree::{tests::init_repo, WorktreeManager},
    };
    use std::path::PathBuf;
    const IDEA: &str = "idea-0031-basket";
    const STAGED: &str = "_Staging/idea-0031-basket/models/props/Basket.glb";
    const TEXTURE: &str = "_Staging/idea-0031-basket/models/props/Basket_Base.png";
    const DEST: &str = "Assets/_Project/Art/Models/idea-0031-basket/props/Basket.glb";
    fn fixture() -> (tempfile::TempDir, PathBuf, Db, i64, String) {
        let dir = init_repo();
        let manager = WorktreeManager::new(dir.path());
        manager.ensure_integration_branch(IDEA).unwrap();
        let wt = manager.ensure(Role::Modeling3d, IDEA).unwrap().path;
        std::fs::create_dir_all(wt.join(STAGED).parent().unwrap()).unwrap();
        std::fs::write(wt.join(STAGED), b"model").unwrap();
        std::fs::write(wt.join(TEXTURE), b"texture").unwrap();
        let db = Db::open_in_memory().unwrap();
        let id = db
            .insert_review_item(
                IDEA,
                Some("basket"),
                AssetKind::Model,
                Role::Modeling3d,
                &wt,
                STAGED,
                &serde_json::json!({"triangles":23}),
                true,
                "Green orchard basket",
                &[],
                &sha256_file(&wt.join(STAGED)).unwrap(),
            )
            .unwrap();
        let raw = offer(dir.path(), &db.review_item(id).unwrap().unwrap()).unwrap();
        assert!(raw.contains(TEXTURE) && raw.contains(DEST) && !raw.contains("/Users/"));
        (dir, wt, db, id, digest(&raw))
    }
    #[test]
    fn a_refreshed_offer_cannot_add_or_replace_unsubmitted_bytes() {
        let (dir, wt, db, id, _) = fixture();
        let item = db.review_item(id).unwrap().unwrap();
        std::fs::write(wt.join(TEXTURE), b"not submitted").unwrap();
        assert!(offer(dir.path(), &item).is_err());
        std::fs::write(wt.join(TEXTURE), b"texture").unwrap();
        assert!(offer(dir.path(), &item).is_ok());
        let extra = wt.join(STAGED.replace(".glb", "_extra.png"));
        std::fs::write(extra, b"new map").unwrap();
        assert!(offer(dir.path(), &item).is_err());
        assert!(crate::review::accept(&db, id).is_err());
        assert!(!wt.join(DEST).exists());
    }

    #[test]
    fn phone_uses_only_the_assigned_task_and_rechecks_the_producer() -> Result<()> {
        let (dir, _, db, id, _) = fixture();
        let manager = WorktreeManager::new(dir.path());
        let role = Role::Modeling3d;
        let info = manager.ensure_task(role, IDEA, "build")?;
        let wt = info.path;
        std::fs::create_dir_all(wt.join(STAGED).parent().unwrap())?;
        std::fs::write(wt.join(STAGED), b"model")?;
        std::fs::write(wt.join(TEXTURE), b"texture")?;
        db.with(|c|{
            c.execute("UPDATE review_items SET worktree=?1 WHERE id=?2",rusqlite::params![wt.to_str().unwrap(),id])?;
            c.execute("INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,updated_ms) VALUES (?1,'build',?2,'','','[]','[]','awaiting-review',1)",rusqlite::params![IDEA,role.dir()])?;
            Ok(())
        })?;
        db.meta_set(&format!("plan-v1:{IDEA}"), "{}")?;
        let key = format!("inputs-v1:{IDEA}:build");
        let write = |a: &str| {
            db.meta_set(
                &key,
                &serde_json::json!({"task":"build","outputs":[a]}).to_string(),
            )
        };
        write("basket")?;
        assert_eq!(pending(dir.path(), &db)["local"], 1);
        db.meta_set(&format!("task-tree:{IDEA}:build"), &info.name)?;
        let items = pending(dir.path(), &db);
        let hash = digest(items["items"][0]["body"].as_str().context("No offer")?);
        write("other")?;
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, "wrong", &ReviewDecision::Accept)?
            .is_none());
        assert!(!wt.join(DEST).exists());
        assert!(crate::review::accept(&db,id).is_err());
        assert!(!wt.join(DEST).exists());
        write("basket")?;
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, "good", &ReviewDecision::Accept)?
            .is_some());
        assert!(wt.join(DEST).is_file());
        Ok(())
    }
    #[test]
    fn phone_import_preserves_other_edits_and_is_exactly_once() {
        let (dir, wt, db, id, hash) = fixture();
        std::fs::write(wt.join("Other.txt"), b"my staged text").unwrap();
        git(&wt, &["add", "Other.txt"]).unwrap();
        std::fs::write(wt.join("Assets/_Project/Scripts/A.cs"), b"class Changed {}").unwrap();
        let result = db
            .phone_asset_decision(dir.path(), id, &hash, "ticket", &ReviewDecision::Accept)
            .unwrap()
            .unwrap();
        assert_eq!(result.destination.as_deref(), Some(DEST));
        assert_eq!(result.status, ReviewStatus::Imported);
        for rel in [DEST, &DEST.replace(".glb", "_Base.png")] {
            assert!(wt.join(rel).is_file());
            assert!(wt.join(format!("{rel}.meta")).is_file());
        }
        assert!(!wt.join(STAGED).exists() && !wt.join(TEXTURE).exists());
        assert_eq!(
            git(&wt, &["diff", "--cached", "--name-only"])
                .unwrap()
                .trim(),
            "Other.txt"
        );
        assert_eq!(
            git(&wt, &["diff", "--name-only"]).unwrap().trim(),
            "Assets/_Project/Scripts/A.cs"
        );
        assert!(!git(&wt, &["show", "--format=", "--name-only", "HEAD"])
            .unwrap()
            .contains("Other.txt"));
        assert!(!dir.path().join(DEST).exists());
        let head = git(&wt, &["rev-parse", "HEAD"]).unwrap();
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, "ticket", &ReviewDecision::Accept)
            .unwrap()
            .is_none());
        assert!(db
            .phone_asset_decision(
                dir.path(),
                id,
                &hash,
                "different",
                &ReviewDecision::Reject {
                    reason: "too late".into()
                }
            )
            .unwrap()
            .is_none());
        assert!(crate::review::reject(&db, id, "late").is_err());
        assert!(crate::review::accept(&db, id).is_err());
        assert!(crate::review::send_back(&db, id, "late").is_err());
        assert_eq!(
            db.review_item(id).unwrap().unwrap().status,
            ReviewStatus::Imported
        );
        assert_eq!(db.meta_get("ticket").unwrap().as_deref(), Some("started"));
        assert_eq!(db.meta_get("different").unwrap().as_deref(), Some("stale"));
        assert_eq!(git(&wt, &["rev-parse", "HEAD"]).unwrap(), head);
    }
    #[test]
    fn stale_companion_and_existing_destination_are_never_overwritten() {
        let (dir, wt, db, id, hash) = fixture();
        std::fs::write(wt.join(TEXTURE), b"changed").unwrap();
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, "changed", &ReviewDecision::Accept)
            .unwrap()
            .is_none());
        std::fs::write(wt.join(TEXTURE), b"texture").unwrap();
        std::fs::create_dir_all(wt.join(DEST).parent().unwrap()).unwrap();
        std::fs::write(wt.join(DEST), b"mine").unwrap();
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, "existing", &ReviewDecision::Accept)
            .unwrap()
            .is_none());
        assert_eq!(std::fs::read(wt.join(DEST)).unwrap(), b"mine");
        assert!(wt.join(STAGED).exists() && wt.join(TEXTURE).exists());
        assert_eq!(
            db.review_item(id).unwrap().unwrap().status,
            ReviewStatus::Pending
        );
    }
    #[test]
    fn preserves_locally_removed_folder_metadata() {
        let (dir, wt, db, id, _) = fixture();
        let meta = wt.join("Assets/_Project.meta");
        std::fs::write(&meta, b"my guid").unwrap();
        git(&wt, &["add", "--", "Assets/_Project.meta"]).unwrap();
        git(
            &wt,
            &[
                "-c",
                "user.name=MAGS",
                "-c",
                "user.email=studio@localhost",
                "commit",
                "-m",
                "metadata",
            ],
        )
        .unwrap();
        std::fs::remove_file(&meta).unwrap();
        assert!(offer(dir.path(), &db.review_item(id).unwrap().unwrap()).is_err());
        assert!(!meta.exists());
    }
    #[test]
    fn feedback_tied_to_current_branch_and_exact_asset() {
        let (dir, wt, db, id, hash) = fixture();
        let feedback = ReviewDecision::SendBack {
            feedback: "Soften the handle".into(),
        };
        let mut invalid = db.review_item(id).unwrap().unwrap();
        invalid.worktree = dir.path().to_owned();
        assert!(offer(dir.path(), &invalid).is_err());
        assert!(db
            .phone_asset_decision(
                dir.path(),
                id,
                &hash,
                "empty",
                &ReviewDecision::Reject { reason: " ".into() }
            )
            .is_err());
        std::fs::write(wt.join("Version.txt"), b"two").unwrap();
        crate::worktree::commit_all(&wt, "advance branch").unwrap();
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, "old", &feedback)
            .unwrap()
            .is_none());
        let updated = offer(dir.path(), &db.review_item(id).unwrap().unwrap()).unwrap();
        let result = db
            .phone_asset_decision(dir.path(), id, &digest(&updated), "updated", &feedback)
            .unwrap()
            .unwrap();
        assert_eq!(result.status, ReviewStatus::SentBack);
        assert_eq!(result.feedback.as_deref(), Some("Soften the handle"));
        assert!(wt.join(STAGED).exists());
    }
    #[cfg(unix)]
    #[test]
    fn unsafe_script_or_link_stays_local() {
        let (dir, wt, db, id, _) = fixture();
        let row = db.review_item(id).unwrap().unwrap();
        let script = wt.join(STAGED.replace(".glb", ".cs"));
        std::fs::write(&script, b"unsafe").unwrap();
        assert!(offer(dir.path(), &row).is_err());
        std::fs::remove_file(&script).unwrap();
        std::fs::remove_file(wt.join(TEXTURE)).unwrap();
        std::os::unix::fs::symlink(wt.join(STAGED), wt.join(TEXTURE)).unwrap();
        assert!(offer(dir.path(), &row).is_err());
    }
}
