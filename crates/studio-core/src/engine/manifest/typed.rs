//! Verify declared artifacts in the exact Git tree used by the next consumer.
//! A step's summary, an unchanged input and a Git LFS pointer are not outputs.
use super::*;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const LFS_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/v1";
const MAX_INSPECTION: u64 = 128 * 1024 * 1024;

fn materialize(repo: &Repository, bytes: &[u8], path: &str, kind: &str) -> Result<Vec<u8>> {
    if !bytes.starts_with(LFS_PREFIX) {
        ensure!(
            bytes.len() as u64 <= MAX_INSPECTION || kind == "binary",
            "Output {path} exceeds the bounded {kind} verifier"
        );
        return Ok(if kind == "binary" {
            vec![]
        } else {
            bytes.to_vec()
        });
    }
    let body = std::str::from_utf8(bytes)?;
    let mut lines = body.lines();
    ensure!(
        lines.next().map(str::as_bytes) == Some(LFS_PREFIX),
        "Malformed LFS pointer for {path}"
    );
    let hash = lines
        .next()
        .and_then(|s| s.strip_prefix("oid sha256:"))
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .with_context(|| format!("Invalid LFS digest for {path}"))?;
    let size = lines
        .next()
        .and_then(|s| s.strip_prefix("size "))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| *s > 0)
        .with_context(|| format!("Invalid LFS size for {path}"))?;
    ensure!(lines.next().is_none(), "Unsupported LFS pointer for {path}");
    let p = repo
        .commondir()
        .join("lfs/objects")
        .join(&hash[..2])
        .join(&hash[2..4])
        .join(hash);
    let meta = p
        .symlink_metadata()
        .with_context(|| format!("Missing cached LFS object for {path}"))?;
    ensure!(
        meta.is_file() && meta.len() == size,
        "Wrong LFS object size or type for {path}"
    );
    if kind == "binary" {
        ensure!(
            review::sha256_file(&p)? == hash,
            "Wrong LFS bytes for {path}"
        );
        return Ok(vec![]);
    }
    ensure!(
        size <= MAX_INSPECTION,
        "Output {path} exceeds the bounded {kind} verifier"
    );
    let mut data = Vec::new();
    std::fs::File::open(p)?
        .take(size + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == size
            && Sha256::digest(&data)
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect::<String>()
                == hash,
        "Wrong LFS bytes for {path}"
    );
    Ok(data)
}

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn validate(kind: &str, path: &str, bytes: &[u8]) -> Result<()> {
    let text = || -> Result<&str> {
        let body = std::str::from_utf8(bytes)?.trim_start_matches('\u{feff}');
        ensure!(
            !body.trim().is_empty() && !body.contains('\0'),
            "Empty or binary text"
        );
        Ok(body)
    };
    let ext = extension(path);
    match kind {
        "binary" => (), // blob() already requires non-empty regular bytes.
        "text" => {
            text()?;
        }
        "json" => {
            let doc: Value = serde_json::from_str(text()?)?;
            ensure!(doc != Value::Null, "Empty JSON document");
        }
        "csharp" => {
            ensure!(ext == "cs", "Expected a C# source file");
            let mut parser = tree_sitter::Parser::new();
            parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into())?;
            let parsed = parser
                .parse(text()?, None)
                .context("C# source could not be parsed")?;
            let root = parsed.root_node();
            let mut cursor = root.walk();
            let found = root.named_children(&mut cursor).any(|n| {
                !matches!(
                    n.kind(),
                    "comment" | "using_directive" | "extern_alias_directive"
                )
            });
            ensure!(!root.has_error() && found, "Invalid or empty C# source");
        }
        "unity-scene" | "prefab" => {
            let body = text()?;
            ensure!(
                ext == if kind == "unity-scene" {
                    "unity"
                } else {
                    "prefab"
                },
                "Unexpected Unity artifact extension"
            );
            ensure!(
                body.starts_with("%YAML ")
                    && body
                        .lines()
                        .any(|l| l.starts_with("--- !u!") && l.contains(" &")),
                "Missing Unity object records"
            );
        }
        "image" => {
            let mut reader =
                image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
            if reader.format().is_none() {
                reader.set_format(
                    image::ImageFormat::from_extension(&ext).context("Unknown image encoding")?,
                )
            }
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(16384);
            limits.max_image_height = Some(16384);
            limits.max_alloc = Some(256 * 1024 * 1024);
            reader.limits(limits);
            reader.decode().context("Unreadable image")?;
        }
        "audio" => {
            ensure!(
                matches!(ext.as_str(), "wav" | "mp3" | "ogg" | "flac" | "m4a" | "aac"),
                "Unsupported audio format"
            );
            let mut f = tempfile::Builder::new()
                .suffix(&format!(".{ext}"))
                .tempfile()?;
            f.write_all(bytes)?;
            f.flush()?;
            let pcm = studio_media::audio::decode(f.path())?;
            ensure!(
                pcm.channels > 0
                    && !pcm.samples.is_empty()
                    && pcm.samples.iter().all(|v| v.is_finite()),
                "Missing or invalid audio samples"
            );
        }
        "model" => validate_model(&ext, bytes)?,
        _ => bail!("No verifier for output type '{kind}'"),
    }
    Ok(())
}

