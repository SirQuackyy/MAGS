//! `animation_contact_sheet_renderer`: multi-angle keyframe contact sheets.
//!
//! For each clip one PNG grid is written: rows = view angles (front, side,
//! three-quarter by default), columns = 0 %, 25 %, 50 %, 75 %, 100 % of the
//! clip. The camera is fixed per sheet (framed on the union of all sampled
//! poses) so motion reads correctly. Files without clips get a single static
//! four-angle turntable sheet.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use glam::Vec3;
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::anim::{self, LoopSeamError};
use crate::font;
use crate::render::{Previewer, RenderParams};
use crate::scene::{self, Scene};

/// A camera angle row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewAngle {
    pub name: String,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
}

impl ViewAngle {
    pub fn new(name: &str, yaw_deg: f32, pitch_deg: f32) -> Self {
        Self { name: name.to_string(), yaw_deg, pitch_deg }
    }
}

/// Contact sheet options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContactSheetOptions {
    pub cell_width: u32,
    pub cell_height: u32,
    pub angles: Vec<ViewAngle>,
    /// Sample points as fractions of clip duration.
    pub fractions: Vec<f32>,
    pub root_motion: bool,
    pub show_skeleton: bool,
    pub show_grid: bool,
    pub wireframe: bool,
    pub background: [u8; 4],
    pub prefer_gpu: bool,
    /// Only render these clip names (empty = all).
    pub clips: Vec<String>,
}

impl Default for ContactSheetOptions {
    fn default() -> Self {
        Self {
            cell_width: 256,
            cell_height: 256,
            angles: vec![
                ViewAngle::new("front", 0.0, 10.0),
                ViewAngle::new("side", 90.0, 10.0),
                ViewAngle::new("three-quarter", 45.0, 20.0),
            ],
            fractions: vec![0.0, 0.25, 0.5, 0.75, 1.0],
            root_motion: false,
            show_skeleton: true,
            show_grid: true,
            wireframe: false,
            background: [32, 34, 40, 255],
            prefer_gpu: true,
            clips: Vec::new(),
        }
    }
}

/// Height of the title strip at the top of each sheet.
pub const HEADER_HEIGHT: u32 = 24;

/// One written sheet.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetInfo {
    /// `None` for the static turntable sheet.
    pub clip: Option<String>,
    pub png_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub duration_s: f32,
    pub frame_times_s: Vec<f32>,
    pub angle_names: Vec<String>,
    pub cell_width: u32,
    pub cell_height: u32,
    pub loop_seam_error: Option<LoopSeamError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_displacements_m: Option<Vec<[f32; 3]>>,
}

/// Result of [`render_contact_sheets`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactSheetReport {
    pub source: String,
    pub backend: String,
    pub sheets: Vec<SheetInfo>,
    pub render_ms: f64,
}

/// Load `path` and write contact sheets into `out_dir`.
pub fn render_contact_sheets(path: &Path, out_dir: &Path, opts: &ContactSheetOptions) -> Result<ContactSheetReport> {
    let scene = scene::load_scene(path)?;
    let mut previewer = Previewer::new(opts.prefer_gpu);
    render_contact_sheets_for_scene(&scene, &mut previewer, out_dir, opts)
}

/// Same as [`render_contact_sheets`] with an existing scene and renderer.
pub fn render_contact_sheets_for_scene(
    scene: &Scene,
    previewer: &mut Previewer,
    out_dir: &Path,
    opts: &ContactSheetOptions,
) -> Result<ContactSheetReport> {
    render_contact_sheets_with_check(scene, previewer, out_dir, opts, || Ok(()))
}

