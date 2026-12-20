mod common;

use std::time::Instant;

use studio_mesh::audit::{AssetTier, AuditBudget, Severity};
use studio_mesh::contact_sheet::{ContactSheetOptions, HEADER_HEIGHT};
use studio_mesh::render::{Previewer, RenderParams};
use studio_mesh::{anim, audit, load_scene, render_contact_sheets};

fn has_code(r: &studio_mesh::AuditReport, code: &str) -> bool {
    r.issues.iter().any(|i| i.code == code)
}

#[test]
fn static_cube_loads_and_passes() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::cube_gltf(dir.path(), "crate.gltf", [-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], true, 1.0);
    let s = load_scene(&p).unwrap();
    assert_eq!(s.triangle_count(), 12);
    assert_eq!(s.meshes[0].material_slots, vec!["M_Body".to_string()]);

    let r = audit(&p, &AuditBudget::for_tier(AssetTier::Prop)).unwrap();
    assert_eq!(r.triangles, 12);
    assert_eq!(r.vertices, 8);
    assert!(r.has_uv0);
    assert!(r.pivot.ok, "{:?}", r.pivot);
    assert_eq!(r.bounds_min, [-0.5, 0.0, -0.5]);
    assert_eq!(r.bounds_max, [0.5, 1.0, 0.5]);
    assert!(r.pass, "issues: {:?}", r.issues);
    assert!(!has_code(&r, "pivot_not_bottom_center"));
    let json = serde_json::to_value(&r).unwrap();
    assert!(json.get("hasUv0").is_some() && json.get("nonUnitScaleNodes").is_some());
}

#[test]
fn centered_cube_warns_about_pivot() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::cube_gltf(dir.path(), "c.gltf", [-0.5, -0.5, -0.5], [0.5, 0.5, 0.5], true, 1.0);
    let r = audit(&p, &AuditBudget::for_tier(AssetTier::Prop)).unwrap();
    assert!(has_code(&r, "pivot_not_bottom_center"));
    assert!(!r.pivot.ok);
    assert!(r.pass, "pivot is a warning, not an error");
}

#[test]
fn non_unit_scale_and_missing_uvs_fail() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::cube_gltf(dir.path(), "s.gltf", [-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], false, 2.0);
    let r = audit(&p, &AuditBudget::for_tier(AssetTier::Prop)).unwrap();
    assert!(has_code(&r, "non_unit_scale"));
    assert!(has_code(&r, "missing_uv0"));
    assert_eq!(r.root_scale, [2.0, 2.0, 2.0]);
    assert!(!r.pass);
    let sev = r.issues.iter().find(|i| i.code == "non_unit_scale").unwrap().severity;
    assert_eq!(sev, Severity::Error);
}

#[test]
fn prop_budget_exceeded() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::grid_gltf(dir.path(), "grid.gltf", 45); // 4050 tris
    let prop = audit(&p, &AuditBudget::for_tier(AssetTier::Prop)).unwrap();
    assert_eq!(prop.triangles, 4050);
    assert!(has_code(&prop, "tri_budget_exceeded"));
    assert!(!prop.pass);
    let env = audit(&p, &AuditBudget::for_tier(AssetTier::Environment)).unwrap();
    assert!(!has_code(&env, "tri_budget_exceeded"));
    let custom = AuditBudget::from_tier_with_overrides(AssetTier::Prop, &serde_json::json!({"maxTris": 5000})).unwrap();
    assert!(audit(&p, &custom).unwrap().pass);
    let by_tier = AuditBudget::from_tier_with_overrides(AssetTier::Prop, &serde_json::json!({"tier": "character"})).unwrap();
    assert_eq!(by_tier.max_tris, Some(20_000));
}

