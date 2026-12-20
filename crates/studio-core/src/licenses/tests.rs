use super::*;

fn text(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/licenses/texts").join(name)).unwrap()
}

fn w(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// A small but realistic project: lockfile, package cache, NuGet, sidecars, fonts, folders.
fn project(root: &Path) {
    w(
        root,
        "Packages/manifest.json",
        r#"{"dependencies":{"com.unity.inputsystem":"1.11.2","com.unity.test-framework":"1.4.5","com.unity.modules.audio":"1.0.0","com.cysharp.unitask":"https://github.com/Cysharp/UniTask.git?path=src/UniTask/Assets/Plugins/UniTask#2.5.10","com.example.gpltool":"https://github.com/example/gpltool.git#1.0.0"}}"#,
    );
    w(
        root,
        "Packages/packages-lock.json",
        r#"{"dependencies":{
            "com.unity.inputsystem":{"version":"1.11.2","depth":0,"source":"registry","dependencies":{"com.unity.modules.uielements":"1.0.0"},"url":"https://packages.unity.com"},
            "com.unity.test-framework":{"version":"1.4.5","depth":0,"source":"registry","dependencies":{}},
            "com.unity.modules.audio":{"version":"1.0.0","depth":0,"source":"builtin","dependencies":{}},
            "com.cysharp.unitask":{"version":"https://github.com/Cysharp/UniTask.git?path=src/UniTask/Assets/Plugins/UniTask#2.5.10","depth":0,"source":"git","dependencies":{},"hash":"abc"},
            "com.example.gpltool":{"version":"https://github.com/example/gpltool.git#1.0.0","depth":0,"source":"git","dependencies":{},"hash":"def"},
            "com.studio.agentbridge":{"version":"file:com.studio.agentbridge","depth":0,"source":"embedded","dependencies":{}}
        }}"#,
    );
    w(root, "Library/PackageCache/com.unity.inputsystem@1.11.2/LICENSE.md", &text("UnityCompanion.md"));
    w(root, "Library/PackageCache/com.unity.inputsystem@1.11.2/package.json", r#"{"name":"com.unity.inputsystem","version":"1.11.2"}"#);
    w(root, "Library/PackageCache/com.unity.inputsystem@1.11.2/Third Party Notices.md", "notices");
    w(root, "Library/PackageCache/com.cysharp.unitask@abc123/LICENSE", &text("MIT.txt"));
    w(root, "Library/PackageCache/com.cysharp.unitask@abc123/package.json", r#"{"name":"com.cysharp.unitask","version":"2.5.10","author":{"name":"Cysharp, Inc."}}"#);
    w(root, "Library/PackageCache/com.example.gpltool@def456/COPYING", &text("GPL-3.0.txt"));
    w(root, "Packages/com.studio.agentbridge/package.json", r#"{"name":"com.studio.agentbridge","version":"0.8.0","license":"MIT"}"#);
    // NuGetForUnity
    w(root, "Assets/packages.config", "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<packages>\n  <package id=\"Newtonsoft.Json\" version=\"13.0.3\" manuallyInstalled=\"true\" />\n</packages>\n");
    w(root, "Assets/Packages/Newtonsoft.Json.13.0.3/Newtonsoft.Json.nuspec", "<package><metadata><id>Newtonsoft.Json</id><authors>James Newton-King</authors><license type=\"expression\">MIT</license></metadata></package>");
    // asset library (CC0) + generated asset
    w(root, "Assets/_Project/Art/Rocks/rock_moss.glb", "glb");
    w(
        root,
        "Assets/_Project/Art/Rocks/rock_moss.license.json",
        r#"{"credit":{"name":"Rock Moss 01","source":"polyhaven","sourceId":"rock_moss_01","url":"https://polyhaven.com/a/rock_moss_01","authors":["Rico Cilliers"],"license":"CC0 1.0","licenseUrl":"https://creativecommons.org/publicdomain/zero/1.0/"},"files":[]}"#,
    );
    w(root, "Assets/_Project/UI/Icons/icon_sword.png", "png");
    w(root, "Assets/_Project/UI/Icons/icon_sword.provenance.json", r#"{"generator":"openai-images","model":"gpt-image-2.6-flare","prompt":"a sword icon"}"#);
    w(root, "Assets/_Project/Art/Renders/turntable.png", "png");
    w(root, "Assets/_Project/Art/Renders/turntable.provenance.json", r#"{"generator":"studio-mesh"}"#);
    // fonts
    w(root, "Assets/_Project/Fonts/OpenSans/OpenSans-Regular.ttf", "ttf");
    w(root, "Assets/_Project/Fonts/OpenSans/OFL.txt", &text("OFL-1.1.txt"));
    w(root, "Assets/_Project/Fonts/Mystery/Mystery.otf", "otf");
    // third-party folders
    w(root, "Assets/CoolAssetPack/Readme.txt", "Thanks for buying Cool Asset Pack on the Unity Asset Store!");
    w(root, "Assets/CoolAssetPack/Models/a.fbx", "fbx");
    w(root, "Assets/NcPack/License.txt", &text("CC-BY-NC-4.0.txt"));
    w(root, "Assets/Plugins/SomeVendor/Lib.cs", "class Lib {}");
    w(root, "Assets/Plugins/Android/lib.aar", "aar");
    w(root, "Assets/TextMesh Pro/Resources/x.asset", "x");
}

fn find<'a>(a: &'a Audit, name: &str) -> &'a Item {
    a.items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("{name} missing: {:#?}", a.items.iter().map(|i| &i.name).collect::<Vec<_>>()))
}

fn codes<'a>(a: &'a Audit, item: &str) -> Vec<&'a str> {
    a.issues.iter().filter(|i| i.item == item).map(|i| i.code.as_str()).collect()
}

