//! Plugin SDK: project- or machine-level folders with a `plugin.toml` that add
//!
//! 1. **roles** — specialist personas on top of a built-in base role (its sandbox, write
//!    allowlist and worktree), with their own AGENT.md and tool list; the orchestrator may
//!    assign blueprint tasks to them;
//! 2. **tools** — MCP tools backed by a command (JSON arguments on stdin, JSON result on
//!    stdout), exposed by `gamedev-studio-mcp` to the roles they list;
//! 3. **gates** — commands that must exit 0 in each role worktree before the merge queue
//!    merges a feature;
//! 4. **skills** — Codex skill folders attached like capability skills.
//!
//! Where plugins live: `<project>/.gamedev-agent/plugins/<name>/` (committed with the game)
//! and `<studio data dir>/plugins/<name>/` (installed once per machine, shared by projects).
//! A plugin is active in a project only when `.gamedev-agent/project.toml` lists it under
//! `[plugins] enabled = [...]`.
//!
//! Security: plugin tools and gates run as the user, outside the Codex sandbox. A plugin that
//! declares any tool or gate is therefore inactive until this machine consents to the exact
//! commands it shows; consent is stored in the studio config as name → content hash (every
//! file of the plugin), so any change to the plugin asks again. Children get a cleared
//! environment (a small OS allowlist + the env names the tool declares), a timeout and capped
//! output. Plugins are added only from a local folder or zip — never fetched from the network.
//! See `docs/plugins.md`.

use crate::blueprint::FeatureBlueprint;
use crate::roles::{Role, ALL_ROLES, COMMON_TOOLS};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

pub const MANIFEST: &str = "plugin.toml";
/// Project plugins, relative to the project root.
pub const PROJECT_DIR: &str = ".gamedev-agent/plugins";
pub const MAX_TIMEOUT_SECS: u64 = 900;
const MAX_STDOUT: usize = 1 << 20;
const MAX_STDERR: usize = 64 << 10;
const MAX_PLUGIN_BYTES: u64 = 64 << 20;
const MAX_PLUGIN_FILES: usize = 5000;
const MAX_AGENT_MD: u64 = 64 << 10;

/// Environment variables a plugin child may inherit without declaring them.
const BASE_ENV: &[&str] = &[
    "PATH", "PATHEXT", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "TEMP", "TMP", "TMPDIR", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA",
    "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "USER", "USERNAME", "LOGNAME", "SHELL",
];

fn default_version() -> String {
    "0.1.0".into()
}
fn default_base() -> Role {
    Role::UnitySystems
}
fn yes() -> bool {
    true
}
fn default_tool_timeout() -> u64 {
    60
}
fn default_gate_timeout() -> u64 {
    300
}

/// `plugin.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default, rename = "role")]
    pub roles: Vec<RoleDef>,
    #[serde(default, rename = "tool")]
    pub tools: Vec<ToolDef>,
    #[serde(default, rename = "gate")]
    pub gates: Vec<GateDef>,
    #[serde(default, rename = "skill")]
    pub skills: Vec<SkillDef>,
}

/// `[[role]]` — a persona on top of a built-in base role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleDef {
    pub id: String,
    pub title: String,
    /// Built-in role whose sandbox, write allowlist, worktree and model it uses.
    #[serde(default = "default_base")]
    pub base: Role,
    /// Instructions (markdown, relative to the plugin folder).
    pub agent_md: String,
    /// Tools this persona may call: plugin tool names and/or built-in tool names. Listing any
    /// built-in tool restricts the persona to those (plus the common tools); built-ins never
    /// exceed what the base role may call.
    #[serde(default)]
    pub tools: Vec<String>,
    /// `false`: an advisor that only reads (read-only sandbox, never edits files).
    #[serde(default = "yes")]
    pub worktree: bool,
    #[serde(default)]
    pub description: String,
}

/// `[[tool]]` — an MCP tool backed by a command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    /// argv; `{plugin}`, `{worktree}` and `{project}` are substituted. `python`/`python3`
    /// resolve to whichever Python is on PATH (`python3`, `python`, `py`).
    pub command: Vec<String>,
    #[serde(default = "default_tool_timeout")]
    pub timeout_sec: u64,
    /// Extra environment variable names passed through (e.g. an API key the tool needs).
    #[serde(default)]
    pub env: Vec<String>,
    /// JSON Schema of the arguments (TOML table).
    #[serde(default)]
    pub input_schema: Option<toml::Value>,
    /// …or a JSON file in the plugin folder.
    #[serde(default)]
    pub input_schema_file: Option<String>,
    /// Who sees it: built-in role ids (`unity-systems`), `*`, or persona ids (`reviewer` for
    /// this plugin's own roles, `<plugin>/<role>` for another plugin's).
    #[serde(default)]
    pub roles: Vec<String>,
}

/// `[[gate]]` — must exit 0 in each matching role worktree before the merge queue merges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub command: Vec<String>,
    #[serde(default = "default_gate_timeout")]
    pub timeout_sec: u64,
    #[serde(default)]
    pub env: Vec<String>,
    /// Built-in role ids whose worktrees it runs in (empty or `*` = every role worktree).
    #[serde(default)]
    pub roles: Vec<String>,
}

/// `[[skill]]` — a Codex skill folder (containing SKILL.md) inside the plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillDef {
    pub path: String,
    /// Built-in role ids / persona ids it is attached for (empty = every role).
    #[serde(default)]
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// `<project>/.gamedev-agent/plugins/`
    Project,
    /// `<studio data dir>/plugins/` (shared by every project on this machine)
    Machine,
}

#[derive(Debug, Clone)]
pub struct Plugin {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub scope: Scope,
    /// Content hash of every file (the consent key).
    pub hash: String,
    /// Tool name → JSON input schema.
    pub schemas: BTreeMap<String, Value>,
}

impl Plugin {
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// Runs code on this machine (tools or gates) → needs consent.
    pub fn needs_consent(&self) -> bool {
        !self.manifest.tools.is_empty() || !self.manifest.gates.is_empty()
    }

    pub fn consented(&self, consent: &BTreeMap<String, String>) -> bool {
        !self.needs_consent() || consent.get(self.name()) == Some(&self.hash)
    }

    pub fn persona_id(&self, r: &RoleDef) -> String {
        format!("{}/{}", self.manifest.name, r.id)
    }

    /// Human-readable list of everything this plugin would run (the consent dialog).
    pub fn commands(&self) -> Vec<String> {
        let env = |e: &[String]| if e.is_empty() { String::new() } else { format!(", env: {}", e.join(", ")) };
        let mut out = vec![];
        for t in &self.manifest.tools {
            out.push(format!("tool `{}`: {} (timeout {} s{})", t.name, shell_words(&t.command), t.timeout_sec, env(&t.env)));
        }
        for g in &self.manifest.gates {
            out.push(format!("gate `{}`: {} (timeout {} s{})", g.name, shell_words(&g.command), g.timeout_sec, env(&g.env)));
        }
        out
    }
}

fn shell_words(argv: &[String]) -> String {
    argv.iter().map(|a| if a.contains(' ') || a.is_empty() { format!("\"{a}\"") } else { a.clone() }).collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    pub dir: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct Discovery {
    pub plugins: Vec<Plugin>,
    pub errors: Vec<PluginError>,
}

/// `<studio data dir>/plugins`.
pub fn machine_dir() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("plugins"))
}

pub fn project_dir(root: &Path) -> PathBuf {
    root.join(PROJECT_DIR)
}

/// Project plugins first (they shadow a machine plugin of the same name).
pub fn discover(root: &Path) -> Discovery {
    let mut dirs = vec![(project_dir(root), Scope::Project)];
    if let Some(m) = machine_dir() {
        dirs.push((m, Scope::Machine));
    }
    discover_in(&dirs)
}

pub fn discover_in(dirs: &[(PathBuf, Scope)]) -> Discovery {
    let mut d = Discovery::default();
    for (dir, scope) in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let mut subs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join(MANIFEST).is_file()).collect();
        subs.sort();
        for p in subs {
            match load_plugin(&p, *scope) {
                Ok(pl) => {
                    if let Some(first) = d.plugins.iter().find(|x| x.name() == pl.name()) {
                        d.errors.push(PluginError { dir: p.clone(), message: format!("plugin `{}` is shadowed by {}", pl.name(), first.dir.display()) });
                    } else {
                        d.plugins.push(pl);
                    }
                }
                Err(e) => d.errors.push(PluginError { dir: p.clone(), message: format!("{e:#}") }),
            }
        }
    }
    d
}

