//! Drives the real `gamedev-studio-mcp` binary over stdio.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

struct Mcp {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    id: i64,
}

impl Mcp {
    fn start(project: &std::path::Path, role: &str, idea: &str) -> Self {
        Self::start_in(project, project, role, idea)
    }
    fn start_in(project: &std::path::Path, worktree: &std::path::Path, role: &str, idea: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gamedev-studio-mcp"))
            .arg("--worktree").arg(worktree)
            .args(["--project", project.to_str().unwrap(), "--role", role, "--idea", idea])
            .env("HOME", project) // isolate global studio config lookup
            .env("XDG_CONFIG_HOME", project.join(".cfg"))
            // Windows reads %APPDATA%\gamedev-studio\config.toml and %LOCALAPPDATA% for data
            .env("APPDATA", project.join(".cfg"))
            .env("LOCALAPPDATA", project.join(".data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self { child, out, id: 0 }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let msg = json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params});
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            self.out.read_line(&mut line).unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == self.id {
                return v;
            }
        }
    }
    fn tool(&mut self, name: &str, args: Value) -> Value {
        self.rpc("tools/call", json!({"name": name, "arguments": args}))["result"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn write_sine(path: &std::path::Path, amp: f32, secs: f32, lead_silence: f32) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    let lead = (lead_silence * 48_000.0) as usize;
    for _ in 0..lead {
        w.write_sample(0i16).unwrap();
    }
    for i in 0..(secs * 48_000.0) as usize {
        let s = (i as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * amp;
        w.write_sample((s * i16::MAX as f32) as i16).unwrap();
    }
    w.finalize().unwrap();
}

#[test]
fn audio_role_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let idea = "idea-0001-whoosh";
    let staged = root.join(format!("_Staging/{idea}/audio"));
    std::fs::create_dir_all(&staged).unwrap();
    write_sine(&staged.join("whoosh.wav"), 0.9, 1.0, 0.3);

    let mut mcp = Mcp::start(root, "audio-sound", idea);
    let init = mcp.rpc("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let tools = mcp.rpc("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"audio_batch_master") && names.contains(&"submit_for_review"));
    assert!(!names.contains(&"unity_live_eval"));

    // unmastered: loud + leading silence → gate refuses to queue
    let r = mcp.tool("submit_for_review", json!({"path": format!("_Staging/{idea}/audio/whoosh.wav"), "assetId": "whoosh"}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(r["structuredContent"]["queued"], false, "{r}");

    // master, then resubmit the mastered file → queued
    let m = mcp.tool("audio_batch_master", json!({"inputs": [format!("_Staging/{idea}/audio/whoosh.wav")], "kind": "sfx"}));
    assert_eq!(m["isError"], false, "{m}");
    let out = m["structuredContent"]["results"][0]["output"].as_str().unwrap().to_owned();
    assert!(out.contains("mastered"), "{out}");
    let rel = std::path::Path::new(&out).strip_prefix(studio_core::guard::dunce_canonical(root)).unwrap().to_string_lossy().replace('\\', "/");
    // a blueprint exists → assetId must be one of its manifest ids
    let db0 = studio_core::db::Db::open(&root.join(".gamedev-studio/studio.db")).unwrap();
    let id = db0.create_idea("whoosh", "make a whoosh", "Asset-Only", None).unwrap();
    assert_eq!(id, idea);
    let bp: studio_core::blueprint::FeatureBlueprint = serde_json::from_value(json!({
        "title":"Whoosh","summary":"","activatedAgents":["audio-sound"],
        "architecture":{"modules":[],"eventChannels":[],"saveDataImpact":"none","integrationPoints":[]},
        "assets":[{"id":"whoosh","kind":"audio","name":"Whoosh","description":"","budget":"-18 LUFS","clips":[]}],
        "testPlan":[],"tasks":[{"id":"sfx","role":"audio-sound","title":"SFX","detail":"","deps":[],"consumesAssets":[]}],
        "risks":[],"scope":{"scripts":0,"models":0,"animations":0,"uiScreens":0,"sfx":1}})).unwrap();
    db0.set_blueprint(&idea, &bp).unwrap();
    let bad = mcp.tool("submit_for_review", json!({"path": rel, "assetId": "nope"}));
    assert_eq!(bad["isError"], true, "{bad}");
    assert!(bad["content"][0]["text"].as_str().unwrap().contains("whoosh (Audio)"));
    let q = mcp.tool("submit_for_review", json!({"path": rel, "assetId": "whoosh", "notes": "v1"}));
    assert_eq!(q["structuredContent"]["queued"], true, "{q}");

    // role guard, traversal guard, memory hygiene
    assert_eq!(mcp.tool("unity_live_eval", json!({"code": "return 1;"}))["isError"], true);
    assert_eq!(mcp.tool("submit_for_review", json!({"path": "../../etc/passwd"}))["isError"], true);
    let mem = mcp.tool("memory_append", json!({"bullet": "Whooshes: 0.3 s pre-roll gets trimmed; author tight.", "heading": "Pitfalls"}));
    assert_eq!(mem["isError"], false, "{mem}");
    assert_eq!(mem["structuredContent"]["storage"], "project-role-journal");
    assert!(mem["structuredContent"].get("file").is_none());
    // Worker notes belong to the project database, even from a role checkout.
    // Retrying the same note must leave both the source tree and sibling roles alone.
    let retry = mcp.tool("memory_append", json!({"bullet": "Whooshes: 0.3 s pre-roll gets trimmed; author tight.", "heading": "Pitfalls"}));
    assert_eq!(retry["isError"], false, "{retry}");
    assert!(!root.join(".gamedev-agent/audio-sound/MEMORY.md").exists());

    let db = studio_core::db::Db::open(&root.join(".gamedev-studio/studio.db")).unwrap();
    use studio_core::roles::Role;
    let notes = db.role_notes(Role::AudioSound).unwrap();
    assert_eq!(notes.matches("[Pitfalls] Whooshes: 0.3 s pre-roll").count(), 1);
    assert!(!db.role_notes(Role::UnitySystems).unwrap().contains("pre-roll"));
    let items = db.review_items(Some(studio_core::db::ReviewStatus::Pending)).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].asset_id.as_deref(), Some("whoosh"));
    assert!(items[0].path.contains("/mastered/"));
}

fn init(mcp: &mut Mcp) {
    let init = mcp.rpc("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
}

#[test]
fn sfx_generate_masters_and_queues() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let idea = "idea-0002-coins";
    let mut mcp = Mcp::start(root, "audio-sound", idea);
    init(&mut mcp);
    let r = mcp.tool("sfx_generate", json!({"preset": "coin", "variations": 3, "name": "Coin"}));
    assert_eq!(r["isError"], false, "{r}");
    let takes = r["structuredContent"]["takes"].as_array().unwrap().clone();
    assert_eq!(takes.len(), 3);
    for t in &takes {
        let m = t["mastered"].as_str().unwrap();
        assert!(m.starts_with(&format!("_Staging/{idea}/audio/Coin_0")), "{m}");
        assert!(root.join(m).is_file());
        assert!(root.join(t["raw"].as_str().unwrap()).is_file());
    }
    // deterministic: same name + idea → same seed
    let again = mcp.tool("sfx_generate", json!({"preset": "coin", "variations": 1, "name": "Coin"}));
    assert_eq!(again["structuredContent"]["seed"], r["structuredContent"]["seed"]);
    let good = takes.iter().find(|t| t["gateWillPass"] == true).unwrap_or_else(|| panic!("no take passes the gate: {takes:?}"));
    let q = mcp.tool("submit_for_review", json!({"path": good["mastered"], "assetId": "coin"}));
    assert_eq!(q["structuredContent"]["queued"], true, "{q}");
    // UI presets master to the UI loudness target
    let ui = mcp.tool("sfx_generate", json!({"preset": "ui_confirm", "variations": 2}));
    assert_eq!(ui["structuredContent"]["kind"], "ui", "{ui}");
    assert_eq!(mcp.tool("sfx_generate", json!({"preset": "kaboom"}))["isError"], true);
    // other roles cannot synthesize
    let mut sys = Mcp::start(root, "unity-systems", idea);
    init(&mut sys);
    assert_eq!(sys.tool("sfx_generate", json!({"preset": "coin"}))["isError"], true);
}

fn png(path: &std::path::Path, w: u32, h: u32, rgba: [u8; 4]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbaImage::from_pixel(w, h, image::Rgba(rgba)).save(path).unwrap();
}

#[test]
fn sprite_tool_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let idea = "idea-0003-icons";
    let st = format!("_Staging/{idea}/sprites");
    png(&root.join(format!("{st}/coin.png")), 24, 24, [250, 200, 20, 255]);
    png(&root.join(format!("{st}/gem.png")), 16, 32, [40, 200, 250, 255]);
    let mut mcp = Mcp::start(root, "2d-ui-design", idea);
    init(&mut mcp);
    let r = mcp.tool("sprite_tool", json!({"op": "pack_atlas", "inputs": [format!("{st}/coin.png"), format!("{st}/gem.png")], "output": format!("{st}/icons.png")}));
    assert_eq!(r["isError"], false, "{r}");
    assert!(root.join(format!("{st}/icons.png")).is_file() && root.join(format!("{st}/icons.json")).is_file());
    assert_eq!(r["structuredContent"]["frames"].as_array().unwrap().len(), 2);
    let p = mcp.tool("sprite_tool", json!({"op": "pixelate", "input": format!("{st}/coin.png"), "params": {"factor": 4, "palette": ["#000000", "#FFFF00"]}}));
    assert_eq!(p["isError"], false, "{p}");
    assert_eq!(p["structuredContent"]["results"][0]["output"], format!("{st}/coin_px.png"));
    assert_eq!(p["structuredContent"]["results"][0]["result"]["width"], 6);
    let o = mcp.tool("sprite_tool", json!({"op": "outline", "input": format!("{st}/gem.png"), "params": {"thickness": 2, "color": "#101010"}}));
    assert_eq!(o["structuredContent"]["results"][0]["result"]["width"], 20, "{o}");
    // writes outside the role allowlist are refused
    let bad = mcp.tool("sprite_tool", json!({"op": "trim", "input": format!("{st}/gem.png"), "output": "Assets/_Project/UI/gem.png"}));
    assert_eq!(bad["isError"], true, "{bad}");
    assert_eq!(mcp.tool("sprite_tool", json!({"op": "trim", "input": "../../etc/passwd"}))["isError"], true);
}

#[test]
fn local_asset_library_fetch_with_credits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let idea = "idea-0004-camp";
    let packs = root.join("packs/kenney_survival-kit");
    std::fs::create_dir_all(packs.join("Models")).unwrap();
    std::fs::write(packs.join("Models/barrel.fbx"), b"fbx").unwrap();
    std::fs::write(packs.join("License.txt"), "License: (Creative Commons Zero, CC0)").unwrap();
    let cfg_dir = root.join(".cfg/gamedev-studio");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("config.toml"),
        format!("[asset_library]\nfolders = [{:?}]\ninclude_default_folders = false\nonline = false\n", root.join("packs").to_string_lossy()),
    )
    .unwrap();
    let mut mcp = Mcp::start(root, "3d-modeling", idea);
    init(&mut mcp);
    let r = mcp.tool("asset_library_search", json!({"query": "barrel", "source": "all"}));
    assert_eq!(r["isError"], false, "{r}");
    let sc = &r["structuredContent"];
    assert_eq!(sc["results"][0]["source"], "local", "{sc}");
    assert_eq!(sc["results"][0]["license"], "CC0 1.0");
    assert!(sc["errors"].as_array().unwrap().iter().any(|e| e.as_str().unwrap().contains("disabled")));
    let id = sc["results"][0]["id"].as_str().unwrap().to_owned();
    let f = mcp.tool("asset_library_fetch", json!({"source": "local", "id": id, "assetId": "barrel"}));
    assert_eq!(f["isError"], false, "{f}");
    assert_eq!(f["structuredContent"]["main"], format!("_Staging/{idea}/models/barrel.fbx"));
    assert!(root.join(format!("_Staging/{idea}/models/barrel.license.json")).is_file());
    let credits = std::fs::read_to_string(root.join("Docs/CREDITS.md")).unwrap();
    assert!(credits.contains("barrel") && credits.contains("CC0"), "{credits}");
    // online disabled, outside-root ids refused, QA cannot fetch
    assert_eq!(mcp.tool("asset_library_fetch", json!({"source": "polyhaven", "id": "ArmChair_01"}))["isError"], true);
    std::fs::write(root.join("secret.fbx"), b"x").unwrap();
    assert_eq!(mcp.tool("asset_library_fetch", json!({"source": "local", "id": root.join("secret.fbx").to_string_lossy()}))["isError"], true);
    let mut qa = Mcp::start(root, "qa-telemetry", idea);
    init(&mut qa);
    assert_eq!(qa.tool("asset_library_fetch", json!({"source": "local", "id": "x"}))["isError"], true);
}

