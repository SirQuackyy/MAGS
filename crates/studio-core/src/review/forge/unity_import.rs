//! Retained measurements are tied to the exact approved file and importer metadata.
use super::*;
use serde_json::{json, Value};
pub(super) mod scratch;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnityImportMeasurement {
    receipt: ImportReceipt,
    pub metadata_sha256: String,
    pub summary: String,
    pub properties: Value,
    pub recorded_ms: i64,
}

impl UnityImportMeasurement {
    pub fn receipt(&self) -> &ImportReceipt {
        &self.receipt
    }
}

fn key(r: &ImportReceipt) -> String {
    format!("forge-unity-import-v1:{}", r.id)
}

fn metadata_digest(root: &Path, r: &ImportReceipt) -> Result<String> {
    let path = PathBuf::from(format!("{}.meta", r.destination));
    Ok(digest(&read_source(root, &path)?))
}

fn linked_textures(value: &Value) -> Option<Value> {
    let entries = value.as_object()?;
    if entries.len() > 64 {
        return None;
    }
    let mut textures = serde_json::Map::new();
    for (name, texture) in entries {
        let path = Path::new(name);
        if path.file_name().and_then(|name| name.to_str()) != Some(name)
            || name.contains(['/', '\\', ':', '?', '#', '%'])
            || name.chars().any(char::is_control)
            || !matches!(path.extension()?.to_str()?, "png" | "jpg" | "jpeg")
        {
            return None;
        }
        let kind = texture["type"].as_str()?;
        let bound = texture["bound"].as_bool()?;
        let info = match kind {
            "Texture2D" => json!({
                "type":kind, "bound":bound,
                "width": texture["width"].as_u64().filter(|n| *n > 0)?,
                "height": texture["height"].as_u64().filter(|n| *n > 0)?,
            }),
            "Cubemap" | "Unavailable" if !bound => json!({"type":kind, "bound":false}),
            _ => return None,
        };
        textures.insert(name.clone(), info);
    }
    Some(Value::Object(textures))
}

pub(in crate::review) fn measured_properties(path: &Path, reply: &Value) -> Option<Value> {
    let positive = |field: &str| reply[field].as_u64().filter(|v| *v > 0);
    Some(match (path.extension()?.to_str()?, reply["type"].as_str()?) {
        ("glb" | "gltf", "GameObject") => {
            let meshes = positive("meshes")?;
            let mut out = json!({"type":"GameObject","meshes":meshes});
            if let (Some(unique), Some(vertices), Some(triangles)) = (
                positive("uniqueMeshes").filter(|v| *v <= meshes),
                positive("importedVertices"),
                reply["importedTriangles"].as_u64(),
            ) {
                out["uniqueMeshes"] = json!(unique);
                out["importedVertices"] = json!(vertices);
                out["importedTriangles"] = json!(triangles);
                if let Some(instances) = reply["importedInstanceTriangles"].as_u64().filter(|count| {
                    *count >= triangles && (unique < meshes || *count == triangles)
                }) {
                    out["importedInstanceTriangles"] = json!(instances);
                }
            }
            if let Some(width) = reply["widthMetres"].as_f64().filter(|v| v.is_finite() && *v >= 0.) {
                out["widthMetres"] = json!(width);
            }
            if let Some(textures) = reply.get("linkedTextures") {
                out["linkedTextures"] = linked_textures(textures)?;
            }
            out
        }
        ("png", "Texture2D") => {
            let mut out = json!({"type":"Texture2D","width":positive("width")?,"height":positive("height")?});
            if let Some(levels) = positive("mipLevels") {
                out["mipLevels"] = json!(levels);
            }
            if let Some(bytes) = positive("nativeMemoryBytes").filter(|bytes| i64::try_from(*bytes).is_ok()) {
                out["nativeMemoryBytes"] = json!(bytes);
            }
            if let Some(format) = reply["graphicsFormat"].as_str().filter(|format| {
                !format.is_empty() && format.len() <= 64
                    && format.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            }) {
                out["graphicsFormat"] = json!(format);
            }
            out
        }
        ("wav", "AudioClip") => json!({
            "type":"AudioClip","samples":positive("samples")?,
            "rate":positive("rate")?,"channels":positive("channels")?,
        }),
        _ => return None,
    })
}

pub(super) fn read(q: &Queue, r: &ImportReceipt) -> Result<Option<UnityImportMeasurement>> {
    Ok(read_record(q, r)?.filter(|measurement| {
        metadata_digest(&q.root, r).is_ok_and(|sha| sha == measurement.metadata_sha256)
    }))
}

