//! Line-preserving tree of a Unity YAML file.
//!
//! Every item keeps its raw lines, so a file rebuilt from its tree is byte-identical
//! (that is what lets the merge copy untouched objects and properties verbatim).
//! Unity's serializer writes block maps with two-space indents and block lists whose
//! `- ` dashes sit at the *same* indent as the owning key:
//!
//! ```text
//! GameObject:
//!   m_Component:
//!   - component: {fileID: 4}
//!   m_Name: Player
//! ```

/// One Unity object: `--- !u!<classId> &<fileID> [stripped]` + its body.
#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    /// fileID (unique per file), `doc<N>` for header-less files (`.meta`, plain YAML assets).
    pub id: String,
    pub header: Option<String>,
    pub body: Vec<String>,
    pub tree: Block,
}

impl Doc {
    pub fn lines(&self) -> Vec<String> {
        let mut v = Vec::with_capacity(self.body.len() + 1);
        v.extend(self.header.iter().cloned());
        v.extend(self.body.iter().cloned());
        v
    }
}

/// A parsed Unity YAML file.
#[derive(Debug, Clone, PartialEq)]
pub struct YamlFile {
    /// `%YAML` / `%TAG` lines before the first document.
    pub preamble: Vec<String>,
    pub docs: Vec<Doc>,
    pub crlf: bool,
    pub trailing_newline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Map,
    List,
    /// No lines, or a flow `[]` / `{}` value.
    Empty,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Identity inside the block: a map key, or a list item's identity
    /// (`ref:` child reference, `component:`, `mod:` prefab override, `key:` single-key item).
    pub id: Option<String>,
    /// All raw lines of the item: head, continuation and nested lines.
    pub lines: Vec<String>,
    /// Parsed block value of a bare `key:` head (or an empty block for `key: []` / `key: {}`).
    pub child: Option<Block>,
}

impl Item {
    pub fn head(&self) -> &str {
        self.lines.first().map(String::as_str).unwrap_or("")
    }
}

impl Block {
    pub fn empty() -> Self {
        Self { kind: Kind::Empty, items: vec![] }
    }

    /// Every item has an identity and identities are unique: the block can be merged per item.
    pub fn keyed(&self) -> bool {
        let mut seen = std::collections::HashSet::new();
        self.items.iter().all(|i| i.id.as_ref().is_some_and(|id| seen.insert(id.clone())))
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id.as_deref() == Some(id))
    }

    pub fn ids(&self) -> Vec<&str> {
        self.items.iter().filter_map(|i| i.id.as_deref()).collect()
    }
}

pub fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

pub fn is_dash(t: &str) -> bool {
    t == "-" || t.starts_with("- ")
}

/// `key: value` / `key:` → (key, value). Flow values (`{fileID: 1}`) and quoted text are not keys.
pub fn split_kv(t: &str) -> Option<(&str, &str)> {
    let t = t.trim_start();
    let first = t.chars().next()?;
    if matches!(first, '{' | '[' | '"' | '\'' | '-' | '#') {
        return None;
    }
    let mut idx = None;
    for (i, c) in t.char_indices() {
        if c == ':' {
            let rest = &t[i + 1..];
            if rest.is_empty() || rest.starts_with(' ') {
                idx = Some(i);
                break;
            }
        }
    }
    let i = idx?;
    let key = &t[..i];
    if key.is_empty() || key.contains('{') {
        return None;
    }
    Some((key, t[i + 1..].trim()))
}

/// Value of `name:` inside a flow map string (`{fileID: 4, guid: ab, type: 3}`).
pub fn flow_field(t: &str, name: &str) -> Option<String> {
    let t = t.trim().trim_start_matches('{').trim_end_matches('}');
    t.split(',').find_map(|p| p.trim().strip_prefix(name)?.trim_start().strip_prefix(':').map(|v| v.trim().to_owned()))
}