/// Live network: `cargo test -p studio-mcp --test stdio -- --ignored polyhaven_fetch_live`
#[test]
#[ignore]
fn polyhaven_fetch_live() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let idea = "idea-0005-props";
    let mut mcp = Mcp::start(root, "3d-modeling", idea);
    init(&mut mcp);
    let r = mcp.tool("asset_library_search", json!({"query": "barrel", "source": "polyhaven", "type": "model", "limit": 3}));
    let hit = r["structuredContent"]["results"][0].clone();
    assert_eq!(hit["source"], "polyhaven", "{r}");
    let f = mcp.tool("asset_library_fetch", json!({"source": "polyhaven", "id": hit["id"], "resolution": "1k", "assetId": "barrel"}));
    assert_eq!(f["isError"], false, "{f}");
    let sc = &f["structuredContent"];
    let main = sc["main"].as_str().unwrap();
    assert!(main.ends_with(".fbx") && root.join(main).is_file(), "{sc}");
    assert!(sc["files"].as_array().unwrap().iter().any(|p| p.as_str().unwrap().contains("/textures/")));
    assert!(root.join(sc["licenseFile"].as_str().unwrap()).is_file());
    assert!(std::fs::read_to_string(root.join("Docs/CREDITS.md")).unwrap().contains("CC0"));
    // the fetched FBX loads in the studio's own mesh pipeline
    let audit = mcp.tool("mesh_budget_and_rig_auditor", json!({"path": main, "tier": "prop"}));
    assert_eq!(audit["isError"], false, "{audit}");
    // a texture set and an HDRI too
    let t = mcp.tool("asset_library_search", json!({"query": "planks", "source": "ambientcg", "type": "texture", "limit": 1}));
    let tid = t["structuredContent"]["results"][0]["id"].clone();
    let tf = mcp.tool("asset_library_fetch", json!({"source": "ambientcg", "id": tid}));
    assert_eq!(tf["isError"], false, "{tf}");
    let main_tex = tf["structuredContent"]["main"].as_str().unwrap().to_owned();
    let sub = mcp.tool("submit_for_review", json!({"path": main_tex, "assetId": "planks", "kind": "model"}));
    assert_eq!(sub["structuredContent"]["queued"], true, "{sub}");
}

