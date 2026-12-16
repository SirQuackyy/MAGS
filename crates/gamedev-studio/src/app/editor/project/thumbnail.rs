//! Small, self-contained media only. Nothing in the grid initializes a GPU,
//! starts playback, launches an external process or resolves a sidecar.
use super::*;
use std::io::Write;
use studio_mesh::render::{Previewer, RenderParams};

pub(super) fn media(ext: &str, input: &[u8]) -> Result<image::RgbaImage> {
    ensure!(input.len() <= 2 * 1024 * 1024, "Use the detail preview");
    match ext {
        "wav" => waveform(input),
        "glb" => model(input),
        _ => anyhow::bail!("No grid decoder"),
    }
}

pub(super) fn waveform(input: &[u8]) -> Result<image::RgbaImage> {
    Ok(scaled_waveform(input, None)?.0)
}

pub(super) fn scaled_waveform(
    input: &[u8],
    reference: Option<u32>,
) -> Result<(image::RgbaImage, u32)> {
    // Keep automatic decoding to standard, uncompressed PCM16 WAV. Allow
    // arbitrary RIFF metadata chunks without interpreting those bytes as audio.
    ensure!(
        input.get(..4) == Some(b"RIFF") && input.get(8..12) == Some(b"WAVE"),
        "Not a WAV"
    );
    let mut rest = &input[12..];
    let mut pcm = None;
    let mut channels = 0;
    while rest.len() >= 8 {
        let size = u32::from_le_bytes(rest[4..8].try_into()?) as usize;
        let chunk = rest
            .get(8..8 + size)
            .ok_or_else(|| anyhow::anyhow!("Invalid WAV chunk"))?;
        match &rest[..4] {
            b"fmt " => {
                ensure!(
                    size >= 16 && chunk[..2] == [1, 0] && chunk[14..16] == [16, 0],
                    "Use full audio preview"
                );
                channels = u16::from_le_bytes(chunk[2..4].try_into()?) as usize;
            }
            b"data" => pcm = Some(chunk),
            _ => (),
        }
        rest = rest.get(8 + size + (size % 2)..).unwrap_or_default();
    }
    let pcm = pcm.ok_or_else(|| anyhow::anyhow!("No PCM data"))?;
    ensure!(
        (1..=8).contains(&channels) && !pcm.is_empty() && pcm.len() % (2 * channels) == 0,
        "Invalid PCM"
    );
    let mut image = image::RgbaImage::from_pixel(160, 84, image::Rgba([26, 29, 34, 255]));
    let mut peaks = [0u16; 80];
    let frames = pcm.len() / (channels * 2);
    for (index, frame) in pcm.chunks_exact(2 * channels).enumerate() {
        let peak = &mut peaks[index * 80 / frames];
        for sample in frame.chunks_exact(2) {
            *peak = (*peak).max(i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs());
        }
    }
    let scale = reference
        .unwrap_or_else(|| peaks.iter().copied().max().unwrap_or(0).max(1024) as u32)
        .max(1);
    for (x, peak) in peaks.into_iter().enumerate() {
        let dy = (u32::from(peak) * 33 / scale).min(33);
        for y in 41 - dy..=42 + dy {
            image.put_pixel(2 * x as u32, y, image::Rgba([96, 214, 184, 255]));
        }
    }
    Ok((image, scale))
}

pub(super) fn model(input: &[u8]) -> Result<image::RgbaImage> {
    ensure!(
        input.len() >= 20 && input.starts_with(b"glTF") && input[16..20] == *b"JSON",
        "Not a GLB"
    );
    let length = u32::from_le_bytes(input[12..16].try_into()?) as usize;
    ensure!(
        length <= 512 * 1024 && length <= input.len() - 20,
        "Oversized manifest"
    );
    let manifest: Value = serde_json::from_slice(&input[20..20 + length])?;
    // A compact file can describe a very large expanded mesh. Skip animation,
    // sparse accessors, instancing and external resources on this automatic path.
    ensure!(
        manifest["nodes"].as_array().is_some_and(|v| v.len() <= 256)
            && manifest["animations"].is_null()
            && manifest["skins"].is_null()
            && manifest["extensionsRequired"].is_null(),
        "Use model inspection"
    );
    let mut budget = 400_000;
    for a in manifest["accessors"].as_array().into_iter().flatten() {
        let count = a["count"].as_u64().unwrap_or(u64::MAX);
        ensure!(
            count <= budget && a["sparse"].is_null(),
            "Use model inspection"
        );
        budget -= count;
    }
    // Count uses, not only declared accessors. Reusing the same primitive
    // on thousands of nodes must not multiply the decoder allocation.
    let mut expanded = 180_000u64;
    for node in manifest["nodes"].as_array().into_iter().flatten() {
        let Some(index) = node["mesh"].as_u64() else {
            continue;
        };
        let primitives = manifest["meshes"][index as usize]["primitives"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Unknown mesh"))?;
        for prim in primitives {
            for accessor in [
                prim["attributes"]["POSITION"].as_u64(),
                prim["indices"].as_u64(),
            ]
            .into_iter()
            .flatten()
            {
                let count = manifest["accessors"][accessor as usize]["count"]
                    .as_u64()
                    .unwrap_or(u64::MAX);
                ensure!(count <= expanded, "Use model inspection");
                expanded -= count;
            }
        }
    }
    let mut tmp = tempfile::Builder::new().suffix(".glb").tempfile()?;
    tmp.write_all(input)?;
    tmp.flush()?;
    outputs::embedded_glb(tmp.path())?;
    let scene = studio_mesh::scene::load_scene(tmp.path())?;
    ensure!(
        !scene.meshes.is_empty()
            && scene.meshes.iter().map(|m| m.indices.len()).sum::<usize>() <= 180_000,
        "Use model inspection"
    );
    Previewer::cpu().render(
        &scene,
        &RenderParams {
            width: 180,
            height: 116,
            show_grid: false,
            background: [26, 29, 34, 255],
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm_grid_skips_metadata_and_rejects_invalid_chunks() {
        let mut bytes=b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0X\0fmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0w\x01\0\x02\0\x10\0data\x04\0\0\0\0\x80\0\0".to_vec();
        let image = waveform(&bytes).unwrap();
        assert_ne!(image.get_pixel(0, 8), image.get_pixel(80, 8));
        bytes.pop();
        assert!(waveform(&bytes).is_err());
        assert!(media("glb", &bytes).is_err());
        assert!(media("wav", &vec![0; 2 * 1024 * 1024 + 1]).is_err());
    }
}
