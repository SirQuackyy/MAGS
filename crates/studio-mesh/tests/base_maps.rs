//! No imported sample or Unity installation is required.
use image::{ImageFormat, RgbaImage};
use serde_json::json;
use std::io::Cursor;
use studio_mesh::{
    scene::{load_scene, Scene},
    Previewer, RenderParams,
};

fn plane(opaque: bool, transformed: bool) -> Scene {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("card.glb");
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
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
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
    std::fs::write(&path, bytes).unwrap();
    load_scene(&path).unwrap()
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
    assert_eq!(plane(false, false).preview_maps(), (0, 1));
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn real_gpu_matches_cpu_when_orbiting_and_replacing_maps() {
    let mut gpu = Previewer::new(true);
    let mut cpu = Previewer::cpu();
    assert!(gpu.is_gpu(), "no GPU available");
    println!("Adapter {}", gpu.backend_name());
    let scenes = [plane(true, false), plane(true, true), plane(false, false)];
    for i in [0, 1, 2, 0] {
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
            assert!(diff < 100, "{diff} mismatched pixels at {yaw}");
        }
    }
}
