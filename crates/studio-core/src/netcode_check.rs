//! `netcode_check`: static checks for common Netcode for GameObjects mistakes, run over a
//! Unity project's `Assets/` without Unity:
//!
//! * C# (tree-sitter): NetworkVariables declared outside a NetworkBehaviour or never initialised,
//!   networked state written from plain MonoBehaviours or without the right authority guard,
//!   RPC attributes on methods without the required name suffix (NGO's code generation rejects
//!   them) or outside a NetworkBehaviour, and an all-interfaces listen address in code.
//! * Unity YAML: prefabs with NetworkBehaviours but no NetworkObject, networked prefabs that no
//!   NetworkPrefabsList / NetworkManager registers, and UnityTransport components serialised with
//!   `ServerListenAddress: 0.0.0.0`.
//!
//! Heuristic by nature (no semantic model): findings carry a fix hint and the rule id so a
//! false positive can be explained in the report.

use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use tree_sitter::{Node, Parser};

/// Script GUIDs of NGO components (identical in NGO 1.15, 2.14 and 3.2 — checked in the package
/// sources' `.cs.meta` files).
pub const GUID_NETWORK_OBJECT: &str = "d5a57f767e5e46a458fc5d3c628d0cbb";
pub const GUID_NETWORK_MANAGER: &str = "593a2fe42fa9d37498c96f9a383b6521";
pub const GUID_UNITY_TRANSPORT: &str = "6960e84d07fb87f47956e7a81d71c4e6";
pub const GUID_NETWORK_PREFABS_LIST: &str = "e651dbb3fbac04af2b8f5abf007ddc23";
pub const GUID_NETWORK_TRANSFORM: &str = "e96cb6065543e43c4a752faaa1468eb1";

/// NGO base classes that are NetworkBehaviours.
const NGO_BEHAVIOURS: &[&str] = &[
    "NetworkBehaviour",
    "NetworkTransform",
    "NetworkAnimator",
    "NetworkRigidbody",
    "NetworkRigidbody2D",
    "NetworkRigidbodyBase",
    "AnticipatedNetworkTransform",
    "ClientNetworkTransform",
];
const NV_TYPES: &[&str] = &["NetworkVariable", "NetworkList", "AnticipatedNetworkVariable"];
const SERVER_GUARDS: &[&str] = &["IsServer", "IsHost", "HasAuthority", "IsSessionOwner"];
const OWNER_GUARDS: &[&str] = &["IsOwner", "IsLocalPlayer", "HasAuthority", "IsOwnedByServer"];
const MAX_FILES: usize = 20_000;
const MAX_CS_BYTES: u64 = 2 * 1024 * 1024;
const MAX_YAML_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub rule: &'static str,
    pub severity: Severity,
    /// Project-relative, `/`-separated.
    pub file: String,
    pub line: usize,
    pub message: String,
    pub fix: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckReport {
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub scripts_scanned: usize,
    pub assets_scanned: usize,
    /// Project classes that derive from NetworkBehaviour.
    pub network_behaviours: Vec<String>,
    pub findings: Vec<Finding>,
    pub notes: Vec<String>,
}

// ------------------------------------------------------------------ C# model

#[derive(Debug, Clone, Default)]
struct NvField {
    name: String,
    line: usize,
    initialized: bool,
    owner_write: bool,
}

#[derive(Debug, Clone, Default)]
struct Assign {
    /// Text of the expression before `.Value` (e.g. `_hp`, `this._hp`, `player.Health`).
    target: String,
    line: usize,
}

#[derive(Debug, Clone, Default)]
struct Method {
    name: String,
    line: usize,
    /// `Rpc`, `ServerRpc`, `ClientRpc` when the method carries an RPC attribute.
    rpc: Option<&'static str>,
    /// `[Rpc(SendTo.Server…)]` / `[ServerRpc]` — runs on the server.
    runs_on_server: bool,
    body: String,
    value_writes: Vec<Assign>,
}

#[derive(Debug, Clone, Default)]
struct Class {
    name: String,
    file: String,
    bases: Vec<String>,
    fields: Vec<NvField>,
    methods: Vec<Method>,
}

fn text<'a>(n: Node<'_>, src: &'a str) -> &'a str {
    src.get(n.byte_range()).unwrap_or("")
}

fn line_of(n: Node<'_>) -> usize {
    n.start_position().row + 1
}

