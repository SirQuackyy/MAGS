use super::*;
use std::fs;

struct Lab {
    _dir: tempfile::TempDir,
    item: Item,
    rows: Vec<ImportChange>,
}

fn lab(uri: &str) -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let item = Item {
        root: root.clone(),
        rel: "Staged/arch.gltf".into(),
        source: "Review",
        review: None,
        expected_sha: None,
    };
    let manifest = serde_json::json!({
        "asset":{"version":"2.0"},
        "scene":0, "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":36,"uri":uri}],
        "bufferViews":[{"buffer":0,"byteLength":36,"target":34962}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[2,1,0]}]
    }).to_string();
    let make = |folder: &str, name: &str, bytes: &[u8]| {
        let path = root.join(folder).join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        IncludedFile {
            name: name.into(),
            bytes: bytes.len() as u64,
            sha256: studio_core::review::sha256_file(&path).unwrap(),
        }
    };
    let vertices = |x: f32| {
        [0., 0., 0., x, 0., 0., 0., 1., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<u8>>()
    };
    let row = |name: &str, old: &[u8], new: &[u8]| ImportChange {
        destination: format!("Assets/{name}"),
        current: Some(make("Assets", name, old)),
        proposed: make("Staged", name, new),
    };
    let rows = vec![
        row("arch.gltf", manifest.as_bytes(), manifest.as_bytes()),
        row("arch data.bin", &vertices(1.), &vertices(2.)),
    ];
    Lab {
        _dir: dir,
        item,
        rows,
    }
}

impl Lab {
    fn media(&self) -> Media {
        Media::prepare(&self.item, &self.rows[0], &self.rows, &Default::default(), &|| true)
    }
}

#[test]
fn same_document_with_different_buffers_previews_both_measured_shapes() {
    let l = lab("arch%20data.bin");
    assert_eq!(l.rows[0].current.as_ref(), Some(&l.rows[0].proposed));
    let media = l.media();
    assert!(media.warning.is_none());
    assert!(media.note.as_ref().unwrap().contains("1 → 1 linked"));
    let pair = media.pair.as_ref().unwrap();
    assert!(pair.linked_only);
    assert!(media.note.as_ref().unwrap().contains("0 unchanged · 1 changed · 0 Current only · 0 Proposed only"));
    assert_eq!(media.link_label("arch data.bin"), Some("Linked by both · content changed"));
    assert_eq!(media.link_label("unreviewed.png"), None);
    let path = pair.path(false).to_owned();
    fs::write(l.item.root.join("Staged/arch data.bin"), vec![0; 36]).unwrap();
    fs::remove_file(l.item.root.join("Assets/arch data.bin")).unwrap();
    for (old, width) in [(true, 1.), (false, 2.)] {
        let scene = studio_mesh::load_scene(pair.path(old)).unwrap();
        assert_eq!(scene.meshes[0].positions[1], [width, 0., 0.]);
    }
    assert!(l.media().proposed().is_none());
    drop(media);
    assert!(!path.exists());
}

#[test]
fn identical_linked_bytes_keep_the_shared_label_without_a_comparison() {
    let mut l = lab("arch%20data.bin");
    fs::copy(
        l.item.root.join("Assets/arch data.bin"),
        l.item.root.join("Staged/arch data.bin"),
    ).unwrap();
    l.rows[1].proposed = l.rows[1].current.clone().unwrap();
    let media = l.media();
    assert!(media.pair.is_none());
    assert_eq!(media.link_label("arch data.bin"), Some("Linked by both · same content"));
}

#[test]
fn missing_destination_shows_only_verified_proposed_and_never_borrows_its_buffer() {
    let mut l = lab("arch%20data.bin");
    l.rows[1].current = None;
    let media = l.media();
    assert!(media.pair.is_none() && media.warning.is_some());
    assert_eq!(media.link_label("arch data.bin"), Some("Linked by Proposed · Current unverified"));
    let scene = studio_mesh::load_scene(media.proposed().unwrap()).unwrap();
    assert_eq!(scene.meshes[0].positions[1][0], 2.);
    l.rows[0].current = None;
    let new = l.media();
    assert!(new.proposed().is_some() && new.warning.is_none() && new.pair.is_none());
    assert_eq!(new.link_label("arch data.bin"), Some("Linked by Proposed"));
}

