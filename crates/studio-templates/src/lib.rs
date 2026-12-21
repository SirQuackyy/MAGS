//! Embedded project bootstrap bundle for MAGS.
//!
//! "Initialize Game Project" calls [`initialize_project`], which installs every
//! file under this crate's `bundle/` directory into a Unity repository:
//! `.gamedev-agent/` (global rules, style bible, `AGENT.md` + `MEMORY.md` for
//! all 8 roles), `.codex/config.toml`, `.gitattributes` (UnityYAMLMerge),
//! `.gitignore`, `Docs/GDD.md`, `Tests/Replays/` and the
//! `Packages/com.studio.agentbridge` Unity Editor package.
//!
//! Files whose bundle name ends in `.tmpl` are rendered with
//! [`render_template`] (placeholders `{{PROJECT_NAME}}`, `{{UNITY_VERSION}}`,
//! `{{RENDER_PIPELINE}}`, `{{STUDIO_MCP_EXE}}`, `{{PROJECT_ROOT}}`) and
//! installed without the suffix. Values substituted into `.toml` files are
//! TOML basic-string escaped, so Windows paths with backslashes stay valid.
//!
//! The accessor functions ([`global_rules`], [`agent_md`], …) return the raw
//! bundled text, i.e. placeholders are *not* rendered.

use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{bail, Context, Result};
use include_dir::{include_dir, Dir, DirEntry};
use serde::{Deserialize, Serialize};

pub mod shaders;

static BUNDLE: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/bundle");

/// The 8 agent role directories under `.gamedev-agent/`.
pub const ROLE_DIRS: [&str; 8] = [
    "orchestrator",
    "ideation-generalist",
    "unity-systems",
    "3d-modeling",
    "animation-rigging",
    "2d-ui-design",
    "audio-sound",
    "qa-telemetry",
];

/// How [`initialize_project`] treats files that already exist.
///
/// Existing `.gamedev-agent/<role>/MEMORY.md` files are **never** overwritten,
/// under any policy. Existing `.gitignore` / `.gitattributes` are always
/// merged (missing lines appended) rather than replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OverwritePolicy {
    /// Write missing files. Keep an older or modified AgentBridge package together.
    #[default]
    SkipExisting,
    /// Overwrite rule/config/package files (`GLOBAL_RULES.md`, `AGENT.md`,
    /// `STYLE_BIBLE.md`, `.codex/config.toml`, `Packages/com.studio.agentbridge/**`,
    /// `Tests/Replays/README.md`), but never existing `MEMORY.md` or
    /// `Docs/GDD.md` (or other user content such as style reference images).
    RefreshRules,
    /// Overwrite everything except existing `MEMORY.md` files.
    Force,
}

/// Options for [`initialize_project`].
#[derive(Debug, Clone)]
pub struct InitOptions {
    pub project_root: PathBuf,
    pub project_name: String,
    pub unity_version: String,
    pub render_pipeline: String,
    pub studio_mcp_exe: PathBuf,
    pub policy: OverwritePolicy,
}

/// What [`initialize_project`] did.
#[derive(Debug, Default, Serialize)]
pub struct InitReport {
    /// Files created or overwritten.
    pub written: Vec<PathBuf>,
    /// Files left untouched because they already existed.
    pub skipped: Vec<PathBuf>,
    /// Existing line-based files (`.gitignore`, `.gitattributes`) that had
    /// missing lines appended.
    pub merged: Vec<PathBuf>,
    /// Existing AgentBridge bytes differed from the bundled package.
    pub kept_existing_bridge: bool,
}

struct Entry {
    /// Install path, '/'-separated, `.tmpl` stripped.
    rel: String,
    /// Whether the bundle file is a template.
    template: bool,
    contents: &'static [u8],
}

fn index() -> &'static [Entry] {
    static INDEX: OnceLock<Vec<Entry>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut out = Vec::new();
        collect(&BUNDLE, &mut out);
        out.sort_by(|a, b| a.rel.cmp(&b.rel));
        out
    })
}

fn collect(dir: &'static Dir<'static>, out: &mut Vec<Entry>) {
    for entry in dir.entries() {
        match entry {
            DirEntry::Dir(d) => collect(d, out),
            DirEntry::File(f) => {
                let raw = normalize(f.path());
                let (rel, template) = match raw.strip_suffix(".tmpl") {
                    Some(stripped) => (stripped.to_string(), true),
                    None => (raw, false),
                };
                out.push(Entry {
                    rel,
                    template,
                    contents: f.contents(),
                });
            }
        }
    }
}

fn normalize(p: &Path) -> String {
    p.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Every bundled file as `(install path, raw contents)`. Install paths are
/// '/'-separated with the `.tmpl` suffix stripped; contents are unrendered.
pub fn bundled_files() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    index().iter().map(|e| (e.rel.as_str(), e.contents))
}

/// Raw contents of one bundled file. Accepts the install path
/// (`.codex/config.toml`) or the bundle name (`.codex/config.toml.tmpl`), with
/// `/` or `\` separators.
pub fn bundled_file(rel: &str) -> Option<&'static [u8]> {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_start_matches("./");
    let rel = rel.strip_suffix(".tmpl").unwrap_or(rel);
    index().iter().find(|e| e.rel == rel).map(|e| e.contents)
}

fn bundled_text(rel: &str) -> &'static str {
    bundled_file(rel)
        .and_then(|b| std::str::from_utf8(b).ok())
        .unwrap_or_else(|| panic!("bundled text file missing or not UTF-8: {rel}"))
}

/// `.gamedev-agent/GLOBAL_RULES.md` (unrendered).
pub fn global_rules() -> &'static str {
    bundled_text(".gamedev-agent/GLOBAL_RULES.md")
}

/// `.gamedev-agent/style-bible/STYLE_BIBLE.md` (unrendered).
pub fn style_bible() -> &'static str {
    bundled_text(".gamedev-agent/style-bible/STYLE_BIBLE.md")
}

/// Default `AGENT.md` for a role directory (one of [`ROLE_DIRS`]).
pub fn agent_md(role_dir: &str) -> Option<&'static str> {
    role_file(role_dir, "AGENT.md")
}

/// Seed `MEMORY.md` for a role directory (one of [`ROLE_DIRS`]).
pub fn memory_seed(role_dir: &str) -> Option<&'static str> {
    role_file(role_dir, "MEMORY.md")
}

fn role_file(role_dir: &str, name: &str) -> Option<&'static str> {
    if !ROLE_DIRS.contains(&role_dir) {
        return None;
    }
    bundled_file(&format!(".gamedev-agent/{role_dir}/{name}"))
        .and_then(|b| std::str::from_utf8(b).ok())
}

/// Replace `{{KEY}}` placeholders. Keys may be given as `KEY` or `{{KEY}}`.
/// Unknown placeholders are left as-is.
pub fn render_template(text: &str, vars: &[(&str, &str)]) -> String {
    let mut out = text.to_string();
    for (key, value) in vars {
        let needle = if key.starts_with("{{") {
            (*key).to_string()
        } else {
            format!("{{{{{key}}}}}")
        };
        out = out.replace(&needle, value);
    }
    out
}

/// Escape a value for use inside a TOML basic (double-quoted) string.
fn toml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

/// Strip the Windows verbatim prefix that `canonicalize` adds (`\\?\C:\…`),
/// which Codex and Unity do not accept in paths.
fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    s
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Never overwritten if present.
    Memory,
    /// `.gitignore` / `.gitattributes`: merged line-wise if present.
    LineMerge,
    /// Overwritten under `RefreshRules` and `Force`.
    Rules,
    /// Overwritten only under `Force` (GDD, reference images, other content).
    Content,
}

