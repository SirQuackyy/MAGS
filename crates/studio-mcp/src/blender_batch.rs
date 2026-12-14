//! `blender_batch`: headless Blender recipes (no GUI, no add-on, no socket).
//!
//! Runs `blender -b --factory-startup --disable-autoexec --python-exit-code 1
//! --python <recipe.py> -- <args.json>` through `studio_proc` (CREATE_NO_WINDOW),
//! serialized with the same machine-wide lock as `blender_queue_lock`. The
//! recipe prints one `GDS_RESULT {json}` line. `--disable-autoexec` keeps
//! scripts embedded in downloaded `.blend` files from running.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

const COMMON: &str = include_str!("recipes/gds_common.py");

/// (name, script, default output extension)
pub const RECIPES: &[(&str, &str, &str)] = &[
    ("unity_fbx_export", include_str!("recipes/unity_fbx_export.py"), "fbx"),
    ("glb_to_fbx", include_str!("recipes/unity_fbx_export.py"), "fbx"),
    ("decimate_lods", include_str!("recipes/decimate_lods.py"), "fbx"),
    ("auto_uv", include_str!("recipes/auto_uv.py"), "fbx"),
    ("apply_transforms", include_str!("recipes/apply_transforms.py"), "fbx"),
    ("render_thumbnail", include_str!("recipes/render_thumbnail.py"), "png"),
    // driven by the `auto_rig` / `retarget` tools (gen/rig.rs), which build their bone maps
    ("auto_rig", include_str!("recipes/auto_rig.py"), "fbx"),
    ("retarget", include_str!("recipes/retarget.py"), "fbx"),
    // driven by `model_postprocess` / `model_from_image` (asset3d.rs)
    ("model_postprocess", include_str!("recipes/model_postprocess.py"), "fbx"),
    // driven by `fracture_mesh` (dressing_physics.rs): Voronoi/Cell Fracture chunks + a volume sidecar
    ("fracture", include_str!("recipes/fracture.py"), "fbx"),
];

pub const MODEL_INPUTS: &[&str] = &["fbx", "glb", "gltf", "obj", "blend", "dae"];

pub fn recipe(name: &str) -> Option<(String, &'static str)> {
    RECIPES.iter().find(|r| r.0 == name).map(|r| (format!("{COMMON}\n\n# ---- recipe: {name} ----\n{}", r.1), r.2))
}

/// Full argument list after the executable.
pub fn build_args(script: &Path, args_json: &Path) -> Vec<OsString> {
    let mut v: Vec<OsString> = ["-b", "--factory-startup", "--disable-autoexec", "--python-exit-code", "1", "--python"].iter().map(OsString::from).collect();
    v.push(script.as_os_str().to_owned());
    v.push("--".into());
    v.push(args_json.as_os_str().to_owned());
    v
}

/// Pull the recipe's `GDS_RESULT {json}` line out of Blender's chatty stdout.
pub fn parse_result(stdout: &str, stderr: &str, exit_ok: bool) -> Result<Value> {
    let line = stdout.lines().rev().find_map(|l| l.trim().strip_prefix("GDS_RESULT "));
    match line {
        Some(j) => {
            let v: Value = serde_json::from_str(j).context("recipe printed malformed JSON")?;
            if v["ok"] == json!(true) && exit_ok {
                Ok(v)
            } else {
                bail!("recipe failed: {}\n{}", v["error"].as_str().unwrap_or("unknown error"), v["trace"].as_str().unwrap_or(""))
            }
        }
        None => {
            let tail = |s: &str| s.lines().rev().take(25).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            bail!("Blender exited without a result.\nstdout:\n{}\nstderr:\n{}", tail(stdout), tail(stderr))
        }
    }
}

fn version_key(name: &str) -> Vec<u32> {
    name.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect()
}

