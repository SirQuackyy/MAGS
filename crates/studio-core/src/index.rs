//! `gdd_and_symbol_indexer`: tree-sitter C# symbols, Unity asset GUIDs from
//! `.meta` files and GDD sections, searchable through SQLite FTS5.
//! Stored in `.gamedev-studio/index.db`, refreshed by file identity and timestamp.

mod bindings;
pub(crate) mod context;
pub use bindings::Binding;
use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tree_sitter::{Node, Parser};

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS files (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS file_identity (path TEXT PRIMARY KEY, stamp TEXT NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS symbols USING fts5(
    name, kind, namespace, base, signature, doc, file UNINDEXED, line UNINDEXED, tokenize='unicode61'
);
CREATE TABLE IF NOT EXISTS bindings(asset TEXT,component TEXT,owner TEXT,guid TEXT,PRIMARY KEY(asset,component));
CREATE INDEX IF NOT EXISTS binding_guid ON bindings(guid);
CREATE TABLE IF NOT EXISTS assets (guid TEXT PRIMARY KEY, path TEXT NOT NULL, ext TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS asset_path ON assets(path);
CREATE VIRTUAL TABLE IF NOT EXISTS gdd USING fts5(heading, body, file UNINDEXED, line UNINDEXED);
"#;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub namespace: String,
    pub base: String,
    pub signature: String,
    pub doc: String,
    pub file: String,
    pub line: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssetRef {
    pub guid: String,
    pub path: String,
    pub ext: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GddHit {
    pub heading: String,
    pub snippet: String,
    pub file: String,
    pub line: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexStats {
    pub files_scanned: usize,
    pub files_reindexed: usize,
    pub symbols: i64,
    pub assets: i64,
    pub gdd_sections: i64,
    pub ms: u128,
}

pub struct SymbolIndex {
    conn: Connection,
    root: PathBuf,
}

// Preserve the existing millisecond column for older clients. The side table
// invalidates entries on migration and catches most restored or coalesced mtimes.
fn stamp(p: &Path) -> Option<(i64, String)> {
    let m = std::fs::metadata(p).ok()?;
    let age = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let stamp = format!("v2:{}:{}", age.as_nanos(), m.len());
    #[cfg(unix)]
    let stamp = {
        use std::os::unix::fs::MetadataExt;
        format!("{stamp}:{}:{}:{}", m.ino(), m.ctime(), m.ctime_nsec())
    };
    Some((age.as_millis() as i64, stamp))
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn skip_dir(name: &str) -> bool {
    matches!(name, "Library" | "Temp" | "Logs" | "obj" | "Build" | "Builds" | "worktrees" | "_Staging" | ".git" | ".gamedev-studio" | "PackageCache")
}

impl SymbolIndex {
    pub fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        let dir = root.join(".gamedev-studio");
        let db = dir.join("index.db");
        std::fs::create_dir_all(&dir)?;
        anyhow::ensure!(dir.canonicalize()? == dir && !db.is_symlink(), "Symbol index is outside the project");
        let conn = Connection::open(&db)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "trusted_schema", "OFF")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn, root: root.to_path_buf() })
    }

    /// Incrementally (re)index C# files, `.meta` GUIDs and `Docs/*.md`.
    pub fn refresh(&mut self) -> Result<IndexStats> {
        let t0 = std::time::Instant::now();
        let mut stats = IndexStats::default();
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).context("loading C# grammar")?;
        let root = self.root.clone();
        let mut seen = std::collections::HashSet::new();
        let tx = self.conn.transaction()?;
        for top in ["Assets", "Packages", "Docs"] {
            let dir = root.join(top);
            if !dir.is_dir() || dir.is_symlink() || dir.canonicalize()? != dir {
                continue;
            }
            let walker = walkdir::WalkDir::new(&dir).into_iter().filter_entry(|e| {
                !(e.file_type().is_dir() && e.file_name().to_str().map(skip_dir).unwrap_or(false))
            });
            for e in walker.flatten() {
                if !e.file_type().is_file() {
                    continue;
                }
                let p = e.path();
                let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
                if !matches!(ext.as_str(), "cs" | "meta" | "md" | "unity" | "asset" | "prefab") {
                    continue;
                }
                stats.files_scanned += 1;
                let r = rel(&root, p);
                let Some((m, identity)) = stamp(p) else { continue; };
                seen.insert(r.clone());
                let old: Option<(i64,String)> = tx.query_row(
                    "SELECT f.mtime,i.stamp FROM files f JOIN file_identity i ON i.path=f.path WHERE f.path=?1",
                    [&r], |row| Ok((row.get(0)?, row.get(1)?)),
                ).optional()?;
                if old.is_some_and(|(time, previous)| time == m && previous == identity) {
                    continue;
                }
                stats.files_reindexed += 1;
                tx.execute("DELETE FROM symbols WHERE file=?1", [&r])?;
                tx.execute("DELETE FROM gdd WHERE file=?1", [&r])?;
                tx.execute("DELETE FROM bindings WHERE asset=?1", [&r])?;
                match ext.as_str() {
                    "unity"|"asset"|"prefab"=>bindings::record(&tx,&r,p)?,
                    "cs" => {
                        let src = std::fs::read_to_string(p).unwrap_or_default();
                        for s in parse_csharp(&mut parser, &src, &r) {
                            tx.execute(
                                "INSERT INTO symbols(name,kind,namespace,base,signature,doc,file,line) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                                params![s.name, s.kind, s.namespace, s.base, s.signature, s.doc, s.file, s.line],
                            )?;
                        }
                    }
                    "meta" => {
                        tx.execute("DELETE FROM assets WHERE path=?1",[r.trim_end_matches(".meta")])?;
                        if let Some(guid) = parse_meta_guid(&std::fs::read_to_string(p).unwrap_or_default()) {
                            let asset = r.trim_end_matches(".meta").to_owned();
                            let aext = Path::new(&asset).extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
                            tx.execute(
                                "INSERT OR REPLACE INTO assets(guid,path,ext) VALUES(?1,?2,?3)",
                                params![guid, asset, aext],
                            )?;
                        }
                    }
                    "md" if top == "Docs" => {
                        let src = std::fs::read_to_string(p).unwrap_or_default();
                        for (heading, body, line) in split_markdown(&src) {
                            tx.execute("INSERT INTO gdd(heading,body,file,line) VALUES(?1,?2,?3,?4)", params![heading, body, r, line])?;
                        }
                    }
                    _ => {}
                }
                tx.execute("INSERT INTO file_identity(path,stamp) VALUES(?1,?2) ON CONFLICT(path) DO UPDATE SET stamp=excluded.stamp",
                    params![r, identity])?;
                tx.execute(
                    "INSERT INTO files(path,mtime) VALUES(?1,?2) ON CONFLICT(path) DO UPDATE SET mtime=excluded.mtime",
                    params![r, m],
                )?;
            }
        }
        // purge deleted files
        let stale: Vec<String> = {
            let mut st = tx.prepare("SELECT path FROM files")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.flatten().filter(|p| !seen.contains(p)).collect()
        };
        for p in stale {
            tx.execute("DELETE FROM bindings WHERE asset=?1",[&p])?;
            tx.execute("DELETE FROM files WHERE path=?1", [&p])?;
            tx.execute("DELETE FROM file_identity WHERE path=?1", [&p])?;
            tx.execute("DELETE FROM symbols WHERE file=?1", [&p])?;
            tx.execute("DELETE FROM gdd WHERE file=?1", [&p])?;
            if let Some(asset) = p.strip_suffix(".meta") {
                tx.execute("DELETE FROM assets WHERE path=?1", [asset])?;
            }
        }
        tx.commit()?;
        stats.symbols = self.conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
        stats.assets = self.conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))?;
        stats.gdd_sections = self.conn.query_row("SELECT COUNT(*) FROM gdd", [], |r| r.get(0))?;
        stats.ms = t0.elapsed().as_millis();
        Ok(stats)
    }

    /// FTS5 search over symbols; `kind` filters (`class`, `method`, ...).
    pub fn search_symbols(&self, query: &str, kind: Option<&str>, limit: usize) -> Result<Vec<Symbol>> {
        let q = fts_query(query);
        if q.is_empty() {
            return Ok(vec![]);
        }
        let mut st = self.conn.prepare(
            "SELECT name,kind,namespace,base,signature,doc,file,line FROM symbols WHERE symbols MATCH ?1
             AND (?2 IS NULL OR kind=?2)
             ORDER BY CASE WHEN lower(name)=lower(?4) OR lower(name) LIKE '%.'||lower(?4) THEN 0
                           WHEN lower(name) LIKE lower(?4)||'%' THEN 1 ELSE 2 END,
                      length(name), bm25(symbols, 10.0, 1.0, 2.0, 3.0, 1.0, 0.5) LIMIT ?3",
        )?;
        let rows = st.query_map(params![q, kind, limit as i64, query.trim()], |r| {
            Ok(Symbol {
                name: r.get(0)?,
                kind: r.get(1)?,
                namespace: r.get(2)?,
                base: r.get(3)?,
                signature: r.get(4)?,
                doc: r.get(5)?,
                file: r.get(6)?,
                line: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn search_gdd(&self, query: &str, limit: usize) -> Result<Vec<GddHit>> {
        let q = fts_query(query);
        if q.is_empty() {
            return Ok(vec![]);
        }
        let mut st = self.conn.prepare(
            "SELECT heading, snippet(gdd, 1, '[', ']', '…', 24), file, line FROM gdd WHERE gdd MATCH ?1 ORDER BY rank LIMIT ?2",
        )?;
        let rows = st.query_map(params![q, limit as i64], |r| {
            Ok(GddHit { heading: r.get(0)?, snippet: r.get(1)?, file: r.get(2)?, line: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn asset_by_guid(&self, guid: &str) -> Result<Option<AssetRef>> {
        let mut st = self.conn.prepare("SELECT guid,path,ext FROM assets WHERE guid=?1")?;
        let mut rows = st.query_map([guid], |r| Ok(AssetRef { guid: r.get(0)?, path: r.get(1)?, ext: r.get(2)? }))?;
        Ok(rows.next().transpose()?)
    }

    pub fn assets_like(&self, pattern: &str, limit: usize) -> Result<Vec<AssetRef>> {
        let mut st = self.conn.prepare("SELECT guid,path,ext FROM assets WHERE path LIKE ?1 ORDER BY path LIMIT ?2")?;
        let rows = st.query_map(params![format!("%{pattern}%"), limit as i64], |r| {
            Ok(AssetRef { guid: r.get(0)?, path: r.get(1)?, ext: r.get(2)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Asset counts by extension (for the context snapshot).
    pub fn asset_inventory(&self) -> Result<Vec<(String, i64)>> {
        let mut st = self.conn.prepare("SELECT ext, COUNT(*) FROM assets GROUP BY ext ORDER BY COUNT(*) DESC")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// All type declarations (classes/structs/interfaces/enums/records).
    pub fn types(&self, limit: usize) -> Result<Vec<Symbol>> {
        let mut st = self.conn.prepare(
            "SELECT name,kind,namespace,base,signature,doc,file,line FROM symbols
             WHERE kind IN ('class','struct','interface','enum','record') ORDER BY namespace, name LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(Symbol {
                name: r.get(0)?,
                kind: r.get(1)?,
                namespace: r.get(2)?,
                base: r.get(3)?,
                signature: r.get(4)?,
                doc: r.get(5)?,
                file: r.get(6)?,
                line: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Turn free text into a safe FTS5 prefix query: `foo bar` → `"foo"* "bar"*`.
pub fn fts_query(q: &str) -> String {
    q.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parse_meta_guid(meta: &str) -> Option<String> {
    meta.lines()
        .find_map(|l| l.trim().strip_prefix("guid:").map(|g| g.trim().to_owned()))
        .filter(|g| g.len() == 32 && g.chars().all(|c| c.is_ascii_hexdigit()))
}

fn split_markdown(src: &str) -> Vec<(String, String, i64)> {
    let mut out = vec![];
    let mut heading = String::from("(top)");
    let mut line_no = 1i64;
    let mut body = String::new();
    for (i, l) in src.lines().enumerate() {
        if l.starts_with('#') {
            if !body.trim().is_empty() || heading != "(top)" {
                out.push((heading.clone(), body.trim().to_owned(), line_no));
            }
            heading = l.trim_start_matches('#').trim().to_owned();
            line_no = i as i64 + 1;
            body.clear();
        } else {
            body.push_str(l);
            body.push('\n');
        }
    }
    if !body.trim().is_empty() || heading != "(top)" {
        out.push((heading, body.trim().to_owned(), line_no));
    }
    out
}

fn text<'a>(n: Node<'_>, src: &'a str) -> &'a str {
    &src[n.byte_range()]
}

fn leading_doc(n: Node<'_>, src: &str) -> String {
    let mut docs = vec![];
    let mut prev = n.prev_sibling();
    while let Some(p) = prev {
        if p.kind() == "comment" && text(p, src).starts_with("///") {
            docs.push(text(p, src).trim_start_matches("///").trim().to_owned());
            prev = p.prev_sibling();
        } else {
            break;
        }
    }
    docs.reverse();
    let joined = docs.join(" ");
    static TAGS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]+>").unwrap());
    TAGS.replace_all(&joined, "").trim().to_owned()
}

pub fn parse_csharp(parser: &mut Parser, src: &str, file: &str) -> Vec<Symbol> {
    let Some(tree) = parser.parse(src, None) else { return vec![] };
    let mut out = vec![];
    walk(tree.root_node(), src, file, "", "", &mut out, 0);
    out
}

fn walk(n: Node<'_>, src: &str, file: &str, ns: &str, owner: &str, out: &mut Vec<Symbol>, depth: usize) {
    // Generated or malformed expressions can be much deeper than a task
    // thread's stack. Skip pathological nesting in this advisory lookup.
    if depth >= 96 { return; }
    let kind = n.kind();
    let mut ns = ns.to_owned();
    let mut owner = owner.to_owned();
    match kind {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let nm = text(name, src);
                ns = if ns.is_empty() { nm.to_owned() } else { format!("{ns}.{nm}") };
            }
        }
        "class_declaration" | "struct_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration" => {
            if let Some(name) = n.child_by_field_name("name") {
                let nm = text(name, src).to_owned();
                let base = (0..n.named_child_count())
                    .filter_map(|i| n.named_child(i as u32))
                    .find(|c| c.kind() == "base_list")
                    .map(|b| text(b, src).trim_start_matches(':').trim().to_owned())
                    .unwrap_or_default();
                let header_end = n.child_by_field_name("body").map(|b| b.start_byte()).unwrap_or(n.end_byte());
                let signature = src[n.start_byte()..header_end].split_whitespace().collect::<Vec<_>>().join(" ");
                out.push(Symbol {
                    name: nm.clone(),
                    kind: kind.trim_end_matches("_declaration").to_owned(),
                    namespace: ns.clone(),
                    base,
                    signature,
                    doc: leading_doc(n, src),
                    file: file.to_owned(),
                    line: n.start_position().row as i64 + 1,
                });
                owner = if owner.is_empty() { nm } else { format!("{owner}.{nm}") };
            }
        }
        "method_declaration" | "property_declaration" | "constructor_declaration" | "event_declaration" => {
            let name = n.child_by_field_name("name").map(|x| text(x, src).to_owned()).unwrap_or_default();
            if !name.is_empty() {
                let header_end = n
                    .child_by_field_name("body")
                    .or_else(|| n.child_by_field_name("accessors"))
                    .map(|b| b.start_byte())
                    .unwrap_or(n.end_byte());
                let signature = src[n.start_byte()..header_end].split_whitespace().collect::<Vec<_>>().join(" ");
                out.push(Symbol {
                    name: format!("{owner}.{name}"),
                    kind: kind.trim_end_matches("_declaration").to_owned(),
                    namespace: ns.clone(),
                    base: String::new(),
                    signature: signature.chars().take(240).collect(),
                    doc: leading_doc(n, src),
                    file: file.to_owned(),
                    line: n.start_position().row as i64 + 1,
                });
            }
        }
        "field_declaration" | "event_field_declaration" => {
            let sig = text(n, src).split_whitespace().collect::<Vec<_>>().join(" ");
            let field_kind = if kind == "event_field_declaration" { "event" } else { "field" };
            if sig.contains("[SerializeField]") || sig.starts_with("public") || field_kind == "event" {
                let names: Vec<String> = find_all(n, "variable_declarator")
                    .into_iter()
                    .filter_map(|d| d.child_by_field_name("name").or_else(|| d.named_child(0)).map(|x| text(x, src).to_owned()))
                    .collect();
                for nm in names {
                    out.push(Symbol {
                        name: format!("{owner}.{nm}"),
                        kind: field_kind.into(),
                        namespace: ns.clone(),
                        base: String::new(),
                        signature: sig.chars().take(240).collect(),
                        doc: leading_doc(n, src),
                        file: file.to_owned(),
                        line: n.start_position().row as i64 + 1,
                    });
                }
            }
        }
        _ => {}
    }
    let mut cursor = n.walk();
    for c in n.named_children(&mut cursor) {
        walk(c, src, file, &ns, &owner, out, depth + 1);
    }
}

fn find_all<'t>(n: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut out = vec![];
    let mut stack = vec![n];
    while let Some(x) = stack.pop() {
        if x.kind() == kind {
            out.push(x);
        }
        let mut c = x.walk();
        stack.extend(x.named_children(&mut c));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CS: &str = r#"
using UnityEngine;
namespace Game.Traversal
{
    /// <summary>Handles the player's dash.</summary>
    public class DashAbility : MonoBehaviour, IAbility
    {
        [SerializeField] private float dashSpeed = 12f;
        public event System.Action OnDashed;
        /// Starts a dash.
        public void Dash(Vector3 dir) { }
        public float Cooldown { get; private set; }
    }
    public sealed class DashEventChannel : ScriptableObject { }
}
"#;

    #[test]
    fn parses_and_searches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Assets/_Project/Scripts")).unwrap();
        std::fs::create_dir_all(root.join("Docs")).unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/Dash.cs"), CS).unwrap();
        std::fs::write(
            root.join("Assets/_Project/Scripts/Dash.cs.meta"),
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n",
        )
        .unwrap();
        std::fs::write(root.join("Docs/GDD.md"), "# Pillars\nFast traversal and dashing.\n## Core Loop\nExplore, fight.\n").unwrap();
        let mut idx = SymbolIndex::open(root).unwrap();
        let st = idx.refresh().unwrap();
        assert!(st.symbols >= 6, "{st:?}");
        let hits = idx.search_symbols("dash", Some("class"), 10).unwrap();
        assert_eq!(hits[0].name, "DashAbility");
        assert_eq!(hits[0].namespace, "Game.Traversal");
        assert!(hits[0].base.contains("MonoBehaviour"));
        assert_eq!(hits[0].doc, "Handles the player's dash.");
        let m = idx.search_symbols("Dash", Some("method"), 10).unwrap();
        assert_eq!(m[0].name, "DashAbility.Dash");
        assert!(idx.search_symbols("dashSpeed", Some("field"), 5).unwrap().len() == 1);
        assert_eq!(idx.asset_by_guid("0123456789abcdef0123456789abcdef").unwrap().unwrap().path, "Assets/_Project/Scripts/Dash.cs");
        assert_eq!(idx.search_gdd("traversal", 5).unwrap()[0].heading, "Pillars");
        // incremental: nothing changed
        assert_eq!(idx.refresh().unwrap().files_reindexed, 0);
        std::fs::remove_file(root.join("Assets/_Project/Scripts/Dash.cs")).unwrap();
        assert!(idx.refresh().unwrap().symbols == 0);
    }
}
