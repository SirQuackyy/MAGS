//! Save-data schema snapshots and migrations.
//!
//! The starter kit's `SaveData` (Assets/_Project/Scripts/Starter/Core/Save/) is saved as
//! JsonUtility JSON with an `int version`. Every shipped shape is recorded under
//! `Tests/Saves/` as `schema_v<N>.json` (the field tree) + `save_v<N>.json` (a sample save in
//! that shape). When `SaveData` changes, [`scaffold`] bumps the version, writes an
//! `ISaveMigration` stub for vN→vN+1, registers it, snapshots the new shape and installs the
//! EditMode tests that load every old fixture through the migration chain.
//!
//! Shapes come from the Unity bridge (`save_schema`, reflection — exact) or from a static
//! tree-sitter read of the C# sources ([`static_schema`], best effort, also used by the merge
//! gate so both sides of a comparison are read the same way).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Snapshot folder (project-relative).
pub const SAVES_DIR: &str = "Tests/Saves";
/// Generated EditMode tests (project-relative).
pub const TESTS_DIR: &str = "Assets/_Project/Tests/EditMode/Saves";
/// Default save type name.
pub const DEFAULT_TYPE: &str = "SaveData";
/// Registry markers in `SaveMigrations.cs`.
pub const REGISTRY_END: &str = "// studio:migrations:end";
/// Marker left in generated migration stubs for decisions only a human/agent can make.
pub const TODO_MARKER: &str = "TODO(save-migration)";

const MAX_DEPTH: usize = 10; // JsonUtility's serialization depth limit

/// One serialized field type. `kind`: int, long, float, double, bool, string, enum, vector2,
/// vector3, vector4, vector2Int, vector3Int, quaternion, color, color32, rect, bounds,
/// object, list, objectRef, unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldType {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "typeName", default, skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    /// Enum members as `Name=Value` (`Name=?` when the value is not a literal).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element: Option<Box<FieldType>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    #[serde(flatten)]
    pub ty: FieldType,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSchema {
    #[serde(default = "one")]
    pub format: u32,
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly: Option<String>,
    pub version: u32,
    /// `bridge` (reflection in the Editor) or `static` (tree-sitter).
    #[serde(default)]
    pub source: String,
    pub fields: Vec<Field>,
    /// Project-relative file declaring the type (static reads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Fingerprint of the *static* read of this shape — the merge gate compares like with like.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub static_fingerprint: Option<String>,
}

fn one() -> u32 {
    1
}

impl FieldType {
    fn simple(kind: &str) -> Self {
        FieldType { kind: kind.into(), type_name: None, values: vec![], fields: vec![], element: None }
    }

    fn named(kind: &str, name: &str) -> Self {
        FieldType { type_name: Some(name.into()), ..Self::simple(kind) }
    }

    /// Short signature used in diffs (`int`, `list<string>`, `enum Difficulty`).
    pub fn sig(&self) -> String {
        match self.kind.as_str() {
            "list" => format!("list<{}>", self.element.as_ref().map(|e| e.sig()).unwrap_or_else(|| "?".into())),
            "enum" | "object" | "unknown" | "objectRef" => match &self.type_name {
                Some(n) => format!("{} {n}", self.kind),
                None => self.kind.clone(),
            },
            k => k.to_owned(),
        }
    }
}

// ------------------------------------------------------------------------------ flatten & diff

