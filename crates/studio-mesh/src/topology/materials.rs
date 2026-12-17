//! Source-map inspection for the exact primitives loaded for Review. The
//! renderer reads base color separately. These are raw glTF data channels,
//! never a claim about Unity shading, UV placement or importer settings.
use image::{Rgba, RgbaImage};
use std::{collections::HashMap, sync::Arc};

const MATERIALS: usize = 16;
const STORED: usize = 16 * 1024 * 1024;
const SIDE: u32 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Normal,
    Metallic,
    Roughness,
    Occlusion,
}

/// Ordinal within the displayed list, distinct from the GLB material index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub slot: usize,
    pub channel: Channel,
}

#[derive(Default)]
pub struct Maps {
    materials: Vec<Material>,
    images: HashMap<usize, Result<Arc<[u8]>, &'static str>>,
    retained: usize,
    partial: bool,
}

pub struct Material {
    pub index: usize,
    pub name: String,
    normal: Option<(usize, f32, u32)>,
    packed: Option<(usize, f32, f32, u32)>,
    occlusion: Option<(usize, f32, u32)>,
}

impl Material {
    /// Authored coordinate set before any extension-specific override.
    pub fn tex_coord(&self, channel: Channel) -> Option<u32> {
        match channel {
            Channel::Normal => self.normal.map(|v| v.2),
            Channel::Occlusion => self.occlusion.map(|v| v.2),
            Channel::Metallic | Channel::Roughness => self.packed.map(|v| v.3),
        }
    }

    pub fn binding(&self, channel: Channel) -> Option<(usize, f32)> {
        match channel {
            Channel::Normal => self.normal.map(|(id, scale, _)| (id, scale)),
            Channel::Occlusion => self.occlusion.map(|(id, strength, _)| (id, strength)),
            Channel::Metallic => self.packed.map(|(id, metal, _, _)| (id, metal)),
            Channel::Roughness => self.packed.map(|(id, _, rough, _)| (id, rough)),
        }
    }
}

pub struct Preview {
    pub original: (u32, u32),
    pub image: RgbaImage,
}

impl Maps {
    pub fn items(&self) -> &[Material] {
        &self.materials
    }

    pub fn partial(&self) -> bool {
        self.partial
    }

    /// A material without the preferred channel starts on its first actual map.
    pub fn choose(&self, slot: usize, preferred: Channel) -> Option<Choice> {
        let material = self.materials.get(slot)?;
        let channel = [
            preferred,
            Channel::Normal,
            Channel::Metallic,
            Channel::Occlusion,
        ]
        .into_iter()
        .find(|&channel| material.binding(channel).is_some())?;
        Some(Choice { slot, channel })
    }

    pub(crate) fn record(&mut self, material: gltf::Material<'_>, buffers: &[gltf::buffer::Data]) {
        let Some(index) = material.index() else {
            return;
        };
        if self.materials.iter().any(|m| m.index == index) {
            return;
        }
        let normal = material.normal_texture();
        let pbr = material.pbr_metallic_roughness();
        let packed = pbr.metallic_roughness_texture();
        let occlusion = material.occlusion_texture();
        if normal.is_none() && packed.is_none() && occlusion.is_none() {
            return;
        }
        if self.materials.len() == MATERIALS {
            self.partial = true;
            return;
        }
        let name = material
            .name()
            .unwrap_or_default()
            .chars()
            .take(64)
            .filter(|c| !c.is_control())
            .collect::<String>();
        let normal = normal.map(|info| {
            (
                self.capture(info.texture().source(), buffers),
                info.scale(),
                info.tex_coord(),
            )
        });
        let occlusion = occlusion.map(|info| {
            (
                self.capture(info.texture().source(), buffers),
                info.strength(),
                info.tex_coord(),
            )
        });
        let packed = packed.map(|info| {
            (
                self.capture(info.texture().source(), buffers),
                pbr.metallic_factor(),
                pbr.roughness_factor(),
                info.tex_coord(),
            )
        });
        self.materials.push(Material {
            index,
            name,
            normal,
            packed,
            occlusion,
        });
    }

    fn capture(&mut self, source: gltf::Image<'_>, buffers: &[gltf::buffer::Data]) -> usize {
        let id = source.index();
        self.images.entry(id).or_insert_with(|| {
            let gltf::image::Source::View { view, mime_type } = source.source() else {
                return Err("Only embedded GLB images are supported for channel inspection.");
            };
            if !matches!(view.buffer().source(), gltf::buffer::Source::Bin)
                || !matches!(mime_type, "image/png" | "image/jpeg")
            {
                return Err("Expected a PNG or JPEG in the GLB binary chunk.");
            }
            let bytes = view
                .offset()
                .checked_add(view.length())
                .and_then(|end| buffers.get(view.buffer().index())?.get(view.offset()..end))
                .ok_or("Invalid image range.")?;
            if bytes.len() > STORED.saturating_sub(self.retained) {
                self.partial = true;
                return Err("The embedded maps exceed the 16 MiB inspection budget.");
            }
            let format = image::guess_format(bytes).map_err(|_| "Image header unavailable.")?;
            if format.to_mime_type() != mime_type {
                return Err("Image type and GLB header disagree.");
            }
            self.retained += bytes.len();
            Ok(Arc::from(bytes))
        });
        id
    }