fn classify(rel: &str) -> Kind {
    let parts: Vec<&str> = rel.split('/').collect();
    match parts.as_slice() {
        [".gamedev-agent", role, "MEMORY.md"] if ROLE_DIRS.contains(role) => Kind::Memory,
        [".gitignore"] | [".gitattributes"] => Kind::LineMerge,
        [".gamedev-agent", "GLOBAL_RULES.md"]
        | [".gamedev-agent", "style-bible", "STYLE_BIBLE.md"]
        | [".codex", "config.toml"]
        | ["Tests", "Replays", "README.md"] => Kind::Rules,
        [".gamedev-agent", _, "AGENT.md"] => Kind::Rules,
        ["Packages", "com.studio.agentbridge", ..] => Kind::Rules,
        _ => Kind::Content,
    }
}

/// Directories from `docs/project-layout.md` created outside `Assets/`, and
/// whether they get a `.gitkeep` (ignored dirs don't).
const PROJECT_DIRS: &[(&str, bool)] = &[
    (".gamedev-studio", false),
    ("Docs/Pitches", true),
    ("Docs/QA", true),
    ("Tests/Replays", false),
    ("_Staging", false),
    ("worktrees", false),
];

/// Created only when `Assets/` already exists, never with `.gitkeep`
/// (Unity would require `.meta` files for them).
const ASSET_DIRS: &[&str] = &[
    "Assets/_Project/Scripts/Audio",
    "Assets/_Project/Tests/PlayMode",
    "Assets/_Project/Tests/EditMode",
    "Assets/_Project/Art/Models",
    "Assets/_Project/Art/Animations",
    "Assets/_Project/Art/Sprites",
    "Assets/_Project/Audio",
    "Assets/_Project/UI",
    "Assets/_Project/Data",
    "Assets/_Project/Prefabs",
    "Assets/_Project/Scenes",
];

const BRIDGE_DIR: &str = "Packages/com.studio.agentbridge";

fn bridge_entry(entry: &Entry) -> bool {
    entry.rel.strip_prefix(BRIDGE_DIR).is_some_and(|rest| rest.starts_with('/'))
}

/// Repair an interrupted install only when the existing stock files match.
/// A package from another release or a modified package keeps all its files.
fn bridge_matches_bundle(root: &Path) -> Result<bool> {
    for dir in [root.join("Packages"), root.join(BRIDGE_DIR)] {
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() && dir.canonicalize()? == dir => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(error.into()),
        }
    }

    for entry in index().iter().filter(|entry| bridge_entry(entry)) {
        let target = safe_join(root, &entry.rel)?;
        // Check existing parents even when the candidate file is missing.
        for parent in target.ancestors().skip(1).take_while(|parent| *parent != root) {
            match fs::symlink_metadata(parent) {
                Ok(meta) if meta.is_dir() && parent.canonicalize()? == parent => break,
                Ok(_) => return Ok(false),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_file() && meta.len() == entry.contents.len() as u64 => {
                if fs::read(&target)? != entry.contents {
                    return Ok(false);
                }
            }
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

/// Install the bundle into `opts.project_root` (created if missing).
pub fn initialize_project(opts: &InitOptions) -> Result<InitReport> {
    fs::create_dir_all(&opts.project_root)
        .with_context(|| format!("creating project root {}", opts.project_root.display()))?;
    let root = opts
        .project_root
        .canonicalize()
        .with_context(|| format!("resolving project root {}", opts.project_root.display()))?;

    let root_str = display_path(&root);
    let mcp_exe = display_path(&opts.studio_mcp_exe);
    let vars: [(&str, &str); 5] = [
        ("PROJECT_NAME", &opts.project_name),
        ("UNITY_VERSION", &opts.unity_version),
        ("RENDER_PIPELINE", &opts.render_pipeline),
        ("STUDIO_MCP_EXE", &mcp_exe),
        ("PROJECT_ROOT", &root_str),
    ];
    let toml_vals: Vec<String> = vars.iter().map(|(_, v)| toml_escape(v)).collect();
    let toml_vars: Vec<(&str, &str)> = vars
        .iter()
        .zip(&toml_vals)
        .map(|((k, _), v)| (*k, v.as_str()))
        .collect();

    let preserve_bridge = opts.policy == OverwritePolicy::SkipExisting && !bridge_matches_bundle(&root)?;
    let mut report = InitReport { kept_existing_bridge: preserve_bridge, ..Default::default() };

    for entry in index() {
        let target = safe_join(&root, &entry.rel)?;
        let stock_bridge = opts.policy == OverwritePolicy::SkipExisting && bridge_entry(entry);
        if stock_bridge && preserve_bridge {
            continue;
        }
        let contents: Vec<u8> = if entry.template {
            let text = std::str::from_utf8(entry.contents)
                .with_context(|| format!("template {} is not UTF-8", entry.rel))?;
            let rendered = if entry.rel.ends_with(".toml") {
                render_template(text, &toml_vars)
            } else {
                render_template(text, &vars)
            };
            rendered.into_bytes()
        } else {
            entry.contents.to_vec()
        };

        if target.is_dir() {
            bail!("{} exists and is a directory", target.display());
        }
        let exists = target.exists();
        let kind = classify(&entry.rel);

        if exists {
            match kind {
                Kind::Memory => {
                    report.skipped.push(target);
                    continue;
                }
                Kind::LineMerge => {
                    if merge_lines(&root, &target, &contents)? {
                        report.merged.push(target);
                    } else {
                        report.skipped.push(target);
                    }
                    continue;
                }
                Kind::Rules if opts.policy == OverwritePolicy::SkipExisting => {
                    report.skipped.push(target);
                    continue;
                }
                Kind::Content if opts.policy != OverwritePolicy::Force => {
                    report.skipped.push(target);
                    continue;
                }
                _ => {}
            }
        }

        if stock_bridge {
            if !write_new_bridge_file(&root, &target, &contents)? {
                report.skipped.push(target);
                continue;
            }
        } else {
            write_atomic(&root, &target, &contents)?;
        }
        report.written.push(target);
    }

    for (dir, gitkeep) in PROJECT_DIRS {
        let path = safe_join(&root, dir)?;
        ensure_dir(&root, &path)?;
        if *gitkeep {
            let keep = path.join(".gitkeep");
            let has_files = fs::read_dir(&path)?.next().is_some();
            if !has_files {
                write_atomic(&root, &keep, b"")?;
                report.written.push(keep);
            }
        }
    }

    if root.join("Assets").is_dir() {
        for dir in ASSET_DIRS {
            let path = safe_join(&root, dir)?;
            ensure_dir(&root, &path)?;
        }
    }

    Ok(report)
}

/// Join a bundle-relative path onto the root, refusing anything that is not a
/// plain relative path.
fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    if rel.is_empty()
        || rel_path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        bail!("refusing to write non-relative bundle path {rel:?}");
    }
    Ok(root.join(rel_path))
}

/// Create `dir` and verify that, after resolving symlinks/junctions, it is
/// still inside `root`.
fn ensure_dir(root: &Path, dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let resolved = dir
        .canonicalize()
        .with_context(|| format!("resolving {}", dir.display()))?;
    if !resolved.starts_with(root) {
        bail!(
            "refusing to write outside the project root: {} resolves to {}",
            dir.display(),
            resolved.display()
        );
    }
    Ok(())
}

fn write_new_bridge_file(root: &Path, target: &Path, contents: &[u8]) -> Result<bool> {
    let parent = target.parent().context("bridge file must have a parent")?;
    ensure_dir(root, parent)?;
    let mut draft = tempfile::NamedTempFile::new_in(parent)?;
    draft.write_all(contents)?;
    draft.as_file().sync_all()?;
    match draft.persist_noclobber(target) {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error).with_context(|| format!("installing {}", target.display())),
    }
}

fn write_atomic(root: &Path, target: &Path, contents: &[u8]) -> Result<()> {
    let parent = target
        .parent()
        .with_context(|| format!("{} has no parent", target.display()))?;
    ensure_dir(root, parent)?;
    if let Ok(meta) = fs::symlink_metadata(target) {
        if meta.file_type().is_symlink() {
            bail!("refusing to overwrite symlink {}", target.display());
        }
    }
    let name = target
        .file_name()
        .with_context(|| format!("{} has no file name", target.display()))?
        .to_string_lossy();
    let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    {
        let mut f = fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(contents)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, target).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("moving {} into place", target.display())
    })?;
    Ok(())
}

