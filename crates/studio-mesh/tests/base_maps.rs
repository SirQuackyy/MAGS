//! No imported sample or Unity installation is required.
use image::{ImageFormat, RgbaImage};
use serde_json::json;
use std::io::Cursor;
use studio_mesh::{
    scene::{load_scene, Scene},
    Previewer, RenderParams,
};

fn plane(opaque: bool, transformed: bool) -> Scene {
    material_plane(opaque, transformed, None)
}

// factor, cutoff, vertex alpha, solid backing card
fn material_plane(
    opaque: bool,
    transformed: bool,
    mask: Option<(f32, Option<f32>, u8, bool)>,
) -> Scene {
    let file = plane_file(opaque, transformed, mask);
    load_scene(file.path()).unwrap()
}

fn plane_file(
    opaque: bool,
    transformed: bool,
    mask: Option<(f32, Option<f32>, u8, bool)>,
) -> tempfile::NamedTempFile {
    let file = tempfile::Builder::new().suffix(".glb").tempfile().unwrap();
    let mut payload = Vec::new();
    for value in [
        -1f32, 1., 0., -1., -1., 0., 1., -1., 0., -1., 1., 0., 1., -1., 0., 1., 1., 0.,
    ] {
        payload.extend(value.to_le_bytes());
    }
    // The decoy UV0 samples only the first texel. UV1 fills the quad.
    payload.extend([0; 48]);
    for value in [0f32, 0., 0., 1., 1., 1., 0., 0., 1., 1., 1., 0.] {
        payload.extend(value.to_le_bytes());
    }
    let pixels = RgbaImage::from_raw(
        2,
        2,
        vec![
            255, 0, 0, 0, 0, 255, 0, 127, 0, 0, 255, 128, 255, 255, 255, 255,
        ],
    )
    .unwrap();
    let mut stream = Cursor::new(Vec::new());
    pixels.write_to(&mut stream, ImageFormat::Png).unwrap();
    let png = stream.into_inner();
    payload.extend(&png);
    let mut doc = json!({
        "asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"scene":0,"nodes":[{"mesh":0}],
        "buffers":[{"byteLength":payload.len()}],
        "bufferViews":[{"buffer":0,"byteLength":72},{"buffer":0,"byteOffset":72,"byteLength":48},
            {"buffer":0,"byteOffset":120,"byteLength":48},{"buffer":0,"byteOffset":168,"byteLength":png.len()}],
        "accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3","count":6,"min":[-1,-1,0],"max":[1,1,0]},
             {"bufferView":1,"componentType":5126,"type":"VEC2","count":6},{"bufferView":2,"componentType":5126,"type":"VEC2","count":6}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1,"TEXCOORD_1":2},"material":0}]}],
        "materials":[{"alphaMode":if opaque{"OPAQUE"}else{"BLEND"},"pbrMetallicRoughness":{
            "baseColorTexture":{"index":0,"texCoord":1},"baseColorFactor":[1,0.25,1,1]}}],
        "samplers":[{"magFilter":9728,"wrapS":33071,"wrapT":33071}],
        "textures":[{"source":0,"sampler":0}],"images":[{"bufferView":3,"mimeType":"image/png"}]
    });
    if let Some((factor, cutoff, alpha, backing)) = mask {
        let m = &mut doc["materials"][0];
        if opaque {
            m["alphaMode"] = json!("MASK");
        }
        m["pbrMetallicRoughness"]["baseColorFactor"][3] = json!(factor);
        if let Some(v) = cutoff {
            m["alphaCutoff"] = json!(v);
        }
        while payload.len() % 4 != 0 {
            payload.push(0);
        }
        doc["bufferViews"]
            .as_array_mut()
            .unwrap()
            .push(json!({"buffer":0,"byteOffset":payload.len(),"byteLength":24}));
        payload.extend([255, 255, 255, alpha].repeat(6));
        doc["buffers"][0]["byteLength"] = json!(payload.len());
        doc["accessors"].as_array_mut().unwrap().push(
            json!({"bufferView":4,"componentType":5121,"normalized":true,"type":"VEC4","count":6}),
        );
        doc["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(3);
        if backing {
            doc["scenes"][0]["nodes"] = json!([0, 1]);
            doc["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!({"mesh":1, "translation":[0,0,-0.1]}));
            doc["meshes"]
                .as_array_mut()
                .unwrap()
                .push(json!({"primitives":[{"attributes":{"POSITION":0},"material":1}]}));
            doc["materials"]
                .as_array_mut()
                .unwrap()
                .push(json!({"pbrMetallicRoughness":{"baseColorFactor":[1,0.2,0,1]}}));
        }
    }
    if transformed {
        doc["extensionsUsed"] = json!(["KHR_texture_transform"]);
        doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":0,"texCoord":0,
            "extensions":{"KHR_texture_transform":{"texCoord":1,"offset":[1,0],"scale":[-1,1]}}});
    }
    let mut manifest = serde_json::to_vec(&doc).unwrap();
    while manifest.len() % 4 != 0 {
        manifest.push(b' ');
    }
    while payload.len() % 4 != 0 {
        payload.push(0);
    }
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(((28 + manifest.len() + payload.len()) as u32).to_le_bytes());
    for (kind, chunk) in [(b"JSON", manifest), (b"BIN\0", payload)] {
        bytes.extend((chunk.len() as u32).to_le_bytes());
        bytes.extend(kind);
        bytes.extend(chunk);
    }
    std::fs::write(file.path(), bytes).unwrap();
    file
}