/// Parse + validate one plugin folder.
pub fn load_plugin(dir: &Path, scope: Scope) -> Result<Plugin> {
    let mpath = dir.join(MANIFEST);
    let meta = std::fs::metadata(&mpath).with_context(|| format!("reading {}", mpath.display()))?;
    if meta.len() > 256 << 10 {
        bail!("{MANIFEST} is larger than 256 KB");
    }
    let text = std::fs::read_to_string(&mpath).with_context(|| format!("reading {}", mpath.display()))?;
    let manifest: Manifest = toml::from_str(&text).with_context(|| format!("parsing {}", mpath.display()))?;
    let schemas = validate(&manifest, dir)?;
    let hash = content_hash(dir)?;
    Ok(Plugin { manifest, dir: dir.to_path_buf(), scope, hash, schemas })
}

fn ident(s: &str, extra: char, min: usize, max: usize) -> bool {
    let mut cs = s.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_lowercase())
        && s.len() >= min
        && s.len() <= max
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == extra)
}

/// Every tool name the studio itself serves.
pub fn builtin_tools() -> BTreeSet<&'static str> {
    let mut s: BTreeSet<&'static str> = COMMON_TOOLS.iter().copied().collect();
    for r in ALL_ROLES {
        s.extend(r.tools().iter().copied());
    }
    s
}

/// A relative path that stays inside `dir` (no absolute paths, no `..`).
pub fn safe_rel(dir: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    if rel.trim().is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        bail!("`{rel}` must be a relative path inside the plugin folder");
    }
    Ok(dir.join(p))
}

fn is_env_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') && !s.starts_with(|c: char| c.is_ascii_digit())
}

/// Check a manifest against its folder; returns the tools' input schemas.
pub fn validate(m: &Manifest, dir: &Path) -> Result<BTreeMap<String, Value>> {
    let mut errs: Vec<String> = vec![];
    if !ident(&m.name, '-', 2, 40) {
        errs.push(format!("name `{}` must be 2-40 chars of a-z, 0-9 and '-', starting with a letter", m.name));
    }
    let builtins = builtin_tools();
    let own_roles: BTreeSet<&str> = m.roles.iter().map(|r| r.id.as_str()).collect();
    let own_tools: BTreeSet<&str> = m.tools.iter().map(|t| t.name.as_str()).collect();
    let role_ref_ok = |r: &str| -> bool {
        r == "*" || r.parse::<Role>().is_ok() || own_roles.contains(r) || r.split_once('/').is_some_and(|(p, id)| ident(p, '-', 2, 40) && ident(id, '-', 2, 40))
    };
    let mut seen = BTreeSet::new();
    for r in &m.roles {
        if !ident(&r.id, '-', 2, 40) {
            errs.push(format!("role id `{}` must be 2-40 chars of a-z, 0-9 and '-'", r.id));
        }
        if !seen.insert(format!("role:{}", r.id)) {
            errs.push(format!("duplicate role `{}`", r.id));
        }
        if r.title.trim().is_empty() {
            errs.push(format!("role `{}` needs a title", r.id));
        }
        match safe_rel(dir, &r.agent_md) {
            Ok(p) if p.is_file() => {
                if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) > MAX_AGENT_MD {
                    errs.push(format!("role `{}`: {} is larger than 64 KB", r.id, r.agent_md));
                }
            }
            Ok(_) => errs.push(format!("role `{}`: agent_md `{}` not found", r.id, r.agent_md)),
            Err(e) => errs.push(format!("role `{}`: {e}", r.id)),
        }
        for t in &r.tools {
            if !builtins.contains(t.as_str()) && !own_tools.contains(t.as_str()) {
                errs.push(format!("role `{}` lists unknown tool `{t}`", r.id));
            } else if builtins.contains(t.as_str()) && !r.base.may_call(t) {
                errs.push(format!("role `{}`: its base role {} may not call `{t}`", r.id, r.base));
            }
        }
    }
    let mut schemas = BTreeMap::new();
    for t in &m.tools {
        if !ident(&t.name, '_', 3, 48) {
            errs.push(format!("tool name `{}` must be 3-48 chars of a-z, 0-9 and '_', starting with a letter", t.name));
        }
        if builtins.contains(t.name.as_str()) {
            errs.push(format!("tool `{}` collides with a built-in studio tool", t.name));
        }
        if !seen.insert(format!("tool:{}", t.name)) {
            errs.push(format!("duplicate tool `{}`", t.name));
        }
        if t.description.trim().is_empty() {
            errs.push(format!("tool `{}` needs a description (agents read it)", t.name));
        }
        check_command(&format!("tool `{}`", t.name), &t.command, t.timeout_sec, &t.env, &mut errs);
        if t.roles.is_empty() && !m.roles.iter().any(|r| r.tools.contains(&t.name)) {
            errs.push(format!("tool `{}` is not offered to any role (set `roles`, or list it in a [[role]]'s tools)", t.name));
        }
        for r in &t.roles {
            if !role_ref_ok(r) {
                errs.push(format!("tool `{}`: unknown role `{r}`", t.name));
            }
        }
        let schema = match (&t.input_schema, &t.input_schema_file) {
            (Some(_), Some(_)) => {
                errs.push(format!("tool `{}`: use input_schema or input_schema_file, not both", t.name));
                None
            }
            (Some(v), None) => serde_json::to_value(v).ok(),
            (None, Some(f)) => match safe_rel(dir, f).and_then(|p| std::fs::read_to_string(&p).with_context(|| format!("reading {f}"))) {
                Ok(text) => match serde_json::from_str::<Value>(&text) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        errs.push(format!("tool `{}`: {f} is not JSON: {e}", t.name));
                        None
                    }
                },
                Err(e) => {
                    errs.push(format!("tool `{}`: {e:#}", t.name));
                    None
                }
            },
            (None, None) => Some(json!({"type": "object", "properties": {}, "additionalProperties": true})),
        };
        if let Some(s) = schema {
            if s.get("type").and_then(Value::as_str) != Some("object") {
                errs.push(format!("tool `{}`: input schema must be a JSON Schema with \"type\": \"object\"", t.name));
            } else {
                schemas.insert(t.name.clone(), s);
            }
        }
    }
    for g in &m.gates {
        if !ident(&g.name, '-', 2, 48) {
            errs.push(format!("gate name `{}` must be 2-48 chars of a-z, 0-9 and '-'", g.name));
        }
        if !seen.insert(format!("gate:{}", g.name)) {
            errs.push(format!("duplicate gate `{}`", g.name));
        }
        check_command(&format!("gate `{}`", g.name), &g.command, g.timeout_sec, &g.env, &mut errs);
        for r in &g.roles {
            if !(r == "*" || r.parse::<Role>().is_ok_and(|r| r.needs_worktree())) {
                errs.push(format!("gate `{}`: `{r}` is not a role with a worktree", g.name));
            }
        }
    }
    for s in &m.skills {
        match safe_rel(dir, &s.path) {
            Ok(p) if p.join("SKILL.md").is_file() => {
                if p.file_name().and_then(|n| n.to_str()).is_none_or(|n| !ident(n, '-', 2, 64)) {
                    errs.push(format!("skill folder `{}` must be named like a skill (a-z, 0-9, '-')", s.path));
                }
            }
            Ok(_) => errs.push(format!("skill `{}` has no SKILL.md", s.path)),
            Err(e) => errs.push(format!("skill: {e}")),
        }
        for r in &s.roles {
            if !role_ref_ok(r) {
                errs.push(format!("skill `{}`: unknown role `{r}`", s.path));
            }
        }
    }
    if m.roles.is_empty() && m.tools.is_empty() && m.gates.is_empty() && m.skills.is_empty() {
        errs.push("the plugin declares nothing ([[role]], [[tool]], [[gate]] or [[skill]])".into());
    }
    if !errs.is_empty() {
        bail!("invalid {MANIFEST}:\n- {}", errs.join("\n- "));
    }
    Ok(schemas)
}

