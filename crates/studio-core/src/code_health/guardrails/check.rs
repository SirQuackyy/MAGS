//! Rule checks for [`super::ArchitectureConfig`]: which layer each script belongs to, which
//! project types it references (tree-sitter), API calls, singletons, UnityEditor use, naming and
//! sizes, plus assembly-definition references.

use super::{rule_hint, Action, ArchitectureConfig, Layer};
use crate::code_health::arch::{assembly_of, read_asmdefs, AsmdefEntry, AsmdefJson};
use crate::code_health::lints::{children, collect_cs, descendants, line, parser, simple_type_name, text, CsFile};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use tree_sitter::Node;

/// One rule violation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Violation {
    pub rule: String,
    pub action: Action,
    pub file: String,
    pub line: usize,
    /// Layer of the offending script / assembly ("" when it is in none).
    pub layer: String,
    /// Layer that was reached (dependency rules only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_layer: String,
    /// Referenced type, called API, class or assembly.
    pub symbol: String,
    pub message: String,
    pub hint: String,
    /// Line-independent identity (merge gate: "introduced" = new keys).
    pub key: String,
}

impl Violation {
    #[allow(clippy::too_many_arguments)]
    fn new(cfg: &ArchitectureConfig, rule: &str, file: &str, line: usize, layer: &str, target: &str, symbol: &str, message: String) -> Option<Self> {
        let action = cfg.action(rule);
        (action != Action::Off).then(|| Self {
            rule: rule.into(),
            action,
            file: file.into(),
            line,
            layer: layer.into(),
            target_layer: target.into(),
            symbol: symbol.into(),
            hint: rule_hint(rule).into(),
            key: format!("{symbol}|{target}"),
            message,
        })
    }
}

/// How a layer → layer dependency stands under the rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeStatus {
    Allowed,
    EventsOnly,
    Violation,
}

/// Observed dependency between two layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerEdge {
    pub from: String,
    pub to: String,
    /// Distinct (script, referenced type) pairs.
    pub refs: usize,
    pub violations: usize,
    pub status: EdgeStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerStats {
    pub name: String,
    pub files: usize,
    pub types: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchReport {
    pub mode: String,
    pub layers: Vec<LayerStats>,
    pub edges: Vec<LayerEdge>,
    pub violations: Vec<Violation>,
    /// Scripts in no layer (first 200).
    pub unlayered: Vec<String>,
    pub files: usize,
    pub ms: u128,
}

impl ArchReport {
    pub fn count(&self, a: Action) -> usize {
        self.violations.iter().filter(|v| v.action == a).count()
    }

    /// Compact JSON for MCP answers.
    pub fn to_json(&self, max: usize) -> serde_json::Value {
        let mut by_rule: BTreeMap<&str, usize> = BTreeMap::new();
        for v in &self.violations {
            *by_rule.entry(v.rule.as_str()).or_insert(0) += 1;
        }
        serde_json::json!({
            "mode": self.mode,
            "blocking": self.count(Action::Block),
            "warnings": self.count(Action::Warn),
            "byRule": by_rule,
            "violations": self.violations.iter().take(max).collect::<Vec<_>>(),
            "truncated": self.violations.len() > max,
            "layers": self.layers,
            "edges": self.edges,
            "unlayered": self.unlayered.iter().take(50).collect::<Vec<_>>(),
            "files": self.files,
        })
    }
}

// ------------------------------------------------------------------ layer membership

/// Does `path` fall under `pattern`? Returns the match depth (path segments covered) for
/// "most specific layer wins". Plain patterns are folder prefixes; `*` / `**` make it a glob.
pub fn path_match_depth(pattern: &str, path: &str) -> Option<usize> {
    let pat = pattern.trim().trim_start_matches("./").replace('\\', "/");
    if pat.is_empty() {
        return None;
    }
    if pat.contains('*') || pat.contains('?') {
        let dir_pat = pat.trim_end_matches('/');
        let m = globset::GlobBuilder::new(dir_pat).literal_separator(true).build().ok()?.compile_matcher();
        if m.is_match(path) {
            return Some(path.split('/').count());
        }
        let segs: Vec<&str> = path.split('/').collect();
        for n in 1..segs.len() {
            if m.is_match(segs[..n].join("/")) {
                return Some(n);
            }
        }
        return None;
    }
    let prefix = pat.trim_end_matches('/');
    (path == prefix || path.starts_with(&format!("{prefix}/"))).then(|| prefix.split('/').count())
}

fn ns_matches(prefix: &str, ns: &str) -> bool {
    !prefix.is_empty() && (ns == prefix || ns.starts_with(&format!("{prefix}.")))
}

/// Layer of a script (or `.asmdef`): most specific path, else its assembly, else its namespace.
pub fn layer_of<'c>(cfg: &'c ArchitectureConfig, path: &str, assembly: &str, namespace: &str) -> Option<&'c Layer> {
    let by_path = cfg.layers.iter().filter_map(|l| l.paths.iter().filter_map(|p| path_match_depth(p, path)).max().map(|d| (d, l))).max_by_key(|(d, _)| *d).map(|(_, l)| l);
    by_path
        .or_else(|| cfg.layers.iter().find(|l| l.asmdefs.iter().any(|a| a == assembly)))
        .or_else(|| cfg.layers.iter().filter_map(|l| l.namespaces.iter().filter(|p| ns_matches(p, namespace)).map(|p| p.len()).max().map(|n| (n, l))).max_by_key(|(n, _)| *n).map(|(_, l)| l))
}

