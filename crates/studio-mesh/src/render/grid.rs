//! Bounded metre guides shared by the GPU renderer and CPU fallback.
use super::{project_screen, rgba, Camera, ClipVertex, FrameGeometry, Overlay, RenderParams, Vec3};

// Include both endpoints. Never grow a metre grid arbitrarily far back to
// the origin, or accumulate a floating-point step that can stop advancing.
const MAX_SPAN: i32 = 128;

fn axis(lo: f32, hi: f32) -> Option<(i32, i32)> {
    // append checks finite, ordered coordinates within the precision limit.
    let start = lo.floor() as i32 - 1;
    let end = hi.ceil() as i32 + 1;
    let (left, right) = (start.min(-3), end.max(3));
    if right - left <= MAX_SPAN {
        Some((left, right))
    } else if end - start <= MAX_SPAN {
        // A distant, small asset still gets a local grid on whole metres.
        Some((start, end))
    } else {
        // Sparse lines would misleadingly suggest a different unit.
        None
    }
}

pub(super) fn append(
    geom: &mut FrameGeometry,
    overlay: &mut Overlay,
    cam: &Camera,
    p: &RenderParams,
    (min, max): (Vec3, Vec3),
) {
    // At this coordinate scale even the 3 cm half-ticks remain distinct
    // in f32. Omit guides for invalid, point-sized or imprecise frames.
    const LIMIT: f32 = 131_072.;
    if !min.is_finite()
        || !max.is_finite()
        || min.abs().max(max.abs()).max_element() > LIMIT
        || !min.cmple(max).all()
        || min == max
        || !cam.view_proj.is_finite()
    {
        return;
    }

    let mut segment = |a: Vec3, b: Vec3, color| {
        let points = [a, b].map(|v| cam.view_proj * v.extend(1.));
        if points.iter().all(|v| v.is_finite()) {
            geom.depth_lines.extend(points.map(|v| ClipVertex {
                pos: v.to_array(),
                color,
                uv: [0.; 2],
            }));
        }
    };
    if let (Some((x0, x1)), Some((z0, z1))) = (axis(min.x, max.x), axis(min.z, max.z)) {
        let grid = rgba([90, 94, 104, 255]);
        let x_axis = rgba([170, 80, 80, 255]);
        let z_axis = rgba([80, 110, 190, 255]);
        for x in x0..=x1 {
            let point = |z: i32| Vec3::new(x as f32, 0., z as f32);
            segment(point(z0), point(z1), if x == 0 { z_axis } else { grid });
        }
        for z in z0..=z1 {
            let point = |x: i32| Vec3::new(x as f32, 0., z as f32);
            segment(point(x0), point(x1), if z == 0 { x_axis } else { grid });
        }
    }

    // Preserve the separate one-metre ruler even when the grid is too wide.
    let size = (max - min).max_element();
    let rx = max.x + (0.15 * size).max(0.1);
    let rz = (min.z + max.z) * 0.5;
    let color = [235, 200, 80, 255];
    let top = Vec3::new(rx, 1., rz);
    segment(Vec3::new(rx, 0., rz), top, rgba(color));
    for i in 0..=10 {
        let y = i as f32 * 0.1;
        let half = if i % 5 == 0 { 0.06 } else { 0.03 };
        segment(
            Vec3::new(rx - half, y, rz),
            Vec3::new(rx + half, y, rz),
            rgba(color),
        );
    }
    if let Some([x, y]) = project_screen(cam, top, p.width, p.height) {
        // A distant offscreen label can overflow the integer font coordinates.
        if (0.0..=p.width as f32).contains(&x) && (0.0..=p.height as f32).contains(&y) {
            overlay
                .labels
                .push(([x + 4., y - 4.], "1M".to_owned(), color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;

    fn guides(min: Vec3, max: Vec3) -> (Vec<ClipVertex>, Overlay) {
        let cam = Camera {
            view_proj: Mat4::IDENTITY,
            eye: Vec3::ZERO,
            forward: Vec3::NEG_Z,
            right: Vec3::X,
            up: Vec3::Y,
        };
        let mut geom = FrameGeometry::default();
        let mut overlay = Overlay::default();
        append(
            &mut geom,
            &mut overlay,
            &cam,
            &RenderParams::default(),
            (min, max),
        );
        assert!(geom.depth_lines.len() <= 2 * (2 * (MAX_SPAN as usize + 1) + 12));
        assert!(geom
            .depth_lines
            .iter()
            .all(|v| v.pos.iter().all(|n| n.is_finite())));
        (geom.depth_lines, overlay)
    }

    #[test]
    fn normal_grid_retains_metre_spacing_axes_ruler_and_ticks() {
        let (lines, overlay) = guides(Vec3::splat(-0.5), Vec3::splat(0.5));
        assert_eq!(lines.len(), 2 * (7 + 7 + 12));
        for (i, line) in lines[..14].chunks_exact(2).enumerate() {
            let x = i as f32 - 3.;
            assert_eq!(line[0].pos, [x, 0., -3., 1.]);
            assert_eq!(line[1].pos, [x, 0., 3., 1.]);
        }
        assert_eq!(lines[6].color, rgba([80, 110, 190, 255]));
        assert_eq!(lines[20].color, rgba([170, 80, 80, 255]));
        assert_eq!(lines[28].pos, [0.65, 0., 0., 1.]);
        assert_eq!(lines[29].pos, [0.65, 1., 0., 1.]);
        for (i, tick) in lines[30..].chunks_exact(2).enumerate() {
            assert_eq!(tick[0].pos[1], i as f32 * 0.1);
            assert!(tick[0].pos[0] < 0.65 && tick[1].pos[0] > 0.65);
        }
        assert_eq!(overlay.labels[0].1, "1M");
    }

    #[test]
    fn displaced_plane_uses_local_whole_metres_and_wide_scene_keeps_only_ruler() {
        let (lines, overlay) = guides(
            Vec3::new(80_000., 0., -90_000.),
            Vec3::new(80_001., 0., -89_999.),
        );
        assert_eq!(lines.len(), 2 * (4 + 4 + 12));
        assert_eq!(lines[0].pos, [79_999., 0., -90_001., 1.]);
        assert!(overlay.labels.is_empty());
        let (wide, _) = guides(Vec3::splat(-800.), Vec3::splat(800.));
        assert_eq!(wide.len(), 2 * 12);
        let (limit, _) = guides(Vec3::splat(-63.), Vec3::splat(63.));
        assert_eq!(limit.len(), 2 * (2 * 129 + 12));
    }

    #[test]
    fn malformed_point_and_non_advancing_float_bounds_have_no_guides() {
        for (min, max) in [
            (Vec3::ZERO, Vec3::ZERO),
            (Vec3::Y, Vec3::X),
            (Vec3::ZERO, Vec3::new(1., f32::NAN, 1.)),
            (Vec3::splat(f32::NEG_INFINITY), Vec3::ONE),
            (Vec3::ZERO, Vec3::splat(f32::INFINITY)),
            (Vec3::splat(-f32::MAX), Vec3::splat(f32::MAX)),
            (Vec3::ZERO, Vec3::new(16_777_216., 1., 1.)),
            (Vec3::new(-33_554_432., 0., -33_554_432.), Vec3::ONE),
        ] {
            let (lines, overlay) = guides(min, max);
            assert!(lines.is_empty() && overlay.labels.is_empty());
        }
    }
}
