use super::*;
use crate::anim2d::SheetDoc;
use crate::review::IncludedFile;
use studio_media::sprite_ops::{AtlasFrame, Rect};

pub(super) const CACHE_NAME: &str = "atlas-layout.json";
const MAX_JSON_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FRAMES: usize = 1024;

#[derive(Debug, Deserialize)]
pub struct AtlasLayout {
    pub frames: Vec<AtlasFrame>,
    pub meta: AtlasMeta,
    #[serde(skip)]
    pub animation_sheet: Option<SheetDoc>,
}

#[derive(Debug, Deserialize)]
pub struct AtlasMeta {
    pub image: String,
    pub size: AtlasSize,
}

#[derive(Debug, Deserialize)]
pub struct AtlasSize {
    pub w: u32,
    pub h: u32,
}

pub(super) fn capture(
    worktree: &Path,
    png: &Path,
    recorded_png: &Path,
    cache: &Path,
    kind: Kind,
) -> Result<IncludedFile> {
    let png_name = png
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid atlas image name")?;
    let companion = png.with_extension("json");
    let name = companion
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid atlas manifest name")?;
    let data = layout_bytes(worktree, &companion)?;
    layout(recorded_png, png_name, &data, kind)?;
    fs::write(cache.join(CACHE_NAME), &data)?;
    Ok(IncludedFile {
        name: name.to_owned(),
        sha256: sha(&data),
        bytes: data.len() as u64,
    })
}

pub(super) fn read_layout(
    project: &Path,
    relative: &Path,
    image: &Asset,
    manifest: &IncludedFile,
    kind: Kind,
) -> Result<AtlasLayout> {
    exact_image(project, &image.relative, &image.sha256)?;
    let data = verified_bytes(project, &relative.join(CACHE_NAME), manifest)?;
    let image_label = image
        .relative
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("01-"))
        .context("Invalid saved atlas name")?;
    layout(&project.join(&image.relative), image_label, &data, kind)
}

pub(super) fn verify_staging(worktree: &Path, png: &Path, expected: &IncludedFile) -> Result<()> {
    let sibling = png.with_extension("json");
    ensure!(
        sibling.file_name().and_then(|n| n.to_str()) == Some(&expected.name),
        "The selected atlas belongs to a different manifest"
    );
    verified_bytes(worktree, &sibling, expected)?;
    Ok(())
}

fn verified_bytes(root: &Path, relative: &Path, expected: &IncludedFile) -> Result<Vec<u8>> {
    let data = layout_bytes(root, relative)?;
    ensure!(
        data.len() as u64 == expected.bytes && sha(&data) == expected.sha256,
        "Recorded atlas manifest changed"
    );
    Ok(data)
}

fn layout_bytes(root: &Path, relative: &Path) -> Result<Vec<u8>> {
    let path = relative.to_str().context("Invalid atlas manifest path")?;
    let (file, rel) = crate::guard::resolve_in_root(root, path)?;
    ensure!(
        Path::new(&rel) == relative
            && file.symlink_metadata()?.is_file()
            && crate::guard::dunce_canonical(&file) == file,
        "Atlas manifest is missing or redirected"
    );
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= MAX_JSON_BYTES,
        "Invalid atlas manifest size"
    );
    Ok(bytes)
}

fn layout(image: &Path, authored_name: &str, data: &[u8], kind: Kind) -> Result<AtlasLayout> {
    let dimensions = image::ImageReader::with_format(
        std::io::BufReader::new(fs::File::open(image)?),
        image::ImageFormat::Png,
    )
    .into_dimensions()?;
    let (w, h) = dimensions;
    let doc = if kind == Kind::AnimationSheet {
        animation_layout(serde_json::from_slice(data)?)?
    } else {
        serde_json::from_slice(data)?
    };
    ensure!(
        doc.meta.image == authored_name
            && (doc.meta.size.w, doc.meta.size.h) == dimensions
            && (1..=16384).contains(&w)
            && (1..=16384).contains(&h)
            && (1..=MAX_FRAMES).contains(&doc.frames.len()),
        "Atlas layout does not match its PNG"
    );
    let fits = |r: &Rect, w, h| {
        r.w > 0
            && r.h > 0
            && r.x.checked_add(r.w).is_some_and(|right| right <= w)
            && r.y.checked_add(r.h).is_some_and(|bottom| bottom <= h)
    };
    let mut names = std::collections::HashSet::new();
    for frame in &doc.frames {
        let r = &frame.frame;
        let source = &frame.sprite_source_size;
        let size = &frame.source_size;
        ensure!(
            !frame.filename.trim().is_empty()
                && names.insert(&frame.filename)
                && !frame.rotated
                && fits(r, w, h)
                && fits(source, size.w, size.h)
                && (source.w, source.h) == (r.w, r.h)
                && frame.unity_rect
                    == (Rect {
                        x: r.x,
                        y: h - r.y - r.h,
                        w: r.w,
                        h: r.h
                    }),
            "Invalid packed rectangle for {}",
            frame.filename
        );
    }
    Ok(doc)
}