/// `*` wildcard match on a type name (`*Event`, `I*Listener`).
pub fn wildcard(pattern: &str, s: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == s;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !s.starts_with(first) || !s.ends_with(last) || s.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &s[first.len()..s.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// Does a normalized callee (`Debug.Log`, `Object.FindObjectOfType`) match an API rule
/// (`Debug.Log`, `FindObjectOfType`, `Debug.Log*`)?
pub fn api_matches(callee: &str, api: &str) -> bool {
    let api = api.trim();
    let (base, prefix_only) = match api.strip_suffix('*') {
        Some(b) => (b, true),
        None => (api, false),
    };
    let k = base.split('.').count();
    let segs: Vec<&str> = callee.split('.').collect();
    if segs.len() < k {
        return false;
    }
    let tail = segs[segs.len() - k..].join(".");
    if prefix_only {
        tail.starts_with(base)
    } else {
        tail == base
    }
}

/// Callee text without generic arguments, whitespace, `this.` / `base.` / `global::`.
fn normalize_callee(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            c if depth == 0 && !c.is_whitespace() => out.push(c),
            _ => {}
        }
    }
    let out = out.trim_start_matches("global::");
    let out = out.strip_prefix("this.").or_else(|| out.strip_prefix("base.")).unwrap_or(out);
    out.to_owned()
}

/// Lines inside `#if` blocks whose condition mentions one of `symbols` (the `#else` branch of
/// such a block is *not* guarded). 1-based line numbers.
pub fn guarded_lines(src: &str, symbols: &[&str]) -> HashSet<usize> {
    let mut out = HashSet::new();
    let mut stack: Vec<bool> = vec![];
    for (i, l) in src.lines().enumerate() {
        let t = l.trim_start();
        if let Some(cond) = t.strip_prefix("#if") {
            let neg = cond.contains('!');
            stack.push(!neg && symbols.iter().any(|s| cond.contains(s)));
        } else if let Some(cond) = t.strip_prefix("#elif") {
            if let Some(top) = stack.last_mut() {
                *top = !cond.contains('!') && symbols.iter().any(|s| cond.contains(s));
            }
        } else if t.starts_with("#else") {
            if let Some(top) = stack.last_mut() {
                *top = false;
            }
        } else if t.starts_with("#endif") {
            stack.pop();
        } else if stack.iter().any(|g| *g) {
            out.insert(i + 1);
        }
    }
    out
}

// ------------------------------------------------------------------ per-file facts

#[derive(Debug, Clone)]
struct TypeFact {
    name: String,
    namespace: String,
    line: usize,
    lines: usize,
    class_like: bool,
    singleton: bool,
    private_scope: bool,
}

#[derive(Debug, Default)]
struct FileFacts {
    namespaces: Vec<(String, usize)>,
    types: Vec<TypeFact>,
    /// Capitalized identifiers that may name a type, with their first line.
    refs: Vec<(String, usize)>,
    calls: Vec<(String, usize)>,
    /// Lines of `[Conditional]` methods.
    conditional: HashSet<usize>,
    editor_uses: Vec<usize>,
    lines: usize,
}

const DECL_KINDS: &[&str] = &[
    "class_declaration",
    "struct_declaration",
    "interface_declaration",
    "enum_declaration",
    "record_declaration",
    "delegate_declaration",
    "method_declaration",
    "constructor_declaration",
    "destructor_declaration",
    "property_declaration",
    "event_declaration",
    "variable_declarator",
    "parameter",
    "enum_member_declaration",
    "type_parameter",
    "local_function_statement",
    "namespace_declaration",
    "file_scoped_namespace_declaration",
];

fn is_static(n: Node<'_>, src: &str) -> bool {
    children(n).into_iter().any(|c| c.kind() == "modifier" && text(c, src) == "static")
}

fn singleton_of(class: Node<'_>, name: &str, src: &str) -> bool {
    let base_singleton = children(class)
        .into_iter()
        .filter(|c| c.kind() == "base_list")
        .flat_map(children)
        .any(|t| simple_type_name(t, src).contains("Singleton"));
    if base_singleton {
        return true;
    }
    let Some(body) = class.child_by_field_name("body") else { return false };
    children(body).into_iter().any(|m| match m.kind() {
        "property_declaration" => is_static(m, src) && m.child_by_field_name("type").is_some_and(|t| simple_type_name(t, src) == name),
        "field_declaration" => {
            is_static(m, src)
                && children(m).into_iter().filter(|c| c.kind() == "variable_declaration").any(|vd| vd.child_by_field_name("type").is_some_and(|t| simple_type_name(t, src) == name))
        }
        _ => false,
    })
}

/// Is the declaration confined to its enclosing type or file? The global
/// short-name index cannot use those names to infer cross-layer references.
fn local_type(n: Node<'_>, src: &str) -> bool {
    let modifiers: Vec<_> = children(n).into_iter()
        .filter(|c| c.kind() == "modifier").map(|c| text(c, src)).collect();
    if modifiers.contains(&"file") {
        return true;
    }
    // Keep private protected visible to derived classes. An omitted access
    // modifier on a partial type may be supplied by another declaration.
    if modifiers.iter().any(|m| matches!(*m, "public" | "protected" | "internal")) {
        return false;
    }
    if modifiers.contains(&"private") {
        return true;
    }
    if modifiers.contains(&"partial") {
        return false;
    }
    // C# specification §7.4.2. Skip declaration lists and #if wrappers. Interface members
    // and namespace-level types have different defaults.
    let mut parent = n.parent();
    while let Some(p) = parent {
        match p.kind() {
            "class_declaration" | "struct_declaration" | "record_declaration" => return true,
            "interface_declaration" | "namespace_declaration" | "file_scoped_namespace_declaration" => return false,
            _ => parent = p.parent(),
        }
    }
    false
}

