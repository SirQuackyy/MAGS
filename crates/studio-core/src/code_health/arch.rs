//! Architecture map: assembly definitions (`.asmdef`) and their references, which assembly each
//! script compiles into, namespace → namespace dependencies (from type names used in code),
//! cycles in both graphs (Tarjan SCC) and oversized classes.

use super::lints::{children, descendants, line, parser, rel, simple_type_name, skip_dir, text, CsFile};
use super::{Finding, HealthConfig};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use tree_sitter::Node;

/// One assembly definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsmdefNode {
    pub name: String,
    /// `.asmdef` path (empty for the implicit Assembly-CSharp*).
    pub path: String,
    /// References to assemblies defined in this project.
    pub references: Vec<String>,
    /// References to packages / Unity assemblies (not in this project).
    pub external: Vec<String>,
    pub scripts: usize,
    pub editor_only: bool,
}

#[derive(Debug, Default)]
pub struct ArchResult {
    pub assemblies: Vec<AsmdefNode>,
    pub asmdef_cycles: Vec<Vec<String>>,
    pub namespace_cycles: Vec<Vec<String>>,
    pub namespace_edges: Vec<(String, String, usize)>,
    pub findings: Vec<Finding>,
}

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct AsmdefJson {
    pub(crate) name: String,
    pub(crate) references: Vec<String>,
    pub(crate) include_platforms: Vec<String>,
    /// `UNITY_INCLUDE_TESTS` marks a test assembly (used by `coverage`).
    pub(crate) define_constraints: Vec<String>,
    /// Legacy test marker: `["TestAssemblies"]`.
    pub(crate) optional_unity_references: Vec<String>,
    pub(crate) precompiled_references: Vec<String>,
}

/// `(folder, parsed asmdef, asmdef path)`.
pub(crate) type AsmdefEntry = (String, AsmdefJson, String);

/// Parse every `.asmdef` under Assets/ and embedded Packages/; also GUID → asmdef name.
pub(crate) fn read_asmdefs(root: &Path) -> (Vec<AsmdefEntry>, HashMap<String, String>) {
    let mut defs = vec![];
    let mut guid_to_name = HashMap::new();
    for top in ["Assets", "Packages"] {
        let dir = root.join(top);
        if !dir.is_dir() {
            continue;
        }
        let walker = walkdir::WalkDir::new(&dir).into_iter().filter_entry(|e| !(e.file_type().is_dir() && e.file_name().to_str().is_some_and(skip_dir)));
        for e in walker.flatten() {
            if !e.file_type().is_file() || e.path().extension().and_then(|x| x.to_str()) != Some("asmdef") {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(e.path()) else { continue };
            let Ok(j) = serde_json::from_str::<AsmdefJson>(raw.trim_start_matches('\u{feff}')) else { continue };
            if j.name.is_empty() {
                continue;
            }
            let meta = std::fs::read_to_string(format!("{}.meta", e.path().display())).unwrap_or_default();
            if let Some(g) = crate::index::parse_meta_guid(&meta) {
                guid_to_name.insert(g, j.name.clone());
            }
            let p = rel(root, e.path());
            let d = p.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
            defs.push((d, j, p));
        }
    }
    (defs, guid_to_name)
}

/// The implicit assembly a script without an asmdef compiles into.
fn implicit_assembly(path: &str) -> &'static str {
    let segs: Vec<&str> = path.split('/').collect();
    let editor = segs.contains(&"Editor");
    let firstpass = segs.get(1).is_some_and(|s| *s == "Plugins" || *s == "Standard Assets" || *s == "Pro Standard Assets");
    match (firstpass, editor) {
        (true, true) => "Assembly-CSharp-Editor-firstpass",
        (true, false) => "Assembly-CSharp-firstpass",
        (false, true) => "Assembly-CSharp-Editor",
        (false, false) => "Assembly-CSharp",
    }
}

/// Assembly of a script: nearest ancestor folder with an asmdef, else the implicit one.
pub fn assembly_of(path: &str, asmdef_dirs: &[(String, String)]) -> String {
    asmdef_dirs
        .iter()
        .filter(|(dir, _)| !dir.is_empty() && (path.starts_with(&format!("{dir}/"))))
        .max_by_key(|(dir, _)| dir.len())
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| implicit_assembly(path).to_owned())
}

