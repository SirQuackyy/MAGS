//! Only fixture files and in-memory database state. Handoff checks return a
//! path to the test without calling the system file manager or clipboard.
use super::*;
use std::{cell::Cell, fs};

fn fixture(name: &str, bytes: &[u8]) -> (tempfile::TempDir, Item) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let rel = PathBuf::from(name);
    let file = root.join(&rel);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, bytes).unwrap();
    (
        folder,
        Item {
            root,
            rel,
            review: None,
            expected_sha: None,
            source: "Project",
        },
    )
}

#[test]
fn json_snapshots_use_the_bounded_report_and_never_fall_through_to_raw_text() {
    let (_tmp, item) = fixture("Assets/report.JSON", b"{}");
    for (bytes, valid) in [
        (br#"{"items":[1,2,3]}"#.as_slice(), true),
        (br#"{"arguments":"private","items":1,"items":2}"#, false),
        (br#"{"arguments":"private""#, false),
        (&vec![b' '; 65537], false),
    ] {
        let path = item.file().unwrap();
        fs::write(&path, bytes).unwrap();
        let Selection::Loaded(data) = inspect_selection(&item, || true).unwrap() else {
            panic!()
        };
        assert_eq!(data.json_report.is_some(), valid);
        assert_eq!(data.text.is_none(), valid);
        if let Some(text) = &data.text {
            assert!(text.starts_with("Read-only JSON report unavailable"));
            assert!(!text.contains("private"));
        }
        assert_eq!(verify(&item, &path, data.bytes, &data.sha, || true).unwrap(), path);
        let mut b = Browser::default();
        b.loaded = Some(data);
        assert!(!b.show_file_report());
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn a_proprietary_file_has_an_exact_digest_and_same_size_replacements_block_handoff() {
    let (_tmp, item) = fixture("Assets/Market.BLEND", b"BLENDER-v300");
    let Selection::Loaded(data) = inspect_selection(&item, || true).unwrap() else {
        panic!()
    };
    assert_eq!(item.format(), "3D source  ·  BLEND");
    assert!(!item.can_render(AssetKind::Model));
    assert!(item.reason().contains("GLB"));
    assert_eq!(data.bytes, 12);
    assert_eq!(
        data.sha,
        "884af5a2cf423319f9cf03651b8d1850b220f04f43213390791e48017350d02d"
    );
    assert!(data.photo.is_none() && data.text.is_none() && data.comparison.is_none());
    let check = || verify(&item, &data.path, data.bytes, &data.sha, || true);
    assert_eq!(check().unwrap(), data.path);
    fs::write(&data.path, b"BLENDER-v301").unwrap();
    assert!(check().is_err());
    let mut b = Browser::default();
    b.loaded = Some(data);
    assert!(b.show_file_report());
    b.loading = true;
    assert!(!b.show_file_report());
}

#[test]
fn large_source_is_stat_only_and_never_masquerades_as_loaded() {
    let (_tmp, item) = fixture("Assets/large.psb", b"");
    let size = LIMIT_MIB * MIB + 1;
    File::options()
        .write(true)
        .open(item.file().unwrap())
        .unwrap()
        .set_len(size)
        .unwrap();
    let checks = Cell::new(0);
    let selected = inspect_selection(&item, || {
        checks.set(checks.get() + 1);
        checks.get() == 1
    })
    .unwrap();
    let Selection::Oversized(length) = selected else {
        panic!()
    };
    assert_eq!(length, size);
    assert_eq!(checks.get(), 1);
    let mut b = Browser::default();
    b.report.oversized = Some(length);
    assert!(b.show_file_report() && b.loaded.is_none());
    assert!(read(&item, || true, LIMIT_MIB, false).is_err());
}

#[test]
fn unsupported_files_do_not_retain_bodies_or_bypass_cancellation_and_lfs_checks() {
    let (_tmp, mut item) = fixture("Assets/level.opaque", &[42u8; 70000]);
    assert_eq!(item.format(), "File  ·  OPAQUE");
    let data = read(&item, || true, 1, true).unwrap();
    assert!(data.input.is_empty());
    assert_eq!(data.bytes, 70000);
    let checks = Cell::new(0);
    assert!(verify(&item, &data.path, data.bytes, &data.sha, || {
        checks.set(checks.get() + 1);
        checks.get() < 3
    })
    .is_err());
    fs::write(
        &data.path,
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 70000\n",
            data.sha
        ),
    )
    .unwrap();
    assert!(inspect_selection(&item, || true).is_err());
    item.rel = "../private.blend".into();
    assert!(inspect_selection(&item, || true).is_err());
    item.rel = "Assets".into();
    assert!(inspect_selection(&item, || true).is_err());
}

#[cfg(unix)]
#[test]
fn leaf_and_parent_symlink_replacements_fail_even_with_identical_bytes() {
    use std::os::unix::fs::symlink;
    let (_a, item) = fixture("Assets/panel.psd", b"art");
    let (_b, outside) = fixture("foreign/panel.psd", b"art");
    let data = inspect(&item).unwrap();
    let check = || verify(&item, &data.path, data.bytes, &data.sha, || true);
    fs::remove_file(&data.path).unwrap();
    symlink(outside.file().unwrap(), &data.path).unwrap();
    assert!(check().is_err() && inspect_selection(&item, || true).is_err());
    fs::remove_file(&data.path).unwrap();
    fs::remove_dir(item.root.join("Assets")).unwrap();
    symlink(outside.root.join("foreign"), item.root.join("Assets")).unwrap();
    assert!(check().is_err() && inspect_selection(&item, || true).is_err());
}

#[test]
fn only_verified_included_art_can_be_inspected_from_a_source_report() {
    use studio_core::{db::Db, review::sha256_file};
    let (_tmp, mut item) = fixture("_Staging/pier/models/boat.blend", b"source");
    let render = item.file().unwrap().with_file_name("boat_reference.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
        .save(&render)
        .unwrap();
    let db = Db::open_in_memory().unwrap();
    let id = db
        .insert_review_item(
            "pier",
            Some("boat"),
            AssetKind::Model,
            Role::Modeling3d,
            &item.root,
            item.rel.to_str().unwrap(),
            &json!({}),
            true,
            "",
            &[item.root.join("missing.png")],
            &sha256_file(&item.file().unwrap()).unwrap(),
        )
        .unwrap();
    item.review = db.review_item(id).unwrap().map(Box::new);
    item.source = "Review";
    let data = inspect(&item).unwrap();
    assert!(data.comparison.is_some() && !item.can_render(AssetKind::Model));
    let image = included_image(&item, &data).unwrap();
    assert_eq!(image.file().unwrap(), render);
    assert!(image.decision_target().is_none() && inspect(&image).unwrap().photo.is_some());
    fs::write(render, b"new").unwrap();
    assert!(inspect(&image).is_err() && inspect(&item).is_err());
    assert_eq!(
        db.review_item(id).unwrap().unwrap().status,
        ReviewStatus::Pending
    );
}

#[test]
fn queued_actions_do_not_survive_reselecting_the_same_file() {
    let mut report = State::default();
    let owner = Arc::downgrade(&report.owner);
    assert!(report.owns(&owner));
    report = State::default();
    assert!(!report.owns(&owner) && owner.upgrade().is_none());
}

#[test]
fn level_map_uses_the_verified_snapshot_beyond_the_generic_json_budget() {
    use studio_core::levelgen::{generate, GenParams, LevelKind};

    let layout = generate(&GenParams::new(LevelKind::Bsp, 48, 32, 1)).unwrap();
    let mut bytes = vec![b' '; 65536];
    bytes.extend_from_slice(&serde_json::to_vec(&layout).unwrap());
    let (_tmp, mut item) = fixture("Design/Outputs/reviewed.LEVEL.JSON", &bytes);
    item.expected_sha = Some(studio_core::review::forge::digest(&bytes));

    let data = inspect_active(&item, || true).unwrap();
    let level = data.level.as_ref().unwrap();
    assert_eq!(level.map.dimensions(), (48, 32));
    assert_eq!(level.seed, layout.used_seed);
    assert_eq!(level.map.route_steps(), Some(107));
    assert!(!level.show_route);
    assert!(data.json_report.is_none());
    let browser = Browser { loaded: Some(data), ..Default::default() };
    assert!(!browser.show_file_report());

    let path = item.file().unwrap();
    bytes[0] = b'\n';
    fs::write(&path, &bytes).unwrap();
    let error = inspect_active(&item, || true).err().unwrap();
    assert!(error.to_string().contains("Recorded capture file changed"));

    item.expected_sha = None;
    fs::write(&path, br#"{"version":1,"grid":["SG"]}"#).unwrap();
    let data = inspect_active(&item, || true).unwrap();
    assert!(data.level.is_none());
    assert!(data.text.unwrap().contains("Saved level could not be read"));

    let over = vec![b' '; crate::app::levelgen::SAVED_LEVEL_PREVIEW_LIMIT as usize + 1];
    fs::write(&path, over).unwrap();
    let data = inspect_active(&item, || true).unwrap();
    assert!(data.level.is_none());
    assert!(data.text.unwrap().contains("1 MiB preview limit"));
}

#[test]
fn blender_preview_opens_a_verified_copy_with_automatic_scripts_disabled() -> Result<()> {
    let (_fixture, item) = fixture("Assets/Lantern.blend", b"BLENDER-v301");
    let original = item.file()?;
    let source = read(&item, || true, LIMIT_MIB, false)?;
    let review = blender::ReviewCopy::prepare(&item, &original, source.bytes, &source.sha, || true)?;
    let command = review.command(Path::new("/example/Blender"));
    let mut args = command.as_std().get_args();
    assert_eq!(args.next(), Some(std::ffi::OsStr::new("--factory-startup")));
    assert_eq!(args.next(), Some(std::ffi::OsStr::new("--disable-autoexec")));
    let copy = PathBuf::from(args.next().unwrap());
    assert!(args.next().is_none());
    assert_ne!(copy, original);
    let directory = copy.parent().unwrap();
    let env: std::collections::BTreeMap<_, _> = command.as_std().get_envs().collect();
    for variable in ["TMPDIR", "TMP", "TEMP"] {
        assert_eq!(env[std::ffi::OsStr::new(variable)], Some(directory.as_os_str()));
    }
    let recovery = directory.join("quit.blend");
    fs::write(&recovery, b"review recovery fixture")?;
    assert_eq!(fs::read(&copy)?, b"BLENDER-v301");
    fs::write(&original, b"BLENDER-v300")?;
    assert!(blender::ReviewCopy::prepare(&item, &original, source.bytes, &source.sha, || true).is_err());
    assert_eq!(fs::read(&copy)?, b"BLENDER-v301");
    drop(review);
    assert!(!copy.exists());
    assert!(!recovery.exists());
    Ok(())
}