/// Append bundled lines missing from an existing line-based file. Blank and
/// comment lines in the bundle are not considered. Returns whether anything
/// was appended.
fn merge_lines(root: &Path, target: &Path, bundled: &[u8]) -> Result<bool> {
    let existing = fs::read_to_string(target)
        .with_context(|| format!("reading {}", target.display()))?;
    let have: HashSet<&str> = existing.lines().map(str::trim).collect();
    let bundled = String::from_utf8_lossy(bundled);
    let missing: Vec<&str> = bundled
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !have.contains(l))
        .collect();
    if missing.is_empty() {
        return Ok(false);
    }
    let mut merged = existing.clone();
    if !merged.is_empty() && !merged.ends_with('\n') {
        merged.push('\n');
    }
    merged.push_str("\n# Added by MAGS\n");
    let mut seen = HashSet::new();
    for line in missing {
        if seen.insert(line) {
            merged.push_str(line);
            merged.push('\n');
        }
    }
    write_atomic(root, target, merged.as_bytes())?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Starter kits
// ---------------------------------------------------------------------------

static STARTER: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/starter");

/// Test templates written into a project on demand (not starter-kit runtime code).
static TESTKITS: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/testkits");

/// EditMode save-system tests (`SaveMigrationTests.cs`, `SaveFuzzTests.cs`, asmdef with a
/// `{{SAVE_ASSEMBLY}}` placeholder) installed by the studio's save_migration_scaffold /
/// save_schema_snapshot tools into `Assets/_Project/Tests/EditMode/Saves/`.
pub fn save_test_templates() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = TESTKITS
        .get_dir("Saves")
        .map(|d| {
            d.files()
                .filter_map(|f| Some((f.path().file_name()?.to_string_lossy().into_owned(), String::from_utf8_lossy(f.contents()).into_owned())))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

// ---------------------------------------------------------------- agent skills

/// Bundled Codex agent skills (`skills/<name>/SKILL.md` + optional `references/`), installed
/// per project into `.agents/skills/<name>/` by the capability manager when a capability is on.
static SKILLS: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/skills");

/// A bundled skill folder.
pub struct BundledSkill {
    pub name: &'static str,
    pub dir: &'static Dir<'static>,
}

impl BundledSkill {
    /// Every file in the skill as `(path relative to the skill folder, bytes)`, sorted.
    pub fn files(&self) -> Vec<(String, &'static [u8])> {
        fn walk(d: &'static Dir<'static>, base: &std::path::Path, out: &mut Vec<(String, &'static [u8])>) {
            for e in d.entries() {
                match e {
                    DirEntry::Dir(sub) => walk(sub, base, out),
                    DirEntry::File(f) => {
                        let rel = f.path().strip_prefix(base).unwrap_or(f.path());
                        out.push((rel.to_string_lossy().replace('\\', "/"), f.contents()));
                    }
                }
            }
        }
        let mut out = vec![];
        walk(self.dir, self.dir.path(), &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// `name` / `description` from the SKILL.md front matter.
    pub fn front_matter(&self) -> Option<(String, String)> {
        let md = self.dir.get_file(self.dir.path().join("SKILL.md"))?.contents_utf8()?;
        skill_front_matter(md)
    }
}

/// Parse `name:` and `description:` from a SKILL.md YAML front matter block.
pub fn skill_front_matter(md: &str) -> Option<(String, String)> {
    let body = md.trim_start_matches('\u{feff}').strip_prefix("---")?;
    let end = body.find("\n---")?;
    let (mut name, mut desc) = (None, None);
    for line in body[..end].lines() {
        if let Some(v) = line.strip_prefix("name:") {
            name = Some(v.trim().trim_matches('"').to_owned());
        } else if let Some(v) = line.strip_prefix("description:") {
            desc = Some(v.trim().trim_matches('"').to_owned());
        }
    }
    Some((name?, desc.filter(|d| !d.is_empty())?))
}

pub fn bundled_skills() -> Vec<BundledSkill> {
    let mut v: Vec<BundledSkill> = SKILLS
        .dirs()
        .filter_map(|d| Some(BundledSkill { name: d.path().file_name()?.to_str()?, dir: d }))
        .collect();
    v.sort_by_key(|s| s.name);
    v
}

pub fn bundled_skill(name: &str) -> Option<BundledSkill> {
    bundled_skills().into_iter().find(|s| s.name == name)
}

/// Where starter kits are installed inside a Unity project.
pub const STARTER_INSTALL_DIR: &str = "Assets/_Project/Scripts/Starter";

/// A deterministic C# starter kit (no agent cost) bundled under `starter/<dir>/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct StarterKit {
    /// Stable id used by the app, the MCP server and the bridge's `starter_scene` command.
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// Folder under `starter/` and under [`STARTER_INSTALL_DIR`].
    pub dir: &'static str,
    /// Asmdef name.
    pub assembly: &'static str,
    /// Kit ids installed first.
    pub requires: &'static [&'static str],
    /// `starter_scene` kit ids this kit can build a playable scene for.
    pub scenes: &'static [&'static str],
}

const STARTER_KITS: &[StarterKit] = &[
    StarterKit {
        id: "core",
        title: "Core systems",
        description: "Input (Input System or legacy), ScriptableObject event channels, versioned SaveData slots with a migration chain \
                      and corrupt-file recovery (SaveService), \
                      pooled AudioManager with music crossfade and saved volumes, fading SceneLoader, ObjectPool/PrefabPool, \
                      StateMachine, Health/DamageOnContact, Cooldown, CameraFollow2D and a UI Toolkit pause/settings menu.",
        dir: "Core",
        assembly: "Game.Starter.Core",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "third-person",
        title: "Third-person controller",
        description: "CharacterController movement relative to the camera (walk/sprint, coyote-time jump) and an orbit camera \
                      with wall collision and scroll zoom — no Cinemachine needed.",
        dir: "ThirdPerson",
        assembly: "Game.Starter.ThirdPerson",
        requires: &["core"],
        scenes: &["third-person"],
    },
    StarterKit {
        id: "first-person",
        title: "First-person controller",
        description: "Mouse/stick look, walk/sprint/crouch with headroom check, jump and air control on a CharacterController.",
        dir: "FirstPerson",
        assembly: "Game.Starter.FirstPerson",
        requires: &["core"],
        scenes: &["first-person"],
    },
    StarterKit {
        id: "platformer-2d",
        title: "2D platformer controller",
        description: "Rigidbody2D run with acceleration, coyote time, jump buffer, variable jump height, fast fall and air jumps; \
                      contact-normal ground check (no layer setup).",
        dir: "Platformer2D",
        assembly: "Game.Starter.Platformer2D",
        requires: &["core"],
        scenes: &["platformer-2d"],
    },
    StarterKit {
        id: "top-down",
        title: "Top-down controllers (2D + 3D)",
        description: "8-direction Rigidbody2D movement with move/pointer facing, a CharacterController 3D/isometric variant with \
                      aim-at-mouse, and a fixed-angle follow camera with zoom.",
        dir: "TopDown",
        assembly: "Game.Starter.TopDown",
        requires: &["core"],
        scenes: &["top-down-2d", "top-down-3d"],
    },
    StarterKit {
        id: "accessibility",
        title: "Accessibility: control rebinding",
        description: "UI Toolkit runtime screen that remaps every binding of an InputActionAsset (interactive rebinding, Esc cancels, \
                      per-binding and global reset) and saves overrides as JSON in PlayerPrefs. Needs the Input System.",
        dir: "Accessibility",
        assembly: "Game.Starter.Accessibility",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "multiplayer",
        title: "Multiplayer (Netcode for GameObjects)",
        description: "NetworkManager + Unity Transport on 127.0.0.1, a player prefab with owner/server authority switch, sample \
                      NetworkVariables and validated RPCs, a Host/Client/Server panel, network-condition presets and \
                      -mpHost/-mpClient command-line start for multi-instance tests. Compiles once com.unity.netcode.gameobjects is installed.",
        dir: "Multiplayer",
        assembly: "Game.Starter.Multiplayer",
        requires: &["core"],
        scenes: &["multiplayer"],
    },
    StarterKit {
        id: "feel",
        title: "Game feel (juice)",
        description: "Trauma-based CameraShake, nested-safe HitStop, spring SquashStretch, ImpactFlash (property blocks), \
                      ParticleBurst presets, a dependency-free Tween/Ease library, FeelMotionEvents (jump/land from any \
                      IsGrounded controller) and a FeelPreset asset played by FeelPlayer — every value [Tweakable] in the \
                      studio's Tweak panel. Apply it to an object with feel_apply.",
        dir: "Feel",
        assembly: "Game.Starter.Feel",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "tutorial",
        title: "Tutorial runner",
        description: "UI Toolkit tutorial prompts with {Action} placeholders resolved to the player's binding (keyboard or gamepad), \
                      TutorialStep/TutorialSequence ScriptableObjects (action ×N / marker / signal / timer steps, hints, practice markers), \
                      first-time-user-experience bootstrap, completion via the save system, and step telemetry for the studio's tutorial funnel. \
                      The Tutorial tab generates the steps.",
        dir: "Tutorial",
        assembly: "Game.Starter.Tutorial",
        requires: &["core"],
        scenes: &[],
    },
    StarterKit {
        id: "steam",
        title: "Steamworks (achievements, stats, cloud saves, rich presence, Workshop mods)",
        description: "SteamManager (init/callbacks/shutdown, Auto/Steam/Fake modes), Achievements.Unlock / Stats.Add with \
                      threshold auto-unlocks, Steam Cloud sync of the save folder, rich presence, Workshop upload + \
                      subscribed items, and a data-only ModLoader. Uses Steamworks.NET when the `steam` capability is on; \
                      otherwise a local test backend logs everything so the game runs without Steam.",
        dir: "Steam",
        assembly: "Game.Starter.Steam",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "credits",
        title: "Credits screen",
        description: "UI Toolkit credits screen that reads the studio-generated Resources/Credits/credits.json (Licenses tab → \
                      Write credits): third-party software, art & audio, fonts and generated content with their licenses, \
                      clickable links and optional auto-scroll. Open it from your menu with CreditsScreen.SetOpen(true).",
        dir: "Credits",
        assembly: "Game.Starter.Credits",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "cameras",
        title: "Gameplay camera rigs",
        description: "StudioCameraRig (third-person/shoulder, first-person, top-down, isometric, side-scroller with dead zone, \
                      look-ahead and bounds, lock-on group framing, aim, cinematic hand-off) and StudioCameraDirector \
                      (SetState(\"combat\"), blend table, cutscene hand-off). Drives Cinemachine 3/2 cameras built by the \
                      studio, or moves the camera itself when Cinemachine is not installed. Every value is [Tweakable].",
        dir: "Cameras",
        assembly: "Game.Starter.Cameras",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "soak",
        title: "Soak test probe (player builds)",
        description: "SoakProbe: when a player build is started with -soak <folder> (the studio's Soak tab does this), it samples memory, \
                      GC count, object counts, frame times and errors every few seconds to samples.jsonl, optionally drives seeded random \
                      Input System presses (-soakInput random) and quits after -soakMinutes. Inert in normal runs.",
        dir: "Soak",
        assembly: "Game.Starter.Soak",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "adaptive-music",
        title: "Adaptive music",
        description: "MusicDirector (states, intensity-driven stem layers, beat/bar/phrase-synced transitions with crossfades, \
                      stingers and one-shot segments, OnBeat/OnBar events, sample-accurate PlayScheduled on the dsp clock), \
                      MusicSet/MusicCue assets the studio's Music tab builds from Design/music/*.toml, and a MusicZone trigger.",
        dir: "AdaptiveMusic",
        assembly: "Game.Starter.Music",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "ai-behaviour",
        title: "Enemy AI (behaviour trees)",
        description: "Allocation-free behaviour-tree runtime (selector, sequence, parallel, utility, inverter, succeeder, repeater, \
                      cooldown) with a typed blackboard, EnemyBrain (sight cone + line of sight, hearing, noises, NavMeshAgent or \
                      simple steering, 2D or 3D) and built-in Patrol/Chase/Attack/Flee/Search/Wait/LookAt actions. Trees are \
                      designed in the studio's Enemy AI tab (Design/ai/*.toml), built into BehaviourTreeAssets and debugged live.",
        dir: "AI",
        assembly: "Game.Starter.AI",
        requires: &["core"],
        scenes: &[],
    },
    StarterKit {
        id: "ui-kit",
        title: "UI kit (theme + screen helpers)",
        description: "Shared by the system kits: StarterTheme.uss (every colour/size as a --studio-* variable — restyle all menus at once), \
                      ScreenHost (UIDocument + shared PanelSettings that follow the text-size setting, gamepad focus, EventSystem), \
                      UiText (UI string table lookups), UiStack (back/cancel between screens) and AccessibilityOptions.",
        dir: "UIKit",
        assembly: "Game.Starter.UIKit",
        requires: &["core"],
        scenes: &[],
    },
    StarterKit {
        id: "difficulty",
        title: "Dynamic difficulty (DDA)",
        description: "DifficultyDirector: rolling skill signals (deaths, damage, checkpoint time, accuracy, custom ISkillSignal) → a 0–1 level \
                      with hysteresis, step and min/max caps, assist-mode cap and a \"no DDA\" mode; level-driven parameter curves \
                      (DifficultyDirector.Get(\"enemy_health\")); PlayerHealthSignals for the core kit's Health; DifficultyProfile \
                      written by the studio's Difficulty tab (simulated and fitted on recorded playtests). Every value [Tweakable].",
        dir: "Difficulty",
        assembly: "Game.Starter.Difficulty",
        requires: &["core"],
        scenes: &[],
    },
    StarterKit {
        id: "lipsync",
        title: "Lip-sync & voice playback",
        description: "LipSyncPlayer drives a face's blendshapes from the studio's <lineId>.visemes.json tracks in sync with the \
                      AudioSource (timeSamples / PlayScheduled on dspTime, co-articulation blend), VisemeMap (viseme → blendshapes; \
                      the studio auto-detects Oculus viseme_*, ARKit and VRM/VRoid names), FaceIdle blinks, VoiceLibrary + VoiceLocale \
                      (line id → clip for the active locale, Unity Localization's VoiceLines Asset Table when installed).",
        dir: "LipSync",
        assembly: "Game.Starter.LipSync",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "ui-flow",
        title: "UI flow router (UI Toolkit screens)",
        description: "UIFlowRouter for the screens generated by the studio's UI flow designer: navigate / open (modal) / back with \
                      Esc and gamepad B, button actions from flow.json, input-action / game-event / timer edges, enter/exit transitions, \
                      spatial d-pad focus navigation and per-screen UIFlowScreen controllers. Build screens in the UI flow tab.",
        dir: "UIFlow",
        assembly: "Game.Starter.UIFlow",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "settings-menu",
        title: "Settings menu",
        description: "UI Toolkit settings with Graphics (resolution, window mode, v-sync, quality, FPS cap, URP render scale), Audio \
                      (AudioManager + optional AudioMixer), Controls (accessibility kit rebinding), Gameplay (language, subtitles, \
                      camera sensitivity, invert Y) and Accessibility (text size, colour-blind mode, reduce flashing, screen shake, \
                      hold-to-toggle) tabs; saved via SaveSystem and applied on boot. Gamepad navigable, localization-ready.",
        dir: "SettingsMenu",
        assembly: "Game.Starter.Settings",
        requires: &["core", "ui-kit", "accessibility"],
        scenes: &[],
    },
    StarterKit {
        id: "save-slots-ui",
        title: "Save slots screen",
        description: "Slot cards with thumbnail, date, play time and scene; save / load / delete with confirmation over the core \
                      SaveService (migrations, backup recovery). Your game plugs in CaptureState and SlotLoaded.",
        dir: "SaveSlots",
        assembly: "Game.Starter.SaveSlots",
        requires: &["core", "ui-kit"],
        scenes: &[],
    },
    StarterKit {
        id: "pause-menu",
        title: "Pause menu",
        description: "Resume / Settings / Save / Load / Main menu / Quit with gamepad focus; pauses time and audio, frees the cursor, \
                      captures the save thumbnail before it opens. Replaces the core kit's simple PauseMenu.",
        dir: "GamePause",
        assembly: "Game.Starter.Pause",
        requires: &["core", "ui-kit", "settings-menu", "save-slots-ui"],
        scenes: &[],
    },
    StarterKit {
        id: "main-menu",
        title: "Main menu",
        description: "Title screen: Continue (newest save), New game, Load, Settings, Credits (scene, handler or Resources/Credits \
                      text from the licence audit), Quit — gamepad navigable, localization-ready.",
        dir: "MainMenu",
        assembly: "Game.Starter.MainMenu",
        requires: &["core", "ui-kit", "settings-menu", "save-slots-ui"],
        scenes: &[],
    },
    StarterKit {
        id: "photo-mode",
        title: "Photo mode",
        description: "Freeze time, free camera with collision and a leash, FOV, depth of field / exposure / colour filters (URP), \
                      frames, hide UI and timestamped screenshots; keyboard, mouse and gamepad.",
        dir: "PhotoMode",
        assembly: "Game.Starter.PhotoMode",
        requires: &["core", "ui-kit", "settings-menu"],
        scenes: &[],
    },
    StarterKit {
        id: "inventory",
        title: "Inventory, crafting & loot",
        description: "ItemDefinition / RecipeDefinition / LootTable / ItemDatabase assets (built from Design/items by the Items tab), \
                      slot Inventory with stacking and weight, Equipment, all-or-nothing CraftingService, a seeded LootRoller with the \
                      studio simulator's rules, and a themed inventory + crafting screen with drag & drop and gamepad select-and-place.",
        dir: "Inventory",
        assembly: "Game.Starter.Inventory",
        requires: &["core", "ui-kit"],
        scenes: &[],
    },
    StarterKit {
        id: "abilities",
        title: "Abilities & weapons",
        description: "AbilityDefinition / StatusEffectDefinition / ResistanceProfile / AbilityDatabase ScriptableObjects (generated by \
                      the studio's ability designer), AbilityRunner (wind-up → active → recovery → cooldown, weapons with magazines, \
                      combos, self/direction/target/area/projectile targeting, onActivate/onHit events for feel), ResourcePool, \
                      StatBlock, StatusEffectController (stacks, ticks, stat modifiers), DamageReceiver (resistances + armor → Health).",
        dir: "Abilities",
        assembly: "Game.Starter.Abilities",
        requires: &["core"],
        scenes: &[],
    },    StarterKit {
        id: "physics-fx",
        title: "Physics FX (ragdoll, destructibles)",
        description: "RagdollController (Animator ↔ ragdoll, impact at a hit point, blend back to animation) for ragdolls built by \
                      the studio's ragdoll_build, and Destructible (health / impact-speed breaking, swap to the fractured prefab from \
                      destructible_build, explosion force, pooled chunks that fade after a lifetime).",
        dir: "PhysicsFx",
        assembly: "Game.Starter.PhysicsFx",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "environment",
        title: "Weather, day/night & water",
        description: "TimeOfDay (sun by latitude/season, colour keys, ambient, fog, skybox, moon, phase/hour events), WeatherSystem \
                      (clear/cloudy/rain/storm/snow/fog blends: particles around the camera, fog, wind, sun dimming, _StudioWetness, \
                      ambient loops, schedule + random weather), WaterVolume + BuoyantBody (waves match the generated water shader), \
                      UnderwaterEffect and EnvironmentMusicLink (drives the adaptive-music kit). Built by the studio's Environment tab.",
        dir: "Environment",
        assembly: "Game.Starter.Environment",
        requires: &[],
        scenes: &[],
    },
    StarterKit {
        id: "vehicles",
        title: "Vehicles (car, boat, hover)",
        description: "CarController (WheelColliders, torque curve, automatic gearbox, open/locked differential, speed-sensitive \
                      steering, handbrake, anti-roll bars, downforce, traction + stability control), BoatController (floats on the \
                      environment kit's water), HoverController (spring raycasts) and VehicleCameraHook — all tuned by a [Tweakable] \
                      VehicleProfile from the studio's Vehicles tab (top speed / 0–100 estimates, test tracks).",
        dir: "Vehicles",
        assembly: "Game.Starter.Vehicles",
        requires: &["core"],
        scenes: &[],
    },
    StarterKit {
        id: "surface-audio",
        title: "Surface audio (footsteps & impacts)",
        description: "SurfaceAudioMap (surfaces × footstep/land/impact clips with volume/pitch ranges, built by the studio's Surface audio \
                      tab from Design/audio/surfaces.toml), Footsteps (distance travelled or animation events, speed-scaled, left/right, \
                      auto landings), ImpactAudio (relative-velocity volume/pitch, light/heavy, cool-down), AudioOcclusion (listener \
                      raycasts → low-pass), SurfaceType overrides, no-repeat variation picker and a pooled voice limit.",
        dir: "SurfaceAudio",
        assembly: "Game.Starter.SurfaceAudio",
        requires: &[],
        scenes: &[],
    },
];

/// Every bundled starter kit.
pub fn starter_kits() -> &'static [StarterKit] {
    STARTER_KITS
}

/// Look a kit up by id (`core`, `third-person`, `first-person`, `platformer-2d`, `top-down`, `multiplayer`).
/// Scene ids (`top-down-3d`, …) resolve to the kit that provides them.
pub fn starter_kit(id: &str) -> Option<&'static StarterKit> {
    let id = id.trim().to_ascii_lowercase();
    STARTER_KITS.iter().find(|k| k.id == id || k.scenes.contains(&id.as_str()))
}

