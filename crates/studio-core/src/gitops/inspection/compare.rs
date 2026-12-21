//! Explicit, read-only previews of the selected unmerged Git blobs.
//! A path is only an index key. It is never opened in the working directory.
pub mod recovery;
use super::{details, lfs_pointer, Conflict, Stage};
use git2::{ObjectType, Oid, Repository};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareError {
    Stale,
    Unsupported,
    Unavailable,
}

pub enum StagePreview {
    Absent,
    Text {
        lines: Vec<String>,
        clipped: bool,
        bytes: usize,
    },
    Image {
        thumbnail: image::RgbaImage,
        width: u32,
        height: u32,
        bytes: usize,
    },
    Lfs {
        sha256: String,
        bytes: u64,
    },
    Binary {
        bytes: usize,
        sha256: String,
    },
    Oversize {
        bytes: usize,
    },
}

pub struct Comparison {
    pub stages: [StagePreview; 3],
    /// SHA-256 of actual Git blob bytes. An LFS pointer and its referenced
    /// object have different identities. Absent or oversized stages have no digest.
    pub blob_sha256: [Option<String>; 3],
    pub first_difference: usize,
}

impl Conflict {
    pub fn stages(&self) -> [Option<&Stage>; 3] {
        [
            self.base.as_ref(),
            self.local.as_ref(),
            self.incoming.as_ref(),
        ]
    }

    pub fn exact_path(&self) -> Option<&str> {
        let mut stages = self.stages().into_iter().flatten();
        let first = stages.next()?;
        (first.exact
            && first.regular
            && stages.all(|s| s.regular && s.exact && s.path == first.path))
        .then_some(first.path.as_str())
    }

    pub fn companion_index(&self, conflicts: &[Conflict]) -> Option<usize> {
        let path = self.exact_path()?;
        let other = path
            .strip_suffix(".meta")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{path}.meta"));
        conflicts
            .iter()
            .position(|c| c.exact_path() == Some(other.as_str()))
    }
}

fn check(
    repo: &Repository,
    target: &Conflict,
    branch: Option<&str>,
    head: Option<&str>,
) -> Result<(), CompareError> {
    use CompareError::*;
    let path = target.exact_path().ok_or(Unsupported)?;
    let actual = repo.head().map_err(|_| Unavailable)?;
    let current = actual.target().ok_or(Unavailable)?.to_string();
    if head != Some(current.as_str())
        || (actual
            .is_branch()
            .then(|| actual.shorthand().ok())
            .flatten())
            != branch
    {
        return Err(Stale);
    }
    let mut index = repo.index().map_err(|_| Unavailable)?;
    index.read(true).map_err(|_| Unavailable)?;
    if index.get_path(Path::new(path), 0).is_some() {
        return Err(Stale);
    }
    for (i, stage) in target.stages().into_iter().enumerate() {
        let candidate = index.get_path(Path::new(path), i as i32 + 1);
        match (stage, candidate) {
            (None, None) => (),
            (Some(s), Some(entry))
                if entry.path == path.as_bytes()
                    && s.mode == entry.mode
                    && entry.id.to_string() == s.id =>
            {
                ()
            }
            _ => return Err(Stale),
        }
    }
    Ok(())
}

fn thumbnail(data: &[u8]) -> Option<StagePreview> {
    use image::{ImageFormat, ImageReader};
    let mut reader = ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    Some(StagePreview::Image {
        width: image.width(),
        height: image.height(),
        bytes: data.len(),
        thumbnail: image.thumbnail(448, 240).into_rgba8(),
    })
}

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_LINES: usize = 1024;
fn load(
    odb: &git2::Odb<'_>,
    stage: Option<&Stage>,
) -> Result<(StagePreview, Option<String>), CompareError> {
    use CompareError::*;
    let Some(stage) = stage else {
        return Ok((StagePreview::Absent, None));
    };
    let oid = Oid::from_str(&stage.id).map_err(|_| Unavailable)?;
    let (bytes, kind) = odb.read_header(oid).map_err(|_| Unavailable)?;
    if kind != ObjectType::Blob {
        return Err(Unsupported);
    }
    if bytes > MAX_BYTES {
        return Ok((StagePreview::Oversize { bytes }, None));
    }
    let object = odb.read(oid).map_err(|_| Unavailable)?;
    let data = object.data();
    if bytes != data.len()
        || Oid::hash_object_ext(ObjectType::Blob, data, oid.object_format())
            .map_err(|_| Unavailable)?
            != oid
    {
        return Err(Unavailable);
    }
    let preview = preview_bytes(data)?;
    let digest = match &preview {
        StagePreview::Binary { sha256, .. } => sha256.clone(),
        _ => crate::golden::sha256_hex(data),
    };
    Ok((preview, Some(digest)))
}

