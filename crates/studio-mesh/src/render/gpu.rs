//! Headless wgpu backend: offscreen RGBA8 + Depth32 targets, readback to an image.
//!
//! Sample and blend in linear space. The sRGB attachment encodes display bytes.
//! Solid geometry and overlays arrive in display space, so decode them first.

use std::panic::{catch_unwind, AssertUnwindSafe};

use anyhow::{anyhow, Context, Result};
use image::RgbaImage;
use wgpu::util::DeviceExt;

use super::{ClipVertex, FrameGeometry, RenderParams};

const SHADER: &str = r#"
struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec4<f32>, @location(1) color: vec4<f32>, @location(2) uv: vec2<f32>) -> VOut {
    var o: VOut;
    o.pos = pos;
    o.color = color;
    o.uv = uv;
    return o;
}

@fragment
fn fs_main(i: VOut) -> @location(0) vec4<f32> {
    let c = clamp(i.color.rgb, vec3(0.0), vec3(1.0));
    let linear = select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
    return vec4(linear, i.color.a);
}

@group(0) @binding(0) var base_map: texture_2d<f32>;
@group(0) @binding(1) var base_sampler: sampler;
@group(0) @binding(2) var<uniform> material: vec2<f32>; // cutoff, double sided

@fragment
fn fs_map(i: VOut) -> @location(0) vec4<f32> {
    let texel = textureSample(base_map, base_sampler, i.uv);
    if (texel.a * i.color.a < material.x) { discard; }
    return vec4(clamp(texel.rgb * i.color.rgb, vec3(0.0), vec3(1.0)), 1.0);
}

@fragment
fn fs_blend(i: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let texel = textureSample(base_map, base_sampler, i.uv);
    if (!front && material.y == 0.0) { discard; }
    return clamp(texel * i.color, vec4(0.0), vec4(1.0));
}
"#;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

struct Targets {
    width: u32,
    height: u32,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    readback: wgpu::Buffer,
    padded_row: u32,
}

pub(crate) struct GpuRenderer {
    adapter_name: String,
    device: wgpu::Device,
    queue: wgpu::Queue,
    tri_pipeline: wgpu::RenderPipeline,
    map_pipeline: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    maps: Option<(u64, Vec<wgpu::BindGroup>)>,
    depth_line_pipeline: wgpu::RenderPipeline,
    top_line_pipeline: wgpu::RenderPipeline,
    targets: Option<Targets>,
}

impl GpuRenderer {
    /// Try to create a headless device. Returns `None` (never panics) if no adapter is available.
    pub(crate) fn try_new() -> Option<Self> {
        if std::env::var_os("STUDIO_MESH_FORCE_CPU").is_some() {
            return None;
        }
        match catch_unwind(AssertUnwindSafe(Self::new_inner)) {
            Ok(Ok(r)) => Some(r),
            Ok(Err(e)) => {
                tracing::info!("no wgpu adapter, using CPU rasterizer: {e:#}");
                None
            }
            Err(_) => {
                tracing::warn!("wgpu initialisation panicked, using CPU rasterizer");
                None
            }
        }
    }

