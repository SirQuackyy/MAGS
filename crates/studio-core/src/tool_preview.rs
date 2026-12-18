//! Local capture receipts carried by managed tool events. Resolve only a
//! typed capture ID in the owning project, never paths from the tool transcript.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};
use studio_media::vfx_capture::Capture;

use crate::Role;

const RECEIPT: &str = ".preview.json";
const LIMIT: u64 = 16 * 1024;
pub const EVENT_PREFIX: &str = "studio-vfx-preview: ";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    effect: String,
    capture: String,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    idea: String,
    role: Role,
    worktree: PathBuf,
    files: Vec<File>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    sha256: String,
}

pub struct Asset {
    pub relative: PathBuf,
    pub sha256: String,
}

fn component(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 160
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sha(bytes: &[u8]) -> String {
    crate::golden::sha256_hex(bytes)
}

impl Reference {
    pub fn parse(value: serde_json::Value) -> Option<Self> {
        let r: Self = serde_json::from_value(value).ok()?;
        (component(&r.effect)
            && component(&r.capture)
            && r.capture.starts_with("capture-")
            && digest(&r.sha256))
        .then_some(r)
    }

    pub fn in_event(body: &str) -> Option<Self> {
        let line = body.lines().next()?.strip_prefix(EVENT_PREFIX)?;
        if line.len() > 512 {
            return None;
        }
        Self::parse(serde_json::from_str(line).ok()?)
    }

    pub fn resolve(
        &self,
        project: &Path,
        worktree: &Path,
        idea: &str,
        role: Role,
    ) -> Result<Vec<Asset>> {
        ensure!(component(idea), "Invalid preview workflow");
        let folder = PathBuf::from(".gamedev-studio/previews")
            .join(idea)
            .join("vfx")
            .join(&self.effect)
            .join(&self.capture);
        let root = project.canonicalize()?;
        let mut path = root;
        for part in folder.join(RECEIPT).components() {
            ensure!(
                matches!(part, Component::Normal(_)),
                "Invalid saved capture ID"
            );
            path.push(part);
            ensure!(
                !path.symlink_metadata()?.is_symlink(),
                "Saved capture is redirected"
            );
        }
        ensure!(path.is_file(), "Saved capture receipt unavailable");
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= LIMIT && sha(&bytes) == self.sha256,
            "Saved capture receipt changed"
        );
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        // A finished task can retire its Unity worktree while its capture is
        // still present in the main project. Only the same recorded path qualifies.
        let recorded_worktree = match worktree.canonicalize() {
            Ok(path) => path,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && worktree.is_absolute() =>
            {
                worktree.to_owned()
            }
            Err(error) => return Err(error.into()),
        };
        ensure!(
            manifest.role == role
                && manifest.idea == idea
                && manifest.worktree == recorded_worktree,
            "Saved capture belongs to another workflow or worktree"
        );
        let mut names = std::collections::HashSet::new();
        ensure!(
            (3..=50).contains(&manifest.files.len()),
            "Unexpected saved capture size"
        );
        manifest
            .files
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                let name = Path::new(&file.name);
                ensure!(
                    name.components().count() == 1
                        && matches!(name.components().next(), Some(Component::Normal(_)))
                        && digest(&file.sha256),
                    "Invalid file in saved capture"
                );
                ensure!(
                    (index == 0 && file.name == "contact-sheet.png")
                        || (index > 0
                            && file.name.starts_with("frame_")
                            && file.name.ends_with(".png"))
                        || (index > 2 && file.name == "preview.gif"),
                    "Unexpected saved capture file"
                );
                ensure!(
                    names.insert(file.name.clone()),
                    "Duplicate saved capture file"
                );
                Ok(Asset {
                    relative: folder.join(name),
                    sha256: file.sha256,
                })
            })
            .collect()
    }
}

