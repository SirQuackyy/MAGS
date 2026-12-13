//! Per-project capabilities in the app: the consent plan, the idempotent bootstrapper
//! (`bootstrap_capabilities`) that runs on project open and on every toggle, and status.
//!
//! Offline work (skills sync, GLOBAL_RULES block, Unity packages) always runs for the enabled
//! capabilities. Anything that downloads or runs third-party code on this machine runs only
//! for capabilities in `StudioConfig::capability_consent` — granted once by "Enable & install".

use super::Backend;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::capabilities::{self as caps, Capability, ProjectCapabilities, ToolNeed, CATALOG};
use studio_core::events::{Level, StudioEvent};
use studio_core::unity::{CallOptions, UnityBridge};

/// One line of the consent dialog / status list.
#[derive(Debug, Clone)]
pub struct PlanItem {
    pub kind: &'static str,
    pub label: String,
    pub detail: String,
    pub done: bool,
}

const TREE_MARKER: &str = ".studio-tree.sha256";

/// Search PATH plus the places winget / installers put these tools.
pub fn find_exe(exe: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.is_file())) {
        return Some(p);
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = vec![];
    // macOS GUI apps don't inherit the shell PATH: Homebrew (arm64 / Intel), cargo, pipx/uv.
    if cfg!(target_os = "macos") {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
        if let Some(h) = env("HOME") {
            dirs.push(h.join(".cargo/bin"));
            dirs.push(h.join(".local/bin"));
        }
    }
    if let Some(l) = env("LOCALAPPDATA") {
        dirs.push(l.join("Microsoft").join("WinGet").join("Links"));
    }
    for pf in [env("ProgramFiles"), env("ProgramFiles(x86)")].into_iter().flatten() {
        dirs.push(pf.join("nodejs"));
        dirs.push(pf.join("CMake").join("bin"));
        if let Ok(rd) = std::fs::read_dir(&pf) {
            dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("ImageMagick"))));
        }
    }
    dirs.into_iter().map(|d| d.join(exe)).find(|p| p.is_file())
}

/// A system tool on this machine: PATH / package-manager dirs, then its macOS app bundle.
pub fn find_tool(t: &caps::SystemTool) -> Option<PathBuf> {
    if std::ptr::eq(t, &caps::GODOT) {
        return find_godot();
    }
    find_exe(&t.exe_name()).or_else(|| t.mac_app_exe.map(PathBuf::from).filter(|p| cfg!(target_os = "macos") && p.is_file()))
}

/// Godot 4: winget installs a portable `Godot_v4.x-stable_win64.exe` (no `godot.exe`);
/// the Homebrew cask installs /Applications/Godot.app.
pub fn find_godot() -> Option<PathBuf> {
    if let Some(p) = find_exe("godot.exe").or_else(|| find_exe("godot")) {
        return Some(p);
    }
    if cfg!(target_os = "macos") {
        return caps::GODOT.mac_app_exe.map(PathBuf::from).filter(|p| p.is_file());
    }
    let pkgs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Microsoft").join("WinGet").join("Packages");
    let mut found = vec![];
    for e in std::fs::read_dir(pkgs).ok()?.flatten() {
        if !e.file_name().to_string_lossy().starts_with("GodotEngine.GodotEngine") {
            continue;
        }
        for f in walk_files(&e.path(), 2) {
            let n = f.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
            if n.starts_with("godot_v4") && n.ends_with(".exe") && !n.contains("console") {
                found.push(f);
            }
        }
    }
    found.sort();
    found.pop()
}

fn walk_files(dir: &Path, depth: u32) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth > 0 {
                out.extend(walk_files(&p, depth - 1));
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    out
}

fn effekseer_setup_done() -> bool {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).is_some_and(|h| h.join(".cache").join("effekseer-vfx").is_dir())
}

fn tree_installed(t: &caps::RemoteTree) -> bool {
    caps::remote_tree_dir(t).and_then(|d| std::fs::read_to_string(d.join(TREE_MARKER)).ok()).is_some_and(|h| h.trim() == t.tree_sha256)
}

