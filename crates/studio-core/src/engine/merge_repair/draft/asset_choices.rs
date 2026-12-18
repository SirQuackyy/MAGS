//! Unity object data is immutable here. An agent can select a parent blob,
//! never author asset bytes. The normal role and path restrictions also apply.
use super::*;

pub(in crate::engine::merge_repair) fn whole_only(path: &str) -> bool {
    path.starts_with("Assets/")
        && (crate::guard::is_raw_unity_yaml(path)
            || matches!(
                Path::new(path).extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref(),
                Some(
                    "meta"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "tga"
                        | "wav"
                        | "ogg"
                        | "mp3"
                        | "fbx"
                        | "glb"
                        | "ttf"
                        | "otf"
                        | "bmp" | "tif" | "tiff" | "psd" | "exr" | "webp"
                        | "aif" | "aiff" | "flac" | "m4a"
                        | "obj" | "blend" | "gltf"
                )
            ))
}

fn guid(data: &[u8]) -> Result<&str> {
    let mut ids = std::str::from_utf8(data)?
        .lines()
        .filter_map(|line| line.strip_prefix("guid: "))
        .map(str::trim);
    let id = ids.next().context("Missing Unity GUID")?;
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && ids.next().is_none(),
        "Invalid Unity GUID"
    );
    Ok(id)
}

pub(super) fn check_metadata(
    root: &Path,
    pair: &Pair,
    path: &str,
    local: &Version,
    task: &Version,
    chosen: &Version,
) -> Result<()> {
    let keep = guid(chosen.data.as_deref().context("Missing metadata")?)?;
    let repo = Repository::open(root)?;
    let current = repo.head()?.peel_to_tree()?;
    match current.get_path(Path::new(path)) {
        Ok(e) => ensure!(
            guid(repo.find_blob(e.id())?.content())? == keep,
            "Choose the established project GUID for {path}"
        ),
        Err(e) if e.code() == git2::ErrorCode::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    for other in [local, task] {
        let Some(bytes) = other.data.as_deref() else {
            continue;
        };
        let old = guid(bytes)?;
        if old == keep {
            continue;
        }
        // Search both immutable inputs and the current project. Exit 1 alone
        // means no reference. Missing Git objects or a failed scan stop approval.
        for rev in [&pair.parent, &pair.incoming, &current.id().to_string()] {
            let status = studio_proc::std_command(studio_proc::Tool::Git.default_program())
                .args([
                    "grep",
                    "-aiqF",
                    "-e",
                    old,
                    rev,
                    "--",
                    "Assets",
                    "Packages",
                    "ProjectSettings",
                    &format!(":(exclude,literal){path}"),
                ])
                .current_dir(root)
                .output()?
                .status;
            ensure!(
                status.code() == Some(1),
                "Cannot discard a referenced or unverified Unity GUID for {path}"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_requires_an_unambiguous_guid() {
        assert!(guid(b"guid: incomplete").is_err());
        assert!(guid(
            b"guid: 22222222222222222222222222222222\nguid: 33333333333333333333333333333333"
        )
        .is_err());
        assert!(whole_only("Assets/_Project/Art/portrait.png"));
        assert!(whole_only("Assets/_Project/Scene.unity"));
        assert!(!whole_only("Assets/_Project/Scripts/File.cs"));
    }
}