/// Strongly connected components with more than one node (or a self-loop), each sorted.
pub fn cycles(edges: &BTreeMap<String, BTreeSet<String>>) -> Vec<Vec<String>> {
    struct T<'a> {
        g: &'a BTreeMap<String, BTreeSet<String>>,
        index: HashMap<&'a str, usize>,
        low: HashMap<&'a str, usize>,
        on: BTreeSet<&'a str>,
        stack: Vec<&'a str>,
        next: usize,
        out: Vec<Vec<String>>,
    }
    fn strong<'a>(t: &mut T<'a>, v: &'a str) {
        t.index.insert(v, t.next);
        t.low.insert(v, t.next);
        t.next += 1;
        t.stack.push(v);
        t.on.insert(v);
        if let Some(ws) = t.g.get(v) {
            for w in ws {
                let w = w.as_str();
                if !t.index.contains_key(w) {
                    strong(t, w);
                    let lw = t.low[w];
                    let lv = t.low[v];
                    t.low.insert(v, lv.min(lw));
                } else if t.on.contains(w) {
                    let iw = t.index[w];
                    let lv = t.low[v];
                    t.low.insert(v, lv.min(iw));
                }
            }
        }
        if t.low[v] == t.index[v] {
            let mut comp = vec![];
            while let Some(w) = t.stack.pop() {
                t.on.remove(w);
                comp.push(w.to_owned());
                if w == v {
                    break;
                }
            }
            let self_loop = t.g.get(v).is_some_and(|s| s.contains(v));
            if comp.len() > 1 || self_loop {
                comp.sort();
                t.out.push(comp);
            }
        }
    }
    let mut t = T { g: edges, index: HashMap::new(), low: HashMap::new(), on: BTreeSet::new(), stack: vec![], next: 0, out: vec![] };
    let mut nodes: BTreeSet<&str> = edges.keys().map(String::as_str).collect();
    for vs in edges.values() {
        nodes.extend(vs.iter().map(String::as_str));
    }
    for v in nodes {
        if !t.index.contains_key(v) {
            strong(&mut t, v);
        }
    }
    let mut out = t.out;
    out.sort();
    out
}

struct TypeDecl {
    name: String,
    namespace: String,
    file: String,
    line: usize,
    lines: usize,
    methods: usize,
    used: BTreeSet<String>,
}

fn collect_decls(n: Node<'_>, src: &str, file: &str, ns: &str, out: &mut Vec<TypeDecl>) {
    let mut ns = ns.to_owned();
    match n.kind() {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let nm = text(name, src);
                ns = if ns.is_empty() { nm.to_owned() } else { format!("{ns}.{nm}") };
            }
        }
        "class_declaration" | "struct_declaration" | "record_declaration" | "interface_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let body = n.child_by_field_name("body");
                let methods = body.map(|b| children(b).into_iter().filter(|c| matches!(c.kind(), "method_declaration" | "constructor_declaration")).count()).unwrap_or(0);
                let mut used = BTreeSet::new();
                for d in descendants(n) {
                    match d.kind() {
                        "identifier" | "generic_name" | "qualified_name" => {
                            let s = simple_type_name(d, src);
                            if s.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                                used.insert(s);
                            }
                        }
                        _ => {}
                    }
                }
                out.push(TypeDecl {
                    name: text(name, src).to_owned(),
                    namespace: ns.clone(),
                    file: file.to_owned(),
                    line: line(n),
                    lines: n.end_position().row - n.start_position().row + 1,
                    methods,
                    used,
                });
            }
        }
        _ => {}
    }
    for c in children(n) {
        collect_decls(c, src, file, &ns, out);
    }
}

