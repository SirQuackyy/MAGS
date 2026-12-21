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
    sampled_plane(opaque, transformed, mask, None)
}

fn sampled_plane(
    opaque: bool,
    transformed: bool,
    mask: Option<(f32, Option<f32>, u8, bool)>,
    min_filter: Option<u32>,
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
    let pixels = if min_filter.is_some() {
        RgbaImage::from_fn(128, 128, |x, y| {
            if (x + y) % 2 == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        })
    } else {
        pixels
    };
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
    if let Some(min_filter) = min_filter {
        doc["samplers"][0]["minFilter"] = json!(min_filter);
    }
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

fn levels() -> Scene {
    let mut s = plane(true, true);
    // Keep the texture on the first mesh and introduce an untextured proxy.
    s.nodes[0].name = "Gate_LOD0".into();
    let mut node = s.nodes[0].clone();
    node.name = "Gate_lod1".into();
    s.nodes.push(node);
    s.order.push(1);
    let mut proxy = s.meshes[0].clone();
    proxy.node = 1;
    proxy.indices.truncate(3);
    proxy.triangle_material.truncate(1);
    s.meshes.push(proxy);
    s
}

#[test]
fn named_levels_require_complete_sibling_sets_and_keep_shared_parts() {
    use studio_mesh::render::NamedLevels;
    let mut s = levels();
    assert_eq!(NamedLevels::detect(&s).unwrap().triangles, [2, 1]);
    s.nodes[1].name = "Gate_LOD2".into();
    assert!(NamedLevels::detect(&s).is_none());
    s.nodes[1].name = "Gate_LOD0".into();
    assert!(NamedLevels::detect(&s).is_none());
    s.nodes[1].name = "Gate_LOD1".into();
    s.nodes[1].parent = Some(0);
    assert!(NamedLevels::detect(&s).is_none());
    s.nodes[1].parent = None;
    s.meshes[1].name = "Gate_LOD0".into();
    assert!(NamedLevels::detect(&s).is_none());
    s.meshes[1].name = "Gate_LOD1".into();
    let mut node = s.nodes[0].clone();
    node.name = "Always".into();
    s.nodes.push(node);
    s.order.push(2);
    let mut common = s.meshes[0].clone();
    common.node = 2;
    s.meshes.push(common);
    let detected = NamedLevels::detect(&s).unwrap();
    assert_eq!((detected.groups, detected.common), (1, 2));
    assert_eq!(detected.triangles, [4, 3]);
}

fn check_levels(mut renderer: Previewer) {
    let mut s = levels();
    let p = view();
    let all = renderer.render(&s, &p).unwrap();
    let full = renderer.render_level(&s, &p, Some(0)).unwrap();
    let proxy = renderer.render_level(&s, &p, Some(1)).unwrap();
    assert_eq!(full, renderer.render(&plane(true, true), &p).unwrap());
    assert_ne!(full, proxy);
    assert!(proxy.pixels().any(|x| x.0 != p.background));
    assert_eq!(all, renderer.render(&s, &p).unwrap());
    assert!(renderer.render_level(&s, &p, Some(2)).is_err());
    let wire = RenderParams {
        wireframe: true,
        ..p.clone()
    };
    assert_ne!(
        renderer.render_level(&s, &wire, Some(0)).unwrap(),
        renderer.render_level(&s, &wire, Some(1)).unwrap()
    );
    // A later map must keep its original stream offsets if the preceding mesh is hidden.
    s.nodes[0].name = "Gate_LOD1".into();
    s.nodes[1].name = "Gate_LOD0".into();
    assert_eq!(full, renderer.render_level(&s, &p, Some(1)).unwrap());
}

#[test]
fn named_level_filter_preserves_textures_wire_and_orbit() {
    check_levels(Previewer::cpu());
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn named_levels_on_the_real_adapter() {
    let gpu = Previewer::new(true);
    assert!(gpu.is_gpu());
    check_levels(gpu);
}

fn check_sampler_distances(mut renderer: Previewer) {
    let render = |renderer: &mut Previewer, filter, zoom| {
        let file = sampled_plane(true, false, None, Some(filter));
        let scene = load_scene(file.path()).unwrap();
        assert_eq!(scene.preview_maps(), (1, 1));
        let description = scene.preview_sampling();
        assert!(description.contains("Close nearest"));
        assert!(description.contains(if filter >= 9984 {
            "Mipmaps 1/1"
        } else {
            "Mipmaps 0/1"
        }));
        assert!(description.contains(if filter >= 9986 {
            "Blended levels 1"
        } else {
            "Blended levels 0"
        }));
        renderer
            .render(&scene, &RenderParams { zoom, ..view() })
            .unwrap()
    };
    // At high magnification all six samplers use the same authored point filter.
    // At a distance the mipmapped checker must converge to its linear-light mean.
    let near = render(&mut renderer, 9728, 2.4);
    let far = render(&mut renderer, 9728, 0.55);
    let linear = render(&mut renderer, 9729, 0.55);
    assert_ne!(linear, far);
    for f in [9728, 9729, 9984, 9985, 9986, 9987] {
        assert_eq!(render(&mut renderer, f, 2.4), near, "magnification {f}");
        if f < 9984 {
            continue;
        }
        let distant = render(&mut renderer, f, 0.55);
        for y in 55..73 {
            for x in 55..73 {
                let [r, g, b, a] = distant.get_pixel(x, y).0;
                assert!(
                    r > 60 && r.abs_diff(b) < 3 && g == 0 && a == 255,
                    "minification {f} {r} {g} {b} {a}"
                );
                let [pr, _, pb, _] = far.get_pixel(x, y).0;
                assert!(pr.abs_diff(pb) > 100);
            }
        }
    }
}

#[test]
fn authored_filters_distinguish_near_and_distant_views() {
    check_sampler_distances(Previewer::cpu());
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn authored_filters_on_real_adapter() {
    let gpu = Previewer::new(true);
    assert!(gpu.is_gpu());
    check_sampler_distances(gpu);
}
