//! Isolated Unity import reports bound to the exact Tier-2 file sets.
use super::*;
use anyhow::ensure;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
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
        || !matches!(
            extension(&primary.destination),
            Some("gltf" | "glb" | "png" | "wav")
        )
        || primary.proposed.bytes > MAX_ASSET
        || primary
            .current
            .as_ref()
            .is_some_and(|file| file.bytes > MAX_ASSET)
    {
        return false;
    }
    if matches!(extension(&primary.destination), Some("glb" | "gltf")) {
        return plan.importer_for(0).is_some();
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
    pub resources: BTreeMap<String, Vec<u8>>,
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

    pub fn verify_current(&self, db: &Db, item: &ReviewItem, plan: &ImportPlan) -> Result<()> {
        ensure!(self.key == prepare(db, item, plan)?.key, ReviewChanged);
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Measurement {
    pub properties: Value,
    pub metadata_sha256: String,
    pub copied_metadata: bool,
    #[serde(default)]
    pub resources: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Report {
    fingerprint: String,
    pub current: Option<Measurement>,
    pub proposed: Measurement,
}

fn fingerprint(item: &ReviewItem, plan: &ImportPlan) -> Result<String> {
    let identity = (
        item.id,
        item.revision,
        item.created_ms,
        &item.worktree,
        &item.idea_id,
        &item.path,
        plan.base(),
        &plan.files,
        &plan.retained_metadata,
    );
    let encoded = if plan.current_model_links().is_empty() {
        serde_json::to_vec(&identity)?
    } else {
        serde_json::to_vec(&(identity, plan.current_model_links(), &plan.current_model_importers))?
    };
    Ok(forge::digest(&encoded))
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

fn metadata(
    item: &ReviewItem,
    plan: &ImportPlan,
    index: usize,
    current: bool,
) -> Result<Option<Vec<u8>>> {
    let target = format!("{}.meta", plan.files[index].destination);
    let staged = Path::new(&item.path);
    let read_meta = |path: &Path, sha: &str| read_exact(&item.worktree, path, sha, MAX_METADATA);
    let supplied = match plan.importer_for(index).context("Missing importer plan")? {
        ImporterPlan::Generate => Ok(None),
        ImporterPlan::Retain(sha) => read_meta(Path::new(&target), sha).map(Some),
        ImporterPlan::Included(meta) if current => meta
            .current
            .as_ref()
            .map(|file| read_meta(Path::new(&target), &file.sha256))
            .transpose(),
        ImporterPlan::Included(meta) => read_meta(
            &staged.with_file_name(&meta.proposed.name),
            &meta.proposed.sha256,
        )
        .map(Some),
    }?;
    let asset = &plan.files[index].destination;
    // The Git plan retains the sidecar hash and GUID. A generated identity
    // has no configured importer settings to replay at a different path.
    Ok(supplied.filter(|bytes| {
        !asset.starts_with("Assets/_Project/Art/Models/")
            || !crate::unity_meta::is_generated_file_meta(asset, bytes)
    }))
}

fn read_side(
    item: &ReviewItem,
    plan: &ImportPlan,
    index: usize,
    current: bool,
    remaining: &mut u64,
) -> Result<Vec<u8>> {
    let entry = &plan.files[index];
    let (path, file) = if current {
        let file = entry
            .current
            .as_ref()
            .context("Current is missing a reviewed linked file.")?;
        (PathBuf::from(&entry.destination), file)
    } else {
        (
            Path::new(&item.path).with_file_name(&entry.proposed.name),
            &entry.proposed,
        )
    };
    *remaining = remaining
        .checked_sub(file.bytes)
        .context("Each Unity comparison side must fit within 16 MiB")?;
    let bytes = read_exact(&item.worktree, &path, &file.sha256, file.bytes)?;
    ensure!(bytes.len() as u64 == file.bytes, ReviewChanged);
    Ok(bytes)
}

fn collect_side(
    item: &ReviewItem,
    plan: &ImportPlan,
    current: bool,
) -> Result<Input> {
    let primary = &plan.files[0];
    let primary_metadata = metadata(item, plan, 0, current)?;
    let mut remaining = MAX_ASSET
        - primary_metadata
            .as_ref()
            .map_or(0, |data| data.len() as u64);
    let bytes = read_side(item, plan, 0, current, &mut remaining)?;
    let mut resources = BTreeMap::new();
    if matches!(extension(&primary.destination), Some("glb" | "gltf")) {
        let mut names = BTreeSet::new();
        for path in resources::gltf_review_resources_from_slice(&bytes)? {
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .context("Invalid glTF resource name")?;
            ensure!(
                path.as_os_str() == name
                    && name != primary.proposed.name
                    && matches!(extension(name), Some("bin" | "png" | "jpg" | "jpeg"))
                    && names.insert(name.to_lowercase()),
                "Unity needs distinct reviewed sibling buffers or PNG/JPEG textures."
            );
            let target = Path::new(&primary.destination).with_file_name(name);
            let mut matches = plan.files.iter().enumerate().filter(|(_, change)| {
                change.proposed.name == name && Path::new(&change.destination) == target
            });
            let (linked, importer) = if let Some((index, _)) = matches.next() {
                ensure!(matches.next().is_none(), "Ambiguous reviewed linked file: {name}");
                (
                    read_side(item, plan, index, current, &mut remaining)?,
                    metadata(item, plan, index, current)?,
                )
            } else {
                ensure!(current, "Missing reviewed linked file: {name}");
                let file = plan.current_model_links().get(name)
                    .with_context(|| format!("Missing reviewed Current file: {name}"))?;
                remaining = remaining.checked_sub(file.bytes)
                    .context("Each Unity comparison side must fit within 16 MiB")?;
                let data = read_exact(&item.worktree, &target, &file.sha256, file.bytes)?;
                ensure!(data.len() as u64 == file.bytes, ReviewChanged);
                let importer = plan.current_model_importers.get(name).map(|file| {
                    let path = target.with_file_name(&file.name);
                    let bytes = read_exact(&item.worktree, &path, &file.sha256, MAX_METADATA)?;
                    ensure!(bytes.len() as u64 == file.bytes, ReviewChanged);
                    Ok::<_, anyhow::Error>(bytes)
                }).transpose()?.filter(|bytes| {
                    !target.to_str().is_some_and(|path| crate::unity_meta::is_generated_file_meta(path, bytes))
                });
                (data, importer)
            };
            resources.insert(name.to_owned(), linked);
            if let Some(importer) = importer {
                remaining = remaining
                    .checked_sub(importer.len() as u64)
                    .context("Each Unity comparison side must fit within 16 MiB")?;
                resources.insert(format!("{name}.meta"), importer);
            }
        }
    }
    Ok(Input {
        bytes,
        metadata: primary_metadata,
        sha256: if current {
            primary
                .current
                .as_ref()
                .context("Missing Current file")?
                .sha256
                .clone()
        } else {
            primary.proposed.sha256.clone()
        },
        resources,
    })
}

pub fn prepare(
    db: &Db,
    item: &ReviewItem,
    shown: &ImportPlan,
) -> Result<Snapshot> {
    let row = current_row(db, item)?;
    ensure!(
        supported(shown),
        "Select a reviewed PNG, WAV or glTF model for a scratch comparison."
    );
    let plan = import_plan(&row)?;
    ensure!(plan == *shown, ReviewChanged);
    verify_included_files(&row)?;
    let primary = &plan.files[0];
    Ok(Snapshot {
        key: fingerprint(&row, &plan)?,
        extension: extension(&primary.destination)
            .context("Missing extension")?
            .into(),
        current: primary
            .current
            .as_ref()
            .map(|_| collect_side(&row, &plan, true))
            .transpose()?,
        proposed: collect_side(&row, &plan, false)?,
    })
}

pub fn resource_hashes(resources: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    resources
        .iter()
        .map(|(name, data)| (name.clone(), forge::digest(data)))
        .collect()
}

fn record_key(id: i64) -> String {
    format!("review-unity-comparison-v1:{id}")
}

/// Reload only a matching report. Its fingerprint includes the branch, exact
/// reviewed files, the current file and retained or submitted importer hashes.
pub fn read(
    db: &Db,
    item: &ReviewItem,
    plan: &ImportPlan,
) -> Result<Option<Report>> {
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
    let Ok(snapshot) = prepare(db, item, plan) else {
        return Ok(None);
    };
    let matches = |input: &Input, saved: &Measurement| {
        saved.resources == resource_hashes(&input.resources)
            && saved.copied_metadata == input.metadata.is_some()
            && linked_measurements_match(&saved.properties, &saved.resources)
    };
    Ok((matches(&snapshot.proposed, &report.proposed)
        && snapshot
            .current
            .as_ref()
            .zip(report.current.as_ref())
            .is_none_or(|(input, saved)| matches(input, saved)))
    .then_some(report))
}

fn linked_measurements_match(properties: &Value, resources: &BTreeMap<String, String>) -> bool {
    properties["linkedTextures"].as_object().is_none_or(|textures| {
        textures.keys().all(|name| resources.contains_key(name))
    })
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
        let resources = resource_hashes(&input.resources);
        ensure!(
            (resources.is_empty() && result.get("resources").is_none())
                || result["resources"] == serde_json::to_value(&resources)?,
            "Unity did not verify the reviewed linked files."
        );
        ensure!(
            linked_measurements_match(&properties, &resources),
            "Unity reported measurements for an unreviewed linked texture."
        );
        Ok(Measurement {
            properties,
            metadata_sha256,
            copied_metadata: input.metadata.is_some(),
            resources,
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