#[test]
fn inventory_from_lockfile_cache_sidecars_fonts_and_folders() {
    let t = tempfile::tempdir().unwrap();
    project(t.path());
    let a = audit(t.path(), &LicenseSettings { include_studio_tools: false, ..Default::default() });

    assert!(!a.items.iter().any(|i| i.name.starts_with("com.unity.modules.")), "engine modules skipped");
    let input = find(&a, "com.unity.inputsystem");
    assert_eq!((input.kind, input.license, input.assumed, input.shipped), (ItemKind::UnityPackage, License::UnityCompanion, false, true));
    assert_eq!(input.license_source, "Library/PackageCache/com.unity.inputsystem@1.11.2/LICENSE.md");
    assert!(input.notes.iter().any(|n| n.contains("Third Party Notices")));
    let tf = find(&a, "com.unity.test-framework");
    assert!(tf.assumed && !tf.shipped && tf.license == License::UnityCompanion);
    let unitask = find(&a, "com.cysharp.unitask");
    assert_eq!((unitask.kind, unitask.license), (ItemKind::GitPackage, License::Mit));
    assert_eq!(unitask.authors, ["Cysharp, Inc."]);
    assert!(unitask.copyright.as_deref().unwrap().starts_with("Copyright (c) 2024"));
    assert!(unitask.url.as_deref().unwrap().contains("github.com/Cysharp/UniTask"));
    assert_eq!(find(&a, "com.example.gpltool").license, License::Gpl);
    let bridge = find(&a, "com.studio.agentbridge");
    assert!(bridge.kind == ItemKind::StudioTool && !bridge.shipped && bridge.license == License::Mit);
    let nj = find(&a, "Newtonsoft.Json");
    assert_eq!((nj.kind, nj.license), (ItemKind::NuGet, License::Mit));
    assert_eq!(nj.authors, ["James Newton-King"]);
    let rock = find(&a, "Rock Moss 01");
    assert_eq!((rock.kind, rock.license), (ItemKind::LibraryAsset, License::Cc0));
    assert_eq!(rock.path.as_deref(), Some("Assets/_Project/Art/Rocks/rock_moss.glb"));
    let icon = find(&a, "icon_sword.png");
    assert_eq!((icon.kind, icon.license), (ItemKind::GeneratedAsset, License::ProviderTerms));
    assert_eq!(icon.url.as_deref(), Some(OPENAI_TERMS));
    assert!(!a.items.iter().any(|i| i.name == "turntable.png"), "the studio's own renders are not third-party");
    let os = find(&a, "OpenSans-Regular.ttf");
    assert_eq!(os.license, License::Ofl);
    assert_eq!(find(&a, "Mystery.otf").license, License::Unknown);
    assert_eq!(find(&a, "CoolAssetPack").license, License::AssetStoreEula);
    assert_eq!(find(&a, "NcPack").license, License::CcByNc);
    assert_eq!(find(&a, "SomeVendor").license, License::Unknown);
    assert!(!a.items.iter().any(|i| i.name == "Android"), "platform plugin folders are not vendors");
    assert_eq!(find(&a, "TextMesh Pro essentials").license, License::UnityCompanion);

    // issues
    assert!(codes(&a, "com.example.gpltool").contains(&"copyleft"));
    assert!(a.issues.iter().any(|i| i.item == "NcPack" && i.code == "non-commercial" && i.severity == Severity::Error));
    assert!(codes(&a, "SomeVendor").contains(&"unknown-license") && codes(&a, "SomeVendor").contains(&"missing-license-file"));
    assert!(codes(&a, "Mystery.otf").contains(&"missing-license-file"));
    assert!(codes(&a, "com.cysharp.unitask").contains(&"attribution"));
    assert!(codes(&a, "OpenSans-Regular.ttf").contains(&"attribution"));
    assert!(codes(&a, "icon_sword.png").contains(&"provider-terms"));
    assert!(codes(&a, "com.unity.test-framework").is_empty(), "editor-only, assumed license: nothing to do");
    assert!(codes(&a, "Rock Moss 01").is_empty(), "CC0 needs nothing");
    let (e, w, _) = a.counts();
    assert_eq!(e, 1);
    assert!(w >= 4);
    // errors sort first
    assert_eq!(a.issues[0].severity, Severity::Error);

    // non-commercial projects may use NC assets
    let free = audit(t.path(), &LicenseSettings { commercial: false, include_studio_tools: false, ..Default::default() });
    assert!(!free.issues.iter().any(|i| i.code == "non-commercial"));
}