fn check_command(what: &str, argv: &[String], timeout: u64, env: &[String], errs: &mut Vec<String>) {
    if argv.is_empty() || argv[0].trim().is_empty() {
        errs.push(format!("{what}: command must not be empty"));
    }
    if !(1..=MAX_TIMEOUT_SECS).contains(&timeout) {
        errs.push(format!("{what}: timeout_sec must be 1..={MAX_TIMEOUT_SECS}"));
    }
    for e in env {
        if !is_env_name(e) {
            errs.push(format!("{what}: `{e}` is not an environment variable name"));
        }
    }
}

/// Hash of every file in the plugin folder (sorted paths + contents; symlinks rejected).
pub fn content_hash(dir: &Path) -> Result<String> {
    let mut files = vec![];
    let mut total = 0u64;
    for e in walkdir::WalkDir::new(dir).follow_links(false).sort_by_file_name() {
        let e = e?;
        if e.file_type().is_symlink() {
            bail!("{} is a symlink — plugins must be plain files", e.path().display());
        }
        if !e.file_type().is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy();
        if name == ".DS_Store" || name == "Thumbs.db" {
            continue;
        }
        total += e.metadata()?.len();
        if total > MAX_PLUGIN_BYTES || files.len() >= MAX_PLUGIN_FILES {
            bail!("plugin folder {} is too large (max {} MB / {MAX_PLUGIN_FILES} files)", dir.display(), MAX_PLUGIN_BYTES >> 20);
        }
        let rel = e.path().strip_prefix(dir)?.to_string_lossy().replace('\\', "/");
        files.push((rel, std::fs::read(e.path())?));
    }
    Ok(crate::capabilities::tree_hash(&files))
}

// ---------------------------------------------------------- project.toml

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectPluginSettings {
    #[serde(default)]
    pub enabled: BTreeSet<String>,
}

fn read_project_toml(root: &Path) -> Result<toml::Table> {
    let p = crate::capabilities::ProjectCapabilities::path(root);
    match std::fs::read_to_string(&p) {
        Ok(t) => t.parse::<toml::Table>().with_context(|| format!("parsing {}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
    }
}

/// `[plugins]` of `.gamedev-agent/project.toml`.
pub fn project_settings(root: &Path) -> ProjectPluginSettings {
    read_project_toml(root).ok().and_then(|t| t.get("plugins").cloned()).and_then(|v| v.try_into().ok()).unwrap_or_default()
}

/// Enable/disable a plugin for this project (everything else in project.toml is kept).
pub fn set_enabled(root: &Path, name: &str, on: bool) -> Result<()> {
    let mut caps = crate::capabilities::ProjectCapabilities::load(root)?;
    let mut s = project_settings(root);
    if on {
        s.enabled.insert(name.to_owned());
    } else {
        s.enabled.remove(name);
    }
    caps.other.insert("plugins".into(), toml::Value::try_from(&s)?);
    caps.save(root)
}

// --------------------------------------------------------------- active

/// The plugins a project actually uses on this machine.
#[derive(Debug, Clone, Default)]
pub struct Active {
    pub plugins: Vec<Plugin>,
    /// Enabled but not usable: (name, why).
    pub blocked: Vec<(String, String)>,
}

pub fn active(root: &Path, consent: &BTreeMap<String, String>) -> Active {
    active_from(discover(root).plugins, &project_settings(root).enabled, consent)
}

pub fn active_from(found: Vec<Plugin>, enabled: &BTreeSet<String>, consent: &BTreeMap<String, String>) -> Active {
    let mut a = Active::default();
    for name in enabled {
        match found.iter().find(|p| p.name() == name) {
            None => a.blocked.push((name.clone(), "enabled in project.toml but not installed (add it to .gamedev-agent/plugins/ or this machine's plugin folder)".into())),
            Some(p) if !p.consented(consent) => a.blocked.push((
                name.clone(),
                if consent.contains_key(name) { "changed since you allowed it — review and allow it again (Settings → Plugins)".into() } else { "runs commands on this machine — allow it in Settings → Plugins".into() },
            )),
            Some(p) => a.plugins.push(p.clone()),
        }
    }
    a
}

// ------------------------------------------------------------- personas

#[derive(Debug, Clone, PartialEq)]
pub struct Persona {
    /// `<plugin>/<role>`
    pub id: String,
    pub title: String,
    pub description: String,
    pub base: Role,
    /// `false`: read-only advisor.
    pub writes: bool,
    /// Appended to the developer instructions.
    pub instructions: String,
    pub tools: Vec<String>,
}

pub fn personas(plugins: &[Plugin]) -> Vec<Persona> {
    let mut out = vec![];
    for p in plugins {
        for r in &p.manifest.roles {
            let md = safe_rel(&p.dir, &r.agent_md).ok().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
            let id = p.persona_id(r);
            let mut instructions = format!("# Plugin role: {} (`{id}`, plugin {} {})\n\n{}\n", r.title, p.name(), p.manifest.version, md.trim());
            if !r.worktree {
                instructions += "\nYou are an advisor: your sandbox is read-only. Inspect, run read-only tools and report findings with concrete suggestions; do not edit files.\n";
            }
            out.push(Persona { id, title: r.title.clone(), description: r.description.clone(), base: r.base, writes: r.worktree, instructions, tools: r.tools.clone() });
        }
    }
    out
}

pub fn find_persona<'a>(personas: &'a [Persona], id: &str) -> Option<&'a Persona> {
    personas.iter().find(|p| p.id == id)
}

/// Extra text for the orchestrator's drafting prompt ("" without plugin roles).
pub fn planner_hint(personas: &[Persona]) -> String {
    if personas.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "\n\nPLUGIN ROLES (optional specialists from this project's plugins). To give a task to one, set the task's `role` to its base role and `persona` to its id; for every other task set `persona` to \"\":",
    );
    for p in personas {
        s += &format!(
            "\n- `{}` — {} (base {}{}){}",
            p.id,
            p.title,
            p.base,
            if p.writes { "" } else { ", read-only advisor" },
            if p.description.is_empty() { String::new() } else { format!(": {}", p.description) }
        );
    }
    s
}

/// The blueprint output schema with a `persona` field on tasks (unchanged without personas).
pub fn blueprint_schema_with(personas: &[Persona]) -> Value {
    let mut schema = crate::blueprint::blueprint_schema();
    if personas.is_empty() {
        return schema;
    }
    let ids: Vec<Value> = std::iter::once(Value::from("")).chain(personas.iter().map(|p| Value::from(p.id.clone()))).collect();
    if let Some(task) = schema.pointer_mut("/properties/tasks/items") {
        task["properties"]["persona"] = json!({"type": "string", "enum": ids});
        if let Some(req) = task["required"].as_array_mut() {
            req.push("persona".into());
        }
    }
    schema
}

/// Drop unknown personas and give persona tasks their persona's base role.
pub fn normalize_blueprint(personas: &[Persona], bp: &mut FeatureBlueprint) {
    for t in &mut bp.tasks {
        let id = t.persona.as_deref().map(str::trim).unwrap_or("").to_owned();
        match find_persona(personas, &id) {
            Some(p) if !id.is_empty() => {
                t.role = p.base;
                t.persona = Some(id);
                if !bp.activated_agents.contains(&p.base) {
                    bp.activated_agents.push(p.base);
                }
            }
            _ => t.persona = None,
        }
    }
}

// --------------------------------------------------------------- tools

fn role_matches(list: &[String], plugin: &Plugin, role: Role, persona: Option<&str>) -> bool {
    list.iter().any(|r| {
        r == "*" || r == role.dir() || persona.is_some_and(|pid| r == pid || plugin.manifest.roles.iter().any(|own| own.id == *r && plugin.persona_id(own) == pid))
    })
}

/// Plugin tools an agent of `role` (optionally running as `persona`) may call.
pub fn visible_tools<'a>(plugins: &'a [Plugin], role: Role, persona: Option<&str>) -> Vec<(&'a Plugin, &'a ToolDef)> {
    let ps = personas(plugins);
    let granted: Vec<String> = persona.and_then(|id| find_persona(&ps, id)).map(|p| p.tools.clone()).unwrap_or_default();
    let mut out = vec![];
    for p in plugins {
        for t in &p.manifest.tools {
            if role_matches(&t.roles, p, role, persona) || granted.contains(&t.name) {
                out.push((p, t));
            }
        }
    }
    out
}