fn skill_cache_dir(r: &caps::RemoteSkill) -> Option<PathBuf> {
    studio_core::config::studio_data_dir().map(|d| d.join("cache").join("skills").join(format!("{}-{}", r.name, &r.commit[..12])))
}

fn downloads_dir() -> PathBuf {
    studio_core::config::studio_data_dir().map(|d| d.join("downloads")).unwrap_or_else(std::env::temp_dir)
}

/// A capability path option: machine config first, then a value someone put in project.toml.
pub fn machine_path(cfg: &studio_core::config::StudioConfig, cap: &str, key: &str, set: &caps::CapabilitySettings) -> Option<PathBuf> {
    cfg.capability_paths.get(&format!("{cap}.{key}")).cloned().or_else(|| set.str_opt(key).map(PathBuf::from)).filter(|p| p.is_file())
}

fn tool_done(cfg: &studio_core::config::StudioConfig, c: &Capability, set: &caps::CapabilitySettings, t: &ToolNeed) -> bool {
    match t {
        ToolNeed::Download(d) => d.host().is_some_and(|d| caps::tools_bin_dir().is_some_and(|b| b.join(d.exe).is_file())),
        ToolNeed::System(t) => find_tool(t).is_some(),
        ToolNeed::UserExe { option, .. } => machine_path(cfg, c.id, option, set).is_some(),
        ToolNeed::PythonOrUv => find_exe("uv.exe").or_else(|| find_exe("uv")).or_else(|| find_exe("py.exe")).or_else(|| find_exe("python3")).is_some(),
        ToolNeed::SkillSetup { .. } => effekseer_setup_done(),
        ToolNeed::RemoteTree(t) => tree_installed(t),
        ToolNeed::SourceBuild(b) => machine_path(cfg, c.id, b.option, set).is_some() || caps::source_build_exe(b).is_some_and(|p| p.is_file()),
        ToolNeed::Bundle(b) => caps::bundle_exe(b).is_some_and(|p| p.is_file()),
    }
}

/// winget (Windows) / Homebrew (macOS) install recipe for a system tool.
fn system_recipe(t: &caps::SystemTool) -> Option<toolchain_manager::InstallRecipe> {
    let pkg = toolchain_manager::SystemPackage { winget: t.winget, brew_formula: t.brew_formula, brew_cask: t.brew_cask };
    toolchain_manager::system_package_recipe(t.exe, t.title, &pkg, toolchain_manager::Platform::current())
}

impl Backend {
    fn editor_info(&self) -> (Option<PathBuf>, Option<String>, std::collections::BTreeMap<String, String>) {
        let exe = self.config().unity.editor_path.clone().filter(|p| p.is_file());
        let ver = exe.as_deref().and_then(toolchain_manager::editor_version_from_path);
        let bundled = exe.as_deref().map(toolchain_manager::editor_bundled_packages).unwrap_or_default();
        (exe, ver, bundled)
    }

