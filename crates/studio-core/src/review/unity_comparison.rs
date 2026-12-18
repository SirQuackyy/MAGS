//! An isolated import report for a complete, self-contained Tier-2 comparison.
use super::*;
use anyhow::ensure;
use serde_json::Value;
use std::fs::File;
use std::io::Read;

const MAX_ASSET: u64 = 16 * 1024 * 1024;
const MAX_METADATA: u64 = 256 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("The review or its importer changed during the Unity check. Refresh Review.")]
pub struct ReviewChanged;

pub fn supported(plan: &ImportPlan) -> bool {
    let Some(primary) = plan.files.first() else {
        return false;
    };
    if plan.base().is_none()
        || plan.recovery.is_some()
        || !matches!(extension(&primary.destination), Some("glb" | "png" | "wav"))
        || primary.proposed.bytes > MAX_ASSET
        || primary
            .current
            .as_ref()
            .is_some_and(|file| file.bytes > MAX_ASSET)
    {
        return false;
    }
    match (plan.importer_for(0), plan.files.as_slice()) {
        (Some(ImporterPlan::Generate | ImporterPlan::Retain(_)), [_]) => true,
        (Some(ImporterPlan::Included(meta)), [_, other]) if meta == other => {
            meta.proposed.bytes <= MAX_METADATA
                && meta
                    .current
                    .as_ref()
                    .is_none_or(|file| file.bytes <= MAX_METADATA)
        }
        _ => false,
    }
}

fn extension(path: &str) -> Option<&str> {
    Path::new(path).extension()?.to_str()
}

pub struct Input {
    pub bytes: Vec<u8>,
    pub metadata: Option<Vec<u8>>,
    pub sha256: String,
}

pub struct Snapshot {
    key: String,
    extension: String,
    pub current: Option<Input>,
    pub proposed: Input,
}

