//! Inspect the exact audio and editable provenance already in this checkout.
use super::*;
use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    CurrentText,
    EarlierText,
    Unverified,
}

#[derive(Clone)]
pub struct Asset {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Clone)]
pub struct Take {
    pub clip: Asset,
    pub provenance: Option<Asset>,
    pub status: Match,
    pub staged: bool,
}

/// Re-read the line before binding any audio to the displayed dialogue.
/// The provenance describes what was recorded. The separate file digest pins
/// the bytes played in Review even if the artist later replaces the take.
pub fn takes(root: &Path, displayed: &DialogueLine) -> Result<Vec<Take>> {
    let id = displayed
        .id
        .as_deref()
        .context("The line needs a stable ID")?;
    let report = super::super::analyze(root);
    let mut lines = report
        .lines
        .iter()
        .filter(|line| line.id.as_deref() == Some(id));
    let line = lines
        .next()
        .context("The dialogue line changed. Re-scan Narrative.")?;
    ensure!(
        lines.next().is_none()
            && line.kind == LineKind::Line
            && line.file == displayed.file
            && line.line == displayed.line
            && line.speaker == displayed.speaker
            && line.text == displayed.text,
        "The dialogue line changed or its ID is duplicated. Re-scan Narrative."
    );
    let root = crate::guard::normalize_canonical_path(root.canonicalize()?);
    let mut paths = std::collections::BTreeSet::new();
    visit_clips(&root, |clip_id, clip, _| {
        if clip_id == id {
            paths.insert(PathBuf::from(clip.path));
        }
    });
    let mut found = Vec::new();
    for relative in paths {
        let Ok(clip) = snapshot(&root, relative.clone(), 64 * 1024 * 1024) else {
            continue;
        };
        let provenance = snapshot(&root, relative.with_extension("provenance.json"), 64 * 1024)
            .ok()
            .and_then(|sidecar| {
                let data = fs::read(root.join(&sidecar.path)).ok()?;
                if crate::review::forge::digest(&data) != sidecar.sha256 {
                    return None;
                }
                let doc: Value = serde_json::from_slice(&data).ok()?;
                (doc["lineId"].as_str() == Some(id) && doc["kind"] != "dub")
                    .then_some((sidecar, doc))
            });
        let status = match provenance.as_ref().map(|(_, doc)| doc) {
            Some(doc) => {
                match (
                    doc["voiceId"].as_str(),
                    doc["model"].as_str(),
                    doc["textHash"].as_str(),
                ) {
                    (Some(voice), Some(model), Some(hash))
                        if line_hash(&line.text, voice, model) == hash =>
                    {
                        Match::CurrentText
                    }
                    (Some(_), Some(_), Some(_)) => Match::EarlierText,
                    _ => Match::Unverified,
                }
            }
            None => Match::Unverified,
        };
        found.push(Take {
            staged: relative.starts_with("_Staging"),
            clip,
            provenance: provenance.map(|(asset, _)| asset),
            status,
        });
    }
    found.sort_by_key(|take| take.staged);
    Ok(found)
}

fn snapshot(root: &Path, relative: PathBuf, limit: u64) -> Result<Asset> {
    let path = root.join(&relative);
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file()
            && (1..=limit).contains(&meta.len())
            && crate::guard::normalize_canonical_path(path.canonicalize()?) == path
            && path.starts_with(root),
        "The recorded take is unavailable"
    );
    let sha256 = crate::review::sha256_file(&path)?;
    Ok(Asset {
        path: relative,
        sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_distinct_takes_and_pins_audio_and_provenance() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let accepted = root.join(VOICE_DIR);
        let staged = root.join("_Staging/test/audio/voice");
        fs::create_dir_all(&accepted).unwrap();
        fs::create_dir_all(&staged).unwrap();
        let ink = root.join("Assets/dialogue.ink");
        fs::write(&ink, "Welcome. #speaker:Ann #id:dock_intro\n-> END\n").unwrap();
        let recording = json!({
            "kind": "voice", "lineId": "dock_intro", "voiceId": "recorded", "model": "fixture",
            "textHash": line_hash("Welcome.", "recorded", "fixture")
        });
        fs::write(accepted.join("dock_intro.wav"), b"fixture current").unwrap();
        fs::write(
            accepted.join("dock_intro.provenance.json"),
            recording.to_string(),
        )
        .unwrap();
        fs::write(staged.join("dock_intro.wav"), b"fixture older").unwrap();
        let mut earlier = recording.clone();
        earlier["textHash"] = Value::String(line_hash("Earlier.", "recorded", "fixture"));
        fs::write(
            staged.join("dock_intro.provenance.json"),
            earlier.to_string(),
        )
        .unwrap();
        let line = super::super::super::analyze(root).lines.remove(0);

        let clips = takes(root, &line).unwrap();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].status, Match::CurrentText);
        assert_eq!(
            clips[0].clip.sha256,
            crate::review::forge::digest(b"fixture current")
        );
        assert!(clips[0].provenance.is_some() && !clips[0].staged);
        assert_eq!(clips[1].status, Match::EarlierText);
        assert!(clips[1].staged);
        assert_eq!(
            index_clips(root)["dock_intro"].path,
            format!("{VOICE_DIR}/dock_intro.wav")
        );

        fs::write(&ink, "New text. #speaker:Ann #id:dock_intro\n-> END\n").unwrap();
        assert!(takes(root, &line).is_err());
    }
}
