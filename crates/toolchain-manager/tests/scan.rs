//! Detection against a synthetic environment (fake executables on a private
//! PATH, a fake Windows install layout under temp dirs).
#![cfg(unix)]

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use toolchain_manager::*;

fn script(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn touch(p: &Path, contents: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, contents).unwrap();
}

struct Fixture {
    _tmp: tempfile::TempDir,
    env: ScanEnv,
    markers: std::path::PathBuf,
    project: std::path::PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let bin = root.join("bin");
    let markers = root.join("markers");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&markers).unwrap();
    let m = markers.display();
    // codex is the only tool scan() may execute (login status).
    script(&bin, "codex", "[ \"$1 $2\" = \"login status\" ] && { echo 'Logged in using ChatGPT' >&2; exit 0; }\ntouch '{m}/codex-other'");
    // gh may only be asked for `auth status`.
    script(&bin, "gh", &format!("[ \"$1 $2\" = \"auth status\" ] && exit 0\ntouch '{m}/gh-other'"));
    for tool in ["py", "ffmpeg", "git", "git-lfs", "winget", "curl", "cargo", "dotnet", "uv"] {
        script(&bin, tool, &format!("touch '{m}/{tool}'"));
    }

    let pf = root.join("Program Files");
    touch(&pf.join("Unity/Hub/Editor/2022.3.10f1/Editor/Unity.exe"), "");
    touch(&pf.join("Unity/Hub/Editor/6000.0.32f1/Editor/Unity.exe"), "");
    fs::create_dir_all(pf.join("Unity/Hub/Editor/broken")).unwrap();
    let app_data = root.join("AppData/Roaming");
    let secondary = root.join("D/UnityEditors");
    touch(&secondary.join("6000.1.2f1/Editor/Unity.exe"), "");
    touch(
        &app_data.join("UnityHub/secondaryInstallPath.json"),
        &serde_json::to_string(&secondary.display().to_string()).unwrap(),
    );
    touch(&pf.join("Unity Hub/Unity Hub.exe"), "");
    touch(&pf.join("Blender Foundation/Blender 4.2/blender.exe"), "");
    touch(&pf.join("Blender Foundation/Blender 4.5/blender.exe"), "");
    touch(
        &app_data.join("Blender Foundation/Blender/4.5/scripts/addons/blender_mcp.py"),
        "bl_info = {\n    \"name\": \"MCP for Blender\",\n}\n",
    );

    let project = root.join("Game");
    touch(&project.join("Packages/com.studio.agentbridge/package.json"), r#"{"name":"com.studio.agentbridge","version":"0.1.0"}"#);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
    touch(
        &project.join("Library/AgentBridge/heartbeat.json"),
        &format!(r#"{{"protocol":1,"unityVersion":"6000.0.32f1","isPlaying":false,"isCompiling":false,"utcMs":{now}}}"#),
    );

    let env = ScanEnv {
        path_var: Some(bin.clone().into_os_string()),
        extra_dirs: vec![root.join("studio-home/bin")],
        studio_home: Some(root.join("studio-home")),
        app_data: Some(app_data),
        local_app_data: Some(root.join("AppData/Local")),
        user_profile: Some(root.join("Users/dev")),
        codex_home: Some(root.join("Users/dev/.codex")),
        config_dir: Some(root.join("AppData/Roaming/gamedev-studio")),
        program_files: vec![pf],
        platform: toolchain_manager::Platform::Windows,
        applications: vec![],
        cwd: root.to_path_buf(),
        codex_login_timeout: Duration::from_secs(5),
        socket_timeout: Duration::from_millis(200),
    };
    Fixture { _tmp: tmp, env, markers, project }
}

#[test]
fn scan_detects_tools_without_running_installers() {
    let fx = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cfg = ToolchainConfig {
        blender_port: listener.local_addr().unwrap().port(),
        ..Default::default()
    };

    let st = scan_with(Some(&fx.project), &cfg, &fx.env);
    let status = |id: &str| st.get(id).unwrap_or_else(|| panic!("item {id}")).status.clone();

    for id in ["codex", "py", "ffmpeg", "git", "git-lfs", "gh", "uv", "unity-hub"] {
        assert_eq!(status(id), ToolStatus::Ready, "{id}");
        assert!(st.get(id).unwrap().install.is_none(), "ready tools offer no installer");
    }
    for id in ["oxipng", "glab", "sculta", "unity-cli"] {
        assert_eq!(status(id), ToolStatus::Missing, "{id}");
    }
    assert!(st.get("oxipng").unwrap().install.is_some());
    assert!(st.get("sculta").unwrap().install.is_none(), "no Node or custom source configured");
    let unity_cli = st.get("unity-cli").unwrap().install.as_ref().unwrap();
    assert!(!unity_cli.unverified, "Unity.CLI is the official winget package");
    assert_eq!(status("gh-auth"), ToolStatus::Ready);

    assert_eq!(st.codex_login, CodexLoginState::ChatGpt);
    assert_eq!(status("codex-login"), ToolStatus::Ready);
    assert!(st.core_ready());

    let versions: Vec<_> = st.unity_editors.iter().map(|e| e.version.as_str()).collect();
    assert_eq!(versions, vec!["6000.1.2f1", "6000.0.32f1", "2022.3.10f1"]);
    assert_eq!(st.get("unity-editor").unwrap().version.as_deref(), Some("6000.1.2f1"));

    assert_eq!(st.blender_installs[0].version.as_deref(), Some("4.5"));
    assert_eq!(status("blender-mcp-addon"), ToolStatus::Ready);
    assert_eq!(status("blender-socket"), ToolStatus::Ready);
    assert_eq!(status("agentbridge-package"), ToolStatus::Ready);
    assert_eq!(st.get("agentbridge-package").unwrap().version.as_deref(), Some("0.1.0"));
    assert_eq!(status("agentbridge-heartbeat"), ToolStatus::Ready);
    assert!(matches!(status("bezi"), ToolStatus::NeedsManualStep(_)));
    assert!(st.get("bezi").unwrap().install.is_none());

    let ran: Vec<_> = fs::read_dir(&fx.markers).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(ran.is_empty(), "scan() executed something it must not: {ran:?}");

    drop(listener);
    // The port is free again once the listener is gone, but on busy CI runners another process (or a
    // parallel test) may grab the same ephemeral port right away — only fail if it stays open.
    let still_open = (0..20).all(|_| {
        let open = probe_blender_socket(cfg.blender_port, Duration::from_millis(200));
        if open {
            std::thread::sleep(Duration::from_millis(50));
        }
        open
    });
    assert!(!still_open, "port {} still accepts connections after the listener was dropped", cfg.blender_port);
}

#[test]
fn stale_heartbeat_missing_tools_and_overrides() {
    let fx = fixture();
    let hb = fx.project.join("Library/AgentBridge/heartbeat.json");
    fs::write(&hb, r#"{"protocol":1,"utcMs":1000}"#).unwrap();
    fs::remove_file(fx.project.join("Packages/com.studio.agentbridge/package.json")).unwrap();

    let mut cfg = ToolchainConfig::default();
    cfg.paths.insert("ffmpeg".into(), fx.project.join("nope/ffmpeg.exe"));
    let custom_sculta = fx.project.join("tools/sculta");
    touch(&custom_sculta, "");
    cfg.paths.insert("sculta".into(), custom_sculta.clone());

    let mut env = fx.env.clone();
    env.app_data = None;
    let st = scan_with(Some(&fx.project), &cfg, &env);
    assert!(matches!(st.get("agentbridge-heartbeat").unwrap().status, ToolStatus::NeedsManualStep(_)));
    assert!(matches!(st.get("agentbridge-package").unwrap().status, ToolStatus::NeedsManualStep(_)));
    assert_eq!(st.get("ffmpeg").unwrap().status, ToolStatus::Missing);
    assert!(st.get("ffmpeg").unwrap().manual_steps[0].contains("does not exist"));
    assert_eq!(st.path_of("sculta"), Some(custom_sculta.as_path()));
    assert_eq!(st.get("blender-mcp-addon").unwrap().status, ToolStatus::Missing);
    assert!(st.get("blender-mcp-addon").unwrap().install.is_some());

    let live = probe_live(Some(&fx.project), &cfg);
    assert!(!live.unity_bridge_online);

    // The generated config only registers sculta because it resolved.
    let ctx = ConfigContext::from_status(&fx.project, fx.project.join("gamedev-studio-mcp"), &st, &cfg);
    assert_eq!(ctx.sculta.as_ref().unwrap().command, custom_sculta);
    assert!(ctx.unity.is_none() && ctx.tripo.is_none());
}

#[test]
fn not_logged_in_and_api_key_states() {
    let fx = fixture();
    let bin = Path::new(fx.env.path_var.as_ref().unwrap()).to_path_buf();
    script(&bin, "codex", "echo 'Not logged in' >&2; exit 1");
    let st = scan_with(None, &ToolchainConfig::default(), &fx.env);
    assert_eq!(st.codex_login, CodexLoginState::NotLoggedIn);
    assert!(matches!(st.get("codex-login").unwrap().status, ToolStatus::NeedsManualStep(_)));
    assert!(st.get("agentbridge-package").is_none(), "no project, no project rows");

    script(&bin, "codex", "sleep 10");
    let mut env = fx.env.clone();
    env.codex_login_timeout = Duration::from_millis(300);
    let started = std::time::Instant::now();
    let st = scan_with(None, &ToolchainConfig::default(), &env);
    assert_eq!(st.codex_login, CodexLoginState::Unknown);
    assert!(started.elapsed() < Duration::from_secs(5), "login probe must time out");
}

#[test]
fn tripo_enabled_resolves_py_and_uses_env_passthrough() {
    let fx = fixture();
    let mut cfg = ToolchainConfig::default();
    cfg.tripo.enabled = true;
    let st = scan_with(Some(&fx.project), &cfg, &fx.env);
    let exe = fx.project.join("gamedev-studio-mcp");
    let ctx = ConfigContext::from_status(&fx.project, &exe, &st, &cfg);
    let tripo = ctx.tripo.clone().unwrap();
    assert_eq!(tripo.command, st.path_of("py").unwrap());
    assert_eq!(tripo.env_vars, vec!["TRIPO_API_KEY".to_string()]);
    assert!(Path::new(&ctx.blender_mcp_command[0]).is_absolute());
    assert_eq!(&ctx.blender_mcp_command[1..], ["-m", "blender_mcp"]);
    let out = render_codex_config(None, &ctx).unwrap();
    let v: toml::Value = toml::from_str(&out).unwrap();
    assert_eq!(v["mcp_servers"]["tripo"]["env_vars"][0].as_str(), Some("TRIPO_API_KEY"));
}

#[test]
fn toolchain_config_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("toolchain.toml");
    assert_eq!(ToolchainConfig::load(&p).unwrap(), ToolchainConfig::default());
    let mut cfg = ToolchainConfig::default();
    cfg.paths.insert("unity-editor".into(), r"D:\Unity\6000.0.32f1\Editor\Unity.exe".into());
    cfg.sculta_source = Some(ScultaSource::Url {
        url: "https://example.invalid/sculta.exe".into(),
        sha256: "ab".repeat(32),
        file_name: "sculta.exe".into(),
    });
    cfg.tripo.enabled = true;
    cfg.save(&p).unwrap();
    assert_eq!(ToolchainConfig::load(&p).unwrap(), cfg);
    let partial: ToolchainConfig = ToolchainConfig::load(&{
        let q = tmp.path().join("partial.toml");
        fs::write(&q, "blender_port = 9999\n[winget]\nffmpeg = \"Custom.FFmpeg\"\n").unwrap();
        q
    })
    .unwrap();
    assert_eq!(partial.blender_port, 9999);
    assert_eq!(partial.winget.ffmpeg, "Custom.FFmpeg");
    assert_eq!(partial.winget.uv, "astral-sh.uv");
    assert_eq!(partial.pip.blender_mcp, "mcp-for-blender");
}

/// macOS layouts: `.app` bundles under a fake `/Applications`, Homebrew bin dir,
/// `~/Library/Application Support/{UnityHub,Blender}`.
#[test]
fn scan_detects_macos_layouts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let brew_bin = root.join("opt/homebrew/bin");
    let markers = root.join("markers");
    fs::create_dir_all(&brew_bin).unwrap();
    fs::create_dir_all(&markers).unwrap();
    let m = markers.display();
    script(&brew_bin, "codex", "[ \"$1 $2\" = \"login status\" ] && { echo 'Logged in using ChatGPT' >&2; exit 0; }\ntouch '{m}/codex-other'");
    for tool in ["brew", "python3", "python3.13", "git", "git-lfs", "unity", "ffmpeg"] {
        script(&brew_bin, tool, &format!("touch '{m}/{tool}'"));
    }
    let home = root.join("Users/dev");
    let support = home.join("Library/Application Support");
    let apps = root.join("Applications");
    touch(&apps.join("Unity Hub.app/Contents/MacOS/Unity Hub"), "");
    touch(&apps.join("Unity/Hub/Editor/6000.3.30f1/Unity.app/Contents/MacOS/Unity"), "");
    touch(&apps.join("Unity/Hub/Editor/6000.3.30f1-arm64/Unity.app/Contents/MacOS/Unity"), "");
    touch(&apps.join("Unity/Hub/Editor/6000.3.30f1-arm64/Unity.app/Contents/Info.plist"), "fixture");
    fs::create_dir_all(apps.join("Unity/Hub/Editor/broken")).unwrap();
    let secondary = root.join("Volumes/Fast/UnityEditors");
    touch(&secondary.join("6000.0.40f1/Unity.app/Contents/MacOS/Unity"), "");
    touch(&secondary.join("6000.0.40f1/Unity.app/Contents/Info.plist"), "fixture");
    touch(&support.join("UnityHub/secondaryInstallPath.json"), &serde_json::to_string(&secondary.display().to_string()).unwrap());
    touch(&apps.join("Blender.app/Contents/MacOS/Blender"), "");
    touch(
        &apps.join("Blender.app/Contents/Info.plist"),
        "<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict>\n<key>CFBundleName</key><string>Blender</string>\n<key>CFBundleShortVersionString</key>\n<string>4.5.3</string>\n</dict></plist>\n",
    );
    touch(&support.join("Blender/4.5/scripts/addons/blender_mcp.py"), "bl_info = {\n    \"name\": \"MCP for Blender\",\n}\n");

    let env = ScanEnv {
        path_var: None,
        extra_dirs: vec![brew_bin.clone()],
        studio_home: Some(support.join("gamedev-studio")),
        app_data: Some(support.clone()),
        local_app_data: None,
        user_profile: Some(home.clone()),
        codex_home: Some(home.join(".codex")),
        config_dir: Some(support.join("gamedev-studio")),
        program_files: vec![],
        platform: Platform::MacOS,
        applications: vec![apps.clone()],
        cwd: root.to_path_buf(),
        codex_login_timeout: Duration::from_secs(5),
        socket_timeout: Duration::from_millis(100),
    };
    let st = scan_with(None, &ToolchainConfig::default(), &env);
    let status = |id: &str| st.get(id).unwrap_or_else(|| panic!("item {id}")).status.clone();
    for id in ["homebrew", "codex", "py", "git", "git-lfs", "unity-cli", "ffmpeg", "unity-hub", "unity-editor", "blender", "blender-mcp-addon"] {
        assert_eq!(status(id), ToolStatus::Ready, "{id}");
    }
    assert_eq!(st.path_of("py"), Some(brew_bin.join("python3.13").as_path()), "brew python@3.13 is preferred");
    assert_eq!(st.path_of("unity-hub"), Some(apps.join("Unity Hub.app/Contents/MacOS/Unity Hub").as_path()));
    let editors: Vec<_> = st.unity_editors.iter().map(|e| (e.version.as_str(), e.path.clone())).collect();
    assert_eq!(
        editors,
        vec![
            ("6000.3.30f1", apps.join("Unity/Hub/Editor/6000.3.30f1-arm64/Unity.app/Contents/MacOS/Unity")),
            ("6000.0.40f1", secondary.join("6000.0.40f1/Unity.app/Contents/MacOS/Unity")),
        ]
    );
    assert_eq!(st.blender_installs[0].version.as_deref(), Some("4.5.3"));
    assert_eq!(st.blender_installs[0].path, apps.join("Blender.app/Contents/MacOS/Blender"));
    assert_eq!(st.blender_addon_dirs[0], support.join("Blender/4.5/scripts/addons"));

    // Missing tools offer Homebrew installers (never winget).
    let ox = st.get("oxipng").unwrap();
    assert_eq!(ox.status, ToolStatus::Missing);
    match &ox.install.as_ref().unwrap().steps[0] {
        InstallStep::Run { command, .. } => {
            assert_eq!(command.program, "/usr/bin/env");
            assert_eq!(command.args[1], brew_bin.join("brew").display().to_string());
            assert_eq!(&command.args[2..], ["install", "oxipng"]);
        }
        other => panic!("{other:?}"),
    }
    let ran: Vec<_> = fs::read_dir(&markers).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(ran.is_empty(), "scan() executed something it must not: {ran:?}");

    // No Homebrew → a manual step with the official installer, never an automatic run.
    fs::remove_file(brew_bin.join("brew")).unwrap();
    let st = scan_with(None, &ToolchainConfig::default(), &env);
    let brew = st.get("homebrew").unwrap();
    assert!(matches!(&brew.status, ToolStatus::NeedsManualStep(m) if m.contains("Homebrew/install/HEAD/install.sh")));
    assert!(brew.install.is_none());
}
