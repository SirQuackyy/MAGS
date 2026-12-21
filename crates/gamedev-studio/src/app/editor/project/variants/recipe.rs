//! Deterministic local edits. The GLB binary payload (geometry, animation,
//! embedded resources) is copied verbatim. No external URI is dereferenced.
use super::*;
use anyhow::{bail, Context as _};
use serde_json::{json, Value};
use std::io::Cursor;

pub(super) struct ModelReport {
    pub geometry: Arc<geometry::Geometry>,
    pub vertices: usize,
    pub triangles: usize,
    pub meshes: usize,
    pub materials: Vec<String>,
    pub textures: Vec<(u32, u32)>,
    pub maps: (usize, usize),
    pub cutouts: usize,
    pub blends: usize,
    pub uv_meshes: usize,
    pub base: [f32; 3],
    pub longest_side: f32,
}

pub(super) struct Take {
    pub title: &'static str,
    pub detail: String,
    pub info: String,
    pub report: Option<ModelReport>,
    pub path: PathBuf,
    pub sha: String,
    pub bytes: usize,
    pub image: Arc<RenderImage>,
    pub channels: Option<channels::Channels>,
    pub mips: Option<super::mips::Mips>,
}
impl Take {
    pub(super) fn release_images(&self, cx: &mut gpui::Context<StudioApp>) {
        if let Some(views) = &self.channels {
            views.release(cx);
        }
        if let Some(mips) = &self.mips {
            mips.release(cx);
        }
        cx.drop_image(self.image.clone(), None);
    }
}

pub(super) struct Set {
    pub detached: bool,
    pub prepared_pair: bool,
    pub tiling: bool,
    pub tile_ready: bool,
    pub source: PathBuf,
    pub kind: AssetKind,
    pub takes: Vec<Take>,
    pub _temp: tempfile::TempDir,
}
pub(in crate::app::editor) fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "glb" | "wav" | "png"))
}

const PALETTES: [(&str, [f32; 3]); 3] = [
    ("Copper", [1., 0.38, 0.17]),
    ("Glacier", [0.23, 0.70, 1.]),
    ("Jade", [0.23, 1., 0.49]),
];

fn u32_at(b: &[u8], pos: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(
        b.get(pos..pos + 4)
            .context("Incomplete media header")?
            .try_into()?,
    ) as usize)
}

fn tint_glb(source: &[u8], tint: [f32; 3]) -> Result<Vec<u8>> {
    ensure!(
        source.get(..4) == Some(b"glTF")
            && u32_at(source, 4)? == 2
            && u32_at(source, 8)? == source.len()
            && source.get(16..20) == Some(b"JSON"),
        "Choose a complete GLB 2 model"
    );
    let offset = 20 + u32_at(source, 12)?;
    ensure!(
        offset <= source.len() && offset % 4 == 0 && offset <= 512 * 1024 + 20,
        "Invalid or very large GLB manifest"
    );
    let mut doc: Value = serde_json::from_slice(&source[20..offset])?;
    ensure!(doc.is_object(), "Invalid GLB manifest");
    for list in ["buffers", "images"] {
        for row in doc[list].as_array().into_iter().flatten() {
            ensure!(
                row.get("uri").is_none(),
                "Use a self-contained GLB with embedded resources"
            );
        }
    }
    let count = doc["materials"].as_array().map_or(0, Vec::len);
    let mut add = false;
    for mesh in doc["meshes"].as_array_mut().context("Missing geometry")? {
        ensure!(mesh.is_object(), "Invalid mesh");
        for p in mesh["primitives"]
            .as_array_mut()
            .context("Missing primitives")?
        {
            ensure!(p.is_object(), "Invalid mesh primitive");
            if p.get("material").is_none() {
                p["material"] = json!(count);
                add = true;
            } else {
                ensure!(
                    p["material"].as_u64().is_some_and(|v| v < count as u64),
                    "Invalid material"
                );
            }
        }
    }
    if doc.get("materials").is_none() {
        doc["materials"] = json!([]);
    }
    let materials = doc["materials"]
        .as_array_mut()
        .context("Invalid materials")?;
    if add {
        materials.push(json!({"name":"Forge Tint"}));
    }
    for m in materials {
        ensure!(m.is_object(), "Invalid material");
        if m.get("pbrMetallicRoughness").is_none() {
            m["pbrMetallicRoughness"] = json!({});
        }
        let pbr = m["pbrMetallicRoughness"]
            .as_object_mut()
            .context("Invalid PBR settings")?;
        let mut rgba: [f32; 4] = if let Some(v) = pbr.get("baseColorFactor") {
            serde_json::from_value(v.clone())?
        } else {
            [1.; 4]
        };
        ensure!(rgba.iter().all(|v| (0.0..=1.).contains(v)), "Invalid color");
        for i in 0..3 {
            rgba[i] *= tint[i];
        }
        pbr.insert("baseColorFactor".into(), json!(rgba));
    }
    let mut header = serde_json::to_vec(&doc)?;
    while header.len() % 4 != 0 {
        header.push(b' ');
    }
    let total = 20 + header.len() + source.len() - offset;
    ensure!(
        total as u64 <= forge::LIMIT,
        "Variant exceeds the preview budget"
    );
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&source[..8]);
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend(header);
    out.extend_from_slice(&source[offset..]);
    Ok(out)
}

