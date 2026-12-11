//! Architecture guardrails: project rules in `.gamedev-agent/architecture.toml` — layers mapped
//! to folders / assembly definitions / namespaces, which layers each may depend on (fully, or only
//! through event types), forbidden APIs per layer, singleton and UnityEditor rules, naming rules
//! and size limits.
//!
//! * [`check::analyze`] — full report for a project root or an agent worktree (Architecture tab,
//!   MCP `architecture_check`).
//! * [`gate::check`] — merge gate: only violations a feature *introduces* count; `block` rules
//!   fail the merge (unless the project is in `mode = "warn"`).
//! * [`suggest::suggest`] — infer layers and dependency directions from the current code.
//! * [`augment_instructions`] — compact rule summary appended to code-writing agents' instructions.
//!
//! The rules are always read from the user's project root (never from an agent worktree), and
//! the file is in the global deny list, so agents cannot relax their own guardrails.
//! Everything is static analysis on files (reuses the code-health tree-sitter helpers).

pub mod check;
pub mod gate;
pub mod suggest;

use crate::roles::Role;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Project-relative path of the rules file.
pub const FILE: &str = ".gamedev-agent/architecture.toml";

/// What a rule does when violated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Off,
    Warn,
    Block,
}

impl Action {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => Some(Action::Off),
            "warn" | "warning" => Some(Action::Warn),
            "block" | "error" | "deny" => Some(Action::Block),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Off => "off",
            Action::Warn => "warn",
            Action::Block => "block",
        }
    }
}

/// Rule catalogue: id, default action, plain-language description, fix hint.
pub const RULES: &[(&str, Action, &str, &str)] = &[
    ("layer-dependency", Action::Block, "Code in one layer uses a type from a layer it is not allowed to depend on", "Depend on the lower layer instead (move the shared type down), or talk through an event / interface defined in a layer both may use."),
    ("events-only", Action::Block, "A layer reaches into another layer's classes where only its events (event channels, signals, messages) are allowed", "Subscribe to an event type (e.g. a ScriptableObject event channel) instead of holding a reference to the other layer's class."),
    ("asmdef-reference", Action::Block, "An assembly definition references the assembly of a layer it may not depend on", "Remove the reference from the .asmdef and route the dependency through a lower layer's assembly."),
    ("forbidden-api", Action::Block, "A layer calls an API its rules forbid", "Use the layer's approved alternative (cached references, injected services, events) instead of the forbidden call."),
    ("release-api", Action::Warn, "An API that must not ship in release builds is used outside #if UNITY_EDITOR / DEVELOPMENT_BUILD (or a [Conditional] method)", "Wrap the call in #if UNITY_EDITOR || DEVELOPMENT_BUILD, or move it into a [Conditional(\"DEVELOPMENT_BUILD\")] helper."),
    ("singleton", Action::Warn, "A singleton (static Instance of its own type) outside the layers allowed to have them", "Pass the dependency in (serialized reference, constructor, service locator in Core) instead of a global Instance."),
    ("editor-in-runtime", Action::Block, "Runtime code uses UnityEditor outside an Editor folder or #if UNITY_EDITOR (player builds fail)", "Move the code into an Editor folder / editor-only assembly, or wrap it in #if UNITY_EDITOR."),
    ("namespace-folder", Action::Warn, "The namespace does not match the folder the script lives in", "Rename the namespace to match the folder (prefix + folder names), or move the file."),
    ("asmdef-name", Action::Warn, "An assembly definition name does not start with the project prefix", "Rename the assembly (and its .asmdef file) to start with the project prefix."),
    ("file-size", Action::Warn, "A script file is longer than the limit", "Split the file: one top-level type per file, helpers into their own classes."),
    ("class-size", Action::Warn, "A class is longer than the limit", "Split it by responsibility (input, state, presentation) into smaller classes or components."),
    ("unlayered", Action::Off, "A script is not in any layer", "Add its folder to a layer, or create a new layer for it."),
];