// Structural screening only. Unity import and render verification still run on
// the combined candidate. Never traverse an external URI from a model.
fn validate_model(ext: &str, bytes: &[u8]) -> Result<()> {
    match ext {
        "glb" | "gltf" => {
            let json = if ext == "glb" {
                ensure!(
                    bytes.len() >= 20 && &bytes[..4] == b"glTF" && &bytes[16..20] == b"JSON",
                    "Missing GLB header or JSON chunk"
                );
                let word =
                    |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
                ensure!(
                    word(4) == 2
                        && word(8) == bytes.len()
                        && word(12) % 4 == 0
                        && word(12) <= bytes.len() - 20,
                    "Invalid GLB lengths or version"
                );
                &bytes[20..20 + word(12)]
            } else {
                bytes
            };
            let doc: Value = serde_json::from_slice(json)?;
            ensure!(
                doc["asset"]["version"] == "2.0"
                    && doc["meshes"]
                        .as_array()
                        .is_some_and(|meshes| meshes.iter().any(|mesh| mesh["primitives"]
                            .as_array()
                            .is_some_and(|ps| !ps.is_empty()))),
                "Missing glTF mesh geometry"
            );
        }
        "fbx" => ensure!(
            (bytes.starts_with(b"Kaydara FBX Binary  \0\x1a\0")
                && bytes.len() > 64
                && bytes.windows(8).any(|s| s == b"Geometry"))
                || (bytes.starts_with(b"; FBX")
                    && std::str::from_utf8(bytes)?.contains("Geometry:")),
            "Missing FBX geometry"
        ),
        "obj" => {
            let text = std::str::from_utf8(bytes)?;
            ensure!(
                text.lines().any(|s| s.trim_start().starts_with("v "))
                    && text.lines().any(|s| s.trim_start().starts_with("f ")),
                "Missing OBJ geometry"
            );
        }
        _ => bail!("Unsupported model container '{ext}'"),
    }
    Ok(())
}

pub(super) fn verify(
    repo: &Repository,
    base: Oid,
    head: Oid,
    outputs: Vec<(&str, &str)>,
) -> Result<()> {
    if outputs.is_empty() {
        return Ok(());
    }
    let before = repo.find_commit(base)?.tree()?;
    for (path, kind) in outputs {
        let (object, _) = blob(repo, head, path)?;
        match before.get_path(Path::new(path)) {
            Ok(entry) => ensure!(
                entry.id().to_string() != object,
                "Required {kind} output {path} is unchanged from the input"
            ),
            Err(e) if e.code() == git2::ErrorCode::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let file = repo.find_blob(object.parse()?)?;
        let bytes = materialize(repo, file.content(), path, kind)?;
        validate(kind, path, &bytes)
            .with_context(|| format!("Invalid required {kind} output {path}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_output_requires_real_changed_bytes_in_the_final_tree() -> Result<()> {
        let d = worktree::tests::init_repo();
        let root = d.path();
        let repo = Repository::open(root)?;
        let base = repo.head()?.target().unwrap();
        let required = vec![("Module.cs", "csharp")];
        assert!(verify(&repo, base, base, required.clone())
            .unwrap_err()
            .to_string()
            .contains("Missing declared output Module.cs"));
        std::fs::write(root.join("Module.cs"), "// Result: PASS")?;
        worktree::commit_all(root, "prose")?;
        let prose = repo.head()?.target().unwrap();
        assert!(verify(&repo, base, prose, required.clone()).is_err());
        std::fs::write(root.join("Module.cs"), "public class Module {}")?;
        worktree::commit_all(root, "source")?;
        let source = repo.head()?.target().unwrap();
        verify(&repo, base, source, required.clone())?;
        assert!(verify(&repo, source, source, required.clone()).is_err());
        std::fs::remove_file(root.join("Module.cs"))?;
        worktree::commit_all(root, "omitted")?;
        assert!(verify(&repo, base, repo.head()?.target().unwrap(), required).is_err());
        verify(&repo, base, base, vec![])?;
        Ok(())
    }
    #[test]
    fn pointers_and_invalid_media_never_satisfy_a_production_contract() -> Result<()> {
        let d = worktree::tests::init_repo();
        let repo = Repository::open(d.path())?;
        let data = b"nonempty";
        let hash = Sha256::digest(data)
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>();
        let ptr =
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize 8\n");
        assert!(materialize(&repo, ptr.as_bytes(), "asset", "binary").is_err());
        let cache = repo
            .commondir()
            .join("lfs/objects")
            .join(&hash[..2])
            .join(&hash[2..4]);
        std::fs::create_dir_all(&cache)?;
        std::fs::write(cache.join(&hash), b"mismatch")?;
        assert!(materialize(&repo, ptr.as_bytes(), "asset", "binary").is_err());
        std::fs::write(cache.join(&hash), data)?;
        materialize(&repo, ptr.as_bytes(), "asset", "binary")?;
        for (kind, path) in [
            ("text", "a.txt"),
            ("json", "a.json"),
            ("model", "a.glb"),
            ("image", "a.png"),
            ("audio", "a.wav"),
            ("unity-scene", "a.unity"),
            ("prefab", "a.prefab"),
        ] {
            assert!(validate(kind, path, b"\0PASS").is_err(), "{kind}");
        }
        validate("json", "a.json", br#"{"id":1}"#)?;
        Ok(())
    }
}