#[test]
fn skinned_bar_sampling_and_seams() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::skinned_bar_gltf(dir.path(), "bar.gltf");
    let s = load_scene(&p).unwrap();
    assert_eq!(s.clips.len(), 3);
    let bend = s.clips.iter().position(|c| c.name == "Bend").unwrap();
    let swing = s.clips.iter().position(|c| c.name == "Swing").unwrap();
    let walk = s.clips.iter().position(|c| c.name == "Walk").unwrap();
    assert!((s.clips[bend].duration_s - 1.0).abs() < 1e-5);
    let tip = s.nodes.iter().position(|n| n.name == "Tip").unwrap();

    // t = 0: rest
    let p0 = anim::sample_pose(&s, Some(bend), 0.0, false);
    assert!((p0.node_position(tip) - glam::Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5);
    let v0 = anim::skin_positions(&s, &p0, 0);
    assert!((v0[8].y - 2.0).abs() < 1e-5, "top ring at y=2 at rest");

    // t = 0.5: tip rotated 90° about Z → top ring swings to x≈-1, y≈1
    let p5 = anim::sample_pose(&s, Some(bend), 0.5, false);
    let rot = p5.local[tip].rotation;
    assert!((rot.angle_between(glam::Quat::from_rotation_z(90f32.to_radians()))).abs() < 1e-3);
    let v5 = anim::skin_positions(&s, &p5, 0);
    let top: glam::Vec3 = v5[8..12].iter().copied().sum::<glam::Vec3>() / 4.0;
    assert!((top.x + 1.0).abs() < 1e-3 && (top.y - 1.0).abs() < 1e-3, "top ring centroid {top:?}");
    // bottom ring is weighted to Root and must not move
    assert!((v5[0] - v0[0]).length() < 1e-5);

    // t = 1: back to rest for Bend
    let p1 = anim::sample_pose(&s, Some(bend), 1.0, false);
    assert!(p1.local[tip].rotation.angle_between(glam::Quat::IDENTITY) < 1e-3);

    let seam_bend = anim::loop_seam_error(&s, bend);
    assert!(seam_bend.seamless, "{seam_bend:?}");
    let seam_swing = anim::loop_seam_error(&s, swing);
    assert!(!seam_swing.seamless);
    assert!((seam_swing.rotation_deg - 90.0).abs() < 0.1, "{seam_swing:?}");
    assert_eq!(seam_swing.worst_node.as_deref(), Some("Tip"));

    // Root motion vs in place
    let root = s.nodes.iter().position(|n| n.name == "Root").unwrap();
    assert_eq!(s.root_motion_node(walk), Some(root));
    let rm = anim::sample_pose(&s, Some(walk), 1.0, true);
    let ip = anim::sample_pose(&s, Some(walk), 1.0, false);
    assert!((rm.node_position(root).z - 2.0).abs() < 1e-4);
    assert!(ip.node_position(root).z.abs() < 1e-4);

    let r = audit(&p, &AuditBudget::for_tier(AssetTier::Character)).unwrap();
    assert_eq!(r.bones, 2);
    assert!(!r.humanoid_guess);
    let walk_info = r.clips.iter().find(|c| c.name == "Walk").unwrap();
    assert!((walk_info.root_travel_m - 2.0).abs() < 1e-3);
    assert_eq!(walk_info.fps_guess, Some(30.0));
    assert_eq!(walk_info.frame_count, Some(31));
    assert!(walk_info.loop_seam_error.seamless, "in-place walk loops: {:?}", walk_info.loop_seam_error);
    assert!(r.pass, "{:?}", r.issues);
}

fn distinct_pixels(img: &image::RgbaImage, bg: [u8; 4]) -> usize {
    img.pixels().filter(|p| p.0 != bg).count()
}

#[test]
fn cpu_render_draws_and_modes_differ() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::cube_gltf(dir.path(), "crate.gltf", [-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], true, 1.0);
    let s = load_scene(&p).unwrap();
    let mut r = Previewer::cpu();
    assert_eq!(r.backend_name(), "cpu");
    let base = RenderParams { width: 160, height: 120, show_grid: false, ..Default::default() };
    let solid = r.render(&s, &base).unwrap();
    assert_eq!(solid.dimensions(), (160, 120));
    let drawn = distinct_pixels(&solid, base.background);
    assert!(drawn > 160 * 120 / 20, "solid render drew {drawn} px");
    let wire = r.render(&s, &RenderParams { wireframe: true, ..base.clone() }).unwrap();
    assert_ne!(solid.as_raw(), wire.as_raw());
    assert!(distinct_pixels(&wire, base.background) < drawn, "wireframe should cover fewer pixels");
    let grid = r.render(&s, &RenderParams { show_grid: true, ..base.clone() }).unwrap();
    assert!(distinct_pixels(&grid, base.background) > drawn);

    // Skeleton overlay on the skinned bar changes pixels.
    let bar = load_scene(&common::skinned_bar_gltf(dir.path(), "bar.gltf")).unwrap();
    let a = r.render(&bar, &base).unwrap();
    let b = r.render(&bar, &RenderParams { show_skeleton: true, ..base.clone() }).unwrap();
    assert_ne!(a.as_raw(), b.as_raw());
    // Animated frame differs from rest.
    let bend = bar.clips.iter().position(|c| c.name == "Bend");
    let c = r.render(&bar, &RenderParams { clip: bend, time_s: 0.5, ..base.clone() }).unwrap();
    assert_ne!(a.as_raw(), c.as_raw());
}