fn animation_layout(sheet: SheetDoc) -> Result<AtlasLayout> {
    ensure!(
        sheet.version == 1
            && (0.0..=4096.0).contains(&sheet.pixels_per_unit)
            && sheet.pixels_per_unit > 0.0
            && matches!(sheet.filter_mode.as_str(), "point" | "bilinear"),
        "Invalid animation sheet settings"
    );
    let mut frame_names = std::collections::HashSet::new();
    let mut frames = Vec::with_capacity(sheet.frames.len());
    for frame in &sheet.frames {
        let [x, y, w, h] = frame.unity_rect;
        ensure!(
            frame_names.insert(frame.name.as_str()) && frame.name.len() <= 160
                && frame.pivot.iter().all(|coordinate| (0.0..=1.0).contains(coordinate)),
            "Invalid animation frame name or pivot"
        );
        frames.push(AtlasFrame {
            filename: frame.name.clone(),
            frame: Rect { x: frame.x, y: frame.y, w: frame.w, h: frame.h },
            rotated: false,
            trimmed: false,
            sprite_source_size: Rect { x: 0, y: 0, w: frame.w, h: frame.h },
            source_size: Rect { x: 0, y: 0, w: frame.w, h: frame.h },
            unity_rect: Rect { x, y, w, h },
        });
    }
    ensure!((1..=MAX_FRAMES).contains(&sheet.animations.len()), "Invalid animation count");
    let mut names = std::collections::HashSet::new();
    for clip in &sheet.animations {
        ensure!(
            component(&clip.name)
                && names.insert(&clip.name)
                && clip.fps > 0.0
                && clip.fps <= 60.0
                && (1..=crate::anim2d::MAX_FRAMES as usize * 16).contains(&clip.frames.len())
                && clip.frames.iter().all(|frame| frame_names.contains(frame.as_str())),
            "Invalid animation timing or frame reference"
        );
    }
    Ok(AtlasLayout {
        frames,
        meta: AtlasMeta {
            image: sheet.image.clone(),
            size: AtlasSize { w: sheet.width, h: sheet.height },
        },
        animation_sheet: Some(sheet),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use studio_media::sprite_ops::{pack_files, AtlasOptions};

    #[test]
    fn atlas_receipt_preserves_layout_and_both_files_are_required_in_review() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let path = "_Staging/idea/sprites/set.png/Atlas.PNG";
        let atlas = worktree.path().join(path);
        let src = worktree.path().join("Beacon.png");
        image::RgbaImage::from_pixel(6, 4, image::Rgba([70, 30, 20, 255])).save(&src)?;
        let packed = pack_files(&[src], &atlas, &AtlasOptions::default())?;
        let role = Role::UiDesign2d;
        let receipt = write_sprites(
            project.path(),
            worktree.path(),
            "idea",
            role,
            "pack_atlas",
            &[path],
        )?;
        let open = || receipt.atlas_layout(project.path(), worktree.path(), "idea", role);
        let verified = open()?.context("missing rectangle layout")?;
        assert_eq!(verified.frames, packed.frames);
        assert_eq!(
            (verified.meta.size.w, verified.meta.size.h),
            (packed.width, packed.height)
        );
        let selection = SpriteSelection {
            receipt: receipt.clone(),
            index: 0,
        };
        let check = || selection.verify(project.path(), worktree.path(), "idea", role, path);
        let result = check()?;
        let sidecar = result.atlas.context("missing recorded manifest")?;
        assert_eq!(sidecar.name, "Atlas.json");
        let report = json!({"recordedSprite": selection, "recordedSpriteAtlas": sidecar});
        let saved = crate::review::submission_report(worktree.path(), path, &report)?;
        assert_eq!(saved[crate::review::IMPORT_FILES], json!([sidecar]));

        let bytes = fs::read(&packed.json)?;
        let mut stale = bytes.clone();
        stale[0] = b' ';
        fs::write(&packed.json, stale)?;
        assert!(check().is_err());
        assert!(crate::review::submission_report(worktree.path(), path, &report).is_err());
        assert!(open()?.is_some());
        fs::write(&packed.json, bytes)?;
        assert!(check().is_ok());
        fs::remove_file(&packed.json)?;
        assert!(check().is_err());

        // Legacy catalogs can open their PNG but cannot be promoted to a pair.
        let (folder, mut manifest) =
            receipt.open_manifest(project.path(), worktree.path(), "idea", role)?;
        manifest.atlas = None;
        let bytes = serde_json::to_vec(&manifest)?;
        fs::write(project.path().join(folder).join(RECEIPT), &bytes)?;
        let legacy = Reference {
            sha256: sha(&bytes),
            ..receipt
        };
        assert!(legacy
            .atlas_layout(project.path(), worktree.path(), "idea", role)?
            .is_none());
        assert_eq!(
            legacy
                .resolve(project.path(), worktree.path(), "idea", role)?
                .len(),
            1
        );
        assert!(
            SpriteSelection::sources(&legacy, project.path(), worktree.path(), "idea", role)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn rejects_a_malformed_rectangle_before_publishing() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let src = worktree.path().join("Frame.png");
        image::RgbaImage::from_pixel(4, 5, image::Rgba([80, 100, 110, 255])).save(&src)?;
        let packed = pack_files(
            &[src],
            &worktree.path().join("Atlas.png"),
            &AtlasOptions::default(),
        )?;
        let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&packed.json)?)?;
        doc["frames"][0]["unityRect"]["y"] = json!(u32::MAX);
        fs::write(&packed.json, serde_json::to_vec(&doc)?)?;
        assert!(write_sprites(
            project.path(),
            worktree.path(),
            "idea",
            Role::UiDesign2d,
            "pack_atlas",
            &["Atlas.png"]
        )
        .is_err());
        assert_eq!(
            fs::read_dir(
                project
                    .path()
                    .join(".gamedev-studio/previews/idea/sprites/pack_atlas")
            )?
            .count(),
            0
        );
        Ok(())
    }
}