fn children(n: Node<'_>) -> Vec<Node<'_>> {
    (0..n.named_child_count()).filter_map(|i| n.named_child(i as u32)).collect()
}

/// Last identifier of a (possibly qualified / generic) type name: `Unity.Netcode.NetworkVariable<int>` → `NetworkVariable`.
fn simple_type(s: &str) -> String {
    let head = s.split('<').next().unwrap_or(s);
    head.rsplit(['.', ':']).next().unwrap_or(head).trim().to_owned()
}

fn rpc_kind(attr_name: &str) -> Option<&'static str> {
    match simple_type(attr_name).trim_end_matches("Attribute") {
        "Rpc" => Some("Rpc"),
        "ServerRpc" => Some("ServerRpc"),
        "ClientRpc" => Some("ClientRpc"),
        _ => None,
    }
}

fn parse_classes(parser: &mut Parser, src: &str, file: &str) -> Vec<Class> {
    let Some(tree) = parser.parse(src, None) else { return vec![] };
    let mut out = vec![];
    collect_classes(tree.root_node(), src, file, &mut out);
    out
}

fn collect_classes(n: Node<'_>, src: &str, file: &str, out: &mut Vec<Class>) {
    if n.kind() == "class_declaration" || n.kind() == "struct_declaration" || n.kind() == "record_declaration" {
        let mut c = Class {
            name: n.child_by_field_name("name").map(|x| text(x, src).to_owned()).unwrap_or_default(),
            file: file.to_owned(),
            ..Default::default()
        };
        for ch in children(n) {
            if ch.kind() == "base_list" {
                for b in children(ch) {
                    let t = simple_type(text(b, src));
                    if !t.is_empty() {
                        c.bases.push(t);
                    }
                }
            }
        }
        if let Some(body) = n.child_by_field_name("body") {
            for m in children(body) {
                match m.kind() {
                    "field_declaration" => collect_fields(m, src, &mut c.fields),
                    "method_declaration" => c.methods.push(parse_method(m, src)),
                    _ => {}
                }
            }
            // nested types are classes of their own
            for m in children(body) {
                collect_classes(m, src, file, out);
            }
        }
        out.push(c);
        return;
    }
    for ch in children(n) {
        collect_classes(ch, src, file, out);
    }
}

fn collect_fields(f: Node<'_>, src: &str, out: &mut Vec<NvField>) {
    let Some(decl) = children(f).into_iter().find(|c| c.kind() == "variable_declaration") else { return };
    let ty = decl.child_by_field_name("type").map(|t| simple_type(text(t, src))).unwrap_or_default();
    if !NV_TYPES.contains(&ty.as_str()) {
        return;
    }
    for d in children(decl).into_iter().filter(|c| c.kind() == "variable_declarator") {
        let name = d.child_by_field_name("name").map(|x| text(x, src).to_owned()).unwrap_or_default();
        let init = children(d).into_iter().find(|c| c.kind() != "identifier" && c.kind() != "bracketed_argument_list");
        let init_text = init.map(|i| text(i, src)).unwrap_or("");
        out.push(NvField {
            name,
            line: line_of(d),
            initialized: init.is_some(),
            owner_write: init_text.contains("NetworkVariableWritePermission.Owner"),
        });
    }
}

fn parse_method(m: Node<'_>, src: &str) -> Method {
    let mut method = Method {
        name: m.child_by_field_name("name").map(|x| text(x, src).to_owned()).unwrap_or_default(),
        line: line_of(m),
        ..Default::default()
    };
    for al in children(m).into_iter().filter(|c| c.kind() == "attribute_list") {
        for a in children(al).into_iter().filter(|c| c.kind() == "attribute") {
            let name = a.child_by_field_name("name").map(|x| text(x, src)).unwrap_or("");
            if let Some(k) = rpc_kind(name) {
                method.rpc = Some(k);
                let args = text(a, src);
                method.runs_on_server = k == "ServerRpc" || (k == "Rpc" && args.contains("SendTo.Server"));
            }
        }
    }
    if let Some(body) = m.child_by_field_name("body") {
        method.body = text(body, src).to_owned();
        collect_value_writes(body, src, &mut method.value_writes);
    }
    method
}