    pub(crate) fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    fn new_inner() -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|e| anyhow!("request_adapter: {e}"))?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("studio-mesh preview"),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .context("request_device")?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("preview shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("preview layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x2];
        let vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ClipVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attrs,
        };
        let make = |topology, depth_write: bool, compare, mapped: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("preview pipeline"),
                layout: (!mapped).then_some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(vbl.clone())],
                },
                primitive: wgpu::PrimitiveState { topology, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(if !mapped { "fs_main" } else if depth_write { "fs_map" } else { "fs_blend" }),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: (mapped && !depth_write).then_some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let blend_pipeline = make(wgpu::PrimitiveTopology::TriangleList, false, wgpu::CompareFunction::Less, true);
        let map_pipeline = make(wgpu::PrimitiveTopology::TriangleList, true, wgpu::CompareFunction::Less, true);
        let tri_pipeline = make(wgpu::PrimitiveTopology::TriangleList, true, wgpu::CompareFunction::Less, false);
        let depth_line_pipeline = make(wgpu::PrimitiveTopology::LineList, true, wgpu::CompareFunction::LessEqual, false);
        let top_line_pipeline = make(wgpu::PrimitiveTopology::LineList, false, wgpu::CompareFunction::Always, false);
        Ok(Self {
            adapter_name: format!("{} / {:?}", info.name, info.backend),
            device,
            queue,
            tri_pipeline,
            map_pipeline,
            blend_pipeline,
            maps: None,
            depth_line_pipeline,
            top_line_pipeline,
            targets: None,
        })
    }

    fn ensure_targets(&mut self, width: u32, height: u32) {
        if self.targets.as_ref().is_some_and(|t| t.width == width && t.height == height) {
            return;
        }
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let color = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("preview color"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("preview depth"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = (width * 4).div_ceil(align) * align;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preview readback"),
            size: padded_row as u64 * height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        self.targets = Some(Targets {
            width,
            height,
            color_view: color.create_view(&Default::default()),
            depth_view: depth.create_view(&Default::default()),
            color,
            readback,
            padded_row,
        });
    }

    fn prepare_maps(&mut self, scene: &crate::scene::Scene) {
        use gltf::texture::WrappingMode;
        use wgpu::{AddressMode, FilterMode};
        if self.maps.as_ref().is_some_and(|(id, _)| *id == scene.id) { return; }
        self.maps = None;
        let wrap = |mode| match mode {
            WrappingMode::Repeat => AddressMode::Repeat,
            WrappingMode::MirroredRepeat => AddressMode::MirrorRepeat,
            WrappingMode::ClampToEdge => AddressMode::ClampToEdge,
        };
        let layout = self.map_pipeline.get_bind_group_layout(0);
        let translucent = self.blend_pipeline.get_bind_group_layout(0);
        let mut views = std::collections::HashMap::new();
        let mut cutoffs = std::collections::HashMap::new();
        let mut groups = Vec::new();
        for map in &scene.maps {
            let key = (std::sync::Arc::as_ptr(&map.pixels), map.mips.len());
            let view = views.entry(key).or_insert_with(|| {
                let (width, height) = map.pixels.dimensions();
                let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Embedded base color"),
                    size: wgpu::Extent3d {width, height, depth_or_array_layers: 1},
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    mip_level_count: 1 + map.mips.len() as u32, sample_count: 1,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[], texture_binding_view_dimension: None,
                });
                for (mip, image) in std::iter::once(map.pixels.as_ref()).chain(map.mips.iter()).enumerate() {
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: mip as u32,
                            origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                        image.as_raw(),
                        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * image.width()), rows_per_image: None },
                        wgpu::Extent3d {width: image.width(), height: image.height(), depth_or_array_layers: 1},
                    );
                }
                texture.create_view(&Default::default())
            });
            let filter = if map.nearest { FilterMode::Nearest } else { FilterMode::Linear };
            let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wrap(map.wrap[0]), address_mode_v: wrap(map.wrap[1]),
                mag_filter: filter,
                min_filter: if map.min.nearest { FilterMode::Nearest } else { FilterMode::Linear },
                mipmap_filter: if map.min.blend_levels { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest },
                ..Default::default()
            });
            let cutoff = cutoffs.entry((map.cutoff.to_bits(), map.double_sided)).or_insert_with(|| {
                self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Base map alpha cutoff"),
                    contents: bytemuck::cast_slice(&[map.cutoff, if map.double_sided { 1. } else { 0. }]),
                    usage: wgpu::BufferUsages::UNIFORM,
                })
            });
            groups.push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Base color map"), layout: if map.blend { &translucent } else { &layout },
                entries: &[
                    wgpu::BindGroupEntry {binding: 0, resource: wgpu::BindingResource::TextureView(view)},
                    wgpu::BindGroupEntry {binding: 1, resource: wgpu::BindingResource::Sampler(&sampler)},
                    wgpu::BindGroupEntry {binding: 2, resource: cutoff.as_entire_binding()},
                ],
            }));
        }
        self.maps = Some((scene.id, groups));
    }

    pub(crate) fn render(&mut self, geom: &FrameGeometry, p: &RenderParams, scene: &crate::scene::Scene) -> Result<RgbaImage> {
        match catch_unwind(AssertUnwindSafe(|| self.render_inner(geom, p, scene))) {
            Ok(r) => r,
            Err(_) => Err(anyhow!("wgpu panicked during render")),
        }
    }

    fn render_inner(&mut self, geom: &FrameGeometry, p: &RenderParams, scene: &crate::scene::Scene) -> Result<RgbaImage> {
        self.ensure_targets(p.width, p.height);
        self.prepare_maps(scene);
        let t = self.targets.as_ref().expect("targets");
        let make_vb = |data: &[ClipVertex]| {
            (!data.is_empty()).then(|| {
                self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("preview vertices"),
                    contents: bytemuck::cast_slice(data),
                    usage: wgpu::BufferUsages::VERTEX,
                })
            })
        };
        let tri_vb = make_vb(&geom.triangles);
        let dl_vb = make_vb(&geom.depth_lines);
        let tl_vb = make_vb(&geom.top_lines);
        let bg = p.background;
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("preview") });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("preview pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: crate::base_maps::linear(bg[0]) as f64,
                            g: crate::base_maps::linear(bg[1]) as f64,
                            b: crate::base_maps::linear(bg[2]) as f64,
                            a: bg[3] as f64 / 255.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(vb) = &tri_vb {
                pass.set_vertex_buffer(0, vb.slice(..));
                let mut first = 0;
                let groups = &self.maps.as_ref().expect("prepared maps").1;
                for (map, group) in scene.maps.iter().zip(groups).take(if p.hide_maps { 0 } else { groups.len() }) {
                    if first < map.range.start {
                        pass.set_pipeline(&self.tri_pipeline);
                        pass.draw(first as u32..map.range.start as u32, 0..1);
                    }
                    if !map.blend {
                        pass.set_pipeline(&self.map_pipeline);
                        pass.set_bind_group(0, group, &[]);
                        pass.draw(map.range.start as u32..map.range.end as u32, 0..1);
                    }
                    first = map.range.end;
                }
                if first < geom.triangles.len() {
                    pass.set_pipeline(&self.tri_pipeline);
                    pass.draw(first as u32..geom.triangles.len() as u32, 0..1);
                }
            }
            if let Some(vb) = &dl_vb {
                pass.set_pipeline(&self.depth_line_pipeline);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..geom.depth_lines.len() as u32, 0..1);
            }
            if let Some(vb) = tri_vb.as_ref().filter(|_| !geom.translucent.is_empty()) {
                pass.set_vertex_buffer(0, vb.slice(..));
                let groups = &self.maps.as_ref().expect("prepared maps").1;
                for &index in &geom.translucent {
                    let map = &scene.maps[index];
                    pass.set_pipeline(&self.blend_pipeline);
                    pass.set_bind_group(0, &groups[index], &[]);
                    pass.draw(map.range.start as u32..map.range.end as u32, 0..1);
                }
            }
            if let Some(vb) = &tl_vb {
                pass.set_pipeline(&self.top_line_pipeline);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..geom.top_lines.len() as u32, 0..1);
            }
        }
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &t.color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &t.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(t.padded_row),
                    rows_per_image: Some(t.height),
                },
            },
            wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);

        let slice = t.readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| anyhow!("poll: {e}"))?;
        rx.recv().context("map callback dropped")?.map_err(|e| anyhow!("map_async: {e}"))?;
        let mut img = RgbaImage::new(t.width, t.height);
        {
            let data = slice.get_mapped_range().map_err(|e| anyhow!("get_mapped_range: {e:?}"))?;
            let row = (t.width * 4) as usize;
            for y in 0..t.height as usize {
                let src = &data[y * t.padded_row as usize..y * t.padded_row as usize + row];
                img.as_mut()[y * row..(y + 1) * row].copy_from_slice(src);
            }
        }
        t.readback.unmap();
        Ok(img)
    }
}
