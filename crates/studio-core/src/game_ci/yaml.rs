//! A tiny YAML tree + emitter for the generated GitHub Actions workflows, and a parser for the
//! exact subset the emitter produces (block maps, block sequences, plain / single-quoted
//! scalars, `|` literal blocks, `#` comments). The parser exists so tests can prove every
//! generated file is well-formed and round-trips to the same tree.

use anyhow::{bail, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum Y {
    /// A scalar string (quoted by the emitter when YAML would read it as something else).
    Str(String),
    Bool(bool),
    Int(i64),
    /// `|` literal block (shell scripts).
    Block(String),
    Seq(Vec<Y>),
    Map(Vec<(String, Y)>),
    /// A scalar with a trailing `# comment` (pinned action tags).
    Commented(Box<Y>, String),
}

pub fn s(v: impl Into<String>) -> Y {
    Y::Str(v.into())
}

pub fn map(entries: Vec<(&str, Y)>) -> Y {
    Y::Map(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub fn seq(items: Vec<Y>) -> Y {
    Y::Seq(items)
}

impl Y {
    /// Look up a key in a map (tests / generator helpers).
    pub fn get(&self, key: &str) -> Option<&Y> {
        match self {
            Y::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            Y::Commented(v, _) => v.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Y::Str(s) | Y::Block(s) => Some(s),
            Y::Commented(v, _) => v.as_str(),
            _ => None,
        }
    }

    pub fn as_seq(&self) -> Option<&[Y]> {
        match self {
            Y::Seq(v) => Some(v),
            _ => None,
        }
    }

    /// Every value in the tree (depth-first), for "find all `uses:`"-style checks.
    pub fn walk<'a>(&'a self, out: &mut Vec<(&'a str, &'a Y)>) {
        match self {
            Y::Map(m) => {
                for (k, v) in m {
                    out.push((k.as_str(), v));
                    v.walk(out);
                }
            }
            Y::Seq(v) => v.iter().for_each(|x| x.walk(out)),
            Y::Commented(v, _) => v.walk(out),
            _ => {}
        }
    }

    /// The tree as the parser sees it: scalars become strings, comments disappear.
    pub fn normalized(&self) -> Y {
        match self {
            Y::Str(s) => Y::Str(s.clone()),
            Y::Bool(b) => Y::Str(b.to_string()),
            Y::Int(i) => Y::Str(i.to_string()),
            Y::Block(b) => Y::Str(if b.ends_with('\n') { b.clone() } else { format!("{b}\n") }),
            Y::Seq(v) => Y::Seq(v.iter().map(Y::normalized).collect()),
            Y::Map(m) => Y::Map(m.iter().map(|(k, v)| (k.clone(), v.normalized())).collect()),
            Y::Commented(v, _) => v.normalized(),
        }
    }
}

fn needs_quotes(s: &str) -> bool {
    if s.is_empty() || s.trim() != s {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if ["true", "false", "yes", "no", "on", "off", "null", "~", "y", "n"].contains(&lower.as_str()) {
        return true;
    }
    if s.parse::<f64>().is_ok() || s.starts_with("0x") {
        return true;
    }
    let first = s.chars().next().unwrap();
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        // `${{ … }}` expressions start with `$` and are fine plain
        return true;
    }
    s.contains(": ") || s.contains(" #") || s.ends_with(':') || s.contains('\n') || s.contains('\t')
}

fn scalar(s: &str) -> String {
    if needs_quotes(s) {
        format!("'{}'", s.replace('\'', "''"))
    } else {
        s.to_owned()
    }
}

fn key(k: &str) -> String {
    // workflow keys are identifiers (`on`, `runs-on`, `targetPlatform`); quote anything else
    if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        k.to_owned()
    } else {
        scalar(k)
    }
}

fn inline(v: &Y) -> Option<String> {
    match v {
        Y::Str(s) => Some(scalar(s)),
        Y::Bool(b) => Some(b.to_string()),
        Y::Int(i) => Some(i.to_string()),
        Y::Commented(v, c) => inline(v).map(|x| format!("{x} # {c}")),
        Y::Seq(v) if v.is_empty() => Some("[]".into()),
        Y::Map(m) if m.is_empty() => Some("{}".into()),
        _ => None,
    }
}

fn emit_value(out: &mut String, v: &Y, indent: usize) {
    let pad = " ".repeat(indent);
    match v {
        Y::Map(m) => {
            for (k, v) in m {
                emit_entry(out, &pad, k, v, indent);
            }
        }
        Y::Seq(items) => {
            for it in items {
                match it {
                    Y::Map(m) if !m.is_empty() => {
                        // first entry on the dash line, the rest aligned under it
                        let mut first = true;
                        for (k, v) in m {
                            let lead = if first { format!("{pad}- ") } else { format!("{pad}  ") };
                            first = false;
                            emit_entry(out, &lead, k, v, indent + 2);
                        }
                    }
                    other => match inline(other) {
                        Some(x) => out.push_str(&format!("{pad}- {x}\n")),
                        None => {
                            out.push_str(&format!("{pad}-\n"));
                            emit_value(out, other, indent + 2);
                        }
                    },
                }
            }
        }
        other => {
            if let Some(x) = inline(other) {
                out.push_str(&format!("{pad}{x}\n"));
            }
        }
    }
}

fn emit_entry(out: &mut String, lead: &str, k: &str, v: &Y, indent: usize) {
    match v {
        Y::Block(text) => {
            out.push_str(&format!("{lead}{}: |\n", key(k)));
            let pad = " ".repeat(indent + 2);
            for line in text.trim_end_matches('\n').lines() {
                if line.is_empty() {
                    out.push('\n');
                } else {
                    out.push_str(&format!("{pad}{line}\n"));
                }
            }
        }
        other => match inline(other) {
            Some(x) => out.push_str(&format!("{lead}{}: {x}\n", key(k))),
            None => {
                out.push_str(&format!("{lead}{}:\n", key(k)));
                emit_value(out, other, indent + 2);
            }
        },
    }
}

/// Render a document; `header` lines become `# …` comments at the top.
pub fn emit(header: &[String], doc: &Y) -> String {
    let mut out = String::new();
    for h in header {
        if h.is_empty() {
            out.push_str("#\n");
        } else {
            out.push_str(&format!("# {h}\n"));
        }
    }
    if !header.is_empty() {
        out.push('\n');
    }
    // blank line between top-level keys for readability
    if let Y::Map(m) = doc {
        for (i, (k, v)) in m.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            emit_entry(&mut out, "", k, v, 0);
        }
    } else {
        emit_value(&mut out, doc, 0);
    }
    out
}