/// `<x>.Value = …` / `+=` / `++` / `--` anywhere in a method body.
fn collect_value_writes(n: Node<'_>, src: &str, out: &mut Vec<Assign>) {
    let target = match n.kind() {
        "assignment_expression" => n.child_by_field_name("left"),
        "postfix_unary_expression" | "prefix_unary_expression" => {
            let t = text(n, src);
            if t.contains("++") || t.contains("--") {
                children(n).into_iter().next()
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(left) = target.filter(|l| l.kind() == "member_access_expression") {
        let name = left.child_by_field_name("name").map(|x| text(x, src)).unwrap_or("");
        if name == "Value" {
            if let Some(e) = left.child_by_field_name("expression") {
                out.push(Assign { target: text(e, src).trim().to_owned(), line: line_of(n) });
            }
        }
    }
    for ch in children(n) {
        collect_value_writes(ch, src, out);
    }
}

fn has_token(body: &str, tokens: &[&str]) -> bool {
    tokens.iter().any(|t| {
        body.match_indices(t).any(|(i, _)| {
            let before = body[..i].chars().next_back();
            let after = body[i + t.len()..].chars().next();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    })
}

fn last_ident(expr: &str) -> &str {
    expr.rsplit('.').next().unwrap_or(expr).trim_start_matches('@').trim()
}

// ------------------------------------------------------------------ YAML model

#[derive(Debug, Clone, Default)]
struct YamlDoc {
    class_id: u32,
    line: usize,
    body: String,
}

fn yaml_docs(text: &str) -> Vec<YamlDoc> {
    let mut out: Vec<YamlDoc> = vec![];
    for (i, l) in text.lines().enumerate() {
        if let Some(rest) = l.strip_prefix("--- !u!") {
            let id = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
            out.push(YamlDoc { class_id: id, line: i + 1, body: String::new() });
        } else if let Some(d) = out.last_mut() {
            d.body.push_str(l);
            d.body.push('\n');
        }
    }
    out
}

fn guid_in(line: &str) -> Option<&str> {
    let i = line.find("guid: ")? + 6;
    let g = &line[i..];
    let end = g.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(g.len());
    (end == 32).then(|| &g[..end])
}

fn script_guid(doc: &YamlDoc) -> Option<String> {
    doc.body.lines().find(|l| l.trim_start().starts_with("m_Script:")).and_then(guid_in).map(str::to_owned)
}

fn meta_guid(text: &str) -> Option<String> {
    text.lines().find_map(|l| l.strip_prefix("guid:")).map(|g| g.trim().to_owned()).filter(|g| g.len() == 32)
}

#[derive(Debug, Default)]
struct AssetInfo {
    rel: String,
    /// Script GUIDs of MonoBehaviours in the file.
    scripts: BTreeSet<String>,
    /// `m_SourcePrefab` GUIDs (variants / nested prefabs).
    sources: BTreeSet<String>,
    /// GUIDs registered by NetworkPrefabsList / NetworkManager components in this file.
    registers: BTreeSet<String>,
    has_registry: bool,
    open_listen: Vec<usize>,
}

fn scan_asset(rel: &str, text: &str) -> AssetInfo {
    let mut a = AssetInfo { rel: rel.to_owned(), ..Default::default() };
    for d in yaml_docs(text) {
        if d.class_id == 1001 {
            for l in d.body.lines().filter(|l| l.trim_start().starts_with("m_SourcePrefab:")) {
                if let Some(g) = guid_in(l) {
                    a.sources.insert(g.to_owned());
                }
            }
        }
        if d.class_id != 114 {
            continue;
        }
        let Some(g) = script_guid(&d) else { continue };
        if g == GUID_NETWORK_PREFABS_LIST || g == GUID_NETWORK_MANAGER {
            a.has_registry = true;
            for l in d.body.lines().filter(|l| l.contains("Prefab: {")) {
                if let Some(pg) = guid_in(l) {
                    a.registers.insert(pg.to_owned());
                }
            }
        }
        if g == GUID_UNITY_TRANSPORT {
            for (i, l) in d.body.lines().enumerate() {
                let t = l.trim();
                if let Some(v) = t.strip_prefix("ServerListenAddress:") {
                    if is_all_interfaces(v.trim().trim_matches('\'').trim_matches('"')) {
                        a.open_listen.push(d.line + 1 + i);
                    }
                }
            }
        }
        a.scripts.insert(g);
    }
    a
}

fn is_all_interfaces(addr: &str) -> bool {
    matches!(addr, "0.0.0.0" | "::" | "[::]" | "0:0:0:0:0:0:0:0")
}

// ------------------------------------------------------------------ project scan

fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name.ends_with('~') || matches!(name, "Library" | "Temp" | "Logs" | "obj" | "Build" | "Builds")
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// Run every rule over `<root>/Assets`.
pub fn check_project(root: &Path) -> Result<CheckReport> {
    let assets = root.join("Assets");
    anyhow::ensure!(assets.is_dir(), "{} has no Assets/ folder", root.display());
    let mut cs_files: Vec<PathBuf> = vec![];
    let mut yaml_files: Vec<PathBuf> = vec![];
    let mut metas: Vec<PathBuf> = vec![];
    let walker = walkdir::WalkDir::new(&assets)
        .into_iter()
        .filter_entry(|e| !(e.file_type().is_dir() && e.depth() > 0 && e.file_name().to_str().map(skip_dir).unwrap_or(false)));
    for e in walker.flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        if cs_files.len() + yaml_files.len() + metas.len() > MAX_FILES {
            break;
        }
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        if name.ends_with(".cs.meta") || name.ends_with(".prefab.meta") {
            metas.push(p.to_path_buf());
        } else if name.ends_with(".cs") {
            cs_files.push(p.to_path_buf());
        } else if name.ends_with(".prefab") || name.ends_with(".unity") || name.ends_with(".asset") {
            yaml_files.push(p.to_path_buf());
        }
    }

    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).context("loading C# grammar")?;
    let mut classes: Vec<Class> = vec![];
    let mut sources: HashMap<String, String> = HashMap::new();
    for p in &cs_files {
        if std::fs::metadata(p).map(|m| m.len() > MAX_CS_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(p) else { continue };
        let r = rel(root, p);
        classes.extend(parse_classes(&mut parser, &src, &r));
        sources.insert(r, src);
    }
    let mut assets_info = vec![];
    for p in &yaml_files {
        if std::fs::metadata(p).map(|m| m.len() > MAX_YAML_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(bytes) = std::fs::read(p) else { continue };
        if !bytes.starts_with(b"%YAML") {
            continue; // binary serialization
        }
        assets_info.push(scan_asset(&rel(root, p), &String::from_utf8_lossy(&bytes)));
    }
    let mut guid_to_path: HashMap<String, String> = HashMap::new();
    for m in &metas {
        if let Some(g) = std::fs::read_to_string(m).ok().as_deref().and_then(meta_guid) {
            guid_to_path.insert(g, rel(root, m).trim_end_matches(".meta").to_owned());
        }
    }
    let mut report = evaluate(&classes, &sources, &assets_info, &guid_to_path);
    report.scripts_scanned = sources.len();
    report.assets_scanned = assets_info.len();
    let manifest = std::fs::read_to_string(root.join("Packages/manifest.json")).unwrap_or_default();
    if !manifest.contains("\"com.unity.netcode.gameobjects\"") {
        report.notes.push("com.unity.netcode.gameobjects is not in Packages/manifest.json — enable the Multiplayer (netcode) capability or install the multiplayer starter kit".into());
    }
    Ok(report)
}

fn evaluate(classes: &[Class], sources: &HashMap<String, String>, assets: &[AssetInfo], guid_to_path: &HashMap<String, String>) -> CheckReport {
    let mut findings: Vec<Finding> = vec![];
    let mut push = |rule: &'static str, severity: Severity, file: &str, line: usize, message: String, fix: &str| {
        findings.push(Finding { rule, severity, file: file.to_owned(), line, message, fix: fix.to_owned() });
    };

    // NetworkBehaviour closure over project classes.
    let mut nb: BTreeSet<String> = NGO_BEHAVIOURS.iter().map(|s| s.to_string()).collect();
    loop {
        let before = nb.len();
        for c in classes {
            if c.bases.first().is_some_and(|b| nb.contains(b)) {
                nb.insert(c.name.clone());
            }
        }
        if nb.len() == before {
            break;
        }
    }
    let is_nb = |c: &Class| nb.contains(&c.name) && !NGO_BEHAVIOURS.contains(&c.name.as_str());
    let project_nbs: BTreeSet<String> = classes.iter().filter(|c| is_nb(c)).map(|c| c.name.clone()).collect();
    // Public NetworkVariable field names declared in NetworkBehaviours (for cross-class writes).
    let nv_names: BTreeSet<String> = classes.iter().filter(|c| is_nb(c)).flat_map(|c| c.fields.iter().map(|f| f.name.clone())).collect();

    for c in classes {
        let in_nb = is_nb(c);
        for f in &c.fields {
            if !in_nb {
                push(
                    "networkvariable-outside-networkbehaviour",
                    Severity::Error,
                    &c.file,
                    f.line,
                    format!("`{}.{}` is a NetworkVariable but {} does not derive from NetworkBehaviour — it will never replicate", c.name, f.name, c.name),
                    "Move the field into a NetworkBehaviour on a NetworkObject (or derive the class from NetworkBehaviour).",
                );
            } else if !f.initialized && !c.methods.iter().any(|m| m.body.contains(&format!("{} = new", f.name))) {
                push(
                    "networkvariable-not-initialized",
                    Severity::Error,
                    &c.file,
                    f.line,
                    format!("`{}.{}` is never initialised; NGO needs the instance before the object spawns", c.name, f.name),
                    "Initialise at the declaration: `NetworkVariable<T> x = new NetworkVariable<T>(default);`.",
                );
            }
        }
        for m in &c.methods {
            if let Some(kind) = m.rpc {
                if !m.name.ends_with(kind) {
                    push(
                        "rpc-name-suffix",
                        Severity::Error,
                        &c.file,
                        m.line,
                        format!("`{}.{}` has [{kind}] but its name does not end with `{kind}` — NGO's code generation rejects it", c.name, m.name),
                        "Rename the method so it ends with the attribute's suffix (e.g. `FireRpc`, `FireServerRpc`).",
                    );
                }
                if !in_nb {
                    push(
                        "rpc-outside-networkbehaviour",
                        Severity::Error,
                        &c.file,
                        m.line,
                        format!("`{}.{}` is an RPC in a class that is not a NetworkBehaviour", c.name, m.name),
                        "RPCs only work as instance methods of a NetworkBehaviour.",
                    );
                }
            }
            for w in &m.value_writes {
                let field = last_ident(&w.target);
                let own = c.fields.iter().find(|f| f.name == field && (w.target == field || w.target == format!("this.{field}")));
                if !in_nb {
                    if nv_names.contains(field) {
                        push(
                            "networkvariable-written-outside-networkbehaviour",
                            Severity::Error,
                            &c.file,
                            w.line,
                            format!("`{}.{}` writes networked state `{}.Value` from a class that is not a NetworkBehaviour", c.name, m.name, w.target),
                            "Ask the owning NetworkBehaviour to change it (an RPC to the server, or a method that checks IsServer).",
                        );
                    }
                    continue;
                }
                let Some(f) = own else { continue };
                let (guards, who): (&[&str], &str) = if f.owner_write { (OWNER_GUARDS, "the owner") } else { (SERVER_GUARDS, "the server") };
                let server_side = !f.owner_write && m.runs_on_server;
                if !server_side && !has_token(&m.body, guards) {
                    push(
                        "networkvariable-write-without-authority",
                        Severity::Warning,
                        &c.file,
                        w.line,
                        format!(
                            "`{}.{}` writes `{}.Value` without checking {} — only {who} may write it; other peers get an error",
                            c.name,
                            m.name,
                            f.name,
                            guards.join("/")
                        ),
                        if f.owner_write { "Guard the write with `if (IsOwner)`." } else { "Guard the write with `if (IsServer)` or move it into an `[Rpc(SendTo.Server)]` method." },
                    );
                }
            }
        }
    }

    // Literal all-interface listen addresses in code.
    for (file, src) in sources {
        for (i, l) in src.lines().enumerate() {
            let t = l.trim_start();
            if t.starts_with("//") || t.starts_with("///") {
                continue;
            }
            let call = l.contains("SetConnectionData(") || l.contains("ServerListenAddress");
            if call && ["\"0.0.0.0\"", "\"::\"", "\"[::]\""].iter().any(|a| l.contains(a)) {
                push(
                    "listen-all-interfaces",
                    Severity::Warning,
                    file,
                    i + 1,
                    "the server listens on all network interfaces — every device that can reach this machine can connect".into(),
                    "Listen on \"127.0.0.1\" for local tests; make LAN/online hosting an explicit, documented setting.",
                );
            }
        }
    }

    // ---- assets
    let class_of_script: HashMap<&str, &str> = guid_to_path
        .iter()
        .filter(|(_, p)| p.ends_with(".cs"))
        .filter_map(|(g, p)| Some((g.as_str(), Path::new(p).file_stem()?.to_str()?)))
        .collect();
    let path_to_guid: HashMap<&str, &str> = guid_to_path.iter().map(|(g, p)| (p.as_str(), g.as_str())).collect();
    let by_path: BTreeMap<&str, &AssetInfo> = assets.iter().map(|a| (a.rel.as_str(), a)).collect();
    let any_registry = assets.iter().any(|a| a.has_registry);
    let registered: BTreeSet<&str> = assets.iter().flat_map(|a| a.registers.iter().map(String::as_str)).collect();

    // scripts of a prefab including its variant base / nested prefabs (depth-limited)
    fn all_scripts<'a>(a: &'a AssetInfo, by_path: &BTreeMap<&str, &'a AssetInfo>, guid_to_path: &HashMap<String, String>, depth: usize, out: &mut BTreeSet<String>) {
        out.extend(a.scripts.iter().cloned());
        if depth == 0 {
            return;
        }
        for s in &a.sources {
            if let Some(src) = guid_to_path.get(s).and_then(|p| by_path.get(p.as_str())) {
                all_scripts(src, by_path, guid_to_path, depth - 1, out);
            }
        }
    }

    for a in assets {
        for &line in &a.open_listen {
            push(
                "listen-all-interfaces",
                Severity::Warning,
                &a.rel,
                line,
                "UnityTransport is serialised with ServerListenAddress 0.0.0.0 — every device that can reach this machine can connect".into(),
                "Set Server Listen Address to 127.0.0.1 (or empty = loopback); widen it only on purpose for LAN/online tests.",
            );
        }
        if !a.rel.ends_with(".prefab") {
            continue;
        }
        let mut scripts = BTreeSet::new();
        all_scripts(a, &by_path, guid_to_path, 4, &mut scripts);
        let has_no = scripts.contains(GUID_NETWORK_OBJECT);
        let behaviours: Vec<&str> = scripts
            .iter()
            .filter_map(|g| {
                if g == GUID_NETWORK_TRANSFORM {
                    Some("NetworkTransform")
                } else {
                    class_of_script.get(g.as_str()).copied().filter(|c| project_nbs.contains(*c))
                }
            })
            .collect();
        if !has_no && !behaviours.is_empty() {
            push(
                "prefab-missing-networkobject",
                Severity::Error,
                &a.rel,
                1,
                format!("prefab has NetworkBehaviour(s) {} but no NetworkObject — it cannot be spawned or synced", behaviours.join(", ")),
                "Add a NetworkObject to the prefab root (unity_prefab_wire add_component NetworkObject).",
            );
        }
        if has_no && a.scripts.contains(GUID_NETWORK_OBJECT) && any_registry {
            let guid = path_to_guid.get(a.rel.as_str()).copied();
            if guid.is_some_and(|g| !registered.contains(g)) {
                push(
                    "prefab-not-registered",
                    Severity::Warning,
                    &a.rel,
                    1,
                    "networked prefab is not in any NetworkPrefabsList nor the NetworkManager's Player Prefab — spawning it fails on clients".into(),
                    "Add it to the project's NetworkPrefabsList (e.g. Assets/_Project/Prefabs/Network/NetworkPrefabs.asset); in-scene placed objects need no entry.",
                );
            }
        }
    }

    findings.sort_by(|a, b| (a.severity, &a.file, a.line, a.rule).cmp(&(b.severity, &b.file, b.line, b.rule)));
    findings.dedup();
    let mut r = CheckReport {
        errors: findings.iter().filter(|f| f.severity == Severity::Error).count(),
        warnings: findings.iter().filter(|f| f.severity == Severity::Warning).count(),
        infos: findings.iter().filter(|f| f.severity == Severity::Info).count(),
        network_behaviours: project_nbs.into_iter().collect(),
        findings,
        ..Default::default()
    };
    if !any_registry && assets.iter().any(|a| a.scripts.contains(GUID_NETWORK_OBJECT)) {
        r.notes.push("no NetworkManager or NetworkPrefabsList found in Assets/ — prefab registration was not checked".into());
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn meta(root: &Path, rel: &str, guid: &str) {
        write(root, &format!("{rel}.meta"), &format!("fileFormatVersion: 2\nguid: {guid}\nMonoImporter:\n  serializedVersion: 2\n"));
    }

    fn prefab(scripts: &[&str]) -> String {
        let mut s = String::from("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: Thing\n");
        for (i, g) in scripts.iter().enumerate() {
            s.push_str(&format!(
                "--- !u!114 &{}\nMonoBehaviour:\n  m_GameObject: {{fileID: 100}}\n  m_Enabled: 1\n  m_Script: {{fileID: 11500000, guid: {g}, type: 3}}\n",
                200 + i
            ));
        }
        s
    }

    const GOOD: &str = r#"
using Unity.Netcode;
using UnityEngine;
namespace Game {
  public class Health : NetworkBehaviour {
    public NetworkVariable<int> Hp = new NetworkVariable<int>(100);
    NetworkVariable<Vector3> _aim = new NetworkVariable<Vector3>(default, NetworkVariableReadPermission.Everyone, NetworkVariableWritePermission.Owner);
    [Rpc(SendTo.Server)] public void DamageRpc(int amount) { Hp.Value -= amount; }
    void Update() { if (IsOwner) _aim.Value = transform.forward; }
    public override void OnNetworkSpawn() { if (IsServer) Hp.Value = 100; }
  }
  public class Boss : Health { }
}"#;

    const BAD: &str = r#"
using Unity.Netcode;
using UnityEngine;
public class Scoreboard : MonoBehaviour {
  NetworkVariable<int> total = new NetworkVariable<int>();
  public Health target;
  void Hit() { target.Hp.Value = 0; }
  [ServerRpc] void Reset() { }
}
public class Turret : NetworkBehaviour {
  NetworkVariable<float> _heat;
  NetworkVariable<int> _ammo = new NetworkVariable<int>(10);
  [Rpc(SendTo.Server)] void Fire() { _ammo.Value--; }
  void Update() { _ammo.Value = 3; }
  [ClientRpc] void FlashClientRpc() { }
  void Host(Unity.Netcode.Transports.UTP.UnityTransport t) { t.SetConnectionData("127.0.0.1", 7777, "0.0.0.0"); }
}
"#;

    #[test]
    fn csharp_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "Assets/Scripts/Health.cs", GOOD);
        write(root, "Assets/Scripts/Bad.cs", BAD);
        let r = check_project(root).unwrap();
        let rules: Vec<(&str, &str, usize)> = r.findings.iter().map(|f| (f.rule, f.file.as_str(), f.line)).collect();
        // GOOD has no findings
        assert!(!r.findings.iter().any(|f| f.file.ends_with("Health.cs")), "{rules:?}");
        assert!(r.network_behaviours.contains(&"Boss".to_string()) && r.network_behaviours.contains(&"Turret".to_string()));
        let has = |rule: &str, line: usize| r.findings.iter().any(|f| f.rule == rule && f.file == "Assets/Scripts/Bad.cs" && f.line == line);
        assert!(has("networkvariable-outside-networkbehaviour", 5), "{rules:?}");
        assert!(has("networkvariable-written-outside-networkbehaviour", 7), "{rules:?}");
        assert!(has("rpc-name-suffix", 8) && has("rpc-outside-networkbehaviour", 8), "{rules:?}");
        assert!(has("networkvariable-not-initialized", 11), "{rules:?}");
        assert!(has("rpc-name-suffix", 13), "{rules:?}");
        // server RPC writing a server variable is fine; Update without IsServer is not
        assert!(!has("networkvariable-write-without-authority", 13), "{rules:?}");
        assert!(has("networkvariable-write-without-authority", 14), "{rules:?}");
        assert!(!has("rpc-name-suffix", 15), "{rules:?}");
        assert!(has("listen-all-interfaces", 16), "{rules:?}");
        assert_eq!(r.errors, r.findings.iter().filter(|f| f.severity == Severity::Error).count());
        assert!(r.notes.iter().any(|n| n.contains("manifest")));
    }

    #[test]
    fn prefab_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "Assets/Scripts/Health.cs", GOOD);
        meta(root, "Assets/Scripts/Health.cs", "11111111111111111111111111111111");
        // NetworkBehaviour without NetworkObject
        write(root, "Assets/Prefabs/Broken.prefab", &prefab(&["11111111111111111111111111111111"]));
        meta(root, "Assets/Prefabs/Broken.prefab", "22222222222222222222222222222222");
        // proper networked prefab, registered
        write(root, "Assets/Prefabs/Enemy.prefab", &prefab(&[GUID_NETWORK_OBJECT, "11111111111111111111111111111111"]));
        meta(root, "Assets/Prefabs/Enemy.prefab", "33333333333333333333333333333333");
        // networked prefab nobody registers
        write(root, "Assets/Prefabs/Pickup.prefab", &prefab(&[GUID_NETWORK_OBJECT]));
        meta(root, "Assets/Prefabs/Pickup.prefab", "44444444444444444444444444444444");
        // variant of Enemy: NetworkObject comes from the base prefab
        write(
            root,
            "Assets/Prefabs/EnemyVariant.prefab",
            "%YAML 1.1\n--- !u!1001 &1\nPrefabInstance:\n  m_SourcePrefab: {fileID: 100100000, guid: 33333333333333333333333333333333, type: 3}\n",
        );
        meta(root, "Assets/Prefabs/EnemyVariant.prefab", "55555555555555555555555555555555");
        write(
            root,
            "Assets/Prefabs/NetworkPrefabs.asset",
            &format!(
                "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: {GUID_NETWORK_PREFABS_LIST}, type: 3}}\n  IsDefault: 0\n  List:\n  - Override: 0\n    Prefab: {{fileID: 100, guid: 33333333333333333333333333333333, type: 3}}\n"
            ),
        );
        write(
            root,
            "Assets/Scenes/Main.unity",
            &format!(
                "%YAML 1.1\n--- !u!114 &5\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: {GUID_UNITY_TRANSPORT}, type: 3}}\n  ConnectionData:\n    Address: 127.0.0.1\n    Port: 7777\n    ServerListenAddress: 0.0.0.0\n"
            ),
        );
        write(root, "Packages/manifest.json", r#"{"dependencies":{"com.unity.netcode.gameobjects":"2.14.0"}}"#);
        let r = check_project(root).unwrap();
        let got: Vec<(&str, &str)> = r.findings.iter().map(|f| (f.rule, f.file.as_str())).collect();
        assert!(got.contains(&("prefab-missing-networkobject", "Assets/Prefabs/Broken.prefab")), "{got:?}");
        assert!(got.contains(&("prefab-not-registered", "Assets/Prefabs/Pickup.prefab")), "{got:?}");
        assert!(!got.iter().any(|(_, f)| *f == "Assets/Prefabs/Enemy.prefab" || *f == "Assets/Prefabs/EnemyVariant.prefab"), "{got:?}");
        let listen = r.findings.iter().find(|f| f.rule == "listen-all-interfaces").unwrap();
        assert_eq!((listen.file.as_str(), listen.line), ("Assets/Scenes/Main.unity", 8));
        assert!(r.notes.is_empty(), "{:?}", r.notes);
        assert_eq!(r.assets_scanned, 6);
    }

    #[test]
    fn helpers() {
        assert_eq!(simple_type("Unity.Netcode.NetworkVariable<int>"), "NetworkVariable");
        assert_eq!(rpc_kind("Unity.Netcode.ServerRpcAttribute"), Some("ServerRpc"));
        assert_eq!(rpc_kind("SerializeField"), None);
        assert!(has_token("if (IsServer) x();", SERVER_GUARDS));
        assert!(!has_token("if (IsServerReady) x();", SERVER_GUARDS));
        assert_eq!(guid_in("  m_Script: {fileID: 11500000, guid: d5a57f767e5e46a458fc5d3c628d0cbb, type: 3}"), Some(GUID_NETWORK_OBJECT));
        assert!(is_all_interfaces("0.0.0.0") && !is_all_interfaces("127.0.0.1"));
    }

    /// The starter kit's own scripts must pass the checker.
    #[test]
    fn multiplayer_starter_kit_is_clean() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let kit = studio_templates::starter_kit("multiplayer").unwrap();
        for (rel, bytes) in kit.files() {
            write(root, &format!("Assets/Starter/{rel}"), std::str::from_utf8(bytes).unwrap());
        }
        let r = check_project(root).unwrap();
        assert!(r.findings.is_empty(), "{:#?}", r.findings);
        assert!(r.network_behaviours.contains(&"NetworkPlayer".to_string()) && r.network_behaviours.contains(&"StarterNetworkTransform".to_string()));
    }
}
