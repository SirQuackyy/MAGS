//! Human-created variants use the same verified import, journal and receipt as
//! Tier 2. Their local queue belongs to this Git checkout. It must never unlock
//! a role task, request a provider or be auto-accepted by the workflow runner.
use super::*;
use anyhow::ensure;
use std::fs::{self, File};
use std::io::{Read, Write};

mod sheet;
mod unity_import;
mod upscale;
pub use upscale::{stage_upscale, upscale_base, upscale_source_license, UpscaleDraft};
pub use sheet::{reviewed_role_sheet_inputs, reviewed_sheet_inputs, stage_sprite_sheet};
pub use unity_import::{record_unity_import, UnityImportMeasurement};
pub(super) use unity_import::measured_properties;
pub(super) use unity_import::scratch::inspect_scratch_result;
pub use unity_import::scratch::{
    record_scratch_import, ScratchImportMeasurement, ScratchReviewChanged, SCRATCH_EDITOR,
    SCRATCH_GLTFAST,
};

pub const LIMIT: u64 = 32 * 1024 * 1024;
const SERIES: &str = "forge";

pub fn digest(data: &[u8]) -> String {
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn plain(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut p = root.to_path_buf();
    for component in rel.components() {
        ensure!(
            matches!(component, std::path::Component::Normal(_)),
            "Invalid asset path"
        );
        p.push(component);
        ensure!(
            !p.symlink_metadata()?.is_symlink(),
            "Linked assets cannot be staged"
        );
    }
    ensure!(p.is_file(), "Missing asset");
    Ok(p)
}

pub fn read_source(root: &Path, source: &Path) -> Result<Vec<u8>> {
    ensure!(source.starts_with("Assets"), "Choose a Project asset");
    let path = plain(root, source)?;
    let mut data = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(
        !data.is_empty() && data.len() as u64 <= LIMIT,
        "Choose a file up to 32 MiB"
    );
    ensure!(
        crate::gitops::inspection::lfs_pointer(&data).is_none(),
        "Restore this LFS file in Workspace first"
    );
    Ok(data)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub source: PathBuf,
    pub sha256: String,
    pub recipe: String,
}

#[derive(Clone, Debug)]
pub struct Pending {
    pub item: ReviewItem,
    pub plan: ImportPlan,
    pub origin: Origin,
}

impl Pending {
    pub fn is_sprite_sheet(&self) -> bool {
        self.item.auto_report.get(sheet::REPORT).is_some()
    }

    pub fn is_upscale(&self) -> bool {
        self.item.auto_report.get(upscale::REPORT).is_some()
    }

    fn validate_staged_target(&self) -> Result<(&str, &str)> {
        let (branch, head) = self.plan.base().context("Review requires a named branch")?;
        let change = self.plan.files.first().context("Review requires a destination")?;
        ensure!(
            self.item.auto_report["previous"]
                == serde_json::json!(change.current.as_ref().map(|f| &f.sha256)),
            "Destination changed after staging. Review it in Project."
        );
        ensure!(
            self.item.auto_report["stagedBranch"] == branch
                && self.item.auto_report["stagedHead"] == head,
            "The branch advanced. Discard and stage a fresh review."
        );
        Ok((branch, head))
    }

    pub fn scratch_extension(&self) -> Option<&str> {
        let [file] = self.plan.files.as_slice() else { return None };
        let ext = Path::new(&file.destination).extension()?.to_str()?;
        (self.plan.recovery.is_none()
            && matches!(ext, "glb" | "png" | "wav")
            && self.validate_staged_target().is_ok()
            && file.proposed.bytes <= 16 * 1024 * 1024
            && file.proposed.sha256 == self.item.sha256)
            .then_some(ext)
    }
}

#[derive(Clone, Debug, Default)]
pub struct History {
    pub writable: bool,
    /// Digest of the latest receipt on this branch, if the local file still matches.
    pub current: Option<String>,
    /// The receipt is branch-specific even when two takes have identical bytes.
    pub current_receipt: Option<ImportReceipt>,
    pub current_import_measurement: Option<UnityImportMeasurement>,
    pub pending_unity: Option<PendingUnityComparison>,
    pub pending_scratch: Option<ScratchImportMeasurement>,
    pub pending: Option<Pending>,
    pub receipts: Vec<(Origin, ImportReceipt)>,
}

#[derive(Clone, Debug, Default)]
pub struct PendingUnityComparison {
    pub current: Option<UnityImportMeasurement>,
    pub proposed: Option<UnityImportMeasurement>,
}

struct Queue {
    db: Db,
    root: PathBuf,
    lock: File,
}

impl Drop for Queue {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

fn git_dir(root: &Path) -> Result<PathBuf> {
    let repo = git2::Repository::open(root)?;
    ensure!(
        repo.workdir().is_some_and(
            |d| crate::guard::dunce_canonical(d) == crate::guard::dunce_canonical(root)
        ),
        "Select the checkout root"
    );
    Ok(repo.path().canonicalize()?)
}

fn open(root: &Path) -> Result<Queue> {
    let dir = git_dir(root)?;
    let path = dir.join("mags-forge-v1.sqlite");
    let guard = dir.join("mags-forge-v1.lock");
    for p in [&guard, &path] {
        if let Ok(meta) = p.symlink_metadata() {
            ensure!(meta.is_file(), "Invalid local review storage");
        }
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(guard)?;
    lock.try_lock()
        .context("Another Forge operation is active. Refresh shortly.")?;
    Ok(Queue {
        db: Db::open(&path)?,
        root: crate::guard::dunce_canonical(root),
        lock,
    })
}

fn origin(item: &ReviewItem) -> Result<Origin> {
    Ok(serde_json::from_value(
        item.auto_report["manualVariant"].clone(),
    )?)
}

fn stage_path(source: &Path, kind: AssetKind) -> Result<String> {
    let path = source
        .to_str()
        .context("Non-Unicode file name")?
        .replace('\\', "/");
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Missing file name")?;
    let label: String = stem
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-')
        .take(32)
        .collect();
    let ext = match kind {
        AssetKind::Model => "glb",
        AssetKind::Audio => "wav",
        AssetKind::Sprite => "png",
        _ => bail!("Unsupported variant"),
    };
    ensure!(
        source
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(ext)),
        "File type does not match variant"
    );
    Ok(format!(
        "_Staging/{SERIES}/{}/{}-{}.{}",
        kind.staging_dir(),
        if label.is_empty() { "Variant" } else { &label },
        &digest(path.as_bytes())[..12],
        ext
    ))
}

fn expected_stage_path(item: &ReviewItem, recipe: &Origin) -> Result<String> {
    match sheet::Sheet::read(item)? {
        Some(sheet) => sheet.path(recipe, &item.sha256),
        None => match upscale::Upscale::read(item)? {
            Some(upscale) => upscale.path(recipe, &item.sha256),
            None => stage_path(&recipe.source, item.kind),
        },
    }
}

fn pending(q: &Queue, item: ReviewItem) -> Result<Pending> {
    let recipe = origin(&item)?;
    ensure!(
        item.worktree == q.root
            && item.idea_id == SERIES
            && item.path == expected_stage_path(&item, &recipe)?,
        "Unexpected staging location"
    );
    let path = plain(&q.root, Path::new(&item.path))?;
    ensure!(
        path.metadata()?.len() <= LIMIT && sha256_file(&path)? == item.sha256,
        "The staged bytes changed. Inspect staging before proceeding."
    );
    let files = verify_included_files(&item)?;
    match sheet::Sheet::read(&item)? {
        Some(sheet) => sheet.verify_companions(&files)?,
        None => match upscale::Upscale::read(&item)? {
            Some(upscale) => upscale.verify_companions(&files)?,
            None => ensure!(files.is_empty(), "Unexpected sidecar in staging"),
        },
    }
    let plan = import_plan(&item)?;
    ensure!(
        plan.files.len() == files.len() + 1 && plan.base().is_some(),
        "Review requires a named branch and a complete import plan"
    );
    Ok(Pending {
        item,
        plan,
        origin: recipe,
    })
}

/// A content folder can start again at revision one. Its row ID still differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedRevision {
    pub id: i64,
    pub revision: i64,
}

impl From<&ReviewItem> for StagedRevision {
    fn from(row: &ReviewItem) -> Self {
        Self { id: row.id, revision: row.revision }
    }
}

/// Index only. Opening a row must still verify the full import plan.
pub fn pending_sources(root: &Path) -> Result<Vec<(Origin, StagedRevision)>> {
    if import::target(root)?.is_none()
        || !git_dir(root)?.join("mags-forge-v1.sqlite").try_exists()?
    {
        return Ok(Vec::new());
    }
    let q = open(root)?;
    q.db.review_items(Some(ReviewStatus::Pending))?
        .into_iter()
        .rev()
        .filter(|row| row.worktree == q.root && row.idea_id == SERIES)
        .map(|row| {
            let src = origin(&row)?;
            ensure!(
                src.source.starts_with("Assets") && row.path == expected_stage_path(&row, &src)?,
                "Invalid Forge entry"
            );
            Ok((src, StagedRevision::from(&row)))
        })
        .collect()
}

/// List the latest approval per original path in this checkout, independently
/// of the current file tree. The caller must verify the selected receipt again.
pub fn approved_sources(root: &Path) -> Result<Vec<(Origin, ImportReceipt)>> {
    if !root.join(".git").try_exists()?
        || !git_dir(root)?.join("mags-forge-v1.sqlite").try_exists()?
    {
        return Ok(Vec::new());
    }
    let q = open(root)?;
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::new();
    for item in
        q.db.review_items(Some(ReviewStatus::Imported))?
            .into_iter()
            .rev()
    {
        if item.worktree != q.root || item.idea_id != SERIES {
            continue;
        }
        let src = origin(&item)?;
        ensure!(
            src.source.starts_with("Assets")
                && src
                    .source
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                && item.path == expected_stage_path(&item, &src)?,
            "Invalid approval source"
        );
        if seen.insert(src.source.clone()) {
            let receipt =
                ImportReceipt::read(&q.db, &item)?.context("Missing latest approval receipt")?;
            result.push((src, receipt));
        }
    }
    Ok(result)
}

/// Read the exact pending revision for inspection if its source was moved or deleted.
pub fn staged_preview(root: &Path, shown: &Pending) -> Result<Vec<u8>> {
    let q = open(root)?;
    let now = recheck(&q, shown, false)?;
    let file = plain(&q.root, Path::new(&now.item.path))?;
    let mut data = Vec::new();
    File::open(file)?.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= LIMIT && digest(&data) == now.item.sha256,
        "Staged copy changed"
    );
    Ok(data)
}