    /// What enabling `id` will add/install on this machine and project (shown before consent).
    pub fn capability_plan(&self, root: &Path, id: &str) -> Vec<PlanItem> {
        let Some(c) = caps::capability(id) else { return vec![] };
        let mut pc = ProjectCapabilities::load(root).unwrap_or_default();
        pc.set_enabled(id, true);
        let set = pc.settings(id);
        let (_, ver, bundled) = self.editor_info();
        let manifest = std::fs::read_to_string(root.join("Packages/manifest.json")).unwrap_or_default();
        let single = ProjectCapabilities { capabilities: [(id.to_owned(), set.clone())].into(), ..Default::default() };
        let mut items = vec![];
        for p in caps::package_requirements(&single, ver.as_deref(), &bundled) {
            if cfg!(all(target_os = "macos", target_arch = "aarch64")) && p.name == "com.seep.jolt" {
                let done = manifest.contains(caps::JOLT_ARCHIVE) && root.join("Packages").join(caps::JOLT_ARCHIVE).is_file();
                items.push(PlanItem { kind: "Unity package", label: p.name, detail: "Universal Mac plug-in for Jolt 0.6.0. Adds a local package and replaces the default Intel-only pin. Custom pins are left untouched.".into(), done });
                continue;
            }
            let done = caps::missing_packages(&manifest, std::slice::from_ref(&p)).map(|m| m.is_empty()).unwrap_or(false);
            items.push(PlanItem { kind: "Unity package", label: p.name.clone(), detail: format!("{} — {}", p.spec, p.why), done });
        }
        let store = self.skill_store();
        let cfg = self.config();
        for s in c.skills {
            let done = caps::skill_md(root, &store, s).is_some();
            let detail = match caps::remote_skill(s) {
                Some(r) => format!("third-party skill {}@{} ({}, content-pinned) — {} · stored once per machine", r.repo, &r.commit[..7], r.license, r.runs),
                None => "bundled with the studio · stored once per machine, switched on per project".into(),
            };
            items.push(PlanItem { kind: "Agent skill", label: s.to_string(), detail, done });
        }
        for t in c.tools {
            let done = tool_done(&cfg, c, &set, t);
            let (kind, label, detail) = match t {
                ToolNeed::Download(d) => match d.host() {
                    Some(d) => ("Download", format!("{} {}", d.name, d.version), format!("{} (SHA-256 {}…, {}) → the studio's bin folder (shared by all projects)", d.url, &d.sha256[..12], d.license)),
                    None => ("Not available", "this tool".into(), "no build for this platform".into()),
                },
                ToolNeed::System(t) => ("Install", t.title.to_string(), t.install_hint()),
                ToolNeed::UserExe { title, get_it, .. } => ("You provide", title.to_string(), format!("set the path in the capability options ({get_it})")),
                ToolNeed::PythonOrUv => ("Install", "uv (Python runner)".into(), format!("{}, unless Python 3.11+/uv is already installed", caps::UV.install_hint())),
                ToolNeed::SkillSetup { title, windows_script, unix_script, skill } => (
                    "Run",
                    title.to_string(),
                    if cfg!(windows) { format!("powershell -File <skill store>/{skill}/{windows_script}") } else { format!("/bin/sh <skill store>/{skill}/{unix_script}") },
                ),
                ToolNeed::RemoteTree(r) => (
                    "Download",
                    format!("{} library", r.name),
                    format!("github.com/{}@{} ({}, content-pinned) → the studio's tools folder: {} (env {})", r.repo, &r.commit[..7], r.license, r.dir_name(), r.env),
                ),
                ToolNeed::SourceBuild(b) => (
                    "Build from source",
                    b.title.to_string(),
                    format!("{} {} @ {} + Skia (SHA-256 {}…); needs {}; ~{} min. {}", b.git_url, b.tag, &b.commit[..7], &b.dep_sha256[..12], b.needs.join(", "), b.minutes, b.license_note),
                ),
                ToolNeed::Bundle(b) => match b.host() {
                    Some(z) => (
                        "Download",
                        format!("{} {}", b.title, b.version),
                        format!("{} (SHA-256 {}…, {} MB, {}) → the studio's tools folder {} (shared by all projects; env {})", z.url, &z.sha256[..12], z.bytes >> 20, b.license, b.dir, b.env),
                    ),
                    None => ("Not available", b.title.to_string(), "no build for this platform".into()),
                },
            };
            items.push(PlanItem { kind, label, detail, done });
        }
        items
    }

    /// Turn a capability on/off for the project. `consent` = the user confirmed the plan.
    pub fn set_capability(self: &Arc<Self>, root: PathBuf, id: &str, on: bool, consent: bool) {
        let this = self.clone();
        let id = id.to_owned();
        self.spawn("capabilities", async move {
            let mut pc = ProjectCapabilities::load(&root)?;
            pc.set_enabled(&id, on);
            pc.save(&root)?;
            if on && consent {
                let mut cfg = this.config();
                if cfg.capability_consent.insert(id.clone()) {
                    this.save_config(cfg);
                }
            }
            this.log(Level::Info, "capabilities", format!("{id} {}", if on { "enabled" } else { "disabled" }));
            this.bootstrap_capabilities(&root).await
        });
    }

