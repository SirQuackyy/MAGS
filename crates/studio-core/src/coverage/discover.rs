//! Static test discovery and linking (tree-sitter-c-sharp): test assemblies (`.asmdef` with
//! `UNITY_INCLUDE_TESTS` / `TestAssemblies` / nunit), NUnit tests (`[Test]`, `[UnityTest]`,
//! `[TestCase]`, `[TestCaseSource]`), production types with their public methods and a
//! cyclomatic-style complexity, and which test classes reference which types and members.

use crate::code_health::arch::{assembly_of, read_asmdefs};
use crate::code_health::lints::{children, descendants, line, parser, text, CsFile};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use tree_sitter::Node;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TestKind {
    EditMode,
    PlayMode,
    Unknown,
}

impl TestKind {
    pub fn label(self) -> &'static str {
        match self {
            TestKind::EditMode => "EditMode",
            TestKind::PlayMode => "PlayMode",
            TestKind::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestCase {
    /// `Class.Method`
    pub id: String,
    pub class: String,
    pub method: String,
    pub file: String,
    pub line: usize,
    pub kind: TestKind,
    /// `[UnityTest]` coroutine test.
    pub unity_test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MethodInfo {
    pub name: String,
    pub line: usize,
    pub public: bool,
    pub complexity: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeInfo {
    pub name: String,
    pub namespace: String,
    /// class | struct | interface | enum | record
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub public: bool,
    pub bases: Vec<String>,
    pub methods: Vec<MethodInfo>,
    pub complexity: usize,
}

/// A class that contains tests, with everything it references (fixtures share setup code).
#[derive(Debug, Clone, Default)]
pub struct TestClass {
    pub name: String,
    pub file: String,
    pub tests: Vec<TestCase>,
    /// Capitalized identifiers (candidate type names).
    pub type_refs: HashSet<String>,
    /// Every identifier, including member-access names (candidate method names).
    pub names: HashSet<String>,
}

/// Test assemblies: folder → (assembly name, kind).
#[derive(Debug, Clone, Default)]
pub struct TestAssemblies {
    pub dirs: Vec<(String, String, TestKind)>,
}

impl TestAssemblies {
    pub fn read(root: &Path) -> Self {
        let (defs, _) = read_asmdefs(root);
        let mut dirs = vec![];
        for (dir, j, _) in defs {
            let is_test = j.define_constraints.iter().any(|c| c == "UNITY_INCLUDE_TESTS")
                || j.optional_unity_references.iter().any(|c| c == "TestAssemblies")
                || j.precompiled_references.iter().any(|c| c.eq_ignore_ascii_case("nunit.framework.dll"));
            if is_test {
                let kind = if j.include_platforms.len() == 1 && j.include_platforms[0] == "Editor" { TestKind::EditMode } else { TestKind::PlayMode };
                dirs.push((dir, j.name.clone(), kind));
            }
        }
        dirs.sort();
        Self { dirs }
    }

    /// Test assembly containing `path` (most specific folder).
    pub fn of(&self, path: &str) -> Option<&(String, String, TestKind)> {
        self.dirs.iter().filter(|(d, _, _)| !d.is_empty() && path.starts_with(&format!("{d}/"))).max_by_key(|(d, _, _)| d.len())
    }
}

const TEST_ATTRS: &[&str] = &["Test", "UnityTest", "TestCase", "TestCaseSource", "Theory"];

fn attribute_names(n: Node<'_>, src: &str) -> Vec<String> {
    let mut out = vec![];
    for al in children(n).into_iter().filter(|c| c.kind() == "attribute_list") {
        for a in children(al).into_iter().filter(|c| c.kind() == "attribute") {
            let nm = a.child_by_field_name("name").map(|x| text(x, src)).unwrap_or_else(|| text(a, src));
            let nm = nm.split('(').next().unwrap_or(nm).trim();
            let nm = nm.rsplit('.').next().unwrap_or(nm);
            out.push(nm.strip_suffix("Attribute").unwrap_or(nm).to_owned());
        }
    }
    out
}

fn has_modifier(n: Node<'_>, src: &str, m: &str) -> bool {
    children(n).into_iter().any(|c| c.kind() == "modifier" && text(c, src) == m)
}

/// 1 + decision points (if / loops / switch sections / catch / ?: / && / ||).
pub fn complexity(n: Node<'_>, src: &str) -> usize {
    1 + descendants(n)
        .into_iter()
        .filter(|d| match d.kind() {
            "if_statement" | "while_statement" | "for_statement" | "foreach_statement" | "do_statement" | "switch_section" | "catch_clause" | "conditional_expression" | "switch_expression_arm" => true,
            "binary_expression" => d.child_by_field_name("operator").map(|o| matches!(text(o, src), "&&" | "||")).unwrap_or(false),
            _ => false,
        })
        .count()
}

/// Is this file a test file (in a test assembly, or declaring a test method)?
pub fn is_test_source(src: &str) -> bool {
    src.contains("[Test") || src.contains("[UnityTest") || src.contains(", Test]") || src.contains("NUnit.Framework")
}

/// Production types of one file.
pub fn types_of(file: &CsFile) -> Vec<TypeInfo> {
    let mut p = parser();
    let Some(tree) = p.parse(&file.src, None) else { return vec![] };
    let mut out = vec![];
    fn walk(n: Node<'_>, src: &str, file: &str, ns: &str, parent_public: bool, out: &mut Vec<TypeInfo>) {
        let mut ns = ns.to_owned();
        let mut pub_ctx = parent_public;
        match n.kind() {
            "namespace_declaration" | "file_scoped_namespace_declaration" => {
                if let Some(name) = n.child_by_field_name("name") {
                    let nm = text(name, src);
                    ns = if ns.is_empty() { nm.to_owned() } else { format!("{ns}.{nm}") };
                }
            }
            k @ ("class_declaration" | "struct_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration") => {
                if let Some(name) = n.child_by_field_name("name") {
                    let public = parent_public && has_modifier(n, src, "public");
                    pub_ctx = public;
                    let interface = k == "interface_declaration";
                    let mut methods = vec![];
                    let mut total = 0;
                    if let Some(body) = n.child_by_field_name("body") {
                        for m in children(body).into_iter().filter(|c| c.kind() == "method_declaration") {
                            let Some(mn) = m.child_by_field_name("name") else { continue };
                            let c = complexity(m, src);
                            total += c;
                            methods.push(MethodInfo { name: text(mn, src).to_owned(), line: line(m), public: interface || has_modifier(m, src, "public"), complexity: c });
                        }
                    }
                    let bases = children(n)
                        .into_iter()
                        .filter(|c| c.kind() == "base_list")
                        .flat_map(children)
                        .map(|t| crate::code_health::lints::simple_type_name(t, src))
                        .filter(|s| !s.is_empty())
                        .collect();
                    out.push(TypeInfo {
                        name: text(name, src).to_owned(),
                        namespace: ns.clone(),
                        kind: k.trim_end_matches("_declaration").to_owned(),
                        file: file.to_owned(),
                        line: line(n),
                        public,
                        bases,
                        methods,
                        complexity: total.max(1),
                    });
                }
            }
            _ => {}
        }
        for c in children(n) {
            walk(c, src, file, &ns, pub_ctx, out);
        }
    }
    walk(tree.root_node(), &file.src, &file.path, "", true, &mut out);
    out
}

/// Test classes of one file (empty when it declares no test methods).
pub fn test_classes_of(file: &CsFile, kind: TestKind) -> Vec<TestClass> {
    let mut p = parser();
    let Some(tree) = p.parse(&file.src, None) else { return vec![] };
    let src = file.src.as_str();
    let mut out = vec![];
    for cls in descendants(tree.root_node()).into_iter().filter(|n| n.kind() == "class_declaration") {
        let Some(cn) = cls.child_by_field_name("name") else { continue };
        let class = text(cn, src).to_owned();
        let Some(body) = cls.child_by_field_name("body") else { continue };
        let mut tests = vec![];
        for m in children(body).into_iter().filter(|c| c.kind() == "method_declaration") {
            let attrs = attribute_names(m, src);
            if !attrs.iter().any(|a| TEST_ATTRS.contains(&a.as_str())) {
                continue;
            }
            let Some(mn) = m.child_by_field_name("name") else { continue };
            let method = text(mn, src).to_owned();
            let kind = if kind == TestKind::Unknown && file.path.split('/').any(|s| s == "Editor") { TestKind::EditMode } else { kind };
            tests.push(TestCase { id: format!("{class}.{method}"), class: class.clone(), method, file: file.path.clone(), line: line(m), kind, unity_test: attrs.iter().any(|a| a == "UnityTest") });
        }
        if tests.is_empty() {
            continue;
        }
        let mut tc = TestClass { name: class, file: file.path.clone(), tests, ..Default::default() };
        for d in descendants(cls) {
            if d.kind() == "identifier" {
                let t = text(d, src);
                tc.names.insert(t.to_owned());
                if t.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    tc.type_refs.insert(t.to_owned());
                }
            }
        }
        out.push(tc);
    }
    out
}

/// Everything discovered in a project.
#[derive(Debug, Default)]
pub struct Discovery {
    pub types: Vec<(TypeInfo, String)>,
    pub test_classes: Vec<TestClass>,
    pub test_assemblies: Vec<String>,
    pub skipped_editor_files: usize,
}

/// Split `files` into production types (with their assembly) and test classes.
/// Editor-only code (Editor folders / editor-only assemblies) is left out of production coverage
/// unless `include_editor`.
pub fn discover(root: &Path, files: &[CsFile], include_editor: bool) -> Discovery {
    let ta = TestAssemblies::read(root);
    let (defs, _) = read_asmdefs(root);
    let asm_dirs: Vec<(String, String)> = defs.iter().map(|(d, j, _)| (d.clone(), j.name.clone())).collect();
    let editor_asms: HashSet<String> = defs.iter().filter(|(_, j, _)| j.include_platforms.len() == 1 && j.include_platforms[0] == "Editor").map(|(_, j, _)| j.name.clone()).collect();
    let mut d = Discovery { test_assemblies: ta.dirs.iter().map(|(_, n, _)| n.clone()).collect::<BTreeSet<_>>().into_iter().collect(), ..Default::default() };
    for f in files.iter().filter(|f| f.path.starts_with("Assets/")) {
        let in_test_asm = ta.of(&f.path);
        if in_test_asm.is_some() || is_test_source(&f.src) {
            let kind = in_test_asm.map(|t| t.2).unwrap_or(TestKind::Unknown);
            let classes = test_classes_of(f, kind);
            if !classes.is_empty() || in_test_asm.is_some() {
                d.test_classes.extend(classes);
                continue;
            }
        }
        let asm = assembly_of(&f.path, &asm_dirs);
        let editor = f.path.split('/').any(|s| s == "Editor") || editor_asms.contains(&asm) || asm.contains("Editor");
        if editor && !include_editor {
            d.skipped_editor_files += 1;
            continue;
        }
        for t in types_of(f) {
            d.types.push((t, asm.clone()));
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_health::guardrails::check::tests::write;

    #[test]
    fn finds_tests_types_and_complexity() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "Assets/_Project/Tests/EditMode/Game.Tests.EditMode.asmdef", r#"{"name":"Game.Tests.EditMode","includePlatforms":["Editor"],"defineConstraints":["UNITY_INCLUDE_TESTS"],"references":["Game.Core"]}"#);
        write(r, "Assets/_Project/Tests/PlayMode/Game.Tests.PlayMode.asmdef", r#"{"name":"Game.Tests.PlayMode","optionalUnityReferences":["TestAssemblies"]}"#);
        write(r, "Assets/_Project/Tests/EditMode/WalletTests.cs", "using NUnit.Framework;\nnamespace Game.Tests {\n  public class WalletTests {\n    Wallet w;\n    [SetUp] public void Init() { w = new Wallet(); }\n    [Test] public void AddsCoins() { w.Add(3); Assert.AreEqual(3, w.Coins); }\n    [TestCase(1)] [TestCase(2)] public void Many(int n) { }\n    void Helper() { }\n  }\n}\n");
        write(r, "Assets/_Project/Tests/PlayMode/PlayerTests.cs", "using System.Collections;\nusing UnityEngine.TestTools;\npublic class PlayerTests {\n  [UnityTest] public IEnumerator Jumps() { var p = new UnityEngine.GameObject().AddComponent<Player>(); yield return null; }\n}\n");
        write(r, "Assets/_Project/Scripts/Core/Wallet.cs", "namespace Game.Core {\n  public class Wallet {\n    public int Coins;\n    public void Add(int n) { if (n > 0 && n < 100) Coins += n; else if (n < 0) throw new System.Exception(); }\n    public bool Spend(int n) { for (int i = 0; i < 1; i++) { } return n <= Coins ? true : false; }\n    void Hidden() { }\n  }\n  internal class Secret { }\n  public enum Coin { Gold }\n}\n");
        write(r, "Assets/_Project/Scripts/Gameplay/Player.cs", "using UnityEngine;\npublic class Player : MonoBehaviour { public void Jump() { } }\n");
        write(r, "Assets/_Project/Scripts/Gameplay/Editor/PlayerEditor.cs", "public class PlayerEditor { public void Draw() { } }");
        let files = crate::code_health::lints::collect_cs(r);
        let ta = TestAssemblies::read(r);
        assert_eq!(ta.of("Assets/_Project/Tests/EditMode/WalletTests.cs").unwrap().2, TestKind::EditMode);
        assert_eq!(ta.of("Assets/_Project/Tests/PlayMode/X.cs").unwrap().2, TestKind::PlayMode);
        let disc = discover(r, &files, false);
        assert_eq!(disc.test_assemblies, vec!["Game.Tests.EditMode", "Game.Tests.PlayMode"]);
        let tests: Vec<String> = disc.test_classes.iter().flat_map(|c| c.tests.iter().map(|t| format!("{} {}", t.id, t.kind.label()))).collect();
        assert_eq!(tests, vec!["WalletTests.AddsCoins EditMode", "WalletTests.Many EditMode", "PlayerTests.Jumps PlayMode"], "{tests:?}");
        assert!(disc.test_classes.iter().find(|c| c.name == "PlayerTests").unwrap().tests[0].unity_test);
        let wt = disc.test_classes.iter().find(|c| c.name == "WalletTests").unwrap();
        assert!(wt.type_refs.contains("Wallet") && wt.names.contains("Add") && !wt.names.contains("Spend"));
        let names: Vec<&str> = disc.types.iter().map(|(t, _)| t.name.as_str()).collect();
        assert_eq!(names, vec!["Wallet", "Secret", "Coin", "Player"], "editor code skipped: {names:?}");
        assert_eq!(disc.skipped_editor_files, 1);
        let wallet = &disc.types[0].0;
        assert!(wallet.public && !disc.types[1].0.public, "internal class is not public API");
        let m = |n: &str| wallet.methods.iter().find(|x| x.name == n).unwrap().clone();
        assert_eq!(m("Add").complexity, 1 + 3, "if, &&, else-if, plus the base");
        assert_eq!(m("Spend").complexity, 1 + 1 + 1, "for + ?:");
        assert!(m("Add").public && !m("Hidden").public);
        assert_eq!(wallet.complexity, 4 + 3 + 1);
        assert_eq!(disc.types[3].0.bases, vec!["MonoBehaviour"]);
    }
}