fn preview_bytes(data: &[u8]) -> Result<StagePreview, CompareError> {
    use sha2::{Digest, Sha256};
    let bytes = data.len();
    if bytes > MAX_BYTES {
        return Ok(StagePreview::Oversize { bytes });
    }
    if bytes <= 1024 {
        if let Some((id, bytes)) = lfs_pointer(data) {
            return Ok(StagePreview::Lfs {
                sha256: id.to_owned(),
                bytes,
            });
        }
    }
    if let Some(img) = thumbnail(data) {
        return Ok(img);
    }
    if let Ok(text) = std::str::from_utf8(data) {
        if !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            let mut clipped = false;
            let mut lines = text
                .split('\n')
                .take(MAX_LINES + 1)
                .map(|line| {
                    let safe = details::label(line.as_bytes());
                    clipped |= safe != line;
                    safe
                })
                .collect::<Vec<_>>();
            clipped |= lines.len() > MAX_LINES;
            lines.truncate(MAX_LINES);
            return Ok(StagePreview::Text {
                lines,
                clipped,
                bytes,
            });
        }
    }
    let sha256 = Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(StagePreview::Binary { bytes, sha256 })
}

/// Check the branch, HEAD and exact stage entries on both sides of decoding.
/// No Git subprocess, network request, clean/smudge filter or disk output.
pub fn compare_conflict(
    root: &Path,
    branch: Option<&str>,
    head: Option<&str>,
    target: &Conflict,
) -> Result<Comparison, CompareError> {
    use CompareError::*;
    let root = root.canonicalize().map_err(|_| Unavailable)?;
    let repo = Repository::open(&root).map_err(|_| Unavailable)?;
    if repo.workdir().and_then(|d| d.canonicalize().ok()).as_ref() != Some(&root) {
        return Err(Unsupported);
    }
    check(&repo, target, branch, head)?;
    let preview = compare_objects(&repo, target)?;
    check(&repo, target, branch, head)?;
    Ok(preview)
}

// Called only after the caller verifies every selected object identity
// against its own source (conflicted index or tracked commit trees).
pub(super) fn compare_objects(
    repo: &Repository,
    target: &Conflict,
) -> Result<Comparison, CompareError> {
    let db = repo.odb().map_err(|_| CompareError::Unavailable)?;
    let [base, local, incoming] = target.stages();
    let [(base, a), (local, b), (incoming, c)] =
        [load(&db, base)?, load(&db, local)?, load(&db, incoming)?];
    let stages = [base, local, incoming];
    let texts = stages
        .iter()
        .filter_map(|s| match s {
            StagePreview::Text { lines, .. } => Some(lines),
            _ => None,
        })
        .collect::<Vec<_>>();
    let first_difference = (0..texts.iter().map(|v| v.len()).max().unwrap_or_default())
        .find(|&i| {
            texts
                .windows(2)
                .any(|pair| pair[0].get(i) != pair[1].get(i))
        })
        .unwrap_or(0);
    Ok(Comparison {
        stages,
        first_difference,
        blob_sha256: [a, b, c],
    })
}