/// Identity of a reference: `fileID[@guid]`.
pub fn ref_key(v: &str) -> String {
    let f = flow_field(v, "fileID").unwrap_or_else(|| v.trim().to_owned());
    match flow_field(v, "guid") {
        Some(g) => format!("{f}@{g}"),
        None => f,
    }
}

fn list_item_id(lines: &[String]) -> Option<String> {
    let head = lines.first()?.trim_start();
    let rest = if head == "-" { "" } else { head.strip_prefix("- ")?.trim() };
    if rest.starts_with("{fileID:") {
        return Some(format!("ref:{}", ref_key(rest)));
    }
    let (k, v) = split_kv(rest)?;
    match k {
        "target" => {
            let pp = lines[1..].iter().find_map(|l| l.trim_start().strip_prefix("propertyPath:")).map(str::trim)?;
            Some(format!("mod:{}|{pp}", ref_key(v)))
        }
        "component" => Some(format!("component:{}", ref_key(v))),
        "serializedVersion" => None,
        _ => Some(format!("key:{k}")),
    }
}

fn map_item_id(head: &str) -> Option<String> {
    split_kv(head).map(|(k, _)| k.to_owned())
}

/// Parse the lines of one block (all lines belong to it; the first line sets its indent).
pub fn parse_block(lines: &[String]) -> Block {
    let Some(first) = lines.iter().find(|l| !l.trim().is_empty()) else { return Block::empty() };
    let indent = indent_of(first);
    let list = is_dash(first.trim_start());
    let mut groups: Vec<Vec<String>> = vec![];
    for l in lines {
        let t = l.trim_start();
        let starts = !t.is_empty() && indent_of(l) == indent && is_dash(t) == list;
        match groups.last_mut() {
            Some(g) if !starts => g.push(l.clone()),
            _ => groups.push(vec![l.clone()]),
        }
    }
    let items = groups
        .into_iter()
        .map(|g| {
            if list {
                let id = list_item_id(&g);
                Item { id, lines: g, child: None }
            } else {
                let head = g[0].clone();
                let id = map_item_id(&head);
                let value = split_kv(&head).map(|(_, v)| v.to_owned());
                let child = match value.as_deref() {
                    Some("") if g.len() > 1 => Some(parse_block(&g[1..])),
                    Some("[]") | Some("{}") => Some(Block::empty()),
                    _ => None,
                };
                Item { id, lines: g, child }
            }
        })
        .collect();
    Block { kind: if list { Kind::List } else { Kind::Map }, items }
}

/// Split a Unity YAML file into documents. Errors on content the merge must not touch
/// (binary serialization, Git LFS pointers).
pub fn parse_file(text: &str) -> anyhow::Result<YamlFile> {
    if text.contains('\0') {
        anyhow::bail!("binary content (Force Text serialization is needed for a structural merge)");
    }
    if text.starts_with("version https://git-lfs") {
        anyhow::bail!("a Git LFS pointer, not the file content");
    }
    let crlf = text.contains("\r\n");
    let trailing_newline = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    let lines: Vec<String> = if body.is_empty() { vec![] } else { body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned()).collect() };
    let mut preamble = vec![];
    let mut docs: Vec<(Option<String>, Vec<String>)> = vec![];
    for l in lines {
        if l.starts_with("--- ") || l == "---" {
            docs.push((Some(l), vec![]));
        } else if docs.is_empty() && l.starts_with('%') {
            preamble.push(l);
        } else {
            if docs.is_empty() {
                docs.push((None, vec![]));
            }
            docs.last_mut().expect("pushed").1.push(l);
        }
    }
    let mut seen = std::collections::HashMap::<String, usize>::new();
    let docs = docs
        .into_iter()
        .enumerate()
        .map(|(i, (header, body))| {
            let base = header
                .as_deref()
                .and_then(|h| h.split_whitespace().find_map(|p| p.strip_prefix('&')).map(str::to_owned))
                .unwrap_or_else(|| format!("doc{i}"));
            let n = seen.entry(base.clone()).or_default();
            let id = if *n == 0 { base.clone() } else { format!("{base}#{n}") };
            *n += 1;
            let tree = parse_block(&body);
            Doc { id, header, body, tree }
        })
        .collect();
    Ok(YamlFile { preamble, docs, crlf, trailing_newline })
}