fn collect_facts(src: &str) -> FileFacts {
    let mut f = FileFacts { lines: src.lines().count(), ..Default::default() };
    let mut p = parser();
    let Some(tree) = p.parse(src, None) else { return f };
    let root = tree.root_node();
    let mut seen_refs: HashSet<String> = HashSet::new();
    // namespace + type declarations (with the namespace they are in)
    fn decls(n: Node<'_>, src: &str, ns: &str, mut private_scope: bool, f: &mut FileFacts) {
        let mut ns = ns.to_owned();
        match n.kind() {
            "namespace_declaration" | "file_scoped_namespace_declaration" => {
                if let Some(name) = n.child_by_field_name("name") {
                    let nm = text(name, src);
                    ns = if ns.is_empty() { nm.to_owned() } else { format!("{ns}.{nm}") };
                    f.namespaces.push((ns.clone(), line(n)));
                }
            }
            "class_declaration" | "struct_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration" | "delegate_declaration" => {
                if let Some(name) = n.child_by_field_name("name") {
                    let nm = text(name, src).to_owned();
                    let class_like = matches!(n.kind(), "class_declaration" | "struct_declaration" | "record_declaration");
                    let singleton = n.kind() == "class_declaration" && singleton_of(n, &nm, src);
                    // Descendants inherit an enclosing type's restricted scope.
                    private_scope |= local_type(n, src);
                    f.types.push(TypeFact { private_scope, name: nm, namespace: ns.clone(), line: line(n), lines: n.end_position().row - n.start_position().row + 1, class_like, singleton });
                }
            }
            "method_declaration" | "local_function_statement" => {
                let conditional = children(n).into_iter().any(|c| c.kind() == "attribute_list" && text(c, src).contains("Conditional"));
                if conditional {
                    for l in n.start_position().row + 1..=n.end_position().row + 1 {
                        f.conditional.insert(l);
                    }
                }
            }
            _ => {}
        }
        for c in children(n) {
            decls(c, src, &ns, private_scope, f);
        }
    }
    decls(root, src, "", false, &mut f);
    for d in descendants(root) {
        match d.kind() {
            "using_directive" => {
                if text(d, src).contains("UnityEditor") {
                    f.editor_uses.push(line(d));
                }
            }
            "invocation_expression" => {
                if let Some(func) = d.child_by_field_name("function") {
                    f.calls.push((normalize_callee(text(func, src)), line(d)));
                }
            }
            "member_access_expression" | "qualified_name" => {
                let t = text(d, src);
                let parent_same = d.parent().is_some_and(|p| matches!(p.kind(), "member_access_expression" | "qualified_name"));
                if !parent_same && (t.starts_with("UnityEditor.") || t.starts_with("global::UnityEditor.")) && !in_using(d) {
                    f.editor_uses.push(line(d));
                }
            }
            "identifier" => {
                let t = text(d, src);
                if !t.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    continue;
                }
                let Some(parent) = d.parent() else { continue };
                if DECL_KINDS.contains(&parent.kind()) && parent.child_by_field_name("name").is_some_and(|nm| nm.id() == d.id()) {
                    continue;
                }
                if parent.kind() == "member_access_expression" && parent.child_by_field_name("name").is_some_and(|nm| nm.id() == d.id()) {
                    continue;
                }
                // A bare method call and a direct assignment target (including
                // an object initializer) are value names, never types. Still
                // visit their arguments, new expressions and static receivers.
                if (parent.kind() == "invocation_expression" && parent.child_by_field_name("function") == Some(d))
                    || (parent.kind() == "assignment_expression" && parent.child_by_field_name("left") == Some(d)) {
                    continue;
                }
                if in_using(d) || in_namespace_name(d) {
                    continue;
                }
                if seen_refs.insert(t.to_owned()) {
                    f.refs.push((t.to_owned(), line(d)));
                }
            }
            _ => {}
        }
    }
    f
}

fn in_using(n: Node<'_>) -> bool {
    let mut cur = n.parent();
    while let Some(p) = cur {
        if p.kind() == "using_directive" {
            return true;
        }
        cur = p.parent();
    }
    false
}

fn in_namespace_name(n: Node<'_>) -> bool {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        if matches!(p.kind(), "namespace_declaration" | "file_scoped_namespace_declaration") {
            return p.child_by_field_name("name").is_some_and(|nm| nm.start_byte() <= n.start_byte() && n.end_byte() <= nm.end_byte());
        }
        cur = p;
    }
    false
}

// ------------------------------------------------------------------ project model

/// Facts shared by every per-file check: assemblies and which layer declares each type.
pub struct Model {
    asm_dirs: Vec<(String, String)>,
    editor_asms: HashSet<String>,
    guid_to_name: HashMap<String, String>,
    asmdefs: Vec<(String, AsmdefJson, String)>,
    /// type name → (layer, file); names declared in two layers are dropped.
    types: HashMap<String, (String, String)>,
    pub layer_files: BTreeMap<String, usize>,
    pub layer_types: BTreeMap<String, usize>,
}

impl Model {
    pub fn build(root: &Path, files: &[CsFile], cfg: &ArchitectureConfig) -> Self {
        let (asmdefs, guid_to_name) = read_asmdefs(root);
        Self::from_asmdefs(files, cfg, asmdefs, guid_to_name)
    }