#[test]
fn declarations_and_ignores() {
    let t = tempfile::tempdir().unwrap();
    project(t.path());
    let s = LicenseSettings {
        include_studio_tools: false,
        declared: vec![
            Declared { name: "SomeVendor SDK".into(), path: "Assets/Plugins/SomeVendor/".into(), license: "MIT".into(), url: "https://vendor.example/sdk".into(), author: "Vendor Ltd".into(), notes: "bought 2026".into() },
            Declared { name: "Menu music (commissioned)".into(), path: String::new(), license: "CC-BY-4.0".into(), url: String::new(), author: "A. Composer".into(), notes: String::new() },
        ],
        ignore: vec!["Assets/NcPack".into()],
        ..Default::default()
    };
    let a = audit(t.path(), &s);
    let sv = find(&a, "SomeVendor");
    assert_eq!(sv.license, License::Mit);
    assert_eq!(sv.authors, ["Vendor Ltd"]);
    assert!(!codes(&a, "SomeVendor").contains(&"unknown-license") && !codes(&a, "SomeVendor").contains(&"missing-license-file"));
    let music = find(&a, "Menu music (commissioned)");
    assert_eq!((music.kind, music.license), (ItemKind::Declared, License::CcBy));
    assert!(!a.items.iter().any(|i| i.name == "NcPack"), "ignored");
    assert!(!a.issues.iter().any(|i| i.severity == Severity::Error));
}

#[test]
fn credits_markdown_json_and_licenses_md() {
    let t = tempfile::tempdir().unwrap();
    project(t.path());
    let a = audit(t.path(), &LicenseSettings { include_studio_tools: false, ..Default::default() });
    let secs = credit_sections(&a, true);
    let heads: Vec<&str> = secs.iter().map(|s| s.heading.as_str()).collect();
    assert_eq!(heads, ["Third-party software", "Art & audio", "Fonts", "Generated content"]);
    let soft: Vec<&str> = secs[0].entries.iter().map(|e| e.name.as_str()).collect();
    assert!(soft.contains(&"com.cysharp.unitask") && soft.contains(&"Newtonsoft.Json") && soft.contains(&"com.example.gpltool"));
    assert!(!soft.contains(&"com.unity.inputsystem"), "Unity Companion packages need no credit");
    assert!(!soft.contains(&"com.studio.agentbridge"), "not shipped");
    let art: Vec<&str> = secs[1].entries.iter().map(|e| e.name.as_str()).collect();
    assert!(art.contains(&"Rock Moss 01") && art.contains(&"CoolAssetPack") && art.contains(&"NcPack"));
    assert!(!art.contains(&"SomeVendor"), "unknown licenses are not credited until declared");
    assert_eq!(secs[2].entries[0].notes, "Licensed under the SIL Open Font License 1.1");
    assert_eq!(secs[3].entries[0].url, OPENAI_TERMS);
    let no_cc0 = credit_sections(&a, false);
    assert!(!no_cc0[1].entries.iter().any(|e| e.name == "Rock Moss 01"));

    let js = credits_json("Sky Rider", &secs);
    assert_eq!(js["title"], "Sky Rider");
    assert!(js["sections"][0]["entries"][0]["license"].as_str().is_some());

    let md = render_licenses_md(&a, "2026-12-11");
    assert!(md.contains("## Needs attention") && md.contains("**error** — NcPack"));
    assert!(md.contains("## Unity package (") && md.contains("| com.unity.test-framework | 1.4.5 | Unity Companion License (assumed) | no |"), "{md}");
    assert!(md.contains("[Rock Moss 01](https://polyhaven.com/a/rock_moss_01)"));

    let written = write_outputs(t.path(), &a, "Sky Rider", true, "2026-12-11").unwrap();
    assert_eq!(written, [LICENSES_MD, CREDITS_MD, CREDITS_JSON]);
    let json: Value = serde_json::from_str(&std::fs::read_to_string(t.path().join(CREDITS_JSON)).unwrap()).unwrap();
    assert_eq!(json["sections"].as_array().unwrap().len(), 4);
}