#[test]
fn lazy_coordinates_stay_bound_to_the_original_model_after_source_replacement() {
    let file = plane_file(true, true, None);
    let (scene, source) = studio_mesh::topology::load_for_inspection(file.path()).unwrap();
    let (_, full) = studio_mesh::topology::load_for_review(file.path()).unwrap();
    std::fs::write(file.path(), b"changed since rendering").unwrap();
    assert_eq!(source.channels().collect::<Vec<_>>(), [0, 1]);
    assert!(!source.skipped());
    assert_eq!(scene.triangle_count(), 2);
    // The material transform redirects the sample to UV1. The inspector
    // must still show the authored, degenerate UV0 separately.
    let first = source.inspect(0).unwrap();
    assert_eq!((first.stats.mapped, first.stats.collapsed), (2, 2));
    assert!(first.issues.is_some());
    let second = source.inspect(1).unwrap();
    assert_eq!((second.stats.mapped, second.stats.collapsed), (2, 0));
    assert!(second.issues.is_none());
    assert_ne!(first.atlas, second.atlas);
    assert_eq!(first.atlas, full.maps[0].1.atlas);
    assert_eq!(second.atlas, full.maps[1].1.atlas);
    assert!(source.inspect(2).is_none());
    assert!(source.inspect(u32::MAX).is_none());
}

fn view() -> RenderParams {
    RenderParams {
        width: 128,
        height: 128,
        show_grid: false,
        yaw_deg: 0.,
        pitch_deg: 0.,
        ..Default::default()
    }
}

#[test]
fn secondary_uv_orientation_tint_and_fallback() {
    let scene = plane(true, false);
    assert_eq!(scene.preview_maps(), (1, 1));
    let mut cpu = Previewer::cpu();
    let img = cpu.render(&scene, &view()).unwrap();
    let red = img.get_pixel(43, 43);
    let green = img.get_pixel(85, 43);
    let blue = img.get_pixel(43, 85);
    let white = img.get_pixel(85, 85);
    assert!(red[0] > 100 && red[1] == 0 && red[2] == 0);
    assert!(green[1] > 35 && green[0] == 0 && green[2] == 0);
    assert!(blue[2] > 100 && blue[0] == 0 && blue[1] == 0);
    assert_eq!([white[0], white[1], white[2]], [red[0], green[1], blue[2]]);
    assert!(white[1] < white[0]);
    let solid = cpu
        .render(
            &scene,
            &RenderParams {
                hide_maps: true,
                ..view()
            },
        )
        .unwrap();
    assert_eq!(solid.get_pixel(43, 43), white);
    assert_eq!(solid.get_pixel(85, 85), white);
    let flipped = cpu.render(&plane(true, true), &view()).unwrap();
    assert_eq!(flipped.get_pixel(43, 43), green);
    assert_eq!(flipped.get_pixel(85, 43), red);
    assert_eq!(plane(false, false).preview_maps(), (1, 1));
}

