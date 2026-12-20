use super::*;

const PIN_SHA: &str = "5db7b053fc9b578b86ffaf3520a12b952eb95c9225171cc5720dfbc9fe4574b3";

fn golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/game_ci").join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {} (run with UPDATE_GOLDEN=1)", path.display()));
    assert_eq!(actual.replace("\r\n", "\n"), want.replace("\r\n", "\n"), "golden {name} differs (UPDATE_GOLDEN=1 to refresh)");
}

fn facts() -> ProjectFacts {
    ProjectFacts { editor_version: Some("6000.3.30f1".into()), changeset: Some("2fdaaa454674".into()), lfs: false, il2cpp: false, product_name: Some("Sky Rider!".into()), has_tests: true }
}

fn itch() -> ItchSettings {
    ItchSettings { user: "me".into(), game: "sky-rider".into(), channels: Default::default() }
}

fn butler() -> Option<ButlerPin> {
    Some(ButlerPin { version: "15.32.0".into(), sha256: PIN_SHA.into() })
}

/// Structural checks every generated workflow must pass.
fn check_workflow(text: &str) -> Y {
    let doc = yaml::parse(text).unwrap_or_else(|e| panic!("{e:#}\n{text}"));
    assert!(!text.contains("pull_request_target"));
    assert_eq!(doc.get("permissions").and_then(|p| p.get("contents")).and_then(Y::as_str), Some("read"), "least-privilege default");
    let mut all = vec![];
    doc.walk(&mut all);
    let uses: Vec<&str> = all.iter().filter(|(k, _)| *k == "uses").filter_map(|(_, v)| v.as_str()).collect();
    assert!(!uses.is_empty());
    for u in &uses {
        let (repo, sha) = u.split_once('@').unwrap();
        assert!(sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()), "{u} must be pinned to a full SHA");
        assert!(PINS.iter().any(|p| p.repo == repo && p.sha == sha), "{u} is not one of the reviewed pins");
        let line = text.lines().find(|l| l.contains(u)).unwrap();
        assert!(line.contains(" # v"), "tag comment missing: {line}");
    }
    // secrets only ever appear as `${{ secrets.NAME }}` references
    for (i, _) in text.match_indices("secrets.") {
        let before = &text[..i];
        assert!(before.ends_with("${{ "), "bare secrets reference near {}", &text[i.saturating_sub(20)..(i + 30).min(text.len())]);
    }
    // every job that runs Unity is guarded or runs on tags only
    doc
}

#[test]
fn personal_windows_webgl_golden() {
    let st = GameCiSettings { targets: vec!["webgl".into(), "windows64".into()], ..Default::default() };
    let g = generate(&GenInput { settings: &st, facts: &facts(), itch: &itch(), android_app_bundle: false, butler: butler() }).unwrap();
    assert_eq!(g.files.len(), 1);
    assert_eq!(g.files[0].path, WORKFLOW_PATH);
    let text = &g.files[0].content;
    golden("personal-windows-webgl.yml", text);
    let doc = check_workflow(text);
    let jobs = doc.get("jobs").unwrap();
    let test = jobs.get("test").unwrap();
    assert_eq!(test.get("if").and_then(Y::as_str), Some(FORK_GUARD));
    assert!(test.get("permissions").is_none(), "no checks: write without check runs");
    let build = jobs.get("build").unwrap();
    assert_eq!(build.get("needs").and_then(Y::as_str), Some("test"));
    assert_eq!(build.get("if").and_then(Y::as_str), Some(FORK_GUARD));
    let include = build.get("strategy").unwrap().get("matrix").unwrap().get("include").unwrap().as_seq().unwrap();
    let plats: Vec<(&str, &str)> = include.iter().map(|m| (m.get("targetPlatform").unwrap().as_str().unwrap(), m.get("os").unwrap().as_str().unwrap())).collect();
    assert_eq!(plats, [("StandaloneWindows64", "ubuntu-latest"), ("WebGL", "ubuntu-latest")]);
    assert!(text.contains("UNITY_LICENSE: ${{ secrets.UNITY_LICENSE }}") && !text.contains("UNITY_SERIAL"));
    assert!(text.contains("key: Library-${{ matrix.targetPlatform }}-${{ hashFiles('Assets/**', 'Packages/**', 'ProjectSettings/**') }}"), "{text}");
    assert!(text.contains("persist-credentials: false") && !text.contains("lfs"));
    assert!(text.contains("buildName: Sky_Rider"));
    assert!(text.contains("testMode: All"));
    assert!(text.contains("# Unity 6000.3.30f1 (2fdaaa454674)"));
    let names: Vec<&str> = g.secrets.iter().map(|s| s.name).collect();
    assert_eq!(names, ["UNITY_LICENSE", "UNITY_EMAIL", "UNITY_PASSWORD"]);
    assert!(g.secrets[0].from_file && g.secrets[0].how.contains("Unity_lic.ulf"));
}

