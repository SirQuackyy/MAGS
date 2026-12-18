//! Inspect glTF resource names without asking the loader to open them.
//! The caller reconstructs an isolated folder from a specific Git tree.
use anyhow::{ensure, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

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
    Ok(Some(PathBuf::from(path)))
}

pub fn gltf_review_resources(path: &Path) -> Result<Vec<PathBuf>> {
    resources(gltf::Gltf::open(path)?)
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
    let mut dependencies = BTreeSet::new();
    for uri in buffers.chain(images) {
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