/// `(path, type)` for every field, depth-first; objects contribute their own path plus their
/// children (`settings`, `settings.volume`), lists of objects use `name[]` (`inventory[].count`).
pub fn flatten(fields: &[Field]) -> Vec<(String, FieldType)> {
    fn walk(fields: &[Field], prefix: &str, out: &mut Vec<(String, FieldType)>) {
        for f in fields {
            let path = format!("{prefix}{}", f.name);
            push(&path, &f.ty, out);
        }
    }
    fn push(path: &str, ty: &FieldType, out: &mut Vec<(String, FieldType)>) {
        let mut shallow = ty.clone();
        shallow.fields.clear();
        if let Some(e) = &mut shallow.element {
            e.fields.clear();
        }
        out.push((path.to_owned(), shallow));
        match ty.kind.as_str() {
            "object" => walk(&ty.fields, &format!("{path}."), out),
            "list" => {
                if let Some(e) = &ty.element {
                    if e.kind == "object" {
                        walk(&e.fields, &format!("{path}[]."), out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(fields, "", &mut out);
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SchemaDiff {
    /// `(path, type)`
    pub added: Vec<(String, String)>,
    pub removed: Vec<(String, String)>,
    /// `(path, old type, new type)` — includes enum members removed or renumbered.
    pub changed: Vec<(String, String, String)>,
    /// Enums that only gained members (old saves still load).
    pub enum_extended: Vec<String>,
}

impl SchemaDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty() && self.enum_extended.is_empty()
    }

    /// One line for logs / gate messages.
    pub fn summary(&self) -> String {
        let mut parts = vec![];
        if !self.added.is_empty() {
            parts.push(format!("added {}", self.added.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join(", ")));
        }
        if !self.removed.is_empty() {
            parts.push(format!("removed {}", self.removed.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join(", ")));
        }
        if !self.changed.is_empty() {
            parts.push(format!("changed {}", self.changed.iter().map(|(p, a, b)| format!("{p} ({a} → {b})")).collect::<Vec<_>>().join(", ")));
        }
        if !self.enum_extended.is_empty() {
            parts.push(format!("extended enums {}", self.enum_extended.join(", ")));
        }
        if parts.is_empty() { "no changes".into() } else { parts.join("; ") }
    }
}

/// Compare two shapes field by field (type names of nested classes are ignored — only the
/// serialized shape matters; enum members are compared by name and value).
pub fn diff(old: &[Field], new: &[Field]) -> SchemaDiff {
    let a: BTreeMap<String, FieldType> = flatten(old).into_iter().collect();
    let b: BTreeMap<String, FieldType> = flatten(new).into_iter().collect();
    let mut d = SchemaDiff::default();
    // keep declaration order for added/removed
    for (p, t) in flatten(new) {
        if !a.contains_key(&p) {
            d.added.push((p, t.sig()));
        }
    }
    for (p, t) in flatten(old) {
        match b.get(&p) {
            None => d.removed.push((p, t.sig())),
            Some(n) => {
                if shape_key(&t) != shape_key(n) {
                    d.changed.push((p, t.sig(), n.sig()));
                } else if t.kind == "enum" || t.element.as_ref().is_some_and(|e| e.kind == "enum") {
                    // compared as sets: the bridge lists members by value, the static read by declaration
                    let mut ov = enum_values(&t);
                    let mut nv = enum_values(n);
                    ov.sort();
                    nv.sort();
                    if ov != nv {
                        if ov.iter().all(|v| nv.contains(v) && !v.ends_with("=?")) {
                            d.enum_extended.push(p);
                        } else {
                            d.changed.push((p, format!("{} [{}]", t.sig(), ov.join(", ")), format!("{} [{}]", n.sig(), nv.join(", "))));
                        }
                    }
                }
            }
        }
    }
    d
}

fn enum_values(t: &FieldType) -> Vec<String> {
    if t.kind == "enum" {
        t.values.clone()
    } else {
        t.element.as_ref().map(|e| e.values.clone()).unwrap_or_default()
    }
}

/// Shape identity for change detection: kind, list element kind (objects compared by children).
fn shape_key(t: &FieldType) -> String {
    match t.kind.as_str() {
        "list" => format!("list<{}>", t.element.as_ref().map(|e| shape_key(e)).unwrap_or_default()),
        // JsonUtility never writes unknown kinds; reference type names are not part of the JSON
        k => k.to_owned(),
    }
}

pub fn fingerprint(fields: &[Field]) -> String {
    use sha2::{Digest, Sha256};
    // type names of nested classes do not affect the serialized shape
    fn strip(fields: &[Field]) -> Vec<Field> {
        fields
            .iter()
            .map(|f| Field { name: f.name.clone(), ty: strip_ty(&f.ty) })
            .collect()
    }
    fn strip_ty(t: &FieldType) -> FieldType {
        FieldType {
            kind: t.kind.clone(),
            type_name: None,
            values: t.values.clone(),
            fields: strip(&t.fields),
            element: t.element.as_ref().map(|e| Box::new(strip_ty(e))),
        }
    }
    let canon = serde_json::to_string(&strip(fields)).unwrap_or_default();
    let h = Sha256::digest(canon.as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------------------ static read

#[derive(Debug, Clone, Default)]
struct TypeDecl {
    name: String,
    full_name: String,
    kind: &'static str, // class | struct | enum
    serializable: bool,
    base: Option<String>,
    fields: Vec<RawField>,
    enum_members: Vec<(String, Option<String>)>,
    file: String,
}

#[derive(Debug, Clone, Default)]
struct RawField {
    name: String,
    ty: String,
    modifiers: Vec<String>,
    attrs: String,
    init: Option<String>,
}

fn node_text<'a>(n: tree_sitter::Node, src: &'a str) -> &'a str {
    &src[n.byte_range()]
}

fn collect_types(src: &str, file: &str, out: &mut Vec<TypeDecl>) {
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).is_err() {
        return;
    }
    let Some(tree) = parser.parse(src, None) else { return };
    walk_types(tree.root_node(), src, file, "", out);
}

fn walk_types(n: tree_sitter::Node, src: &str, file: &str, prefix: &str, out: &mut Vec<TypeDecl>) {
    let kind = n.kind();
    let mut prefix = prefix.to_owned();
    match kind {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let nm = node_text(name, src);
                prefix = if prefix.is_empty() { nm.to_owned() } else { format!("{prefix}.{nm}") };
            }
        }
        "class_declaration" | "struct_declaration" | "record_declaration" | "enum_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let nm = node_text(name, src).to_owned();
                let full = if prefix.is_empty() { nm.clone() } else { format!("{prefix}.{nm}") };
                let mut d = TypeDecl {
                    name: nm,
                    full_name: full.clone(),
                    kind: match kind {
                        "struct_declaration" => "struct",
                        "enum_declaration" => "enum",
                        _ => "class",
                    },
                    file: file.to_owned(),
                    ..Default::default()
                };
                let mut c = n.walk();
                for ch in n.children(&mut c) {
                    match ch.kind() {
                        "attribute_list" => {
                            let t = node_text(ch, src);
                            if t.contains("Serializable") {
                                d.serializable = true;
                            }
                        }
                        "base_list" => {
                            let t = node_text(ch, src).trim_start_matches(':').trim();
                            let first = t.split(',').next().unwrap_or("").trim();
                            if !first.is_empty() {
                                d.base = Some(first.to_owned());
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(body) = n.child_by_field_name("body") {
                    let mut bc = body.walk();
                    for m in body.named_children(&mut bc) {
                        match m.kind() {
                            "field_declaration" => d.fields.extend(read_field(m, src)),
                            "enum_member_declaration" => {
                                let name = m.child_by_field_name("name").map(|x| node_text(x, src).to_owned()).unwrap_or_default();
                                let value = m.child_by_field_name("value").map(|x| node_text(x, src).trim().to_owned()).or_else(|| {
                                    let t = node_text(m, src);
                                    t.split_once('=').map(|(_, v)| v.trim().to_owned())
                                });
                                if !name.is_empty() {
                                    d.enum_members.push((name, value));
                                }
                            }
                            _ => {}
                        }
                    }
                    out.push(d);
                    // nested types
                    let mut bc = body.walk();
                    for m in body.named_children(&mut bc) {
                        walk_types(m, src, file, &full, out);
                    }
                    return;
                }
                out.push(d);
                return;
            }
        }
        _ => {}
    }
    let mut c = n.walk();
    for ch in n.named_children(&mut c) {
        walk_types(ch, src, file, &prefix, out);
    }
}

fn read_field(n: tree_sitter::Node, src: &str) -> Vec<RawField> {
    let mut attrs = String::new();
    let mut modifiers = vec![];
    let mut decl = None;
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        match ch.kind() {
            "attribute_list" => {
                attrs.push_str(node_text(ch, src));
                attrs.push(' ');
            }
            "modifier" => modifiers.push(node_text(ch, src).trim().to_owned()),
            "variable_declaration" => decl = Some(ch),
            _ => {}
        }
    }
    let Some(decl) = decl else { return vec![] };
    let ty = decl
        .child_by_field_name("type")
        .or_else(|| decl.named_child(0))
        .map(|t| node_text(t, src).split_whitespace().collect::<String>())
        .unwrap_or_default();
    let mut out = vec![];
    let mut dc = decl.walk();
    for v in decl.named_children(&mut dc) {
        if v.kind() != "variable_declarator" {
            continue;
        }
        let name = v
            .child_by_field_name("name")
            .or_else(|| {
                let mut vc = v.walk();
                let first = v.named_children(&mut vc).find(|x| x.kind() == "identifier");
                first
            })
            .map(|x| node_text(x, src).to_owned())
            .unwrap_or_default();
        let text = node_text(v, src);
        let init = text.split_once('=').map(|(_, r)| r.trim().to_owned());
        if !name.is_empty() {
            out.push(RawField { name, ty: ty.clone(), modifiers: modifiers.clone(), attrs: attrs.clone(), init });
        }
    }
    out
}

fn is_serialized(f: &RawField) -> bool {
    let m = |x: &str| f.modifiers.iter().any(|y| y == x);
    if m("static") || m("const") || m("readonly") {
        return false;
    }
    if f.attrs.contains("NonSerialized") || f.attrs.contains("SerializeReference") {
        return false;
    }
    m("public") || f.attrs.contains("SerializeField")
}

const UNITY_STRUCTS: &[(&str, &str)] = &[
    ("Vector2", "vector2"),
    ("Vector3", "vector3"),
    ("Vector4", "vector4"),
    ("Vector2Int", "vector2Int"),
    ("Vector3Int", "vector3Int"),
    ("Quaternion", "quaternion"),
    ("Color", "color"),
    ("Color32", "color32"),
    ("Rect", "rect"),
    ("Bounds", "bounds"),
];

const UNITY_OBJECTS: &[&str] = &[
    "Object", "GameObject", "Transform", "Component", "MonoBehaviour", "ScriptableObject", "Sprite", "Texture", "Texture2D", "Material",
    "AudioClip", "Mesh", "AnimationClip", "RuntimeAnimatorController", "Font",
];

fn strip_ns(t: &str) -> &str {
    let t = t.strip_prefix("global::").unwrap_or(t);
    for p in ["System.Collections.Generic.", "UnityEngine.", "System."] {
        if let Some(r) = t.strip_prefix(p) {
            return r;
        }
    }
    t
}

struct Resolver<'a> {
    by_name: HashMap<&'a str, Vec<&'a TypeDecl>>,
}

impl<'a> Resolver<'a> {
    fn find(&self, name: &str) -> Option<&'a TypeDecl> {
        let simple = name.rsplit('.').next().unwrap_or(name);
        let list = self.by_name.get(simple)?;
        list.iter().find(|d| d.full_name == name || d.full_name.ends_with(&format!(".{name}"))).or_else(|| list.first()).copied()
    }

    fn map_type(&self, text: &str, depth: usize, stack: &mut Vec<String>) -> FieldType {
        let t = strip_ns(text);
        if t.ends_with('?') {
            return FieldType::named("unknown", t);
        }
        if let Some(inner) = t.strip_suffix("[]") {
            let e = self.map_type(inner, depth, stack);
            if e.kind == "list" {
                return FieldType::named("unknown", t);
            }
            return FieldType { element: Some(Box::new(e)), ..FieldType::simple("list") };
        }
        if t.contains("[,") {
            return FieldType::named("unknown", t);
        }
        if let Some(inner) = t.strip_prefix("List<").and_then(|r| r.strip_suffix('>')) {
            let e = self.map_type(inner, depth, stack);
            if e.kind == "list" {
                return FieldType::named("unknown", t);
            }
            return FieldType { element: Some(Box::new(e)), ..FieldType::simple("list") };
        }
        match t {
            "int" | "uint" | "short" | "ushort" | "byte" | "sbyte" | "char" | "Int32" | "UInt32" | "Int16" | "UInt16" | "Byte" | "SByte" | "Char" => {
                return FieldType::simple("int")
            }
            "long" | "ulong" | "Int64" | "UInt64" => return FieldType::simple("long"),
            "float" | "Single" => return FieldType::simple("float"),
            "double" | "Double" => return FieldType::simple("double"),
            "bool" | "Boolean" => return FieldType::simple("bool"),
            "string" | "String" => return FieldType::simple("string"),
            _ => {}
        }
        if let Some((_, k)) = UNITY_STRUCTS.iter().find(|(n, _)| *n == t) {
            return FieldType::simple(k);
        }
        if t.contains('<') {
            return FieldType::named("unknown", t);
        }
        if let Some(d) = self.find(t) {
            if d.kind == "enum" {
                return FieldType { type_name: Some(d.full_name.clone()), values: enum_values_static(d), ..FieldType::simple("enum") };
            }
            if !d.serializable || depth >= MAX_DEPTH || stack.contains(&d.full_name) {
                return FieldType::named("unknown", &d.full_name);
            }
            stack.push(d.full_name.clone());
            let fields = self.fields_of(d, depth + 1, stack);
            stack.pop();
            return FieldType { type_name: Some(d.full_name.clone()), fields, ..FieldType::simple("object") };
        }
        if UNITY_OBJECTS.contains(&t) {
            return FieldType::named("objectRef", t);
        }
        FieldType::named("unknown", t)
    }

    fn fields_of(&self, d: &TypeDecl, depth: usize, stack: &mut Vec<String>) -> Vec<Field> {
        let mut out = vec![];
        // base class fields first (as Unity serializes them)
        if let Some(b) = &d.base {
            if let Some(bd) = self.find(strip_ns(b)).filter(|bd| bd.kind == "class" && bd.full_name != d.full_name) {
                if !stack.contains(&bd.full_name) {
                    stack.push(bd.full_name.clone());
                    out.extend(self.fields_of(bd, depth, stack));
                    stack.pop();
                }
            }
        }
        for f in d.fields.iter().filter(|f| is_serialized(f)) {
            out.push(Field { name: f.name.clone(), ty: self.map_type(&f.ty, depth, stack) });
        }
        out
    }
}

fn parse_int_literal(s: &str) -> Option<i64> {
    let s = s.trim().trim_end_matches(['u', 'U', 'l', 'L']);
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return i64::from_str_radix(&h.replace('_', ""), 16).ok();
    }
    if let Some((a, b)) = s.split_once("<<") {
        let (a, b) = (parse_int_literal(a)?, parse_int_literal(b)?);
        return (0..63).contains(&b).then(|| a << b);
    }
    let s = s.trim_start_matches('(').trim_end_matches(')');
    s.replace('_', "").parse().ok()
}