/// Historical readback represents an earlier measured state. The working
/// copy's importer may since have changed.
pub(super) fn read_record(q: &Queue, r: &ImportReceipt) -> Result<Option<UnityImportMeasurement>> {
    let Some(raw) = q.db.meta_get(&key(r))? else {
        return Ok(None);
    };
    let Ok(measurement) = serde_json::from_str::<UnityImportMeasurement>(&raw) else {
        return Ok(None);
    };
    Ok((measurement.receipt == *r
        && measurement.metadata_sha256.len() == 64
        && measurement.metadata_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        && measurement.recorded_ms > 0
        && measured_properties(Path::new(&r.destination), &measurement.properties)
            .is_some_and(|properties| properties == measurement.properties))
        .then_some(measurement))
}

pub(super) fn pending_comparison(
    q: &Queue,
    base: &import::Target,
    pending: &Pending,
) -> Result<Option<PendingUnityComparison>> {
    // A measurement of just the primary file cannot describe a staged set
    // with changed dependencies. Forge's single-file takes are self-contained.
    let [change] = pending.plan.files.as_slice() else {
        return Ok(None);
    };
    if pending.plan.recovery.is_some()
        || !matches!(Path::new(&change.destination).extension().and_then(|s| s.to_str()),
            Some("glb" | "png" | "wav"))
    {
        return Ok(None);
    }
    let mut result = PendingUnityComparison::default();
    let Some(ImporterPlan::Retain(metadata)) = pending.plan.importer_for(0) else {
        return Ok(Some(result));
    };
    for item in q.db.review_items(Some(ReviewStatus::Imported))?.into_iter().rev() {
        if item.worktree != q.root || item.idea_id != SERIES
            || item.destination.as_deref() != Some(change.destination.as_str())
        {
            continue;
        }
        let current = change.current.as_ref().is_some_and(|v| v.sha256 == item.sha256);
        let proposed = change.proposed.sha256 == item.sha256;
        if !(current || proposed) || origin(&item)?.source != pending.origin.source {
            continue;
        }
        let Some(receipt) = ImportReceipt::read(&q.db, &item)? else { continue };
        if receipt.branch != base.branch || verify_previous(&q.root, &base.head, &receipt).is_err() {
            continue;
        }
        let Some(record) = read_record(q, &receipt)?
            .filter(|record| record.metadata_sha256 == metadata) else { continue };
        if current && result.current.is_none() {
            result.current = Some(record.clone());
        }
        if proposed && result.proposed.is_none() {
            result.proposed = Some(record);
        }
        if result.current.is_some() && result.proposed.is_some() {
            break;
        }
    }
    Ok(Some(result))
}

/// The desktop calls this only after an explicit verification on its attached
/// Editor. Old bridge replies without a metadata digest remain live-only.
pub fn record_unity_import(
    root: &Path,
    r: &ImportReceipt,
    reply: &Value,
    summary: &str,
) -> Result<Option<UnityImportMeasurement>> {
    let Some(metadata) = reply["metadata"].as_str() else {
        return Ok(None);
    };
    if reply["usable"] != true {
        return Ok(None);
    }
    let path = Path::new(&r.destination);
    let properties = measured_properties(path, reply).context("Unrecognized import measurements")?;
    let q = open(root)?;
    let base = import::target(&q.root)?.context("Select the approved branch")?;
    let item = q.db.review_item(r.id)?.context("Approval no longer exists")?;
    ensure!(
        item.worktree == q.root && ImportReceipt::read(&q.db, &item)?.as_ref() == Some(r)
            && r.branch == base.branch,
        "Approval changed while verifying the import"
    );
    verify_previous(&q.root, &base.head, r)?;
    ensure!(
        !summary.is_empty() && summary.len() <= 512 && !summary.chars().any(char::is_control)
            && reply["path"] == r.destination && reply["sha256"] == r.sha256
            && digest(&read_source(&q.root, path)?) == r.sha256
            && metadata_digest(&q.root, r)? == metadata,
        "Approved file or importer settings changed"
    );
    let measurement = UnityImportMeasurement {
        receipt: r.clone(),
        metadata_sha256: metadata.to_owned(),
        summary: summary.to_owned(),
        properties,
        recorded_ms: crate::db::now_ms(),
    };
    q.db.meta_set(&key(r), &serde_json::to_string(&measurement)?)?;
    Ok(Some(measurement))
}
