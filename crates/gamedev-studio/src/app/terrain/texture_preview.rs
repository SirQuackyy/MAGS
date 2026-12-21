use super::*;
use anyhow::ensure;
use image::RgbaImage;
use std::io::Cursor;
use studio_core::config::AssetLibraryConfig;

pub(super) struct TexturePreview {
    pub(super) request: u64,
    pub(super) index: usize,
    pub(super) tiled: bool,
    pub(super) image: Option<Result<[Arc<RenderImage>; 2], String>>,
}

pub(super) fn images(cfg: &AssetLibraryConfig, hit: &LibraryHit) -> Result<[RgbaImage; 2]> {
    const LOCAL_CAP: u64 = 16 * 1024 * 1024;
    let bytes = match hit.source {
        Source::Local => {
            let folders = cfg.search_folders(&library::local::default_folders());
            library::local::texture_preview_bytes(&folders, &hit.id, LOCAL_CAP)?
        }
        Source::Polyhaven | Source::Ambientcg => {
            ensure!(cfg.online, "Online asset previews are disabled");
            let url = hit.thumbnail.as_deref().context("This result has no provider thumbnail")?;
            library::http::Http::thumbnail(url, 2 * 1024 * 1024)?
        }
    };
    decode(bytes)
}

fn decode(bytes: Vec<u8>) -> Result<[RgbaImage; 2]> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP | image::ImageFormat::Bmp)
        ),
        "This texture format has no preview"
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let source = reader.decode()?.thumbnail(256, 256).into_rgba8();
    let tile = image::imageops::thumbnail(&source, 128, 128);
    let tiled = RgbaImage::from_fn(tile.width() * 2, tile.height() * 2, |x, y| {
        *tile.get_pixel(x % tile.width(), y % tile.height())
    });
    Ok([source, tiled])
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba};

    #[test]
    fn preview_keeps_image_and_repeats_the_same_pixels_in_each_tile() {
        let source = RgbaImage::from_fn(256, 256, |x, y| Rgba([x as u8, y as u8, 3, 255]));
        let mut bytes = Cursor::new(Vec::new());
        source.write_to(&mut bytes, ImageFormat::Png).unwrap();
        let [single, tiled] = decode(bytes.into_inner()).unwrap();
        assert_eq!(single, source);
        let tile = image::imageops::thumbnail(&source, 128, 128);
        assert_eq!(tiled.dimensions(), (256, 256));
        for (x, y, pixel) in tiled.enumerate_pixels() {
            assert_eq!(pixel, tile.get_pixel(x % 128, y % 128));
        }
        assert!(decode(b"not an image".to_vec()).is_err());
    }
}