/// Is a built-in tool visible for this persona? (The base role's allowlist is checked separately.)
pub fn builtin_visible(plugins: &[Plugin], persona: Option<&str>, name: &str) -> bool {
    let Some(id) = persona else { return true };
    let ps = personas(plugins);
    let Some(p) = find_persona(&ps, id) else { return true };
    let builtins = builtin_tools();
    let listed: Vec<&String> = p.tools.iter().filter(|t| builtins.contains(t.as_str())).collect();
    listed.is_empty() || COMMON_TOOLS.contains(&name) || listed.iter().any(|t| *t == name)
}

/// `tools/list` entry for a plugin tool.
pub fn tool_json(p: &Plugin, t: &ToolDef) -> Value {
    json!({
        "name": t.name,
        "description": format!("[plugin {}] {}", p.name(), t.description),
        "inputSchema": p.schemas.get(&t.name).cloned().unwrap_or_else(|| json!({"type": "object"})),
    })
}

/// Context handed to plugin children (also as `STUDIO_*` environment variables).
#[derive(Debug, Clone)]
pub struct RunCtx {
    pub project: PathBuf,
    pub worktree: PathBuf,
    pub role: Role,
    pub idea: Option<String>,
    pub persona: Option<String>,
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) { vec![".exe".into(), ".cmd".into(), ".bat".into(), String::new()] } else { vec![String::new()] };
    for d in std::env::split_paths(&path) {
        for e in &exts {
            let p = d.join(format!("{name}{e}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn resolve_program(first: &str, plugin_dir: &Path) -> PathBuf {
    if first == "python" || first == "python3" {
        for cand in ["python3", "python", "py"] {
            if let Some(p) = find_in_path(cand) {
                // the Windows Store alias stub in WindowsApps opens the Store instead of running Python
                if cfg!(windows) && p.to_string_lossy().to_ascii_lowercase().contains("windowsapps") {
                    continue;
                }
                return p;
            }
        }
        return PathBuf::from(first);
    }
    let p = Path::new(first);
    if p.is_absolute() {
        p.to_path_buf()
    } else if first.contains('/') || first.contains('\\') {
        plugin_dir.join(p)
    } else {
        PathBuf::from(first)
    }
}

fn substitute(arg: &str, plugin_dir: &Path, ctx: &RunCtx) -> String {
    let s = |p: &Path| p.to_string_lossy().into_owned();
    arg.replace("{plugin}", &s(plugin_dir)).replace("{worktree}", &s(&ctx.worktree)).replace("{project}", &s(&ctx.project))
}

/// The child process for a tool or gate: cwd = the agent's worktree, cleared environment.
pub fn command_for(plugin: &Plugin, argv: &[String], env_names: &[String], ctx: &RunCtx) -> Result<tokio::process::Command> {
    let Some(first) = argv.first() else { bail!("empty command") };
    let program = resolve_program(&substitute(first, &plugin.dir, ctx), &plugin.dir);
    let mut cmd = studio_proc::tokio_command(&program);
    cmd.args(argv[1..].iter().map(|a| substitute(a, &plugin.dir, ctx)));
    cmd.current_dir(&ctx.worktree);
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        let key = k.to_string_lossy().to_ascii_uppercase();
        let declared = env_names.iter().any(|n| if cfg!(windows) { n.eq_ignore_ascii_case(&key) } else { *n == k.to_string_lossy() });
        if BASE_ENV.contains(&key.as_str()) || declared {
            cmd.env(k, v);
        }
    }
    cmd.env("STUDIO_PLUGIN_DIR", &plugin.dir)
        .env("STUDIO_PLUGIN", plugin.name())
        .env("STUDIO_PROJECT_ROOT", &ctx.project)
        .env("STUDIO_WORKTREE", &ctx.worktree)
        .env("STUDIO_AGENT_ROLE", ctx.role.dir())
        .env("STUDIO_IDEA_ID", ctx.idea.clone().unwrap_or_default())
        .env("STUDIO_PERSONA", ctx.persona.clone().unwrap_or_default())
        // never leave __pycache__ in the plugin folder (it would change the consent hash)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONUTF8", "1");
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    Ok(cmd)
}

/// Run a child with `input` on stdin; returns (exit code, stdout, stderr). Timeout → error.
pub async fn run_child(mut cmd: tokio::process::Command, input: &[u8], timeout: Duration) -> Result<(Option<i32>, String, String)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut child = cmd.spawn().context("starting the plugin command")?;
    let mut stdin = child.stdin.take();
    let input = input.to_vec();
    let writer = tokio::spawn(async move {
        if let Some(s) = stdin.as_mut() {
            let _ = s.write_all(&input).await;
            let _ = s.shutdown().await;
        }
    });
    let mut so = child.stdout.take().context("no stdout")?;
    let mut se = child.stderr.take().context("no stderr")?;
    let out_t = tokio::spawn(async move {
        let mut b = vec![];
        let _ = (&mut so).take(MAX_STDOUT as u64 + 1).read_to_end(&mut b).await;
        b
    });
    let err_t = tokio::spawn(async move {
        let mut b = vec![];
        let _ = (&mut se).take(MAX_STDERR as u64).read_to_end(&mut b).await;
        b
    });
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(s) => s?,
        Err(_) => {
            let _ = child.kill().await;
            bail!("timed out after {} s", timeout.as_secs());
        }
    };
    let _ = writer.await;
    let out = out_t.await.unwrap_or_default();
    if out.len() > MAX_STDOUT {
        bail!("produced more than {} KB of output", MAX_STDOUT >> 10);
    }
    let err = err_t.await.unwrap_or_default();
    Ok((status.code(), String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned()))
}

/// stdout → result: the whole output as JSON, else its last line that is JSON, else `{"output": text}`.
pub fn parse_output(stdout: &str) -> Value {
    if let Ok(v) = serde_json::from_str::<Value>(stdout.trim()) {
        return v;
    }
    if let Some(v) = stdout.lines().rev().map(str::trim).filter(|l| l.starts_with('{') || l.starts_with('[')).find_map(|l| serde_json::from_str::<Value>(l).ok()) {
        return v;
    }
    json!({"output": stdout.trim()})
}

fn tail(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.len() <= n {
        return t.to_owned();
    }
    let mut i = t.len() - n;
    while !t.is_char_boundary(i) {
        i += 1;
    }
    format!("…{}", &t[i..])
}

/// Call a plugin tool: arguments as JSON on stdin, result from stdout.
pub async fn run_tool(plugin: &Plugin, tool: &ToolDef, args: &Value, ctx: &RunCtx) -> Result<Value> {
    if !args.is_object() && !args.is_null() {
        bail!("arguments must be a JSON object");
    }
    let input = serde_json::to_vec(&if args.is_null() { json!({}) } else { args.clone() })?;
    let cmd = command_for(plugin, &tool.command, &tool.env, ctx)?;
    let (code, out, err) = run_child(cmd, &input, Duration::from_secs(tool.timeout_sec.clamp(1, MAX_TIMEOUT_SECS))).await.with_context(|| format!("plugin tool `{}`", tool.name))?;
    if code != Some(0) {
        bail!("plugin tool `{}` ({}) exited with {}: {}", tool.name, plugin.name(), code.map(|c| c.to_string()).unwrap_or_else(|| "a signal".into()), tail(if err.trim().is_empty() { &out } else { &err }, 2000));
    }
    Ok(parse_output(&out))
}

// --------------------------------------------------------------- gates

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateResult {
    pub plugin: String,
    pub gate: String,
    pub role: String,
    pub ok: bool,
    pub exit_code: Option<i32>,
    /// Tail of stdout + stderr.
    pub output: String,
    pub duration_ms: u64,
}

pub fn gates_for(plugins: &[Plugin], role: Role) -> Vec<(&Plugin, &GateDef)> {
    if !role.needs_worktree() {
        return vec![];
    }
    plugins.iter().flat_map(|p| p.manifest.gates.iter().map(move |g| (p, g))).filter(|(_, g)| g.roles.is_empty() || g.roles.iter().any(|r| r == "*" || r == role.dir())).collect()
}