pub fn rule_info(rule: &str) -> Option<&'static (&'static str, Action, &'static str, &'static str)> {
    RULES.iter().find(|r| r.0 == rule)
}

pub fn rule_hint(rule: &str) -> &'static str {
    rule_info(rule).map(|r| r.3).unwrap_or("")
}

/// One layer of the architecture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layer {
    pub name: String,
    pub description: String,
    /// Project-relative folders (prefix match) or globs (`Assets/**/Editor/`).
    pub paths: Vec<String>,
    /// Assembly definition names whose scripts belong to this layer.
    pub asmdefs: Vec<String>,
    /// Namespace prefixes (`Game.Core` matches `Game.Core` and `Game.Core.Save`).
    pub namespaces: Vec<String>,
    /// Layers this layer may depend on freely (`"*"` = every layer).
    pub may_use: Vec<String>,
    /// Layers this layer may only reach through event types (see `[events] type_patterns`).
    pub events_only: Vec<String>,
    /// API calls never allowed here (`Debug.Log`, `FindObjectOfType`, `GameObject.Find`, `Debug.Log*`).
    pub forbidden_apis: Vec<String>,
    /// API calls allowed only inside `#if UNITY_EDITOR` / `DEVELOPMENT_BUILD` / `DEBUG` or a
    /// `[Conditional]` method (they must not ship in release builds).
    pub release_forbidden_apis: Vec<String>,
    /// Static `Instance` singletons allowed in this layer.
    pub allow_singletons: bool,
    /// Runtime code (UnityEditor only inside Editor folders or `#if UNITY_EDITOR`).
    pub runtime: bool,
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            paths: vec![],
            asmdefs: vec![],
            namespaces: vec![],
            may_use: vec![],
            events_only: vec![],
            forbidden_apis: vec![],
            release_forbidden_apis: vec![],
            allow_singletons: true,
            runtime: true,
        }
    }
}

impl Layer {
    pub fn may_use_layer(&self, other: &str) -> bool {
        self.may_use.iter().any(|m| m == "*" || m == other)
    }