    pub fn set_capability_option(self: &Arc<Self>, root: PathBuf, id: &str, key: &str, value: toml::Value) {
        let this = self.clone();
        let (id, key) = (id.to_owned(), key.to_owned());
        self.spawn("capabilities", async move {
            let mut pc = ProjectCapabilities::load(&root)?;
            pc.set_option(&id, &key, value);
            pc.save(&root)?;
            this.bootstrap_capabilities(&root).await
        });
    }

    pub fn sync_capabilities(self: &Arc<Self>, root: PathBuf) {
        let this = self.clone();
        self.spawn("capabilities", async move { this.bootstrap_capabilities(&root).await });
    }

    /// The machine-wide skill store (shared by every project).
    pub fn skill_store(&self) -> PathBuf {
        self.studio().map(|s| s.skill_store()).unwrap_or_else(caps::skill_store)
    }

    /// Remember a machine-specific tool path for a capability (shared by all projects).
    pub fn set_machine_path(self: &Arc<Self>, root: PathBuf, cap: &str, key: &str, path: PathBuf) {
        let mut cfg = self.config();
        cfg.capability_paths.insert(format!("{cap}.{key}"), path);
        self.save_config(cfg);
        self.sync_capabilities(root);
    }

    /// Idempotent: skills, rules, packages, then (consented) tools. Safe to run on every open.
    /// Tools and skills live once per machine; a project that enables an already-installed
    /// capability only switches it on (nothing is downloaded or installed again).
    pub async fn bootstrap_capabilities(&self, root: &Path) -> Result<()> {
        if !root.join(".gamedev-agent").is_dir() {
            return Ok(()); // not initialized yet
        }
        let pc = ProjectCapabilities::load(root)?;
        let store = self.skill_store();
        // 1. skills (shared store) + rules block
        let rep = caps::sync_skills(root, &store, &pc)?;
        if !rep.stored.is_empty() {
            self.log(Level::Info, "skills", format!("added to this machine's skill store: {}", rep.stored.join(", ")));
        }
        if !rep.reused.is_empty() {
            self.log(Level::Debug, "skills", format!("switched on (already on this machine): {}", rep.reused.join(", ")));
        }
        if !rep.removed.is_empty() {
            self.log(Level::Info, "skills", format!("removed old per-project copies (now shared): {}", rep.removed.join(", ")));
        }
        if !rep.kept_modified.is_empty() {
            self.log(Level::Warn, "skills", format!("using your edited project copies: {}", rep.kept_modified.join(", ")));
        }
        if caps::write_rules_block(root, &pc)? {
            self.log(Level::Info, "capabilities", "updated the Active Project Capabilities block in GLOBAL_RULES.md");
        }
        // 2. Unity packages (the only per-project install: Unity needs them inside the project)
        self.capability_packages(root, &pc).await?;
        // 3. machine installs for consented capabilities that are not on this machine yet
        let cfg = self.config();
        let consent = cfg.capability_consent.clone();
        enum After {
            TreeMarker(PathBuf, &'static str),
            MachinePath(String, PathBuf),
        }
        let mut recipes: Vec<(toolchain_manager::InstallRecipe, Option<After>)> = vec![];
        for r in rep.needs_download.iter().filter_map(|n| caps::remote_skill(n)) {
            let Some(cap) = CATALOG.iter().find(|c| c.skills.contains(&r.name)) else { continue };
            if !consent.contains(cap.id) {
                continue;
            }
            let Some(cache) = skill_cache_dir(r) else { continue };
            if !caps::read_tree(&cache).map(|f| toolchain_manager::tree_hash(&f) == r.tree_sha256).unwrap_or(false) {
                recipes.push((toolchain_manager::verified_tree_recipe(&format!("skill-{}", r.name), &format!("Skill {} ({}@{})", r.name, r.repo, &r.commit[..7]), &r.archive_url(), r.subdir, &[], r.tree_sha256, &cache), None));
            }
        }
        for c in pc.enabled() {
            if !consent.contains(c.id) {
                continue;
            }
            let set = pc.settings(c.id);
            if !set.auto_install {
                continue;
            }
            for t in c.tools {
                if tool_done(&cfg, c, &set, t) {
                    continue; // already on this machine — reused
                }
                match t {
                    ToolNeed::Download(d) => {
                        let Some(d) = d.host() else {
                            self.log(Level::Warn, "capabilities", format!("{}: no build of this tool for this platform", c.title));
                            continue;
                        };
                        let bin = caps::tools_bin_dir().context("no studio data dir")?;
                        recipes.push((toolchain_manager::pinned_zip_tool_recipe(d.name, &format!("{} {}", d.name, d.version), d.url, d.sha256, d.member, &downloads_dir(), &bin), None));
                    }
                    ToolNeed::System(t) => match system_recipe(t) {
                        Some(r) => recipes.push((r, None)),
                        None => self.log(Level::Warn, "capabilities", format!("{}: install {} yourself ({})", c.title, t.title, t.install_hint())),
                    },
                    ToolNeed::PythonOrUv => {
                        if let Some(r) = system_recipe(&caps::UV) {
                            recipes.push((r, None));
                        }
                    }
                    ToolNeed::SkillSetup { .. } => {} // after the skill itself is in the store (below)
                    ToolNeed::RemoteTree(r) => {
                        let dest = caps::remote_tree_dir(r).context("no studio data dir")?;
                        let rec = toolchain_manager::verified_tree_recipe(r.name, &format!("{} library ({}@{})", r.name, r.repo, &r.commit[..7]), &r.archive_url(), "", r.include, r.tree_sha256, &dest);
                        recipes.push((rec, Some(After::TreeMarker(dest, r.tree_sha256))));
                    }
                    ToolNeed::SourceBuild(b) => {
                        let build_root = caps::build_dir().context("no studio data dir")?;
                        // VsDevCmd.bat on Windows, the macOS SDK (xcrun) on macOS
                        let vs = toolchain_manager::find_build_toolchain();
                        let spec = toolchain_manager::SourceBuildSpec {
                            tool_id: b.name,
                            title: b.title,
                            git_url: b.git_url,
                            tag: b.tag,
                            commit: b.commit,
                            dep_url: b.dep_url,
                            dep_sha256: b.dep_sha256,
                            build_root: &build_root,
                            downloads: &downloads_dir(),
                            vs_dev_cmd: vs.as_deref(),
                            have_cmake: find_exe("cmake.exe").or_else(|| find_exe("cmake")).is_some(),
                            have_ninja: find_exe("ninja.exe").or_else(|| find_exe("ninja")).is_some(),
                        };
                        let (rec, exe) = toolchain_manager::aseprite_build_recipe(&spec);
                        recipes.push((rec, Some(After::MachinePath(format!("{}.{}", c.id, b.option), exe))));
                    }
                    ToolNeed::UserExe { title, .. } => self.log(Level::Warn, "capabilities", format!("{}: {title} — set its path in Settings → Capabilities", c.title)),
                    ToolNeed::Bundle(b) => {
                        let (Some(z), Some(dest)) = (b.host(), caps::bundle_dir(b)) else {
                            self.log(Level::Warn, "capabilities", format!("{}: no build of {} for this platform", c.title, b.title));
                            continue;
                        };
                        recipes.push((toolchain_manager::pinned_bundle_recipe(b.name, &format!("{} {} ({})", b.title, b.version, b.license), z.url, z.sha256, z.include, &downloads_dir(), &dest), None));
                    }
                }
            }
        }
        let pending = recipes.len();
        for (recipe, after) in recipes {
            self.log(Level::Info, "capabilities", format!("installing (once for this machine): {}", recipe.title));
            let tx = self.tx.clone();
            let sink = toolchain_manager::ProgressSink::new(move |p| {
                if let toolchain_manager::InstallProgress::StepStarted { step, total, description } = &p {
                    let _ = tx.try_send(StudioEvent::log(Level::Info, "install", format!("[{}/{total}] {description}", step + 1)));
                }
            });
            match toolchain_manager::install(&recipe, &sink).await {
                Ok(log) if log.success => {
                    match after {
                        Some(After::TreeMarker(dir, hash)) => {
                            let _ = std::fs::write(dir.join(TREE_MARKER), hash);
                        }
                        Some(After::MachinePath(key, exe)) if exe.is_file() => {
                            let mut cfg = self.config();
                            cfg.capability_paths.insert(key, exe);
                            self.save_config(cfg);
                        }
                        _ => {}
                    }
                    self.log(Level::Info, "capabilities", format!("done: {}", recipe.title));
                }
                Ok(log) => {
                    let why = log.steps.iter().rev().find(|s| !s.success).and_then(|s| s.message.clone()).unwrap_or_default();
                    self.log(Level::Error, "capabilities", format!("{} failed: {why}", recipe.title));
                }
                Err(e) => self.log(Level::Error, "capabilities", format!("{} failed: {e:#}", recipe.title)),
            }
        }
        // downloaded third-party skills → verify again and put them into the shared store
        for r in rep.needs_download.iter().filter_map(|n| caps::remote_skill(n)) {
            let (Some(cache), Some(cap)) = (skill_cache_dir(r), CATALOG.iter().find(|c| c.skills.contains(&r.name))) else { continue };
            if !consent.contains(cap.id) || caps::store_has(&store, r.name) {
                continue;
            }
            if let Ok(files) = caps::read_tree(&cache) {
                if !files.is_empty() {
                    caps::install_remote_skill(&store, r, cap.id, files)?;
                    self.log(Level::Info, "skills", format!("added {} ({}@{}, content verified) to this machine's skill store", r.name, r.repo, &r.commit[..7]));
                }
            }
        }
        // skill-provided setups (e.g. effekseer-vfx's toolchain) — also once per machine
        let cfg = self.config();
        for c in pc.enabled().iter().filter(|c| consent.contains(c.id)) {
            for t in c.tools {
                if let ToolNeed::SkillSetup { skill, windows_script, unix_script, title } = t {
                    if tool_done(&cfg, c, &pc.settings(c.id), t) {
                        continue;
                    }
                    let Some(md) = caps::skill_md(root, &store, skill) else { continue };
                    let script = md.parent().unwrap().join(if cfg!(windows) { windows_script } else { unix_script });
                    if script.is_file() {
                        // PowerShell for .ps1, /bin/bash for .sh
                        let recipe = toolchain_manager::skill_setup_recipe(&format!("{skill}-setup"), title, &script, root);
                        match toolchain_manager::install(&recipe, &toolchain_manager::ProgressSink::default()).await {
                            Ok(l) if l.success => self.log(Level::Info, "capabilities", format!("done: {title}")),
                            Ok(_) | Err(_) => self.log(Level::Error, "capabilities", format!("{title} failed — run it again from Settings → Capabilities")),
                        }
                    }
                }
            }
        }
        for c in pc.enabled().iter().filter(|c| !consent.contains(c.id)) {
            if c.tools.iter().any(|t| !tool_done(&cfg, c, &pc.settings(c.id), t)) || c.skills.iter().any(|s| caps::skill_md(root, &store, s).is_none()) {
                self.log(Level::Warn, "capabilities", format!("{} is enabled in this project but not installed on this machine — Settings → Capabilities → Enable & install", c.title));
            }
        }
        // 4. agents: tool PATH/env, then restart app-server when idle so it takes effect
        self.apply_capability_env(root, &pc).await;
        if pending > 0 {
            let _ = self.tx.try_send(StudioEvent::Toast { title: "Capabilities ready".into(), body: format!("{pending} install step(s) finished — see the log") });
        }
        let _ = self.tx.try_send(StudioEvent::SetupChanged);
        Ok(())
    }

    pub(super) async fn capability_packages(&self, root: &Path, pc: &ProjectCapabilities) -> Result<()> {
        let manifest_path = root.join("Packages/manifest.json");
        let Ok(manifest) = std::fs::read_to_string(&manifest_path) else { return Ok(()) };
        let (editor, ver, bundled) = self.editor_info();
        let mut requirements = caps::package_requirements(pc, ver.as_deref(), &bundled);
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) && requirements.iter().any(|r| r.name == "com.seep.jolt") {
            // Never fall back to the Intel-only raw package on Apple Silicon.
            requirements.retain(|r| r.name != "com.seep.jolt");
            if self.config().capability_consent.contains("jolt") {
                let archive = std::env::current_exe()?.parent().and_then(Path::parent)
                    .context("cannot locate MAGS.app resources")?.join("Resources").join(caps::JOLT_ARCHIVE);
                match caps::install_mac_jolt(root, &archive, &manifest) {
                    Ok(true) => self.log(Level::Info, "packages", "Installed universal Jolt. Save point to share the package and manifest with agents."),
                    Ok(false) => {}
                    Err(e) => self.log(Level::Error, "packages", format!("Apple Silicon Jolt: {e:#}")),
                }
            }
        }
        let manifest = std::fs::read_to_string(&manifest_path)?;
        let missing = caps::missing_packages(&manifest, &requirements)?;
        if missing.is_empty() {
            return Ok(());
        }
        let bridge = UnityBridge::new(root, editor);
        if bridge.is_online() {
            // through the Package Manager so Unity resolves them right away
            let opts = CallOptions { timeout: std::time::Duration::from_secs(600), role: "studio".into(), allow_batch: false };
            for p in &missing {
                let args = if p.spec.contains("://") { serde_json::json!({ "name": p.spec }) } else { serde_json::json!({ "name": p.name, "version": p.spec }) };
                match bridge.call("package_add", args, &opts).await.and_then(|r| r.into_result()) {
                    Ok(_) => self.log(Level::Info, "packages", format!("added {} ({})", p.name, p.spec)),
                    Err(e) => self.log(Level::Error, "packages", format!("{}: {e:#}", p.name)),
                }
            }
        } else {
            let add: Vec<(String, String)> = missing.iter().map(|p| (p.name.clone(), p.spec.clone())).collect();
            let patched = toolchain_manager::manifest_add_dependencies(&manifest, &add)?;
            std::fs::write(&manifest_path, patched)?;
            self.log(
                Level::Info,
                "packages",
                format!("added to Packages/manifest.json: {} — Unity resolves them when it next opens; Save point so agent worktrees get them", add.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")),
            );
        }
        Ok(())
    }

    async fn apply_capability_env(&self, _root: &Path, pc: &ProjectCapabilities) {
        let Some(studio) = self.studio() else { return };
        let cfg = self.config();
        let mut exes = vec![];
        let mut vars = vec![];
        for c in pc.enabled() {
            for t in c.tools {
                match t {
                    ToolNeed::System(t) => {
                        if let Some(p) = find_tool(t) {
                            if std::ptr::eq(*t, &caps::GODOT) {
                                vars.push(("GODOT".to_owned(), p.to_string_lossy().into_owned()));
                            }
                            exes.push(p);
                        }
                    }
                    ToolNeed::PythonOrUv => exes.extend(find_exe("uv.exe").or_else(|| find_exe("uv")).or_else(|| find_exe("py.exe")).or_else(|| find_exe("python3"))),
                    ToolNeed::UserExe { option, .. } => exes.extend(machine_path(&cfg, c.id, option, &pc.settings(c.id))),
                    ToolNeed::SourceBuild(b) => exes.extend(machine_path(&cfg, c.id, b.option, &pc.settings(c.id)).or_else(|| caps::source_build_exe(b).filter(|p| p.is_file()))),
                    _ => {}
                }
            }
        }
        studio.set_tool_env(exes, vars);
        if studio.recycle_server_if_idle().await {
            self.log(Level::Debug, "capabilities", "agent runtime restarted with the new tools and skills");
        } else {
            self.log(Level::Info, "capabilities", "new tools/skills apply to agents once the running tasks finish");
        }
    }

    /// For the Settings drawer: (capability, enabled, consented, plan with done flags).
    pub fn capability_status(&self, root: &Path) -> Vec<(&'static Capability, bool, bool, Vec<PlanItem>)> {
        let pc = ProjectCapabilities::load(root).unwrap_or_default();
        let consent = self.config().capability_consent;
        CATALOG.iter().map(|c| (c, pc.is_enabled(c.id), consent.contains(c.id), if pc.is_enabled(c.id) { self.capability_plan(root, c.id) } else { vec![] })).collect()
    }
}