impl Snapshot {
    pub fn extension(&self) -> &str {
        &self.extension
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Measurement {
    pub properties: Value,
    pub metadata_sha256: String,
    pub copied_metadata: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Report {
    fingerprint: String,
    pub current: Option<Measurement>,
    pub proposed: Measurement,
}

fn fingerprint(item: &ReviewItem, plan: &ImportPlan) -> Result<String> {
    Ok(forge::digest(&serde_json::to_vec(&(
        item.id,
        item.revision,
        item.created_ms,
        &item.worktree,
        &item.idea_id,
        &item.path,
        plan.base(),
        &plan.files,
        &plan.retained_metadata,
    ))?))
}

fn read_exact(root: &Path, rel: &Path, hash: &str, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(forge::plain(root, rel)?)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty()
            && bytes.len() as u64 <= limit
            && forge::digest(&bytes) == hash
            && crate::gitops::inspection::lfs_pointer(&bytes).is_none(),
        ReviewChanged
    );
    Ok(bytes)
}

fn current_row(db: &Db, item: &ReviewItem) -> Result<ReviewItem> {
    let row = db.review_item(item.id)?.ok_or(ReviewChanged)?;
    ensure!(
        row.status == ReviewStatus::Pending
            && row.revision == item.revision
            && row.sha256 == item.sha256
            && row.created_ms == item.created_ms
            && row.worktree == item.worktree
            && row.path == item.path
            && row.idea_id == item.idea_id
            && row.role == item.role
            && row.kind == item.kind,
        ReviewChanged
    );
    Ok(row)
}

pub fn prepare(db: &Db, item: &ReviewItem, shown: &ImportPlan) -> Result<Snapshot> {
    let row = current_row(db, item)?;
    ensure!(
        supported(shown),
        "Select a self-contained PNG, WAV or embedded GLB for a scratch comparison."
    );
    let plan = import_plan(&row)?;
    ensure!(plan == *shown, ReviewChanged);
    verify_included_files(&row)?;
    let primary = &plan.files[0];
    let rel = Path::new(&row.path);
    let meta_path = format!("{}.meta", primary.destination);
    let read_meta = |path: &Path, sha: &str| read_exact(&row.worktree, path, sha, MAX_METADATA);
    let (current_meta, proposed_meta) =
        match plan.importer_for(0).context("Missing importer plan")? {
            ImporterPlan::Generate => (None, None),
            ImporterPlan::Retain(sha) => {
                let metadata = read_meta(Path::new(&meta_path), sha)?;
                (Some(metadata.clone()), Some(metadata))
            }
            ImporterPlan::Included(meta) => (
                meta.current
                    .as_ref()
                    .map(|file| read_meta(Path::new(&meta_path), &file.sha256))
                    .transpose()?,
                Some(read_meta(
                    &rel.with_file_name(&meta.proposed.name),
                    &meta.proposed.sha256,
                )?),
            ),
        };
    let input = |path: &Path, file: &IncludedFile, metadata| -> Result<Input> {
        let bytes = read_exact(&row.worktree, path, &file.sha256, MAX_ASSET)?;
        ensure!(bytes.len() as u64 == file.bytes, ReviewChanged);
        Ok(Input {
            bytes,
            metadata,
            sha256: file.sha256.clone(),
        })
    };
    Ok(Snapshot {
        key: fingerprint(&row, &plan)?,
        extension: extension(&primary.destination)
            .context("Missing extension")?
            .into(),
        current: primary
            .current
            .as_ref()
            .map(|file| input(Path::new(&primary.destination), file, current_meta))
            .transpose()?,
        proposed: input(rel, &primary.proposed, proposed_meta)?,
    })
}

fn record_key(id: i64) -> String {
    format!("review-unity-comparison-v1:{id}")
}

/// Reload only a matching report. Its fingerprint includes the branch, exact
/// reviewed files, the current file and retained or submitted importer hashes.
pub fn read(db: &Db, item: &ReviewItem, plan: &ImportPlan) -> Result<Option<Report>> {
    if !supported(plan) {
        return Ok(None);
    }
    let Some(raw) = db.meta_get(&record_key(item.id))? else {
        return Ok(None);
    };
    let Ok(report) = serde_json::from_str::<Report>(&raw) else {
        return Ok(None);
    };
    let dest = &plan.files[0].destination;
    let valid = |measurement: &Measurement| {
        measurement.metadata_sha256.len() == 64
            && measurement
                .metadata_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
            && forge::measured_properties(Path::new(dest), &measurement.properties)
                .is_some_and(|value| value == measurement.properties)
    };
    if report.fingerprint != fingerprint(item, plan)?
        || report.current.is_some() != plan.files[0].current.is_some()
        || !valid(&report.proposed)
        || report.current.as_ref().is_some_and(|value| !valid(value))
    {
        return Ok(None);
    }
    match prepare(db, item, plan) {
        Ok(_) => Ok(Some(report)),
        Err(_) => Ok(None),
    }
}

pub fn record(
    db: &Db,
    item: &ReviewItem,
    shown: &ImportPlan,
    snapshot: &Snapshot,
    current: Option<&Value>,
    proposed: &Value,
) -> Result<Report> {
    let fresh = prepare(db, item, shown)?;
    ensure!(
        snapshot.key == fresh.key && current.is_some() == fresh.current.is_some(),
        ReviewChanged
    );
    let side = |input: &Input, result: &Value| -> Result<Measurement> {
        let (properties, metadata_sha256) = forge::inspect_scratch_result(
            snapshot.extension(),
            &input.sha256,
            &shown.files[0].destination,
            result,
        )?;
        Ok(Measurement {
            properties,
            metadata_sha256,
            copied_metadata: input.metadata.is_some(),
        })
    };
    let report = Report {
        fingerprint: fresh.key,
        current: fresh
            .current
            .as_ref()
            .zip(current)
            .map(|(input, value)| side(input, value))
            .transpose()?,
        proposed: side(&fresh.proposed, proposed)?,
    };
    // The revision can be superseded by a separate process after the file
    // check. Keep the final pending-row condition and write in one statement.
    let body = serde_json::to_string(&report)?;
    let saved = db.with(|c| {
        c.execute(
            "INSERT INTO meta(key,value) SELECT ?1,?2 WHERE EXISTS (
            SELECT 1 FROM review_items WHERE id=?3 AND status='pending'
                AND revision=?4 AND sha256=?5 AND created_ms=?6)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![
                record_key(item.id),
                body,
                item.id,
                item.revision,
                item.sha256,
                item.created_ms
            ],
        )
    })?;
    ensure!(saved == 1, ReviewChanged);
    Ok(report)
}

#[cfg(test)]
mod tests;