    pub fn events_only_layer(&self, other: &str) -> bool {
        self.events_only.iter().any(|m| m == "*" || m == other)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// 0 = no limit.
    pub max_file_lines: usize,
    pub max_class_lines: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_file_lines: 1000, max_class_lines: 600 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Naming {
    /// Folder the namespaces are derived from (e.g. `Assets/_Project/Scripts`); empty = no rule.
    pub namespace_root: String,
    /// Namespace prefix for that folder (e.g. `Game` → `Game.Gameplay.Enemies`).
    pub namespace_prefix: String,
    /// Required assembly-definition name prefix (e.g. `Game.`); empty = no rule.
    pub asmdef_prefix: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Events {
    /// Type names that count as events (`*` wildcard): `*Event`, `*EventChannel`, `I*Listener`.
    pub type_patterns: Vec<String>,
}

impl Default for Events {
    fn default() -> Self {
        Self { type_patterns: ["*Event", "*Events", "*EventChannel", "*EventChannelSO", "*Channel", "*Signal", "*Message", "I*Listener", "I*Handler"].map(String::from).to_vec() }
    }
}

/// `.gamedev-agent/architecture.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchitectureConfig {
    /// Informational: which preset this started from.
    pub preset: String,
    /// `enforce` (per-rule actions), `warn` (report only, never block) or `off`.
    pub mode: String,
    pub events: Events,
    pub naming: Naming,
    pub limits: Limits,
    /// Rule id → `off` | `warn` | `block` (overrides the defaults in [`RULES`]).
    pub rules: BTreeMap<String, String>,
    /// `[[layer]]` tables (last, so the TOML stays readable).
    #[serde(rename = "layer")]
    pub layers: Vec<Layer>,
}

impl Default for ArchitectureConfig {
    fn default() -> Self {
        Self { preset: String::new(), mode: "enforce".into(), layers: vec![], events: Events::default(), naming: Naming::default(), limits: Limits::default(), rules: BTreeMap::new() }
    }
}

impl ArchitectureConfig {
    pub fn path(root: &Path) -> std::path::PathBuf {
        root.join(FILE)
    }

    /// `None` when the project has no rules file.
    pub fn load(root: &Path) -> Result<Option<Self>> {
        let p = Self::path(root);
        match std::fs::read_to_string(&p) {
            Ok(s) => Ok(Some(Self::parse(&s).with_context(|| format!("{FILE} is not valid"))?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        let c: Self = toml::from_str(s)?;
        c.validate()?;
        Ok(c)
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(format!(
            "# Architecture guardrails — checked by the studio's merge gate and shown to agents.\n# Edit in the studio's Architecture tab (or by hand). Rule actions: off | warn | block.\n\n{}",
            toml::to_string_pretty(self)?
        ))
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let p = Self::path(root);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&p, self.to_toml()?)?;
        Ok(())
    }

    /// Human-readable problems (unknown layer names, duplicates, bad actions).
    pub fn problems(&self) -> Vec<String> {
        let mut out = vec![];
        let mut seen = std::collections::BTreeSet::new();
        for l in &self.layers {
            if l.name.trim().is_empty() {
                out.push("a layer has no name".into());
            } else if !seen.insert(l.name.as_str()) {
                out.push(format!("layer `{}` is defined twice", l.name));
            }
            if l.paths.is_empty() && l.asmdefs.is_empty() && l.namespaces.is_empty() {
                out.push(format!("layer `{}` has no paths, assemblies or namespaces, so no script belongs to it", l.name));
            }
        }
        let names: std::collections::BTreeSet<&str> = self.layers.iter().map(|l| l.name.as_str()).collect();
        for l in &self.layers {
            for m in l.may_use.iter().chain(&l.events_only) {
                if m != "*" && !names.contains(m.as_str()) {
                    out.push(format!("layer `{}` refers to unknown layer `{m}`", l.name));
                }
            }
        }
        for (k, v) in &self.rules {
            if rule_info(k).is_none() {
                out.push(format!("unknown rule `{k}` in [rules]"));
            }
            if Action::parse(v).is_none() {
                out.push(format!("rule `{k}`: `{v}` is not off / warn / block"));
            }
        }
        if !matches!(self.mode.as_str(), "enforce" | "warn" | "off") {
            out.push(format!("mode `{}` is not enforce / warn / off", self.mode));
        }
        out
    }

    pub fn validate(&self) -> Result<()> {
        let p = self.problems();
        if p.is_empty() {
            Ok(())
        } else {
            anyhow::bail!("{}", p.join("; "))
        }
    }

    /// Configured action of a rule ignoring `mode` (per-rule override, then the default).
    pub fn rule_action(&self, rule: &str) -> Action {
        self.rules.get(rule).and_then(|v| Action::parse(v)).or_else(|| rule_info(rule).map(|r| r.1)).unwrap_or(Action::Warn)
    }

    /// Effective action of a rule (`mode = "warn"` caps at warn, `mode = "off"` turns all off).
    pub fn action(&self, rule: &str) -> Action {
        let base = self.rule_action(rule);
        match self.mode.as_str() {
            "off" => Action::Off,
            "warn" => base.min(Action::Warn),
            _ => base,
        }
    }

    pub fn layer(&self, name: &str) -> Option<&Layer> {
        self.layers.iter().find(|l| l.name == name)
    }

    /// Layers ordered bottom-up (layers others depend on first) for diagrams and summaries.
    pub fn ordered_layers(&self) -> Vec<&Layer> {
        fn depth<'a>(c: &'a ArchitectureConfig, n: &'a str, stack: &mut Vec<&'a str>, memo: &mut BTreeMap<&'a str, usize>) -> usize {
            if let Some(v) = memo.get(n) {
                return *v;
            }
            if stack.contains(&n) {
                return 0; // cycle in the rules: stop
            }
            stack.push(n);
            let mut best = 0;
            if let Some(l) = c.layer(n) {
                for m in l.may_use.iter().chain(&l.events_only) {
                    if m != "*" && m != n {
                        best = best.max(1 + depth(c, m, stack, memo));
                    }
                }
            }
            stack.pop();
            memo.insert(n, best);
            best
        }
        let mut memo: BTreeMap<&str, usize> = BTreeMap::new();
        for l in &self.layers {
            depth(self, &l.name, &mut vec![], &mut memo);
        }
        let mut v: Vec<&Layer> = self.layers.iter().collect();
        v.sort_by_key(|l| (l.may_use.iter().any(|m| m == "*"), memo.get(l.name.as_str()).copied().unwrap_or(0)));
        v
    }
}

/// Built-in presets (match the studio's project layout: `Assets/_Project/Scripts/<Module>/`).
pub const PRESETS: &[(&str, &str, &str)] = &[
    ("clean-layers", "Clean layers", "Core ← Gameplay ← UI/Audio. UI and Audio only see Gameplay through its events. Singletons only in Core. Lookups like FindObjectOfType are blocked in Gameplay."),
    ("event-driven", "Event-driven", "Gameplay, UI and Audio only depend on Core; everything else talks through event channels defined in Core. Debug logging must not ship."),
    ("small-team", "Small team (relaxed)", "Same layers, but every rule only warns, singletons are fine anywhere and size limits are generous. Good for jams and prototypes."),
];

const SCRIPTS: &str = "Assets/_Project/Scripts";

fn layer(name: &str, description: &str, paths: &[&str]) -> Layer {
    Layer { name: name.into(), description: description.into(), paths: paths.iter().map(|p| (*p).to_owned()).collect(), ..Default::default() }
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

pub fn preset(id: &str) -> Option<ArchitectureConfig> {
    if !PRESETS.iter().any(|p| p.0 == id) {
        return None;
    }
    let lookups = strs(&["FindObjectOfType", "FindObjectsOfType", "FindAnyObjectByType", "FindFirstObjectByType", "GameObject.Find", "GameObject.FindWithTag", "GameObject.FindGameObjectWithTag", "SendMessage", "BroadcastMessage"]);
    let mut core = layer("Core", "Shared foundations: event channels, save system, services, utilities. Depends on nothing.", &[&format!("{SCRIPTS}/Core/"), &format!("{SCRIPTS}/Starter/Core/")]);
    let mut starter = layer("Starter", "The studio's starter kits (installed under Scripts/Starter/).", &[&format!("{SCRIPTS}/Starter/")]);
    starter.may_use = strs(&["Core"]);
    let mut gameplay = layer("Gameplay", "Game rules, characters, enemies, items.", &[&format!("{SCRIPTS}/Gameplay/")]);
    gameplay.may_use = strs(&["Core", "Starter"]);
    let mut ui = layer("UI", "Menus, HUD, screens.", &[&format!("{SCRIPTS}/UI/")]);
    ui.may_use = strs(&["Core", "Starter"]);
    let mut audio = layer("Audio", "Music, sound effects, mixers.", &[&format!("{SCRIPTS}/Audio/")]);
    audio.may_use = strs(&["Core", "Starter"]);
    let mut editor = layer("Editor", "Editor tools and inspectors (never in player builds).", &["Assets/**/Editor/"]);
    editor.may_use = strs(&["*"]);
    editor.runtime = false;
    let mut tests = layer("Tests", "EditMode and PlayMode tests.", &["Assets/_Project/Tests/"]);
    tests.may_use = strs(&["*"]);
    tests.runtime = false;
    let mut c = ArchitectureConfig { preset: id.into(), naming: Naming { namespace_root: SCRIPTS.into(), namespace_prefix: "Game".into(), asmdef_prefix: String::new() }, ..Default::default() };
    match id {
        "clean-layers" => {
            ui.events_only = strs(&["Gameplay"]);
            audio.events_only = strs(&["Gameplay"]);
            gameplay.forbidden_apis = lookups;
            for l in [&mut gameplay, &mut ui, &mut audio] {
                l.allow_singletons = false;
                l.release_forbidden_apis = strs(&["Debug.Log"]);
            }
        }
        "event-driven" => {
            gameplay.forbidden_apis = lookups.clone();
            ui.forbidden_apis = lookups;
            for l in [&mut gameplay, &mut ui, &mut audio, &mut starter] {
                l.allow_singletons = false;
                l.release_forbidden_apis = strs(&["Debug.Log*"]);
            }
            core.release_forbidden_apis = strs(&["Debug.Log*"]);
            c.rules.insert("release-api".into(), "block".into());
            c.rules.insert("singleton".into(), "block".into());
        }
        _ => {
            ui.may_use.push("Gameplay".into());
            audio.may_use.push("Gameplay".into());
            gameplay.forbidden_apis = strs(&["SendMessage", "BroadcastMessage"]);
            c.mode = "warn".into();
            c.limits = Limits { max_file_lines: 1500, max_class_lines: 1000 };
            c.naming = Naming::default();
        }
    }
    c.layers = vec![core, starter, gameplay, ui, audio, editor, tests];
    Some(c)
}

/// Roles whose instructions get the rule summary.
fn wants_summary(role: Role) -> bool {
    matches!(role, Role::UnitySystems | Role::QaTelemetry | Role::Orchestrator)
}

/// Compact rule summary for agent instructions (≤ ~1800 chars).
pub fn summary(cfg: &ArchitectureConfig) -> String {
    if cfg.mode == "off" || cfg.layers.is_empty() {
        return String::new();
    }
    let mut s = format!(
        "# ARCHITECTURE RULES ({FILE}{})\nNew violations of `block` rules fail the merge gate; run `architecture_check` on the files you changed before finishing.\n",
        if cfg.mode == "warn" { ", warn-only" } else { "" }
    );
    for l in cfg.ordered_layers() {
        let paths = l.paths.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
        let uses = if l.may_use.iter().any(|m| m == "*") {
            "any layer".to_owned()
        } else if l.may_use.is_empty() {
            "nothing".into()
        } else {
            l.may_use.join(", ")
        };
        let mut line = format!("- **{}** ({paths}): may use {uses}", l.name);
        if !l.events_only.is_empty() {
            line += &format!("; only the events of {}", l.events_only.join(", "));
        }
        if !l.forbidden_apis.is_empty() {
            line += &format!("; forbidden: {}", l.forbidden_apis.iter().take(5).cloned().collect::<Vec<_>>().join(", "));
        }
        if !l.release_forbidden_apis.is_empty() {
            line += &format!("; editor/dev builds only: {}", l.release_forbidden_apis.join(", "));
        }
        if !l.allow_singletons {
            line += "; no singletons";
        }
        s += &line;
        s.push('\n');
    }
    if cfg.layers.iter().any(|l| !l.events_only.is_empty()) {
        s += &format!("Event types: {}.\n", cfg.events.type_patterns.join(", "));
    }
    if !cfg.naming.namespace_root.is_empty() && !cfg.naming.namespace_prefix.is_empty() {
        s += &format!("Namespaces: `{}` + folders under `{}`.\n", cfg.naming.namespace_prefix, cfg.naming.namespace_root);
    }
    if cfg.limits.max_file_lines > 0 || cfg.limits.max_class_lines > 0 {
        s += &format!("Limits: files ≤ {} lines, classes ≤ {} lines.\n", cfg.limits.max_file_lines, cfg.limits.max_class_lines);
    }
    s += "Runtime code never uses UnityEditor outside Editor folders / #if UNITY_EDITOR.\n";
    if s.len() > 1800 {
        let mut cut = 1800;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s += "…\n";
    }
    s
}

/// Append the rule summary to `instructions` for code-writing roles (rules from the project root).
pub fn augment_instructions(instructions: String, project_root: &Path, role: Role) -> String {
    if !wants_summary(role) {
        return instructions;
    }
    match ArchitectureConfig::load(project_root) {
        Ok(Some(cfg)) => {
            let s = summary(&cfg);
            if s.is_empty() {
                instructions
            } else {
                format!("{instructions}\n---\n{s}")
            }
        }
        _ => instructions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid_and_round_trip() {
        for (id, title, desc) in PRESETS {
            assert!(!title.is_empty() && !desc.is_empty());
            let c = preset(id).unwrap();
            assert!(c.problems().is_empty(), "{id}: {:?}", c.problems());
            let back = ArchitectureConfig::parse(&c.to_toml().unwrap()).unwrap();
            assert_eq!(back, c, "{id} round-trips through TOML");
        }
        assert!(preset("nope").is_none());
        let small = preset("small-team").unwrap();
        assert_eq!(small.action("layer-dependency"), Action::Warn, "warn mode caps every rule");
        assert_eq!(small.rule_action("layer-dependency"), Action::Block, "the configured action is kept");
        let clean = preset("clean-layers").unwrap();
        assert_eq!(clean.action("layer-dependency"), Action::Block);
        assert_eq!(clean.action("unlayered"), Action::Off);
        let ed = preset("event-driven").unwrap();
        assert_eq!(ed.action("singleton"), Action::Block, "per-rule override");
    }

    #[test]
    fn problems_are_human_readable() {
        let c = ArchitectureConfig::parse(
            r#"
mode = "enforce"
[rules]
singleton = "block"
[[layer]]
name = "UI"
paths = ["Assets/UI/"]
may_use = ["Gameplay"]
"#,
        );
        let e = format!("{:#}", c.unwrap_err());
        assert!(e.contains("unknown layer `Gameplay`"), "{e}");
        let mut c = ArchitectureConfig::default();
        c.rules.insert("bogus".into(), "maybe".into());
        c.mode = "loud".into();
        let p = c.problems().join(" | ");
        assert!(p.contains("unknown rule `bogus`") && p.contains("not off / warn / block") && p.contains("mode `loud`"), "{p}");
    }

    #[test]
    fn ordering_and_summary() {
        let c = preset("clean-layers").unwrap();
        let order: Vec<&str> = c.ordered_layers().iter().map(|l| l.name.as_str()).collect();
        let pos = |n: &str| order.iter().position(|x| *x == n).unwrap();
        assert!(pos("Core") < pos("Gameplay") && pos("Gameplay") < pos("UI") && pos("Starter") < pos("Gameplay"), "{order:?}");
        assert!(pos("Editor") > pos("UI"), "`*` layers go last: {order:?}");
        let s = summary(&c);
        assert!(s.contains("**UI**") && s.contains("only the events of Gameplay") && s.contains("no singletons"), "{s}");
        assert!(s.len() <= 1810, "{}", s.len());
        let mut off = c.clone();
        off.mode = "off".into();
        assert!(summary(&off).is_empty());
    }

    #[test]
    fn augment_only_for_code_roles_and_only_with_rules() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(augment_instructions("base".into(), d.path(), Role::UnitySystems), "base");
        preset("clean-layers").unwrap().save(d.path()).unwrap();
        let a = augment_instructions("base".into(), d.path(), Role::UnitySystems);
        assert!(a.starts_with("base\n---\n# ARCHITECTURE RULES"), "{a}");
        assert_eq!(augment_instructions("base".into(), d.path(), Role::AudioSound), "base");
        assert!(ArchitectureConfig::load(d.path()).unwrap().is_some());
    }
}