    /// Decode one selected source on a worker with the same bounded decoder
    /// as base maps. No URI, project path or late filesystem read is involved.
    pub fn preview(&self, choice: Choice) -> Result<Preview, &'static str> {
        let (id, _) = self
            .materials
            .get(choice.slot)
            .and_then(|m| m.binding(choice.channel))
            .ok_or("This material has no such map.")?;
        let data = self
            .images
            .get(&id)
            .ok_or("Map unavailable.")?
            .as_ref()
            .map_err(|e| *e)?;
        let pixels = crate::base_maps::decode(data, &mut 0)
            .ok_or("Unreadable or oversized map. Limit 4096 × 4096.")?;
        Ok(extract(&pixels, choice.channel))
    }
}

fn extract(pixels: &RgbaImage, channel: Channel) -> Preview {
    let (w, h) = pixels.dimensions();
    let largest = w.max(h).max(SIDE);
    let dim = |n: u32| ((n * SIDE + largest / 2) / largest).max(1);
    let (width, height) = (dim(w), dim(h));
    // Nearest texel center. Never sRGB-decode, derive smoothness from alpha,
    // apply a factor twice or composite a packed channel with source alpha.
    let image = RgbaImage::from_fn(width, height, |x, y| {
        let input = pixels.get_pixel(
            (2 * x + 1) * w / (2 * width),
            (2 * y + 1) * h / (2 * height),
        );
        match channel {
            Channel::Normal => Rgba([input[0], input[1], input[2], 255]),
            Channel::Occlusion => Rgba([input[0], input[0], input[0], 255]),
            Channel::Metallic => Rgba([input[2], input[2], input[2], 255]),
            Channel::Roughness => Rgba([input[1], input[1], input[1], 255]),
        }
    });
    Preview {
        original: (w, h),
        image,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    fn fixture(materials: usize, source: Option<&str>) -> tempfile::NamedTempFile {
        let mut payload = Vec::new();
        for n in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
            payload.extend(n.to_le_bytes());
        }
        let mut png = Cursor::new(Vec::new());
        let pixels = RgbaImage::from_raw(2, 1, vec![121, 67, 208, 0, 99, 4, 33, 177]).unwrap();
        pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        payload.extend_from_slice(&bytes);
        let first = json!({"name":"Glass","occlusionTexture":{"index":0,"strength":0.625,"texCoord":1},"normalTexture":{"index":0,"scale":0.25},
             "pbrMetallicRoughness":{"metallicFactor":0.7,"roughnessFactor":0.4,
             "metallicRoughnessTexture":{"index":0}}});
        let second =
            json!({"name":"Glass","pbrMetallicRoughness":{"metallicRoughnessTexture":{"index":0}}});
        let mut cards = vec![second; materials];
        cards[0] = first;
        cards.push(json!({"name":"unreferenced","normalTexture":{"index":0}}));
        let draw = |index| json!({"attributes":{"POSITION":0},"material":index});
        let primitives = (0..materials)
            .rev()
            .map(draw)
            .chain(std::iter::once(draw(0)))
            .collect::<Vec<_>>();
        let image = source
            .map(|uri| json!({"uri":uri}))
            .unwrap_or_else(|| json!({"bufferView":1,"mimeType":"image/png"}));
        let doc = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
            "meshes":[{"primitives":primitives}],"buffers":[{"byteLength":payload.len()}],
            "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":bytes.len()}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],
            "materials":cards,"images":[image],"textures":[{"source":0}]});
        let mut manifest = serde_json::to_vec(&doc).unwrap();
        while manifest.len() % 4 != 0 {
            manifest.push(b' ');
        }
        while payload.len() % 4 != 0 {
            payload.push(0);
        }
        let mut out = b"glTF".to_vec();
        out.extend(2u32.to_le_bytes());
        out.extend(((28 + manifest.len() + payload.len()) as u32).to_le_bytes());
        for (kind, data) in [(b"JSON", manifest), (b"BIN\0", payload)] {
            out.extend((data.len() as u32).to_le_bytes());
            out.extend(kind);
            out.extend(data);
        }
        let file = tempfile::Builder::new().suffix(".glb").tempfile().unwrap();
        std::fs::write(file.path(), out).unwrap();
        file
    }

    #[test]
    fn map_sources_keep_exact_material_indices_and_raw_linear_channels_after_replacement() {
        let file = fixture(2, None);
        let (scene, source) = crate::topology::load_for_inspection(file.path()).unwrap();
        let maps = source.materials().unwrap();
        assert_eq!(scene.triangle_count(), 3);
        assert_eq!(
            maps.items().iter().map(|m| m.index).collect::<Vec<_>>(),
            [1, 0]
        );
        assert_eq!(maps.items()[0].name, maps.items()[1].name);
        assert!(!maps.partial());
        assert_eq!(maps.images.len(), 1);
        assert_eq!(
            maps.choose(0, Channel::Normal).unwrap().channel,
            Channel::Metallic
        );
        assert!(maps
            .preview(Choice {
                slot: 0,
                channel: Channel::Normal
            })
            .is_err());
        assert!(maps.choose(2, Channel::Roughness).is_none());
        std::fs::write(file.path(), b"replacement").unwrap();
        for (channel, factor, first, last) in [
            (
                Channel::Occlusion,
                0.625,
                [121, 121, 121, 255],
                [99, 99, 99, 255],
            ),
            (Channel::Normal, 0.25, [121, 67, 208, 255], [99, 4, 33, 255]),
            (
                Channel::Metallic,
                0.7,
                [208, 208, 208, 255],
                [33, 33, 33, 255],
            ),
            (Channel::Roughness, 0.4, [67, 67, 67, 255], [4, 4, 4, 255]),
        ] {
            let choice = maps.choose(1, channel).unwrap();
            assert_eq!(
                maps.items()[1].tex_coord(channel),
                Some(u32::from(channel == Channel::Occlusion))
            );
            assert_eq!(maps.items()[1].binding(channel), Some((0, factor)));
            let preview = maps.preview(choice).unwrap();
            assert_eq!(preview.original, (2, 1));
            assert_eq!(preview.image.get_pixel(0, 0).0, first);
            assert_eq!(preview.image.get_pixel(1, 0).0, last);
        }
    }

    #[test]
    fn bounds_external_sources_and_repeated_material_instances_are_explicit() {
        let file = fixture(MATERIALS + 1, Some("missing.png"));
        let (_, source) = crate::topology::load_for_inspection(file.path()).unwrap();
        let maps = source.materials().unwrap();
        assert!(maps.partial());
        assert_eq!((maps.items().len(), maps.retained), (MATERIALS, 0));
        let error = maps
            .preview(maps.choose(0, Channel::Roughness).unwrap())
            .err()
            .unwrap();
        assert!(error.contains("embedded"));
    }

    #[test]
    fn an_exhausted_map_budget_or_wrong_mime_never_yields_plausible_pixels() {
        let file = fixture(1, None);
        let gltf::Gltf { document, blob } = gltf::Gltf::open(file.path()).unwrap();
        let mut buffers = gltf::import_buffers(&document, None, blob).unwrap();
        let mut limited = Maps {
            retained: STORED,
            ..Default::default()
        };
        let mut wrong = Maps::default();
        let card = || document.materials().next().unwrap();
        limited.record(card(), &buffers);
        assert!(limited.partial());
        assert_eq!(limited.retained, STORED);
        let choice = limited.choose(0, Channel::Normal).unwrap();
        assert!(limited.preview(choice).err().unwrap().contains("budget"));
        buffers[0].0[36..39].copy_from_slice(&[255, 216, 255]);
        wrong.record(card(), &buffers);
        assert_eq!(wrong.retained, 0);
        assert!(wrong.preview(choice).err().unwrap().contains("disagree"));
    }

    #[test]
    fn occlusion_only_material_has_no_fabricated_normal_or_metallic_channel() {
        let mut maps = Maps::default();
        maps.materials.push(Material {
            index: 4,
            name: "Wood".into(),
            normal: None,
            packed: None,
            occlusion: Some((3, 0., 1)),
        });
        let choice = maps.choose(0, Channel::Roughness).unwrap();
        assert_eq!(choice.channel, Channel::Occlusion);
        assert_eq!(maps.items()[0].binding(choice.channel), Some((3, 0.)));
        assert_eq!(maps.items()[0].tex_coord(choice.channel), Some(1));
        for missing in [Channel::Normal, Channel::Metallic, Channel::Roughness] {
            assert!(maps.items()[0].binding(missing).is_none());
            assert!(maps.items()[0].tex_coord(missing).is_none());
        }
    }

    #[test]
    fn nearest_texel_previews_are_bounded_and_keep_thin_images_visible() {
        for (width, height, expected) in [
            (4096, 1, (512, 1)),
            (2, 4096, (1, 512)),
            (1024, 512, (512, 256)),
        ] {
            let pixels = RgbaImage::from_pixel(width, height, Rgba([99, 100, 200, 0]));
            let result = extract(&pixels, Channel::Roughness);
            assert_eq!(result.image.dimensions(), expected);
            assert!(result.image.pixels().all(|p| p.0 == [100, 100, 100, 255]));
        }
    }
}