#[test]
fn incomplete_duplicate_moved_or_untrusted_manifests_have_no_preview() {
    for uri in [
        "../arch%20data.bin",
        "https://example.invalid/arch.bin",
        "other/arch%20data.bin",
        "arch.gltf",
    ] {
        let l = lab(uri);
        assert!(l.media().proposed().is_none(), "{uri}");
    }
    let mut l = lab("arch%20data.bin");
    let row = l.rows.pop().unwrap();
    assert!(l.media().proposed().is_none());
    l.rows.extend([row.clone(), row]);
    assert!(l.media().proposed().is_none());
    l.rows.pop();
    l.rows[1].destination = "Assets/other/arch data.bin".into();
    assert!(l.media().proposed().is_none());
}

#[test]
fn reject_over_budget_pointer_and_cancellation_without_opening_the_other_side() {
    let mut l = lab("arch%20data.bin");
    assert!(prepare(&l.item, &l.rows[0], &l.rows, &Default::default(), &|| false).is_err());
    l.rows[1].proposed.bytes = LIMIT;
    assert!(l.media().proposed().is_none());
    let file = l.item.root.join("Staged/arch data.bin");
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 36\n",
        "f".repeat(64)
    );
    fs::write(&file, &pointer).unwrap();
    l.rows[1].proposed.bytes = pointer.len() as u64;
    l.rows[1].proposed.sha256 = studio_core::review::sha256_file(&file).unwrap();
    assert!(l.media().proposed().is_none());
}

#[cfg(unix)]
#[test]
fn symlink_to_matching_bytes_cannot_replace_a_manifest_entry() {
    let l = lab("arch%20data.bin");
    let file = l.item.root.join("Staged/arch data.bin");
    let alt = l.item.root.join("alt.bin");
    fs::rename(&file, &alt).unwrap();
    std::os::unix::fs::symlink(&alt, &file).unwrap();
    assert!(l.media().proposed().is_none());
}


#[test]
fn renamed_current_resource_uses_only_the_verified_current_copy() {
    let mut l = lab("arch%20data.bin");
    let old_name = "old mesh.bin";
    let current_model = l.item.root.join("Assets/arch.gltf");
    let old_mesh = l.item.root.join("Assets").join(old_name);
    let renamed = fs::read_to_string(&current_model).unwrap()
        .replace("arch%20data.bin", "old%20mesh.bin");
    fs::write(&current_model, &renamed).unwrap();
    fs::rename(l.item.root.join("Assets/arch data.bin"), &old_mesh).unwrap();
    let current = l.rows[0].current.as_mut().unwrap();
    current.bytes = renamed.len() as u64;
    current.sha256 = studio_core::review::sha256_file(&current_model).unwrap();
    let mut original = l.rows[1].current.take().unwrap();
    original.name = old_name.into();
    let old_links = BTreeMap::from([(old_name.into(), original)]);
    let compare = || Media::prepare(&l.item, &l.rows[0], &l.rows, &old_links, &|| true);
    let preview = compare();
    let pair = preview.pair.as_ref().unwrap();
    for (current, width) in [(true, 1.), (false, 2.)] {
        let model = studio_mesh::load_scene(pair.path(current)).unwrap();
        assert_eq!(model.meshes[0].positions[1][0], width);
    }
    assert_eq!(preview.link_label(old_name), Some("Linked by Current"));
    assert_eq!(preview.link_label("arch data.bin"), Some("Linked by Proposed"));
    fs::write(&old_mesh, [0; 36]).unwrap();
    assert!(compare().pair.is_none());
}