/// Render with a caller-supplied check before expensive steps. If the check
/// fails, previously written sheets remain in the caller's output directory.
pub fn render_contact_sheets_with_check(
    scene: &Scene,
    previewer: &mut Previewer,
    out_dir: &Path,
    opts: &ContactSheetOptions,
    mut check: impl FnMut() -> Result<()>,
) -> Result<ContactSheetReport> {
    check()?;
    let t0 = Instant::now();
    std::fs::create_dir_all(out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let stem = sanitize(scene.path.file_stem().and_then(|s| s.to_str()).unwrap_or("asset"));
    let mut sheets = Vec::new();

    let selected: Vec<usize> = (0..scene.clips.len())
        .filter(|&i| opts.clips.is_empty() || opts.clips.iter().any(|c| c.eq_ignore_ascii_case(&scene.clips[i].name)))
        .collect();

    if selected.is_empty() {
        let angles = [
            ViewAngle::new("front", 0.0, 15.0),
            ViewAngle::new("right", 90.0, 15.0),
            ViewAngle::new("back", 180.0, 15.0),
            ViewAngle::new("left", 270.0, 15.0),
        ];
        check()?;
        let bounds = previewer.rest_bounds(scene);
        let (cw, ch) = (opts.cell_width.max(32), opts.cell_height.max(32));
        let (w, h) = (cw * angles.len() as u32, HEADER_HEIGHT + ch);
        let mut sheet = RgbaImage::from_pixel(w, h, Rgba([18, 19, 23, 255]));
        let title = format!("{stem}  TURNTABLE  {} TRIS", scene.triangle_count());
        font::draw_text(&mut sheet, 6, 6, &title, 2, [230, 230, 235, 255]);
        for (col, a) in angles.iter().enumerate() {
            check()?;
            let p = cell_params(opts, a, None, 0.0, bounds);
            let img = previewer.render(scene, &p)?;
            let (x, y) = (col as u32 * cw, HEADER_HEIGHT);
            image::imageops::replace(&mut sheet, &img, x as i64, y as i64);
            font::draw_label(&mut sheet, x as i32 + 4, (y + ch) as i32 - 12, &a.name, 1, [200, 200, 210, 255]);
            frame_cell(&mut sheet, x, y, cw, ch);
        }
        let out = out_dir.join(format!("{stem}_turntable.png"));
        check()?;
        sheet.save(&out).with_context(|| format!("writing {}", out.display()))?;
        sheets.push(SheetInfo {
            clip: None,
            png_path: out,
            width: w,
            height: h,
            duration_s: 0.0,
            frame_times_s: vec![0.0],
            angle_names: angles.iter().map(|angle| angle.name.clone()).collect(),
            cell_width: cw,
            cell_height: ch,
            loop_seam_error: None,
            root_displacements_m: None,
        });
    }

    for ci in selected {
        check()?;
        let clip = &scene.clips[ci];
        let times: Vec<f32> = opts.fractions.iter().map(|f| f.clamp(0.0, 1.0) * clip.duration_s).collect();
        // Fixed camera: union of bounds over every sampled pose.
        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        let root = scene.root_motion_node(ci).map(|node| {
            let start = anim::sample_pose(scene, Some(ci), 0., true).node_position(node);
            (node, start)
        });
        let mut displacements = root.map(|_| Vec::with_capacity(times.len()));
        for &t in &times {
            check()?;
            let pose = anim::sample_pose(scene, Some(ci), t, opts.root_motion);
            if let (Some((node, start)), Some(samples)) = (root, &mut displacements) {
                let position = if opts.root_motion {
                    pose.node_position(node)
                } else {
                    anim::sample_pose(scene, Some(ci), t, true).node_position(node)
                };
                samples.push((position - start).to_array());
            }
            if let Some((a, b)) = anim::pose_bounds(scene, &pose) {
                bmin = bmin.min(a);
                bmax = bmax.max(b);
            }
        }
        let bounds = if bmin.x.is_finite() { (bmin, bmax) } else { previewer.rest_bounds(scene) };
        check()?;
        let seam = anim::loop_seam_error(scene, ci);
        let (cw, ch) = (opts.cell_width.max(32), opts.cell_height.max(32));
        let cols = times.len().max(1) as u32;
        let rows = opts.angles.len().max(1) as u32;
        let (w, h) = (cw * cols, HEADER_HEIGHT + ch * rows);
        let mut sheet = RgbaImage::from_pixel(w, h, Rgba([18, 19, 23, 255]));
        let title = format!(
            "{}  {:.2}S  SEAM {:.1}CM {:.1}DEG{}",
            clip.name,
            clip.duration_s,
            seam.position_m * 100.0,
            seam.rotation_deg,
            if seam.seamless { "  LOOP OK" } else { "" }
        );
        font::draw_text(&mut sheet, 6, 6, &title, 2, [230, 230, 235, 255]);
        for (row, a) in opts.angles.iter().enumerate() {
            for (col, (&t, &f)) in times.iter().zip(opts.fractions.iter()).enumerate() {
                check()?;
                let p = cell_params(opts, a, Some(ci), t, bounds);
                let img = previewer.render(scene, &p)?;
                let (x, y) = (col as u32 * cw, HEADER_HEIGHT + row as u32 * ch);
                image::imageops::replace(&mut sheet, &img, x as i64, y as i64);
                let label = format!("{} {:.0}% {:.2}S", clip.name, f * 100.0, t);
                font::draw_label(&mut sheet, x as i32 + 4, y as i32 + 4, &label, 1, [235, 235, 240, 255]);
                if col == 0 {
                    font::draw_label(&mut sheet, x as i32 + 4, (y + ch) as i32 - 12, &a.name, 1, [200, 200, 210, 255]);
                }
                frame_cell(&mut sheet, x, y, cw, ch);
            }
        }
        let out = out_dir.join(format!("{stem}_{ci:03}_{}_contact.png", sanitize(&clip.name)));
        check()?;
        sheet.save(&out).with_context(|| format!("writing {}", out.display()))?;
        sheets.push(SheetInfo {
            clip: Some(clip.name.clone()),
            png_path: out,
            width: w,
            height: h,
            duration_s: clip.duration_s,
            frame_times_s: times,
            angle_names: opts.angles.iter().map(|angle| angle.name.clone()).collect(),
            cell_width: cw,
            cell_height: ch,
            loop_seam_error: Some(seam),
            root_displacements_m: displacements.filter(|samples| {
                samples.iter().flatten().all(|value| value.is_finite())
            }),
        });
    }

    Ok(ContactSheetReport {
        source: scene.path.display().to_string(),
        backend: previewer.backend_name().to_string(),
        sheets,
        render_ms: t0.elapsed().as_secs_f64() * 1000.0,
    })
}

fn cell_params(opts: &ContactSheetOptions, a: &ViewAngle, clip: Option<usize>, t: f32, bounds: (Vec3, Vec3)) -> RenderParams {
    RenderParams {
        hide_maps: false,
        width: opts.cell_width.max(32),
        height: opts.cell_height.max(32),
        yaw_deg: a.yaw_deg,
        pitch_deg: a.pitch_deg,
        zoom: 1.0,
        wireframe: opts.wireframe,
        show_skeleton: opts.show_skeleton,
        show_grid: opts.show_grid,
        clip,
        time_s: t,
        root_motion: opts.root_motion,
        background: opts.background,
        frame_bounds: Some((bounds.0.to_array(), bounds.1.to_array())),
    }
}

fn frame_cell(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32) {
    let c = Rgba([10, 10, 12, 255]);
    for i in 0..w {
        if x + i < img.width() {
            img.put_pixel(x + i, y, c);
        }
    }
    for j in 0..h {
        if y + j < img.height() {
            img.put_pixel(x, y + j, c);
        }
    }
}

fn sanitize(s: &str) -> String {
    let out: String = s
        .chars()
        .take(64)
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if out.is_empty() {
        "clip".to_string()
    } else {
        out
    }
}
