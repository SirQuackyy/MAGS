//! Headless wgpu backend: offscreen RGBA8 + Depth32 targets, readback to an image.
//!
//! Vertices arrive already in clip space with baked colors (see
//! [`super::build_frame`]), so the shaders are pass-through and the result
//! matches the CPU rasterizer.

use std::panic::{catch_unwind, AssertUnwindSafe};

use anyhow::{anyhow, Context, Result};
use image::RgbaImage;
use wgpu::util::DeviceExt;

use super::{ClipVertex, FrameGeometry, RenderParams};

const SHADER: &str = r#"
struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec4<f32>, @location(1) color: vec4<f32>) -> VOut {
    var o: VOut;
    o.pos = pos;
    o.color = color;
    return o;
}

@fragment
fn fs_main(i: VOut) -> @location(0) vec4<f32> {
    return i.color;
}
"#;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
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
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];
        let vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ClipVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attrs,
        };
        let make = |topology, depth_write: bool, compare| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("preview pipeline"),
                layout: Some(&layout),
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
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let tri_pipeline = make(wgpu::PrimitiveTopology::TriangleList, true, wgpu::CompareFunction::Less);
        let depth_line_pipeline = make(wgpu::PrimitiveTopology::LineList, false, wgpu::CompareFunction::LessEqual);
        let top_line_pipeline = make(wgpu::PrimitiveTopology::LineList, false, wgpu::CompareFunction::Always);
        Ok(Self {
            adapter_name: format!("{} / {:?}", info.name, info.backend),
            device,
            queue,
            tri_pipeline,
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

    pub(crate) fn render(&mut self, geom: &FrameGeometry, p: &RenderParams) -> Result<RgbaImage> {
        match catch_unwind(AssertUnwindSafe(|| self.render_inner(geom, p))) {
            Ok(r) => r,
            Err(_) => Err(anyhow!("wgpu panicked during render")),
        }
    }

    fn render_inner(&mut self, geom: &FrameGeometry, p: &RenderParams) -> Result<RgbaImage> {
        self.ensure_targets(p.width, p.height);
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
                            r: bg[0] as f64 / 255.0,
                            g: bg[1] as f64 / 255.0,
                            b: bg[2] as f64 / 255.0,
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
            for (vb, pipeline, count) in [
                (&tri_vb, &self.tri_pipeline, geom.triangles.len()),
                (&dl_vb, &self.depth_line_pipeline, geom.depth_lines.len()),
                (&tl_vb, &self.top_line_pipeline, geom.top_lines.len()),
            ] {
                if let Some(vb) = vb {
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.draw(0..count as u32, 0..1);
                }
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
