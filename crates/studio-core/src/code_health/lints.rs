//! Unity performance / allocation / style lints on C# source (tree-sitter-c-sharp).
//!
//! "Hot" methods are `Update`, `FixedUpdate` and `LateUpdate` of Unity objects, plus private
//! helpers of the same class that are *only* called from them (one level deep). Allocation rules
//! only fire in hot methods; `send-message`, `tag-compare`, `empty-callback` and `public-field`
//! apply everywhere.

use super::Finding;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use tree_sitter::{Node, Parser};

/// A C# file with its project-relative (`/`-separated) path.
#[derive(Debug, Clone)]
pub struct CsFile {
    pub path: String,
    pub src: String,
}

/// Folders never scanned (generated, caches, harness).
pub fn skip_dir(name: &str) -> bool {
    matches!(name, "Library" | "Temp" | "Logs" | "obj" | "Build" | "Builds" | "worktrees" | "_Staging" | ".git" | ".gamedev-studio" | "PackageCache" | "UserSettings" | "node_modules")
}

/// Every `.cs` under `Assets/` and embedded packages (`Packages/<name>/`), sorted by path.
pub fn collect_cs(root: &Path) -> Vec<CsFile> {
    let mut out = vec![];
    for top in ["Assets", "Packages"] {
        let dir = root.join(top);
        if !dir.is_dir() {
            continue;
        }
        let walker = walkdir::WalkDir::new(&dir).into_iter().filter_entry(|e| !(e.file_type().is_dir() && e.file_name().to_str().is_some_and(skip_dir)));
        for e in walker.flatten() {
            if !e.file_type().is_file() || e.path().extension().and_then(|x| x.to_str()) != Some("cs") {
                continue;
            }
            // 2 MB cap: generated files are not worth linting
            if e.metadata().map(|m| m.len() > 2_000_000).unwrap_or(true) {
                continue;
            }
            if let Ok(src) = std::fs::read_to_string(e.path()) {
                out.push(CsFile { path: rel(root, e.path()), src });
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

pub fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

pub fn parser() -> Parser {
    let mut p = Parser::new();
    p.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).expect("C# grammar");
    p
}

pub(crate) fn text<'a>(n: Node<'_>, src: &'a str) -> &'a str {
    &src[n.byte_range()]
}

pub(crate) fn line(n: Node<'_>) -> usize {
    n.start_position().row + 1
}

pub(crate) fn children<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

/// Depth-first over named descendants (including `n`).
pub(crate) fn descendants<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut out = vec![];
    let mut stack = vec![n];
    while let Some(x) = stack.pop() {
        out.push(x);
        let mut c = x.walk();
        let kids: Vec<_> = x.named_children(&mut c).collect();
        stack.extend(kids.into_iter().rev());
    }
    out
}

/// Simple (unqualified, non-generic) name of a type node: `System.Collections.Generic.List<int>` → `List`.
pub(crate) fn simple_type_name(n: Node<'_>, src: &str) -> String {
    match n.kind() {
        "identifier" | "predefined_type" => text(n, src).to_owned(),
        "generic_name" => children(n).into_iter().find(|c| c.kind() == "identifier").map(|c| text(c, src).to_owned()).unwrap_or_default(),
        "qualified_name" => n.child_by_field_name("name").map(|c| simple_type_name(c, src)).unwrap_or_default(),
        "nullable_type" => n.child_by_field_name("type").map(|c| simple_type_name(c, src)).unwrap_or_default(),
        "array_type" => format!("{}[]", n.child_by_field_name("type").map(|c| simple_type_name(c, src)).unwrap_or_default()),
        _ => {
            let t = text(n, src);
            let t = t.split('<').next().unwrap_or(t);
            t.rsplit('.').next().unwrap_or(t).trim().to_owned()
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ClassInfo {
    pub namespace: String,
    pub bases: Vec<String>,
    pub file: String,
    pub line: usize,
}

/// Project-wide facts the lints need: class hierarchy (to know what is a Unity object) and the
/// project's own struct types (value types: `new MyStruct()` does not allocate).
#[derive(Debug, Clone, Default)]
pub struct ProjectModel {
    pub classes: BTreeMap<String, ClassInfo>,
    pub structs: HashSet<String>,
    pub interfaces: HashSet<String>,
}

const UNITY_BASES: &[&str] = &["MonoBehaviour", "ScriptableObject", "NetworkBehaviour", "StateMachineBehaviour", "UIBehaviour", "Behaviour"];

impl ProjectModel {
    pub fn build(files: &[CsFile]) -> Self {
        let mut m = Self::default();
        let mut p = parser();
        for f in files {
            let Some(tree) = p.parse(&f.src, None) else { continue };
            collect_types(tree.root_node(), &f.src, &f.path, "", &mut m);
        }
        m
    }

    pub fn class_count(&self) -> usize {
        self.classes.len()
    }

    /// Does `class` derive (through project classes) from a Unity object type, or from an
    /// external base class we cannot see (e.g. a package's MonoBehaviour subclass)?
    pub fn is_unity_object(&self, class: &str) -> bool {
        let mut cur = class.to_owned();
        for _ in 0..12 {
            let Some(info) = self.classes.get(&cur) else { return false };
            let base = info.bases.iter().find(|b| !self.interfaces.contains(*b) && !looks_like_interface(b));
            match base {
                Some(b) if UNITY_BASES.contains(&b.as_str()) => return true,
                Some(b) if self.classes.contains_key(b) => cur = b.clone(),
                // external base class (package / Unity type we do not list): assume Unity-ish only
                // when it ends in a typical suffix
                Some(b) => return b.ends_with("Behaviour") || b.ends_with("Behavior") || b.ends_with("Object") || b == "Editor" || b == "EditorWindow",
                None => return false,
            }
        }
        false
    }
}

fn looks_like_interface(name: &str) -> bool {
    let mut c = name.chars();
    c.next() == Some('I') && c.next().is_some_and(|x| x.is_ascii_uppercase())
}

fn collect_types(n: Node<'_>, src: &str, file: &str, ns: &str, m: &mut ProjectModel) {
    let mut ns = ns.to_owned();
    match n.kind() {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let nm = text(name, src);
                ns = if ns.is_empty() { nm.to_owned() } else { format!("{ns}.{nm}") };
            }
        }
        "class_declaration" | "record_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let bases = children(n)
                    .into_iter()
                    .find(|c| c.kind() == "base_list")
                    .map(|b| children(b).into_iter().filter(|t| t.kind() != "argument_list").map(|t| simple_type_name(t, src)).filter(|s| !s.is_empty()).collect())
                    .unwrap_or_default();
                m.classes.entry(text(name, src).to_owned()).or_insert(ClassInfo { namespace: ns.clone(), bases, file: file.to_owned(), line: line(n) });
            }
        }
        "struct_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                m.structs.insert(text(name, src).to_owned());
            }
        }
        "interface_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                m.interfaces.insert(text(name, src).to_owned());
            }
        }
        _ => {}
    }
    for c in children(n) {
        collect_types(c, src, file, &ns, m);
    }
}

