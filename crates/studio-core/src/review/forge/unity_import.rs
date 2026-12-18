//! Retained measurements are tied to the exact approved file and importer metadata.
use super::*;
use serde_json::{json, Value};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnityImportMeasurement {
    receipt: ImportReceipt,
    pub metadata_sha256: String,
    pub summary: String,
    pub properties: Value,
    pub recorded_ms: i64,
}

fn key(r: &ImportReceipt) -> String {
    format!("forge-unity-import-v1:{}", r.id)
}

fn metadata_digest(root: &Path, r: &ImportReceipt) -> Result<String> {
    let path = PathBuf::from(format!("{}.meta", r.destination));
    Ok(digest(&read_source(root, &path)?))
}

fn measured_properties(path: &Path, reply: &Value) -> Option<Value> {
    let positive = |field: &str| reply[field].as_u64().filter(|v| *v > 0);
    Some(match (path.extension()?.to_str()?, reply["type"].as_str()?) {
        ("glb", "GameObject") => {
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
            }
            out
        }
        ("png", "Texture2D") => {
            let mut out = json!({"type":"Texture2D","width":positive("width")?,"height":positive("height")?});
            if let Some(levels) = positive("mipLevels") {
                out["mipLevels"] = json!(levels);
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