fn png(bytes: &[u8]) -> Result<image::RgbaImage> {
    read_png(bytes, 4096, 96 * 1024 * 1024, false)
}

fn read_png(bytes: &[u8], max_side: u32, max_bytes: u64, sheet: bool) -> Result<image::RgbaImage> {
    // Local tint recipes require RGB(A) sources. A packed sheet is only decoded
    // for display, and the packer may use a lossless indexed PNG.

    ensure!(
        sheet || (bytes.get(24) == Some(&8) && matches!(bytes.get(25), Some(2 | 6))),
        "Use an 8-bit RGB or RGBA PNG"
    );
    let mut off = 8;
    while let Some(header) = bytes.get(off..off + 8) {
        ensure!(
            &header[4..8] != b"acTL",
            "Animated PNGs need an animation preview"
        );
        if &header[4..8] == b"IDAT" {
            break;
        }
        off += 12 + u32::from_be_bytes(header[..4].try_into()?) as usize;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(max_bytes);
    reader.limits(limits);
    let decoded = reader.decode()?;
    ensure!(
        sheet || matches!(
            decoded.color(),
            image::ColorType::Rgba8 | image::ColorType::Rgb8
        ),
        "Use an 8-bit RGB or RGBA image"
    );
    Ok(decoded.into_rgba8())
}
fn tint_png(pixels: &image::RgbaImage, factor: [f32; 3]) -> Result<Vec<u8>> {
    let mut result = pixels.clone();
    for p in result.pixels_mut() {
        for c in 0..3 {
            p[c] = (p[c] as f32 * factor[c]).round() as u8;
        }
    }
    let mut bytes = Cursor::new(vec![]);
    result.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

fn gain(input: &[u8], db: f32) -> Result<Vec<u8>> {
    ensure!(
        input.get(..4) == Some(b"RIFF")
            && input.get(8..12) == Some(b"WAVE")
            && u32_at(input, 4)? + 8 == input.len(),
        "Choose a PCM16 WAV"
    );
    let mut out = input.to_vec();
    let (mut start, mut channels, mut found) = (12, 0, false);
    while start < input.len() {
        let end = start + 8 + u32_at(input, start + 4)?;
        ensure!(end <= input.len(), "Incomplete WAV chunk");
        let body = &input[start + 8..end];
        match &input[start..start + 4] {
            b"fmt " => {
                ensure!(
                    body.len() >= 16
                        && body[..2] == [1, 0]
                        && body[14..16] == [16, 0]
                        && channels == 0,
                    "Use an uncompressed PCM16 WAV"
                );
                channels = u16::from_le_bytes(body[2..4].try_into()?) as usize;
                ensure!(
                    u16::from_le_bytes(body[12..14].try_into()?) as usize == channels * 2
                        && u32_at(body, 8)? == u32_at(body, 4)? * channels * 2,
                    "Inconsistent PCM header"
                );
                ensure!(
                    (1..=8).contains(&channels) && (8000..=192000).contains(&u32_at(body, 4)?),
                    "Unsupported WAV format"
                );
            }
            b"data" => {
                ensure!(
                    channels > 0 && !found && !body.is_empty() && body.len() % (channels * 2) == 0,
                    "Expected one complete audio take"
                );
                found = true;
                let factor = 10f32.powf(db / 20.);
                for pair in out[start + 8..end].chunks_exact_mut(2) {
                    let v = i16::from_le_bytes([pair[0], pair[1]]);
                    pair.copy_from_slice(&((v as f32 * factor).round() as i16).to_le_bytes());
                }
            }
            _ => {}
        }
        start = end + body.len() % 2;
    }
    ensure!(found && start == input.len(), "Missing PCM samples");
    Ok(out)
}

pub(super) fn image(mut pixels: image::RgbaImage) -> Arc<RenderImage> {
    for px in pixels.pixels_mut() {
        px.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}
const TILE_NAMES: [&str; 3] = ["Blend 8%", "Blend 20%", "Mirror"];

fn tile_ready(img: &image::RgbaImage) -> bool {
    let (w, h) = img.dimensions();
    // Bound the 2x mirror intermediate. Straight-alpha filtering is unsafe for
    // transparent sprites, and the seam score measures RGB only.
    (8..=2048).contains(&w) && (8..=2048).contains(&h) && img.pixels().all(|p| p[3] == 255)
}

fn tile_variant(pixels: &image::RgbaImage, i: usize) -> Result<(&'static str, String, Vec<u8>)> {
    use studio_media::tile::{make_tileable, TileMethod};
    ensure!(
        tile_ready(pixels),
        "Tile repair requires an opaque PNG, 8–2048 px per side."
    );
    let (method, width, detail) = [
        (TileMethod::Blend, 0.08, "Crossfade narrow borders"),
        (TileMethod::Blend, 0.20, "Crossfade wide borders"),
        (TileMethod::Mirror, 0.0, "Mirrored motif · Half scale"),
    ][i];
    let result = make_tileable(pixels, method, width);
    let mut bytes = Cursor::new(vec![]);
    result.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok((TILE_NAMES[i], detail.to_owned(), bytes.into_inner()))
}

fn repeat_view(pixels: image::RgbaImage) -> Result<(String, image::RgbaImage)> {
    let report = studio_media::tile::check_image(&pixels)?;
    let status = if report.tileable {
        "RGB edges pass"
    } else {
        "Inspect seams"
    };
    let info = format!(
        "2 × 2 · {status} · X {:.1}×  Y {:.1}× · {} × {} px",
        report.horizontal.ratio, report.vertical.ratio, report.width, report.height
    );
    let single = image::DynamicImage::ImageRgba8(pixels)
        .thumbnail(512, 384)
        .into_rgba8();
    let (w, h) = single.dimensions();
    let preview = image::RgbaImage::from_fn(w * 2, h * 2, |x, y| *single.get_pixel(x % w, y % h));
    Ok((info, preview))
}

pub(super) fn build(
    root: &Path,
    source: PathBuf,
    history: &forge::History,
    mode: Option<bool>,
    expected: Option<&str>,
) -> Result<Set> {
    // A changed original may no longer reproduce the take currently used by
    // the project. Preserve that exact snapshot as a read-only comparison.
    let previous = history
        .current_receipt
        .as_ref()
        .map(|receipt| -> Result<_> {
            let data = forge::read_source(root, Path::new(&receipt.destination))?;
            ensure!(
                forge::digest(&data) == receipt.sha256,
                "Project version changed. Reload to compare."
            );
            Ok(data)
        })
        .transpose()?;
    let pending = history.pending.as_ref();
    let original = forge::read_source(root, &source);
    if let Some(sha) = expected {
        ensure!(
            original
                .as_ref()
                .is_ok_and(|bytes| forge::digest(bytes) == sha),
            "Source changed. Select it again in Project to refresh the preview."
        );
    }
    let uses_tiles = |origin: &forge::Origin| TILE_NAMES.contains(&origin.recipe.as_str());
    // A staged decision always reopens its own recipe, even through a different tool.
    let tiling = pending
        .map(|p| uses_tiles(&p.origin))
        .or(mode)
        .unwrap_or_else(|| {
            history.receipts.iter().any(|(o, r)| {
                history.current_receipt.as_ref() == Some(r)
                    && uses_tiles(o)
                    && original
                        .as_ref()
                        .is_ok_and(|bytes| forge::digest(bytes) == o.sha256)
            })
        });
    if let Some(p) = pending {
        if p.is_sprite_sheet() || p.is_upscale() {
            let staged = forge::staged_preview(root, p)?;
            let picture = if p.is_sprite_sheet() {
                PreparedPicture::Atlas(&staged)
            } else {
                PreparedPicture::Upscale(&staged)
            };
            return match original {
                Ok(bytes) if forge::digest(&bytes) == p.origin.sha256 => {
                    decode_family(source, &bytes, false, None, false, Some(picture))
                }
                _ => decode_family(source, &staged, true, None, false, Some(picture)),
            };
        }
        if let Ok(bytes) = original.as_ref() {
            if forge::digest(bytes) == p.origin.sha256 {
                if let Ok(set) = decode_family(
                    source.clone(),
                    bytes,
                    false,
                    previous.as_deref(),
                    tiling,
                    None,
                ) {
                    if set.takes.iter().any(|t| t.sha == p.item.sha256) {
                        return Ok(set);
                    }
                }
            }
        }
        return decode(source, &forge::staged_preview(root, p)?, true, None);
    }
    decode_family(source, &original?, false, previous.as_deref(), tiling, None)
}
pub(super) fn decode(
    source: PathBuf,
    bytes: &[u8],
    detached: bool,
    previous: Option<&[u8]>,
) -> Result<Set> {
    decode_family(source, bytes, detached, previous, false, None)
}

pub(super) fn decode_packed_atlas(source: PathBuf, atlas: &[u8]) -> Result<Set> {
    decode_family(source, atlas, true, None, false, Some(PreparedPicture::Atlas(atlas)))
}

#[derive(Clone, Copy)]
enum PreparedPicture<'a> {
    Atlas(&'a [u8]),
    Upscale(&'a [u8]),
}

fn decode_family(
    source: PathBuf,
    bytes: &[u8],
    detached: bool,
    previous: Option<&[u8]>,
    tiling: bool,
    prepared: Option<PreparedPicture<'_>>,
) -> Result<Set> {
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .context("Missing format")?
        .to_ascii_lowercase();
    let kind = match ext.as_str() {
        "glb" => AssetKind::Model,
        "png" => AssetKind::Sprite,
        "wav" => AssetKind::Audio,
        _ => bail!("Choose a GLB, PNG or WAV file"),
    };
    let temp = tempfile::tempdir()?;
    let mut takes: Vec<Take> = vec![];
    let mut audio_scale = None;
    let picture = if kind == AssetKind::Sprite && prepared.is_none() && !detached {
        Some(png(&bytes)?)
    } else {
        None
    };
    let tile_ready = picture.as_ref().is_some_and(tile_ready);
    ensure!(
        !tiling || tile_ready,
        "Tile repair requires an opaque PNG, 8–2048 px per side."
    );
    let count = if detached {
        1
    } else if prepared.is_some() {
        2
    } else {
        4 + usize::from(previous.is_some())
    };
    for i in 0..count {
        let (title, detail, body) = if i == 4 {
            let data = previous.context("Missing comparison file")?;
            let hash = forge::digest(data);
            if takes.iter().any(|take| take.sha == hash) {
                break;
            }
            (
                "In project",
                "Previously imported · read only".to_string(),
                std::borrow::Cow::Borrowed(data),
            )
        } else if i == 0 {
            (
                if detached { "Staged copy" } else { "Original" },
                if detached {
                    "Approval unavailable"
                } else {
                    "Source · read only"
                }
                .to_owned(),
                std::borrow::Cow::Borrowed(bytes),
            )
        } else if let Some(prepared) = prepared {
            let (title, detail, data) = match prepared {
                PreparedPicture::Atlas(bytes) => ("Packed atlas", "Sprite sheet · paired manifest", bytes),
                PreparedPicture::Upscale(bytes) => ("Upscaled texture", "Prepared image · provenance retained", bytes),
            };
            (title, detail.into(), std::borrow::Cow::Borrowed(data))
        } else if tiling {
            let (name, detail, data) =
                tile_variant(picture.as_ref().context("Missing PNG")?, i - 1)?;
            (name, detail, std::borrow::Cow::Owned(data))
        } else if kind == AssetKind::Audio {
            let (label, db) = [("Soft", -3.), ("Quiet", -6.), ("Distant", -12.)][i - 1];
            (
                label,
                format!("{db} dB · PCM16"),
                std::borrow::Cow::Owned(gain(&bytes, db)?),
            )
        } else {
            let (label, factor) = PALETTES[i - 1];
            let data = match &picture {
                Some(p) => tint_png(p, factor)?,
                None => tint_glb(&bytes, factor)?,
            };
            (
                label,
                format!(
                    "RGB × {:.2} / {:.2} / {:.2}",
                    factor[0], factor[1], factor[2]
                ),
                std::borrow::Cow::Owned(data),
            )
        };
        ensure!(body.len() as u64 <= forge::LIMIT, "Output exceeds 32 MiB");
        let path = temp.path().join(format!("{title}.{ext}"));
        std::fs::write(&path, &body)?;
        let info;
        let mut report = None;
        let mut mips = None;
        let preview = match kind {
            AssetKind::Sprite => {
                let pixels = if prepared.is_some() || detached {
                    read_png(&body, 8192, 320 * 1024 * 1024, true)?
                } else {
                    png(&body)?
                };
                if tiling && (i != 4 || self::tile_ready(&pixels)) {
                    let (caption, preview) = repeat_view(pixels)?;
                    info = caption;
                    preview
                } else {
                    info = format!(
                        "{} × {} px   ·   RGBA   ·   Alpha preserved",
                        pixels.width(),
                        pixels.height()
                    );
                    let picture = image::DynamicImage::ImageRgba8(pixels);
                    let preview = picture.thumbnail(1024, 768).into_rgba8();
                    if !tiling && !matches!(prepared, Some(PreparedPicture::Atlas(_))) {
                        mips = super::mips::Mips::prepare(picture.into_rgba8());
                    }
                    preview
                }
            }
            AssetKind::Model => {
                let tile = thumbnail::model(&body)?;
                let (scene, geometry) = if (1..=3).contains(&i) {
                    let geometry = takes[0]
                        .report
                        .as_ref()
                        .context("Missing source geometry")?
                        .geometry
                        .clone();
                    (studio_mesh::scene::load_scene(&path)?, geometry)
                } else {
                    let (scene, review) = studio_mesh::topology::load_for_review(&path)?;
                    (scene, Arc::new(geometry::Geometry::new(review)))
                };
                let tris = scene.triangle_count();
                let size =
                    studio_mesh::anim::pose_bounds(&scene, &studio_mesh::anim::rest_pose(&scene))
                        .context("Invalid bounds")?;
                let dim = size.1 - size.0;
                let center = (size.0 + size.1) * 0.5;
                let mut materials = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for slot in scene.meshes.iter().flat_map(|m| &m.material_slots) {
                    if seen.insert(slot) {
                        materials.push(slot.clone());
                    }
                }
                report = Some(ModelReport {
                    geometry,
                    vertices: scene.meshes.iter().map(|m| m.source_vertex_count).sum(),
                    triangles: tris,
                    meshes: scene.meshes.len(),
                    materials,
                    maps: scene.preview_maps(),
                    cutouts: scene.preview_cutouts(),
                    blends: scene.preview_blends(),
                    textures: scene.textures.iter().map(|t| (t.width, t.height)).collect(),
                    uv_meshes: scene
                        .meshes
                        .iter()
                        .filter(|m| {
                            m.uv0
                                .as_ref()
                                .is_some_and(|uv| !uv.is_empty() && uv.len() == m.positions.len())
                        })
                        .count(),
                    base: [center.x, size.0.y, center.z],
                    longest_side: dim.max_element(),
                });
                ensure!(tris > 0 && dim.is_finite(), "No finite model geometry");
                info = format!(
                    "{tris} tris  ·  {} mat  ·  {} tex  ·  {:.2} × {:.2} × {:.2} m  {}",
                    report.as_ref().unwrap().materials.len(),
                    scene.textures.len(),
                    dim.x,
                    dim.y,
                    dim.z,
                    if scene.textures.is_empty() {
                        ""
                    } else {
                        scene.preview_materials()
                    }
                );
                tile
            }
            AssetKind::Audio => {
                let (tile, scale) = thumbnail::scaled_waveform(&body, audio_scale)?;
                audio_scale = Some(scale);
                info = if i == 4 {
                    "PCM16   ·   Previous recording   ·   Shared waveform scale"
                } else {
                    "PCM16   ·   Same timing and channels   ·   Shared waveform scale"
                }
                .into();
                tile
            }
            _ => unreachable!(),
        };
        takes.push(Take {
            title,
            detail,
            info,
            report,
            path,
            sha: forge::digest(&body),
            bytes: body.len(),
            channels: (kind == AssetKind::Sprite).then(|| channels::Channels::prepare(&preview)),
            mips,
            image: image(preview),
        });
    }
    Ok(Set {
        prepared_pair: prepared.is_some() && !detached,
        tiling,
        tile_ready,
        detached,
        source,
        kind,
        takes,
        _temp: temp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glb(doc: Value) -> Vec<u8> {
        let mut manifest = serde_json::to_vec(&doc).unwrap();
        while manifest.len() % 4 != 0 {
            manifest.push(b' ');
        }
        let mut data = b"glTF\x02\0\0\0".to_vec();
        data.extend_from_slice(&((32 + manifest.len()) as u32).to_le_bytes());
        data.extend_from_slice(&(manifest.len() as u32).to_le_bytes());
        data.extend_from_slice(b"JSON");
        data.extend(manifest);
        data.extend_from_slice(b"\x04\0\0\0BIN\0test");
        data
    }

    #[test]
    fn material_factors_keep_alpha_roughness_and_binary_payload() {
        let src = glb(json!({"meshes":[{"primitives":[{"material":0},{}]}],
          "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0.5,0.25,0.75],"roughnessFactor":0.25}}]}));
        let result = tint_glb(&src, [0.5, 0.5, 1.]).unwrap();
        let end = 20 + u32_at(&result, 12).unwrap();
        assert_eq!(u32_at(&result, 8).unwrap(), result.len());
        assert_eq!(&result[end..], &src[src.len() - 12..]);
        let doc: Value = serde_json::from_slice(&result[20..end]).unwrap();
        let material = &doc["materials"][0]["pbrMetallicRoughness"];
        assert_eq!(material["baseColorFactor"], json!([0.5, 0.25, 0.25, 0.75]));
        assert_eq!(material["roughnessFactor"], 0.25);
        assert_eq!(doc["meshes"][0]["primitives"][1]["material"], 1);
        assert_eq!(
            doc["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"],
            json!([0.5, 0.5, 1.0, 1.0])
        );
        assert_eq!(result, tint_glb(&src, [0.5, 0.5, 1.]).unwrap());
    }

    #[test]
    fn malformed_or_external_models_are_never_resolved() {
        for bad in [
            json!({"meshes":[{"primitives":[{}]}],"images":[{"uri":"file:///outside.png"}]}),
            json!({"meshes":[{"primitives":[{}]}],"buffers":[{"uri":"https://example.invalid/mesh"}]}),
            json!({"meshes":[{"primitives":[{"material":12}]}]}),
            json!({"meshes":[null]}),
            json!({"meshes":[0]}),
            json!([]),
        ] {
            assert!(tint_glb(&glb(bad), [1.; 3]).is_err());
        }
        let valid = glb(json!({"meshes":[{"primitives":[{}]}]}));
        for n in 0..valid.len() {
            assert!(tint_glb(&valid[..n], [1.; 3]).is_err());
        }
    }

    #[test]
    fn tile_repair_preserves_single_texture_and_only_previews_the_repeat() {
        let img = image::RgbaImage::from_fn(48, 24, |x, y| {
            image::Rgba([(x * 5) as u8, (y * 10) as u8, 48, 255])
        });
        let (info, preview) = repeat_view(img.clone()).unwrap();
        assert!(info.contains("Inspect seams"));
        assert_eq!(
            preview.get_pixel(0, 0),
            preview.get_pixel(preview.width() / 2, preview.height() / 2)
        );
        for i in 0..3 {
            let (_, _, data) = tile_variant(&img, i).unwrap();
            let variant = png(&data).unwrap();
            assert_eq!(variant.dimensions(), img.dimensions());
            if i == 2 {
                assert!(studio_media::tile::check_image(&variant).unwrap().tileable);
            }
        }
        let mut transparent = img;
        transparent.get_pixel_mut(0, 0)[3] = 254;
        assert!(tile_variant(&transparent, 1).is_err());
        for (w, h) in [(1, 1), (7, 8), (2049, 8)] {
            assert!(!tile_ready(&image::RgbaImage::from_pixel(
                w,
                h,
                image::Rgba([1, 2, 3, 255])
            )));
        }
    }

    #[test]
    fn packed_atlas_preview_accepts_lossless_indexed_png() {
        let atlas = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68,
            82, 0, 0, 0, 2, 0, 0, 0, 1, 1, 3, 0, 0, 0, 206,
            236, 237, 201, 0, 0, 0, 6, 80, 76, 84, 69, 28, 121, 204, 224,
            51, 60, 107, 204, 97, 56, 0, 0, 0, 2, 116, 82, 78, 83, 128,
            255, 96, 18, 186, 254, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156,
            99, 112, 0, 0, 0, 66, 0, 65, 41, 55, 244, 239, 0, 0, 0,
            0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        assert!(png(&atlas).is_err());
        let pixels = read_png(&atlas, 8192, 320 * 1024 * 1024, true).unwrap();
        assert_eq!(pixels.get_pixel(0, 0).0, [28, 121, 204, 128]);
        assert_eq!(pixels.get_pixel(1, 0).0, [224, 51, 60, 255]);
        let preview = decode_packed_atlas("Assets/Beacon.png".into(), &atlas).unwrap();
        assert!(preview.detached);
        assert_eq!(preview.takes.len(), 1);
        assert_eq!(preview.takes[0].sha, forge::digest(&atlas));
        assert_eq!(std::fs::read(&preview.takes[0].path).unwrap(), atlas);
    }

    #[test]
    fn png_compare_preserves_alpha_dimensions_and_source() {
        let pixels = image::RgbaImage::from_pixel(4, 2, image::Rgba([240, 140, 60, 125]));
        let bytes = tint_png(&pixels, [0.5, 1., 0.25]).unwrap();
        let changed = png(&bytes).unwrap();
        assert_eq!(changed.dimensions(), (4, 2));
        assert_eq!(changed.get_pixel(1, 1).0, [120, 140, 15, 125]);
        assert_eq!(pixels.get_pixel(1, 1).0, [240, 140, 60, 125]);
        let mut animated = bytes.clone();
        animated.splice(33..33, b"\0\0\0\0acTL\0\0\0\0".iter().copied());
        assert!(png(&animated).unwrap_err().to_string().contains("Animated"));
        let mut high = bytes;
        high[24] = 16;
        assert!(png(&high).is_err());
    }

    #[test]
    fn pcm_preserves_metadata_and_time_and_uses_one_waveform_scale() {
        let mut src=b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0X\0fmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0w\x01\0\x02\0\x10\0data\x04\0\0\0\0\x80\xff\x7f".to_vec();
        let size = src.len() as u32 - 8;
        src[4..8].copy_from_slice(&size.to_le_bytes());
        let quiet = gain(&src, -6.).unwrap();
        assert_eq!(src.len(), quiet.len());
        assert_eq!(src[..src.len() - 4], quiet[..quiet.len() - 4]);
        let sample = i16::from_le_bytes(quiet[quiet.len() - 2..].try_into().unwrap());
        assert!((16420..16425).contains(&sample));
        let (a, scale) = thumbnail::scaled_waveform(&src, None).unwrap();
        let (b, _) = thumbnail::scaled_waveform(&quiet, Some(scale)).unwrap();
        assert_ne!(a, b);
        src[36] = 1;
        assert!(gain(&src, -6.).is_err());
        src.pop();
        assert!(gain(&src, -6.).is_err());
    }
}