fn enum_values_static(d: &TypeDecl) -> Vec<String> {
    let mut next: Option<i64> = Some(0);
    d.enum_members
        .iter()
        .map(|(n, v)| {
            let val = match v {
                Some(expr) => parse_int_literal(expr),
                None => next,
            };
            next = val.map(|x| x + 1);
            match val {
                Some(x) => format!("{n}={x}"),
                None => format!("{n}=?"),
            }
        })
        .collect()
}

/// `.cs` files under `Assets/` (skips Library/Packages; ≤ 8000 files, ≤ 2 MB each).
pub fn csharp_sources(root: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
    let assets = root.join("Assets");
    for e in walkdir::WalkDir::new(&assets).into_iter().filter_map(Result::ok) {
        if out.len() >= 8_000 {
            break;
        }
        let p = e.path();
        if !e.file_type().is_file() || p.extension().and_then(|x| x.to_str()) != Some("cs") {
            continue;
        }
        if e.metadata().map(|m| m.len() > 2_000_000).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(p) else { continue };
        let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        out.push((rel, text));
    }
    out
}

/// Read the shape of `type_name` (simple or full name) from C# sources, statically.
pub fn static_schema_from_sources(sources: &[(String, String)], type_name: &str) -> Result<SaveSchema> {
    let mut decls = vec![];
    for (rel, text) in sources {
        // cheap pre-filter: only parse files that declare a type
        if text.contains("class ") || text.contains("struct ") || text.contains("enum ") {
            collect_types(text, rel, &mut decls);
        }
    }
    let mut by_name: HashMap<&str, Vec<&TypeDecl>> = HashMap::new();
    for d in &decls {
        by_name.entry(d.name.as_str()).or_default().push(d);
    }
    let r = Resolver { by_name };
    let target = r
        .find(type_name)
        .filter(|d| d.kind != "enum")
        .with_context(|| format!("no class or struct named `{type_name}` in Assets/**/*.cs"))?;
    let mut stack = vec![target.full_name.clone()];
    let fields = r.fields_of(target, 1, &mut stack);
    let version = static_version(target).unwrap_or(1);
    let fp = fingerprint(&fields);
    Ok(SaveSchema {
        format: 1,
        type_name: target.full_name.clone(),
        assembly: None,
        version,
        source: "static".into(),
        fields,
        file: Some(target.file.clone()),
        static_fingerprint: Some(fp),
    })
}

fn static_version(d: &TypeDecl) -> Option<u32> {
    let konst = d.fields.iter().find(|f| f.name == "CurrentVersion" && f.modifiers.iter().any(|m| m == "const")).and_then(|f| f.init.as_deref()).and_then(parse_int_literal);
    if let Some(v) = konst {
        return u32::try_from(v).ok();
    }
    let v = d.fields.iter().find(|f| f.name == "version")?.init.as_deref()?;
    parse_int_literal(v).and_then(|x| u32::try_from(x).ok())
}

pub fn static_schema(root: &Path, type_name: &str) -> Result<SaveSchema> {
    static_schema_from_sources(&csharp_sources(root), type_name)
}

// ------------------------------------------------------------------------------ fixtures

/// A deterministic sample save in JsonUtility's format. Every sampled value is distinct and
/// non-default (so a lost field shows up in the migration test); kinds whose JsonUtility
/// layout is not plain (rect, bounds, Int vectors, references, unknown) are left out and
/// fall back to SaveData's initializers.
pub fn sample_save(schema: &SaveSchema) -> Value {
    let mut n = 0u32;
    let mut obj = sample_fields(&schema.fields, "", &mut n);
    if let Value::Object(o) = &mut obj {
        if o.contains_key("version") {
            o.insert("version".into(), json!(schema.version));
        }
    }
    obj
}

