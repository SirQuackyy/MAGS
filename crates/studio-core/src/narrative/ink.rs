//! A small parser for the subset of [ink](https://github.com/inkle/ink) the studio needs:
//! knots, stitches, functions, choices (`*` once-only / `+` sticky, nested), gathers (`-`),
//! labels, diverts (`->`, tunnels `-> t ->`, `->->`), threads (`<-`), conditionals and
//! sequences (`{…}`, single- and multi-line), `VAR` / `CONST` / `LIST`, `~` logic, tags (`#`),
//! `INCLUDE` and comments.
//!
//! It is **not** a compiler: it builds enough structure for the graph lints in
//! [`super::check`] (unknown divert targets, unreachable knots, loose ends, unused variables)
//! and for line extraction ([`super::lines`]). Every item keeps its file and 1-based line so
//! edits (adding `#id:` tags) can be written back precisely.

use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SectionKind {
    /// Top-level content before the first knot (where the story starts).
    Root,
    Knot,
    Stitch,
    Function,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum ItemKind {
    Text,
    Choice { depth: usize, sticky: bool },
    Gather { depth: usize },
    /// `~ …` logic line.
    Logic,
    /// A line holding only tags (`# speaker:Ann`) — they belong to the next content line.
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DivertKind {
    /// `-> target` — flow leaves for good.
    Divert,
    /// `-> target ->` — tunnel call, flow comes back.
    Tunnel,
    /// `->->` — return from a tunnel (ends this flow).
    TunnelReturn,
    /// `<- target` — thread, flow continues here.
    Thread,
    /// `-> target` used as a value (`VAR x = -> knot`, `~ x = -> knot`).
    Reference,
}

impl DivertKind {
    /// Does this divert end the current flow (no fall-through to the next line)?
    pub fn terminates(self) -> bool {
        matches!(self, DivertKind::Divert | DivertKind::TunnelReturn)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Divert {
    /// `knot`, `knot.stitch`, `label`, `END`, `DONE` (empty for `->->`).
    pub target: String,
    pub kind: DivertKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub kind: ItemKind,
    pub file: String,
    /// 1-based line in `file`.
    pub line: usize,
    /// The line without comments, trimmed.
    pub raw: String,
    /// Content after the choice bullets / gather dashes / label.
    pub content: String,
    pub label: Option<String>,
    pub diverts: Vec<Divert>,
    /// Tags on this line (`#speaker:Ann` → `speaker:Ann`), trimmed.
    pub tags: Vec<String>,
    /// Inside a multi-line `{ … }` conditional / sequence block.
    pub in_block: bool,
    /// Inside a multi-line sequence (`{stopping:` / `{cycle:` / `{shuffle:` / `{once:`): every
    /// `-` branch is plain text, never a condition.
    pub in_sequence: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    /// `""` (root), `knot`, `knot.stitch`.
    pub path: String,
    pub kind: SectionKind,
    pub file: String,
    /// Header line (0 for the root).
    pub line: usize,
    pub params: Vec<String>,
    pub items: Vec<Item>,
}

impl Section {
    pub fn knot(&self) -> Option<&str> {
        match self.kind {
            SectionKind::Root => None,
            _ => Some(self.path.split('.').next().unwrap_or(&self.path)),
        }
    }

    /// Lines that run when the section is entered (tags excluded — a knot's leading tags are
    /// knot tags, not content).
    pub fn has_content(&self) -> bool {
        self.items.iter().any(|i| i.kind != ItemKind::Tag)
    }

    /// `true` for display: `root` for the top-level flow.
    pub fn display(&self) -> &str {
        if self.path.is_empty() {
            "(root)"
        } else {
            &self.path
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VarKind {
    Var,
    Const,
    List,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VarDecl {
    pub name: String,
    pub kind: VarKind,
    pub file: String,
    pub line: usize,
    pub value: String,
}

/// One compiled story: a main file plus everything it `INCLUDE`s.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Story {
    pub main_file: String,
    pub files: Vec<String>,
    pub sections: Vec<Section>,
    pub vars: Vec<VarDecl>,
    pub externals: Vec<String>,
    /// INCLUDE lines that named a file we were not given.
    pub missing_includes: Vec<(String, usize, String)>,
}

impl Story {
    pub fn section(&self, path: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.path == path)
    }

    pub fn root(&self) -> &Section {
        &self.sections[0]
    }

    pub fn functions(&self) -> impl Iterator<Item = &Section> {
        self.sections.iter().filter(|s| s.kind == SectionKind::Function)
    }

    /// Every label: full path (`knot.label`, `knot.stitch.label`, `label` at the root) →
    /// index of the section that holds it.
    pub fn labels(&self) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        for (ix, s) in self.sections.iter().enumerate() {
            for it in &s.items {
                if let Some(l) = &it.label {
                    let full = if s.path.is_empty() { l.clone() } else { format!("{}.{l}", s.path) };
                    out.insert(full, ix);
                    // a label inside a stitch is also addressable from its knot as knot.stitch.label only;
                    // a label at the top of a knot is knot.label (handled by s.path == knot)
                }
            }
        }
        out
    }
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

fn knot_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^={2,}\s*(function\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*(?:\(([^)]*)\))?\s*=*\s*$")
}

fn stitch_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^=\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?:\(([^)]*)\))?\s*$")
}

fn decl_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^(VAR|CONST|LIST)\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$")
}

fn ident_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"[A-Za-z_][A-Za-z0-9_]*")
}