// ------------------------------------------------------------------ parser (subset)

struct Line {
    indent: usize,
    text: String,
    raw: String,
}

fn strip_comment(s: &str) -> String {
    let mut in_q = false;
    let b: Vec<char> = s.chars().collect();
    for i in 0..b.len() {
        match b[i] {
            '\'' => in_q = !in_q,
            '#' if !in_q && (i == 0 || b[i - 1] == ' ') => return s[..s.char_indices().nth(i).map(|(p, _)| p).unwrap_or(s.len())].trim_end().to_owned(),
            _ => {}
        }
    }
    s.trim_end().to_owned()
}

fn unquote(s: &str) -> Result<String> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('\'') {
        let Some(inner) = inner.strip_suffix('\'') else { bail!("unterminated quoted scalar `{s}`") };
        return Ok(inner.replace("''", "'"));
    }
    if s.starts_with('"') {
        bail!("double-quoted scalars are not emitted: `{s}`");
    }
    Ok(s.to_owned())
}

/// Split `key: value` (value may be empty). Keys may be single-quoted.
fn split_key(t: &str) -> Option<(String, String)> {
    if let Some(rest) = t.strip_prefix('\'') {
        let end = rest.find("':")?;
        let k = rest[..end].replace("''", "'");
        let v = rest[end + 2..].trim().to_owned();
        return Some((k, v));
    }
    let idx = t.find(": ").or_else(|| t.strip_suffix(':').map(|x| x.len()))?;
    let k = &t[..idx];
    if k.is_empty() || k.contains(' ') && !k.starts_with('$') {
        return None;
    }
    let v = t.get(idx + 1..).unwrap_or("").trim().to_owned();
    Some((k.to_owned(), v))
}