#[test]
fn credits_md_merge_keeps_hand_written_text() {
    let lib_line = "- Rock Moss 01 — Polyhaven `rock_moss_01` <https://polyhaven.com/a/rock_moss_01> by Rico Cilliers — CC0 1.0 (https://creativecommons.org/publicdomain/zero/1.0/) — idea idea-1, staged as _Staging/idea-1/models/rock.glb (2026-12-10)";
    let existing = format!("# Credits\n\nThird-party assets used in this project.\n\n{lib_line}\n\nSpecial thanks to my cat.\n");
    let secs = vec![CreditSection { heading: "Art & audio".into(), entries: vec![CreditEntry { name: "Rock Moss 01".into(), author: "Rico Cilliers".into(), license: "CC0-1.0".into(), url: "https://polyhaven.com/a/rock_moss_01".into(), notes: String::new() }] }];
    let once = merge_credits_md(Some(&existing), &secs);
    assert!(once.starts_with("# Credits\n\nThird-party assets used in this project."));
    assert!(once.contains("Special thanks to my cat."));
    assert!(!once.contains(" — idea idea-1"), "asset-library lines are folded into the generated block");
    assert!(once.contains(CREDITS_START) && once.contains("- **Rock Moss 01** — Rico Cilliers — CC0-1.0"));
    // re-running replaces only the block; text after the block survives
    let with_after = once.replace(CREDITS_END, &format!("{CREDITS_END}\n\nMusic by a friend."));
    let twice = merge_credits_md(Some(&with_after), &secs);
    assert_eq!(twice.matches(CREDITS_START).count(), 1);
    assert!(twice.contains("Music by a friend.") && twice.contains("Special thanks to my cat."));
    assert_eq!(merge_credits_md(Some(&twice), &secs), twice, "idempotent");
    let fresh = merge_credits_md(None, &[]);
    assert!(fresh.starts_with("# Credits") && fresh.contains("No third-party items need credit yet"));
}

#[test]
fn settings_roundtrip() {
    let t = tempfile::tempdir().unwrap();
    assert_eq!(LicenseSettings::load(t.path()), LicenseSettings::default());
    let s = LicenseSettings { commercial: false, declared: vec![Declared { name: "X".into(), path: "Assets/X".into(), license: "MIT".into(), url: String::new(), author: String::new(), notes: String::new() }], ..Default::default() };
    s.save(t.path()).unwrap();
    assert_eq!(LicenseSettings::load(t.path()), s);
    let bad = LicenseSettings { declared: vec![Declared { name: "Y".into(), path: "../x".into(), license: "MIT".into(), url: String::new(), author: String::new(), notes: String::new() }], ..Default::default() };
    assert!(bad.save(t.path()).is_err());
}

#[test]
fn studio_tools_are_listed_but_not_shipped() {
    let mut caps = ProjectCapabilities::default();
    caps.set_enabled("meshoptimizer", true);
    let items = studio_tool_items(&caps);
    assert!(!items.is_empty());
    assert!(items.iter().all(|i| !i.shipped && i.kind == ItemKind::StudioTool));
    assert!(items.iter().all(|i| issues_for(i, true).is_empty()));
}