/// Run one gate in `ctx.worktree` (stdin: `{"role","idea","worktree","project"}`).
pub async fn run_gate(plugin: &Plugin, gate: &GateDef, ctx: &RunCtx) -> GateResult {
    let started = Instant::now();
    let input = json!({"role": ctx.role.dir(), "idea": ctx.idea, "worktree": ctx.worktree, "project": ctx.project}).to_string();
    let r = match command_for(plugin, &gate.command, &gate.env, ctx) {
        Ok(cmd) => run_child(cmd, input.as_bytes(), Duration::from_secs(gate.timeout_sec.clamp(1, MAX_TIMEOUT_SECS))).await,
        Err(e) => Err(e),
    };
    let (ok, exit_code, output) = match r {
        Ok((code, out, err)) => (code == Some(0), code, tail(&format!("{}\n{}", out.trim(), err.trim()), 4000)),
        Err(e) => (false, None, format!("{e:#}")),
    };
    GateResult { plugin: plugin.name().to_owned(), gate: gate.name.clone(), role: ctx.role.dir().to_owned(), ok, exit_code, output, duration_ms: started.elapsed().as_millis() as u64 }
}

/// One-line summary of failed gates ("" when all passed).
pub fn gate_failures(results: &[GateResult]) -> String {
    results
        .iter()
        .filter(|r| !r.ok)
        .map(|r| format!("{}/{} in {}: {}", r.plugin, r.gate, r.role, tail(r.output.lines().last().unwrap_or(""), 160)))
        .collect::<Vec<_>>()
        .join("; ")
}

// --------------------------------------------------------------- skills

/// Skill roots for `skills/extraRoots/set` (each declared skill's parent folder).
pub fn skill_roots(plugins: &[Plugin]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for p in plugins {
        for s in &p.manifest.skills {
            if let Some(parent) = safe_rel(&p.dir, &s.path).ok().and_then(|d| d.parent().map(Path::to_path_buf)) {
                if !out.contains(&parent) {
                    out.push(parent);
                }
            }
        }
    }
    out
}

/// Skills to attach for a turn: (name, SKILL.md path).
pub fn skills_for(plugins: &[Plugin], role: Role, persona: Option<&str>) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = vec![];
    for p in plugins {
        for s in &p.manifest.skills {
            if !(s.roles.is_empty() || role_matches(&s.roles, p, role, persona)) {
                continue;
            }
            let Ok(dir) = safe_rel(&p.dir, &s.path) else { continue };
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !out.iter().any(|(n, _)| *n == name) && dir.join("SKILL.md").is_file() {
                out.push((name, dir.join("SKILL.md")));
            }
        }
    }
    out
}

// --------------------------------------------------------------- import