fn sample_fields(fields: &[Field], prefix: &str, n: &mut u32) -> Value {
    let mut o = serde_json::Map::new();
    for f in fields {
        if let Some(v) = sample_value(&f.ty, &format!("{prefix}{}", f.name), n) {
            o.insert(f.name.clone(), v);
        }
    }
    Value::Object(o)
}

fn sample_value(t: &FieldType, path: &str, n: &mut u32) -> Option<Value> {
    *n += 1;
    let k = f64::from(*n);
    Some(match t.kind.as_str() {
        "int" | "long" => json!(10 + *n),
        "float" | "double" => json!(k + 0.5),
        "bool" => json!(true),
        "string" => json!(format!("sample-{path}")),
        "enum" => {
            // a declared, non-first value when there is one
            let vals: Vec<i64> = t.values.iter().filter_map(|v| v.rsplit_once('=').and_then(|(_, x)| x.parse().ok())).collect();
            json!(vals.get(1).or(vals.first()).copied().unwrap_or(0))
        }
        "vector2" => json!({"x": k, "y": k + 1.0}),
        "vector3" => json!({"x": k, "y": k + 1.0, "z": k + 2.0}),
        "vector4" | "quaternion" => json!({"x": k, "y": k + 1.0, "z": k + 2.0, "w": k + 3.0}),
        "color" => json!({"r": 0.25, "g": 0.5, "b": 0.75, "a": 1.0}),
        "color32" => json!({"r": 10, "g": 20, "b": 30, "a": 255}),
        "object" => sample_fields(&t.fields, &format!("{path}."), n),
        "list" => {
            let e = t.element.as_ref()?;
            let a = sample_value(e, &format!("{path}[]"), n)?;
            let b = sample_value(e, &format!("{path}[]"), n)?;
            json!([a, b])
        }
        _ => return None,
    })
}

// ------------------------------------------------------------------------------ snapshots on disk

pub fn schema_rel(version: u32) -> String {
    format!("{SAVES_DIR}/schema_v{version}.json")
}

pub fn fixture_rel(version: u32) -> String {
    format!("{SAVES_DIR}/save_v{version}.json")
}

/// `(version, schema path)` for every `Tests/Saves/schema_v<N>.json`, ascending.
pub fn list_snapshots(root: &Path) -> Vec<(u32, PathBuf)> {
    let re = regex::Regex::new(r"^schema_v(\d+)\.json$").unwrap();
    let mut v: Vec<(u32, PathBuf)> = std::fs::read_dir(root.join(SAVES_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ver = re.captures(&name)?.get(1)?.as_str().parse().ok()?;
            Some((ver, e.path()))
        })
        .collect();
    v.sort();
    v
}

pub fn read_snapshot(path: &Path) -> Result<SaveSchema> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

pub fn latest_snapshot(root: &Path) -> Result<Option<SaveSchema>> {
    match list_snapshots(root).last() {
        Some((_, p)) => Ok(Some(read_snapshot(p)?)),
        None => Ok(None),
    }
}

pub fn pretty(v: &impl Serialize) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// Files of a snapshot of `schema` (schema + sample fixture).
pub fn snapshot_files(schema: &SaveSchema) -> Vec<(String, String)> {
    vec![(schema_rel(schema.version), pretty(schema)), (fixture_rel(schema.version), pretty(&sample_save(schema)))]
}

// ------------------------------------------------------------------------------ scaffold

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedWrite {
    pub path: String,
    /// `new` (file did not exist) or `edit`.
    pub kind: &'static str,
    pub contents: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScaffoldPlan {
    pub from: u32,
    pub to: u32,
    pub diff: SchemaDiff,
    pub writes: Vec<PlannedWrite>,
    pub notes: Vec<String>,
}

/// What the scaffold needs to know about the project (gathered by the caller).
pub struct ScaffoldInput<'a> {
    /// Latest snapshot (`Tests/Saves/schema_v<N>.json`).
    pub old: &'a SaveSchema,
    /// Current shape (bridge or static read).
    pub new: &'a SaveSchema,
    /// `(project-relative path, contents)` of the file declaring the save type.
    pub save_type_file: Option<(String, String)>,
    /// `(path, contents)` of the `SaveMigrations.cs` registry (file with [`REGISTRY_END`]).
    pub registry: Option<(String, String)>,
    /// Assembly that contains the save type (`Game.Starter.Core`, `Assembly-CSharp`…).
    pub assembly: Option<String>,
    /// Does a project-relative path exist?
    pub exists: &'a dyn Fn(&str) -> bool,
    /// Date stamp for the stub's doc comment.
    pub date: String,
    /// EditMode test templates: `(file name, contents)`; `{{SAVE_ASSEMBLY}}` is substituted.
    pub test_templates: Vec<(String, String)>,
}

fn class_name(from: u32, to: u32) -> String {
    format!("SaveMigration_V{from}_To_V{to}")
}

fn parent_of(path: &str) -> String {
    path.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default()
}

fn namespace_of(src: &str) -> Option<String> {
    regex::Regex::new(r"(?m)^\s*namespace\s+([A-Za-z_][\w.]*)").unwrap().captures(src).map(|c| c[1].to_owned())
}

/// C# expression reaching the object that holds `path`'s last segment, plus that segment.
/// `settings.audio.volume` → (`data.GetObj("settings")?.GetObj("audio")`, `volume`);
/// list elements (`inventory[].count`) get a loop.
fn access(path: &str) -> (Vec<String>, String) {
    // returns (statements prefix lines, target expression) — the last line uses `{t}`
    let segs: Vec<&str> = path.split('.').collect();
    let (last, parents) = segs.split_last().unwrap();
    let mut expr = "data".to_owned();
    let mut loops = vec![];
    for (i, p) in parents.iter().enumerate() {
        if let Some(list) = p.strip_suffix("[]") {
            let var = format!("item{i}");
            loops.push(format!("foreach (SaveJson.Obj {var} in {expr}.GetObjList(\"{list}\"))"));
            expr = var;
        } else {
            expr = format!("{expr}.GetObj(\"{p}\")");
        }
    }
    (loops, format!("{expr}|{last}"))
}

fn stub_line(path: &str, call: &str) -> Vec<String> {
    let (loops, target) = access(path);
    let (expr, last) = target.split_once('|').unwrap();
    let last = last.trim_end_matches("[]");
    let call = call.replace("{name}", last);
    let mut out = loops.clone();
    let stmt = if expr == "data" { format!("data.{call};") } else if loops.is_empty() { format!("{expr}?.{call};") } else { format!("{expr}.{call};") };
    out.push(stmt);
    out
}

