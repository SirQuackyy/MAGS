//! Test-only export. The producer owns the verified candidate and exits
//! without attempting Apply, Discard or a stale-proof merge. The only retained
//! content is the known two-line fixture diff, IDs and integrity digests.
use super::*;
use crate::{engine::CheckedMerge, golden::sha256_hex, review_diff::ReviewDiff};

pub(super) struct Output {
    dir: PathBuf,
    owner: same_file::Handle,
    seed: String,
}

fn private(dir: &Path) -> Result<()> {
    ensure!(dir.is_absolute() && dir.ends_with("QuickReceipt") && dir.canonicalize()? == dir);
    let m = dir.symlink_metadata()?;
    ensure!(m.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o777 == 0o700);
    }
    for ancestor in dir.ancestors() {
        for marker in [".git", "ProjectSettings", "seed.json"] {
            ensure!(
                !ancestor.join(marker).try_exists()?,
                "Outside-project storage required"
            );
        }
    }
    ensure!(
        fs::read_dir(dir)?.next().is_none(),
        "A fresh output directory is required"
    );
    Ok(())
}

impl Output {
    fn open() -> Result<Self> {
        let dir = PathBuf::from(
            std::env::var_os("MAGS_QUICK_RECEIPT_OUT")
                .context("Set MAGS_QUICK_RECEIPT_OUT to a private empty QuickReceipt directory")?,
        );
        private(&dir)?;
        Ok(Self {
            owner: same_file::Handle::from_path(&dir)?,
            seed: std::env::var("MAGS_QUICK_UNITY_SEAL")?,
            dir,
        })
    }

    pub(super) fn publish(
        &self,
        studio: &Studio,
        id: &str,
        target: &CheckedMerge,
        diff: &ReviewDiff,
        failed: &str,
        tree: &str,
    ) -> Result<()> {
        private(&self.dir)?;
        ensure!(
            same_file::Handle::from_path(&self.dir)? == self.owner
                && self.seed == std::env::var("MAGS_QUICK_UNITY_SEAL")?
                && studio.is_quick_edit(id)
                && target.branch == "main"
                && studio.main_merge_commit(id).is_none()
                && studio.db.meta_get(&format!("discarded:{id}"))?.is_none()
                && target.checks.len() == 1
                && target == &studio.checked_merge_target(id)?
                && diff == &studio.review_diff(id)?
                && diff.files.len() == 1
                && diff.base == target.base
                && diff.head == target.head
        );
        let root = &studio.paths.root;
        let repo = Repository::open(root)?;
        let f = &diff.files[0];
        let source = Path::new(SOURCE);
        ensure!(
            f.path == SOURCE
                && f.status == "modified"
                && f.old_path.is_none()
                && !f.truncated
                && f.hunks.len() == 1
                && f.hunks[0].lines.len() == 2
                && f.hunks[0].lines[0].text == "class A {}"
                && f.hunks[0].lines[1].text == CORRECTED.trim_end()
                && fs::read_to_string(root.join(source))? == "class A {}\n"
        );
        for (commit, content, expected_blob) in [
            (target.base.as_str(), "class A {}\n", f.old_oid.as_deref()),
            (target.head.as_str(), CORRECTED, f.new_oid.as_deref()),
            (failed, BROKEN, None),
        ] {
            let revision = repo.find_commit(commit.parse()?)?;
            let oid = revision.tree()?.get_path(source)?.id();
            ensure!(repo.find_blob(oid)?.content() == content.as_bytes());
            if let Some(expected) = expected_blob {
                ensure!(oid.to_string() == expected);
            }
        }
        ensure!(
            f.old_oid.is_some()
                && f.new_oid.is_some()
                && repo
                    .find_commit(target.head.parse()?)?
                    .tree_id()
                    .to_string()
                    == tree
                && repo.head()?.target() == Some(target.base.parse()?)
                && repo.refname_to_id(&format!("refs/heads/studio/{id}/candidate"))?
                    == target.head.parse::<git2::Oid>()?
                && repo.refname_to_id(&format!("refs/heads/studio/{id}/integration"))?
                    == target.head.parse::<git2::Oid>()?
        );
        let run = &target.checks[0];
        let raw = studio
            .db
            .meta_get(&format!("verified-v1:{id}"))?
            .context("Missing engine proof")?;
        ensure!(
            run.stage == "Compile"
                && run.result == "Passed"
                && run.editor_sha256 == native::EDITOR
                && run.results_sha256.is_none()
        );
        let packet = json!({"format":"mags-quick-compile-v1", "seed":self.seed,
            "producer":review::sha256_file(&std::env::current_exe()?)?,
            "proof":sha256_hex(raw.as_bytes()), "tree":tree, "failed":failed,
            "branch":target.branch, "checked":target.checked_ms, "diff":diff,
            "stage":run.stage, "result":run.result, "editor":run.editor_sha256, "log":run.log_sha256});
        let bytes = serde_json::to_vec(&packet)?;
        ensure!(
            bytes.len() <= 16 * 1024
                && target == &studio.checked_merge_target(id)?
                && studio.db.meta_get(&format!("verified-v1:{id}"))?.as_ref() == Some(&raw)
                && studio.db.meta_get(&format!("discarded:{id}"))?.is_none()
                && studio.main_merge_commit(id).is_none()
        );
        let output = self.dir.join("receipt.json");
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&output)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        ensure!(
            same_file::Handle::from_path(&self.dir)? == self.owner
                && same_file::Handle::from_file(file)? == same_file::Handle::from_path(&output)?
                && fs::read(&output)? == bytes
                && target == &studio.checked_merge_target(id)?
        );
        eprintln!(
            "MAGS_QUICK_ARCHIVE {}",
            json!({"sha256":sha256_hex(&bytes), "base":target.base,
            "head":target.head, "blob":f.new_oid, "tree":tree, "checked":target.checked_ms,
            "log":run.log_sha256,"producer":packet["producer"],"decisions":0})
        );
        Ok(())
    }
}

// The normal native and Roslyn tests retain their original negative checks
// and decision sequence. This separate ignored test never reaches them.
#[tokio::test(flavor = "current_thread")]
#[ignore = "Read-only review export requires the sealed local QuickCompile seed and loopback fence"]
async fn quick_edit_unity_receipt_only() -> Result<()> {
    let output = Output::open()?;
    let seed = native::Seed::load()?;
    timeout(
        Duration::from_secs(1200),
        run(Finish::Archive(&output), Some(&seed)),
    )
    .await??;
    native::Seed::load()?;
    Ok(())
}
