//! Inspect glTF resource names without asking the loader to open them.
//! The caller reconstructs an isolated folder from a specific Git tree.
use anyhow::{ensure, Context, Result};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

fn dependency(uri: &str) -> Result<Option<PathBuf>> {
    if uri.starts_with("data:") {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut bytes = uri.as_bytes().iter().copied();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let digit = |b: u8| (b as char).to_digit(16).map(|x| x as u8);
            let (Some(a), Some(b)) = (bytes.next().and_then(digit), bytes.next().and_then(digit))
            else {
                anyhow::bail!("Malformed glTF resource name");
            };
            out.push(a * 16 + b);
        } else {
            out.push(b);
        }
    }
    let path = String::from_utf8(out)?;
    ensure!(
        path.len() <= 1024
            && !path.contains([':', '\\', '#', '?', '%'])
            && !path.chars().any(char::is_control)
            && path
                .split('/')
                .all(|s| !s.is_empty() && (s == "." || !s.ends_with([' ', '.'])))
            && path.split('/').next_back() != Some("."),
        "This glTF resource is outside the model folder or uses an unsupported URI"
    );
    let normalized: PathBuf = Path::new(&path)
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    Ok(Some(normalized))
}

pub fn gltf_review_resources(path: &Path) -> Result<Vec<PathBuf>> {
    read_document(path, false, gltf_review_resources_from_slice)
}

/// gltfpack can read compressed models even when the Rust preview loader cannot
/// validate their extensions. Inspect URI fields before handing the file to it.
pub(crate) fn lod_glb_resources(path: &Path) -> Result<Vec<PathBuf>> {
    read_document(path, false, |json| {
        let gltf = gltf::Gltf::from_slice_without_validation(json)?;
        let document = gltf.document.as_json();
        dependencies(document.buffers.iter().filter_map(|b| b.uri.as_deref())
            .chain(document.images.iter().filter_map(|i| i.uri.as_deref())))
    })
}

/// Discover and confine each resource before a review producer opens it.
pub fn submission_siblings(path: &Path) -> Result<Vec<String>> {
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
    if !ext.eq_ignore_ascii_case("gltf") && !ext.eq_ignore_ascii_case("glb") {
        return Ok(Vec::new());
    }
    let primary = path.file_name().and_then(|name| name.to_str()).context("invalid model name")?;
    let mut seen = BTreeSet::from([primary.to_lowercase()]);
    read_document(path, ext.eq_ignore_ascii_case("glb"), gltf_review_resources_from_slice)?
        .into_iter()
        .map(|relative| {
            let name = relative.file_name().and_then(|name| name.to_str()).context("invalid glTF resource name")?;
            ensure!(
                relative.as_os_str() == name && !name.to_lowercase().ends_with(".meta")
                    && seen.insert(name.to_lowercase()),
                "glTF submissions need distinct sibling resources: {}", relative.display()
            );
            let metadata = path.with_file_name(name).symlink_metadata()
                .with_context(|| format!("missing glTF resource: {name}"))?;
            ensure!(metadata.is_file(), "glTF resource is not a regular file: {name}");
            Ok(name.to_owned())
        })
        .collect()
}

fn read_document(
    path: &Path,
    allow_opaque_glb: bool,
    inspect: impl FnOnce(&[u8]) -> Result<Vec<PathBuf>>,
) -> Result<Vec<PathBuf>> {
    const MAX_DOCUMENT: u64 = 128 * 1024 * 1024;
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    if reader.fill_buf()?.starts_with(b"glTF") {
        // External references are in the first JSON chunk. Embedded binary
        // data can be much larger and does not need to be loaded for review.
        let mut header = [0u8; 20];
        reader.read_exact(&mut header)?;
        let field = |offset: usize| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
        let json_len = u64::from(field(12));
        ensure!(
            field(4) == 2 && u64::from(field(8)) == length && &header[16..] == b"JSON"
                && json_len <= MAX_DOCUMENT && json_len <= length.saturating_sub(20),
            "Invalid glTF JSON chunk"
        );
        let mut json = Vec::new();
        reader.take(json_len).read_to_end(&mut json)?;
        ensure!(json.len() as u64 == json_len, "Incomplete glTF JSON chunk");
        return inspect(&json);
    }
    // Some older review producers store opaque material under a .glb name.
    // A JSON model under that name still declares real resource paths.
    if allow_opaque_glb {
        loop {
            let window = reader.fill_buf()?;
            match window.iter().position(|byte| !byte.is_ascii_whitespace()) {
                Some(index) if window[index] == b'{' => {
                    reader.consume(index);
                    break;
                }
                Some(_) => return Ok(Vec::new()),
                None if window.is_empty() => return Ok(Vec::new()),
                None => {
                    let count = window.len();
                    reader.consume(count);
                }
            }
        }
    }
    let mut json = Vec::new();
    reader.take(MAX_DOCUMENT + 1).read_to_end(&mut json)?;
    ensure!(json.len() as u64 <= MAX_DOCUMENT, "glTF document exceeds 128 MiB");
    inspect(&json)
}

pub fn gltf_review_resources_from_slice(bytes: &[u8]) -> Result<Vec<PathBuf>> {
    resources(gltf::Gltf::from_slice(bytes)?)
}

fn resources(gltf: gltf::Gltf) -> Result<Vec<PathBuf>> {
    let buffers = gltf.buffers().filter_map(|b| match b.source() {
        gltf::buffer::Source::Uri(uri) => Some(uri),
        gltf::buffer::Source::Bin => None,
    });
    let images = gltf.images().filter_map(|i| match i.source() {
        gltf::image::Source::Uri { uri, .. } => Some(uri),
        gltf::image::Source::View { .. } => None,
    });
    dependencies(buffers.chain(images))
}

fn dependencies<'a>(uris: impl IntoIterator<Item = &'a str>) -> Result<Vec<PathBuf>> {
    let mut dependencies = BTreeSet::new();
    for uri in uris {
        if let Some(p) = dependency(uri)? {
            dependencies.insert(p);
            ensure!(
                dependencies.len() <= 64,
                "More than 64 external glTF resources"
            );
        }
    }
    Ok(dependencies.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviewed_resources_are_identical_in_json_and_glb_containers() {
        let mut json = br#"{"asset":{"version":"2.0"},"buffers":[{"uri":"Model%20Data.bin","byteLength":4}],"images":[{"uri":"Model.png"}]}"#.to_vec();
        let expected = vec![PathBuf::from("Model Data.bin"), PathBuf::from("Model.png")];
        assert_eq!(gltf_review_resources_from_slice(&json).unwrap(), expected);
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut glb = b"glTF".to_vec();
        glb.extend(2u32.to_le_bytes());
        glb.extend(((20 + json.len()) as u32).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        assert_eq!(gltf_review_resources_from_slice(&glb).unwrap(), expected);
    }

    #[test]
    fn review_only_permits_resources_inside_the_snapshot() {
        assert_eq!(
            dependency("mesh%20data/01.bin").unwrap(),
            Some(PathBuf::from("mesh data/01.bin"))
        );
        assert_eq!(
            dependency("data:application/octet-stream;base64,AQID").unwrap(),
            None
        );
        for uri in [
            "../data",
            "%2e%2e/sidecar",
            "file:///tmp/a",
            "C:/a",
            "//host/path",
            "/etc/foo",
            "http://host/a",
            "\\data",
            "a%00",
            "%%é",
            "%252e%252e/path",
            "a/.. /b",
            "a%5cb",
        ] {
            assert!(dependency(uri).is_err(), "{uri}");
        }
    }
}