/// The C# migration stub for one version step.
pub fn migration_stub(namespace: Option<&str>, from: u32, to: u32, d: &SchemaDiff, date: &str) -> String {
    let cls = class_name(from, to);
    let mut body: Vec<String> = vec![];
    let comment = |s: &mut Vec<String>, t: String| s.push(format!("// {t}"));
    if d.is_empty() {
        comment(&mut body, "No shape change was detected; this step only bumps the version.".into());
    }
    if !d.added.is_empty() {
        comment(&mut body, "Added — old saves get SaveData's field initializers. Set a better value from the old data if you can:".into());
        for (p, t) in &d.added {
            comment(&mut body, format!("  {p} ({t})"));
        }
    }
    // likely renames: same parent, same type, one removed + one added
    let mut renames = vec![];
    for (rp, rt) in &d.removed {
        let cands: Vec<&(String, String)> = d.added.iter().filter(|(ap, at)| at == rt && parent_of_path(ap) == parent_of_path(rp)).collect();
        if cands.len() == 1 {
            renames.push((rp.clone(), cands[0].0.clone()));
        }
    }
    if !d.removed.is_empty() {
        comment(&mut body, "Removed — these values are dropped on load unless you move them:".into());
        for (p, t) in &d.removed {
            comment(&mut body, format!("  {p} ({t})"));
        }
    }
    for (from_p, to_p) in &renames {
        let new_last = to_p.rsplit('.').next().unwrap_or(to_p).trim_end_matches("[]").to_owned();
        body.push(format!("// {TODO_MARKER}: if `{from_p}` was renamed to `{to_p}`, keep the value by uncommenting:"));
        for l in stub_line(from_p, &format!("Rename(\"{{name}}\", \"{new_last}\")")) {
            body.push(format!("// {l}"));
        }
    }
    for (p, a, b) in &d.changed {
        body.push(format!("// {TODO_MARKER}: `{p}` changed from {a} to {b} — convert the stored value, e.g.:"));
        for l in stub_line(p, "Map(\"{name}\", old => old)") {
            body.push(format!("// {l}"));
        }
    }
    for p in &d.enum_extended {
        comment(&mut body, format!("{p}: enum gained members (stored as numbers) — old values still load."));
    }
    let mut out = String::new();
    out.push_str("// Generated by the studio's save_migration_scaffold. Edit freely; keep FromVersion.\n");
    out.push_str("using System.Collections.Generic;\n\n");
    let indent = if namespace.is_some() { "    " } else { "" };
    if let Some(ns) = namespace {
        out.push_str(&format!("namespace {ns}\n{{\n"));
    }
    out.push_str(&format!("{indent}/// <summary>Upgrades version {from} saves to version {to} ({date}).</summary>\n"));
    out.push_str(&format!("{indent}public sealed class {cls} : ISaveMigration\n{indent}{{\n"));
    out.push_str(&format!("{indent}    public int FromVersion => {from};\n\n"));
    out.push_str(&format!("{indent}    public void Migrate(SaveJson.Obj data)\n{indent}    {{\n"));
    for l in &body {
        out.push_str(&format!("{indent}        {l}\n"));
    }
    out.push_str(&format!("{indent}    }}\n{indent}}}\n"));
    if namespace.is_some() {
        out.push_str("}\n");
    }
    out
}

fn parent_of_path(p: &str) -> &str {
    p.rsplit_once('.').map(|(a, _)| a).unwrap_or("")
}

/// Insert `new <cls>(),` before the registry end marker (idempotent).
pub fn register_migration(registry: &str, cls: &str) -> Option<String> {
    if registry.contains(&format!("new {cls}()")) {
        return Some(registry.to_owned());
    }
    let idx = registry.find(REGISTRY_END)?;
    let line_start = registry[..idx].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let indent: String = registry[line_start..idx].chars().take_while(|c| c.is_whitespace()).collect();
    let mut out = String::with_capacity(registry.len() + 64);
    out.push_str(&registry[..line_start]);
    out.push_str(&format!("{indent}new {cls}(),\n"));
    out.push_str(&registry[line_start..]);
    Some(out)
}

/// Bump `const int CurrentVersion = N` (or `int version = N`) from `from` to `to`.
pub fn bump_version(src: &str, from: u32, to: u32) -> Option<String> {
    for pat in [r"(const\s+int\s+CurrentVersion\s*=\s*)(\d+)", r"(\bint\s+version\s*=\s*)(\d+)"] {
        let re = regex::Regex::new(pat).unwrap();
        if let Some(c) = re.captures(src) {
            if c[2].parse::<u32>().ok() != Some(from) {
                continue;
            }
            let m = c.get(2).unwrap();
            return Some(format!("{}{to}{}", &src[..m.start()], &src[m.end()..]));
        }
    }
    None
}

/// Plan the files for one migration step (pure: the caller reads/writes the disk).
pub fn scaffold(input: &ScaffoldInput) -> Result<ScaffoldPlan> {
    let (old, new) = (input.old, input.new);
    let d = diff(&old.fields, &new.fields);
    let from = old.version;
    if new.version > from + 1 {
        bail!("the save version jumped from {from} to {} without a snapshot in between — snapshot each shipped version (save_schema_snapshot) or lower CurrentVersion to {}", new.version, from + 1);
    }
    if new.version < from {
        bail!("SaveData version {} is lower than the latest snapshot (v{from}) — versions only go up", new.version);
    }
    if d.is_empty() && new.version == from {
        return Ok(ScaffoldPlan { from, to: from, diff: d, writes: vec![], notes: vec![format!("SaveData matches the v{from} snapshot — nothing to migrate")] });
    }
    let to = from + 1;
    let mut plan = ScaffoldPlan { from, to, diff: d.clone(), writes: vec![], notes: vec![] };
    let cls = class_name(from, to);
    let write = |path: String, contents: String, plan: &mut ScaffoldPlan| {
        let kind = if (input.exists)(&path) { "edit" } else { "new" };
        plan.writes.push(PlannedWrite { path, kind, contents });
    };

    // 1. version bump
    if new.version == from {
        match &input.save_type_file {
            Some((path, src)) => match bump_version(src, from, to) {
                Some(updated) => write(path.clone(), updated, &mut plan),
                None => plan.notes.push(format!("could not find `const int CurrentVersion = {from}` in {path}: set it to {to} by hand")),
            },
            None => plan.notes.push(format!("set SaveData.CurrentVersion to {to} by hand (declaring file not found)")),
        }
    }

    // 2. stub + registry
    let ns = input.registry.as_ref().and_then(|(_, s)| namespace_of(s)).or_else(|| input.save_type_file.as_ref().and_then(|(_, s)| namespace_of(s)));
    let dir = input
        .registry
        .as_ref()
        .map(|(p, _)| parent_of(p))
        .or_else(|| input.save_type_file.as_ref().map(|(p, _)| parent_of(p)))
        .unwrap_or_else(|| "Assets/_Project/Scripts/Save".into());
    let stub_path = format!("{dir}/Migrations/{cls}.cs");
    if (input.exists)(&stub_path) {
        plan.notes.push(format!("{stub_path} already exists — left as is"));
    } else {
        write(stub_path, migration_stub(ns.as_deref(), from, to, &d, &input.date), &mut plan);
    }
    match &input.registry {
        Some((path, src)) => match register_migration(src, &cls) {
            Some(updated) if updated != *src => write(path.clone(), updated, &mut plan),
            Some(_) => {}
            None => plan.notes.push(format!("{path} has no `{REGISTRY_END}` marker: add `new {cls}(),` to the migration list by hand")),
        },
        None => plan.notes.push(format!("no SaveMigrations.cs registry found: add `new {cls}()` to your migration list")),
    }

    // 3. snapshots: the old fixture (if missing) and the new version
    if !(input.exists)(&fixture_rel(from)) {
        write(fixture_rel(from), pretty(&sample_save(old)), &mut plan);
    }
    let mut next = new.clone();
    next.version = to;
    for (p, c) in snapshot_files(&next) {
        write(p, c, &mut plan);
    }

    // 4. tests (once)
    let assembly = input.assembly.clone().or_else(|| new.assembly.clone());
    match assembly.as_deref() {
        Some("Assembly-CSharp") | Some("Assembly-CSharp-firstpass") => plan.notes.push(
            "SaveData compiles into Assembly-CSharp, which test assemblies cannot reference — move it into an .asmdef (the starter kit's Game.Starter.Core) to get the generated migration and fuzz tests".into(),
        ),
        _ => {
            let asm = assembly.unwrap_or_else(|| "Game.Starter.Core".into());
            for (name, text) in &input.test_templates {
                let path = format!("{TESTS_DIR}/{name}");
                if !(input.exists)(&path) {
                    write(path, text.replace("{{SAVE_ASSEMBLY}}", &asm), &mut plan);
                }
            }
        }
    }
    if !d.changed.is_empty() || plan.writes.iter().any(|w| w.contents.contains(TODO_MARKER)) {
        plan.notes.push(format!("review the {TODO_MARKER} lines in the stub (renames / type changes need a decision), then run the EditMode tests"));
    }
    Ok(plan)
}