#[test]
fn gpu_init_fails_gracefully() {
    // On machines without an adapter this must silently fall back to the CPU.
    let dir = tempfile::tempdir().unwrap();
    let p = common::cube_gltf(dir.path(), "crate.gltf", [-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], true, 1.0);
    let s = load_scene(&p).unwrap();
    let mut r = Previewer::new(true);
    eprintln!("backend: {}", r.backend_name());
    let params = RenderParams { width: 96, height: 96, ..Default::default() };
    let img = r.render(&s, &params).unwrap();
    assert!(distinct_pixels(&img, params.background) > 0);
    if r.is_gpu() {
        // Visual equivalence: GPU and CPU outputs should be nearly identical.
        let cpu = Previewer::cpu().render(&s, &params).unwrap();
        let diff = img.pixels().zip(cpu.pixels()).filter(|(a, b)| a.0 != b.0).count();
        assert!(diff < (96 * 96) / 10, "gpu vs cpu differ in {diff} px");
    }
}

#[test]
fn motion_contact_sheets_keep_colliding_clip_names_separate() {
    let dir = tempfile::tempdir().unwrap();
    let input = common::skinned_bar_gltf(dir.path(), "bar.gltf");
    let mut scene = load_scene(&input).unwrap();
    scene.clips.truncate(2);
    scene.clips[0].name = "Walk slow".into();
    scene.clips[1].name = "Walk/slow".into();
    let opts = ContactSheetOptions { cell_width: 64, cell_height: 64, prefer_gpu: false, ..Default::default() };
    let mut renderer = Previewer::cpu();
    let report = studio_mesh::contact_sheet::render_contact_sheets_for_scene(
        &scene, &mut renderer, dir.path(), &opts,
    ).unwrap();
    let [first, second] = report.sheets.as_slice() else { panic!("Expected two motion sheets") };
    assert_eq!(first.clip.as_deref(), Some("Walk slow"));
    assert_eq!(second.clip.as_deref(), Some("Walk/slow"));
    assert_ne!(first.png_path, second.png_path);
    assert_ne!(std::fs::read(&first.png_path).unwrap(), std::fs::read(&second.png_path).unwrap());
}

#[test]
fn cancelled_contact_sheet_stops_before_export_and_can_restart() {
    use studio_mesh::contact_sheet::render_contact_sheets_with_check;

    let dir = tempfile::tempdir().unwrap();
    let input = common::skinned_bar_gltf(dir.path(), "bar.gltf");
    let scene = load_scene(&input).unwrap();
    let out = dir.path().join("sheets");
    let opts = ContactSheetOptions {
        cell_width: 64,
        cell_height: 64,
        prefer_gpu: false,
        ..Default::default()
    };
    let mut renderer = Previewer::cpu();

    let mut checks = 0;
    let error = render_contact_sheets_with_check(&scene, &mut renderer, &out, &opts, || {
        checks += 1;
        anyhow::ensure!(checks < 11, "request ended");
        Ok(())
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "request ended");
    assert_eq!(checks, 11);
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);

    let report = render_contact_sheets_with_check(&scene, &mut renderer, &out, &opts, || Ok(()))
        .unwrap();
    assert_eq!(report.sheets.len(), scene.clips.len());
    assert!(report.sheets.iter().all(|sheet| sheet.png_path.is_file()));
}

#[test]
fn contact_sheets_have_expected_dimensions() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("sheets");
    let p = common::skinned_bar_gltf(dir.path(), "bar.gltf");
    let opts = ContactSheetOptions { cell_width: 96, cell_height: 80, prefer_gpu: false, ..Default::default() };
    let rep = render_contact_sheets(&p, &out, &opts).unwrap();
    assert_eq!(rep.sheets.len(), 3);
    for sh in &rep.sheets {
        assert!(sh.png_path.is_file());
        let img = image::open(&sh.png_path).unwrap();
        assert_eq!((img.width(), img.height()), (96 * 5, HEADER_HEIGHT + 80 * 3));
        assert_eq!((sh.width, sh.height), (img.width(), img.height()));
        assert_eq!(sh.frame_times_s.len(), 5);
    }
    if let Some(keep) = std::env::var_os("STUDIO_MESH_PREVIEW_DIR") {
        std::fs::create_dir_all(&keep).unwrap();
        for sh in &rep.sheets {
            std::fs::copy(&sh.png_path, std::path::Path::new(&keep).join(sh.png_path.file_name().unwrap())).unwrap();
        }
    }
    let swing = rep.sheets.iter().find(|s| s.clip.as_deref() == Some("Swing")).unwrap();
    assert!((swing.frame_times_s[2] - 0.5).abs() < 1e-6);
    assert!(!swing.loop_seam_error.as_ref().unwrap().seamless);

    assert!(swing.root_displacements_m.is_none());
    let walk = rep.sheets.iter().find(|s| s.clip.as_deref() == Some("Walk")).unwrap();
    assert_eq!(
        walk.root_displacements_m.as_deref(),
        Some([[0., 0., 0.], [0., 0., 0.5], [0., 0., 1.], [0., 0., 1.5], [0., 0., 2.]].as_slice())
    );

    // Static file → one turntable sheet.
    let cube = common::cube_gltf(dir.path(), "crate.gltf", [-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], true, 1.0);
    let rep = render_contact_sheets(&cube, &out, &opts).unwrap();
    assert_eq!(rep.sheets.len(), 1);
    assert!(rep.sheets[0].clip.is_none());
    let img = image::open(&rep.sheets[0].png_path).unwrap();
    assert_eq!((img.width(), img.height()), (96 * 4, HEADER_HEIGHT + 80));
}

