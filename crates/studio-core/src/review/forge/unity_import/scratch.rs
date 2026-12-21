//! The scratch receipt belongs to a pending decision and is independent of
//! the destination Editor's import settings or approval receipts.
use super::*;

pub const SCRATCH_EDITOR: &str = "6000.5.10f1";
pub const SCRATCH_GLTFAST: &str = "6.21.0";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Scope {
    revision: StagedRevision,
    proposed: IncludedFile,
    current: Option<IncludedFile>,
    destination: String,
    retained_metadata: Option<String>,
    branch: String,
    head: String,
}

impl Scope {
    fn from_pending(pending: &Pending) -> Option<Self> {
        pending.scratch_extension()?;
        let (branch, head) = pending.plan.base()?;
        let change = &pending.plan.files[0];
        let retained_metadata = match pending.plan.importer_for(0)? {
            ImporterPlan::Retain(hash) => Some(hash.to_owned()),
            ImporterPlan::Generate => None,
            ImporterPlan::Included(_) => return None,
        };
        Some(Self {
            revision: StagedRevision::from(&pending.item),
            proposed: change.proposed.clone(),
            current: change.current.clone(),
            destination: change.destination.clone(),
            retained_metadata,
            branch: branch.to_owned(),
            head: head.to_owned(),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScratchImportMeasurement {
    scope: Scope,
    pub summary: String,
    pub properties: Value,
    pub metadata_sha256: String,
    pub unity_version: String,
    pub importer: String,
    pub recorded_ms: i64,
}

fn key(id: i64) -> String {
    format!("forge-unity-scratch-v1:{id}")
}

fn hash_shape(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_summary(summary: &str) -> bool {
    !summary.is_empty() && summary.len() <= 512 && !summary.chars().any(char::is_control)
}

fn importer_label(ext: &str) -> Option<String> {
    Some(match ext {
        "glb" => format!("glTFast {SCRATCH_GLTFAST}"),
        "png" => "Default texture importer".into(),
        "wav" => "Default audio importer".into(),
        _ => return None,
    })
}

#[derive(Debug, thiserror::Error)]
#[error("The staged review was superseded while Unity was checking it")]
pub struct ScratchReviewChanged;

pub(in crate::review) fn inspect_scratch_result(
    ext: &str,
    source_sha: &str,
    path: &str,
    reply: &Value,
) -> Result<(Value, String)> {
    let metadata = reply["metadata"]
        .as_str()
        .filter(|s| hash_shape(s))
        .context("Missing scratch importer digest")?;
    let expected_importer = match ext {
        "glb" | "gltf" => {
            ensure!(
                reply["package"] == "com.unity.cloud.gltfast"
                    && reply["packageVersion"] == SCRATCH_GLTFAST,
                "The scratch model did not use the pinned glTFast importer"
            );
            "GLTFast.Editor.GltfImporter"
        }
        "png" => "UnityEditor.TextureImporter",
        "wav" => "UnityEditor.AudioImporter",
        _ => bail!("Unsupported scratch asset"),
    };
    ensure!(
        reply["usable"] == true
            && reply["unityVersion"] == SCRATCH_EDITOR
            && reply["importer"] == expected_importer
            && reply["path"] == format!("Assets/_Project/forge/Candidate.{ext}")
            && reply["sha256"] == source_sha,
        "Unity scratch measurement did not match the staged asset"
    );
    let properties = measured_properties(Path::new(path), reply)
        .context("Unrecognized Unity scratch import")?;
    Ok((properties, metadata.to_owned()))
}

/// Store only data already matched to the private Unity process by the
/// desktop. Recheck and retain it under the same lock used for decisions.
pub fn record_scratch_import(
    root: &Path,
    shown: &Pending,
    reply: &Value,
    summary: &str,
) -> Result<ScratchImportMeasurement> {
    let q = open(root)?;
    let row = q.db.review_item(shown.item.id)?;
    ensure!(
        row.is_some_and(|row| row.status == ReviewStatus::Pending
            && row.revision == shown.item.revision
            && row.sha256 == shown.item.sha256),
        ScratchReviewChanged
    );
    let now = recheck(&q, shown, false)?;
    let scope =
        Scope::from_pending(&now).context("Scratch import is unavailable for this revision")?;
    let ext = now
        .scratch_extension()
        .context("Unsupported scratch asset")?;
    let (properties, metadata) =
        inspect_scratch_result(ext, &scope.proposed.sha256, &scope.destination, reply)?;
    ensure!(valid_summary(summary), "Invalid Unity measurement summary");
    let report = ScratchImportMeasurement {
        scope,
        summary: summary.to_owned(),
        properties,
        metadata_sha256: metadata,
        unity_version: SCRATCH_EDITOR.to_owned(),
        importer: importer_label(ext).context("Unsupported scratch importer")?,
        recorded_ms: crate::db::now_ms(),
    };
    q.db.meta_set(&key(now.item.id), &serde_json::to_string(&report)?)?;
    Ok(report)
}

pub(in crate::review::forge) fn read(
    q: &Queue,
    pending: &Pending,
) -> Result<Option<ScratchImportMeasurement>> {
    let Some(scope) = Scope::from_pending(pending) else {
        return Ok(None);
    };
    let Some(raw) = q.db.meta_get(&key(pending.item.id))? else {
        return Ok(None);
    };
    let Ok(report) = serde_json::from_str::<ScratchImportMeasurement>(&raw) else {
        return Ok(None);
    };
    let label = pending.scratch_extension().and_then(importer_label);
    Ok((report.scope == scope
        && valid_summary(&report.summary)
        && hash_shape(&report.metadata_sha256)
        && report.unity_version == SCRATCH_EDITOR
        && Some(&report.importer) == label.as_ref()
        && report.recorded_ms > 0
        && measured_properties(Path::new(&scope.destination), &report.properties)
            .is_some_and(|p| p == report.properties))
    .then_some(report))
}