#[test]
fn merge_gate_flags_new_problem_items_only() {
    use crate::worktree::git;
    let repo = crate::worktree::tests::init_repo();
    let r = repo.path();
    w(r, "Packages/manifest.json", r#"{"dependencies":{"com.unity.inputsystem":"1.11.2"}}"#);
    crate::worktree::commit_all(r, "base packages").unwrap();
    let base = git(r, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();
    // script-only change: nothing to check
    w(r, "Assets/_Project/Scripts/B.cs", "class B {}");
    crate::worktree::commit_all(r, "script").unwrap();
    assert_eq!(gate_check(r, &base).unwrap(), GateResult::default());
    // a GPL git package + an unlicensed font + an MIT package
    w(r, "Packages/manifest.json", r#"{"dependencies":{"com.unity.inputsystem":"1.11.2","com.example.gpltool":"https://github.com/example/gpltool.git#1.0.0","com.cysharp.unitask":"https://github.com/Cysharp/UniTask.git#2.5.10"}}"#);
    w(r, "Library/PackageCache/com.example.gpltool@def456/COPYING", &text("GPL-3.0.txt"));
    w(r, "Library/PackageCache/com.cysharp.unitask@abc/LICENSE", &text("MIT.txt"));
    w(r, "Assets/_Project/Fonts/Mystery/Mystery.otf", "otf");
    crate::worktree::commit_all(r, "deps").unwrap();
    let g = gate_check(r, &base).unwrap();
    assert!(g.added.iter().any(|a| a.starts_with("com.example.gpltool")) && g.added.iter().any(|a| a.starts_with("Mystery.otf")) && g.added.iter().any(|a| a.starts_with("com.cysharp.unitask")), "{g:?}");
    assert!(!g.added.iter().any(|a| a.starts_with("com.unity.inputsystem")), "existing package is not new");
    let codes: Vec<(&str, &str)> = g.problems.iter().map(|p| (p.item.as_str(), p.code.as_str())).collect();
    assert!(codes.contains(&("com.example.gpltool", "copyleft")) && codes.contains(&("Mystery.otf", "missing-license-file")), "{codes:?}");
    assert!(!codes.iter().any(|(i, _)| *i == "com.cysharp.unitask"), "MIT only needs attribution (info)");
    assert!(g.summary().contains("need attention"));
}

#[test]
fn installed_studio_kits_are_credited_as_apache_software() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    assert!(audit(root, &LicenseSettings::default()).items.iter().all(|i| i.kind != ItemKind::StudioKit), "no kits installed → no entry");
    w(root, "Assets/_Project/Scripts/Starter/Core/SaveSystem.cs", "class S {}");
    w(root, "Assets/_Project/Scripts/Starter/Feel/CameraShake.cs", "class C {}");
    let a = audit(root, &LicenseSettings::default());
    let kit = a.items.iter().find(|i| i.kind == ItemKind::StudioKit).expect("kit entry");
    assert_eq!(kit.license, License::Apache2);
    assert!(kit.shipped && kit.notes[0].contains("Core, Feel"), "{kit:?}");
    let sections = credit_sections(&a, false);
    let software = sections.iter().find(|s| s.heading == "Third-party software").expect("software section");
    assert!(software.entries.iter().any(|e| e.name == "MAGS starter kits" && e.license == "Apache-2.0"));
}

#[test]
fn credits_review_is_read_only_and_rejects_intervening_changes() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    project(root);
    let settings = LicenseSettings { include_studio_tools: false, ..Default::default() };
    let scan = audit(root, &settings);
    let old = "# Credits\n\nSpecial thanks to the playtesters.\n";
    w(root, CREDITS_MD, old);
    let review = CreditReview::read(root, &scan, "Pier", true, "2026-12-19").unwrap();
    assert_eq!(review.files()[1].current.as_deref(), Some(old));
    assert!(review.files()[1].proposed.contains("Special thanks to the playtesters."));
    assert!(review.files()[1].proposed.contains(CREDITS_START));
    assert!(!root.join(LICENSES_MD).exists() && !root.join(CREDITS_JSON).exists());

    w(root, CREDITS_MD, "# Credits\n\nAnother person is editing.\n");
    assert!(review.apply(root).unwrap_err().to_string().contains("Docs/CREDITS.md changed"));
    assert!(!root.join(LICENSES_MD).exists() && !root.join(CREDITS_JSON).exists());

    w(root, CREDITS_MD, old);
    assert_eq!(review.apply(root).unwrap(), [LICENSES_MD, CREDITS_MD, CREDITS_JSON]);
    for file in review.files() {
        assert_eq!(std::fs::read(root.join(file.path)).unwrap(), file.proposed.as_bytes());
    }
    let up_to_date = CreditReview::read(root, &scan, "Pier", true, "2026-12-19").unwrap();
    assert!(up_to_date.apply(root).unwrap().is_empty());
}