/// Remove `// …` and `/* … */` comments, keeping one output line per input line. `TODO:`
/// lines are comments too. `\/` escapes are kept.
pub fn strip_comments(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut in_block = false;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let chars: Vec<char> = line.chars().collect();
        let mut s = String::new();
        let mut i = 0;
        while i < chars.len() {
            if in_block {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    in_block = false;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if chars[i] == '\\' && i + 1 < chars.len() {
                s.push(chars[i]);
                s.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
                break;
            }
            if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                in_block = true;
                i += 2;
                continue;
            }
            s.push(chars[i]);
            i += 1;
        }
        if s.trim_start().starts_with("TODO:") || s.trim_start().starts_with("TODO ") {
            s.clear();
        }
        out.push(s);
    }
    out
}

/// Net `{` minus `}` on a line (escaped braces ignored).
fn brace_delta(s: &str) -> i32 {
    let mut d = 0;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            esc = false;
            continue;
        }
        match c {
            '\\' => esc = true,
            '{' => d += 1,
            '}' => d -= 1,
            _ => {}
        }
    }
    d
}

/// Byte index of the first unescaped `#` that is not inside `{…}`.
fn tag_start(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut esc = false;
    for (i, c) in s.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        match c {
            '\\' => esc = true,
            '{' => depth += 1,
            '}' => depth -= 1,
            '#' if depth <= 0 => return Some(i),
            _ => {}
        }
    }
    None
}

/// Tags after the first unescaped `#` (each `#` starts a new tag and runs to the next `#` or
/// the end of the line).
pub fn parse_tags(s: &str) -> Vec<String> {
    let Some(start) = tag_start(s) else { return vec![] };
    s[start..]
        .split('#')
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}

/// The content of a line without its tags.
pub fn without_tags(s: &str) -> &str {
    match tag_start(s) {
        Some(i) => &s[..i],
        None => s,
    }
}

