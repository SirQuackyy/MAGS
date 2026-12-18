//! Bounded embedded and reviewed linked glTF color maps. A primitive owns its UV stream even when
//! multiple materials share a name, image or vertex accessor.
mod filter;
use glam::{Vec2, Vec4};
use gltf::texture::{MagFilter, WrappingMode as Wrap};
use image::{GenericImageView, RgbaImage};
use std::{
    borrow::Cow, collections::HashMap, fs::File, io::{Cursor, Read},
    ops::Range, path::{Component, Path, PathBuf}, sync::Arc,
};

#[derive(Debug, Clone)]
pub(crate) struct Surface {
    pub range: Range<usize>,
    pub pixels: Arc<RgbaImage>,
    pub wrap: [Wrap; 2],
    pub nearest: bool,
    pub(super) min: filter::Filter,
    pub mips: Arc<[RgbaImage]>,
    pub base: usize,
    pub coords: Vec<[f32; 2]>,
    // An opaque material always passes, even for a fully transparent texel.
    pub cutoff: f32,
    pub blend: bool,
    pub double_sided: bool,
    pub factor: f32,
    pub vertex_alpha: Vec<f32>,
}

#[derive(Default)]
pub(crate) struct Decoder {
    pub(super) verified_folder: Option<PathBuf>,
    chains: HashMap<usize, Arc<[RgbaImage]>>,
    images: HashMap<usize, Option<Arc<RgbaImage>>>,
    pixels: u64,
    vertices: usize,
    pub requested: usize,
    pub maps: Vec<Surface>,
}

pub(crate) fn decode(data: &[u8], budget: &mut u64) -> Option<Arc<RgbaImage>> {
    if data.len() > 32 * 1024 * 1024 {
        return None;
    }
    let format = image::guess_format(data).ok()?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return None;
    }
    let (w, h) = image::ImageReader::with_format(Cursor::new(data), format)
        .into_dimensions()
        .ok()?;
    let area = u64::from(w) * u64::from(h);
    if area == 0 || w > 4096 || h > 4096 || area > 16_777_216 - *budget {
        return None;
    }
    *budget += area;
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    if img.dimensions() != (w, h) {
        return None;
    }
    Some(Arc::new(img.into_rgba8()))
}

fn image_bytes<'a>(
    source: gltf::image::Source<'_>,
    buffers: &'a [gltf::buffer::Data],
    verified_folder: Option<&Path>,
) -> Option<Cow<'a, [u8]>> {
    match source {
        gltf::image::Source::View { view, .. }
            if matches!(view.buffer().source(), gltf::buffer::Source::Bin) =>
        {
            buffers.get(view.buffer().index())?
                .get(view.offset()..view.offset().checked_add(view.length())?)
                .map(Cow::Borrowed)
        }
        gltf::image::Source::Uri { uri, .. } => {
            let folder = verified_folder?;
            let name = super::scene::percent_decode(uri);
            let mut parts = Path::new(&name)
                .components()
                .filter(|part| *part != Component::CurDir);
            let Component::Normal(name) = parts.next()? else { return None };
            if parts.next().is_some() {
                return None;
            }
            let path = folder.join(name);
            let meta = path.symlink_metadata().ok()?;
            const MAX_BYTES: u64 = 32 * 1024 * 1024;
            if !meta.is_file() || meta.len() > MAX_BYTES {
                return None;
            }
            let mut bytes = Vec::new();
            File::open(path).ok()?.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
            Some(Cow::Owned(bytes))
        }
        _ => None,
    }
}