const HOT_ROOTS: &[&str] = &["Update", "FixedUpdate", "LateUpdate"];
const EMPTY_CALLBACKS: &[&str] = &["Update", "FixedUpdate", "LateUpdate", "OnGUI", "Start", "Awake"];
const LOOKUPS: &[&str] = &[
    "FindWithTag",
    "FindGameObjectWithTag",
    "FindGameObjectsWithTag",
    "FindObjectOfType",
    "FindObjectsOfType",
    "FindFirstObjectByType",
    "FindAnyObjectByType",
    "FindObjectsByType",
    "FindObjectsOfTypeAll",
];
const GET_COMPONENT: &[&str] = &["GetComponent", "GetComponents", "GetComponentInChildren", "GetComponentsInChildren", "GetComponentInParent", "GetComponentsInParent"];
const LINQ: &[&str] = &[
    "Where", "Select", "SelectMany", "Any", "All", "First", "FirstOrDefault", "Last", "LastOrDefault", "Single", "SingleOrDefault", "OrderBy", "OrderByDescending", "ThenBy",
    "ThenByDescending", "GroupBy", "ToList", "ToArray", "ToDictionary", "ToHashSet", "Sum", "Average", "Min", "Max", "Aggregate", "Distinct", "Skip", "Take", "SkipWhile",
    "TakeWhile", "Concat", "Zip", "Count", "ElementAt", "Cast", "OfType", "Except", "Intersect", "Union", "DefaultIfEmpty",
];
/// Types `new` does not heap-allocate (structs) — Unity, Mathematics and BCL value types.
const VALUE_TYPES: &[&str] = &[
    "Vector2", "Vector3", "Vector4", "Vector2Int", "Vector3Int", "Quaternion", "Color", "Color32", "Rect", "RectInt", "Bounds", "BoundsInt", "Ray", "Ray2D", "Plane", "Matrix4x4",
    "RaycastHit", "RaycastHit2D", "ContactPoint", "ContactPoint2D", "LayerMask", "KeyValuePair", "Keyframe", "Touch", "Resolution", "Scene", "Pose", "RangeInt", "ContactFilter2D",
    "float2", "float3", "float4", "int2", "int3", "int4", "quaternion", "float3x3", "float4x4", "half", "DateTime", "TimeSpan", "Guid", "Span", "ReadOnlySpan", "ValueTuple",
    "Nullable", "CancellationToken", "JobHandle", "EmitParams", "int", "float", "double", "bool", "byte", "char", "long", "short", "uint", "ulong", "decimal",
];
const ENUMERABLE_CONCRETE: &[&str] = &["Dictionary", "HashSet", "Queue", "Stack", "LinkedList", "SortedDictionary", "SortedList", "SortedSet", "ConcurrentDictionary"];