/// An approved file comes from its recorded commit, even after another
/// approval replaces the destination or the artist edits the source.
#[derive(Debug)]
pub struct ApprovedFile {
    pub bytes: Vec<u8>,
    pub sprite_sheet: bool,
    pub older: Option<(Origin, ImportReceipt)>,
    pub newer: Option<(Origin, ImportReceipt)>,
    pub unity: ApprovedUnityComparison,
}

#[derive(Debug)]
pub struct ApprovedUnityComparison {
    pub selected: Option<UnityImportMeasurement>,
    pub neighbor: Option<(ImportReceipt, Option<UnityImportMeasurement>)>,
}

fn receipt_precedes(repo: &git2::Repository, earlier: &ImportReceipt, later: &ImportReceipt) -> bool {
    let (Ok(ancestor), Ok(descendant)) = (
        git2::Oid::from_str(&earlier.commit),
        git2::Oid::from_str(&later.commit),
    ) else {
        return false;
    };
    earlier.branch == later.branch
        && earlier.destination == later.destination
        && repo.graph_descendant_of(descendant, ancestor).unwrap_or(false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ApprovalScope {
    Catalog,
    History,
}

#[derive(Debug, thiserror::Error)]
#[error("This approval changed. Refresh the list and inspect the updated revision.")]
pub struct ApprovalChanged;

fn checked_approval(
    root: &Path,
    recipe: &Origin,
    shown: &ImportReceipt,
    scope: ApprovalScope,
) -> Result<Queue> {
    ensure!(
        git_dir(root)?.join("mags-forge-v1.sqlite").is_file(),
        "Approval history is unavailable"
    );
    let q = open(root)?;
    let item = q.db.review_item(shown.id)?.ok_or(ApprovalChanged)?;
    let source = recipe.source.to_str().ok_or(ApprovalChanged)?;
    ensure!(
        item.worktree == q.root
            && item.idea_id == SERIES
            && item.path == expected_stage_path(&item, recipe)?
            && origin(&item)? == *recipe
            && ImportReceipt::read(&q.db, &item)?.as_ref() == Some(shown)
            && (scope == ApprovalScope::History
                || q.db.latest_forge_import_id(SERIES, &q.root, source)? == Some(shown.id)),
        ApprovalChanged
    );
    Ok(q)
}

/// Decoding runs without the queue lock. Validate the original selection
/// again before passing the result to the UI.
pub fn recheck_approval(
    root: &Path,
    recipe: &Origin,
    shown: &ImportReceipt,
    scope: ApprovalScope,
) -> Result<()> {
    checked_approval(root, recipe, shown, scope).map(drop)
}

pub fn approved_preview(
    root: &Path,
    recipe: &Origin,
    shown: &ImportReceipt,
) -> Result<ApprovedFile> {
    preview_revision(root, recipe, shown, ApprovalScope::History)
}

pub fn preview_revision(
    root: &Path,
    recipe: &Origin,
    shown: &ImportReceipt,
    scope: ApprovalScope,
) -> Result<ApprovedFile> {
    let q = checked_approval(root, recipe, shown, scope)?;
    let dest = Path::new(&shown.destination);
    ensure!(
        dest.starts_with("Assets")
            && dest
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
        "Invalid approval destination"
    );
    let repo = git2::Repository::open(&q.root)?;
    let commit = repo.find_commit(git2::Oid::from_str(&shown.commit)?)?;
    ensure!(
        commit.parent_count() == 1 && commit.parent_id(0)?.to_string() == shown.parent,
        "The approval parent does not match its commit"
    );
    let mut older = None;
    let mut newer = None;
    let mut earlier_measurement = None;
    let mut later_measurement = None;
    for other in q.db.review_items(Some(ReviewStatus::Imported))? {
        if other.worktree != q.root || other.id == shown.id {
            continue;
        }
        let source = origin(&other)?;
        if source.source != recipe.source {
            continue;
        }
        let Some(record) = ImportReceipt::read(&q.db, &other)? else {
            continue;
        };
        if other.id < shown.id {
            if receipt_precedes(&repo, &record, shown) {
                earlier_measurement = Some(record.clone());
            }
            older = Some((source, record));
        } else {
            if later_measurement.is_none() && receipt_precedes(&repo, shown, &record) {
                later_measurement = Some(record.clone());
            }
            if newer.is_none() {
                newer = Some((source, record));
            }
            if earlier_measurement.is_some() || later_measurement.is_some() {
                break;
            }
        }
    }
    let neighbor = earlier_measurement.or(later_measurement);
    let unity = ApprovedUnityComparison {
        selected: unity_import::read_record(&q, shown)?,
        neighbor: neighbor.map(|receipt| -> Result<_> {
            let reading = unity_import::read_record(&q, &receipt)?;
            Ok((receipt, reading))
        }).transpose()?,
    };
    let item = q.db.review_item(shown.id)?.ok_or(ApprovalChanged)?;
    let sprite_sheet = sheet::approved_manifest(&q.root, &item, shown)?.is_some();
    drop(q);
    let bytes = crate::review_diff::revision_media(root, &shown.commit, dest, None, None, LIMIT)?;
    ensure!(
        !bytes.is_empty() && digest(&bytes) == shown.sha256,
        "The approved file failed SHA-256 verification"
    );
    Ok(ApprovedFile {
        bytes,
        sprite_sheet,
        older,
        newer,
        unity,
    })
}

// Unity may normalize importer settings after the first import. Compare the
// GUID against the approved commit, while allowing unrelated settings to differ.
fn unity_id(data: &[u8]) -> Option<&str> {
    let mut ids = std::str::from_utf8(data)
        .ok()?
        .lines()
        .filter_map(|line| line.strip_prefix("guid: ").map(str::trim));
    let id = ids.next()?;
    (ids.next().is_none() && id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(id)
}

fn verify_previous(root: &Path, head: &str, r: &ImportReceipt) -> Result<()> {
    let repo = git2::Repository::open(root)?;
    let commit = git2::Oid::from_str(&r.commit)?;
    let tip = git2::Oid::from_str(head)?;
    ensure!(
        commit == tip || repo.graph_descendant_of(tip, commit)?,
        "Approval is outside the current branch history"
    );
    let meta = PathBuf::from(format!("{}.meta", r.destination));
    let tree = repo.find_commit(commit)?.tree()?;
    let blob = repo.find_blob(tree.get_path(&meta)?.id())?;
    let mut data = Vec::new();
    File::open(plain(root, &meta)?)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    ensure!(
        blob.size() <= 1024 * 1024
            && data.len() <= 1024 * 1024
            && unity_id(blob.content()).is_some()
            && unity_id(blob.content()) == unity_id(&data),
        "The Unity ID changed. Inspect the destination in Project."
    );
    Ok(())
}

fn prior_on_branch(q: &Queue, branch: &str, rel: &str, dest: &str) -> Result<ImportReceipt> {
    for item in
        q.db.review_items(Some(ReviewStatus::Imported))?
            .into_iter()
            .rev()
    {
        if item.path == rel && item.worktree == q.root && item.destination.as_deref() == Some(dest)
        {
            let receipt =
                ImportReceipt::read(&q.db, &item)?.context("Missing earlier approval receipt")?;
            if receipt.branch == branch {
                return Ok(receipt);
            }
        }
    }
    bail!("The destination has no approval on this branch. Inspect it in Project.")
}

// Browsing a project with no history never creates a queue or touches Git.
pub fn history(root: &Path, source: &Path) -> Result<History> {
    let Ok(Some(base)) = import::target(root) else {
        return Ok(History::default());
    };
    let mut result = History {
        writable: true,
        ..History::default()
    };
    if !git_dir(root)?.join("mags-forge-v1.sqlite").try_exists()? {
        return Ok(result);
    }
    let q = open(root)?;
    let mut latest = None;
    for item in q.db.review_items(None)?.into_iter().rev() {
        let recipe = origin(&item)?;
        if recipe.source != source || item.worktree != q.root {
            continue;
        }
        if item.status == ReviewStatus::Pending {
            ensure!(
                result.pending.is_none(),
                "Multiple pending variants. Inspect staging."
            );
            result.pending = Some(pending(&q, item)?);
        } else if item.status == ReviewStatus::Imported
            && (result.receipts.len() < 8 || latest.is_none())
        {
            if let Some(r) = ImportReceipt::read(&q.db, &item)? {
                if latest.is_none()
                    && r.branch == base.branch
                    && sheet::Sheet::read(&item)?.is_none()
                {
                    latest = Some(r.clone());
                }
                if result.receipts.len() < 8 {
                    result.receipts.push((recipe, r))
                }
            }
        }
    }
    if let Some(r) = latest {
        if verify_previous(&q.root, &base.head, &r).is_ok()
            && read_source(&q.root, Path::new(&r.destination))
                .is_ok_and(|bytes| digest(&bytes) == r.sha256)
        {
            result.current = Some(r.sha256.clone());
            result.current_import_measurement = unity_import::read(&q, &r)?;
            result.current_receipt = Some(r);
        }
    }
    if let Some(pending) = &result.pending {
        result.pending_unity = unity_import::pending_comparison(&q, &base, pending)?;
        result.pending_scratch = unity_import::scratch::read(&q, pending)?;
    }
    Ok(result)
}

fn require_no_pending(q: &Queue, recipe: &Origin, rel: &str) -> Result<()> {
    for item in q.db.review_items(Some(ReviewStatus::Pending))? {
        ensure!(
            item.path != rel && origin(&item)?.source != recipe.source,
            "Review or discard the pending variant first"
        );
    }
    Ok(())
}

fn staging_directory(root: &Path, rel: &str) -> Result<PathBuf> {
    // Never follow an existing component, including an empty staging symlink.
    let mut dir = root.to_path_buf();
    for c in Path::new(&rel).parent().unwrap().components() {
        dir.push(c);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(dir.symlink_metadata()?.is_dir(), "Unsafe staging folder")
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(dir)
}

fn write_staged(dir: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .map_err(|e| e.error)
        .context("That staging path is occupied. Inspect it before retrying.")?;
    Ok(())
}

pub fn stage(
    root: &Path,
    recipe: &Origin,
    kind: AssetKind,
    bytes: &[u8],
    expected: &str,
) -> Result<Pending> {
    let q = open(root)?;
    let base = import::target(&q.root)?.context("A named project branch is required")?;
    ensure!(
        import::recovery::journal(&q.root)?.is_none(),
        "Resolve the earlier import before staging"
    );
    ensure!(
        digest(&read_source(&q.root, &recipe.source)?) == recipe.sha256,
        "Source changed. Reload the asset before staging."
    );
    ensure!(
        !bytes.is_empty()
            && bytes.len() as u64 <= LIMIT
            && digest(bytes) == expected
            && expected != recipe.sha256,
        "Choose a changed, verified variant"
    );
    let rel = stage_path(&recipe.source, kind)?;
    let dest = destination_for(kind, SERIES, &rel)?;
    ensure!(
        Path::new(&dest) != recipe.source,
        "The original must stay untouched"
    );
    let mut previous = None;
    // A deleted tracked file is an artist edit, even when the working path is absent.
    if !q.root.join(&dest).try_exists()? {
        let repo = git2::Repository::open(&q.root)?;
        let tree = repo.head()?.peel_to_tree()?;
        ensure!(
            q.root
                .join(format!("{dest}.meta"))
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                && tree.get_path(Path::new(&format!("{dest}.meta"))).is_err(),
            "The destination has existing Unity metadata. Inspect it in Project."
        );
        ensure!(
            tree.get_path(Path::new(&dest)).is_err(),
            "The destination was removed locally. Check Project before staging."
        );
    }
    if q.root.join(&dest).try_exists()? {
        let receipt = prior_on_branch(&q, &base.branch, &rel, &dest)?;
        verify_previous(&q.root, &base.head, &receipt)
            .context("Verify the previously approved Unity identity before replacing this asset")?;
        let old = plain(&q.root, Path::new(&dest))?;
        ensure!(
            old.metadata()?.len() <= LIMIT && sha256_file(&old)? == receipt.sha256,
            "The destination has edits outside Forge. Check it in Project first."
        );
        ensure!(
            receipt.sha256 != expected,
            "This version is already imported."
        );
        previous = Some(receipt.sha256);
    }
    require_no_pending(&q, recipe, &rel)?;
    let path = q.root.join(&rel);
    let dir = staging_directory(&q.root, &rel)?;
    ensure!(
        adjacent(&path, false, &[])?.is_empty(),
        "Move unexpected staging companions aside first"
    );
    write_staged(&dir, &path, bytes)?;
    let report = serde_json::json!({"manualVariant":recipe,"stagedBranch":base.branch,"stagedHead":base.head,"previous":previous});
    let inserted = (|| {
        ensure!(
            resources::submission_siblings(&path)?.is_empty(),
            "Forge variants must contain their model resources"
        );
        q.db.insert_review_item(
            SERIES,
            None,
            kind,
            kind.owner(),
            &q.root,
            &rel,
            &report,
            false,
            "Manual variant · human approval required",
            &[],
            expected,
        )
    })();
    let id = match inserted {
        Ok(id) => id,
        Err(e) => {
            // Never remove a submission with an ambiguous database result or altered bytes.
            if q.db
                .review_items(Some(ReviewStatus::Pending))
                .is_ok_and(|rows| rows.iter().all(|r| r.path != rel))
                && plain(&q.root, Path::new(&rel))
                    .is_ok_and(|p| sha256_file(&p).is_ok_and(|sha| sha == expected))
            {
                fs::remove_file(&path).context("Check the unregistered file in staging")?;
            }
            return Err(e);
        }
    };
    pending(&q, q.db.review_item(id)?.context("Missing review")?)
}

fn recheck(q: &Queue, shown: &Pending, discard_only: bool) -> Result<Pending> {
    let row = q.db.review_item(shown.item.id)?.context("Missing review")?;
    let now = pending(q, row)?;
    let mut reviewed = shown.plan.clone();
    if discard_only {
        // Discard removes only the verified staging file. A new or edited
        // destination importer must not trap the artist in a stale review.
        reviewed
            .retained_metadata
            .clone_from(&now.plan.retained_metadata);
    }
    ensure!(
        now.origin == shown.origin
            && now.plan == reviewed
            && now.item.sha256 == shown.item.sha256
            && now.item.auto_report == shown.item.auto_report,
        "Review changed. Refresh Forge."
    );
    Ok(now)
}

pub fn approve(root: &Path, shown: &Pending) -> Result<ImportReceipt> {
    let q = open(root)?;
    let now = recheck(&q, shown, false)?;
    let item = match &now.plan.recovery {
        Some(Recovery::Confirm(receipt)) => recover_receipt(&q.db, now.item.id, receipt)?,
        Some(Recovery::Inspect) => bail!("Inspect the prior Git import first"),
        None => {
            ensure!(
                digest(&read_source(&q.root, &now.origin.source)?) == now.origin.sha256,
                "Source changed. Discard and rebuild the variant."
            );
            let (branch, head) = now.validate_staged_target()?;
            let change = &now.plan.files[0];
            let upscale = upscale::Upscale::read(&now.item)?;
            if let Some(upscale) = &upscale {
                upscale.verify_source_license(&q.root, &now.origin.source)?;
            }
            if sheet::Sheet::read(&now.item)?.is_some() || upscale.is_some() {
                let destinations = now
                    .plan
                    .files
                    .iter()
                    .map(|f| f.destination.clone())
                    .collect::<Vec<_>>();
                sheet::require_new_destinations(&q.root, &destinations)?;
            } else if let Some(old) = &change.current {
                let r = prior_on_branch(&q, branch, &now.item.path, &change.destination)?;
                ensure!(
                    r.sha256 == old.sha256,
                    "The approved replacement target changed"
                );
                verify_previous(&q.root, head, &r)?;
            } else {
                ensure!(
                    q.root
                        .join(format!("{}.meta", change.destination))
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                    "The destination acquired Unity metadata. Inspect it in Project."
                );
            }
            accept_compared(&q.db, now.item.id, &now.plan)?.0
        }
    };
    ImportReceipt::read(&q.db, &item)?.context("Inspect the import receipt before continuing")
}

pub fn discard(root: &Path, shown: &Pending) -> Result<()> {
    let q = open(root)?;
    let now = recheck(&q, shown, true)?;
    ensure!(
        now.plan.recovery.is_none(),
        "Inspect the import receipt before discarding"
    );
    let path = plain(&q.root, Path::new(&now.item.path))?;
    let mut files = verify_included_files(&now.item)?
        .into_iter()
        .map(|file| (path.with_file_name(file.name), file.sha256))
        .collect::<Vec<_>>();
    files.push((path, now.item.sha256));
    reject(&q.db, now.item.id, "Discarded by the artist")?;
    for (file, expected) in files {
        ensure!(
            file.symlink_metadata()?.is_file() && sha256_file(&file)? == expected,
            "Staging changed. File retained."
        );
        fs::remove_file(file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::git;

    fn fixture() -> (tempfile::TempDir, Origin) {
        let tmp = crate::worktree::tests::init_repo();
        let source = PathBuf::from("Assets/Brass Lamp.glb");
        fs::write(tmp.path().join(&source), b"original").unwrap();
        (
            tmp,
            Origin {
                source,
                sha256: digest(b"original"),
                recipe: "Copper".into(),
            },
        )
    }
    fn send(r: &Path, o: &Origin) -> Result<Pending> {
        stage(r, o, AssetKind::Model, b"copper", &digest(b"copper"))
    }

    #[test]
    fn scratch_import_reopens_only_for_the_pending_revision_and_never_approves() -> Result<()> {
        let (tmp, origin) = fixture();
        let root = tmp.path();
        let initial_head = git(root, &["rev-parse", "HEAD"])?;
        let pending = send(root, &origin)?;
        let reply = serde_json::json!({
            "usable": true, "type": "GameObject", "path": "Assets/_Project/forge/Candidate.glb",
            "sha256": pending.item.sha256, "unityVersion": SCRATCH_EDITOR,
            "package": "com.unity.cloud.gltfast", "packageVersion": SCRATCH_GLTFAST,
            "importer": "GLTFast.Editor.GltfImporter", "metadata": "a".repeat(64),
            "meshes": 3, "uniqueMeshes": 2, "importedTriangles": 384, "importedVertices": 1152,
        });
        let summary = "Unity loaded GameObject · 384 triangles";
        let saved = record_scratch_import(root, &pending, &reply, summary)?;
        let restored = history(root, &origin.source)?;
        assert_eq!(restored.pending_scratch.unwrap().recorded_ms, saved.recorded_ms);
        assert_eq!(restored.pending.unwrap().item.id, pending.item.id);
        assert!(restored.current_receipt.is_none());
        assert_eq!(git(root, &["rev-parse", "HEAD"])?, initial_head);
        assert!(!root.join(&pending.plan.files[0].destination).exists());

        let branch = pending.plan.base().unwrap().0;
        git(root, &["checkout", "-qb", "other-scratch-branch"])?;
        let stale = history(root, &origin.source)?;
        assert!(stale.pending_scratch.is_none());
        let stale_pending = stale.pending.unwrap();
        assert!(stale_pending.scratch_extension().is_none());
        assert!(record_scratch_import(root, &stale_pending, &reply, summary).is_err());
        assert!(record_scratch_import(root, &pending, &reply, summary).is_err());
        git(root, &["checkout", branch])?;
        assert_eq!(history(root, &origin.source)?.pending_scratch.unwrap().properties["importedTriangles"], 384);

        discard(root, &pending)?;
        let replacement = send(root, &origin)?;
        assert_eq!(replacement.item.sha256, pending.item.sha256);
        assert_ne!(replacement.item.id, pending.item.id);
        let error = record_scratch_import(root, &pending, &reply, summary).unwrap_err();
        assert!(error.is::<ScratchReviewChanged>());
        assert!(history(root, &origin.source)?.pending_scratch.is_none());
        assert!(!root.join(&replacement.plan.files[0].destination).exists());
        Ok(())
    }

    #[test]
    fn unity_measurement_reopens_only_for_the_verified_asset_and_importer() -> Result<()> {
        let (tmp, origin) = fixture();
        let root = tmp.path();
        let first = approve(root, &send(root, &origin)?)?;
        let metadata = root.join(format!("{}.meta", first.destination));
        let original = fs::read(&metadata)?;
        let mut reply = serde_json::json!({
            "usable":true,"type":"GameObject","path":first.destination,"sha256":first.sha256,
            "meshes":3,"uniqueMeshes":2,"importedVertices":5,"importedTriangles":1,
        });
        let summary = "Unity loaded GameObject · 3 mesh uses";
        assert!(record_unity_import(root, &first, &reply, summary)?.is_none());
        reply["metadata"] = digest(&original).into();
        let saved = record_unity_import(root, &first, &reply, summary)?.unwrap();
        let old = history(root, &origin.source)?.current_import_measurement.unwrap();
        assert_eq!(old.summary, summary);
        assert_eq!(old.properties["importedTriangles"], 1);
        assert_eq!(old.recorded_ms, saved.recorded_ms);

        let mut changed = original.clone();
        changed.extend_from_slice(b"\n");
        fs::write(&metadata, changed)?;
        assert!(history(root, &origin.source)?.current_import_measurement.is_none());
        assert!(record_unity_import(root, &first, &reply, summary).is_err());
        fs::write(&metadata, original)?;
        let replacement = stage(root, &origin, AssetKind::Model, b"blue", &digest(b"blue"))?;
        let second = approve(root, &replacement)?;
        let now = history(root, &origin.source)?;
        assert_eq!(now.current_receipt, Some(second.clone()));
        assert!(now.current_import_measurement.is_none());
        assert!(record_unity_import(root, &first, &reply, summary).is_err());

        let archived = approved_preview(root, &origin, &second)?;
        assert!(archived.unity.selected.is_none());
        let (previous, prior_measurement) = archived.unity.neighbor.unwrap();
        assert_eq!(previous, first);
        assert_eq!(prior_measurement.unwrap().properties["importedTriangles"], 1);

        reply["metadata"] = digest(&fs::read(&metadata)?).into();
        reply["sha256"] = second.sha256.clone().into();
        reply["importedTriangles"] = 2.into();
        assert!(record_unity_import(root, &second, &reply, summary)?.is_some());
        let archived = approved_preview(root, &origin, &second)?;
        assert_eq!(archived.unity.selected.unwrap().properties["importedTriangles"], 2);
        let (peer, previous) = archived.unity.neighbor.unwrap();
        assert_eq!(peer, first);
        assert_eq!(previous.unwrap().properties["importedTriangles"], 1);
        let older = approved_preview(root, &origin, &first)?;
        assert_eq!(older.unity.neighbor.unwrap().0, second);

        let prior_take = send(root, &origin)?;
        let staged = history(root, &origin.source)?.pending_unity.unwrap();
        assert_eq!(staged.current.unwrap().receipt(), &second);
        assert_eq!(staged.proposed.unwrap().receipt(), &first);
        let exact_metadata = fs::read(&metadata)?;
        let mut changed = exact_metadata.clone();
        changed.extend_from_slice(b"\n");
        fs::write(&metadata, changed)?;
        let stale = history(root, &origin.source)?.pending_unity.unwrap();
        assert!(stale.current.is_none() && stale.proposed.is_none());
        fs::write(&metadata, exact_metadata)?;
        discard(root, &prior_take)?;
        stage(root, &origin, AssetKind::Model, b"unmeasured", &digest(b"unmeasured"))?;
        let staged = history(root, &origin.source)?.pending_unity.unwrap();
        assert_eq!(staged.current.unwrap().receipt(), &second);
        assert!(staged.proposed.is_none());
        Ok(())
    }
    fn sheet_fixture() -> (tempfile::TempDir, Origin, Vec<u8>, Vec<u8>) {
        let (tmp, mut origin) = fixture();
        origin.source = PathBuf::from("Assets/Beacon.png");
        origin.recipe = "Sprite sheet · Beacon".into();
        let mut atlas = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2)
            .write_to(&mut atlas, image::ImageFormat::Png)
            .unwrap();
        let atlas = atlas.into_inner();
        let manifest = serde_json::to_vec(&serde_json::json!({
            "version": 1, "name": "Beacon", "image": "Beacon_sheet.png",
            "width": 2, "height": 2, "pixelsPerUnit": 16, "filterMode": "point",
            "frames": [{"name": "idle_01", "x": 1, "y": 0, "w": 1, "h": 1,
                "unityRect": [1, 1, 1, 1], "pivot": [0.5, 0.0]}],
            "animations": [{"name": "idle", "fps": 10, "loop": true, "frames": ["idle_01"]}]
        }))
        .unwrap();
        fs::write(tmp.path().join(&origin.source), b"original").unwrap();
        (tmp, origin, atlas, manifest)
    }

    fn send_sheet(root: &Path, origin: &Origin, atlas: &[u8], manifest: &[u8]) -> Result<Pending> {
        stage_sprite_sheet(
            root,
            origin,
            atlas,
            &digest(atlas),
            manifest,
            &digest(manifest),
        )
    }

    #[test]
    fn sheet_staging_refuses_wrong_pairs_and_allows_only_an_exact_partial_retry() {
        let (tmp, origin, atlas, manifest) = sheet_fixture();
        let root = tmp.path();
        let queue = open(root).unwrap();
        assert!(send_sheet(root, &origin, &atlas, &manifest).is_err());
        drop(queue);
        let mut invalid: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
        invalid["image"] = "Signal_sheet.png".into();
        assert!(send_sheet(root, &origin, &atlas, &serde_json::to_vec(&invalid).unwrap()).is_err());
        assert!(
            stage_sprite_sheet(root, &origin, &atlas, &digest(&atlas), &manifest, &digest(b"old")).is_err()
        );
        let draft = send_sheet(root, &origin, &atlas, &manifest).unwrap();
        let png = root.join(&draft.item.path);
        discard(root, &draft).unwrap();
        fs::write(&png, b"interrupted but changed").unwrap();
        assert!(send_sheet(root, &origin, &atlas, &manifest).is_err());
        assert!(pending_sources(root).unwrap().is_empty());
        fs::write(&png, &atlas).unwrap();
        let resumed = send_sheet(root, &origin, &atlas, &manifest).unwrap();
        assert_eq!(pending_sources(root).unwrap().len(), 1);
        assert_eq!(resumed.plan.files.len(), 2);
        assert_eq!(fs::read(png.with_extension("json")).unwrap(), manifest);
    }

    #[test]
    fn sheet_review_commits_both_exact_files_and_recovers_a_lost_receipt() {
        let (tmp, origin, atlas, manifest) = sheet_fixture();
        let root = tmp.path();
        let draft = send_sheet(root, &origin, &atlas, &manifest).unwrap();
        assert_eq!(draft.plan.files.len(), 2);
        assert!(draft.plan.files.iter().all(|file| file.current.is_none()));
        assert!(send_sheet(root, &origin, &atlas, &manifest).is_err());
        assert_eq!(
            pending_sources(root).unwrap(),
            [(origin.clone(), StagedRevision::from(&draft.item))]
        );
        fs::write(root.join("notes.txt"), "keep").unwrap();
        git(root, &["add", "notes.txt"]).unwrap();
        let sql = |statement: &str| {
            open(root)
                .unwrap()
                .db
                .with(|c| c.execute_batch(statement))
                .unwrap()
        };
        sql(
            "CREATE TRIGGER interrupt BEFORE INSERT ON meta WHEN NEW.key LIKE 'review-import-v1:%' BEGIN SELECT RAISE(ABORT, 'test interruption'); END;",
        );
        assert!(approve(root, &draft).is_err());
        let head = git(root, &["rev-parse", "HEAD"]).unwrap();
        assert_ne!(head.trim(), draft.plan.base().unwrap().1);
        sql("DROP TRIGGER interrupt");
        let recovered = history(root, &origin.source).unwrap().pending.unwrap();
        assert!(matches!(
            &recovered.plan.recovery,
            Some(Recovery::Confirm(_))
        ));
        assert!(discard(root, &recovered).is_err());
        let receipt = approve(root, &recovered).unwrap();
        assert_eq!(receipt.commit, head.trim());
        assert_eq!(receipt.files, 2);
        let destination = root.join(&receipt.destination);
        assert_eq!(fs::read(&destination).unwrap(), atlas);
        assert_eq!(
            fs::read(destination.with_extension("json")).unwrap(),
            manifest
        );
        assert_eq!(fs::read(root.join(&origin.source)).unwrap(), b"original");
        assert_eq!(
            git(root, &["diff", "--cached", "--name-only"])
                .unwrap()
                .trim(),
            "notes.txt"
        );
        assert!(approve(root, &draft).is_err());
        assert!(send_sheet(root, &origin, &atlas, &manifest).is_err());
        assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap(), head);
        assert_eq!(approved_sources(root).unwrap(), [(origin, receipt)]);
    }

    #[test]
    fn newer_sheet_supersedes_the_source_catalog_but_preserves_both_commits() {
        let (tmp, origin, atlas, manifest) = sheet_fixture();
        let root = tmp.path();
        let first = send_sheet(root, &origin, &atlas, &manifest).unwrap();
        let old = approve(root, &first).unwrap();
        let mut timing: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
        timing["animations"][0]["fps"] = 12.into();
        let second = send_sheet(root, &origin, &atlas, &serde_json::to_vec(&timing).unwrap()).unwrap();
        let first_revision = StagedRevision::from(&first.item);
        let second_revision = StagedRevision::from(&second.item);
        assert_eq!(first_revision.revision, second_revision.revision);
        assert_ne!(first_revision.id, second_revision.id);
        let latest = approve(root, &second).unwrap();
        assert_eq!(latest.parent, old.commit);
        assert_ne!(latest.destination, old.destination);
        assert_eq!(old.sha256, latest.sha256);
        assert_eq!(approved_sources(root).unwrap(), [(origin.clone(), latest.clone())]);
        assert!(recheck_approval(root, &origin, &old, ApprovalScope::Catalog)
            .unwrap_err().is::<ApprovalChanged>());
        assert_eq!(approved_preview(root, &origin, &old).unwrap().bytes, atlas);
        recheck_approval(root, &origin, &latest, ApprovalScope::Catalog).unwrap();
    }

    #[test]
    fn reviewed_install_uses_current_approved_files_on_the_receipt_branch() {
        let (tmp, origin, atlas, manifest) = sheet_fixture();
        let root = tmp.path();
        let draft = send_sheet(root, &origin, &atlas, &manifest).unwrap();
        let receipt = approve(root, &draft).unwrap();
        let plan = reviewed_sheet_inputs(root, &origin, &receipt, true).unwrap();
        assert_eq!(plan["sheet"], receipt.destination);
        assert_eq!(plan["sheetSha256"], digest(&atlas));
        assert_eq!(plan["manifestSha256"], digest(&manifest));
        assert_eq!(plan["controller"], true);

        let json = root.join(plan["manifest"].as_str().unwrap());
        fs::write(&json, b"changed").unwrap();
        assert!(reviewed_sheet_inputs(root, &origin, &receipt, false).is_err());
        fs::write(json, manifest).unwrap();
        git(root, &["checkout", "-qb", "other"]).unwrap();
        assert!(reviewed_sheet_inputs(root, &origin, &receipt, false).is_err());
    }

    #[test]
    fn sheet_review_rejects_substitution_stale_source_and_advanced_branch() {
        let (tmp, origin, atlas, manifest) = sheet_fixture();
        let root = tmp.path();
        let draft = send_sheet(root, &origin, &atlas, &manifest).unwrap();
        let png = root.join(&draft.item.path);
        let json = png.with_extension("json");
        fs::write(&json, b"substituted manifest").unwrap();
        assert!(approve(root, &draft).is_err());
        assert!(discard(root, &draft).is_err());
        assert_eq!(fs::read(&json).unwrap(), b"substituted manifest");
        fs::write(&json, &manifest).unwrap();
        let source = root.join(&origin.source);
        fs::write(&source, b"changed").unwrap();
        assert!(approve(root, &draft).is_err());
        fs::write(&source, b"original").unwrap();
        git(root, &["commit", "--allow-empty", "-m", "advance"]).unwrap();
        let reopened = history(root, &origin.source).unwrap().pending.unwrap();
        assert!(approve(root, &reopened).is_err());
        let unrelated = png.with_file_name("notes.txt");
        fs::write(&unrelated, b"keep").unwrap();
        discard(root, &reopened).unwrap();
        assert!(!png.exists() && !json.exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }

    #[test]
    fn manual_review_persists_and_only_commits_the_verified_asset_once() {
        let (tmp, o) = fixture();
        let root = tmp.path();
        fs::write(root.join("Unrelated.txt"), "mine").unwrap();
        git(root, &["add", "Unrelated.txt"]).unwrap();
        let head = git(root, &["rev-parse", "HEAD"]).unwrap();
        let draft = send(root, &o).unwrap();
        assert!(send(root, &o).is_err());
        let target = root.join(&draft.plan.files[0].destination);
        assert!(!target.exists());
        let reloaded = history(root, &o.source).unwrap().pending.unwrap();
        let receipt = approve(root, &reloaded).unwrap();
        assert_eq!(receipt.parent, head.trim());
        assert_eq!(
            receipt.commit,
            git(root, &["rev-parse", "HEAD"]).unwrap().trim()
        );
        assert_eq!(
            git(root, &["diff", "--cached", "--name-only"])
                .unwrap()
                .trim(),
            "Unrelated.txt"
        );
        assert_eq!(fs::read(target).unwrap(), b"copper");
        assert_eq!(fs::read(root.join(&o.source)).unwrap(), b"original");
        assert!(approve(root, &draft).is_err());
        assert!(send(root, &o).is_err());
        let history = history(root, &o.source).unwrap();
        assert!(history.pending.is_none());
        assert_eq!(history.receipts, vec![(o, receipt)]);
    }

    #[test]
    fn stale_staged_source_and_unreviewed_companion_cannot_be_imported() {
        let (tmp, o) = fixture();
        let r = tmp.path();
        let plan = send(r, &o).unwrap();
        let staged = r.join(&plan.item.path);
        let companion = staged.with_extension("png");
        fs::write(&companion, "extra").unwrap();
        assert!(approve(r, &plan).is_err());
        fs::remove_file(companion).unwrap();
        fs::write(&staged, "changed").unwrap();
        assert!(approve(r, &plan).is_err());
        assert!(discard(r, &plan).is_err());
        assert_eq!(fs::read(&staged).unwrap(), b"changed");
        fs::write(&staged, "copper").unwrap();
        fs::write(r.join(&o.source), "changed").unwrap();
        assert!(approve(r, &plan).is_err());
        discard(r, &plan).unwrap();
        assert!(!staged.exists());
        assert!(!r.join(&plan.plan.files[0].destination).exists());
        assert!(send(r, &o).is_err());
    }

    #[test]
    fn discard_and_restage_invalidates_the_former_choice_and_branch() {
        let (tmp, o) = fixture();
        let root = tmp.path();
        let draft = send(root, &o).unwrap();
        discard(root, &draft).unwrap();
        let new = send(root, &o).unwrap();
        assert_eq!(new.item.revision, 2);
        assert!(approve(root, &draft).is_err());
        git(root, &["checkout", "-q", "-b", "elsewhere"]).unwrap();
        assert!(approve(root, &new).is_err());
        let refreshed = history(root, &o.source).unwrap().pending.unwrap();
        assert!(approve(root, &refreshed).is_err());
        assert!(!root.join(&new.plan.files[0].destination).exists());
    }

    #[test]
    fn never_overwrite_a_destination_that_appears_during_review() {
        let (tmp, o) = fixture();
        let root = tmp.path();
        let draft = send(root, &o).unwrap();
        let dest = root.join(&draft.plan.files[0].destination);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, "artist").unwrap();
        assert!(approve(root, &draft).is_err());
        let reloaded = history(root, &o.source).unwrap().pending.unwrap();
        assert!(approve(root, &reloaded).is_err());
        discard(root, &reloaded).unwrap();
        assert!(send(root, &o).is_err());
        assert_eq!(fs::read(dest).unwrap(), b"artist");
    }

    #[test]
    fn replaced_version_has_its_own_receipt_and_preserves_the_unity_id() {
        let (tmp, mut o) = fixture();
        let root = tmp.path();
        let first = approve(root, &send(root, &o).unwrap()).unwrap();
        let dest = root.join(&first.destination);
        let meta = dest.with_extension("glb.meta");
        let id = fs::read(&meta).unwrap();
        o.recipe = "Jade".into();
        let next = stage(root, &o, AssetKind::Model, b"jade", &digest(b"jade")).unwrap();
        assert_eq!(next.plan.files[0].action(), "Replace");
        let last = approve(root, &next).unwrap();
        assert_eq!(last.parent, first.commit);
        assert_eq!(last.revision, 2);
        assert_eq!(fs::read(&meta).unwrap(), id);
        let h = history(root, &o.source).unwrap();
        assert_eq!(h.current, Some(digest(b"jade")));
        assert_eq!(h.receipts.len(), 2);
        assert_eq!(h.receipts[0].1, last);
        fs::write(&dest, b"painted").unwrap();
        assert!(history(root, &o.source).unwrap().current.is_none());
        assert!(send(root, &o).is_err());
        fs::remove_file(&dest).unwrap();
        assert!(send(root, &o).is_err());
    }

    #[test]
    fn catalog_rechecks_the_source_after_decoding_and_history_remains_pinned() {
        use ApprovalScope::{Catalog, History};
        let (tmp, mut original) = fixture();
        let root = tmp.path();
        let first = approve(root, &send(root, &original).unwrap()).unwrap();
        let mut other = original.clone();
        other.source = "Assets/House/Brass Lamp.glb".into();
        fs::create_dir(root.join("Assets/House")).unwrap();
        fs::write(root.join(&other.source), b"original").unwrap();
        let sibling = approve(root, &send(root, &other).unwrap()).unwrap();
        assert_ne!(first.destination, sibling.destination);
        let stale = original.clone();
        original.recipe = "Jade".into();
        let pending = stage(root, &original, AssetKind::Model, b"jade", &digest(b"jade")).unwrap();
        assert_eq!(
            preview_revision(root, &stale, &first, Catalog)
                .unwrap()
                .bytes,
            b"copper"
        );
        let fresh = approve(root, &pending).unwrap();
        assert!(recheck_approval(root, &stale, &first, Catalog)
            .unwrap_err()
            .is::<ApprovalChanged>());
        assert!(preview_revision(root, &stale, &first, Catalog)
            .unwrap_err()
            .is::<ApprovalChanged>());
        assert!(recheck_approval(root, &other, &sibling, Catalog).is_ok());
        assert_eq!(
            preview_revision(root, &stale, &first, History)
                .unwrap()
                .newer
                .unwrap()
                .1,
            fresh
        );
        let latest = approved_sources(root).unwrap();
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0].1, fresh);
        let q = open(root).unwrap();
        q.db.with(|c| {
            c.execute(
                "DELETE FROM meta WHERE key=?1",
                [ImportReceipt::key(fresh.id)],
            )
        })
        .unwrap();
        drop(q);
        assert!(approved_sources(root).is_err());
        assert!(recheck_approval(root, &stale, &first, Catalog).is_err());
    }

    #[test]
    fn two_editors_confirming_the_same_pending_file_create_one_commit() {
        use std::sync::Barrier;
        let (tmp, o) = fixture();
        let root = tmp.path();
        let first = send(root, &o).unwrap();
        let second = history(root, &o.source).unwrap().pending.unwrap();
        let base = git(root, &["rev-parse", "HEAD"]).unwrap();
        let start = Barrier::new(2);
        let action = |p: &Pending| {
            start.wait();
            approve(root, p)
        };
        let results = std::thread::scope(|scope| {
            let a = scope.spawn(|| action(&first));
            let b = scope.spawn(|| action(&second));
            [a.join().unwrap(), b.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(approve(root, &first).is_err());
        assert!(discard(root, &second).is_err());
        let rows = approved_sources(root).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1.parent, base.trim());
        assert_eq!(
            rows[0].1.commit,
            git(root, &["rev-parse", "HEAD"]).unwrap().trim()
        );
        assert!(pending_sources(root).unwrap().is_empty());
    }

    #[test]
    fn approval_index_survives_moved_sources_and_missing_destination_without_restoring_them() {
        let (tmp, mut o) = fixture();
        let root = tmp.path();
        assert!(approved_sources(root).unwrap().is_empty());
        assert!(!git_dir(root).unwrap().join("mags-forge-v1.sqlite").exists());
        let first = approve(root, &send(root, &o).unwrap()).unwrap();
        o.recipe = "Jade".into();
        let pending = stage(root, &o, AssetKind::Model, b"jade", &digest(b"jade")).unwrap();
        assert_eq!(approved_sources(root).unwrap()[0].1, first);
        assert_eq!(pending_sources(root).unwrap().len(), 1);
        let last = approve(root, &pending).unwrap();
        fs::rename(root.join(&o.source), root.join("Assets/moved.glb")).unwrap();
        fs::remove_file(root.join(&last.destination)).unwrap();
        let before = git(root, &["status", "--porcelain"]).unwrap();
        let rows = approved_sources(root).unwrap();
        assert_eq!(rows, [(o.clone(), last.clone())]);
        let file = approved_preview(root, &o, &last).unwrap();
        assert_eq!(file.bytes, b"jade");
        assert_eq!(file.older.unwrap().1, first);
        assert!(!root.join(&o.source).exists());
        assert!(!root.join(&last.destination).exists());
        assert_eq!(git(root, &["status", "--porcelain"]).unwrap(), before);
        assert_eq!(
            git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
            last.commit
        );
    }

    #[test]
    fn approved_preview_walks_past_recent_receipts_without_using_the_working_file() {
        let (tmp, mut o) = fixture();
        let root = tmp.path();
        let mut versions = vec![];
        for n in 0..10 {
            let bytes = format!("version {n}");
            o.recipe = format!("Tint {n}");
            let p = stage(
                root,
                &o,
                AssetKind::Model,
                bytes.as_bytes(),
                &digest(bytes.as_bytes()),
            )
            .unwrap();
            versions.push((o.clone(), approve(root, &p).unwrap()));
        }
        let h = history(root, &o.source).unwrap();
        assert_eq!(h.receipts.len(), 8);
        fs::write(root.join(&o.source), b"updated source").unwrap();
        let dest = root.join(&versions[9].1.destination);
        fs::write(&dest, b"local update").unwrap();
        let dirty = git(root, &["status", "--porcelain"]).unwrap();
        let mut picked = Some(h.receipts[0].clone());
        for n in (0..10).rev() {
            let (origin, receipt) = picked.unwrap();
            let file = approved_preview(root, &origin, &receipt).unwrap();
            assert_eq!(file.bytes, format!("version {n}").as_bytes());
            assert_eq!(file.newer.as_ref(), versions.get(n + 1));
            picked = file.older;
        }
        assert!(picked.is_none());
        assert_eq!(git(root, &["status", "--porcelain"]).unwrap(), dirty);
        assert_eq!(fs::read(dest).unwrap(), b"local update");
        assert_eq!(
            git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
            versions[9].1.commit
        );
        assert!(approved_preview(root, &versions[2].0, &versions[3].1).is_err());
        let mut false_receipt = versions[0].1.clone();
        false_receipt.commit.clone_from(&versions[1].1.commit);
        assert!(approved_preview(root, &versions[0].0, &false_receipt).is_err());
        let q = open(root).unwrap();
        let mut corrupt = versions[1].1.clone();
        corrupt.commit.clone_from(&versions[2].1.commit);
        corrupt.parent.clone_from(&versions[2].1.parent);
        q.db.meta_set(
            &ImportReceipt::key(corrupt.id),
            &serde_json::to_string(&corrupt).unwrap(),
        )
        .unwrap();
        drop(q);
        assert!(approved_preview(root, &versions[1].0, &corrupt)
            .unwrap_err()
            .to_string()
            .contains("SHA-256"));
    }

    #[test]
    fn changed_unity_identity_blocks_replacement_even_after_staging() {
        let (tmp, o) = fixture();
        let root = tmp.path();
        let first = approve(root, &send(root, &o).unwrap()).unwrap();
        let meta = root.join(format!("{}.meta", first.destination));
        let mut settings = fs::read_to_string(&meta).unwrap();
        settings.push_str(
            "
fixtureSetting: 1
",
        );
        fs::write(&meta, &settings).unwrap();
        let proposal = stage(root, &o, AssetKind::Model, b"jade", &digest(b"jade")).unwrap();
        fs::write(&meta, crate::unity_meta::meta_for_file(&"a".repeat(32))).unwrap();
        assert!(history(root, &o.source).unwrap().current.is_none());
        assert!(approve(root, &proposal).is_err());
        assert_eq!(
            git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
            first.commit
        );
        fs::write(&meta, &settings).unwrap();
        assert_eq!(approve(root, &proposal).unwrap().parent, first.commit);
        assert_eq!(fs::read_to_string(&meta).unwrap(), settings);
    }

    #[test]
    fn newly_appeared_metadata_cannot_claim_the_new_import() {
        let (tmp, o) = fixture();
        let root = tmp.path();
        let p = send(root, &o).unwrap();
        let dest = root.join(&p.plan.files[0].destination);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        let meta = dest.with_extension("glb.meta");
        fs::write(&meta, b"unrelated").unwrap();
        assert!(approve(root, &p).is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read(&meta).unwrap(), b"unrelated");
        discard(root, &p).unwrap();
        assert!(send(root, &o).is_err());
    }

    #[test]
    fn other_branch_receipts_do_not_shadow_the_checked_out_approval() {
        let (tmp, o) = fixture();
        let root = tmp.path();
        git(root, &["checkout", "-qb", "art-a"]).unwrap();
        let first = approve(root, &send(root, &o).unwrap()).unwrap();
        git(root, &["checkout", "-qb", "art-b", &first.parent]).unwrap();
        let alternate = stage(root, &o, AssetKind::Model, b"jade", &digest(b"jade")).unwrap();
        approve(root, &alternate).unwrap();
        git(root, &["checkout", "art-a"]).unwrap();
        let h = history(root, &o.source).unwrap();
        assert_eq!(h.current_receipt.as_ref(), Some(&first));
        let replacement = stage(root, &o, AssetKind::Model, b"blue", &digest(b"blue")).unwrap();
        assert_eq!(approve(root, &replacement).unwrap().parent, first.commit);
    }

    #[test]
    fn missing_source_stays_discoverable_and_discardable_without_approval() {
        let (tmp, o) = fixture();
        let r = tmp.path();
        assert!(pending_sources(r).unwrap().is_empty());
        assert!(!git_dir(r).unwrap().join("mags-forge-v1.sqlite").exists());
        let v = send(r, &o).unwrap();
        fs::remove_file(r.join(&o.source)).unwrap();
        let indexed = pending_sources(r).unwrap();
        assert_eq!(indexed.len(), 1);
        assert_eq!(indexed[0].0, o);
        assert_eq!(indexed[0].1.revision, 1);
        assert_eq!(staged_preview(r, &v).unwrap(), b"copper");
        assert!(approve(r, &v).is_err());
        discard(r, &v).unwrap();
        assert!(staged_preview(r, &v).is_err());
        assert!(pending_sources(r).unwrap().is_empty());
    }

    #[test]
    fn interrupted_receipt_recovers_exactly_one_commit_and_never_replays() {
        let (tmp, o) = fixture();
        let r = tmp.path();
        let staged = send(r, &o).unwrap();
        let run = |sql: &str| open(r).unwrap().db.with(|c| c.execute_batch(sql)).unwrap();
        run("CREATE TRIGGER interrupt BEFORE INSERT ON meta WHEN NEW.key LIKE 'review-import-v1:%' BEGIN SELECT RAISE(ABORT, 'test interruption'); END;");
        assert!(approve(r, &staged).is_err());
        let committed = git(r, &["rev-parse", "HEAD"]).unwrap();
        assert_ne!(committed.trim(), staged.plan.base().unwrap().1);
        run("DROP TRIGGER interrupt");
        assert!(approve(r, &staged).is_err());
        let pending = history(r, &o.source).unwrap().pending.unwrap();
        assert!(matches!(pending.plan.recovery, Some(Recovery::Confirm(_))));
        assert!(discard(r, &pending).is_err());
        let receipt = approve(r, &pending).unwrap();
        assert_eq!(receipt.commit, committed.trim());
        assert!(approve(r, &pending).is_err());
        assert_eq!(git(r, &["rev-parse", "HEAD"]).unwrap(), committed);
    }

    #[test]
    fn failed_queue_insert_rolls_back_and_competing_operations_are_refused() {
        let (tmp, o) = fixture();
        let r = tmp.path();
        let q = open(r).unwrap();
        assert!(send(r, &o).is_err());
        q.db.with(|c|c.execute_batch("CREATE TRIGGER interrupt BEFORE INSERT ON review_items BEGIN SELECT RAISE(ABORT, 'interrupted'); END;")).unwrap();
        drop(q);
        assert!(send(r, &o).is_err());
        assert!(!r
            .join(stage_path(&o.source, AssetKind::Model).unwrap())
            .exists());
        open(r)
            .unwrap()
            .db
            .with(|c| c.execute_batch("DROP TRIGGER interrupt"))
            .unwrap();
        assert!(send(r, &o).is_ok());
    }

    #[test]
    fn preview_without_git_never_creates_a_queue_or_stages_a_pointer() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        fs::create_dir(r.join("Assets")).unwrap();
        let path = Path::new("Assets/lamp.glb");
        fs::write(
            r.join(path),
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 2048\n",
                "a".repeat(64)
            ),
        )
        .unwrap();
        assert!(read_source(r, path).is_err());
        assert!(!history(r, path).unwrap().writable);
        assert!(!r.join(".git").exists());
        assert!(stage_path(path, AssetKind::Audio).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn linked_source_or_staging_folder_is_refused() {
        let (tmp, mut o) = fixture();
        let r = tmp.path();
        std::os::unix::fs::symlink(r.join(&o.source), r.join("Assets/link.glb")).unwrap();
        let src = std::mem::replace(&mut o.source, "Assets/link.glb".into());
        assert!(send(r, &o).is_err());
        o.source = src;
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), r.join("_Staging")).unwrap();
        assert!(send(r, &o).is_err());
        assert!(outside.path().read_dir().unwrap().next().is_none());
    }
}
