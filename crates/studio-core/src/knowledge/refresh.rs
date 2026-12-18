//! Monitor the sources that can be attached automatically to a session,
//! independently of the slower incremental source code and Git history scan.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn digest(value: &impl Serialize) -> Result<String> {
    Ok(Sha256::digest(serde_json::to_vec(value)?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub(super) fn version(c: &Connection) -> rusqlite::Result<i64> {
    c.query_row("PRAGMA data_version", [], |r| r.get(0))
}

pub(super) fn load(c: &Connection) -> Result<Bm25> {
    let mut index = Bm25::default();
    let mut st = c.prepare("SELECT key,kind,title,path,line,body FROM kb_docs ORDER BY key")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        if let Some(kind) = Kind::parse(&r.get::<_, String>(1)?) {
            index.upsert(KbDoc {
                key: r.get(0)?,
                kind,
                title: r.get(2)?,
                path: r.get(3)?,
                line: r.get(4)?,
                body: r.get(5)?,
            });
        }
    }
    Ok(index)
}

pub(super) fn local_file(root: &Path, p: &Path) -> bool {
    p.starts_with(root) && p.is_file() && p.canonicalize().is_ok_and(|native| native == p)
}

#[derive(Default)]
pub(super) struct Inputs {
    pub(super) files: BTreeMap<String, String>,
    pub(super) fingerprints: Vec<(String, String)>,
    pub(super) overlay: BTreeMap<String, String>,
    pub(super) gates: Vec<KbDoc>,
    pub(super) token: String,
    pub(super) head: Option<String>,
}

impl Inputs {
    pub(super) fn read(root: &Path, db: Option<&Db>, opts: &KnowledgeSettings) -> Result<Self> {
        let state = root.join(".gamedev-studio");
        anyhow::ensure!(
            state.canonicalize()? == state && !state.join("knowledge.db").is_symlink(),
            "Knowledge index is outside the project"
        );
        let mut input = Self::default();
        // Resolve only this checkout. Starting a Git subprocess in a nested,
        // uninitialized project would otherwise index the parent's history.
        let git = root.join(".git");
        if git.exists() && !git.is_symlink() {
            input.head = git2::Repository::open(root)
                .ok()
                .and_then(|repo| repo.head().ok().and_then(|head| head.target()))
                .map(|id| id.to_string());
            if let Some(head) = &input.head {
                input.fingerprints.push(("git:log".into(), head.clone()));
            }
        }
        if let Some(db) = db {
            if db.path() != Path::new(":memory:") {
                anyhow::ensure!(
                    db.path().canonicalize()? == state.join("studio.db"),
                    "Knowledge search does not own this project database"
                );
            }
            (input.overlay,input.gates)=db.with(|c|{
                let tx=c.unchecked_transaction()?;
                let mut st=tx.prepare("SELECT key,value FROM meta WHERE key GLOB 'merge-decision:*' OR key GLOB 'mags-deleted:*' OR key GLOB 'mags-cancelled:*' OR key GLOB 'discarded:*'")?;
                let overlay=st.query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
                let mut review=tx.prepare("SELECT r.id,r.status,r.path,r.kind,r.idea_id,r.feedback,r.notes
                    FROM review_items r JOIN ideas i ON i.id=r.idea_id
                    WHERE i.gate='approved' AND r.status<>'superseded' AND trim(r.feedback)<>''
                    AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||i.id,'mags-cancelled:'||i.id,'discarded:'||i.id))
                    ORDER BY r.id DESC")?;
                let gates=review.query_map([], |r|{
                    let (id,status,path,kind,idea,feedback,notes):(i64,String,String,String,String,String,String)=
                         (r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?);
                    Ok(KbDoc{key:format!("GATE:review-{id}"),kind:Kind::Gate,title:format!("Tier-2 {status}: {path}"),
                       body:format!("{path} ({kind}, {idea}) feedback: {feedback}\n{notes}"),path:Some(path),line:None})
                })?.collect::<rusqlite::Result<_>>()?;
                Ok((overlay,gates))
            })?;
            input
                .fingerprints
                .push(("db:gates".into(), digest(&input.gates)?));
        }
        let mut file = |p: PathBuf| -> Result<()> {
            if !local_file(root, &p) {
                return Ok(());
            }
            let text = std::fs::read_to_string(&p)?;
            let key = format!("file:{}", rel(root, &p));
            // ADR status is an overlay stored in studio.db, so an unchanged
            // file may acquire a different decision or become out of scope.
            let stamp = if key.starts_with("file:Docs/decisions/") {
                let d = parse_adr(&text);
                let id = d.as_ref().and_then(|d| {
                    d.source
                        .strip_prefix("blueprint:")
                        .or_else(|| d.source.strip_prefix("reject:"))
                });
                if let Some(id) = id {
                    if ["mags-deleted", "mags-cancelled", "discarded"]
                        .iter()
                        .any(|k| input.overlay.contains_key(&format!("{k}:{id}")))
                    {
                        return Ok(());
                    }
                }
                digest(&(
                    &text,
                    id.and_then(|id| input.overlay.get(&format!("merge-decision:{id}"))),
                ))?
            } else {
                digest(&text)?
            };
            input.fingerprints.push((key.clone(), stamp));
            input.files.insert(key, text);
            Ok(())
        };
        for (_, p) in decision_files(root) {
            file(p)?;
        }
        file(root.join(CONVENTIONS_REL))?;
        file(crate::gdd::gdd_path(root))?;
        for r in crate::roles::ALL_ROLES {
            file(root.join(".gamedev-agent").join(r.dir()).join("MEMORY.md"))?;
        }
        input.token = digest(&(
            "kb-schema-v2",
            opts.index_code_comments,
            &input.fingerprints,
        ))?;
        Ok(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, body: &str) -> Result<()> {
        std::fs::create_dir_all(root.join("Docs"))?;
        std::fs::write(
            root.join(CONVENTIONS_REL),
            format!("# Conventions\n\n## Sprite {{#sprite}}\n\n{body}\n"),
        )?;
        Ok(())
    }

    #[test]
    fn a_second_index_writer_and_preserved_file_timestamp_cannot_hide_edits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let opts = KnowledgeSettings::default();
        write(root, "OrangePixels")?;
        let source = root.join(CONVENTIONS_REL);
        let saved = source.metadata()?.modified()?;
        let mut a = KnowledgeBase::open(root)?;
        let mut b = KnowledgeBase::open(root)?;
        a.refresh(None, &opts)?;
        b.refresh(None, &opts)?;
        assert!(b.get("CONV:sprite").unwrap().body.contains("OrangePixels"));
        write(root, "PurplePixels")?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&source)?
            .set_modified(saved)?;
        b.refresh(None, &opts)?;
        assert_eq!(a.refresh(None, &opts)?.docs_upserted, 0);
        assert!(a.get("CONV:sprite").unwrap().body.contains("PurplePixels"));
        std::fs::remove_file(&source)?;
        a.refresh(None, &opts)?;
        b.refresh(None, &opts)?;
        assert!(b.get("CONV:sprite").is_none());
        Ok(())
    }

    #[test]
    fn failed_persistence_never_publishes_partial_bm25_edits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let opts = KnowledgeSettings::default();
        write(root, "Original")?;
        let mut kb = KnowledgeBase::open(root)?;
        kb.refresh(None, &opts)?;
        kb.conn.execute_batch("CREATE TRIGGER fail_refresh BEFORE UPDATE ON kb_sources BEGIN SELECT RAISE(ABORT, 'blocked'); END;")?;
        write(root, "Uncommitted")?;
        assert!(kb.refresh(None, &opts).is_err());
        assert!(kb.get("CONV:sprite").unwrap().body.contains("Original"));
        assert!(KnowledgeBase::open(root)?
            .get("CONV:sprite")
            .unwrap()
            .body
            .contains("Original"));
        kb.conn.execute_batch("DROP TRIGGER fail_refresh")?;
        kb.refresh(None, &opts)?;
        assert!(kb.get("CONV:sprite").unwrap().body.contains("Uncommitted"));
        Ok(())
    }

    #[test]
    fn warm_search_observes_new_decision_tombstone_and_database_ownership() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let db = Db::open(&root.join(".gamedev-studio/studio.db"))?;
        let id = db.create_idea("current", "prompt", "Full-Feature", None)?;
        let (_, mut d) = write_decision(
            root,
            Decision {
                title: "PixelRules".into(),
                status: "Accepted".into(),
                source: format!("blueprint:{id}"),
                decision: "Use PixelRules".into(),
                ..Default::default()
            },
        )?;
        let get = || {
            with_kb(root, Some(&db), Duration::from_secs(3600), |kb| {
                kb.get("ADR-0001")
            })
        };
        assert!(get()?.unwrap().title.ends_with("[Accepted]"));
        d.status = "Implemented".into();
        db.meta_set(&format!("merge-decision:{id}"), &serde_json::to_string(&d)?)?;
        assert!(get()?.unwrap().title.ends_with("[Implemented]"));
        let another = tempfile::tempdir()?;
        let foreign = Db::open(&another.path().join(".gamedev-studio/studio.db"))?;
        assert!(with_kb(root, Some(&foreign), Duration::from_secs(3600), |_| ()).is_err());
        db.meta_set(&format!("mags-deleted:{id}"), "yes")?;
        assert!(get()?.is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linked_sources_never_cross_project_boundaries() -> Result<()> {
        use std::os::unix::fs::symlink;
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        write(a.path(), "OrangePixels")?;
        write(b.path(), "SecretPixels")?;
        let get = || {
            with_kb(a.path(), None, Duration::from_secs(3600), |kb| {
                kb.get("CONV:sprite")
            })
        };
        assert!(get()?.unwrap().body.contains("OrangePixels"));
        std::fs::remove_file(a.path().join(CONVENTIONS_REL))?;
        symlink(
            b.path().join(CONVENTIONS_REL),
            a.path().join(CONVENTIONS_REL),
        )?;
        assert!(get()?.is_none());
        let c = tempfile::tempdir()?;
        symlink(
            a.path().join(".gamedev-studio"),
            c.path().join(".gamedev-studio"),
        )?;
        assert!(KnowledgeBase::open(c.path()).is_err());
        Ok(())
    }
    #[test]
    fn warm_comment_search_rechecks_deleted_sources_and_ignores_parent_git() -> Result<()> {
        let outer = crate::worktree::tests::init_repo();
        let root = outer.path().join("nested");
        std::fs::create_dir_all(root.join("Assets"))?;
        let p = root.join("Assets/Safe.cs");
        std::fs::write(
            &p,
            "// UniqueCheckpoint should never cross a checkout or survive deletion.\nclass Safe {}",
        )?;
        let search = || {
            with_kb(&root, None, Duration::from_secs(3600), |kb| {
                assert!(kb.search("init", 3, Some(&[Kind::Commit])).is_empty());
                (
                    kb.search("UniqueCheckpoint", 5, None),
                    kb.get("CODE:Assets/Safe.cs"),
                )
            })
        };
        let (hits, doc) = search()?;
        assert_eq!(hits.len(), 1);
        assert!(doc.is_some());
        std::fs::remove_file(&p)?;
        let (hits, doc) = search()?;
        assert!(hits.is_empty() && doc.is_none());
        Ok(())
    }
}
