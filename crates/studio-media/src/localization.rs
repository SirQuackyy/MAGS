//! `localization_string_extractor`: find player-facing hard-coded strings in
//! UI Toolkit `.uxml` files and C# scripts, assign stable keys, and merge them
//! into a CSV string table that Unity Localization's CSV extension can import
//! (`Key` column + one column per locale, e.g. `English(en)`).
//!
//! C# is parsed with tree-sitter; only literals in UI positions are collected:
//! assignments to `.text` / `.label` / `.tooltip` / `.title` (including object
//! initialisers), first argument of `new Label(..)` / `new Button(..)` /
//! `new Toggle(..)` / `new Foldout(..)` / `new GUIContent(..)` and of
//! `SetText(..)`. Logging calls, exceptions, attributes and `nameof` are never
//! collected; identifier-like strings, paths, URLs and resource keys are skipped.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;
use tree_sitter::{Node, Parser};

use crate::rel_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StringSource {
    Uxml,
    CSharp,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// `<file_stem>.<context>.<text_slug>`
    pub key: String,
    pub text: String,
    /// Path relative to the extraction root, forward slashes.
    pub file: String,
    /// 1-based line.
    pub line: usize,
    pub source: StringSource,
    /// e.g. `Label#title.text`, `titleLabel.text`, `new Button`.
    pub context: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub file: String,
    pub line: usize,
    pub text: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExtractReport {
    pub entries: Vec<Entry>,
    pub skipped: Vec<Skipped>,
    pub files_scanned: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvConflict {
    pub key: String,
    pub existing: String,
    pub incoming: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WriteReport {
    pub csv_path: PathBuf,
    pub added: usize,
    pub unchanged: usize,
    /// Keys whose existing translation differs from the extracted text (existing value kept).
    pub conflicts: Vec<CsvConflict>,
    pub total_rows: usize,
}

// ---------------------------------------------------------------------------
// Filtering / keys
// ---------------------------------------------------------------------------

/// Why a literal should not be localized, if any.
fn reject_reason(s: &str) -> Option<&'static str> {
    let t = s.trim();
    if t.is_empty() || !t.chars().any(|c| c.is_alphabetic()) {
        return Some("no letters");
    }
    if t.starts_with("http://") || t.starts_with("https://") || t.starts_with("project://") {
        return Some("url");
    }
    if t.starts_with('#') && !t.contains(' ') {
        return Some("binding or colour reference");
    }
    let has_space = t.chars().any(char::is_whitespace);
    if !has_space {
        if t.contains('/') || t.contains('\\') {
            return Some("path");
        }
        if t.contains('_') {
            return Some("identifier or resource key");
        }
        let b = t.as_bytes();
        if t.contains('.') && b.windows(3).any(|w| w[0].is_ascii_alphanumeric() && w[1] == b'.' && w[2].is_ascii_alphabetic()) {
            return Some("identifier or resource key");
        }
        if b.windows(2).any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase()) {
            return Some("identifier (camelCase)");
        }
    }
    None
}

fn slug(s: &str, max_words: usize, max_len: usize) -> String {
    let mut words = Vec::new();
    for w in s.split(|c: char| !c.is_alphanumeric()) {
        if w.is_empty() {
            continue;
        }
        words.push(w.to_lowercase());
        if words.len() >= max_words {
            break;
        }
    }
    let mut out = words.join("_");
    if out.len() > max_len {
        out.truncate(out.char_indices().take_while(|(i, _)| *i < max_len).last().map(|(i, c)| i + c.len_utf8()).unwrap_or(0));
    }
    if out.is_empty() {
        "text".into()
    } else {
        out
    }
}

fn ident_slug(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let t = out.trim_matches('_').to_string();
    if t.is_empty() {
        "ui".into()
    } else {
        t
    }
}

struct KeyAlloc {
    used: HashMap<String, String>,             // key -> text
    by_file_text: HashMap<(String, String), String>, // (file, text) -> key
}

impl KeyAlloc {
    fn key(&mut self, file: &str, stem: &str, context: &str, text: &str) -> String {
        if let Some(k) = self.by_file_text.get(&(file.to_string(), text.to_string())) {
            return k.clone();
        }
        let base = format!("{}.{}.{}", ident_slug(stem), ident_slug(context), slug(text, 4, 32));
        let mut k = base.clone();
        let mut n = 2;
        while let Some(existing) = self.used.get(&k) {
            if existing == text {
                break;
            }
            k = format!("{base}_{n}");
            n += 1;
        }
        self.used.insert(k.clone(), text.to_string());
        self.by_file_text.insert((file.to_string(), text.to_string()), k.clone());
        k
    }
}

// ---------------------------------------------------------------------------
// UXML
// ---------------------------------------------------------------------------

fn line_of(text: &str, byte_pos: usize) -> usize {
    text[..byte_pos.min(text.len())].bytes().filter(|&b| b == b'\n').count() + 1
}

fn extract_uxml(text: &str, file: &str, stem: &str, keys: &mut KeyAlloc, rep: &mut ExtractReport) -> Result<()> {
    let mut reader = Reader::from_str(text);
    loop {
        let pos = reader.buffer_position() as usize;
        let ev = reader.read_event().map_err(|e| anyhow!("{file}: XML error: {e}"))?;
        let e = match &ev {
            Event::Start(e) | Event::Empty(e) => e.clone(),
            Event::Eof => break,
            _ => continue,
        };
        let qn = e.name().as_ref().to_string();
        let tag = qn.rsplit(':').next().unwrap_or(&qn).rsplit('.').next().unwrap_or(&qn).to_string();
        if matches!(tag.as_str(), "Style" | "Template" | "UXML") {
            continue;
        }
        let mut name = None;
        let mut texts = Vec::new();
        for a in e.attributes().flatten() {
            let k = a.key.as_ref().to_string();
            let v = quick_xml::escape::unescape(&a.value).map(|c| c.into_owned()).unwrap_or_else(|_| a.value.to_string());
            match k.as_str() {
                "name" => name = Some(v),
                "text" | "label" | "tooltip" | "title" => texts.push((k, v)),
                _ => {}
            }
        }
        let line = line_of(text, pos);
        for (attr, v) in texts {
            let ctx = match &name {
                Some(n) => format!("{n}.{attr}"),
                None => format!("{tag}.{attr}"),
            };
            if let Some(reason) = reject_reason(&v) {
                rep.skipped.push(Skipped { file: file.into(), line, text: v, reason: reason.into() });
                continue;
            }
            let key = keys.key(file, stem, &ctx, &v);
            rep.entries.push(Entry {
                key,
                text: v,
                file: file.into(),
                line,
                source: StringSource::Uxml,
                context: match &name {
                    Some(n) => format!("{tag}#{n}.{attr}"),
                    None => format!("{tag}.{attr}"),
                },
            });
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// C#
// ---------------------------------------------------------------------------

const UI_MEMBERS: &[&str] = &["text", "label", "tooltip", "title"];
const UI_CTORS: &[&str] = &["Label", "Button", "Toggle", "Foldout", "GUIContent", "RepeatButton", "TextElement"];

/// Literal value of a string literal node, `Err(reason)` if it is not a
/// constant string (e.g. interpolation with holes), `None` if not a string node.
fn literal_value(node: Node, src: &[u8]) -> Option<std::result::Result<String, &'static str>> {
    let text = node.utf8_text(src).ok()?;
    match node.kind() {
        "string_literal" => {
            let mut out = String::new();
            let mut cur = node.walk();
            for ch in node.children(&mut cur) {
                match ch.kind() {
                    "string_literal_content" => out.push_str(ch.utf8_text(src).unwrap_or("")),
                    "escape_sequence" => out.push_str(&unescape_cs(ch.utf8_text(src).unwrap_or(""))),
                    _ => {}
                }
            }
            Some(Ok(out))
        }
        "verbatim_string_literal" => {
            let inner = text.strip_prefix("@\"").and_then(|t| t.strip_suffix('"')).unwrap_or(text);
            Some(Ok(inner.replace("\"\"", "\"")))
        }
        "raw_string_literal" => {
            let mut out = String::new();
            let mut cur = node.walk();
            for ch in node.children(&mut cur) {
                if ch.kind() == "raw_string_content" {
                    out.push_str(ch.utf8_text(src).unwrap_or(""));
                }
            }
            Some(Ok(out))
        }
        "interpolated_string_expression" => {
            let mut out = String::new();
            let mut cur = node.walk();
            for ch in node.children(&mut cur) {
                match ch.kind() {
                    "interpolation" => return Some(Err("interpolated string with holes")),
                    "string_content" => out.push_str(ch.utf8_text(src).unwrap_or("")),
                    "escape_sequence" => out.push_str(&unescape_cs(ch.utf8_text(src).unwrap_or(""))),
                    _ => {}
                }
            }
            Some(Ok(out))
        }
        _ => None,
    }
}

fn unescape_cs(e: &str) -> String {
    match e {
        "\\n" => "\n".into(),
        "\\t" => "\t".into(),
        "\\\"" => "\"".into(),
        "\\'" => "'".into(),
        "\\\\" => "\\".into(),
        "\\r" => "\r".into(),
        "\\0" => "\0".into(),
        other => other.trim_start_matches('\\').to_string(),
    }
}

/// True if `node` sits inside logging, exceptions, attributes or `nameof`.
fn in_excluded_context(mut node: Node, src: &[u8]) -> bool {
    while let Some(p) = node.parent() {
        match p.kind() {
            "attribute" | "attribute_list" | "throw_statement" | "throw_expression" => return true,
            "invocation_expression" => {
                if let Some(f) = p.child_by_field_name("function") {
                    let ft = f.utf8_text(src).unwrap_or("");
                    if ft.starts_with("Debug.")
                        || ft.starts_with("UnityEngine.Debug.")
                        || ft.starts_with("Console.")
                        || ft == "nameof"
                        || ft.ends_with("Log")
                        || ft.ends_with("LogWarning")
                        || ft.ends_with("LogError")
                        || ft.ends_with("LogFormat")
                    {
                        return true;
                    }
                }
            }
            "object_creation_expression" => {
                if let Some(t) = p.child_by_field_name("type") {
                    if t.utf8_text(src).unwrap_or("").ends_with("Exception") {
                        return true;
                    }
                }
            }
            _ => {}
        }
        node = p;
    }
    false
}

fn first_arg_expr(args: Node) -> Option<Node> {
    let mut cur = args.walk();
    let arg = args.named_children(&mut cur).find(|c| c.kind() == "argument")?;
    let mut c2 = arg.walk();
    let expr = arg.named_children(&mut c2).last();
    expr
}

fn last_ident(n: Node, src: &[u8]) -> String {
    let t = n.utf8_text(src).unwrap_or("");
    t.rsplit('.').next().unwrap_or(t).trim().to_string()
}

fn extract_cs(text: &str, file: &str, stem: &str, keys: &mut KeyAlloc, rep: &mut ExtractReport) -> Result<()> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
        .map_err(|e| anyhow!("tree-sitter C#: {e}"))?;
    let tree = parser.parse(text, None).ok_or_else(|| anyhow!("{file}: parse failed"))?;
    let src = text.as_bytes();

    let mut stack = vec![tree.root_node()];
    let mut found: Vec<(Node, String)> = Vec::new(); // (literal node, context)
    while let Some(n) = stack.pop() {
        match n.kind() {
            "assignment_expression" => {
                if let (Some(l), Some(r)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) {
                    let member = match l.kind() {
                        "member_access_expression" => l.child_by_field_name("name").map(|x| x.utf8_text(src).unwrap_or("").to_string()),
                        "identifier" => Some(l.utf8_text(src).unwrap_or("").to_string()),
                        _ => None,
                    };
                    if let Some(m) = member {
                        if UI_MEMBERS.contains(&m.as_str()) {
                            let ctx = match l.kind() {
                                "member_access_expression" => l
                                    .child_by_field_name("expression")
                                    .map(|e| format!("{}.{m}", last_ident(e, src)))
                                    .unwrap_or_else(|| m.clone()),
                                _ => {
                                    // object initializer: find the created type
                                    let mut owner = n.parent();
                                    let mut ty = None;
                                    while let Some(o) = owner {
                                        if o.kind() == "object_creation_expression" {
                                            ty = o.child_by_field_name("type").map(|t| last_ident(t, src));
                                            break;
                                        }
                                        owner = o.parent();
                                    }
                                    format!("{}.{m}", ty.unwrap_or_else(|| "init".into()))
                                }
                            };
                            found.push((r, ctx));
                        }
                    }
                }
            }
            "object_creation_expression" => {
                if let (Some(t), Some(a)) = (n.child_by_field_name("type"), n.child_by_field_name("arguments")) {
                    let ty = last_ident(t, src);
                    if UI_CTORS.contains(&ty.as_str()) {
                        if let Some(e) = first_arg_expr(a) {
                            found.push((e, format!("new {ty}")));
                        }
                    }
                }
            }
            "invocation_expression" => {
                if let (Some(f), Some(a)) = (n.child_by_field_name("function"), n.child_by_field_name("arguments")) {
                    let fname = last_ident(f, src);
                    if fname == "SetText" {
                        if let Some(e) = first_arg_expr(a) {
                            let ctx = match f.kind() {
                                "member_access_expression" => f
                                    .child_by_field_name("expression")
                                    .map(|e| format!("{}.SetText", last_ident(e, src)))
                                    .unwrap_or_else(|| "SetText".into()),
                                _ => "SetText".into(),
                            };
                            found.push((e, ctx));
                        }
                    }
                }
            }
            _ => {}
        }
        let mut cur = n.walk();
        let kids: Vec<Node> = n.children(&mut cur).collect();
        stack.extend(kids.into_iter().rev());
    }

    // Keep document order.
    found.sort_by_key(|(n, _)| n.start_byte());
    for (lit, ctx) in found {
        let line = lit.start_position().row + 1;
        let Some(val) = literal_value(lit, src) else { continue }; // not a literal (variable, call…)
        if in_excluded_context(lit, src) {
            continue;
        }
        let v = match val {
            Ok(v) => v,
            Err(reason) => {
                rep.skipped.push(Skipped {
                    file: file.into(),
                    line,
                    text: lit.utf8_text(src).unwrap_or("").to_string(),
                    reason: reason.into(),
                });
                continue;
            }
        };
        if let Some(reason) = reject_reason(&v) {
            rep.skipped.push(Skipped { file: file.into(), line, text: v, reason: reason.into() });
            continue;
        }
        let key = keys.key(file, stem, &ctx, &v);
        rep.entries.push(Entry { key, text: v, file: file.into(), line, source: StringSource::CSharp, context: ctx });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

fn collect_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            for e in walkdir::WalkDir::new(p).sort_by_file_name().into_iter().flatten() {
                let path = e.path();
                if e.file_type().is_file() && matches!(path.extension().and_then(|x| x.to_str()), Some("uxml" | "cs")) {
                    out.push(path.to_path_buf());
                }
            }
        } else if p.is_file() {
            out.push(p.clone());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Extract localizable strings from `.uxml` / `.cs` files (or directories) under `root`.
pub fn extract(root: &Path, paths: &[PathBuf]) -> Result<ExtractReport> {
    let mut rep = ExtractReport::default();
    let mut keys = KeyAlloc { used: HashMap::new(), by_file_text: HashMap::new() };
    let abs: Vec<PathBuf> = paths.iter().map(|p| if p.is_absolute() { p.clone() } else { root.join(p) }).collect();
    for f in collect_files(&abs) {
        let text = std::fs::read_to_string(&f).with_context(|| format!("read {}", f.display()))?;
        let rel = rel_path(root, &f);
        let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("file").to_string();
        rep.files_scanned += 1;
        match f.extension().and_then(|x| x.to_str()) {
            Some("uxml") => extract_uxml(&text, &rel, &stem, &mut keys, &mut rep)?,
            Some("cs") => extract_cs(&text, &rel, &stem, &mut keys, &mut rep)?,
            _ => {}
        }
    }
    // Same key from the same file (repeated text) → keep the first occurrence only.
    let mut seen = std::collections::HashSet::new();
    rep.entries.retain(|e| seen.insert((e.key.clone(), e.file.clone())));
    Ok(rep)
}

// ---------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_q = false;
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if in_q {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_q = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' => in_q = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                any = false;
            }
            _ => field.push(c),
        }
    }
    if any || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Merge `entries` into a Unity Localization CSV table (creating it if
/// needed). Existing rows and columns are never dropped; existing non-empty
/// translations are never overwritten (reported as conflicts instead).
pub fn write_table_csv(csv_path: &Path, entries: &[Entry], locale_header: &str) -> Result<WriteReport> {
    let mut rows = if csv_path.is_file() {
        parse_csv(&std::fs::read_to_string(csv_path).with_context(|| format!("read {}", csv_path.display()))?)
    } else {
        Vec::new()
    };
    if rows.is_empty() {
        rows.push(vec!["Key".to_string()]);
    }
    let header = &mut rows[0];
    let key_col = header.iter().position(|h| h.trim().eq_ignore_ascii_case("key")).unwrap_or_else(|| {
        header.insert(0, "Key".into());
        0
    });
    let loc_col = match header.iter().position(|h| h.trim() == locale_header) {
        Some(c) => c,
        None => {
            header.push(locale_header.to_string());
            header.len() - 1
        }
    };
    let width = rows[0].len();
    for r in rows.iter_mut().skip(1) {
        if r.len() < width {
            r.resize(width, String::new());
        }
    }
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate().skip(1) {
        if let Some(k) = r.get(key_col) {
            if !k.is_empty() {
                index.entry(k.clone()).or_insert(i);
            }
        }
    }
    let mut rep = WriteReport { csv_path: csv_path.to_path_buf(), ..Default::default() };
    for e in entries {
        match index.get(&e.key) {
            Some(&ri) => {
                let cell = &mut rows[ri][loc_col];
                if cell == &e.text {
                    rep.unchanged += 1;
                } else if cell.is_empty() {
                    *cell = e.text.clone();
                    rep.added += 1;
                } else {
                    rep.conflicts.push(CsvConflict { key: e.key.clone(), existing: cell.clone(), incoming: e.text.clone() });
                }
            }
            None => {
                let mut r = vec![String::new(); width];
                r[key_col] = e.key.clone();
                r[loc_col] = e.text.clone();
                index.insert(e.key.clone(), rows.len());
                rows.push(r);
                rep.added += 1;
            }
        }
    }
    rep.total_rows = rows.len() - 1;
    if let Some(dir) = csv_path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let mut out = String::new();
    for r in &rows {
        out.push_str(&r.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    let tmp = csv_path.with_extension("csv.tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, csv_path)?;
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UXML: &str = r##"<ui:UXML xmlns:ui="UnityEngine.UIElements">
  <ui:Label name="title" text="Grapple Knight" />
  <ui:Button name="play" text="Play" tooltip="Start a new run" />
  <ui:Label text="#binding-key" />
  <ui:Label text="42" />
</ui:UXML>"##;

    const CS: &str = r#"
using UnityEngine;
using UnityEngine.UIElements;

[AddComponentMenu("Game/Main Menu Controller")]
public class MainMenu : MonoBehaviour
{
    void Start()
    {
        var label = new Label("Welcome back, knight");
        titleLabel.text = "Choose your path";
        var b = new Button { text = "Continue" };
        Debug.Log("Player clicked play button");
        Debug.LogWarning("Missing save slot " + slot);
        statusLabel.text = $"Score: {score}";
        hint.SetText("Press E to grapple");
        var path = "Prefabs/UI/Menu";
        iconLabel.text = "ui_icon_star";
        stateName.text = "playerState";
        if (x == null) throw new System.ArgumentException("Value cannot be empty");
        other.text = "Choose your path";
        verbatim.tooltip = @"Hold ""Shift"" to sprint";
    }
}
"#;

    fn setup() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Assets/UI")).unwrap();
        std::fs::create_dir_all(dir.path().join("Assets/Scripts")).unwrap();
        std::fs::write(dir.path().join("Assets/UI/MainMenu.uxml"), UXML).unwrap();
        std::fs::write(dir.path().join("Assets/Scripts/MainMenu.cs"), CS).unwrap();
        dir
    }

    #[test]
    fn extracts_ui_strings_and_skips_noise() {
        let dir = setup();
        let r = extract(dir.path(), &[PathBuf::from("Assets")]).unwrap();
        let texts: Vec<&str> = r.entries.iter().map(|e| e.text.as_str()).collect();
        for want in [
            "Grapple Knight",
            "Play",
            "Start a new run",
            "Welcome back, knight",
            "Choose your path",
            "Continue",
            "Press E to grapple",
            "Hold \"Shift\" to sprint",
        ] {
            assert!(texts.contains(&want), "missing {want:?} in {texts:?}");
        }
        for bad in [
            "Player clicked play button",
            "Game/Main Menu Controller",
            "Value cannot be empty",
            "Prefabs/UI/Menu",
            "ui_icon_star",
            "playerState",
            "#binding-key",
            "42",
        ] {
            assert!(!texts.contains(&bad), "should skip {bad:?}");
        }
        assert!(r.skipped.iter().any(|s| s.reason.contains("interpolated")));
        // Identical text in the same file reuses one key (and one entry).
        let choose: Vec<&Entry> = r.entries.iter().filter(|e| e.text == "Choose your path").collect();
        assert_eq!(choose.len(), 1);
        assert_eq!(choose[0].key, "MainMenu.titleLabel_text.choose_your_path");
        let title = r.entries.iter().find(|e| e.text == "Grapple Knight").unwrap();
        assert_eq!(title.key, "MainMenu.title_text.grapple_knight");
        assert_eq!(title.file, "Assets/UI/MainMenu.uxml");
        assert_eq!(title.line, 2);
        assert_eq!(title.source, StringSource::Uxml);
        let cont = r.entries.iter().find(|e| e.text == "Continue").unwrap();
        assert_eq!(cont.context, "Button.text");
        assert_eq!(r.files_scanned, 2);
    }

    #[test]
    fn csv_merge_is_idempotent_and_preserves_rows() {
        let dir = setup();
        let r = extract(dir.path(), &[PathBuf::from("Assets")]).unwrap();
        let csv = dir.path().join("Assets/Localization/UI.csv");
        std::fs::create_dir_all(csv.parent().unwrap()).unwrap();
        std::fs::write(&csv, "Key,English(en),French(fr)\nlegacy.key,\"Old, but kept\",Ancien\n").unwrap();
        let w1 = write_table_csv(&csv, &r.entries, "English(en)").unwrap();
        assert_eq!(w1.added, r.entries.len());
        let w2 = write_table_csv(&csv, &r.entries, "English(en)").unwrap();
        assert_eq!(w2.added, 0);
        assert_eq!(w2.unchanged, r.entries.len());
        assert!(w2.conflicts.is_empty());
        let text = std::fs::read_to_string(&csv).unwrap();
        assert!(text.contains("legacy.key,\"Old, but kept\",Ancien"));
        assert!(text.contains("\"Hold \"\"Shift\"\" to sprint\""));
        let rows = parse_csv(&text);
        assert_eq!(rows.len(), r.entries.len() + 2);
        assert!(rows.iter().all(|row| row.len() == 3));

        // A changed source string conflicts instead of overwriting.
        let mut changed = r.entries.clone();
        changed[0].text = "Different".into();
        let w3 = write_table_csv(&csv, &changed[..1], "English(en)").unwrap();
        assert_eq!(w3.conflicts.len(), 1);
    }

    #[test]
    fn reject_rules() {
        assert!(reject_reason("Play").is_none());
        assert!(reject_reason("Press E").is_none());
        assert!(reject_reason("menu.play").is_some());
        assert!(reject_reason("MENU_PLAY").is_some());
        assert!(reject_reason("https://x.y").is_some());
        assert!(reject_reason("...").is_some());
    }
}