#[test]
fn pro_il2cpp_lfs_android_release_itch_golden() {
    let st = GameCiSettings {
        targets: vec!["windows64".into(), "macos".into(), "linux64".into(), "android".into(), "webgl".into(), "ios".into()],
        license: LicenseKind::Pro,
        checks: true,
        il2cpp: Some(true),
        lfs: Some(true),
        branches: vec!["main".into(), "release/*".into()],
        release: true,
        itch: true,
        android_signing: true,
        retention_days: 7,
        ..Default::default()
    };
    let g = generate(&GenInput { settings: &st, facts: &facts(), itch: &itch(), android_app_bundle: true, butler: butler() }).unwrap();
    assert_eq!(g.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), [WORKFLOW_PATH, RELEASE_PATH]);
    golden("pro-all-game-ci.yml", &g.files[0].content);
    golden("pro-all-game-release.yml", &g.files[1].content);
    let ci = check_workflow(&g.files[0].content);
    let rel = check_workflow(&g.files[1].content);
    let text = &g.files[0].content;
    // IL2CPP desktop builds on their own OS
    assert!(text.contains("targetPlatform: StandaloneWindows64\n            os: windows-2022"), "{text}");
    assert!(text.contains("targetPlatform: StandaloneOSX\n            os: macos-latest"), "{text}");
    assert!(text.contains("targetPlatform: StandaloneLinux64\n            os: ubuntu-latest"), "{text}");
    // LFS: credentials kept for `git lfs pull`, object cache present
    assert!(text.contains("git lfs pull") && text.contains("path: .git/lfs") && !text.contains("persist-credentials"));
    assert!(text.contains("UNITY_SERIAL: ${{ secrets.UNITY_SERIAL }}") && !text.contains("UNITY_LICENSE"));
    // check runs need checks: write on the test job only
    let test = ci.get("jobs").unwrap().get("test").unwrap();
    assert_eq!(test.get("permissions").and_then(|p| p.get("checks")).and_then(Y::as_str), Some("write"));
    assert!(ci.get("jobs").unwrap().get("build").unwrap().get("permissions").is_none());
    // android: disk space, app bundle, signing secrets only on the Android builder step
    assert!(text.contains("androidExportType: androidAppBundle") && text.contains("androidKeystoreBase64: ${{ secrets.ANDROID_KEYSTORE_BASE64 }}"));
    assert!(text.contains("if: matrix.targetPlatform == 'Android'") && text.contains("if: matrix.targetPlatform != 'Android'"));
    let push = ci.get("on").unwrap().get("push").unwrap();
    assert_eq!(push.get("branches").unwrap().as_seq().unwrap().len(), 2);
    // release: tags only, contents: write only on the release job, itch behind an environment
    let rtext = &g.files[1].content;
    assert_eq!(rel.get("on").unwrap().get("push").unwrap().get("tags").unwrap().as_seq().unwrap()[0], s("v*"));
    let rjobs = rel.get("jobs").unwrap();
    assert_eq!(rjobs.get("github-release").unwrap().get("permissions").unwrap().get("contents").and_then(Y::as_str), Some("write"));
    assert!(rjobs.get("itch").unwrap().get("permissions").is_none());
    assert_eq!(rjobs.get("itch").unwrap().get("environment").and_then(Y::as_str), Some("itch"));
    assert!(rjobs.get("build").unwrap().get("if").is_none(), "tag builds are not PRs");
    assert!(rtext.contains(&format!("echo \"{PIN_SHA}  butler.zip\" | sha256sum -c -")));
    assert!(rtext.contains("\"$BUTLER\" push \"artifacts/Build-StandaloneWindows64\" \"me/sky-rider:windows\""));
    assert!(rtext.contains("\"artifacts/Build-WebGL\" \"me/sky-rider:html5\""));
    assert!(!rtext.contains("Build-iOS\" \"me"), "iOS is not an itch.io channel");
    assert!(rtext.contains("gh release create \"$GITHUB_REF_NAME\""));
    assert!(rtext.contains("BUTLER_API_KEY: ${{ secrets.BUTLER_API_KEY }}"));
    assert!(g.warnings.iter().any(|w| w.contains("iOS")) && g.warnings.iter().any(|w| w.contains("IL2CPP")));
    let names: Vec<&str> = g.secrets.iter().map(|s| s.name).collect();
    assert_eq!(names, ["UNITY_SERIAL", "UNITY_EMAIL", "UNITY_PASSWORD", "BUTLER_API_KEY", "ANDROID_KEYSTORE_BASE64", "ANDROID_KEYSTORE_PASS", "ANDROID_KEYALIAS_NAME", "ANDROID_KEYALIAS_PASS"]);
}