/// Lint one file. `project` supplies the class hierarchy and the project's struct names.
pub fn lint_source(src: &str, file: &str, project: &ProjectModel) -> Vec<Finding> {
    let mut p = parser();
    let Some(tree) = p.parse(src, None) else { return vec![] };
    let root = tree.root_node();
    let uses_linq = descendants(root).into_iter().any(|n| n.kind() == "using_directive" && text(n, src).contains("System.Linq"));
    let mut out = vec![];
    for n in descendants(root) {
        if n.kind() == "class_declaration" {
            lint_class(n, src, file, project, uses_linq, &mut out);
        }
    }
    // dedupe (nested classes are visited by their own pass only, but be safe)
    let mut seen = HashSet::new();
    out.retain(|f| seen.insert((f.rule.clone(), f.line, f.message.clone())));
    out.sort_by(|a, b| a.line.cmp(&b.line).then(a.rule.cmp(&b.rule)));
    out
}

struct Method<'t> {
    name: String,
    node: Node<'t>,
    body: Option<Node<'t>>,
    public: bool,
    is_static: bool,
}

fn modifiers(n: Node<'_>, src: &str) -> Vec<String> {
    children(n).into_iter().filter(|c| c.kind() == "modifier").map(|c| text(c, src).to_owned()).collect()
}

fn attributes(n: Node<'_>, src: &str) -> Vec<String> {
    children(n)
        .into_iter()
        .filter(|c| c.kind() == "attribute_list")
        .flat_map(children)
        .filter(|a| a.kind() == "attribute")
        .filter_map(|a| a.child_by_field_name("name").map(|nm| simple_type_name(nm, src)))
        .collect()
}