/// Store the receipt inside the same hidden staging directory as the capture.
/// It becomes visible in the single existing publication rename.
pub fn write(
    capture: &Capture,
    effect: &str,
    idea: &str,
    role: Role,
    worktree: &Path,
) -> Result<Reference> {
    ensure!(
        component(effect) && component(idea),
        "Invalid preview identity"
    );
    let files = capture
        .files()
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .context("Invalid capture filename")?;
            Ok(File {
                name: name.to_owned(),
                sha256: crate::review::sha256_file(&path)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let manifest = Manifest {
        idea: idea.to_owned(),
        role,
        worktree: worktree.canonicalize()?,
        files,
    };
    let bytes = serde_json::to_vec(&manifest)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Preview receipt exceeds its size limit"
    );
    let capture_name = capture.write_receipt(&bytes)?;
    Ok(Reference {
        effect: effect.to_owned(),
        capture: capture_name,
        sha256: sha(&bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_capture_is_scoped_and_rejects_a_replaced_receipt() {
        let project = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let folder = project
            .path()
            .join(".gamedev-studio/previews/idea-01/vfx/Ember/capture-old");
        fs::create_dir_all(&folder).unwrap();
        let files = [
            "contact-sheet.png",
            "frame_000-0.500s.png",
            "frame_001-1.000s.png",
        ]
        .into_iter()
        .map(|name| File {
            name: name.into(),
            sha256: sha(name.as_bytes()),
        })
        .collect();
        let manifest = Manifest {
            idea: "idea-01".into(),
            role: Role::Modeling3d,
            worktree: worktree.path().canonicalize().unwrap(),
            files,
        };
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let path = folder.join(RECEIPT);
        fs::write(&path, &bytes).unwrap();
        let hint = json!({"effect":"Ember","capture":"capture-old","sha256":sha(&bytes)});
        let event = format!("{EVENT_PREFIX}{hint}\narguments:\n{{}}\n\nresult:\n{{}}");
        let receipt = Reference::in_event(&event).unwrap();
        let open = || receipt.resolve(project.path(), worktree.path(), "idea-01", Role::Modeling3d);
        let assets = open().unwrap();
        assert_eq!(assets.len(), 3);
        assert!(assets[0]
            .relative
            .ends_with("capture-old/contact-sheet.png"));
        assert_eq!(assets[0].sha256, sha(b"contact-sheet.png"));
        assert!(receipt
            .resolve(project.path(), project.path(), "idea-01", Role::Modeling3d)
            .is_err());
        assert!(receipt
            .resolve(project.path(), worktree.path(), "idea-01", Role::UiDesign2d)
            .is_err());
        assert!(receipt
            .resolve(
                project.path(),
                worktree.path(),
                "../idea-01",
                Role::Modeling3d
            )
            .is_err());
        assert!(Reference::parse(
            json!({"effect":"Ember","capture":"../capture-old","sha256":sha(&bytes)})
        )
        .is_none());
        let retired = worktree.path().canonicalize().unwrap();
        worktree.close().unwrap();
        assert!(receipt
            .resolve(project.path(), &retired, "idea-01", Role::Modeling3d)
            .is_ok());
        fs::write(&path, b"replaced").unwrap();
        assert!(receipt
            .resolve(project.path(), &retired, "idea-01", Role::Modeling3d)
            .is_err());
    }

    #[test]
    fn managed_event_retains_the_reference_in_large_results() {
        let make = |server: &str, is_error: bool| {
            json!({
                "type":"mcpToolCall", "id":"sample", "server":server, "tool":"vfx_preview",
                "status":"completed", "arguments":{"name":"Ember"},
                "result":{"isError":is_error,"structuredContent":{
                    "previewReceipt":{"effect":"Ember","capture":"capture-one","sha256":sha(b"manifest")},
                    "frames":"f".repeat(crate::timeline::BODY_CAP + 1024),
                }}
            })
        };
        let managed = crate::codex::agent::STUDIO_MCP_SERVER;
        let (_, _, body, _, _) = crate::timeline::describe_item(&make(managed, false));
        let (capped, truncated) = crate::timeline::cap_body(&body, crate::timeline::BODY_CAP);
        assert!(truncated && Reference::in_event(&capped).is_some());
        for (server, error) in [("unmanaged", false), (managed, true)] {
            let (_, _, body, _, _) = crate::timeline::describe_item(&make(server, error));
            assert!(Reference::in_event(&body).is_none());
        }
    }
}