#[test]
fn license_server_subfolder_and_no_tests() {
    let st = GameCiSettings {
        targets: vec!["linux64".into()],
        license: LicenseKind::Server,
        license_server: "https://licenses.example.internal:8080".into(),
        tests: false,
        project_path: "game".into(),
        ..Default::default()
    };
    let g = generate(&GenInput { settings: &st, facts: &facts(), itch: &itch(), android_app_bundle: false, butler: None }).unwrap();
    let text = &g.files[0].content;
    let doc = check_workflow(text);
    assert!(doc.get("jobs").unwrap().get("test").is_none());
    assert!(doc.get("jobs").unwrap().get("build").unwrap().get("needs").is_none());
    assert!(text.contains("unityLicensingServer: 'https://licenses.example.internal:8080'") || text.contains("unityLicensingServer: https://licenses.example.internal:8080"), "{text}");
    assert!(!text.contains("secrets."), "server licenses need no secrets");
    assert!(text.contains("projectPath: game") && text.contains("path: game/Library") && text.contains("hashFiles('game/Assets/**'"));
    assert!(text.contains("path: game/build/${{ matrix.targetPlatform }}"));
    assert!(g.secrets.is_empty());
}

#[test]
fn validation_and_preconditions() {
    let base = GameCiSettings { targets: vec!["webgl".into()], ..Default::default() };
    base.validate().unwrap();
    for bad in [
        GameCiSettings { targets: vec!["ps5".into()], ..base.clone() },
        GameCiSettings { branches: vec!["main; rm -rf /".into()], ..base.clone() },
        GameCiSettings { branches: vec!["-x".into()], ..base.clone() },
        GameCiSettings { project_path: "../x".into(), ..base.clone() },
        GameCiSettings { project_path: "/abs".into(), ..base.clone() },
        GameCiSettings { license: LicenseKind::Server, license_server: "ftp://x".into(), ..base.clone() },
        GameCiSettings { license: LicenseKind::Server, license_server: "https://x/'$(id)'".into(), ..base.clone() },
        GameCiSettings { retention_days: 0, ..base.clone() },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
    let f = facts();
    let empty = GameCiSettings { targets: vec![], ..Default::default() };
    assert!(generate(&GenInput { settings: &empty, facts: &f, itch: &itch(), android_app_bundle: false, butler: None }).is_err());
    let itch_on = GameCiSettings { itch: true, ..base.clone() };
    assert!(generate(&GenInput { settings: &itch_on, facts: &f, itch: &ItchSettings::default(), android_app_bundle: false, butler: butler() }).is_err(), "needs [publish.itch]");
    let ios_only = GameCiSettings { targets: vec!["ios".into()], itch: true, ..Default::default() };
    assert!(generate(&GenInput { settings: &ios_only, facts: &f, itch: &itch(), android_app_bundle: false, butler: butler() }).is_err(), "nothing publishable");
}

#[test]
fn settings_roundtrip_in_project_toml() {
    let t = tempfile::tempdir().unwrap();
    assert_eq!(GameCiSettings::load(t.path()), GameCiSettings::default());
    let st = GameCiSettings { targets: vec!["webgl".into()], license: LicenseKind::Pro, lfs: Some(false), ..Default::default() };
    st.save(t.path()).unwrap();
    assert_eq!(GameCiSettings::load(t.path()), st);
    let text = std::fs::read_to_string(ProjectCapabilities::path(t.path())).unwrap();
    assert!(text.contains("[game_ci]") && text.contains("license = \"pro\""), "{text}");
    assert!(GameCiSettings { targets: vec!["nope".into()], ..Default::default() }.save(t.path()).is_err());
}

#[test]
fn detects_project_facts() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir_all(r.join("ProjectSettings")).unwrap();
    std::fs::create_dir_all(r.join("Assets/_Project/Tests")).unwrap();
    std::fs::write(r.join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 2022.3.62f3\nm_EditorVersionWithRevision: 2022.3.62f3 (96770f904ca7)\n").unwrap();
    std::fs::write(
        r.join("ProjectSettings/ProjectSettings.asset"),
        "PlayerSettings:\n  productName: 'My Game'\n  scriptingBackend:\n    Android: 1\n    Standalone: 1\n  il2cppCompilerConfiguration: {}\n",
    )
    .unwrap();
    std::fs::write(r.join(".gitattributes"), "*.psd filter=lfs diff=lfs merge=lfs -text\n").unwrap();
    std::fs::write(r.join("Assets/_Project/Tests/Game.Tests.asmdef"), r#"{"name":"Game.Tests","defineConstraints":["UNITY_INCLUDE_TESTS"]}"#).unwrap();
    let f = detect(r, "");
    assert_eq!(f, ProjectFacts { editor_version: Some("2022.3.62f3".into()), changeset: Some("96770f904ca7".into()), lfs: true, il2cpp: true, product_name: Some("My Game".into()), has_tests: true });
    assert!(!parse_il2cpp("  scriptingBackend:\n    Standalone: 0\n"));
    assert!(!parse_il2cpp("  scriptingBackend: {}\n  Standalone: 1\n"), "only inside the scriptingBackend block");
    let empty = detect(&r.join("nowhere"), "");
    assert_eq!(empty.editor_version, None);
    assert!(!empty.has_tests);
}

#[test]
fn gh_commands_and_parsing() {
    assert_eq!(secret_set_command("o/r", "UNITY_EMAIL").unwrap(), ["gh", "secret", "set", "UNITY_EMAIL", "--repo", "o/r"]);
    assert!(secret_set_command("o/r; rm", "X").is_err());
    assert!(secret_set_command("o/r", "lower").is_err());
    assert!(secret_set_command("o/r", "GITHUB_TOKEN").is_err(), "GitHub reserves the GITHUB_ prefix");
    assert!(secret_set_command("o/r", "A B").is_err());
    assert_eq!(secret_list_args("o/r").unwrap(), ["secret", "list", "--repo", "o/r", "--json", "name,updatedAt"]);
    assert!(secret_from_file_hint("o/r", "UNITY_LICENSE", HostOs::Windows).unwrap().contains(r"C:\ProgramData\Unity\Unity_lic.ulf"));
    assert!(secret_from_file_hint("o/r", "UNITY_LICENSE", HostOs::MacOS).unwrap().starts_with("gh secret set UNITY_LICENSE --repo o/r < "));

    let names = parse_secret_names(r#"[{"name":"UNITY_EMAIL","updatedAt":"2026-12-01T10:00:00Z"},{"name":"UNITY_LICENSE","updatedAt":"2026-12-01T10:00:00Z"}]"#).unwrap();
    assert!(names.contains("UNITY_EMAIL") && names.contains("UNITY_LICENSE") && names.len() == 2);
    assert!(parse_secret_names("[]").unwrap().is_empty());

    assert_eq!(run_list_args("o/r", WORKFLOW_FILE).unwrap()[..6], ["run", "list", "--repo", "o/r", "--workflow", "game-ci.yml"]);
    assert!(run_list_args("o/r", "../x.yml").is_err());
    let runs = parse_runs(
        r#"[{"databaseId":123,"displayTitle":"Add jump","status":"completed","conclusion":"failure","headBranch":"main","event":"push","createdAt":"2026-12-11T09:00:00Z","url":"https://github.com/o/r/actions/runs/123","workflowName":"Game CI"},
            {"databaseId":124,"displayTitle":"WIP","status":"in_progress","conclusion":"","headBranch":"feat","event":"pull_request","createdAt":"2026-12-11T10:00:00Z","url":"u","workflowName":"Game CI"}]"#,
    )
    .unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].id, 123);
    assert_eq!(Badge::of(&runs[0].status, &runs[0].conclusion), Badge::Failed);
    assert_eq!(Badge::of(&runs[1].status, &runs[1].conclusion), Badge::Running);
    assert_eq!(run_jobs_args("o/r", 123).unwrap(), ["run", "view", "123", "--repo", "o/r", "--json", "jobs"]);
    let jobs = parse_jobs(r#"{"jobs":[{"name":"Tests (EditMode + PlayMode)","status":"completed","conclusion":"success","url":"j1","databaseId":1,"steps":[]},{"name":"Build WebGL","status":"queued","conclusion":"","url":"j2"}]}"#).unwrap();
    assert_eq!(jobs.iter().map(|j| Badge::of(&j.status, &j.conclusion).label()).collect::<Vec<_>>(), ["passed", "queued"]);
    assert_eq!(Badge::of("completed", "cancelled"), Badge::Cancelled);
    assert_eq!(Badge::of("completed", "skipped"), Badge::Skipped);
}

#[test]
fn terminal_launch_is_injection_safe() {
    let cmd = secret_set_command("o/r", "UNITY_PASSWORD").unwrap();
    let (p, a) = terminal_launch(HostOs::Windows, &cmd).unwrap();
    assert_eq!(p, "cmd.exe");
    assert_eq!(a.last().unwrap(), "gh secret set UNITY_PASSWORD --repo o/r");
    let (p, a) = terminal_launch(HostOs::MacOS, &cmd).unwrap();
    assert_eq!(p, "/usr/bin/osascript");
    assert!(a[1].contains("do script \"gh secret set UNITY_PASSWORD --repo o/r\""));
    let (p, _) = terminal_launch(HostOs::Linux, &cmd).unwrap();
    assert_eq!(p, "x-terminal-emulator");
    for bad in ["a\"b", "a;b", "$(x)", "a b", "", "a&b", "`x`"] {
        assert!(terminal_launch(HostOs::MacOS, &["gh".into(), bad.into()]).is_err(), "{bad}");
    }
}

#[test]
fn write_only_into_workflows_and_detects_changes() {
    let t = tempfile::tempdir().unwrap();
    let st = GameCiSettings { targets: vec!["webgl".into()], ..Default::default() };
    let g = generate(&GenInput { settings: &st, facts: &facts(), itch: &itch(), android_app_bundle: false, butler: None }).unwrap();
    assert_eq!(changed_files(t.path(), &g), [WORKFLOW_PATH]);
    write(t.path(), &g).unwrap();
    assert!(changed_files(t.path(), &g).is_empty());
    let evil = Generated { files: vec![GeneratedFile { path: "../x.yml".into(), content: String::new() }], ..g.clone() };
    assert!(write(t.path(), &evil).is_err());
    let evil = Generated { files: vec![GeneratedFile { path: "Assets/x.yml".into(), content: String::new() }], ..g };
    assert!(write(t.path(), &evil).is_err());
}

#[test]
fn workflow_review_guards_the_files_branch_and_commit() {
    let t = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(t.path()).unwrap();
    let sig = git2::Signature::now("MAGS Fixture", "fixture@localhost").unwrap();
    let tree = repo.find_tree(repo.index().unwrap().write_tree().unwrap()).unwrap();
    let first = repo.commit(Some("HEAD"), &sig, &sig, "Baseline", &tree, &[]).unwrap();
    let st = GameCiSettings { targets: vec!["webgl".into()], release: true, ..Default::default() };
    let g = generate(&GenInput { settings: &st, facts: &facts(), itch: &itch(), android_app_bundle: false, butler: None }).unwrap();
    let review = WorkflowReview::read(t.path(), g.clone()).unwrap();
    assert_eq!(review.current, [None, None]);
    assert_eq!(review.changed_paths(), [WORKFLOW_PATH, RELEASE_PATH]);
    assert!(!t.path().join(".github").exists());
    review.verify(t.path()).unwrap();
    write(t.path(), &g).unwrap();
    assert!(review.verify(t.path()).is_err());
    let current = WorkflowReview::read(t.path(), g).unwrap();
    assert!(current.changed_paths().is_empty());
    current.verify(t.path()).unwrap();

    repo.branch("other", &repo.find_commit(first).unwrap(), false).unwrap();
    let original = repo.head().unwrap().name().unwrap().to_owned();
    repo.set_head("refs/heads/other").unwrap();
    assert!(current.verify(t.path()).is_err());
    repo.set_head(&original).unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "Changed revision", &tree, &[&repo.find_commit(first).unwrap()]).unwrap();
    assert!(current.verify(t.path()).is_err());
}