/// Prefer the configured executable or bundle, then platform installations, then PATH.
pub fn resolve_blender(toolchain_toml: Option<&Path>, program_files: &[PathBuf]) -> Option<PathBuf> {
    if let Some(p) = toolchain_toml.and_then(|t| std::fs::read_to_string(t).ok()).and_then(|s| s.parse::<toml::Table>().ok()).and_then(|t| {
        t.get("paths").and_then(|p| p.get("blender")).and_then(|b| b.as_str()).map(PathBuf::from)
    }) {
        let p = if p.is_dir() && p.extension().is_some_and(|e| e == "app") {
            p.join("Contents/MacOS/Blender")
        } else { p };
        return p.is_file().then_some(p);
    }
    let mut found: Vec<(Vec<u32>, PathBuf)> = vec![];
    for pf in program_files {
        for entry in std::fs::read_dir(pf).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if (name == "Blender.app" || name.starts_with("Blender ")) && name.ends_with(".app") {
                let exe = entry.path().join("Contents/MacOS/Blender");
                if exe.is_file() { found.push((version_key(&name), exe)); }
            }
        }
        let base = pf.join("Blender Foundation");
        for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            let exe = e.path().join(if cfg!(windows) { "blender.exe" } else { "blender" });
            if exe.is_file() {
                found.push((version_key(&e.file_name().to_string_lossy()), exe));
            }
        }
    }
    found.sort();
    if let Some((_, p)) = found.pop() {
        return Some(p);
    }
    which::which(if cfg!(windows) { "blender.exe" } else { "blender" }).ok()
}

pub fn default_program_files() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut dirs = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::var_os("HOME") { dirs.push(PathBuf::from(home).join("Applications")); }
        dirs
    }
    #[cfg(not(target_os = "macos"))]
    ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect()
}