impl Decoder {
    pub fn add(
        &mut self,
        prim: &gltf::Primitive<'_>,
        buffers: &[gltf::buffer::Data],
        base: usize,
        count: usize,
        range: Range<usize>,
    ) {
        let material = prim.material();
        let Some(info) = material.pbr_metallic_roughness().base_color_texture() else {
            return;
        };
        self.requested += 1;
        if range.is_empty() || count > 2_000_000 - self.vertices || self.maps.len() >= 4096 {
            return;
        }
        let tex = info.texture();
        let source = tex.source();
        let index = source.index();
        let transform = info.texture_transform();
        let channel = transform
            .as_ref()
            .and_then(|t| t.tex_coord())
            .unwrap_or(info.tex_coord());
        if !prim
            .attributes()
            .any(|(sem, a)| sem == gltf::Semantic::TexCoords(channel) && a.count() == count)
        {
            return;
        }
        let folder = self.verified_folder.as_deref();
        let budget = &mut self.pixels;
        let Some(pixels) = self.images.entry(index)
            .or_insert_with(|| image_bytes(source.source(), buffers, folder)
                .and_then(|data| decode(&data, budget)))
            .clone()
        else {
            return;
        };
        let reader = prim.reader(|b| buffers.get(b.index()).map(|b| b.0.as_slice()));
        let Some(stream) = reader.read_tex_coords(channel) else {
            return;
        };
        let mut coords: Vec<_> = stream.into_f32().take(count + 1).collect();
        if coords.len() != count {
            return;
        }
        if let Some(t) = transform {
            let rot = Vec2::from_angle(t.rotation());
            for v in &mut coords {
                *v = (Vec2::from(t.offset()) + rot.rotate(Vec2::from(*v) * Vec2::from(t.scale())))
                    .to_array();
            }
        }
        if !coords
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() <= 65536.)
        {
            return;
        }
        let blend = material.alpha_mode() == gltf::material::AlphaMode::Blend;
        let (cutoff, factor, vertex_alpha) =
            if blend || material.alpha_mode() == gltf::material::AlphaMode::Mask {
                let cutoff = if blend {
                    0.
                } else {
                    material.alpha_cutoff().unwrap_or(0.5)
                };
                let factor = material.pbr_metallic_roughness().base_color_factor()[3];
                if !cutoff.is_finite() || cutoff < 0.0 || !(0.0..=1.0).contains(&factor) {
                    return;
                }
                let mut alpha = Vec::new();
                if let Some(colors) = reader.read_colors(0) {
                    alpha.extend(colors.into_rgba_f32().take(count + 1).map(|c| c[3]));
                    if alpha.len() != count || !alpha.iter().all(|x| (0.0..=1.0).contains(x)) {
                        return;
                    }
                }
                (cutoff, factor, alpha)
            } else {
                (0., 1., Vec::new())
            };
        self.vertices += count;
        let sampler = tex.sampler();
        let min = filter::Filter::from_sampler(sampler.min_filter());
        let mips = if min.mips {
            self.chains
                .entry(index)
                .or_insert_with(|| filter::chain(&pixels).into())
                .clone()
        } else {
            Arc::default()
        };
        self.maps.push(Surface {
            min,
            mips,
            range,
            pixels,
            base,
            coords,
            cutoff,
            factor,
            vertex_alpha,
            blend,
            double_sided: material.double_sided(),
            wrap: [sampler.wrap_s(), sampler.wrap_t()],
            nearest: sampler.mag_filter() == Some(MagFilter::Nearest),
        });
    }
}

fn index(i: i32, n: i32, wrap: Wrap) -> u32 {
    (match wrap {
        Wrap::Repeat => i.rem_euclid(n),
        Wrap::ClampToEdge => i.clamp(0, n - 1),
        Wrap::MirroredRepeat => {
            let k = i.rem_euclid(2 * n);
            k.min(2 * n - 1 - k)
        }
    }) as u32
}