#[test]
fn parallel_audio_worktrees_queue_and_correct_one_shared_filename_independently() {
    use studio_core::{
        db::{Db, ReviewStatus},
        review,
        roles::Role,
        worktree::{commit_all, git, WorktreeManager},
    };
    let dir = tempfile::tempdir().unwrap();
    let root = studio_core::guard::dunce_canonical(dir.path());
    git(&root, &["init", "-q", "-b", "main"]).unwrap();
    std::fs::write(
        root.join(".gitignore"),
        "/.gamedev-studio/\n/worktrees/\n/_Staging/\n",
    )
    .unwrap();
    commit_all(&root, "Audio review fixture").unwrap();
    let idea = "idea-0001-chime";
    let manager = WorktreeManager::new(&root);
    let db = Db::open(&root.join(".gamedev-studio/studio.db")).unwrap();
    let prepare = |task, duration| {
        let wt = manager
            .ensure_task(Role::AudioSound, idea, task)
            .unwrap()
            .path;
        let mut server = Mcp::start_in(&root, &wt, "audio-sound", idea);
        let input = format!("_Staging/{idea}/audio/chime.wav");
        std::fs::create_dir_all(wt.join(&input).parent().unwrap()).unwrap();
        write_sine(&wt.join(&input), 0.9, duration, 0.3);
        let result = server.tool("audio_batch_master", json!({"inputs":[input],"kind":"sfx"}));
        assert_eq!(result["isError"], false, "{result}");
        let output = result["structuredContent"]["results"][0]["output"]
            .as_str()
            .unwrap();
        let rel = std::path::Path::new(output)
            .strip_prefix(&wt)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        (server, wt, rel)
    };
    let (mut left, a, rel) = prepare("start", 1.0);
    let (mut right, b, other) = prepare("stop", 1.5);
    assert_eq!(rel, other);
    assert_ne!(left.child.id(), right.child.id());
    let submit = |server: &mut Mcp, asset: &str| {
        let result = server.tool("submit_for_review", json!({"path":rel,"assetId":asset}));
        assert_eq!(result["structuredContent"]["queued"], true, "{result}");
        result["structuredContent"]["reviewItemId"]
            .as_i64()
            .unwrap()
    };
    let (one, two) = std::thread::scope(|scope| {
        let first = scope.spawn(|| submit(&mut left, "start"));
        let second = submit(&mut right, "stop");
        (first.join().unwrap(), second)
    });
    let row = |id| db.review_item(id).unwrap().unwrap();
    assert_ne!(row(one).sha256, row(two).sha256);
    for (id, wt) in [(one, &a), (two, &b)] {
        let item = row(id);
        assert_eq!(item.status, ReviewStatus::Pending);
        assert_eq!(item.worktree, *wt);
        assert_eq!(item.revision, 1);
        assert_eq!(item.sha256, review::sha256_file(&wt.join(&rel)).unwrap());
    }
    let old_plan = review::import_plan(&row(one)).unwrap();
    review::send_back(&db, one, "Shorten the tone").unwrap();
    drop(left);
    let (mut replacement, tree, new_rel) = prepare("start", 0.7);
    assert_eq!((tree, new_rel), (a.clone(), rel.clone()));
    let corrected = submit(&mut replacement, "start");
    assert_eq!(row(one).status, ReviewStatus::Superseded);
    assert_eq!(row(corrected).revision, 2);
    assert_ne!(row(corrected).sha256, row(one).sha256);
    assert!(review::accept_compared(&db, corrected, &old_plan).is_err());
    let plan = review::import_plan(&row(corrected)).unwrap();
    let (item, dest) = review::accept_compared(&db, corrected, &plan).unwrap();
    let saved = review::ImportReceipt::read(&db, &item).unwrap().unwrap();
    assert_eq!(
        saved.commit,
        git(&a, &["rev-parse", "HEAD"]).unwrap().trim()
    );
    assert_eq!(
        saved.parent,
        git(&b, &["rev-parse", "HEAD"]).unwrap().trim()
    );
    assert_eq!(saved.sha256, review::sha256_file(&a.join(&dest)).unwrap());
    assert!(!b.join(dest).exists());
    assert_eq!(row(two).status, ReviewStatus::Pending);
    assert_eq!(row(two).sha256, review::sha256_file(&b.join(rel)).unwrap());
    assert!(review::accept_compared(&db, corrected, &plan).is_err());
}