impl YamlFile {
    pub fn get(&self, id: &str) -> Option<&Doc> {
        self.docs.iter().find(|d| d.id == id)
    }

    /// Rebuild the text (identity for an unmodified parse).
    pub fn render(&self) -> String {
        let mut lines: Vec<String> = self.preamble.clone();
        for d in &self.docs {
            lines.extend(d.lines());
        }
        join_lines(&lines, self.crlf, self.trailing_newline)
    }
}

pub fn join_lines(lines: &[String], crlf: bool, trailing_newline: bool) -> String {
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut s = lines.join(eol);
    if trailing_newline && !lines.is_empty() {
        s.push_str(eol);
    }
    s
}

/// Rebuild one block's lines (used by tests and the merge's identity checks).
#[cfg(test)]
pub fn block_lines(b: &Block) -> Vec<String> {
    b.items.iter().flat_map(|i| i.lines.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_ObjectHideFlags: 0\n  serializedVersion: 6\n  m_Component:\n  - component: {fileID: 400}\n  - component: {fileID: 500}\n  m_Layer: 0\n  m_Name: Player\n--- !u!4 &400\nTransform:\n  m_GameObject: {fileID: 100}\n  m_LocalPosition: {x: 0, y: 1, z: 0}\n  m_Children: []\n  m_Father: {fileID: 0}\n";

    #[test]
    fn parses_documents_and_round_trips() {
        let f = parse_file(GO).unwrap();
        assert_eq!(f.preamble.len(), 2);
        assert_eq!(f.docs.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["100", "400"]);
        assert_eq!(f.render(), GO);
        let go = &f.docs[0].tree.items[0];
        assert_eq!(go.id.as_deref(), Some("GameObject"));
        let body = go.child.as_ref().unwrap();
        assert_eq!(body.kind, Kind::Map);
        let comps = body.get("m_Component").unwrap().child.as_ref().unwrap();
        assert_eq!(comps.kind, Kind::List);
        assert_eq!(comps.ids(), ["component:400", "component:500"]);
        assert!(comps.keyed());
        let t = f.docs[1].tree.items[0].child.as_ref().unwrap();
        assert_eq!(t.get("m_Children").unwrap().child.as_ref().unwrap().kind, Kind::Empty);
        assert!(t.get("m_LocalPosition").unwrap().child.is_none());
        let crlf = GO.replace('\n', "\r\n");
        assert_eq!(parse_file(&crlf).unwrap().render(), crlf);
    }

    #[test]
    fn prefab_modifications_are_keyed_by_target_and_property() {
        let lines: Vec<String> = [
            "  - target: {fileID: 1, guid: abc, type: 3}",
            "    propertyPath: m_Name",
            "    value: Door",
            "    objectReference: {fileID: 0}",
            "  - target: {fileID: 4, guid: abc, type: 3}",
            "    propertyPath: m_LocalPosition.x",
            "    value: 2",
            "    objectReference: {fileID: 0}",
        ]
        .map(String::from)
        .to_vec();
        let b = parse_block(&lines);
        assert_eq!(b.ids(), ["mod:1@abc|m_Name", "mod:4@abc|m_LocalPosition.x"]);
        assert_eq!(block_lines(&b), lines);
    }

    #[test]
    fn refuses_binary_and_lfs() {
        assert!(parse_file("a\0b").is_err());
        assert!(parse_file("version https://git-lfs.github.com/spec/v1\noid sha256:x\n").is_err());
        assert!(split_kv("{fileID: 1}").is_none());
        assert_eq!(split_kv("m_Name: a: b"), Some(("m_Name", "a: b")));
        assert_eq!(split_kv("key:"), Some(("key", "")));
    }
}