pub(crate) fn linear(channel: u8) -> f32 {
    static LUT: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|i| {
            let x = i as f32 / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    LUT[channel as usize]
}

impl Surface {
    pub fn sample(&self, uv: Vec2) -> Vec4 {
        self.sample_at(&self.pixels, uv, self.nearest)
    }

    fn sample_at(&self, image: &RgbaImage, uv: Vec2, nearest: bool) -> Vec4 {
        let (w, h) = image.dimensions();
        let at = |x, y| {
            let c = image.get_pixel(
                index(x, w as i32, self.wrap[0]),
                index(y, h as i32, self.wrap[1]),
            );
            Vec4::new(linear(c[0]), linear(c[1]), linear(c[2]), c[3] as f32 / 255.)
        };
        let pos = uv * Vec2::new(w as f32, h as f32);
        if nearest {
            return at(pos.x.floor() as i32, pos.y.floor() as i32);
        }
        let p = pos - Vec2::splat(0.5);
        let q = p.floor();
        let (x, y) = (q.x as i32, q.y as i32);
        let f = p - q;
        at(x, y)
            .lerp(at(x + 1, y), f.x)
            .lerp(at(x, y + 1).lerp(at(x + 1, y + 1), f.x), f.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_wraps_edges_and_filters_in_linear_space() {
        let mut surface = Surface {
            blend: false,
            double_sided: false,
            range: 0..3,
            base: 0,
            coords: vec![],
            cutoff: 0.,
            factor: 1.,
            vertex_alpha: vec![],
            pixels: Arc::new(
                RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap(),
            ),
            wrap: [Wrap::Repeat, Wrap::Repeat],
            nearest: true,
            min: filter::Filter::from_sampler(None),
            mips: Arc::default(),
        };
        assert_eq!(
            surface.sample(Vec2::new(-0.25, 0.)),
            Vec4::new(0., 0., 1., 1.)
        );
        assert_eq!(
            surface.sample(Vec2::new(1.25, 1.)),
            Vec4::new(1., 0., 0., 1.)
        );
        surface.wrap[0] = Wrap::MirroredRepeat;
        assert_eq!(
            surface.sample(Vec2::new(1.25, 1.)),
            Vec4::new(0., 0., 1., 1.)
        );
        surface.wrap[0] = Wrap::ClampToEdge;
        assert_eq!(
            surface.sample(Vec2::new(-1., 1.)),
            Vec4::new(1., 0., 0., 1.)
        );
        surface.nearest = false;
        assert_eq!(
            surface.sample(Vec2::new(0.5, 0.5)),
            Vec4::new(0.5, 0., 0.5, 1.)
        );
    }
    #[test]
    fn truncated_images_and_exhausted_preview_budget_are_inert() {
        let mut cursor = Cursor::new(Vec::new());
        RgbaImage::new(2, 2)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        let bytes = cursor.into_inner();
        assert!(decode(&bytes[..15], &mut 0).is_none());
        let mut budget = 16_777_213;
        assert!(decode(&bytes, &mut budget).is_none());
        assert_eq!(budget, 16_777_213);
        assert!(decode(&bytes, &mut 0).is_some());
    }
}

#[cfg(test)]
mod linked_tests {
    use super::*;

    #[test]
    fn reviewed_gltf_renders_a_verified_linked_base_map() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let model = root.join("triangle.gltf");
        let vertices: [f32; 15] = [
            0., 0., 0., 1., 0., 0., 0., 1., 0., // positions
            0., 0., 1., 0., 0., 1., // UVs
        ];
        let bytes: Vec<_> = vertices.into_iter().flat_map(f32::to_le_bytes).collect();
        std::fs::write(root.join("triangle.bin"), bytes).unwrap();
        image::RgbaImage::from_pixel(3, 3, image::Rgba([255, 0, 90, 255]))
            .save(root.join("Swatch Color.png")).unwrap();
        std::fs::write(&model, br#"{
            "asset":{"version":"2.0"},
            "buffers":[{"uri":"triangle.bin","byteLength":60}],
            "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":24}],
            "accessors":[
                {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
                {"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}
            ],
            "images":[{"uri":"Swatch%20Color.png"}],
            "textures":[{"source":0}],
            "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}]}],
            "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0
        }"#).unwrap();
        let ordinary = crate::scene::load_scene(&model).unwrap();
        assert_eq!(ordinary.preview_maps().0, 0);
        let reviewed = crate::scene::load_reviewed_scene(&model).unwrap();
        assert_eq!(reviewed.preview_maps(), (1, 1));
        assert_eq!(reviewed.maps[0].pixels.get_pixel(0, 0).0, [255, 0, 90, 255]);
    }

    #[test]
    fn linked_texture_bytes_require_a_verified_folder_and_a_regular_sibling() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        std::fs::write(root.join("Swatch Color.png"), b"reviewed").unwrap();
        let doc = gltf::Gltf::from_slice(
            br#"{"asset":{"version":"2.0"},"images":[{"uri":"Swatch%20Color.png"},{"uri":"../Swatch%20Color.png"}]}"#,
        ).unwrap();
        let mut images = doc.images();
        let source = images.next().unwrap().source();
        assert!(image_bytes(source, &[], None).is_none());
        let source = doc.images().next().unwrap().source();
        assert_eq!(image_bytes(source, &[], Some(root)).unwrap().as_ref(), b"reviewed");
        assert!(image_bytes(images.next().unwrap().source(), &[], Some(root)).is_none());
    }
}