impl StarterKit {
    /// `(path relative to the kit folder, contents)` for every file of the kit.
    pub fn files(&self) -> Vec<(String, &'static [u8])> {
        let mut out = Vec::new();
        if let Some(dir) = STARTER.get_dir(self.dir) {
            collect_starter(dir, self.dir, &mut out);
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Project-relative install folder, e.g. `Assets/_Project/Scripts/Starter/ThirdPerson`.
    pub fn install_dir(&self) -> String {
        format!("{STARTER_INSTALL_DIR}/{}", self.dir)
    }
}

fn collect_starter(dir: &'static Dir<'static>, kit_dir: &str, out: &mut Vec<(String, &'static [u8])>) {
    for entry in dir.entries() {
        match entry {
            DirEntry::Dir(d) => collect_starter(d, kit_dir, out),
            DirEntry::File(f) => {
                let full = normalize(f.path());
                let rel = full.strip_prefix(&format!("{kit_dir}/")).unwrap_or(&full).to_string();
                out.push((rel, f.contents()));
            }
        }
    }
}

/// What [`install_starter_kit`] did. Paths are project-relative.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct StarterInstallReport {
    /// Kits installed, dependencies first.
    pub kits: Vec<String>,
    pub written: Vec<String>,
    /// Already present with identical contents.
    pub unchanged: Vec<String>,
    /// Present with different contents (edited by you or an agent) — left alone.
    pub skipped_modified: Vec<String>,
}

/// Install a starter kit (and the kits it requires) into
/// `Assets/_Project/Scripts/Starter/<Kit>/`. Never overwrites a file whose
/// contents differ from the bundled version; those are reported in
/// [`StarterInstallReport::skipped_modified`]. Unity creates the `.meta` files
/// on its next refresh.
pub fn install_starter_kit(project_root: &Path, id: &str) -> Result<StarterInstallReport> {
    let kit = starter_kit(id).with_context(|| {
        format!("unknown starter kit `{id}` (known: {})", STARTER_KITS.iter().map(|k| k.id).collect::<Vec<_>>().join(", "))
    })?;
    let root = project_root
        .canonicalize()
        .with_context(|| format!("resolving project root {}", project_root.display()))?;
    if !root.join("Assets").is_dir() {
        bail!("{} is not a Unity project (no Assets/ folder)", root.display());
    }
    let mut order: Vec<&'static StarterKit> = Vec::new();
    fn push(k: &'static StarterKit, order: &mut Vec<&'static StarterKit>) {
        if order.iter().any(|o| o.id == k.id) {
            return;
        }
        for dep in k.requires {
            if let Some(d) = STARTER_KITS.iter().find(|x| x.id == *dep) {
                push(d, order);
            }
        }
        order.push(k);
    }
    push(kit, &mut order);

    let mut report = StarterInstallReport::default();
    for k in order {
        report.kits.push(k.id.to_string());
        for (rel, contents) in k.files() {
            let project_rel = format!("{}/{rel}", k.install_dir());
            let target = safe_join(&root, &project_rel)?;
            match fs::read(&target) {
                Ok(existing) if existing == contents => report.unchanged.push(project_rel),
                Ok(_) => report.skipped_modified.push(project_rel),
                Err(_) => {
                    write_atomic(&root, &target, contents)?;
                    report.written.push(project_rel);
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {

    #[test]
    fn bundled_skills_follow_the_agent_skills_format() {
        for sk in super::bundled_skills() {
            let (name, desc) = sk.front_matter().unwrap_or_else(|| panic!("{}: SKILL.md needs `name` + `description` front matter", sk.name));
            assert_eq!(name, sk.name, "front-matter name must equal the folder name");
            assert!(name.len() <= 64 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'), "{name}: lowercase-hyphen, <= 64 chars");
            assert!((40..=1024).contains(&desc.len()), "{name}: description must be 40..=1024 chars (got {})", desc.len());
            assert!(sk.files().iter().any(|(p, _)| p == "SKILL.md"));
        }
        assert!(super::skill_front_matter("---\nname: x\ndescription: does y\n---\nbody").is_some());
        assert!(super::skill_front_matter("no front matter").is_none());
    }

    use super::*;

    fn opts(root: &Path, policy: OverwritePolicy) -> InitOptions {
        InitOptions {
            project_root: root.to_path_buf(),
            project_name: "Sky \"Rail\" Tinkerer".into(),
            unity_version: "6000.0.32f1".into(),
            render_pipeline: "URP".into(),
            studio_mcp_exe: PathBuf::from(
                r"C:\Program Files\GameDev Studio\bin\gamedev-studio-mcp.exe",
            ),
            policy,
        }
    }

    #[test]
    fn bundle_has_all_roles_and_rules() {
        for role in ROLE_DIRS {
            let agent = agent_md(role).unwrap_or_else(|| panic!("AGENT.md for {role}"));
            assert!(agent.contains("Final-turn output"), "{role} final output");
            assert!(memory_seed(role).is_some(), "MEMORY.md for {role}");
        }
        assert!(agent_md("nope").is_none());
        assert!(global_rules().contains("Zero Raw YAML Law"));
        for needle in ["unity_compile", "unity_create_material", "unity_create_animator", "unity_create_asset", "deterministic `.meta` GUIDs"] {
            assert!(global_rules().contains(needle), "GLOBAL_RULES missing {needle}");
        }
        assert!(style_bible().contains("#2E4057"));
        assert!(bundled_file(".gamedev-agent/style-bible/hero_ref_01.png")
            .unwrap()
            .starts_with(b"\x89PNG"));
        assert!(bundled_file(".codex/config.toml.tmpl").is_some());
        assert!(bundled_file(r".codex\config.toml").is_some());
        assert!(bundled_files().all(|(rel, _)| !rel.ends_with(".tmpl") && !rel.contains('\\')));
    }

    #[test]
    fn agent_files_reference_their_tools() {
        let expect: &[(&str, &[&str])] = &[
            ("orchestrator", &["game_context_snapshot", "gdd_and_symbol_indexer", "Ideation", "Code-Only", "Asset-Only", "Full-Feature", "Feature Blueprint"]),
            ("ideation-generalist", &["Scope & Asset Cost Estimate", "Promote Pitch to Feature", "rejected", "ability_balance", "camera_rig"]),
            ("unity-systems", &["unity_scene_graph", "unity_prefab_wire", "unity_live_eval", "localization_string_extractor", "Assembly Definition", "unity_compile", "unity_console", "unity_screenshot", "unity_play_mode", "unity_create_asset", "unity_create_material", "unity_import_settings", "unity_create_animator", "unity_package_add", "unity_setup_project", "Compile loop", "level_generate", "unity_level_build", "ui_screen_generate", "level_sketch", "camera_rig_build", "ability_build", "ability_balance"]),
            ("3d-modeling", &["mesh_budget_and_rig_auditor", "style_bible_checker", "blender_queue_lock", "Sculta", "Tripo", "< 3k tris", "< 20k tris", "shader_create", "shader_preview", "Shader Graph is for humans"]),
            ("animation-rigging", &["animation_contact_sheet_renderer", "Humanoid", "30 FPS", "60 FPS", "camera_rig_preview", "camera_rig_live"]),
            ("2d-ui-design", &["ui_resolution_matrix_renderer", "16:9", "21:9", "16:10", "oxipng", "unity_screenshot", "shader_create", "shader_check", "ui_flow", "ui_screen_generate"]),
            ("audio-sound", &["audio_batch_master", "−14 LUFS", "−18 LUFS", "SoundBank", "unity_create_asset"]),
            ("qa-telemetry", &["unity_input_replay", "unity_input_record", "unity_localization_tables", "expect.json", "unity_profiler_gate", "16.6 ms", "5-second", "unity_compile", "unity_console", "unity_screenshot", "unity_play_mode"]),
        ];
        for (role, needles) in expect {
            let text = agent_md(role).unwrap();
            for n in *needles {
                assert!(text.contains(n), "{role}/AGENT.md missing {n:?}");
            }
            for shared in ["memory_append", "report_progress"] {
                assert!(text.contains(shared), "{role} missing {shared}");
            }
        }
    }

    #[test]
    fn fresh_init_then_skip_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("game");
        let report = initialize_project(&opts(&root, OverwritePolicy::SkipExisting)).unwrap();
        for role in ROLE_DIRS {
            assert!(root.join(".gamedev-agent").join(role).join("AGENT.md").is_file());
            assert!(root.join(".gamedev-agent").join(role).join("MEMORY.md").is_file());
        }
        assert!(root.join(".gamedev-agent/GLOBAL_RULES.md").is_file());
        assert!(root.join(".gamedev-agent/style-bible/STYLE_BIBLE.md").is_file());
        assert!(root.join(".gamedev-agent/style-bible/hero_ref_01.png").is_file());
        assert!(root.join("Docs/Pitches/.gitkeep").is_file());
        assert!(root.join("_Staging").is_dir());
        assert!(!root.join("Assets").exists(), "Assets/ must not be created");
        assert!(report.written.len() >= 8 * 2 + 2);
        assert!(report.skipped.is_empty());

        let rules = fs::read_to_string(root.join(".gamedev-agent/GLOBAL_RULES.md")).unwrap();
        assert!(rules.contains("6000.0.32f1") && rules.contains("URP"));
        assert!(!rules.contains("{{"));
        for (rel, _) in bundled_files() {
            if rel.ends_with(".md") || rel.ends_with(".toml") || rel.starts_with(".git") {
                let text = fs::read_to_string(root.join(rel)).unwrap();
                for key in ["PROJECT_NAME", "UNITY_VERSION", "RENDER_PIPELINE", "STUDIO_MCP_EXE", "PROJECT_ROOT"] {
                    assert!(!text.contains(&format!("{{{{{key}}}}}")), "{rel} unrendered {key}");
                }
            }
        }

        let again = initialize_project(&opts(&root, OverwritePolicy::SkipExisting)).unwrap();
        assert!(again.written.is_empty(), "written: {:?}", again.written);
        assert!(again.merged.is_empty());
        assert_eq!(again.skipped.len(), report.written.len() - 2 /* .gitkeep files */);
    }

    #[test]
    fn initialization_keeps_an_older_package_in_one_piece() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bridge = root.join(BRIDGE_DIR);
        fs::create_dir_all(bridge.join("Editor/Core")).unwrap();
        let manifest = b"{\"name\":\"com.studio.agentbridge\",\"version\":\"0.10.1\"}";
        fs::write(bridge.join("package.json"), manifest).unwrap();
        fs::write(bridge.join("Editor/Core/Bridge.cs"), b"custom bridge source").unwrap();

        let report = initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        assert!(report.kept_existing_bridge);
        assert!(report.written.iter().all(|path| !path.ends_with("package.json")));
        assert_eq!(fs::read(bridge.join("package.json")).unwrap(), manifest);
        assert_eq!(fs::read(bridge.join("Editor/Core/Bridge.cs")).unwrap(), b"custom bridge source");
        assert!(!bridge.join("Editor/Commands/EditorInspectorNested.cs").exists());
        assert!(root.join(".gamedev-agent/GLOBAL_RULES.md").is_file());
    }

    #[test]
    fn initialization_repairs_a_matching_partial_package() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bridge = root.join(BRIDGE_DIR);
        fs::create_dir_all(&bridge).unwrap();
        let manifest = index().iter().find(|entry| entry.rel == format!("{BRIDGE_DIR}/package.json")).unwrap();
        fs::write(bridge.join("package.json"), manifest.contents).unwrap();
        fs::write(bridge.join("LocalNotes.txt"), b"keep me").unwrap();

        let report = initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        assert!(!report.kept_existing_bridge);
        assert!(bridge.join("Editor/Core/Bridge.cs").is_file());
        assert_eq!(fs::read(bridge.join("LocalNotes.txt")).unwrap(), b"keep me");

        fs::write(bridge.join("Editor/Core/Bridge.cs"), b"custom bridge source").unwrap();
        let missing = bridge.join("Editor/Commands/EditorInspectorNested.cs");
        fs::remove_file(&missing).unwrap();

        let report = initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        assert!(report.kept_existing_bridge);
        assert!(!missing.exists());
        assert_eq!(fs::read(bridge.join("Editor/Core/Bridge.cs")).unwrap(), b"custom bridge source");
    }

    #[test]
    fn refresh_rules_keeps_memory_and_gdd() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        let memory = root.join(".gamedev-agent/unity-systems/MEMORY.md");
        let agent = root.join(".gamedev-agent/unity-systems/AGENT.md");
        let gdd = root.join("Docs/GDD.md");
        fs::write(&memory, "- my hard-won lesson\n").unwrap();
        fs::write(&agent, "edited").unwrap();
        fs::write(&gdd, "# my game").unwrap();

        let r = initialize_project(&opts(root, OverwritePolicy::RefreshRules)).unwrap();
        assert_eq!(fs::read_to_string(&memory).unwrap(), "- my hard-won lesson\n");
        assert_eq!(fs::read_to_string(&gdd).unwrap(), "# my game");
        assert_ne!(fs::read_to_string(&agent).unwrap(), "edited");
        assert!(r.skipped.iter().any(|p| p.ends_with("MEMORY.md")));

        initialize_project(&opts(root, OverwritePolicy::Force)).unwrap();
        assert_eq!(fs::read_to_string(&memory).unwrap(), "- my hard-won lesson\n");
        assert_ne!(fs::read_to_string(&gdd).unwrap(), "# my game");
    }

    #[test]
    fn codex_config_is_valid_toml_with_windows_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        let text = fs::read_to_string(root.join(".codex/config.toml")).unwrap();
        let value: toml::Value = toml::from_str(&text).expect("valid TOML");
        let server = &value["mcp_servers"]["gamedev-studio"];
        assert_eq!(
            server["command"].as_str().unwrap(),
            r"C:\Program Files\GameDev Studio\bin\gamedev-studio-mcp.exe"
        );
        let args = server["args"].as_array().unwrap();
        assert_eq!(args[0].as_str().unwrap(), "--project");
        // plain path in the config (std::fs::canonicalize adds `\\?\` on Windows)
        let canon = root.canonicalize().unwrap();
        assert_eq!(args[1].as_str().unwrap(), canon.to_string_lossy().trim_start_matches(r"\\?\"));
        assert_eq!(server["env"]["STUDIO_AGENT_ROLE"].as_str().unwrap(), "orchestrator");
        assert!(server["startup_timeout_sec"].as_integer().is_some());
        assert!(server["tool_timeout_sec"].as_integer().is_some());
        assert!(value["mcp_servers"].get("blender").is_none());
        // Only the documented McpServerConfig keys are used.
        let allowed = ["command", "args", "env", "env_vars", "startup_timeout_sec", "tool_timeout_sec", "enabled", "required"];
        for key in server.as_table().unwrap().keys() {
            assert!(allowed.contains(&key.as_str()), "unexpected key {key}");
        }
        assert!(!text.contains("TRIPO_API_KEY =") && !text.contains("api_key ="));
    }

    #[test]
    fn line_merge_appends_only_missing_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(root.join(".gitignore"), "/[Ll]ibrary/\n/custom-dir/").unwrap();
        let r = initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        assert!(r.merged.iter().any(|p| p.ends_with(".gitignore")));
        let text = fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(text.starts_with("/[Ll]ibrary/\n/custom-dir/\n"));
        assert_eq!(text.matches("/[Ll]ibrary/").count(), 1);
        assert!(text.contains("/worktrees/") && text.contains("/_Staging/") && text.contains("/.gamedev-studio/"));

        let r2 = initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        assert!(r2.merged.is_empty());
        assert_eq!(fs::read_to_string(root.join(".gitignore")).unwrap(), text);
    }

    #[test]
    fn asset_dirs_only_when_assets_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("Assets")).unwrap();
        initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap();
        assert!(root.join("Assets/_Project/Tests/PlayMode").is_dir());
        assert!(!root.join("Assets/_Project/Scripts/Audio/.gitkeep").exists());
    }

    #[test]
    fn template_rendering_and_escaping() {
        assert_eq!(render_template("a {{X}} {{Y}}", &[("X", "1"), ("{{Y}}", "2")]), "a 1 2");
        assert_eq!(render_template("{{UNKNOWN}}", &[("X", "1")]), "{{UNKNOWN}}");
        assert_eq!(toml_escape(r#"C:\a "b""#), r#"C:\\a \"b\""#);
        assert_eq!(display_path(Path::new(r"\\?\C:\Games\X")), r"C:\Games\X");
        assert!(safe_join(Path::new("/r"), "../x").is_err());
        assert!(safe_join(Path::new("/r"), "/etc/x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::os::unix::fs::symlink(outside.path(), root.join("Docs")).unwrap();
        let err = initialize_project(&opts(root, OverwritePolicy::SkipExisting)).unwrap_err();
        assert!(format!("{err:#}").contains("outside the project root"), "{err:#}");
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    // ----------------------------------------------------------------- starter kits

    #[test]
    fn starter_kits_have_files_and_asmdefs() {
        for k in starter_kits() {
            let files = k.files();
            assert!(files.iter().any(|(p, _)| p.ends_with(".cs")), "{} has C# files", k.id);
            let asmdef = format!("{}.asmdef", k.assembly);
            assert!(files.iter().any(|(p, _)| *p == asmdef), "{} has {asmdef}", k.id);
            for dep in k.requires {
                assert!(starter_kit(dep).is_some(), "{} requires unknown {dep}", k.id);
            }
        }
        assert_eq!(starter_kit("top-down-3d").unwrap().id, "top-down");
        assert!(starter_kit("nope").is_none());
        let core = starter_kit("core").unwrap();
        assert!(core.files().iter().any(|(p, _)| p == "UI/Resources/StarterPauseMenu.uxml"));
    }

    #[test]
    fn install_starter_kit_never_overwrites_edits() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        assert!(install_starter_kit(root, "third-person").is_err(), "needs Assets/");
        fs::create_dir_all(root.join("Assets")).unwrap();
        let r = install_starter_kit(root, "third-person").unwrap();
        assert_eq!(r.kits, vec!["core", "third-person"]);
        assert!(r.written.contains(&"Assets/_Project/Scripts/Starter/ThirdPerson/ThirdPersonController.cs".to_string()));
        assert!(r.written.contains(&"Assets/_Project/Scripts/Starter/Core/Input/StarterInput.cs".to_string()));
        assert!(r.skipped_modified.is_empty());

        let edited = root.join("Assets/_Project/Scripts/Starter/Core/Audio/AudioManager.cs");
        fs::write(&edited, "// mine").unwrap();
        let again = install_starter_kit(root, "third-person").unwrap();
        assert!(again.written.is_empty());
        assert_eq!(again.skipped_modified, vec!["Assets/_Project/Scripts/Starter/Core/Audio/AudioManager.cs".to_string()]);
        assert_eq!(fs::read_to_string(&edited).unwrap(), "// mine");
        assert_eq!(again.unchanged.len() + 1, r.written.len());
        assert!(install_starter_kit(root, "bogus").is_err());
    }

    /// The common-systems kits (settings, save slots, pause, main menu, photo mode, inventory)
    /// install with their whole dependency chain, core first.
    #[test]
    fn system_kits_resolve_dependencies() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("Assets")).unwrap();
        let r = install_starter_kit(t.path(), "pause-menu").unwrap();
        assert_eq!(r.kits, vec!["core", "ui-kit", "accessibility", "settings-menu", "save-slots-ui", "pause-menu"]);
        assert!(r.written.contains(&"Assets/_Project/Scripts/Starter/UIKit/Resources/StarterTheme.uss".to_string()));
        assert!(r.written.contains(&"Assets/_Project/Scripts/Starter/GamePause/GamePauseMenu.cs".to_string()));
        let m = install_starter_kit(t.path(), "main-menu").unwrap();
        assert_eq!(m.kits.last().map(String::as_str), Some("main-menu"));
        assert!(m.written.iter().all(|p| p.contains("/MainMenu/")), "shared kits already installed: {:?}", m.written);
        let inv = install_starter_kit(t.path(), "inventory").unwrap();
        assert_eq!(inv.kits, vec!["core", "ui-kit", "inventory"]);
        // Resources names are global in Unity: every kit's sheet name must be unique
        let mut seen = std::collections::BTreeSet::new();
        for k in starter_kits() {
            for (p, _) in k.files() {
                if p.contains("Resources/") {
                    let name = p.rsplit('/').next().unwrap().to_string();
                    assert!(seen.insert(name.clone()), "duplicate Resources file name {name} ({})", k.id);
                }
            }
        }
    }

    /// System-kit style sheets take every colour from the shared --studio-* theme variables, so
    /// recolouring StarterTheme.uss (or the style bible) restyles all of them.
    #[test]
    fn system_kit_styles_use_theme_variables() {
        let theme_file = starter_kit("ui-kit").unwrap().files().into_iter().find(|(p, _)| p.ends_with("StarterTheme.uss")).unwrap();
        let theme = String::from_utf8(theme_file.1.to_vec()).unwrap();
        let declared: std::collections::BTreeSet<String> = theme
            .lines()
            .filter_map(|l| l.trim().strip_prefix("--").and_then(|r| r.split(':').next()).map(|n| format!("--{}", n.trim())))
            .collect();
        assert!(declared.len() >= 15, "{declared:?}");
        for id in ["ui-kit", "settings-menu", "save-slots-ui", "pause-menu", "main-menu", "photo-mode", "inventory"] {
            let k = starter_kit(id).unwrap();
            let sheets: Vec<(String, String)> =
                k.files().into_iter().filter(|(p, _)| p.ends_with(".uss")).map(|(p, c)| (p, String::from_utf8(c.to_vec()).unwrap())).collect();
            assert!(!sheets.is_empty(), "{id} has a style sheet");
            for (path, css) in sheets {
                let mut uses = 0;
                for (n, line) in css.lines().enumerate() {
                    let l = line.trim();
                    if l.starts_with("--") || l.starts_with("/*") || l.starts_with('*') {
                        continue; // variable declarations (theme) and comments
                    }
                    if let Some((prop, value)) = l.split_once(':') {
                        if prop.trim().contains("color") {
                            assert!(value.contains("var(--studio-") || value.contains("initial"), "{id} {path}:{}: `{l}` must use a --studio-* colour", n + 1);
                        }
                        assert!(!value.contains('#') && !value.contains("rgb"), "{id} {path}:{}: literal colour in `{l}`", n + 1);
                    }
                    let mut rest = l;
                    while let Some(i) = rest.find("var(") {
                        let name: String = rest[i + 4..].chars().take_while(|c| *c != ')').collect();
                        assert!(declared.contains(name.trim()), "{id} {path}:{}: unknown variable {name}", n + 1);
                        uses += 1;
                        rest = &rest[i + 4..];
                    }
                }
                assert!(uses > 0, "{id} {path} uses the theme variables");
            }
        }
    }

    /// Every bundled C# file (bridge + starter kits) must parse with tree-sitter-c-sharp —
    /// the closest thing to a compile we can run without Unity.
    #[test]
    fn all_bundled_csharp_parses() {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().and_then(|x| x.to_str()) == Some("cs") {
                    out.push(p);
                }
            }
        }
        fn errors(node: tree_sitter::Node, src: &str, out: &mut Vec<String>) {
            if node.is_error() || node.is_missing() {
                let pos = node.start_position();
                let text: String = src[node.byte_range()].chars().take(60).collect();
                out.push(format!(
                    "{}:{}: {} `{}`",
                    pos.row + 1,
                    pos.column + 1,
                    if node.is_missing() { format!("missing {}", node.kind()) } else { "syntax error".to_string() },
                    text.replace('\n', " ")
                ));
                return;
            }
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if ch.has_error() {
                    errors(ch, src, out);
                }
            }
        }
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![];
        walk(&base.join("bundle"), &mut files);
        walk(&base.join("starter"), &mut files);
        walk(&base.join("testkits"), &mut files);
        assert!(files.len() >= 50, "expected bridge + starter sources, found {}", files.len());
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        assert!(parser.parse("class A { void F( { }", None).unwrap().root_node().has_error(), "the check must catch errors");
        let mut failures = vec![];
        for f in &files {
            let src = fs::read_to_string(f).unwrap();
            let tree = parser.parse(&src, None).unwrap();
            if tree.root_node().has_error() {
                let mut errs = vec![];
                errors(tree.root_node(), &src, &mut errs);
                failures.push(format!("{}:\n  {}", f.strip_prefix(base).unwrap().display(), errs.join("\n  ")));
            }
            // C# 9 (Unity 2022.3): no file-scoped namespaces or global usings.
            assert!(!src.lines().any(|l| l.trim_start().starts_with("global using ")), "{}: global using", f.display());
            assert!(
                !src.lines().any(|l| l.trim_start().starts_with("namespace ") && l.trim_end().ends_with(';')),
                "{}: file-scoped namespace",
                f.display()
            );
        }
        assert!(failures.is_empty(), "C# syntax errors:\n{}", failures.join("\n"));
    }
}