pub fn parse(text: &str) -> Result<Y> {
    if text.contains('\t') {
        bail!("tab character in YAML");
    }
    let mut lines = vec![];
    for raw in text.lines() {
        let t = raw.trim_start();
        let indent = raw.len() - t.len();
        lines.push(Line { indent, text: if t.starts_with('#') { String::new() } else { strip_comment(t) }, raw: raw.to_owned() });
    }
    let mut i = 0;
    let doc = parse_block(&lines, &mut i, 0)?;
    while i < lines.len() {
        if !lines[i].text.is_empty() {
            bail!("unexpected content at line {}: `{}`", i + 1, lines[i].raw);
        }
        i += 1;
    }
    Ok(doc)
}

fn skip_blank(lines: &[Line], i: &mut usize) {
    while *i < lines.len() && lines[*i].text.is_empty() {
        *i += 1;
    }
}

fn parse_block(lines: &[Line], i: &mut usize, indent: usize) -> Result<Y> {
    skip_blank(lines, i);
    if *i >= lines.len() {
        return Ok(Y::Map(vec![]));
    }
    if lines[*i].indent != indent {
        bail!("line {}: expected indent {indent}, got {}", *i + 1, lines[*i].indent);
    }
    if lines[*i].text == "-" || lines[*i].text.starts_with("- ") {
        parse_seq(lines, i, indent)
    } else {
        parse_map(lines, i, indent, None)
    }
}

fn parse_value(lines: &[Line], i: &mut usize, v: &str, indent: usize) -> Result<Y> {
    if v == "|" {
        let mut out = String::new();
        let mut j = *i;
        let mut block_indent = None;
        while j < lines.len() {
            let l = &lines[j];
            if l.raw.trim().is_empty() {
                out.push('\n');
                j += 1;
                continue;
            }
            if l.indent <= indent {
                break;
            }
            let bi = *block_indent.get_or_insert(l.indent);
            out.push_str(&l.raw[bi.min(l.raw.len())..]);
            out.push('\n');
            j += 1;
        }
        *i = j;
        let trimmed = out.trim_end_matches('\n');
        return Ok(Y::Str(format!("{trimmed}\n")));
    }
    if v == "[]" {
        return Ok(Y::Seq(vec![]));
    }
    if v == "{}" {
        return Ok(Y::Map(vec![]));
    }
    if v.starts_with('[') || v.starts_with('{') {
        bail!("flow collections are not emitted: `{v}`");
    }
    if v.is_empty() {
        skip_blank(lines, i);
        if *i < lines.len() && lines[*i].indent > indent {
            let ni = lines[*i].indent;
            return parse_block(lines, i, ni);
        }
        // `key:` followed by a sequence at the same indent is valid YAML for maps in sequences;
        // our emitter always indents nested blocks, so treat it as an empty value.
        return Ok(Y::Str(String::new()));
    }
    Ok(Y::Str(unquote(v)?))
}

fn parse_map(lines: &[Line], i: &mut usize, indent: usize, first: Option<(String, String)>) -> Result<Y> {
    let mut m: Vec<(String, Y)> = vec![];
    if let Some((k, v)) = first {
        let y = parse_value(lines, i, &v, indent)?;
        m.push((k, y));
    }
    loop {
        skip_blank(lines, i);
        if *i >= lines.len() || lines[*i].indent < indent {
            break;
        }
        if lines[*i].indent > indent {
            bail!("line {}: unexpected indent", *i + 1);
        }
        let t = lines[*i].text.clone();
        if t.starts_with("- ") || t == "-" {
            break;
        }
        let Some((k, v)) = split_key(&t) else { bail!("line {}: expected `key: value`, got `{t}`", *i + 1) };
        if m.iter().any(|(e, _)| *e == k) {
            bail!("line {}: duplicate key `{k}`", *i + 1);
        }
        *i += 1;
        let y = parse_value(lines, i, &v, indent)?;
        m.push((k, y));
    }
    Ok(Y::Map(m))
}