fn read_target(chars: &[char], mut i: usize) -> (String, usize, String) {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    let start = i;
    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
        i += 1;
    }
    let target: String = chars[start..i].iter().collect();
    // divert arguments `-> knot(x, -> other)`: skip the balanced parentheses
    let mut j = i;
    while j < chars.len() && chars[j] == ' ' {
        j += 1;
    }
    let mut args = String::new();
    if j < chars.len() && chars[j] == '(' && !target.is_empty() {
        let open = j;
        let mut depth = 0;
        while j < chars.len() {
            match chars[j] {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        args = chars[open..j].iter().collect();
        i = j;
    }
    (target.trim_end_matches('.').to_owned(), i, args)
}

/// All diverts / tunnels / threads in a line of content. `value_context`: the line assigns a
/// divert target as a value (`VAR x = -> k`, `~ x = -> k`).
pub fn parse_diverts(s: &str, value_context: bool) -> Vec<Divert> {
    let chars: Vec<char> = without_tags(s).chars().collect();
    let mut out: Vec<Divert> = vec![];
    let mut i = 0;
    while i + 1 < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == '<' && chars[i + 1] == '-' && chars.get(i + 2) != Some(&'>') {
            let (t, j, args) = read_target(&chars, i + 2);
            if !t.is_empty() {
                out.push(Divert { target: t, kind: DivertKind::Thread });
                out.extend(parse_diverts(&args, true));
            }
            i = j.max(i + 2);
            continue;
        }
        if chars[i] == '-' && chars[i + 1] == '>' {
            // `->->` tunnel return
            if chars.get(i + 2) == Some(&'-') && chars.get(i + 3) == Some(&'>') {
                out.push(Divert { target: String::new(), kind: DivertKind::TunnelReturn });
                i += 4;
                continue;
            }
            let (t, j, args) = read_target(&chars, i + 2);
            if t.is_empty() {
                // a bare `->` closing a tunnel call (`-> t ->`) was handled with the target before it
                i += 2;
                continue;
            }
            // followed by another `->` → tunnel call
            let mut k = j;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            let tunnel = k + 1 < chars.len() && chars[k] == '-' && chars[k + 1] == '>' && !(chars.get(k + 2) == Some(&'-') && chars.get(k + 3) == Some(&'>'));
            let kind = if value_context {
                DivertKind::Reference
            } else if tunnel {
                DivertKind::Tunnel
            } else {
                DivertKind::Divert
            };
            out.push(Divert { target: t, kind });
            // divert-typed arguments (`-> fight(-> lose)`) reference their targets
            out.extend(parse_diverts(&args, true));
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

/// Text inside every `{…}` (outermost level), for identifier scans.
pub fn brace_regions(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut depth = 0;
    let mut cur = String::new();
    let mut esc = false;
    for c in s.chars() {
        if esc {
            esc = false;
            if depth > 0 {
                cur.push(c);
            }
            continue;
        }
        match c {
            '\\' => esc = true,
            '{' => {
                if depth > 0 {
                    cur.push(c);
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(std::mem::take(&mut cur));
                } else {
                    cur.push(c);
                }
            }
            _ if depth > 0 => cur.push(c),
            _ => {}
        }
    }
    if depth > 0 && !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Identifiers a line reads as logic (inside `{…}`, `~` lines, divert arguments).
pub fn logic_identifiers(item: &Item) -> BTreeSet<String> {
    let mut text = String::new();
    if item.kind == ItemKind::Logic || item.in_block {
        text.push_str(&item.raw);
        text.push(' ');
    }
    for r in brace_regions(&item.raw) {
        text.push_str(&r);
        text.push(' ');
    }
    // divert arguments: -> knot(a, b)
    if let Some(p) = item.raw.find("->") {
        if let Some(open) = item.raw[p..].find('(') {
            text.push_str(&item.raw[p + open..]);
        }
    }
    ident_re().find_iter(&text).map(|m| m.as_str().to_owned()).collect()
}

fn split_label(s: &str) -> (Option<String>, &str) {
    let t = s.trim_start();
    if let Some(rest) = t.strip_prefix('(') {
        if let Some(end) = rest.find(')') {
            let name = rest[..end].trim();
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return (Some(name.to_owned()), &rest[end + 1..]);
            }
        }
    }
    (None, t)
}

/// `* * (label) {cond} text` → (depth, sticky, rest)
fn choice_marker(s: &str) -> Option<(usize, bool, &str)> {
    let mut depth = 0;
    let mut sticky = false;
    let mut rest = s;
    loop {
        let t = rest.trim_start();
        if let Some(r) = t.strip_prefix('*') {
            depth += 1;
            rest = r;
        } else if let Some(r) = t.strip_prefix('+') {
            depth += 1;
            sticky = true;
            rest = r;
        } else {
            break;
        }
    }
    (depth > 0).then_some((depth, sticky, rest))
}

/// `- - (label) text` → (depth, rest). `->` is a divert, not a gather.
fn gather_marker(s: &str) -> Option<(usize, &str)> {
    let mut depth = 0;
    let mut rest = s;
    loop {
        let t = rest.trim_start();
        if t.starts_with("->") {
            break;
        }
        if let Some(r) = t.strip_prefix('-') {
            depth += 1;
            rest = r;
        } else {
            break;
        }
    }
    (depth > 0).then_some((depth, rest))
}

fn params(p: Option<&str>) -> Vec<String> {
    p.map(|p| {
        p.split(',')
            .map(|x| x.trim().trim_start_matches("ref ").trim_start_matches("->").trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

struct FileParse {
    root_items: Vec<Item>,
    sections: Vec<Section>,
    vars: Vec<VarDecl>,
    externals: Vec<String>,
    includes: Vec<(usize, String)>,
}

fn parse_file(file: &str, text: &str) -> FileParse {
    let mut fp = FileParse { root_items: vec![], sections: vec![], vars: vec![], externals: vec![], includes: vec![] };
    let mut cur: Option<usize> = None; // index into fp.sections; None = root
    let mut knot: Option<String> = None;
    // open multi-line blocks: true = sequence
    let mut blocks: Vec<bool> = vec![];
    for (ix, line) in strip_comments(text).iter().enumerate() {
        let n = ix + 1;
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let in_block = !blocks.is_empty();
        let in_sequence = blocks.last().copied().unwrap_or(false);
        let delta = brace_delta(t);
        if delta > 0 {
            let opener = t.rsplit_once('{').map(|(_, r)| r.trim_start()).unwrap_or("");
            let seq = ["stopping:", "cycle:", "shuffle", "once:"].iter().any(|k| opener.starts_with(k));
            for _ in 0..delta {
                blocks.push(seq);
            }
        } else {
            for _ in 0..(-delta) {
                blocks.pop();
            }
        }
        if !in_block {
            if let Some(rest) = t.strip_prefix("INCLUDE ") {
                fp.includes.push((n, rest.trim().to_owned()));
                continue;
            }
            if let Some(c) = decl_re().captures(t) {
                let kind = match &c[1] {
                    "VAR" => VarKind::Var,
                    "CONST" => VarKind::Const,
                    _ => VarKind::List,
                };
                let value = c[3].trim().to_owned();
                // `VAR x = -> knot` references the knot
                let diverts = parse_diverts(&value, true);
                if !diverts.is_empty() {
                    fp.root_items.push(Item { kind: ItemKind::Logic, file: file.into(), line: n, raw: t.into(), content: String::new(), label: None, diverts, tags: vec![], in_block: false, in_sequence: false });
                }
                fp.vars.push(VarDecl { name: c[2].to_owned(), kind, file: file.into(), line: n, value });
                continue;
            }
            if let Some(rest) = t.strip_prefix("EXTERNAL ") {
                if let Some(m) = ident_re().find(rest) {
                    fp.externals.push(m.as_str().to_owned());
                }
                continue;
            }
            if t.starts_with("==") {
                if let Some(c) = knot_re().captures(t) {
                    let name = c[2].to_owned();
                    let kind = if c.get(1).is_some() { SectionKind::Function } else { SectionKind::Knot };
                    fp.sections.push(Section { path: name.clone(), kind, file: file.into(), line: n, params: params(c.get(3).map(|m| m.as_str())), items: vec![] });
                    cur = Some(fp.sections.len() - 1);
                    knot = Some(name);
                    continue;
                }
            } else if t.starts_with('=') {
                if let (Some(c), Some(k)) = (stitch_re().captures(t), knot.clone()) {
                    fp.sections.push(Section { path: format!("{k}.{}", &c[1]), kind: SectionKind::Stitch, file: file.into(), line: n, params: params(c.get(2).map(|m| m.as_str())), items: vec![] });
                    cur = Some(fp.sections.len() - 1);
                    continue;
                }
            }
        }
        let item = classify(file, n, t, in_block, in_sequence);
        match cur {
            Some(i) => fp.sections[i].items.push(item),
            None => fp.root_items.push(item),
        }
    }
    fp
}

fn classify(file: &str, n: usize, t: &str, in_block: bool, in_sequence: bool) -> Item {
    let mk = |kind: ItemKind, content: &str, label: Option<String>, value_ctx: bool| Item {
        kind,
        file: file.into(),
        line: n,
        raw: t.into(),
        content: content.trim().to_owned(),
        label,
        diverts: parse_diverts(content, value_ctx),
        tags: parse_tags(content),
        in_block,
        in_sequence,
    };
    if let Some(rest) = t.strip_prefix('~') {
        let value_ctx = rest.contains('=') && rest.split('=').nth(1).map(|v| v.trim_start().starts_with("->")).unwrap_or(false);
        return mk(ItemKind::Logic, rest, None, value_ctx);
    }
    if t.starts_with('#') {
        return mk(ItemKind::Tag, t, None, false);
    }
    if let Some((depth, sticky, rest)) = choice_marker(t) {
        let (label, rest) = split_label(rest);
        return mk(ItemKind::Choice { depth, sticky }, rest, label, false);
    }
    if !in_block {
        if let Some((depth, rest)) = gather_marker(t) {
            let (label, rest) = split_label(rest);
            return mk(ItemKind::Gather { depth }, rest, label, false);
        }
    }
    mk(ItemKind::Text, t, None, false)
}

/// Resolve `INCLUDE`d paths relative to the including file (`/`-separated project paths).
fn resolve_include(from: &str, inc: &str) -> String {
    let dir = from.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut parts: Vec<&str> = if dir.is_empty() { vec![] } else { dir.split('/').collect() };
    let inc = inc.replace('\\', "/");
    for p in inc.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    parts.join("/")
}

/// Parse a set of `.ink` files (project-relative path, text) into stories: one per main file
/// (a file no other file includes). Included files are folded into their main file's story.
pub fn parse_stories(files: &[(String, String)]) -> Vec<Story> {
    let parsed: BTreeMap<&str, FileParse> = files.iter().map(|(p, t)| (p.as_str(), parse_file(p, t))).collect();
    let mut included: BTreeSet<String> = BTreeSet::new();
    for (p, fp) in &parsed {
        for (_, inc) in &fp.includes {
            included.insert(resolve_include(p, inc));
        }
    }
    let mut mains: Vec<&str> = parsed.keys().copied().filter(|p| !included.contains(*p)).collect();
    if mains.is_empty() {
        // include cycle: analyse every file on its own
        mains = parsed.keys().copied().collect();
    }
    let mut stories = vec![];
    for main in mains {
        let mut story = Story { main_file: main.to_owned(), ..Default::default() };
        let mut root = Section { path: String::new(), kind: SectionKind::Root, file: main.to_owned(), line: 0, params: vec![], items: vec![] };
        let mut queue = vec![main.to_owned()];
        let mut seen = BTreeSet::new();
        while let Some(f) = queue.pop() {
            if !seen.insert(f.clone()) {
                continue;
            }
            let Some(fp) = parsed.get(f.as_str()) else { continue };
            story.files.push(f.clone());
            root.items.extend(fp.root_items.iter().cloned());
            story.sections.extend(fp.sections.iter().cloned());
            story.vars.extend(fp.vars.iter().cloned());
            story.externals.extend(fp.externals.iter().cloned());
            for (line, inc) in fp.includes.iter().rev() {
                let r = resolve_include(&f, inc);
                if parsed.contains_key(r.as_str()) {
                    queue.push(r);
                } else {
                    story.missing_includes.push((f.clone(), *line, inc.clone()));
                }
            }
        }
        story.sections.insert(0, root);
        stories.push(story);
    }
    stories
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diverts_tunnels_threads() {
        let d = parse_diverts("Hello -> knot.stitch", false);
        assert_eq!(d, vec![Divert { target: "knot.stitch".into(), kind: DivertKind::Divert }]);
        let d = parse_diverts("-> tunnel -> after", false);
        assert_eq!(d.iter().map(|x| (x.target.as_str(), x.kind)).collect::<Vec<_>>(), vec![("tunnel", DivertKind::Tunnel), ("after", DivertKind::Divert)]);
        let d = parse_diverts("-> fight(3, -> lose) ->", false);
        assert_eq!(d[0].kind, DivertKind::Tunnel);
        assert_eq!(d[0].target, "fight");
        assert_eq!(parse_diverts("->->", false)[0].kind, DivertKind::TunnelReturn);
        assert_eq!(parse_diverts("<- chatter", false)[0], Divert { target: "chatter".into(), kind: DivertKind::Thread });
        assert!(parse_diverts("I like \\-> arrows", false).is_empty());
        assert_eq!(parse_diverts("-> END", false)[0].target, "END");
        // a tag runs to the end of the line, so a divert after it is part of the tag
        assert_eq!(parse_diverts("Bye. #sad -> END", false).len(), 0);
        // divert-typed arguments are references
        let d = parse_diverts("-> fight(-> lose)", false);
        assert_eq!(d.iter().map(|x| (x.target.as_str(), x.kind)).collect::<Vec<_>>(), vec![("fight", DivertKind::Divert), ("lose", DivertKind::Reference)]);
    }

    #[test]
    fn tags_and_comments() {
        assert_eq!(parse_tags("Hi there. #speaker:Ann # id:intro_1"), vec!["speaker:Ann", "id:intro_1"]);
        assert_eq!(parse_tags("{x: #notatag} text"), Vec::<String>::new());
        let lines = strip_comments("a // c\nb /* x\ny */ c\nTODO: later\nhttp:\\/\\/x");
        assert_eq!(lines, vec!["a ", "b ", " c", "", "http:\\/\\/x"]);
    }

    #[test]
    fn markers() {
        assert_eq!(choice_marker("* * (lbl) {x} Hi").map(|(d, s, _)| (d, s)), Some((2, false)));
        assert_eq!(choice_marker("+ Again").map(|(d, s, _)| (d, s)), Some((1, true)));
        assert_eq!(gather_marker("- - (back) ok").map(|(d, _)| d), Some(2));
        assert!(gather_marker("-> knot").is_none());
        assert_eq!(gather_marker("- -> knot").map(|(d, r)| (d, r.trim())), Some((1, "-> knot")));
        assert_eq!(split_label("(lbl) text"), (Some("lbl".into()), " text"));
    }

    #[test]
    fn parses_structure_and_includes() {
        let main = "INCLUDE chapters/one.ink\nVAR gold = 0\nVAR next = -> one\n-> start\n=== start ===\nHi. #speaker:Ann\n* [Go] -> one\n* (stay) Stay.\n- -> END\n=== function add(a, b) ===\n~ return a + b\n";
        let one = "=== one ===\n= intro\nWelcome. \n{ gold > 0:\n  - Rich! -> END\n  - else: Poor.\n}\n-> END\n";
        let stories = parse_stories(&[("Assets/main.ink".into(), main.into()), ("Assets/chapters/one.ink".into(), one.into())]);
        assert_eq!(stories.len(), 1, "one.ink is included, not a story of its own");
        let s = &stories[0];
        assert_eq!(s.files, vec!["Assets/main.ink", "Assets/chapters/one.ink"]);
        let paths: Vec<&str> = s.sections.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(paths, vec!["", "start", "add", "one", "one.intro"]);
        assert_eq!(s.section("add").unwrap().kind, SectionKind::Function);
        assert_eq!(s.section("add").unwrap().params, vec!["a", "b"]);
        assert_eq!(s.vars.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), vec!["gold", "next"]);
        // VAR next = -> one is a reference from the root
        assert!(s.root().items.iter().any(|i| i.diverts.iter().any(|d| d.target == "one" && d.kind == DivertKind::Reference)));
        let start = s.section("start").unwrap();
        assert_eq!(start.items[0].tags, vec!["speaker:Ann"]);
        assert_eq!(start.items[1].kind, ItemKind::Choice { depth: 1, sticky: false });
        assert_eq!(start.items[2].label.as_deref(), Some("stay"));
        assert_eq!(start.items[3].kind, ItemKind::Gather { depth: 1 });
        assert_eq!(s.labels().get("start.stay"), Some(&1));
        // lines inside the multi-line conditional are not gathers
        let intro = s.section("one.intro").unwrap();
        assert!(intro.items.iter().filter(|i| i.in_block).all(|i| i.kind == ItemKind::Text));
        assert_eq!(intro.items.iter().filter(|i| i.in_block).count(), 3);
        assert!(intro.items.iter().all(|i| !i.in_sequence));
        let seq = parse_stories(&[("s.ink".into(), "{stopping:\n - First.\n - Second.\n}\n-> END\n".into())]);
        assert!(seq[0].root().items.iter().filter(|i| i.in_block && i.raw.starts_with('-')).all(|i| i.in_sequence));
        assert!(!s.section("one").unwrap().has_content());
    }

    #[test]
    fn missing_include_and_relative_paths() {
        assert_eq!(resolve_include("Assets/N/main.ink", "../Shared/x.ink"), "Assets/Shared/x.ink");
        let s = parse_stories(&[("a.ink".into(), "INCLUDE nope.ink\nHi -> END\n".into())]);
        assert_eq!(s[0].missing_includes.len(), 1);
    }
}