    pub(super) fn from_asmdefs(
        files: &[CsFile],
        cfg: &ArchitectureConfig,
        asmdefs: Vec<AsmdefEntry>,
        guid_to_name: HashMap<String, String>,
    ) -> Self {
        let asm_dirs: Vec<(String, String)> = asmdefs.iter().map(|(d, j, _)| (d.clone(), j.name.clone())).collect();
        let editor_asms = asmdefs.iter().filter(|(_, j, _)| j.include_platforms.len() == 1 && j.include_platforms[0] == "Editor").map(|(_, j, _)| j.name.clone()).collect();
        let mut m = Model { asm_dirs, editor_asms, guid_to_name, asmdefs, types: HashMap::new(), layer_files: BTreeMap::new(), layer_types: BTreeMap::new() };
        let mut ambiguous: HashSet<String> = HashSet::new();
        for f in files {
            let facts = collect_facts(&f.src);
            let asm = assembly_of(&f.path, &m.asm_dirs);
            let file_ns = facts.namespaces.first().map(|(n, _)| n.as_str()).unwrap_or("");
            if let Some(l) = layer_of(cfg, &f.path, &asm, file_ns) {
                *m.layer_files.entry(l.name.clone()).or_insert(0) += 1;
            }
            for t in &facts.types {
                let Some(l) = layer_of(cfg, &f.path, &asm, &t.namespace) else { continue };
                *m.layer_types.entry(l.name.clone()).or_insert(0) += 1;
                if t.private_scope { continue; }
                match m.types.get(&t.name) {
                    Some((other, _)) if other != &l.name => {
                        ambiguous.insert(t.name.clone());
                    }
                    Some(_) => {}
                    None => {
                        m.types.insert(t.name.clone(), (l.name.clone(), f.path.clone()));
                    }
                }
            }
        }
        for a in ambiguous {
            m.types.remove(&a);
        }
        m
    }

    pub fn assembly(&self, path: &str) -> String {
        assembly_of(path, &self.asm_dirs)
    }
}

/// Result of checking one script.
#[derive(Debug, Default)]
pub struct FileCheck {
    pub layer: Option<String>,
    pub violations: Vec<Violation>,
    /// (target layer, referenced type, allowed status).
    pub edges: Vec<(String, String, EdgeStatus)>,
}

fn is_event_type(cfg: &ArchitectureConfig, name: &str) -> bool {
    cfg.events.type_patterns.iter().any(|p| wildcard(p, name))
}

/// Check one C# file (`src` may be an older version of `path`, for the merge gate).
pub fn check_source(path: &str, src: &str, model: &Model, cfg: &ArchitectureConfig) -> FileCheck {
    let facts = collect_facts(src);
    let asm = model.assembly(path);
    let file_ns = facts.namespaces.first().map(|(n, _)| n.clone()).unwrap_or_default();
    let mut out = FileCheck::default();
    let Some(layer) = layer_of(cfg, path, &asm, &file_ns) else {
        if let Some(v) = Violation::new(cfg, "unlayered", path, 1, "", "", path, format!("`{path}` is not in any layer")) {
            out.violations.push(v);
        }
        return out;
    };
    out.layer = Some(layer.name.clone());
    let lname = layer.name.as_str();
    let own: HashSet<&str> = facts.types.iter().map(|t| t.name.as_str()).collect();
    let mut push = |v: Option<Violation>| {
        if let Some(v) = v {
            out.violations.push(v);
        }
    };

    // ---- dependencies
    for (name, ln) in &facts.refs {
        if own.contains(name.as_str()) {
            continue;
        }
        let Some((target, _)) = model.types.get(name) else { continue };
        if target == lname {
            continue;
        }
        let status = if layer.may_use_layer(target) {
            EdgeStatus::Allowed
        } else if layer.events_only_layer(target) {
            if is_event_type(cfg, name) {
                EdgeStatus::EventsOnly
            } else {
                push(Violation::new(cfg, "events-only", path, *ln, lname, target, name, format!("{lname} uses `{name}` from {target}, but may only reach {target} through its events ({})", cfg.events.type_patterns.join(", "))));
                EdgeStatus::Violation
            }
        } else {
            push(Violation::new(cfg, "layer-dependency", path, *ln, lname, target, name, format!("{lname} must not depend on {target} (uses `{name}`)")));
            EdgeStatus::Violation
        };
        out.edges.push((target.clone(), name.clone(), status));
    }

    // ---- APIs
    let dev_guard = guarded_lines(src, &["UNITY_EDITOR", "DEVELOPMENT_BUILD", "DEBUG"]);
    for (callee, ln) in &facts.calls {
        if let Some(api) = layer.forbidden_apis.iter().find(|a| api_matches(callee, a)) {
            push(Violation::new(cfg, "forbidden-api", path, *ln, lname, "", callee, format!("`{callee}` is forbidden in {lname} (rule: {api})")));
        } else if let Some(api) = layer.release_forbidden_apis.iter().find(|a| api_matches(callee, a)) {
            if !dev_guard.contains(ln) && !facts.conditional.contains(ln) {
                push(Violation::new(cfg, "release-api", path, *ln, lname, "", callee, format!("`{callee}` would ship in release builds (rule: {api}) — guard it with #if UNITY_EDITOR || DEVELOPMENT_BUILD")));
            }
        }
    }

    // ---- singletons, sizes
    for t in &facts.types {
        if t.singleton && !layer.allow_singletons {
            push(Violation::new(cfg, "singleton", path, t.line, lname, "", &t.name, format!("`{}` is a singleton, but {lname} does not allow singletons", t.name)));
        }
        if t.class_like && cfg.limits.max_class_lines > 0 && t.lines > cfg.limits.max_class_lines {
            push(Violation::new(cfg, "class-size", path, t.line, lname, "", &t.name, format!("`{}` has {} lines (limit {})", t.name, t.lines, cfg.limits.max_class_lines)));
        }
    }
    if cfg.limits.max_file_lines > 0 && facts.lines > cfg.limits.max_file_lines {
        push(Violation::new(cfg, "file-size", path, 1, lname, "", path, format!("{} lines (limit {})", facts.lines, cfg.limits.max_file_lines)));
    }

    // ---- UnityEditor in runtime code
    let editor_folder = path.split('/').any(|s| s == "Editor");
    if layer.runtime && !editor_folder && !model.editor_asms.contains(&asm) {
        let editor_guard = guarded_lines(src, &["UNITY_EDITOR"]);
        let mut seen = BTreeSet::new();
        for ln in &facts.editor_uses {
            if !editor_guard.contains(ln) && seen.insert(*ln) {
                push(Violation::new(cfg, "editor-in-runtime", path, *ln, lname, "", &format!("UnityEditor@{}", seen.len()), "runtime script uses UnityEditor outside #if UNITY_EDITOR (player builds will not compile)".into()));
            }
        }
    }

    // ---- namespace ↔ folder
    let n = &cfg.naming;
    let root = n.namespace_root.trim_end_matches('/');
    if !root.is_empty() && !n.namespace_prefix.is_empty() && path.starts_with(&format!("{root}/")) && !facts.types.is_empty() {
        let rel = &path[root.len() + 1..];
        let mut segs: Vec<String> = rel.split('/').map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>()).collect();
        segs.pop(); // file name
        let expected = std::iter::once(n.namespace_prefix.clone()).chain(segs.into_iter().filter(|s| !s.is_empty())).collect::<Vec<_>>().join(".");
        if facts.namespaces.is_empty() {
            push(Violation::new(cfg, "namespace-folder", path, 1, lname, "", "(global)", format!("no namespace (expected `{expected}`)")));
        }
        for (ns, ln) in &facts.namespaces {
            if ns != &expected {
                push(Violation::new(cfg, "namespace-folder", path, *ln, lname, "", ns, format!("namespace `{ns}` does not match the folder (expected `{expected}`)")));
            }
        }
    }
    out
}