/// The bundled EditMode save tests (`{{SAVE_ASSEMBLY}}` placeholder in the asmdef).
pub fn test_templates() -> Vec<(String, String)> {
    studio_templates::save_test_templates()
}

/// Find `SaveMigrations.cs`-style registries (files containing [`REGISTRY_END`]).
pub fn find_registry(sources: &[(String, String)]) -> Option<(String, String)> {
    sources.iter().find(|(_, s)| s.contains(REGISTRY_END)).cloned()
}

/// Nearest `.asmdef` name above `rel` (project-relative file), else `Assembly-CSharp`.
pub fn assembly_for(root: &Path, rel: &str) -> String {
    let mut dir = root.join(rel);
    while dir.pop() {
        if !dir.starts_with(root.join("Assets")) {
            break;
        }
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("asmdef") {
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        if let Some(name) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok().and_then(|v| v["name"].as_str().map(String::from)) {
                            return name;
                        }
                    }
                }
            }
        }
    }
    "Assembly-CSharp".into()
}

// ------------------------------------------------------------------------------ merge gate

/// Merge-gate rule (enforced once `Tests/Saves/` has a snapshot, i.e. a save format shipped):
/// if this branch changed the save type (or a type it contains), the latest snapshot must
/// match the code, every snapshot step needs an `ISaveMigration`, and every snapshot needs
/// its fixture. Returns gate violations (blocking).
pub fn merge_gate_check(worktree: &Path, changed: &[String]) -> Vec<String> {
    let snaps = list_snapshots(worktree);
    let Some((_, latest_path)) = snaps.last() else { return vec![] };
    let Ok(latest) = read_snapshot(latest_path) else {
        return vec![format!("save-data: {} is not a valid schema snapshot", latest_path.strip_prefix(worktree).unwrap_or(latest_path).display())];
    };
    let mut names: Vec<String> = vec![latest.type_name.rsplit('.').next().unwrap_or(&latest.type_name).to_owned()];
    for (_, t) in flatten(&latest.fields) {
        if let Some(n) = t.type_name.as_ref().filter(|_| matches!(t.kind.as_str(), "object" | "enum")) {
            names.push(n.rsplit('.').next().unwrap_or(n).to_owned());
        }
        if let Some(n) = t.element.as_ref().and_then(|e| e.type_name.as_ref()) {
            names.push(n.rsplit('.').next().unwrap_or(n).to_owned());
        }
    }
    names.sort();
    names.dedup();
    let decl = regex::Regex::new(&format!(r"\b(class|struct|enum)\s+({})\b", names.iter().map(|n| regex::escape(n)).collect::<Vec<_>>().join("|"))).unwrap();
    let touched = changed.iter().filter(|f| f.ends_with(".cs")).any(|f| std::fs::read_to_string(worktree.join(f)).map(|t| decl.is_match(&t)).unwrap_or(false));
    let snapshot_touched = changed.iter().any(|f| f.starts_with(&format!("{SAVES_DIR}/")));
    if !touched && !snapshot_touched {
        return vec![];
    }
    let mut v = vec![];
    let sources = csharp_sources(worktree);
    if touched {
        match static_schema_from_sources(&sources, &latest.type_name) {
            Ok(now) => {
                let same = match &latest.static_fingerprint {
                    Some(fp) => now.static_fingerprint.as_deref() == Some(fp.as_str()),
                    None => diff(&latest.fields, &now.fields).is_empty(),
                };
                if !same {
                    let d = diff(&latest.fields, &now.fields);
                    v.push(format!(
                        "save-data: {} changed since the v{} snapshot ({}) — run save_migration_scaffold (unity-systems) and save_schema_snapshot (qa-telemetry) so old saves keep loading",
                        latest.type_name,
                        latest.version,
                        d.summary()
                    ));
                }
            }
            Err(e) => tracing::warn!("save-data gate: static read failed: {e:#}"),
        }
    }
    for w in snaps.windows(2) {
        let (a, b) = (w[0].0, w[1].0);
        if b != a + 1 {
            v.push(format!("save-data: snapshots jump from v{a} to v{b}"));
            continue;
        }
        let re = regex::Regex::new(&format!(r"FromVersion\s*(=>|\{{\s*get\s*(=>|\{{\s*return))\s*{a}\b|\b{}\b", regex::escape(&class_name(a, b)))).unwrap();
        if !sources.iter().any(|(_, s)| re.is_match(s)) {
            v.push(format!("save-data: no ISaveMigration upgrades v{a} → v{b} (Tests/Saves has schema_v{b}.json)"));
        }
    }
    for (ver, _) in &snaps {
        if !worktree.join(fixture_rel(*ver)).is_file() {
            v.push(format!("save-data: {} is missing (every snapshot needs its sample save)", fixture_rel(*ver)));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVE_V1: &str = r#"
using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter
{
    [Serializable]
    public class SaveData
    {
        public const int CurrentVersion = 1;
        public int version = CurrentVersion;
        public string playerName = "Player";
        public int gold;
        public float playTime;
        public Vector3 checkpoint;
        public Difficulty difficulty;
        public List<ItemStack> inventory = new List<ItemStack>();
        public Settings settings = new Settings();
        [SerializeField] private bool tutorialDone;
        [NonSerialized] public int cached;
        public static int Counter;
        public readonly int fixedValue = 3;
        private int hidden;
        public Dictionary<string, int> flags;
        public GameObject prefab;
        public int Level { get; set; }
    }

    public enum Difficulty { Easy, Normal, Hard = 5 }

    [Serializable] public class ItemStack { public string id = ""; public int count; }
    [Serializable] public struct Settings { public float volume; public bool subtitles; }
    public class NotSerializable { public int x; }
}
"#;

    fn v1() -> SaveSchema {
        static_schema_from_sources(&[("Assets/_Project/Scripts/Save/SaveData.cs".into(), SAVE_V1.into())], "SaveData").unwrap()
    }

    fn names(s: &SaveSchema) -> Vec<String> {
        flatten(&s.fields).into_iter().map(|(p, t)| format!("{p}:{}", t.sig())).collect()
    }

    #[test]
    fn static_read_follows_unity_serialization_rules() {
        let s = v1();
        assert_eq!(s.type_name, "Game.Starter.SaveData");
        assert_eq!(s.version, 1);
        assert_eq!(s.file.as_deref(), Some("Assets/_Project/Scripts/Save/SaveData.cs"));
        assert_eq!(
            names(&s),
            [
                "version:int",
                "playerName:string",
                "gold:int",
                "playTime:float",
                "checkpoint:vector3",
                "difficulty:enum Game.Starter.Difficulty",
                "inventory:list<object Game.Starter.ItemStack>",
                "inventory[].id:string",
                "inventory[].count:int",
                "settings:object Game.Starter.Settings",
                "settings.volume:float",
                "settings.subtitles:bool",
                "tutorialDone:bool",
                "flags:unknown Dictionary<string,int>",
                "prefab:objectRef GameObject",
            ]
        );
        let diff_ty = &s.fields.iter().find(|f| f.name == "difficulty").unwrap().ty;
        assert_eq!(diff_ty.values, ["Easy=0", "Normal=1", "Hard=5"]);
        assert!(s.static_fingerprint.is_some());
        // JSON round trip of the snapshot format
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"type\":\"Game.Starter.SaveData\"") && j.contains("\"staticFingerprint\""));
        assert_eq!(serde_json::from_str::<SaveSchema>(&j).unwrap(), s);
    }

    #[test]
    fn diff_detects_adds_removes_type_and_enum_changes() {
        let old = v1();
        let src2 = SAVE_V1
            .replace("public int gold;", "public int coins;")
            .replace("public float playTime;", "public double playTime;")
            .replace("public int count; }", "public int count; public int quality; }")
            .replace("Hard = 5 }", "Hard = 5, Nightmare }");
        let new = static_schema_from_sources(&[("a.cs".into(), src2)], "SaveData").unwrap();
        let d = diff(&old.fields, &new.fields);
        assert_eq!(d.added, vec![("coins".to_string(), "int".to_string()), ("inventory[].quality".into(), "int".into())]);
        assert_eq!(d.removed, vec![("gold".to_string(), "int".to_string())]);
        assert_eq!(d.changed, vec![("playTime".to_string(), "float".to_string(), "double".to_string())]);
        assert_eq!(d.enum_extended, vec!["difficulty".to_string()]);
        assert_ne!(old.static_fingerprint, new.static_fingerprint);
        // renumbering an enum is breaking (JsonUtility stores the number)
        let src3 = SAVE_V1.replace("Easy, Normal, Hard = 5", "Normal, Easy, Hard = 5");
        let reordered = static_schema_from_sources(&[("a.cs".into(), src3)], "SaveData").unwrap();
        let d = diff(&old.fields, &reordered.fields);
        assert_eq!(d.changed.len(), 1);
        assert!(d.changed[0].0 == "difficulty" && d.enum_extended.is_empty());
        // identical shapes → empty diff, same fingerprint (comments/whitespace don't matter)
        let same = static_schema_from_sources(&[("b.cs".into(), SAVE_V1.replace("public int gold;", "public int   gold; // money"))], "Game.Starter.SaveData").unwrap();
        assert!(diff(&old.fields, &same.fields).is_empty());
        assert_eq!(old.static_fingerprint, same.static_fingerprint);
    }

    #[test]
    fn sample_save_is_deterministic_and_non_default() {
        let s = v1();
        let a = sample_save(&s);
        assert_eq!(a, sample_save(&s));
        assert_eq!(a["version"], 1);
        assert_eq!(a["playerName"], "sample-playerName");
        assert_eq!(a["tutorialDone"], true);
        assert_eq!(a["difficulty"], 1, "second declared enum value");
        assert_eq!(a["inventory"].as_array().unwrap().len(), 2);
        assert!(a["inventory"][0]["id"].as_str().unwrap().starts_with("sample-inventory[]"));
        assert!(a["checkpoint"]["z"].is_number());
        assert!(a.get("flags").is_none() && a.get("prefab").is_none(), "unsampleable kinds are left out");
        assert_ne!(a["gold"], a["settings"]["volume"]);
    }

    #[test]
    fn version_bump_and_registry_edit() {
        assert_eq!(bump_version("public const int CurrentVersion = 3;", 3, 4).unwrap(), "public const int CurrentVersion = 4;");
        assert!(bump_version("public const int CurrentVersion = 2;", 3, 4).is_none());
        assert_eq!(bump_version("public int version = 1;", 1, 2).unwrap(), "public int version = 2;");
        let reg = "        {\n            // studio:migrations:begin\n            // studio:migrations:end\n        };\n";
        let once = register_migration(reg, "SaveMigration_V1_To_V2").unwrap();
        assert!(once.contains("            new SaveMigration_V1_To_V2(),\n            // studio:migrations:end"));
        assert_eq!(register_migration(&once, "SaveMigration_V1_To_V2").unwrap(), once, "idempotent");
        assert!(register_migration("no marker", "X").is_none());
    }

    fn templates() -> Vec<(String, String)> {
        vec![("Game.Tests.Saves.asmdef".into(), "{\"references\":[\"{{SAVE_ASSEMBLY}}\"]}".into()), ("SaveFuzzTests.cs".into(), "class T {}".into())]
    }

    #[test]
    fn scaffold_output() {
        let old = v1();
        let save_path = "Assets/_Project/Scripts/Starter/Core/Save/SaveData.cs";
        let src2 = SAVE_V1.replace("public int gold;", "public int coins;").replace("public float playTime;", "public string playTime;");
        let new = static_schema_from_sources(&[(save_path.into(), src2.clone())], "SaveData").unwrap();
        let registry = (
            "Assets/_Project/Scripts/Starter/Core/Save/SaveMigrations.cs".to_string(),
            "namespace Game.Starter\n{\n    static class SaveMigrations\n    {\n        static ISaveMigration[] Build() => new ISaveMigration[]\n        {\n            // studio:migrations:begin\n            // studio:migrations:end\n        };\n    }\n}\n".to_string(),
        );
        let exists = |p: &str| {
            ["Tests/Saves/save_v1.json", "Tests/Saves/schema_v1.json", "Assets/_Project/Scripts/Starter/Core/Save/SaveData.cs", "Assets/_Project/Scripts/Starter/Core/Save/SaveMigrations.cs"].contains(&p)
        };
        let input = ScaffoldInput {
            old: &old,
            new: &new,
            save_type_file: Some((save_path.into(), src2)),
            registry: Some(registry),
            assembly: Some("Game.Starter.Core".into()),
            exists: &exists,
            date: "2026-12-11".into(),
            test_templates: templates(),
        };
        let plan = scaffold(&input).unwrap();
        assert_eq!((plan.from, plan.to), (1, 2));
        let paths: Vec<&str> = plan.writes.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                save_path,
                "Assets/_Project/Scripts/Starter/Core/Save/Migrations/SaveMigration_V1_To_V2.cs",
                "Assets/_Project/Scripts/Starter/Core/Save/SaveMigrations.cs",
                "Tests/Saves/schema_v2.json",
                "Tests/Saves/save_v2.json",
                "Assets/_Project/Tests/EditMode/Saves/Game.Tests.Saves.asmdef",
                "Assets/_Project/Tests/EditMode/Saves/SaveFuzzTests.cs",
            ]
        );
        let get = |p: &str| plan.writes.iter().find(|w| w.path == p).unwrap();
        assert!(get(save_path).contents.contains("public const int CurrentVersion = 2;"));
        assert_eq!(get(save_path).kind, "edit");
        let stub = &get("Assets/_Project/Scripts/Starter/Core/Save/Migrations/SaveMigration_V1_To_V2.cs").contents;
        assert!(stub.contains("namespace Game.Starter") && stub.contains("public int FromVersion => 1;"), "{stub}");
        assert!(stub.contains("// data.Rename(\"gold\", \"coins\");"), "rename suggestion: {stub}");
        assert!(stub.contains("TODO(save-migration): `playTime` changed from float to string"), "{stub}");
        assert!(get("Assets/_Project/Scripts/Starter/Core/Save/SaveMigrations.cs").contents.contains("new SaveMigration_V1_To_V2(),"));
        let schema2: SaveSchema = serde_json::from_str(&get("Tests/Saves/schema_v2.json").contents).unwrap();
        assert_eq!(schema2.version, 2);
        let fixture2: Value = serde_json::from_str(&get("Tests/Saves/save_v2.json").contents).unwrap();
        assert_eq!(fixture2["version"], 2);
        assert!(fixture2.get("coins").is_some());
        assert!(get("Assets/_Project/Tests/EditMode/Saves/Game.Tests.Saves.asmdef").contents.contains("Game.Starter.Core"));
        assert!(plan.notes.iter().any(|n| n.contains(TODO_MARKER)));

        // the stub is valid C#
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        assert!(!parser.parse(stub, None).unwrap().root_node().has_error(), "{stub}");

        // nothing changed → nothing to write; version jumps are refused
        let same = ScaffoldInput { new: &old, ..input };
        assert!(scaffold(&same).unwrap().writes.is_empty());
        let mut jumped = new.clone();
        jumped.version = 3;
        assert!(scaffold(&ScaffoldInput { new: &jumped, ..same }).is_err());
    }

    #[test]
    fn nested_access_in_stubs() {
        let d = SchemaDiff {
            removed: vec![("inventory[].qty".into(), "int".into()), ("settings.vol".into(), "float".into())],
            added: vec![("inventory[].count".into(), "int".into()), ("settings.volume".into(), "float".into())],
            ..Default::default()
        };
        let stub = migration_stub(None, 3, 4, &d, "today");
        assert!(stub.contains("// foreach (SaveJson.Obj item0 in data.GetObjList(\"inventory\"))"), "{stub}");
        assert!(stub.contains("// item0.Rename(\"qty\", \"count\");"), "{stub}");
        assert!(stub.contains("// data.GetObj(\"settings\")?.Rename(\"vol\", \"volume\");"), "{stub}");
        assert!(stub.contains("public sealed class SaveMigration_V3_To_V4 : ISaveMigration"));
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        assert!(!parser.parse(&stub, None).unwrap().root_node().has_error());
    }

    #[test]
    fn merge_gate_requires_snapshot_migration_and_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let save = "Assets/_Project/Scripts/Save/SaveData.cs";
        std::fs::create_dir_all(root.join("Assets/_Project/Scripts/Save")).unwrap();
        std::fs::write(root.join(save), SAVE_V1).unwrap();
        // no snapshots yet → not enforced
        assert!(merge_gate_check(root, &[save.into()]).is_empty());
        let s = static_schema(root, "SaveData").unwrap();
        std::fs::create_dir_all(root.join(SAVES_DIR)).unwrap();
        for (p, c) in snapshot_files(&s) {
            std::fs::write(root.join(p), c).unwrap();
        }
        assert!(merge_gate_check(root, &[save.into()]).is_empty(), "matches the snapshot");
        // change SaveData without a snapshot → blocked
        std::fs::write(root.join(save), SAVE_V1.replace("public int gold;", "public int gold; public int gems;")).unwrap();
        let v = merge_gate_check(root, &[save.into()]);
        assert_eq!(v.len(), 1, "{v:?}");
        assert!(v[0].contains("added gems"), "{v:?}");
        assert!(merge_gate_check(root, &["Assets/_Project/Scripts/Other.cs".into()]).is_empty(), "untouched → not checked");
        // snapshot v2 without a migration → blocked; with one → passes
        let mut s2 = static_schema(root, "SaveData").unwrap();
        s2.version = 2;
        for (p, c) in snapshot_files(&s2) {
            std::fs::write(root.join(p), c).unwrap();
        }
        let v = merge_gate_check(root, &[save.into()]);
        assert!(v.iter().any(|x| x.contains("no ISaveMigration upgrades v1 → v2")), "{v:?}");
        std::fs::write(root.join("Assets/_Project/Scripts/Save/M.cs"), migration_stub(Some("Game"), 1, 2, &SchemaDiff::default(), "d")).unwrap();
        assert!(merge_gate_check(root, &[save.into()]).is_empty());
        std::fs::remove_file(root.join(fixture_rel(1))).unwrap();
        assert!(merge_gate_check(root, &[save.into()]).iter().any(|x| x.contains("save_v1.json is missing")));
    }

    #[test]
    fn bundled_starter_save_system_is_scaffoldable() {
        let kit = studio_templates::starter_kit("core").unwrap();
        let sources: Vec<(String, String)> = kit
            .files()
            .into_iter()
            .filter(|(p, _)| p.ends_with(".cs"))
            .map(|(p, c)| (format!("{}/{p}", kit.install_dir()), String::from_utf8_lossy(c).into_owned()))
            .collect();
        let s = static_schema_from_sources(&sources, DEFAULT_TYPE).unwrap();
        assert_eq!(s.type_name, "Game.Starter.SaveData");
        assert_eq!(s.version, 1);
        assert_eq!(
            names(&s),
            [
                "version:int",
                "savedAtUtc:string",
                "playTimeSeconds:float",
                "scene:string",
                "checkpoint:vector3",
                "level:int",
                "currency:int",
                "unlocked:list<string>",
                "inventory:list<object Game.Starter.SaveItemStack>",
                "inventory[].id:string",
                "inventory[].count:int",
            ]
        );
        let (reg_path, reg) = find_registry(&sources).expect("SaveMigrations.cs has the registry marker");
        assert!(reg_path.ends_with("Save/SaveMigrations.cs"));
        // a real step on the bundled files: add a field, scaffold, check the edits apply
        let save_path = s.file.clone().unwrap();
        let save_src = sources.iter().find(|(p, _)| *p == save_path).unwrap().1.replace("public int currency;", "public int currency;\n        public int gems;");
        let new = static_schema_from_sources(&[(save_path.clone(), save_src.clone())], DEFAULT_TYPE).unwrap();
        let none = |_: &str| false;
        let plan = scaffold(&ScaffoldInput {
            old: &s,
            new: &new,
            save_type_file: Some((save_path.clone(), save_src)),
            registry: Some((reg_path.clone(), reg)),
            assembly: Some(kit.assembly.into()),
            exists: &none,
            date: "2026-12-11".into(),
            test_templates: studio_templates::save_test_templates(),
        })
        .unwrap();
        let get = |p: &str| plan.writes.iter().find(|w| w.path == p).map(|w| w.contents.clone()).unwrap();
        assert!(get(&save_path).contains("const int CurrentVersion = 2;"));
        assert!(get(&reg_path).contains("new SaveMigration_V1_To_V2(),"));
        assert!(get(&format!("{TESTS_DIR}/Game.Tests.Saves.asmdef")).contains("\"Game.Starter.Core\""));
        assert!(plan.writes.iter().any(|w| w.path == format!("{TESTS_DIR}/SaveMigrationTests.cs")));
        assert!(plan.writes.iter().any(|w| w.path == format!("{TESTS_DIR}/SaveFuzzTests.cs")));
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        for w in plan.writes.iter().filter(|w| w.path.ends_with(".cs")) {
            assert!(!parser.parse(&w.contents, None).unwrap().root_node().has_error(), "{}", w.path);
        }
    }

    #[test]
    fn assembly_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Assets/_Project/Scripts/Starter/Core/Save")).unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/Starter/Core/Game.Starter.Core.asmdef"), "{\n  \"name\": \"Game.Starter.Core\"\n}").unwrap();
        assert_eq!(assembly_for(root, "Assets/_Project/Scripts/Starter/Core/Save/SaveData.cs"), "Game.Starter.Core");
        assert_eq!(assembly_for(root, "Assets/_Project/Scripts/Other/X.cs"), "Assembly-CSharp");
    }
}