#[test]
fn fbx_ascii_cube_loads_in_meters() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::cube_fbx(dir.path(), "cube.fbx");
    let s = load_scene(&p).unwrap();
    assert_eq!(s.triangle_count(), 12);
    assert!((s.unit_scale_to_m - 0.01).abs() < 1e-6, "authored in cm: {}", s.unit_scale_to_m);
    let r = audit(&p, &AuditBudget::for_tier(AssetTier::Prop)).unwrap();
    let h = r.bounds_max[1] - r.bounds_min[1];
    assert!((h - 1.0).abs() < 1e-3, "cube should be 1 m tall, got {h} ({:?}..{:?})", r.bounds_min, r.bounds_max);
    assert!(r.has_uv0);
    assert_eq!(r.materials, vec!["M_Body".to_string()]);
    assert!(r.pivot.ok, "{:?} {:?}", r.pivot, r.issues);
    assert!(has_code(&r, "authored_units"));
    assert_eq!(s.clips.len(), 1, "anim stack");
    assert!((s.clips[0].duration_s - 1.0).abs() < 1e-3, "duration {}", s.clips[0].duration_s);
    let cube = s.nodes.iter().position(|n| n.name == "Cube").unwrap();
    let pose = anim::sample_pose(&s, Some(0), 1.0, true);
    let ang = pose.local[cube].rotation.angle_between(glam::Quat::IDENTITY).to_degrees();
    assert!((ang - 90.0).abs() < 0.5, "end rotation {ang}");
}

#[test]
#[ignore = "timing check: run with --release -- --ignored"]
fn cpu_render_20k_tris_timing() {
    let dir = tempfile::tempdir().unwrap();
    let p = common::grid_gltf(dir.path(), "g.gltf", 100); // 20k tris
    let s = load_scene(&p).unwrap();
    let mut r = Previewer::cpu();
    let params = RenderParams { width: 512, height: 512, pitch_deg: 45.0, ..Default::default() };
    r.render(&s, &params).unwrap();
    let n = 20;
    let t0 = Instant::now();
    for i in 0..n {
        r.render(&s, &RenderParams { yaw_deg: i as f32 * 18.0, ..params.clone() }).unwrap();
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
    eprintln!("CPU render 20k tris @512²: {ms:.2} ms/frame");
    let t0 = Instant::now();
    let _ = audit(&common::grid_gltf(dir.path(), "g2.gltf", 40), &AuditBudget::default()).unwrap();
    eprintln!("audit 3.2k tris: {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
    assert!(ms < 25.0, "{ms} ms");
}

#[test]
fn vertex_tint_and_material_factor_survive_the_dock_renderer() {
    use serde_json::json;
    let mut b = common::Builder::default();
    let pos = b.vec3(&[[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]]);
    let colors = b.vec3(&[[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
    let doc = b.finish(json!({
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [1.0, 0.5, 0.25, 1.0]}}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos, "COLOR_0": colors}, "material": 0}]}]
    }));
    let dir = tempfile::tempdir().unwrap();
    let source = common::write(dir.path(), "mixed.gltf", &doc);
    let scene = load_scene(&source).unwrap();
    assert_eq!(scene.meshes[0].preview_colors, [Some([1.,0.,0.]),Some([0.,0.5,0.]),Some([0.,0.,0.25])]);
    let img = Previewer::cpu().render(&scene, &RenderParams {
        width: 96, height: 96, yaw_deg: 0., pitch_deg: 0., show_grid: false, ..Default::default()
    }).unwrap();
    for channel in 0..3 {
        assert!(img.pixels().any(|p| p[channel] > 60 && (0..3).all(|i| i == channel || p[i] < p[channel] / 2)));
    }
    assert!(img.get_pixel(48,48).0[..3].iter().all(|&v| v > 20));
}