fn parse_seq(lines: &[Line], i: &mut usize, indent: usize) -> Result<Y> {
    let mut items = vec![];
    loop {
        skip_blank(lines, i);
        if *i >= lines.len() || lines[*i].indent != indent {
            break;
        }
        let t = lines[*i].text.clone();
        let Some(rest) = t.strip_prefix("- ").or(if t == "-" { Some("") } else { None }) else { break };
        let rest = rest.trim().to_owned();
        *i += 1;
        if rest.is_empty() {
            skip_blank(lines, i);
            let ni = lines.get(*i).map(|l| l.indent).unwrap_or(0);
            if ni <= indent {
                bail!("line {}: empty sequence item", *i);
            }
            items.push(parse_block(lines, i, ni)?);
        } else if !rest.starts_with('\'') && split_key(&rest).is_some() || rest.starts_with('\'') && rest.contains("':") {
            let kv = split_key(&rest).unwrap();
            items.push(parse_map(lines, i, indent + 2, Some(kv))?);
        } else {
            items.push(Y::Str(unquote(&rest)?));
        }
    }
    Ok(Y::Seq(items))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_rules() {
        for (v, quoted) in [
            ("on", true),
            ("true", true),
            ("1.5", true),
            ("", true),
            ("v*", false),
            ("*.md", true),
            ("ubuntu-latest", false),
            ("${{ secrets.X }}", false),
            ("a: b", true),
            ("it's", false),
            ("x #y", true),
            ("Library-", false),
        ] {
            assert_eq!(needs_quotes(v), quoted, "{v}");
        }
        assert_eq!(scalar("it's: here"), "'it''s: here'");
    }

    #[test]
    fn round_trip() {
        let doc = map(vec![
            ("name", s("Game CI")),
            ("on", map(vec![("push", map(vec![("branches", seq(vec![s("main"), s("release/*")]))])), ("pull_request", map(vec![]))])),
            ("permissions", map(vec![("contents", s("read"))])),
            (
                "jobs",
                map(vec![(
                    "build",
                    map(vec![
                        ("runs-on", s("${{ matrix.os }}")),
                        ("strategy", map(vec![("fail-fast", Y::Bool(false)), ("matrix", map(vec![("include", seq(vec![map(vec![("targetPlatform", s("WebGL")), ("os", s("ubuntu-latest"))])]))]))])),
                        (
                            "steps",
                            seq(vec![
                                map(vec![("uses", Y::Commented(Box::new(s("actions/checkout@abc")), "v6.1.0".into())), ("with", map(vec![("lfs", Y::Bool(true)), ("fetch-depth", Y::Int(0))]))]),
                                map(vec![("name", s("Script: run")), ("run", Y::Block("set -e\necho 'hi' # not a comment\n\nexit 0".into()))]),
                            ]),
                        ),
                    ]),
                )]),
            ),
        ]);
        let text = emit(&["Generated".into(), String::new(), "by the studio".into()], &doc);
        let back = parse(&text).unwrap_or_else(|e| panic!("{e:#}\n{text}"));
        assert_eq!(back, doc.normalized(), "{text}");
        assert!(text.contains("uses: actions/checkout@abc # v6.1.0"), "{text}");
        assert!(text.contains("name: 'Script: run'"), "{text}");
        assert!(text.contains("  pull_request: {}"), "{text}");
    }

    #[test]
    fn parser_rejects_bad_input() {
        assert!(parse("a: 1\n\tb: 2\n").is_err());
        assert!(parse("a: 1\na: 2\n").is_err());
        assert!(parse("a:\n   - x\n  - y\n").is_err());
        assert!(parse("a: [x, y]\n").is_err());
    }
}