/// Run one recipe. `args` must already contain absolute `input`/`output` paths.
pub async fn run(blender: &Path, name: &str, args: &Value, timeout: Duration) -> Result<Value> {
    let (script, _) = recipe(name).with_context(|| format!("unknown recipe `{name}`; available: {}", RECIPES.iter().map(|r| r.0).collect::<Vec<_>>().join(", ")))?;
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("gds-blender-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let script_path = dir.join(format!("{name}.py"));
    let args_path = dir.join("args.json");
    std::fs::write(&script_path, script)?;
    std::fs::write(&args_path, serde_json::to_vec(args)?)?;
    let _machine = crate::blender::MachineLock::acquire(Duration::from_secs(900)).await?;
    let mut cmd = studio_proc::tokio_command(blender);
    crate::blender::remove_provider_keys(&mut cmd);
    cmd.args(build_args(&script_path, &args_path)).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let out = tokio::time::timeout(timeout, cmd.output()).await;
    let _ = std::fs::remove_dir_all(&dir);
    let out = out
        .map_err(|_| anyhow::anyhow!("Blender recipe `{name}` timed out after {}s (process killed)", timeout.as_secs()))?
        .with_context(|| format!("starting {}", blender.display()))?;
    let mut v = parse_result(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr), out.status.success())?;
    v["recipe"] = json!(name);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_and_recipes() {
        let a = build_args(Path::new("/t/r.py"), Path::new("/t/args.json"));
        let s: Vec<String> = a.iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert_eq!(s, ["-b", "--factory-startup", "--disable-autoexec", "--python-exit-code", "1", "--python", "/t/r.py", "--", "/t/args.json"]);
        for (name, _, _) in RECIPES {
            let (src, _) = recipe(name).unwrap();
            assert!(src.contains("def gds_result") && src.trim_end().ends_with("run(main)"), "{name}");
        }
        assert!(recipe("rm_rf").is_none());
    }

    #[test]
    fn result_parsing() {
        let out = "Blender 4.2.3\nRead prefs\nGDS_RESULT {\"ok\": true, \"output\": \"/x/SM_A.fbx\", \"triangles\": 120, \"warnings\": []}\nBlender quit\n";
        let v = parse_result(out, "", true).unwrap();
        assert_eq!(v["triangles"], 120);
        let bad = "GDS_RESULT {\"ok\": false, \"error\": \"no meshes in x.fbx\", \"trace\": \"Traceback...\"}\n";
        let e = parse_result(bad, "", false).unwrap_err().to_string();
        assert!(e.contains("no meshes"), "{e}");
        let e = parse_result("Segmentation fault\n", "Error: EXCEPTION_ACCESS_VIOLATION", false).unwrap_err().to_string();
        assert!(e.contains("without a result") && e.contains("ACCESS_VIOLATION"));
        assert!(parse_result("GDS_RESULT {nope", "", true).is_err());
    }

    #[test]
    fn resolves_macos_app_and_override() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Blender.app");
        let exe = app.join("Contents/MacOS/Blender");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(resolve_blender(None, &[root.path().to_owned()]), Some(exe.clone()));
        let tc = root.path().join("toolchain.toml");
        std::fs::write(&tc, format!("[paths]\nblender = {:?}\n", app.to_string_lossy())).unwrap();
        assert_eq!(resolve_blender(Some(&tc), &[]), Some(exe));
    }

    #[test]
    fn resolves_blender_from_toolchain_and_program_files() {
        let d = tempfile::tempdir().unwrap();
        let exe = if cfg!(windows) { "blender.exe" } else { "blender" };
        for v in ["Blender 3.6", "Blender 4.10", "Blender 4.2"] {
            std::fs::create_dir_all(d.path().join("Blender Foundation").join(v)).unwrap();
            std::fs::write(d.path().join("Blender Foundation").join(v).join(exe), b"").unwrap();
        }
        let found = resolve_blender(None, &[d.path().to_path_buf()]).unwrap();
        assert!(found.to_string_lossy().contains("Blender 4.10"), "{found:?}");
        let custom = d.path().join("custom-blender");
        std::fs::write(&custom, b"").unwrap();
        let tc = d.path().join("toolchain.toml");
        std::fs::write(&tc, format!("[paths]\nblender = {:?}\n", custom.to_string_lossy())).unwrap();
        assert_eq!(resolve_blender(Some(&tc), &[d.path().to_path_buf()]).unwrap(), custom);
        std::fs::write(&tc, "[paths]\nblender = \"/does/not/exist\"\n").unwrap();
        assert!(resolve_blender(Some(&tc), &[]).is_none(), "an explicit override that is missing is not silently replaced");
    }

    /// The recipes run inside Blender's Python 3.11; keep them parseable by any Python ≥ 3.7.
    #[test]
    fn recipes_are_valid_python() {
        let Ok(py) = which::which("python3") else { return };
        let d = tempfile::tempdir().unwrap();
        for (name, _, _) in RECIPES {
            let p = d.path().join(format!("{name}.py"));
            std::fs::write(&p, recipe(name).unwrap().0).unwrap();
            let out = studio_proc::std_command(&py).args(["-I", "-m", "py_compile"]).arg(&p).output().unwrap();
            assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }

    /// A fake `blender` that runs the recipe preamble far enough to print a result proves the
    /// args-file plumbing end to end (the real Blender path is not exercised here).
    #[cfg(unix)]
    #[tokio::test]
    async fn runs_a_fake_blender() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("blender");
        std::fs::write(
            &fake,
            "#!/bin/sh\n# last arg is the args.json path\nfor a; do last=$a; done\necho \"Blender 4.2 (fake)\"\necho \"GDS_RESULT {\\\"ok\\\": true, \\\"args\\\": $(cat \"$last\")}\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test thread may fork while our write fd is still open, so exec can briefly fail
        // with ETXTBSY ("Text file busy") on Linux — retry that case only.
        let mut attempt = 0;
        let v = loop {
            match run(&fake, "render_thumbnail", &json!({"input": "/a.glb", "output": "/b.png"}), Duration::from_secs(20)).await {
                Err(e) if attempt < 50 && format!("{e:#}").contains("Text file busy") => {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                r => break r.unwrap(),
            }
        };
        assert_eq!(v["args"]["input"], "/a.glb");
        assert_eq!(v["recipe"], "render_thumbnail");
        assert!(run(&fake, "nope", &json!({}), Duration::from_secs(5)).await.is_err());
    }
}