/// Compare the selected path and its exact conflicted companion as one
/// observation. Never combine results from two different index revisions.
pub fn compare_conflict_pair(
    root: &Path,
    branch: Option<&str>,
    head: Option<&str>,
    target: &Conflict,
    pair: Option<&Conflict>,
) -> Result<(Comparison, Option<Comparison>), CompareError> {
    use CompareError::*;
    let root = root.canonicalize().map_err(|_| Unavailable)?;
    let repo = Repository::open(&root).map_err(|_| Unavailable)?;
    if repo.workdir().and_then(|d| d.canonicalize().ok()).as_ref() != Some(&root) {
        return Err(Unsupported);
    }
    let path = target.exact_path().ok_or(Unsupported)?;
    let other = path
        .strip_suffix(".meta")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{path}.meta"));
    let confirm = || {
        check(&repo, target, branch, head)?;
        if let Some(paired) = pair {
            if paired.exact_path() != Some(other.as_str()) {
                return Err(Stale);
            }
            check(&repo, paired, branch, head)?;
        } else {
            let mut index = repo.index().map_err(|_| Unavailable)?;
            index.read(true).map_err(|_| Unavailable)?;
            if (1..=3).any(|i| index.get_path(Path::new(&other), i).is_some()) {
                return Err(Stale);
            }
        }
        Ok(())
    };
    confirm()?;
    let first = compare_conflict(&root, branch, head, target)?;
    let second = pair
        .map(|entry| compare_conflict(&root, branch, head, entry))
        .transpose()?;
    confirm()?;
    Ok((first, second))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitops::inspection::inspect_workspace;
    use std::fs;

    pub(super) fn conflict_fixture(
        data: [Option<&[u8]>; 3],
    ) -> (tempfile::TempDir, Repository, String, String, Conflict) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let mut index = repo.index().unwrap();
        let name = Path::new("Pier.txt");
        fs::write(dir.path().join(name), "untouched marker").unwrap();
        index.add_path(name).unwrap();
        let mut entry = index.get_path(name, 0).unwrap();
        let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let head = repo
            .commit(
                Some("HEAD"),
                &who,
                &who,
                "initial",
                &repo.find_tree(index.write_tree().unwrap()).unwrap(),
                &[],
            )
            .unwrap();
        index.remove_path(name).unwrap();
        for (i, value) in data.iter().enumerate() {
            if let Some(value) = value {
                entry.id = repo.blob(value).unwrap();
                entry.flags = (entry.flags & !0x3000) | ((i as u16 + 1) << 12);
                index.add(&entry).unwrap();
            }
        }
        index.write().unwrap();
        let status = inspect_workspace(dir.path()).unwrap();
        let target = status.details.unwrap().conflicts.unwrap().remove(0);
        (dir, repo, status.branch.unwrap(), head.to_string(), target)
    }

    #[test]
    fn reads_three_index_blobs_and_preserves_worktree_and_index() {
        let (dir, repo, branch, head, target) = conflict_fixture([
            Some(b"Light\nDay"),
            Some(b"Light\nNoon"),
            Some(b"Light\nNight"),
        ]);
        let index = fs::read(repo.path().join("index")).unwrap();
        let result = compare_conflict(dir.path(), Some(&branch), Some(&head), &target).unwrap();
        assert_eq!(result.first_difference, 1);
        for (part, expected) in result.stages.iter().zip(["Day", "Noon", "Night"]) {
            assert!(
                matches!(part, StagePreview::Text { lines, clipped: false, .. } if lines[1] == expected)
            );
        }
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), index);
        assert_eq!(
            fs::read(dir.path().join("Pier.txt")).unwrap(),
            b"untouched marker"
        );
    }

    #[test]
    fn rejects_replaced_index_ambiguous_names_and_changed_head_or_branch() {
        let (dir, repo, branch, head, target) = conflict_fixture([None, Some(b"A"), Some(b"B")]);
        let preview = |t: &Conflict| compare_conflict(dir.path(), Some(&branch), Some(&head), t);
        assert!(matches!(
            preview(&target).unwrap().stages[0],
            StagePreview::Absent
        ));
        let mut wrong = target.clone();
        wrong.incoming.as_mut().unwrap().exact = false;
        assert!(matches!(preview(&wrong), Err(CompareError::Unsupported)));
        wrong = target.clone();
        wrong.local.as_mut().unwrap().mode = 0o100755;
        assert!(matches!(preview(&wrong), Err(CompareError::Stale)));
        for (a, b) in [
            (Some("other"), Some(head.as_str())),
            (Some(branch.as_str()), None),
        ] {
            assert!(matches!(
                compare_conflict(dir.path(), a, b, &target),
                Err(CompareError::Stale)
            ));
        }
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("Pier.txt")).unwrap();
        idx.write().unwrap();
        assert!(matches!(preview(&target), Err(CompareError::Stale)));
    }

    #[test]
    fn compares_binary_pointer_and_thumbnail_without_reading_a_working_file() {
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 17\n",
            "ff".repeat(32)
        );
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(32, 16)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let (dir, _, branch, head, target) =
            conflict_fixture([Some(b"\0x"), Some(pointer.as_bytes()), Some(png.get_ref())]);
        let result = compare_conflict(dir.path(), Some(&branch), Some(&head), &target).unwrap();
        assert_eq!(
            result.blob_sha256,
            [
                b"\0x".as_slice(),
                pointer.as_bytes(),
                png.get_ref().as_slice()
            ]
            .map(|b| Some(crate::golden::sha256_hex(b)))
        );
        let [a, b, c] = result.stages;
        assert!(matches!(a, StagePreview::Binary { bytes: 2, sha256 } if sha256.len() == 64));
        assert!(matches!(b, StagePreview::Lfs { bytes: 17, sha256 } if sha256 == "ff".repeat(32)));
        assert!(matches!(
            c,
            StagePreview::Image {
                width: 32,
                height: 16,
                ..
            }
        ));
    }

    #[test]
    fn require_the_exact_metadata_pair_before_and_after_comparison() {
        let (dir, repo, branch, head, target) =
            conflict_fixture([Some(b"one"), Some(b"two"), Some(b"three")]);
        let compare = |pair: Option<&Conflict>| {
            compare_conflict_pair(dir.path(), Some(&branch), Some(&head), &target, pair)
        };
        assert!(compare(None).unwrap().1.is_none());
        let mut index = repo.index().unwrap();
        let mut item = index.get_path(Path::new("Pier.txt"), 1).unwrap();
        item.path = b"Pier.txt.meta".to_vec();
        for (i, data) in [b"a", b"b", b"c"].into_iter().enumerate() {
            item.flags = ((i + 1) as u16) << 12;
            item.id = repo.blob(data).unwrap();
            index.add(&item).unwrap();
        }
        index.write().unwrap();
        assert!(matches!(compare(None), Err(CompareError::Stale)));
        assert!(matches!(compare(Some(&target)), Err(CompareError::Stale)));
        let list = inspect_workspace(dir.path())
            .unwrap()
            .details
            .unwrap()
            .conflicts
            .unwrap();
        let pair = &list[target.companion_index(&list).unwrap()];
        let before = fs::read(repo.path().join("index")).unwrap();
        let (selected, meta) = compare(Some(pair)).unwrap();
        assert_eq!(
            selected.blob_sha256[1],
            Some(crate::golden::sha256_hex(b"two"))
        );
        assert_eq!(
            meta.unwrap().blob_sha256[2],
            Some(crate::golden::sha256_hex(b"c"))
        );
        assert_eq!(before, fs::read(repo.path().join("index")).unwrap());
        item.id = repo.blob(b"d").unwrap();
        index.add(&item).unwrap();
        index.write().unwrap();
        assert!(matches!(compare(Some(pair)), Err(CompareError::Stale)));
    }
    #[test]
    fn bounds_contents_and_pairs_only_exact_asset_names() {
        let long = "long\n".repeat(MAX_LINES + 1);
        let large = vec![0; MAX_BYTES + 1];
        let (dir, _, branch, head, target) = conflict_fixture([
            Some(&large),
            Some(long.as_bytes()),
            Some("cue\u{202e}".as_bytes()),
        ]);
        let [a, b, c] = compare_conflict(dir.path(), Some(&branch), Some(&head), &target)
            .unwrap()
            .stages;
        assert!(matches!(a, StagePreview::Oversize { .. }));
        assert!(
            matches!(b, StagePreview::Text { clipped: true, lines, .. } if lines.len()==MAX_LINES)
        );
        assert!(matches!(c, StagePreview::Text { clipped: true, lines, .. } if lines==["cue�"]));
        let mut pair = target.clone();
        for stage in [&mut pair.base, &mut pair.local, &mut pair.incoming]
            .into_iter()
            .flatten()
        {
            stage.path.push_str(".meta");
        }
        assert_eq!(pair.companion_index(std::slice::from_ref(&target)), Some(0));
        assert_eq!(target.companion_index(std::slice::from_ref(&pair)), Some(0));
        pair.local.as_mut().unwrap().exact = false;
        assert!(target.companion_index(&[pair]).is_none());
    }
}