/// Line of the first occurrence of `needle` in `raw` (1 when absent).
fn line_of(raw: &str, needle: &str) -> usize {
    raw.lines().position(|l| l.contains(needle)).map(|i| i + 1).unwrap_or(1)
}

/// Check one `.asmdef` (raw JSON; may be an older version, for the merge gate).
pub fn check_asmdef(path: &str, raw: &str, model: &Model, cfg: &ArchitectureConfig) -> Vec<Violation> {
    let Ok(j) = serde_json::from_str::<AsmdefJson>(raw.trim_start_matches('\u{feff}')) else { return vec![] };
    if j.name.is_empty() || !path.starts_with("Assets/") {
        return vec![];
    }
    let mut out = vec![];
    let from = layer_of(cfg, path, &j.name, "");
    let from_name = from.map(|l| l.name.clone()).unwrap_or_default();
    if !cfg.naming.asmdef_prefix.is_empty() && !j.name.starts_with(&cfg.naming.asmdef_prefix) {
        out.extend(Violation::new(cfg, "asmdef-name", path, line_of(raw, "\"name\""), &from_name, "", &j.name, format!("assembly `{}` does not start with `{}`", j.name, cfg.naming.asmdef_prefix)));
    }
    let Some(from) = from else { return out };
    for r in &j.references {
        let name = r.strip_prefix("GUID:").and_then(|g| model.guid_to_name.get(g).cloned()).unwrap_or_else(|| r.clone());
        let Some((_, _, apath)) = model.asmdefs.iter().find(|(_, d, _)| d.name == name) else { continue }; // package / Unity assembly
        let Some(to) = layer_of(cfg, apath, &name, "") else { continue };
        if to.name == from.name || from.may_use_layer(&to.name) || from.events_only_layer(&to.name) {
            continue;
        }
        out.extend(Violation::new(cfg, "asmdef-reference", path, line_of(raw, r), &from.name, &to.name, &name, format!("assembly `{}` ({}) references `{name}` ({}), which {} may not depend on", j.name, from.name, to.name, from.name)));
    }
    out
}

/// What to analyse.
#[derive(Debug, Clone, Default)]
pub struct CheckOptions {
    /// Only report violations under these project-relative prefixes.
    pub paths: Vec<String>,
    /// Only these rule ids (empty = all).
    pub rules: Vec<String>,
}