fn lint_class(class: Node<'_>, src: &str, file: &str, project: &ProjectModel, uses_linq: bool, out: &mut Vec<Finding>) {
    let Some(name) = class.child_by_field_name("name").map(|n| text(n, src).to_owned()) else { return };
    let Some(body) = class.child_by_field_name("body") else { return };
    let unity = project.is_unity_object(&name);
    let members = children(body);

    // fields and instance member names (for closure-capture detection and foreach typing)
    let mut field_types: HashMap<String, String> = HashMap::new();
    let mut instance_members: HashSet<String> = HashSet::new();
    let mut methods: Vec<Method> = vec![];
    for m in &members {
        match m.kind() {
            "field_declaration" => {
                let mods = modifiers(*m, src);
                let is_static = mods.iter().any(|x| x == "static" || x == "const");
                if let Some(decl) = children(*m).into_iter().find(|c| c.kind() == "variable_declaration") {
                    let ty = decl.child_by_field_name("type").map(|t| text(t, src).to_owned()).unwrap_or_default();
                    for v in children(decl).into_iter().filter(|c| c.kind() == "variable_declarator") {
                        if let Some(vn) = v.child_by_field_name("name").map(|x| text(x, src).to_owned()) {
                            field_types.insert(vn.clone(), ty.clone());
                            if !is_static {
                                instance_members.insert(vn.clone());
                            }
                            // public-field (style)
                            if unity && mods.iter().any(|x| x == "public") && !mods.iter().any(|x| x == "static" || x == "const" || x == "readonly") {
                                let attrs = attributes(*m, src);
                                if !attrs.iter().any(|a| a == "NonSerialized" || a == "HideInInspector") {
                                    out.push(Finding::new(
                                        "public-field",
                                        file,
                                        line(*m),
                                        &format!("{name}.{vn}"),
                                        format!("public field `{vn}` on {name}"),
                                        "Make it `[SerializeField] private` and expose a read-only property if other scripts need it.",
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            "property_declaration" => {
                if !modifiers(*m, src).iter().any(|x| x == "static") {
                    if let Some(pn) = m.child_by_field_name("name") {
                        instance_members.insert(text(pn, src).to_owned());
                        if let Some(t) = m.child_by_field_name("type") {
                            field_types.insert(text(pn, src).to_owned(), text(t, src).to_owned());
                        }
                    }
                }
            }
            "method_declaration" => {
                let mods = modifiers(*m, src);
                let mname = m.child_by_field_name("name").map(|x| text(x, src).to_owned()).unwrap_or_default();
                let is_static = mods.iter().any(|x| x == "static");
                if !is_static {
                    instance_members.insert(mname.clone());
                }
                methods.push(Method {
                    name: mname,
                    node: *m,
                    body: m.child_by_field_name("body"),
                    public: mods.iter().any(|x| x == "public" || x == "protected" || x == "internal"),
                    is_static,
                });
            }
            _ => {}
        }
    }

    // empty Unity callbacks
    if unity {
        for m in &methods {
            if EMPTY_CALLBACKS.contains(&m.name.as_str()) && m.body.is_some_and(|b| b.kind() == "block" && children(b).iter().all(|c| c.kind() == "comment")) {
                out.push(Finding::new(
                    "empty-callback",
                    file,
                    line(m.node),
                    &format!("{name}.{}", m.name),
                    format!("empty {}() on {name}", m.name),
                    "Delete it — Unity calls every declared message method, even empty ones.",
                ));
            }
        }
    }

    // hot set: roots + private helpers only called from roots (one level)
    let mut callers: HashMap<String, BTreeSet<String>> = HashMap::new();
    for m in &methods {
        if let Some(b) = m.body {
            for callee in called_names(b, src) {
                if callee != m.name {
                    callers.entry(callee).or_default().insert(m.name.clone());
                }
            }
        }
    }
    let roots: HashSet<&str> = if unity { methods.iter().filter(|m| HOT_ROOTS.contains(&m.name.as_str()) && !m.is_static).map(|m| m.name.as_str()).collect() } else { HashSet::new() };
    let mut hot: Vec<(&Method, Option<&str>)> = methods.iter().filter(|m| roots.contains(m.name.as_str())).map(|m| (m, None)).collect();
    for m in &methods {
        if roots.contains(m.name.as_str()) || m.public {
            continue;
        }
        if let Some(cs) = callers.get(&m.name) {
            if !cs.is_empty() && cs.iter().all(|c| roots.contains(c.as_str())) {
                hot.push((m, cs.iter().next().map(|s| s.as_str()).and_then(|s| roots.get(s).copied())));
            }
        }
    }

    for m in &methods {
        let Some(b) = m.body else { continue };
        // everywhere: SendMessage, tag ==
        for n in descendants(b) {
            match n.kind() {
                "invocation_expression" => {
                    let (callee, _) = callee(n, src);
                    if matches!(callee.as_str(), "SendMessage" | "SendMessageUpwards" | "BroadcastMessage") {
                        out.push(Finding::new(
                            "send-message",
                            file,
                            line(n),
                            &format!("{name}.{}", m.name),
                            format!("{callee}(…) in {name}.{}", m.name),
                            "Call the method through a typed reference, an interface (GetComponent<IFoo>()) or a C# event / UnityEvent.",
                        ));
                    }
                    if callee == "Equals" && receiver_is_tag(n, src) {
                        out.push(tag_finding(file, n, &name, &m.name));
                    }
                }
                "binary_expression" => {
                    let op = n.child_by_field_name("operator").map(|o| text(o, src)).unwrap_or_default();
                    if (op == "==" || op == "!=") && is_tag_compare(n, src) {
                        out.push(tag_finding(file, n, &name, &m.name));
                    }
                }
                _ => {}
            }
        }
    }

    for (m, via) in hot {
        let Some(b) = m.body else { continue };
        let sym = format!("{name}.{}", m.name);
        let where_ = match via {
            Some(root) => format!("{} (called only from {root})", m.name),
            None => m.name.clone(),
        };
        let conditional = attributes(m.node, src).iter().any(|a| a == "Conditional");
        let mut locals: HashMap<String, String> = HashMap::new();
        if let Some(params) = m.node.child_by_field_name("parameters") {
            for p in children(params).into_iter().filter(|p| p.kind() == "parameter") {
                if let (Some(pn), t) = (p.child_by_field_name("name"), p.child_by_field_name("type")) {
                    locals.insert(text(pn, src).to_owned(), t.map(|t| text(t, src).to_owned()).unwrap_or_default());
                }
            }
        }
        for n in descendants(b) {
            if n.kind() == "variable_declaration" {
                let ty = n.child_by_field_name("type").map(|t| text(t, src).to_owned()).unwrap_or_default();
                for v in children(n).into_iter().filter(|c| c.kind() == "variable_declarator") {
                    if let Some(vn) = v.child_by_field_name("name") {
                        locals.insert(text(vn, src).to_owned(), ty.clone());
                    }
                }
            }
            if n.kind() == "foreach_statement" {
                if let Some(l) = n.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
                    locals.insert(text(l, src).to_owned(), n.child_by_field_name("type").map(|t| text(t, src).to_owned()).unwrap_or_default());
                }
            }
        }
        let ctx = HotCtx { src, file, sym: &sym, where_: &where_, project, uses_linq, conditional, locals: &locals, fields: &field_types, members: &instance_members };
        walk_hot(b, &ctx, out);
    }
}

fn tag_finding(file: &str, n: Node<'_>, class: &str, method: &str) -> Finding {
    Finding::new("tag-compare", file, line(n), &format!("{class}.{method}"), format!("tag string comparison in {class}.{method}"), "Use `CompareTag(\"Enemy\")` — reading `.tag` allocates a new string every time.")
}

fn is_tag_access(n: Node<'_>, src: &str) -> bool {
    match n.kind() {
        "member_access_expression" => n.child_by_field_name("name").is_some_and(|x| text(x, src) == "tag"),
        "identifier" => text(n, src) == "tag",
        _ => false,
    }
}

fn is_string_literal(n: Node<'_>) -> bool {
    matches!(n.kind(), "string_literal" | "verbatim_string_literal" | "raw_string_literal" | "interpolated_string_expression")
}

fn is_tag_compare(n: Node<'_>, src: &str) -> bool {
    let (Some(l), Some(r)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) else { return false };
    (is_tag_access(l, src) && is_string_literal(r)) || (is_tag_access(r, src) && is_string_literal(l))
}

fn receiver_is_tag(inv: Node<'_>, src: &str) -> bool {
    inv.child_by_field_name("function")
        .filter(|f| f.kind() == "member_access_expression")
        .and_then(|f| f.child_by_field_name("expression"))
        .is_some_and(|e| is_tag_access(e, src))
}

/// `(method name, receiver text)` of an invocation (`a.b.GetComponent<T>()` → (`GetComponent`, `a.b`)).
fn callee(inv: Node<'_>, src: &str) -> (String, String) {
    let Some(f) = inv.child_by_field_name("function") else { return (String::new(), String::new()) };
    match f.kind() {
        "identifier" => (text(f, src).to_owned(), String::new()),
        "generic_name" => (simple_type_name(f, src), String::new()),
        "member_access_expression" => {
            let name = f.child_by_field_name("name").map(|x| simple_type_name(x, src)).unwrap_or_default();
            let recv = f.child_by_field_name("expression").map(|x| text(x, src).to_owned()).unwrap_or_default();
            (name, recv)
        }
        "conditional_access_expression" => {
            let name = descendants(f).into_iter().find(|d| d.kind() == "member_binding_expression").and_then(|mb| mb.child_by_field_name("name")).map(|x| simple_type_name(x, src)).unwrap_or_default();
            let recv = f.child_by_field_name("condition").map(|x| text(x, src).to_owned()).unwrap_or_default();
            (name, recv)
        }
        _ => (String::new(), String::new()),
    }
}

/// Names of same-class methods invoked in `body` (`Foo()` / `this.Foo()`).
fn called_names(body: Node<'_>, src: &str) -> Vec<String> {
    descendants(body)
        .into_iter()
        .filter(|n| n.kind() == "invocation_expression")
        .filter_map(|n| {
            let (name, recv) = callee(n, src);
            (recv.is_empty() || recv == "this").then_some(name)
        })
        .filter(|s| !s.is_empty())
        .collect()
}

struct HotCtx<'a> {
    src: &'a str,
    file: &'a str,
    sym: &'a str,
    where_: &'a str,
    project: &'a ProjectModel,
    uses_linq: bool,
    conditional: bool,
    locals: &'a HashMap<String, String>,
    fields: &'a HashMap<String, String>,
    members: &'a HashSet<String>,
}

impl HotCtx<'_> {
    fn push(&self, out: &mut Vec<Finding>, rule: &str, n: Node<'_>, what: String, hint: &str) {
        out.push(Finding::new(rule, self.file, line(n), self.sym, format!("{what} in {}", self.where_), hint));
    }
}

/// Inside the arguments of a `Debug.Log*` call (already reported once as hot-debug-log).
fn inside_debug_log(n: Node<'_>, src: &str) -> bool {
    let mut cur = n.parent();
    while let Some(p) = cur {
        if p.kind() == "invocation_expression" {
            let (name, recv) = callee(p, src);
            if name.starts_with("Log") && (recv == "Debug" || recv.ends_with(".Debug")) {
                return true;
            }
        }
        if matches!(p.kind(), "method_declaration" | "lambda_expression") {
            return false;
        }
        cur = p.parent();
    }
    false
}

fn walk_hot(n: Node<'_>, cx: &HotCtx<'_>, out: &mut Vec<Finding>) {
    let src = cx.src;
    match n.kind() {
        "lambda_expression" | "anonymous_method_expression" => {
            if captures(n, cx) {
                cx.push(out, "hot-closure", n, "capturing lambda".into(), "Hoist the delegate into a cached field (created once in Awake) or pass state explicitly; `static` lambdas don't allocate.");
            }
            return; // the body runs later, not every frame
        }
        "local_function_statement" => return,
        "invocation_expression" => {
            let (name, recv) = callee(n, src);
            let recv_simple = recv.rsplit('.').next().unwrap_or(&recv);
            if LOOKUPS.contains(&name.as_str()) || (name == "Find" && recv_simple == "GameObject") {
                cx.push(out, "hot-lookup", n, format!("{}{name}(…)", if recv.is_empty() { String::new() } else { format!("{recv}.") }), "Look the object up once in Awake/Start (or inject it with [SerializeField]) and cache the reference.");
            } else if name == "Find" && !recv.is_empty() && (recv_simple == "transform" || recv_simple.ends_with("Transform")) {
                cx.push(out, "hot-get-component", n, format!("{recv}.Find(…)"), "Cache the child Transform in Awake/Start.");
            } else if GET_COMPONENT.contains(&name.as_str()) {
                cx.push(out, "hot-get-component", n, format!("{name}<…>()"), "Cache the component in Awake/Start (TryGetComponent if it may be missing).");
            } else if name.starts_with("Log") && (recv == "Debug" || recv.ends_with(".Debug")) {
                if !cx.conditional && !has_preproc_ancestor(n) {
                    cx.push(out, "hot-debug-log", n, format!("Debug.{name}"), "Wrap it in `#if UNITY_EDITOR || DEVELOPMENT_BUILD` or a [Conditional(\"DEVELOPMENT_BUILD\")] helper.");
                }
            } else if matches!(name.as_str(), "Format" | "Concat" | "Join") && matches!(recv.as_str(), "string" | "String" | "System.String") {
                if !inside_debug_log(n, src) {
                    cx.push(out, "hot-string", n, format!("string.{name}(…)"), "Build the text only when it changes (cache it, or use a StringBuilder field / TMP SetText with format args); string.Format also boxes value-type arguments.");
                }
            } else if cx.uses_linq && LINQ.contains(&name.as_str()) && !recv.is_empty() && recv != "this" && recv != "base" {
                cx.push(out, "hot-linq", n, format!(".{name}(…) (LINQ)"), "Use a plain for loop over a cached List/array.");
            }
        }
        "query_expression" => {
            cx.push(out, "hot-linq", n, "LINQ query expression".into(), "Use a plain for loop over a cached List/array.");
            return;
        }
        "member_access_expression" => {
            let recv = n.child_by_field_name("expression").map(|e| text(e, src)).unwrap_or_default();
            if n.child_by_field_name("name").is_some_and(|x| text(x, src) == "main") && (recv == "Camera" || recv == "UnityEngine.Camera") {
                cx.push(out, "hot-camera-main", n, "Camera.main".into(), "Cache the camera in Awake/Start (Camera.main is cached by Unity since 2020.2, but it is still a lookup per call).");
            }
        }
        "object_creation_expression" => {
            if !has_preproc_ancestor_kind(n, &["throw_statement", "throw_expression"]) {
                let ty = n.child_by_field_name("type").map(|t| simple_type_name(t, src)).unwrap_or_default();
                if !ty.is_empty() && !VALUE_TYPES.contains(&ty.as_str()) && !cx.project.structs.contains(&ty) {
                    cx.push(out, "hot-alloc", n, format!("new {ty}(…)"), "Allocate once (field initialised in Awake) and reuse it — Clear() collections instead of re-creating them.");
                }
            }
        }
        "array_creation_expression" | "implicit_array_creation_expression" => {
            if !has_preproc_ancestor_kind(n, &["throw_statement", "throw_expression"]) {
                cx.push(out, "hot-alloc", n, "new array".into(), "Allocate the array once and reuse it (or use the NonAlloc / List overloads of the API).");
            }
        }
        "binary_expression" => {
            let op = n.child_by_field_name("operator").map(|o| text(o, src)).unwrap_or_default();
            if op == "+" && is_string_concat(n) {
                let parent_is_concat = n.parent().is_some_and(|p| p.kind() == "binary_expression" && p.child_by_field_name("operator").is_some_and(|o| text(o, src) == "+") && is_string_concat(p));
                if !parent_is_concat && !inside_debug_log(n, src) {
                    cx.push(out, "hot-string", n, "string concatenation".into(), "Rebuild the string only when the value changes (cache it), or use TMP_Text.SetText(format, value) which does not allocate.");
                }
            }
        }
        "assignment_expression" => {
            let op = n.child_by_field_name("operator").map(|o| text(o, src)).unwrap_or_default();
            if op == "+=" && n.child_by_field_name("right").is_some_and(is_string_literal) {
                cx.push(out, "hot-string", n, "string += concatenation".into(), "Use a StringBuilder field (Clear() each time) or rebuild only on change.");
            }
        }
        "interpolated_string_expression" => {
            let parent_concat = n.parent().is_some_and(|p| p.kind() == "binary_expression");
            if !parent_concat && !inside_debug_log(n, src) && !has_preproc_ancestor_kind(n, &["throw_statement", "throw_expression"]) {
                cx.push(out, "hot-string", n, "string interpolation".into(), "Rebuild the string only when the value changes (cache it), or use TMP_Text.SetText(format, value).");
            }
            return;
        }
        "foreach_statement" => {
            if let Some(r) = n.child_by_field_name("right") {
                let name = match r.kind() {
                    "identifier" => Some(text(r, src).to_owned()),
                    "member_access_expression" if r.child_by_field_name("expression").is_some_and(|e| text(e, src) == "this") => r.child_by_field_name("name").map(|x| text(x, src).to_owned()),
                    _ => None,
                };
                if let Some(ty) = name.and_then(|nm| cx.locals.get(&nm).or_else(|| cx.fields.get(&nm)).cloned()) {
                    let base = ty.split('<').next().unwrap_or(&ty).rsplit('.').next().unwrap_or("").trim().to_owned();
                    if !ty.trim().ends_with("[]") && base != "List" && base != "var" && !base.is_empty() {
                        if looks_like_interface(&base) {
                            let mut f = Finding::new("hot-foreach", cx.file, line(n), cx.sym, format!("foreach over interface-typed `{ty}` in {}", cx.where_), "Iterate a concrete List<T>/array with for (interface enumerators are boxed on every runtime).");
                            f.severity = super::Severity::Medium;
                            out.push(f);
                        } else if ENUMERABLE_CONCRETE.contains(&base.as_str()) {
                            cx.push(out, "hot-foreach", n, format!("foreach over {base}"), "Only allocates on the legacy Mono runtime (struct enumerators are fine on IL2CPP / modern Mono); for hot loops prefer a List/array with for.");
                        }
                    }
                }
            }
        }
        _ => {}
    }
    for c in children(n) {
        walk_hot(c, cx, out);
    }
}

fn has_preproc_ancestor(n: Node<'_>) -> bool {
    has_preproc_ancestor_kind(n, &["preproc_if", "preproc_elif", "preproc_else"])
}

fn has_preproc_ancestor_kind(n: Node<'_>, kinds: &[&str]) -> bool {
    let mut cur = n.parent();
    while let Some(p) = cur {
        if kinds.contains(&p.kind()) {
            return true;
        }
        cur = p.parent();
    }
    false
}

fn is_string_concat(n: Node<'_>) -> bool {
    let side = |k: Option<Node<'_>>| k.is_some_and(|x| is_string_literal(x) || (x.kind() == "binary_expression" && is_string_concat(x)));
    side(n.child_by_field_name("left")) || side(n.child_by_field_name("right"))
}

/// Does a lambda reference locals/parameters of the enclosing method or instance members (`this`)?
fn captures(lambda: Node<'_>, cx: &HotCtx<'_>) -> bool {
    let src = cx.src;
    if children(lambda).iter().any(|c| c.kind() == "modifier" && text(*c, src) == "static") {
        return false;
    }
    let mut own: HashSet<String> = HashSet::new();
    if let Some(p) = lambda.child_by_field_name("parameters") {
        for d in descendants(p) {
            if d.kind() == "identifier" {
                own.insert(text(d, src).to_owned());
            }
        }
    }
    for c in children(lambda) {
        if (c.kind() == "implicit_parameter" || c.kind() == "identifier") && lambda.child_by_field_name("body").is_none_or(|b| b.id() != c.id()) {
            own.insert(text(c, src).to_owned());
        }
    }
    let Some(body) = lambda.child_by_field_name("body") else { return false };
    for d in descendants(body) {
        match d.kind() {
            "this" => return true,
            "identifier" => {
                // `x.Foo`: only the leftmost identifier can be a capture
                if let Some(p) = d.parent() {
                    if p.kind() == "member_access_expression" && p.child_by_field_name("name").is_some_and(|nm| nm.id() == d.id()) {
                        continue;
                    }
                }
                let id = text(d, src);
                if own.contains(id) {
                    continue;
                }
                if cx.locals.contains_key(id) || cx.members.contains(id) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lint(src: &str) -> Vec<Finding> {
        let files = vec![CsFile { path: "Assets/_Project/Scripts/T.cs".into(), src: src.into() }];
        let project = ProjectModel::build(&files);
        lint_source(src, "Assets/_Project/Scripts/T.cs", &project)
    }

    fn rules(f: &[Finding]) -> Vec<&str> {
        f.iter().map(|x| x.rule.as_str()).collect()
    }

    const HOT: &str = r#"
using System.Collections.Generic;
using System.Linq;
using UnityEngine;

public struct Hit { public float d; }

public class Player : MonoBehaviour
{
    public float speed = 3f;
    [System.NonSerialized] public int frame;
    [SerializeField] private List<int> items = new List<int>();
    private Dictionary<int, string> names = new Dictionary<int, string>();
    private IEnumerable<int> seq;
    Rigidbody body;

    void Update()
    {
        var rb = GetComponent<Rigidbody>();
        var enemy = GameObject.Find("Enemy");
        var all = FindObjectsByType<Player>(FindObjectsSortMode.None);
        var cam = Camera.main;
        var list = new List<int>();
        var arr = new int[8];
        var v = new Vector3(1, 2, 3);
        var h = new Hit();
        string label = "HP: " + speed;
        string label2 = $"HP {speed}";
        string label3 = string.Format("{0}", speed);
        var big = items.Where(i => i > 2).ToList();
        System.Action a = () => speed += 1;
        System.Func<int, int> pure = x => x * 2;
        foreach (var kv in names) { }
        foreach (var s in seq) { }
        foreach (var i in items) { }
        Debug.Log("frame " + frame);
#if UNITY_EDITOR
        Debug.Log("editor only");
#endif
        if (gameObject.tag == "Enemy") { }
        Tick();
        throw new System.InvalidOperationException("never in hot path rule");
    }

    void Tick() { var tmp = new List<string>(); }
    public void PublicTick() { var tmp = new List<string>(); }
    void Start() { }
    void Awake() { SendMessage("Hello"); }
    void FixedUpdate() { transform.Find("Child"); }
}

class NotUnity { void Update() { var x = new List<int>(); } public int open; }
"#;

    #[test]
    fn hot_path_rules() {
        let f = lint(HOT);
        let r = rules(&f);
        let count = |rule: &str| r.iter().filter(|x| **x == rule).count();
        assert_eq!(count("hot-lookup"), 2, "{f:#?}");
        // GetComponent + transform.Find in FixedUpdate
        assert_eq!(count("hot-get-component"), 2, "{f:#?}");
        // new List (Update) + new int[] + new List in Tick (private helper called only from Update)
        assert_eq!(count("hot-alloc"), 3, "{f:#?}");
        assert!(f.iter().any(|x| x.rule == "hot-alloc" && x.message.contains("called only from Update")));
        assert!(!f.iter().any(|x| x.message.contains("Vector3") || x.message.contains("new Hit")), "structs never allocate");
        assert!(!f.iter().any(|x| x.message.contains("InvalidOperationException")), "throw paths are not hot");
        assert!(!f.iter().any(|x| x.symbol == "Player.PublicTick"), "public helpers may be called from elsewhere");
        // concat, interpolation, Format (the Debug.Log argument is not double-counted)
        assert_eq!(count("hot-string"), 3, "{f:#?}");
        assert_eq!(count("hot-linq"), 2, "Where + ToList: {f:#?}");
        // `() => speed += 1` captures `this`; `i => i > 2` and `x => x * 2` are pure
        assert_eq!(count("hot-closure"), 1, "{f:#?}");
        assert_eq!(count("hot-camera-main"), 1, "{f:#?}");
        assert_eq!(count("hot-foreach"), 2, "Dictionary (low) + IEnumerable (medium), not List: {f:#?}");
        assert!(f.iter().any(|x| x.rule == "hot-foreach" && x.severity == crate::code_health::Severity::Medium));
        assert_eq!(count("hot-debug-log"), 1, "the #if UNITY_EDITOR one is guarded: {f:#?}");
        assert_eq!(count("tag-compare"), 1);
        assert_eq!(count("send-message"), 1);
        assert_eq!(count("empty-callback"), 1, "Start() is empty");
        assert_eq!(count("public-field"), 1, "speed only (NonSerialized frame is skipped, NotUnity is not a Unity object): {f:#?}");
        assert!(!f.iter().any(|x| x.symbol.starts_with("NotUnity")), "plain classes have no Unity hot path");
    }

    #[test]
    fn camera_main_and_nested_classes() {
        let src = r#"
using UnityEngine;
public class Base : MonoBehaviour { }
public class Derived : Base {
    void LateUpdate() { var c = GetComponentInChildren<Camera>(); var t = FindFirstObjectByType<Light>(); }
    void OnGUI() { }
}
"#;
        let f = lint(src);
        assert_eq!(f.len(), 3, "{f:#?}");
        assert!(f.iter().any(|x| x.rule == "hot-get-component" && x.symbol == "Derived.LateUpdate"), "Derived inherits MonoBehaviour through Base");
        assert!(f.iter().any(|x| x.rule == "hot-lookup"));
        assert!(f.iter().any(|x| x.rule == "empty-callback" && x.message.contains("OnGUI")));
    }

    #[test]
    fn project_model_hierarchy() {
        let files = vec![
            CsFile { path: "A.cs".into(), src: "class A : MonoBehaviour, IFoo {} class B : A {} class C : Something {} class D : NetworkBehaviour {} interface IFoo {} struct S {}".into() },
        ];
        let m = ProjectModel::build(&files);
        assert!(m.is_unity_object("A") && m.is_unity_object("B") && m.is_unity_object("D"));
        assert!(!m.is_unity_object("C") && !m.is_unity_object("Missing"));
        assert!(m.structs.contains("S") && m.interfaces.contains("IFoo"));
    }
}