#[test]
fn mask_keeps_boundary_and_rejects_before_depth_write() {
    let mut cpu = Previewer::cpu();
    let p = view();
    for (factor, cutoff, vertex, expected) in [
        (1., None, 255, [false, false, true, true]),
        (0.5, None, 255, [false, false, false, true]),
        (1., Some(0.8), 128, [false; 4]),
        (0., Some(0.), 0, [true; 4]),
    ] {
        let scene = material_plane(true, false, Some((factor, cutoff, vertex, false)));
        assert_eq!(scene.preview_maps(), (1, 1));
        let img = cpu.render(&scene, &p).unwrap();
        let visible = [(43, 43), (85, 43), (43, 85), (85, 85)]
            .map(|(x, y)| img.get_pixel(x, y).0 != p.background);
        assert_eq!(
            visible, expected,
            "factor {factor} cutoff {cutoff:?} vertex {vertex}"
        );
    }
    let backing = material_plane(true, false, Some((1., None, 255, true)));
    let layered = cpu.render(&backing, &p).unwrap();
    let card = layered.get_pixel(43, 43);
    assert!(
        card[0] > card[1] && card[1] > 10 && card[2] == 0,
        "Hole hid backing card {card:?}"
    );
    assert_eq!(layered.get_pixel(85, 43), card);
    assert!(layered.get_pixel(43, 85)[2] > 100);
}

#[test]
fn transparency_preserves_backing_and_multiplies_texture_tint_and_vertex_alpha() {
    let mut cpu = Previewer::cpu();
    let p = view();
    let draw = |cpu: &mut Previewer, factor, vertex| {
        let scene = material_plane(false, false, Some((factor, None, vertex, true)));
        assert_eq!(scene.preview_blends(), 1);
        assert_eq!(scene.preview_cutouts(), 0);
        cpu.render(&scene, &p).unwrap()
    };
    let clear = draw(&mut cpu, 0., 255);
    let full = draw(&mut cpu, 1., 255);
    let half = draw(&mut cpu, 0.5, 255);
    let quarter = draw(&mut cpu, 0.5, 128);
    // The red quadrant is fully transparent. The blue quadrant is 50% blue over orange.
    assert_eq!(clear.get_pixel(43, 43), full.get_pixel(43, 43));
    let over = full.get_pixel(43, 85);
    assert!(over[0] > 50 && over[2] > 50 && over[0] < clear.get_pixel(43, 85)[0]);
    assert!(half.get_pixel(43, 85)[2] < over[2]);
    assert!(quarter.get_pixel(43, 85)[2] < half.get_pixel(43, 85)[2]);
    assert_eq!(quarter.get_pixel(85, 85)[3], 255);
    // No diagonal double blend on the two triangles of the white quadrant.
    for x in 74..87 {
        assert_eq!(half.get_pixel(x, x), half.get_pixel(x, x + 1));
    }
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn real_gpu_matches_cpu_when_orbiting_and_replacing_maps() {
    let mut gpu = Previewer::new(true);
    let mut cpu = Previewer::cpu();
    assert!(gpu.is_gpu(), "no GPU available");
    println!("Adapter {}", gpu.backend_name());
    let scenes = [
        plane(true, false),
        plane(true, true),
        plane(false, false),
        material_plane(true, false, Some((1., None, 255, true))),
        material_plane(true, true, Some((0.8, Some(0.3), 192, false))),
        material_plane(false, false, Some((0.8, None, 192, true))),
    ];
    for i in [0, 1, 2, 3, 4, 5, 0] {
        for (yaw, hidden) in [(0., false), (28., false), (28., true), (-35., false)] {
            let params = RenderParams {
                yaw_deg: yaw,
                hide_maps: hidden,
                ..view()
            };
            let a = cpu.render(&scenes[i], &params).unwrap();
            let b = gpu.render(&scenes[i], &params).unwrap();
            assert!(gpu.is_gpu(), "GPU path fell back during draw");
            let diff = a
                .pixels()
                .zip(b.pixels())
                .filter(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 3))
                .count();
            assert!(diff < 100, "{diff} mismatched pixels at {yaw}, surface {i}");
        }
    }
}