pub fn analyze(root: &Path, files: &[CsFile], cfg: &HealthConfig) -> ArchResult {
    let mut r = ArchResult::default();
    // ---- assemblies
    let (defs, guid_to_name) = read_asmdefs(root);
    let names: BTreeSet<String> = defs.iter().map(|(_, j, _)| j.name.clone()).collect();
    let dirs: Vec<(String, String)> = defs.iter().map(|(d, j, _)| (d.clone(), j.name.clone())).collect();
    let mut script_counts: BTreeMap<String, usize> = BTreeMap::new();
    for f in files {
        *script_counts.entry(assembly_of(&f.path, &dirs)).or_insert(0) += 1;
    }
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (_, j, p) in &defs {
        let mut internal = vec![];
        let mut external = vec![];
        for rf in &j.references {
            let resolved = rf.strip_prefix("GUID:").map(|g| guid_to_name.get(g).cloned().unwrap_or_else(|| rf.clone())).unwrap_or_else(|| rf.clone());
            if names.contains(&resolved) {
                internal.push(resolved);
            } else {
                external.push(resolved);
            }
        }
        graph.entry(j.name.clone()).or_default().extend(internal.iter().cloned());
        r.assemblies.push(AsmdefNode {
            name: j.name.clone(),
            path: p.clone(),
            references: internal,
            external,
            scripts: script_counts.get(&j.name).copied().unwrap_or(0),
            editor_only: j.include_platforms.len() == 1 && j.include_platforms[0] == "Editor",
        });
    }
    for implicit in ["Assembly-CSharp", "Assembly-CSharp-Editor", "Assembly-CSharp-firstpass", "Assembly-CSharp-Editor-firstpass"] {
        if let Some(n) = script_counts.get(implicit) {
            r.assemblies.push(AsmdefNode { name: implicit.into(), path: String::new(), references: vec![], external: vec![], scripts: *n, editor_only: implicit.contains("Editor") });
        }
    }
    r.asmdef_cycles = cycles(&graph);
    for c in &r.asmdef_cycles {
        let path = defs.iter().find(|(_, j, _)| j.name == c[0]).map(|(_, _, p)| p.clone()).unwrap_or_default();
        r.findings.push(Finding::new(
            "asmdef-cycle",
            &path,
            1,
            &c.join(" ↔ "),
            format!("assembly reference cycle: {}", c.join(" → ")),
            "Move the shared types into a lower-level assembly both can reference, or invert one dependency with an interface/event.",
        ));
    }

    // ---- namespaces + god classes
    let mut decls = vec![];
    let mut p = parser();
    for f in files {
        if let Some(tree) = p.parse(&f.src, None) {
            collect_decls(tree.root_node(), &f.src, &f.path, "", &mut decls);
        }
    }
    let mut type_ns: HashMap<&str, &str> = HashMap::new();
    let mut ambiguous: BTreeSet<&str> = BTreeSet::new();
    for d in &decls {
        if let Some(prev) = type_ns.insert(&d.name, &d.namespace) {
            if prev != d.namespace {
                ambiguous.insert(&d.name);
            }
        }
    }
    let mut ns_edges: BTreeMap<(String, String), usize> = BTreeMap::new();
    for d in &decls {
        let from = if d.namespace.is_empty() { "(global)" } else { d.namespace.as_str() };
        for u in &d.used {
            if u == &d.name || ambiguous.contains(u.as_str()) {
                continue;
            }
            if let Some(to) = type_ns.get(u.as_str()) {
                let to = if to.is_empty() { "(global)" } else { to };
                if to != from {
                    *ns_edges.entry((from.to_owned(), to.to_owned())).or_insert(0) += 1;
                }
            }
        }
        if d.lines > cfg.god_class_lines || d.methods > cfg.god_class_methods {
            r.findings.push(Finding::new(
                "god-class",
                &d.file,
                d.line,
                &d.name,
                format!("{} has {} lines and {} methods (limits {} / {})", d.name, d.lines, d.methods, cfg.god_class_lines, cfg.god_class_methods),
                "Split it by responsibility (input, state, presentation) into smaller components or plain C# classes.",
            ));
        }
    }
    let mut ns_graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for ((a, b), n) in &ns_edges {
        ns_graph.entry(a.clone()).or_default().insert(b.clone());
        r.namespace_edges.push((a.clone(), b.clone(), *n));
    }
    r.namespace_cycles = cycles(&ns_graph);
    for c in &r.namespace_cycles {
        let file = decls.iter().find(|d| d.namespace == c[0]).map(|d| d.file.clone()).unwrap_or_default();
        r.findings.push(Finding::new(
            "namespace-cycle",
            &file,
            1,
            &c.join(" ↔ "),
            format!("namespaces depend on each other: {}", c.join(" ↔ ")),
            "Pick a direction (e.g. Gameplay → Core, never Core → Gameplay) and break the back-edge with an interface, event channel or ScriptableObject.",
        ));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(edges: &[(&str, &str)]) -> BTreeMap<String, BTreeSet<String>> {
        let mut m: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (a, b) in edges {
            m.entry((*a).into()).or_default().insert((*b).into());
        }
        m
    }

    #[test]
    fn tarjan_cycles() {
        assert!(cycles(&g(&[("A", "B"), ("B", "C")])).is_empty());
        assert_eq!(cycles(&g(&[("A", "B"), ("B", "A"), ("B", "C")])), vec![vec!["A".to_string(), "B".into()]]);
        assert_eq!(cycles(&g(&[("A", "B"), ("B", "C"), ("C", "A"), ("D", "D"), ("E", "F")])), vec![vec!["A".to_string(), "B".into(), "C".into()], vec!["D".to_string()]]);
    }

    #[test]
    fn assembly_membership() {
        let dirs = vec![("Assets/_Project/Scripts".to_string(), "Game".to_string()), ("Assets/_Project/Scripts/Editor".to_string(), "Game.Editor".to_string())];
        assert_eq!(assembly_of("Assets/_Project/Scripts/Player.cs", &dirs), "Game");
        assert_eq!(assembly_of("Assets/_Project/Scripts/Editor/Tool.cs", &dirs), "Game.Editor");
        assert_eq!(assembly_of("Assets/Other/Thing.cs", &dirs), "Assembly-CSharp");
        assert_eq!(assembly_of("Assets/Other/Editor/Thing.cs", &dirs), "Assembly-CSharp-Editor");
        assert_eq!(assembly_of("Assets/Plugins/Lib.cs", &dirs), "Assembly-CSharp-firstpass");
    }

    #[test]
    fn asmdef_graph_and_namespace_cycles() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for (dir, name, refs, guid) in [
            ("Assets/Core", "Core", r#"["GUID:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "Unity.InputSystem"]"#, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            ("Assets/Gameplay", "Gameplay", r#"["Core"]"#, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(format!("{dir}/{name}.asmdef")), format!(r#"{{ "name": "{name}", "references": {refs} }}"#)).unwrap();
            std::fs::write(root.join(format!("{dir}/{name}.asmdef.meta")), format!("fileFormatVersion: 2\nguid: {guid}\n")).unwrap();
        }
        let files = vec![
            CsFile { path: "Assets/Core/Health.cs".into(), src: "namespace Game.Core { public class Health { Game.Gameplay.Player owner; } }".into() },
            CsFile { path: "Assets/Gameplay/Player.cs".into(), src: "namespace Game.Gameplay { public class Player { Game.Core.Health hp; } }".into() },
            CsFile { path: "Assets/Misc/Big.cs".into(), src: format!("class Big {{ {} }}", (0..5).map(|i| format!("void M{i}() {{}}")).collect::<String>()) },
        ];
        let cfg = HealthConfig { god_class_methods: 3, ..Default::default() };
        let r = analyze(root, &files, &cfg);
        let core = r.assemblies.iter().find(|a| a.name == "Core").unwrap();
        assert_eq!(core.references, vec!["Gameplay"], "GUID references resolve through the .asmdef.meta");
        assert_eq!(core.external, vec!["Unity.InputSystem"]);
        assert_eq!(core.scripts, 1);
        assert!(r.assemblies.iter().any(|a| a.name == "Assembly-CSharp" && a.scripts == 1));
        assert_eq!(r.asmdef_cycles, vec![vec!["Core".to_string(), "Gameplay".into()]]);
        assert_eq!(r.namespace_cycles, vec![vec!["Game.Core".to_string(), "Game.Gameplay".into()]]);
        let rules: Vec<&str> = r.findings.iter().map(|f| f.rule.as_str()).collect();
        assert!(rules.contains(&"asmdef-cycle") && rules.contains(&"namespace-cycle") && rules.contains(&"god-class"), "{rules:?}");
        assert!(r.findings.iter().any(|f| f.rule == "god-class" && f.symbol == "Big"));
    }
}