/// Copy a plugin from a local folder or `.zip` into `dest_parent/<name>/` (validated first;
/// an existing copy is replaced, which also invalidates its consent). No network access.
pub fn import(src: &Path, dest_parent: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dest_parent).with_context(|| format!("creating {}", dest_parent.display()))?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    let staging = dest_parent.join(format!(".import-{nanos}"));
    std::fs::create_dir_all(&staging)?;
    let r = (|| -> Result<PathBuf> {
        let is_zip = src.is_file() && src.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if is_zip {
            extract_zip(src, &staging)?;
        } else if src.is_dir() {
            copy_tree(src, &staging)?;
        } else {
            bail!("{} is not a folder or a .zip", src.display());
        }
        let root = plugin_root(&staging)?;
        let pl = load_plugin(&root, Scope::Machine)?;
        let dest = dest_parent.join(pl.name());
        if dest.exists() {
            std::fs::remove_dir_all(&dest).with_context(|| format!("replacing {}", dest.display()))?;
        }
        std::fs::rename(&root, &dest).with_context(|| format!("installing into {}", dest.display()))?;
        Ok(dest)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    r
}

/// The folder holding plugin.toml: the root itself or its single top-level folder.
fn plugin_root(dir: &Path) -> Result<PathBuf> {
    if dir.join(MANIFEST).is_file() {
        return Ok(dir.to_path_buf());
    }
    let subs: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    match subs.as_slice() {
        [one] if one.join(MANIFEST).is_file() => Ok(one.clone()),
        _ => bail!("no {MANIFEST} at the top of the plugin (or in its single top-level folder)"),
    }
}

fn copy_tree(src: &Path, dest: &Path) -> Result<()> {
    let mut total = 0u64;
    let mut n = 0usize;
    for e in walkdir::WalkDir::new(src).follow_links(false) {
        let e = e?;
        let rel = e.path().strip_prefix(src)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        if rel.components().any(|c| c.as_os_str() == ".git") {
            continue;
        }
        if e.file_type().is_symlink() {
            bail!("{} is a symlink — plugins must be plain files", e.path().display());
        }
        let to = dest.join(rel);
        if e.file_type().is_dir() {
            std::fs::create_dir_all(&to)?;
        } else {
            total += e.metadata()?.len();
            n += 1;
            if total > MAX_PLUGIN_BYTES || n > MAX_PLUGIN_FILES {
                bail!("plugin is too large (max {} MB / {MAX_PLUGIN_FILES} files)", MAX_PLUGIN_BYTES >> 20);
            }
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

fn extract_zip(zip_path: &Path, dest: &Path) -> Result<()> {
    let f = std::fs::File::open(zip_path)?;
    let mut zip = zip::ZipArchive::new(f).context("not a zip archive")?;
    if zip.len() > MAX_PLUGIN_FILES {
        bail!("archive has too many entries");
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        let Some(rel) = e.enclosed_name() else { bail!("unsafe path in archive: {}", e.name().map(|n| n.into_owned()).unwrap_or_else(|_| "?".into())) };
        if e.is_symlink() {
            bail!("archive entry {} is a symlink", rel.display());
        }
        let to = dest.join(&rel);
        if e.is_dir() {
            std::fs::create_dir_all(&to)?;
            continue;
        }
        total += e.size();
        if total > MAX_PLUGIN_BYTES {
            bail!("archive expands beyond {} MB", MAX_PLUGIN_BYTES >> 20);
        }
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut w = std::fs::File::create(&to)?;
        std::io::copy(&mut std::io::Read::take(&mut e, MAX_PLUGIN_BYTES), &mut w)?;
    }
    Ok(())
}

// ------------------------------------------------------------ engine glue

impl crate::engine::Studio {
    /// Plugins active in this project on this machine (enabled + consented).
    pub fn active_plugins(&self) -> Active {
        active(&self.paths.root, &self.config().plugin_consent)
    }

    pub fn plugin_personas(&self) -> Vec<Persona> {
        personas(&self.active_plugins().plugins)
    }

    /// Run every plugin gate in the role worktrees of `idea`; results are stored for the UI
    /// (`plugin_gate_results`). `Err(summary)` when a gate failed.
    pub async fn run_plugin_gates(&self, idea: &str, roles: &[Role]) -> std::result::Result<Vec<GateResult>, String> {
        let plugins = self.active_plugins().plugins;
        let mut results = vec![];
        for &role in roles {
            let gates = gates_for(&plugins, role);
            if gates.is_empty() {
                continue;
            }
            let wt = self.worktrees.path_for(&format!("{}-{idea}", role.dir()));
            if !wt.is_dir() {
                continue;
            }
            let ctx = RunCtx { project: self.paths.root.clone(), worktree: wt, role, idea: Some(idea.to_owned()), persona: None };
            for (p, g) in gates {
                results.push(run_gate(p, g, &ctx).await);
            }
        }
        if !results.is_empty() {
            let _ = self.db.meta_set(&format!("plugin-gates:{idea}"), &serde_json::to_string(&results).unwrap_or_default());
        }
        let failed = gate_failures(&results);
        if failed.is_empty() {
            Ok(results)
        } else {
            Err(format!("plugin gate(s) failed — fix and re-run the merge queue: {failed}"))
        }
    }

    /// Run the merge queue again for a finished feature (e.g. after fixing what a plugin gate
    /// reported). A no-op while it is still executing.
    pub fn rerun_merge_queue(self: std::sync::Arc<Self>, idea: String) {
        tokio::spawn(async move {
            if let Err(err) = self.clone().check_finished_merge(&idea).await {
                self.log(crate::events::Level::Warn, "merge-queue", format!("{idea}: {err:#}"));
            }
        });
    }

    /// Last plugin gate run for `idea` (shown on the feature card).
    pub fn plugin_gate_results(&self, idea: &str) -> Vec<GateResult> {
        self.db.meta_get(&format!("plugin-gates:{idea}")).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marker argument: the test binary re-runs itself as a plugin child.
    const CHILD: &str = "GDS_PLUGIN_CHILD_MARKER";

    /// Not a real test: with the marker argument this process acts as a plugin command (echo
    /// stdin, report its cwd/env, or fail), which works on Windows CI as well as Unix.
    #[test]
    fn plugin_child_process() {
        let args: Vec<String> = std::env::args().collect();
        if !args.iter().any(|a| a == CHILD) {
            return;
        }
        use std::io::{Read, Write};
        let mut input = String::new();
        let _ = std::io::stdin().read_to_string(&mut input);
        if args.iter().any(|a| a == "fail") {
            eprintln!("gate says: Debug.Log found in Assets/_Project/Scripts/A.cs:3");
            std::process::exit(3);
        }
        if args.iter().any(|a| a == "sleep") {
            std::thread::sleep(Duration::from_secs(30));
        }
        let v = json!({
            "echo": serde_json::from_str::<Value>(&input).unwrap_or(Value::Null),
            "cwd": std::env::current_dir().unwrap(),
            "role": std::env::var("STUDIO_AGENT_ROLE").ok(),
            "persona": std::env::var("STUDIO_PERSONA").ok(),
            "pluginDir": std::env::var("STUDIO_PLUGIN_DIR").ok(),
            "declared": std::env::var("GDS_DECLARED").ok(),
            "leaked": std::env::var("CARGO_MANIFEST_DIR").ok(),
            "noPyc": std::env::var("PYTHONDONTWRITEBYTECODE").ok(),
        });
        let mut o = std::io::stdout();
        // libtest has already printed "test … ... " without a newline
        let _ = writeln!(o, "\n{v}");
        let _ = o.flush();
        std::process::exit(0);
    }

    fn child_argv(extra: &[&str]) -> Vec<String> {
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let mut v = vec![exe, "plugins::tests::plugin_child_process".into(), "--exact".into(), "--nocapture".into(), "--test-threads=1".into(), CHILD.into()];
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    }

    fn toml_argv(argv: &[String]) -> String {
        format!("[{}]", argv.iter().map(|a| toml::Value::String(a.clone()).to_string()).collect::<Vec<_>>().join(", "))
    }

    fn write_plugin(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join("roles")).unwrap();
        std::fs::create_dir_all(dir.join("skills/csharp-style")).unwrap();
        std::fs::write(dir.join("roles/reviewer.md"), "Review C# for allocations in Update().").unwrap();
        std::fs::write(dir.join("skills/csharp-style/SKILL.md"), "---\nname: csharp-style\ndescription: house style\n---\nUse PascalCase.").unwrap();
        std::fs::write(dir.join(MANIFEST), body).unwrap();
    }

    fn full_manifest(tool_cmd: &str, gate_cmd: &str) -> String {
        format!(
            r#"name = "lint-gate"
version = "1.2.0"
description = "House rules"

[[role]]
id = "reviewer"
title = "Code Reviewer"
base = "qa-telemetry"
agent_md = "roles/reviewer.md"
tools = ["todo_scan", "unity_compile", "unity_console"]
worktree = false
description = "reviews C# diffs"

[[tool]]
name = "todo_scan"
description = "List TODO/FIXME comments"
command = {tool_cmd}
timeout_sec = 30
env = ["GDS_DECLARED"]
roles = ["unity-systems"]
[tool.input_schema]
type = "object"
[tool.input_schema.properties.paths]
type = "array"
items = {{ type = "string" }}

[[gate]]
name = "no-debug-log"
command = {gate_cmd}
roles = ["unity-systems"]

[[skill]]
path = "skills/csharp-style"
roles = ["unity-systems", "reviewer"]
"#
        )
    }

    fn sample(dir: &Path) -> Plugin {
        write_plugin(dir, &full_manifest(&toml_argv(&child_argv(&[])), &toml_argv(&child_argv(&["fail"]))));
        load_plugin(dir, Scope::Project).unwrap()
    }

    #[test]
    fn manifest_parses_with_defaults() {
        let d = tempfile::tempdir().unwrap();
        let p = sample(&d.path().join("lint-gate"));
        assert_eq!(p.name(), "lint-gate");
        assert_eq!(p.manifest.version, "1.2.0");
        let r = &p.manifest.roles[0];
        assert_eq!((r.base, r.worktree), (Role::QaTelemetry, false));
        assert_eq!(p.manifest.gates[0].timeout_sec, 300);
        assert_eq!(p.schemas["todo_scan"]["properties"]["paths"]["type"], "array");
        assert!(p.needs_consent());
        assert_eq!(p.commands().len(), 2);
        assert!(p.commands()[0].contains("env: GDS_DECLARED"));
        assert_eq!(p.hash.len(), 64);

        let minimal = d.path().join("skills-only");
        std::fs::create_dir_all(minimal.join("s/my-skill")).unwrap();
        std::fs::write(minimal.join("s/my-skill/SKILL.md"), "x").unwrap();
        std::fs::write(minimal.join(MANIFEST), "name = \"skills-only\"\n[[skill]]\npath = \"s/my-skill\"\n").unwrap();
        let m = load_plugin(&minimal, Scope::Machine).unwrap();
        assert_eq!(m.manifest.version, "0.1.0");
        assert!(!m.needs_consent(), "skills-only plugins run nothing");
    }

    fn validation_error(body: &str) -> String {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("p");
        write_plugin(&dir, body);
        format!("{:#}", load_plugin(&dir, Scope::Project).unwrap_err())
    }

    #[test]
    fn manifest_validation_errors() {
        let e = validation_error("name = \"Bad Name\"\n[[skill]]\npath = \"skills/csharp-style\"\n");
        assert!(e.contains("name `Bad Name`"), "{e}");
        let e = validation_error("name = \"x1\"\nunknown = 1\n");
        assert!(e.contains("unknown field"), "{e}");
        let e = validation_error("name = \"x1\"\n");
        assert!(e.contains("declares nothing"), "{e}");
        let e = validation_error(
            "name = \"x1\"\n[[tool]]\nname = \"unity_compile\"\ndescription = \"d\"\ncommand = []\ntimeout_sec = 0\nroles = [\"wizard\"]\nenv = [\"lower\"]\n",
        );
        for needle in ["collides with a built-in", "command must not be empty", "timeout_sec must be", "unknown role `wizard`", "`lower` is not an environment variable"] {
            assert!(e.contains(needle), "missing `{needle}` in {e}");
        }
        let e = validation_error("name = \"x1\"\n[[role]]\nid = \"r1\"\ntitle = \"R\"\nagent_md = \"../outside.md\"\ntools = [\"nope\", \"unity_live_eval\"]\nbase = \"audio-sound\"\n");
        assert!(e.contains("relative path inside the plugin folder"), "{e}");
        assert!(e.contains("unknown tool `nope`"), "{e}");
        assert!(e.contains("may not call `unity_live_eval`"), "{e}");
        let e = validation_error("name = \"x1\"\n[[gate]]\nname = \"g1\"\ncommand = [\"x\"]\nroles = [\"orchestrator\"]\n[[skill]]\npath = \"missing\"\n");
        assert!(e.contains("not a role with a worktree"), "{e}");
        assert!(e.contains("has no SKILL.md"), "{e}");
        let e = validation_error("name = \"x1\"\n[[tool]]\nname = \"orphan\"\ndescription = \"d\"\ncommand = [\"x\"]\n");
        assert!(e.contains("not offered to any role"), "{e}");
    }

    #[test]
    fn consent_is_keyed_by_content_hash() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("lint-gate");
        let p = sample(&dir);
        let enabled: BTreeSet<String> = ["lint-gate".to_string(), "missing".to_string()].into();
        let mut consent = BTreeMap::new();
        let a = active_from(vec![p.clone()], &enabled, &consent);
        assert!(a.plugins.is_empty());
        assert_eq!(a.blocked.len(), 2);
        assert!(a.blocked.iter().any(|(n, why)| n == "lint-gate" && why.contains("allow it")));
        assert!(a.blocked.iter().any(|(n, why)| n == "missing" && why.contains("not installed")));
        consent.insert("lint-gate".to_string(), p.hash.clone());
        let a = active_from(vec![p.clone()], &enabled, &consent);
        assert_eq!(a.plugins.len(), 1);
        // any change to any file asks again
        std::fs::write(dir.join("roles/reviewer.md"), "Changed instructions").unwrap();
        let changed = load_plugin(&dir, Scope::Project).unwrap();
        assert_ne!(changed.hash, p.hash);
        let a = active_from(vec![changed], &enabled, &consent);
        assert!(a.plugins.is_empty());
        assert!(a.blocked.iter().any(|(_, why)| why.contains("changed since you allowed it")));
        // not enabled → not active even with consent
        assert!(active_from(vec![p], &BTreeSet::new(), &consent).plugins.is_empty());
    }

    #[test]
    fn discovery_project_shadows_machine() {
        let d = tempfile::tempdir().unwrap();
        let proj = d.path().join("proj");
        let mach = d.path().join("machine");
        sample(&proj.join("lint-gate"));
        sample(&mach.join("lint-gate"));
        std::fs::create_dir_all(mach.join("broken")).unwrap();
        std::fs::write(mach.join("broken").join(MANIFEST), "name = 3").unwrap();
        let disc = discover_in(&[(proj.clone(), Scope::Project), (mach.clone(), Scope::Machine)]);
        assert_eq!(disc.plugins.len(), 1);
        assert_eq!(disc.plugins[0].scope, Scope::Project);
        assert_eq!(disc.errors.len(), 2, "{:?}", disc.errors);
        assert!(disc.errors.iter().any(|e| e.message.contains("shadowed")));
    }

    #[test]
    fn project_toml_plugins_section_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let mut caps = crate::capabilities::ProjectCapabilities::default();
        caps.capabilities.insert("unitask".into(), crate::capabilities::CapabilitySettings { enabled: true, ..Default::default() });
        caps.save(root).unwrap();
        set_enabled(root, "lint-gate", true).unwrap();
        set_enabled(root, "other", true).unwrap();
        set_enabled(root, "other", false).unwrap();
        assert_eq!(project_settings(root).enabled, ["lint-gate".to_string()].into());
        // capabilities survive, and saving capabilities keeps [plugins]
        let mut caps = crate::capabilities::ProjectCapabilities::load(root).unwrap();
        assert!(caps.capabilities["unitask"].enabled);
        caps.capabilities.get_mut("unitask").unwrap().enabled = false;
        caps.save(root).unwrap();
        assert_eq!(project_settings(root).enabled, ["lint-gate".to_string()].into());
        let text = std::fs::read_to_string(crate::capabilities::ProjectCapabilities::path(root)).unwrap();
        assert!(text.contains("[plugins]"), "{text}");
    }

    fn ctx(worktree: &Path) -> RunCtx {
        RunCtx { project: worktree.to_path_buf(), worktree: worktree.to_path_buf(), role: Role::UnitySystems, idea: Some("idea-0001".into()), persona: None }
    }

    #[tokio::test]
    async fn tool_round_trip_through_a_real_child_process() {
        let d = tempfile::tempdir().unwrap();
        let p = sample(&d.path().join("lint-gate"));
        let wt = d.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let tool = &p.manifest.tools[0];
        let out = run_tool(&p, tool, &json!({"paths": ["Assets/_Project/Scripts"]}), &ctx(&wt)).await.unwrap();
        assert_eq!(out["echo"]["paths"][0], "Assets/_Project/Scripts", "{out}");
        assert_eq!(out["role"], "unity-systems");
        assert_eq!(out["noPyc"], "1");
        assert_eq!(std::fs::canonicalize(out["cwd"].as_str().unwrap()).unwrap(), std::fs::canonicalize(&wt).unwrap(), "cwd is the agent worktree");
        assert_eq!(out["pluginDir"].as_str().map(PathBuf::from), Some(p.dir.clone()));
        assert!(out["leaked"].is_null(), "undeclared environment variables must not reach plugins");
        assert!(run_tool(&p, tool, &json!("not an object"), &ctx(&wt)).await.is_err());
    }

    #[tokio::test]
    async fn tool_failures_and_timeouts_are_errors() {
        let d = tempfile::tempdir().unwrap();
        let mut p = sample(&d.path().join("lint-gate"));
        let wt = d.path().to_path_buf();
        let mut t = p.manifest.tools[0].clone();
        t.command = child_argv(&["fail"]);
        let e = format!("{:#}", run_tool(&p, &t, &json!({}), &ctx(&wt)).await.unwrap_err());
        assert!(e.contains("exited with 3") && e.contains("Debug.Log found"), "{e}");
        t.command = child_argv(&["sleep"]);
        t.timeout_sec = 1;
        let started = Instant::now();
        let e = format!("{:#}", run_tool(&p, &t, &json!({}), &ctx(&wt)).await.unwrap_err());
        assert!(e.contains("timed out"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(20));
        p.manifest.tools[0].command = vec!["definitely-not-a-real-program-xyz".into()];
        assert!(run_tool(&p, &p.manifest.tools[0].clone(), &json!({}), &ctx(&wt)).await.is_err());
    }

    #[tokio::test]
    async fn gates_pass_and_fail() {
        let d = tempfile::tempdir().unwrap();
        let mut p = sample(&d.path().join("lint-gate"));
        let wt = d.path().to_path_buf();
        let gates = gates_for(std::slice::from_ref(&p), Role::UnitySystems);
        assert_eq!(gates.len(), 1);
        assert!(gates_for(std::slice::from_ref(&p), Role::AudioSound).is_empty());
        assert!(gates_for(std::slice::from_ref(&p), Role::Orchestrator).is_empty());
        let failed = run_gate(&p, &p.manifest.gates[0], &ctx(&wt)).await;
        assert!(!failed.ok);
        assert_eq!(failed.exit_code, Some(3));
        assert!(failed.output.contains("Debug.Log found"));
        let summary = gate_failures(std::slice::from_ref(&failed));
        assert!(summary.contains("lint-gate/no-debug-log in unity-systems"), "{summary}");
        p.manifest.gates[0].command = child_argv(&[]);
        let passed = run_gate(&p, &p.manifest.gates[0], &ctx(&wt)).await;
        assert!(passed.ok, "{passed:?}");
        assert!(passed.output.contains("idea-0001"), "gates get the idea on stdin: {}", passed.output);
        assert_eq!(gate_failures(&[passed]), "");
    }

    #[test]
    fn personas_tools_and_skills() {
        let d = tempfile::tempdir().unwrap();
        let p = sample(&d.path().join("lint-gate"));
        let plugins = vec![p];
        let ps = personas(&plugins);
        assert_eq!(ps.len(), 1);
        let reviewer = &ps[0];
        assert_eq!(reviewer.id, "lint-gate/reviewer");
        assert!(!reviewer.writes);
        assert!(reviewer.instructions.contains("allocations in Update()") && reviewer.instructions.contains("read-only"));
        // tool visibility: by role list, and by the persona's own tool list
        let names = |v: Vec<(&Plugin, &ToolDef)>| v.into_iter().map(|(_, t)| t.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(visible_tools(&plugins, Role::UnitySystems, None)), ["todo_scan"]);
        assert!(names(visible_tools(&plugins, Role::QaTelemetry, None)).is_empty());
        assert_eq!(names(visible_tools(&plugins, Role::QaTelemetry, Some("lint-gate/reviewer"))), ["todo_scan"]);
        // persona listing built-ins narrows them (common tools stay)
        assert!(builtin_visible(&plugins, Some("lint-gate/reviewer"), "unity_compile"));
        assert!(builtin_visible(&plugins, Some("lint-gate/reviewer"), "memory_append"));
        assert!(!builtin_visible(&plugins, Some("lint-gate/reviewer"), "unity_run_tests"));
        assert!(builtin_visible(&plugins, None, "unity_run_tests"));
        let j = tool_json(&plugins[0], &plugins[0].manifest.tools[0]);
        assert!(j["description"].as_str().unwrap().starts_with("[plugin lint-gate]"));
        assert_eq!(j["inputSchema"]["type"], "object");
        // skills by role / persona
        assert_eq!(skills_for(&plugins, Role::UnitySystems, None).len(), 1);
        assert_eq!(skills_for(&plugins, Role::QaTelemetry, Some("lint-gate/reviewer"))[0].0, "csharp-style");
        assert!(skills_for(&plugins, Role::AudioSound, None).is_empty());
        assert_eq!(skill_roots(&plugins), vec![plugins[0].dir.join("skills")]);
    }

    #[test]
    fn blueprint_personas_are_offered_and_normalized() {
        let d = tempfile::tempdir().unwrap();
        let ps = personas(&[sample(&d.path().join("lint-gate"))]);
        assert_eq!(blueprint_schema_with(&[]), crate::blueprint::blueprint_schema(), "no plugins → schema unchanged");
        let s = blueprint_schema_with(&ps);
        let task = s.pointer("/properties/tasks/items").unwrap();
        assert_eq!(task["properties"]["persona"]["enum"], json!(["", "lint-gate/reviewer"]));
        assert!(task["required"].as_array().unwrap().contains(&json!("persona")), "strict schemas require every property");
        let hint = planner_hint(&ps);
        assert!(hint.contains("`lint-gate/reviewer` — Code Reviewer (base qa-telemetry, read-only advisor): reviews C# diffs"), "{hint}");
        assert_eq!(planner_hint(&[]), "");

        let mut bp = crate::blueprint::quick_edit_blueprint("Tune the jump");
        bp.tasks[0].persona = Some("lint-gate/reviewer".into());
        bp.tasks.push(crate::blueprint::BlueprintTask { contract: Default::default(), persona: Some("ghost/role".into()), ..bp.tasks[0].clone() });
        bp.tasks[1].id = "other".into();
        bp.tasks[1].role = Role::UnitySystems;
        normalize_blueprint(&ps, &mut bp);
        assert_eq!(bp.tasks[0].role, Role::QaTelemetry, "persona tasks run as their base role");
        assert_eq!(bp.tasks[0].persona.as_deref(), Some("lint-gate/reviewer"));
        assert_eq!(bp.tasks[1].persona, None, "unknown personas are dropped");
        assert!(bp.activated_agents.contains(&Role::QaTelemetry));
        // the JSON the orchestrator returns (persona "" for normal tasks) still parses
        let mut v = serde_json::to_value(&bp).unwrap();
        v["tasks"][1]["persona"] = json!("");
        let mut back: FeatureBlueprint = serde_json::from_value(v).unwrap();
        normalize_blueprint(&ps, &mut back);
        assert_eq!(back.tasks[1].persona, None);
    }

    #[test]
    fn import_from_folder_and_zip() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("download").join("lint-gate-1.2");
        sample(&src);
        let dest = d.path().join("plugins");
        let installed = import(&src, &dest).unwrap();
        assert_eq!(installed, dest.join("lint-gate"));
        assert!(installed.join("roles/reviewer.md").is_file());
        // re-import replaces
        assert_eq!(import(&src, &dest).unwrap(), installed);
        // zip with a top-level folder
        let zpath = d.path().join("lint-gate.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zpath).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            for f in ["plugin.toml", "roles/reviewer.md", "skills/csharp-style/SKILL.md"] {
                z.start_file(format!("lint-gate-main/{f}"), o).unwrap();
                z.write_all(&std::fs::read(src.join(f)).unwrap()).unwrap();
            }
            z.finish().unwrap();
        }
        let dest2 = d.path().join("plugins2");
        assert!(import(&zpath, &dest2).unwrap().join(MANIFEST).is_file());
        // zip-slip is refused and nothing is installed
        let evil = d.path().join("evil.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&evil).unwrap());
            z.start_file("../escape.txt", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
        }
        let dest3 = d.path().join("plugins3");
        assert!(import(&evil, &dest3).is_err());
        assert!(!d.path().join("escape.txt").exists());
        assert_eq!(std::fs::read_dir(&dest3).unwrap().count(), 0, "staging is cleaned up");
        // invalid plugins are not installed
        let bad = d.path().join("bad");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join(MANIFEST), "name = \"bad\"\n").unwrap();
        assert!(import(&bad, &dest3).is_err());
        assert!(!dest3.join("bad").exists());
    }

    /// The shipped example (examples/plugins/lint-gate) validates, and — when Python is on PATH
    /// — its tool and gate really run against a scratch worktree.
    #[tokio::test]
    async fn example_lint_gate_plugin_works() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/lint-gate");
        let p = load_plugin(&dir, Scope::Project).unwrap();
        assert_eq!(p.name(), "lint-gate");
        assert_eq!(personas(std::slice::from_ref(&p))[0].id, "lint-gate/reviewer");
        if ["python3", "python", "py"].iter().all(|c| find_in_path(c).is_none()) {
            eprintln!("no Python on PATH — skipping the run part");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let scripts = d.path().join("Assets/_Project/Scripts");
        std::fs::create_dir_all(scripts.join("Editor")).unwrap();
        std::fs::write(scripts.join("Player.cs"), "class Player {\n  // TODO: coyote time\n  void Update() { Debug.Log(\"x\"); }\n}\n").unwrap();
        std::fs::write(scripts.join("Editor/Tool.cs"), "class Tool { void A() { Debug.Log(\"ok in editor\"); } }\n").unwrap();
        let c = ctx(d.path());
        let out = run_tool(&p, &p.manifest.tools[0], &json!({"paths": ["Assets/_Project/Scripts"]}), &c).await.unwrap();
        assert_eq!(out["count"], 3, "{out}");
        assert!(run_tool(&p, &p.manifest.tools[0], &json!({"paths": ["../outside"]}), &c).await.is_err(), "the example refuses paths outside the worktree");
        let failed = run_gate(&p, &p.manifest.gates[0], &c).await;
        assert!(!failed.ok && failed.output.contains("Player.cs:3"), "{failed:?}");
        std::fs::write(scripts.join("Player.cs"), "class Player { void Update() { } }\n").unwrap();
        let passed = run_gate(&p, &p.manifest.gates[0], &c).await;
        assert!(passed.ok, "{passed:?}");
    }

    #[test]
    fn persona_threads_tell_the_mcp_server_who_they_are() {
        use crate::codex::agent::{AgentSpec, McpBinding};
        use crate::codex::protocol::{AskForApproval, SandboxMode};
        let spec = AgentSpec {
            role: Role::QaTelemetry,
            idea: Some("idea-0001".into()),
            task: None,
            cwd: PathBuf::from("/w"),
            sandbox: SandboxMode::ReadOnly,
            approval: AskForApproval::OnRequest,
            model: None,
            effort: None,
            developer_instructions: String::new(),
            mcp: Some(McpBinding { exe: "gamedev-studio-mcp".into(), project_root: PathBuf::from("/p"), persona: Some("lint-gate/reviewer".into()) }),
            extra_mcp: vec![],
            local: None,
        };
        let p = serde_json::to_value(spec.thread_params()).unwrap();
        let args = p["config"]["mcp_servers.gamedev-studio.args"].as_array().unwrap();
        let i = args.iter().position(|a| a == "--persona").expect("--persona arg");
        assert_eq!(args[i + 1], "lint-gate/reviewer");
        assert_eq!(p["config"]["mcp_servers.gamedev-studio.env"]["STUDIO_PERSONA"], "lint-gate/reviewer");
    }

    #[test]
    fn agents_can_never_write_plugins() {
        for role in ALL_ROLES {
            let g = crate::guard::WriteGuard::new(role, Some("idea-0001"));
            assert!(
                matches!(g.check_rel(".gamedev-agent/plugins/lint-gate/tools/todo_scan.py"), crate::guard::Verdict::Denied(_)),
                "{role} must not edit plugin code"
            );
        }
    }

    #[test]
    fn output_parsing_is_lenient_about_logs() {
        assert_eq!(parse_output("{\"a\":1}"), json!({"a":1}));
        assert_eq!(parse_output("log line\n{\"a\":2}\n"), json!({"a":2}));
        assert_eq!(parse_output("plain text"), json!({"output":"plain text"}));
        assert_eq!(safe_rel(Path::new("/p"), "a/b.md").unwrap(), Path::new("/p/a/b.md"));
        assert!(safe_rel(Path::new("/p"), "/etc/passwd").is_err());
        assert!(safe_rel(Path::new("/p"), "a/../../x").is_err());
    }
}