/// Full check of `root` (a Unity project or an agent worktree) against `cfg`.
pub fn analyze(root: &Path, cfg: &ArchitectureConfig, opts: &CheckOptions) -> Result<ArchReport> {
    let t0 = std::time::Instant::now();
    let files: Vec<CsFile> = collect_cs(root).into_iter().filter(|f| f.path.starts_with("Assets/")).collect();
    let model = Model::build(root, &files, cfg);
    let mut r = ArchReport { mode: cfg.mode.clone(), files: files.len(), ..Default::default() };
    let in_scope = |p: &str| opts.paths.is_empty() || opts.paths.iter().any(|x| p.starts_with(x.trim_start_matches("./")));
    let wants = |rule: &str| opts.rules.is_empty() || opts.rules.iter().any(|x| x == rule);
    let mut edges: BTreeMap<(String, String), (usize, usize, EdgeStatus)> = BTreeMap::new();
    if cfg.mode != "off" {
        for f in &files {
            let c = check_source(&f.path, &f.src, &model, cfg);
            match &c.layer {
                Some(l) => {
                    for (to, _, st) in &c.edges {
                        let e = edges.entry((l.clone(), to.clone())).or_insert((0, 0, EdgeStatus::Allowed));
                        e.0 += 1;
                        if *st == EdgeStatus::Violation {
                            e.1 += 1;
                            e.2 = EdgeStatus::Violation;
                        } else if *st == EdgeStatus::EventsOnly && e.2 == EdgeStatus::Allowed {
                            e.2 = EdgeStatus::EventsOnly;
                        }
                    }
                }
                None => {
                    if r.unlayered.len() < 200 {
                        r.unlayered.push(f.path.clone());
                    }
                }
            }
            if in_scope(&f.path) {
                r.violations.extend(c.violations.into_iter().filter(|v| wants(&v.rule)));
            }
        }
        for (_, _, apath) in &model.asmdefs {
            if !in_scope(apath) {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(root.join(apath)) {
                r.violations.extend(check_asmdef(apath, &raw, &model, cfg).into_iter().filter(|v| wants(&v.rule)));
            }
        }
    }
    r.edges = edges.into_iter().map(|((from, to), (refs, violations, status))| LayerEdge { from, to, refs, violations, status }).collect();
    r.layers = cfg.layers.iter().map(|l| LayerStats { name: l.name.clone(), files: model.layer_files.get(&l.name).copied().unwrap_or(0), types: model.layer_types.get(&l.name).copied().unwrap_or(0) }).collect();
    r.violations.sort_by(|a, b| b.action.cmp(&a.action).then_with(|| a.file.cmp(&b.file)).then(a.line.cmp(&b.line)));
    r.ms = t0.elapsed().as_millis();
    Ok(r)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::code_health::guardrails::preset;

    pub(crate) fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    /// A small project in the studio layout that breaks most rules once.
    pub(crate) fn fixture(root: &Path) {
        write(root, "Assets/_Project/Scripts/Core/HealthChangedEvent.cs", "namespace Game.Core { public class HealthChangedEvent { } public class SaveService { public static SaveService Instance; } }");
        write(root, "Assets/_Project/Scripts/Gameplay/Player.cs", "using UnityEngine;\nnamespace Game.Gameplay {\n  public class Player : MonoBehaviour {\n    public static Player Instance { get; private set; }\n    Game.Core.HealthChangedEvent changed;\n    void Start() {\n      var hud = FindObjectOfType<Hud>();\n      Debug.Log(\"start\");\n#if UNITY_EDITOR || DEVELOPMENT_BUILD\n      Debug.Log(\"dev only\");\n#endif\n    }\n  }\n}\n");
        write(root, "Assets/_Project/Scripts/UI/Hud.cs", "using UnityEngine;\n#if UNITY_EDITOR\nusing UnityEditor;\n#endif\nnamespace Game.UI {\n  public class Hud : MonoBehaviour {\n    HealthChangedEvent onHealth;\n    Player player;\n    void Awake() { var p = UnityEditor.AssetDatabase.GetAssetPath(this); }\n  }\n}\n");
        write(root, "Assets/_Project/Scripts/Gameplay/Enemies/Grunt.cs", "namespace Game.Gameplay { public class Grunt { } }");
        write(root, "Assets/_Project/Scripts/Gameplay/Editor/PlayerInspector.cs", "using UnityEditor;\nnamespace Game.Gameplay.Editor { public class PlayerInspector : UnityEditor.Editor { Game.UI.Hud hud; } }");
        write(root, "Assets/Misc/Loose.cs", "public class Loose { }");
    }

    #[test]
    fn member_writes_and_calls_do_not_import_unrelated_types() {
        let facts = collect_facts("class Example { void Run() { View = view; var e = new Entry { View = view }; Rig(state); var v = Anchor(value); } }");
        assert!(!facts.refs.iter().any(|(n, _)| matches!(n.as_str(), "View" | "Rig" | "Anchor")), "{:?}", facts.refs);
        for src in ["Rig r;", "void F() { var r = new Rig(); }", "void F() { Rig.Call(); }",
                    "void F() { Rig.Value = 2; }", "void F() { Check<Rig>(); }", "void F() { var r = typeof(Rig); }"] {
            let facts = collect_facts(&format!("class Example {{ {src} }}"));
            assert!(facts.refs.iter().any(|(n, _)| n == "Rig"), "{src}");
        }
    }

    #[test]
    fn path_matching_and_wildcards() {
        assert_eq!(path_match_depth("Assets/_Project/Scripts/Core/", "Assets/_Project/Scripts/Core/A.cs"), Some(4));
        assert_eq!(path_match_depth("Assets/_Project/Scripts/Core", "Assets/_Project/Scripts/CoreX/A.cs"), None, "prefix stops at folder boundaries");
        assert_eq!(path_match_depth("Assets/**/Editor/", "Assets/_Project/Scripts/Gameplay/Editor/I.cs"), Some(5));
        assert!(path_match_depth("Assets/**/Editor/", "Assets/_Project/Scripts/Gameplay/I.cs").is_none());
        assert!(wildcard("*Event", "HealthChangedEvent") && !wildcard("*Event", "EventBus"));
        assert!(wildcard("I*Listener", "IDamageListener") && !wildcard("I*Listener", "Listener"));
        assert!(api_matches("Debug.Log", "Debug.Log") && !api_matches("Debug.LogWarning", "Debug.Log"));
        assert!(api_matches("UnityEngine.Debug.LogWarning", "Debug.Log*"));
        assert!(api_matches("FindObjectOfType", "FindObjectOfType") && api_matches("Object.FindObjectOfType", "FindObjectOfType"));
        assert!(!api_matches("Find", "GameObject.Find") && api_matches("GameObject.Find", "GameObject.Find"));
        assert_eq!(normalize_callee("this.GetComponent < Rigidbody > "), "GetComponent");
        assert_eq!(normalize_callee("global::UnityEngine.Object.FindObjectOfType<Hud>"), "UnityEngine.Object.FindObjectOfType");
    }

    #[test]
    fn preprocessor_guards() {
        let src = "a\n#if UNITY_EDITOR\nb\n#else\nc\n#endif\n#if !UNITY_EDITOR\nd\n#endif\n#if DEVELOPMENT_BUILD || UNITY_EDITOR\ne\n#endif\n";
        let g = guarded_lines(src, &["UNITY_EDITOR", "DEVELOPMENT_BUILD"]);
        assert!(g.contains(&3) && !g.contains(&5) && !g.contains(&8) && g.contains(&11) && !g.contains(&1), "{g:?}");
    }

    #[test]
    fn layer_membership_prefers_the_most_specific_rule() {
        let c = preset("clean-layers").unwrap();
        let l = |p: &str, ns: &str| layer_of(&c, p, "Assembly-CSharp", ns).map(|l| l.name.clone());
        assert_eq!(l("Assets/_Project/Scripts/Gameplay/Player.cs", ""), Some("Gameplay".into()));
        assert_eq!(l("Assets/_Project/Scripts/Gameplay/Editor/I.cs", ""), Some("Editor".into()), "Editor glob is deeper");
        assert_eq!(l("Assets/_Project/Scripts/Starter/Core/Save.cs", ""), Some("Core".into()), "Starter/Core is more specific than Starter");
        assert_eq!(l("Assets/_Project/Scripts/Starter/Feel/Shake.cs", ""), Some("Starter".into()));
        assert_eq!(l("Assets/Misc/Loose.cs", ""), None);
        let mut by_ns = c.clone();
        by_ns.layers[0].namespaces = vec!["Game.Core".into()];
        assert_eq!(layer_of(&by_ns, "Assets/Elsewhere/X.cs", "A", "Game.Core.Save").map(|l| l.name.as_str()), Some("Core"));
    }

    #[test]
    fn private_nested_types_do_not_create_global_layer_dependencies() {
        let d = tempfile::tempdir().unwrap();
        let cfg = preset("clean-layers").unwrap();
        let root = d.path();
        write(root, "Assets/_Project/Scripts/UI/Probe.cs", r#"
            class Probe {
                private sealed class Window { public class Sample {} }
                public class Visible {}
                private protected class DerivedOnly {}
            }"#);
        write(root, "Assets/_Project/Scripts/Gameplay/Args.cs", r#"
            class Args {
                public int? Window { get; private set; }
                void Apply() { if (!Window.HasValue) return; int w = Window.Value; }
                void Run() { Sample.Check(); Visible.Check(); DerivedOnly.Check(); }
            }"#);
        let r = analyze(root, &cfg, &CheckOptions::default()).unwrap();
        let blocked = |symbol: &str| r.violations.iter().any(|v| v.rule == "layer-dependency" && v.symbol == symbol);
        assert!(!blocked("Window") && !blocked("Sample"));
        assert!(blocked("Visible") && blocked("DerivedOnly"));
    }

    #[test]
    fn implicit_nested_access_respects_the_nearest_container() {
        let facts = collect_facts(r#"
            namespace Example {
                class Weather {
                    #if UNITY_EDITOR
                    sealed class Instance { public class Child {} }
                    #endif
                    struct State {}
                    enum Stage { Ready }
                    delegate void Callback();
                    partial class Unknown {}
                    internal class Shared {}
                    public interface Contract { class Exposed {} }
                }
                struct Container { class Handle {} }
                record Owner { class Hidden {} }
                interface Api { class Visible {} }
                file class FileOnly { public class Nested {} }
            }"#);
        for name in ["Instance", "Child", "State", "Stage", "Callback", "Handle", "Hidden", "FileOnly", "Nested"] {
            assert!(facts.types.iter().any(|t| t.name == name && t.private_scope), "expected local {name}");
        }
        for name in ["Weather", "Container", "Owner", "Shared", "Unknown", "Exposed", "Visible"] {
            assert!(facts.types.iter().any(|t| t.name == name && !t.private_scope), "expected visible {name}");
        }
    }

    #[test]
    fn private_names_neither_create_false_edges_nor_mask_real_ones() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let cfg = preset("clean-layers").unwrap();
        write(root, "Assets/_Project/Scripts/UI/Weather.cs",
            "class Weather { sealed class Instance {} class SharedName {} }");
        write(root, "Assets/_Project/Scripts/Gameplay/Audio.cs", r#"
            class Audio {
                public static Audio Instance { get; private set; }
                bool Ready() => Instance != null;
            }"#);
        write(root, "Assets/_Project/Scripts/Gameplay/SharedName.cs", "public class SharedName {}");
        write(root, "Assets/_Project/Scripts/Core/Consumer.cs", "class Consumer { SharedName item; }");
        let r = analyze(root, &cfg, &CheckOptions::default()).unwrap();
        let blocked = |s: &str| r.violations.iter().any(|v| v.rule == "layer-dependency" && v.symbol == s);
        assert!(!blocked("Instance"), "{:?}", r.violations);
        assert!(blocked("SharedName"), "{:?}", r.violations);
    }

    #[test]
    fn rules_fire_on_a_fixture_project() {
        let d = tempfile::tempdir().unwrap();
        fixture(d.path());
        let mut cfg = preset("clean-layers").unwrap();
        cfg.rules.insert("unlayered".into(), "warn".into());
        let r = analyze(d.path(), &cfg, &CheckOptions::default()).unwrap();
        let has = |rule: &str, file: &str, sym: &str| r.violations.iter().any(|v| v.rule == rule && v.file.ends_with(file) && v.symbol == sym);
        // UI → Gameplay is events-only: Player is not an event type, HealthChangedEvent (Core) is allowed anyway
        assert!(has("events-only", "UI/Hud.cs", "Player"), "{:#?}", r.violations);
        // Gameplay → UI is not allowed at all
        assert!(has("layer-dependency", "Gameplay/Player.cs", "Hud"));
        assert!(has("forbidden-api", "Gameplay/Player.cs", "FindObjectOfType"));
        let logs: Vec<_> = r.violations.iter().filter(|v| v.rule == "release-api").collect();
        assert_eq!(logs.len(), 1, "the guarded Debug.Log is fine: {logs:#?}");
        assert_eq!(logs[0].line, 8);
        assert!(has("singleton", "Gameplay/Player.cs", "Player"));
        assert!(!r.violations.iter().any(|v| v.rule == "singleton" && v.symbol == "SaveService"), "Core allows singletons");
        // UnityEditor: the guarded using is fine, the qualified call is not; Editor folder exempt
        let ed: Vec<_> = r.violations.iter().filter(|v| v.rule == "editor-in-runtime").collect();
        assert_eq!(ed.len(), 1, "{ed:#?}");
        assert!(ed[0].file.ends_with("UI/Hud.cs") && ed[0].line == 9);
        // namespace ↔ folder: Grunt lives in Gameplay/Enemies
        assert!(has("namespace-folder", "Enemies/Grunt.cs", "Game.Gameplay"));
        assert!(!r.violations.iter().any(|v| v.rule == "namespace-folder" && v.file.ends_with("Player.cs")));
        assert!(has("unlayered", "Misc/Loose.cs", "Assets/Misc/Loose.cs"));
        assert_eq!(r.unlayered, vec!["Assets/Misc/Loose.cs"]);
        // the Editor layer may use anything
        assert!(!r.violations.iter().any(|v| v.file.contains("/Editor/") && v.rule == "layer-dependency"));
        // edges
        let edge = |a: &str, b: &str| r.edges.iter().find(|e| e.from == a && e.to == b).cloned();
        assert_eq!(edge("UI", "Gameplay").unwrap().status, EdgeStatus::Violation);
        assert_eq!(edge("Gameplay", "Core").unwrap().status, EdgeStatus::Allowed);
        assert!(r.layers.iter().any(|l| l.name == "Gameplay" && l.files == 2));
        assert!(r.count(Action::Block) >= 3 && r.count(Action::Warn) >= 3);
        let j = r.to_json(5);
        assert_eq!(j["violations"].as_array().unwrap().len(), 5);
        assert_eq!(j["truncated"], true);
        // filters
        let only = analyze(d.path(), &cfg, &CheckOptions { paths: vec!["Assets/_Project/Scripts/UI/".into()], rules: vec![] }).unwrap();
        assert!(only.violations.iter().all(|v| v.file.contains("/UI/")));
        // warn mode never blocks; off checks nothing
        cfg.mode = "warn".into();
        assert_eq!(analyze(d.path(), &cfg, &CheckOptions::default()).unwrap().count(Action::Block), 0);
        cfg.mode = "off".into();
        assert!(analyze(d.path(), &cfg, &CheckOptions::default()).unwrap().violations.is_empty());
    }

    #[test]
    fn events_only_allows_event_types() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "Assets/_Project/Scripts/Gameplay/PlayerDiedEvent.cs", "namespace Game.Gameplay { public class PlayerDiedEvent { } public class Boss { } }");
        write(d.path(), "Assets/_Project/Scripts/UI/GameOver.cs", "namespace Game.UI { public class GameOver { PlayerDiedEvent died; } }");
        let cfg = preset("clean-layers").unwrap();
        let r = analyze(d.path(), &cfg, &CheckOptions::default()).unwrap();
        assert!(r.violations.iter().all(|v| v.rule != "events-only"), "{:#?}", r.violations);
        assert_eq!(r.edges.iter().find(|e| e.from == "UI").unwrap().status, EdgeStatus::EventsOnly);
    }

    #[test]
    fn asmdef_rules() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "Assets/_Project/Scripts/Core/Core.asmdef", r#"{ "name": "Game.Core", "references": ["GUID:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "Unity.InputSystem"] }"#);
        write(root, "Assets/_Project/Scripts/Core/Core.asmdef.meta", "fileFormatVersion: 2\nguid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n");
        write(root, "Assets/_Project/Scripts/Gameplay/Gameplay.asmdef", "{\n  \"name\": \"Gameplay\",\n  \"references\": [\"Game.Core\"]\n}");
        write(root, "Assets/_Project/Scripts/Gameplay/Gameplay.asmdef.meta", "fileFormatVersion: 2\nguid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n");
        let mut cfg = preset("clean-layers").unwrap();
        cfg.naming.asmdef_prefix = "Game.".into();
        let r = analyze(root, &cfg, &CheckOptions::default()).unwrap();
        let v: Vec<(&str, &str)> = r.violations.iter().map(|v| (v.rule.as_str(), v.symbol.as_str())).collect();
        assert!(v.contains(&("asmdef-reference", "Gameplay")), "Core → Gameplay via GUID: {v:?}");
        assert!(v.contains(&("asmdef-name", "Gameplay")), "{v:?}");
        assert!(!v.iter().any(|(r, s)| *r == "asmdef-reference" && *s == "Game.Core"), "Gameplay → Core is allowed");
        let gp = r.violations.iter().find(|x| x.rule == "asmdef-name").unwrap();
        assert_eq!(gp.line, 2, "points at the name line");
    }

    #[test]
    fn sizes() {
        let d = tempfile::tempdir().unwrap();
        let body = format!("namespace Game.Core {{\npublic class Big {{\n{}}}\n}}\n", "  int x;\n".repeat(30));
        write(d.path(), "Assets/_Project/Scripts/Core/Big.cs", &body);
        let mut cfg = preset("clean-layers").unwrap();
        cfg.limits = super::super::Limits { max_file_lines: 20, max_class_lines: 10 };
        let r = analyze(d.path(), &cfg, &CheckOptions::default()).unwrap();
        assert!(r.violations.iter().any(|v| v.rule == "file-size"));
        assert!(r.violations.iter().any(|v| v.rule == "class-size" && v.symbol == "Big"));
    }
}
