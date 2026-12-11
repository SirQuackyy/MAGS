//! Living design doc: `Docs/GDD.md` as the canonical game design document.
//!
//! * **Stable section ids** — a heading may carry a Pandoc-style anchor (`## Combat {#combat}`) or
//!   an HTML comment (`## Combat <!-- id: combat -->`); without one the id is the slug of the title
//!   (leading numbering like `3.` is dropped, duplicates get `-2`, `-3`). [`pin_ids`] writes
//!   anchors into the file so renaming a heading keeps its links.
//! * **Links** — sections ↔ features (ideas; filled from the blueprint's `gddSections`) and backlog
//!   items, in the `gdd_links` table; after a feature is merged its sections are marked
//!   *possibly stale* (`gdd_stale`) until the doc is updated or the mark is cleared.
//! * **Consistency check** — a read-only Ideation turn compares each section's claims against the
//!   implementation and returns mismatches ([`consistency_schema`]); each becomes a reviewable
//!   finding (`gdd_findings`): *Update doc* applies its patch ([`apply_patch`]), *Create backlog
//!   task* queues the fix, *Dismiss* closes it.
//!
//! Tables are created lazily (`CREATE TABLE IF NOT EXISTS`) so this module needs no schema
//! migration in `db.rs`.

use crate::blueprint::{strict_object, FeatureBlueprint};
use crate::db::{now_ms, Db};
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Project-relative path of the design doc.
pub const GDD_REL: &str = "Docs/GDD.md";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS gdd_links (
    section_id TEXT NOT NULL, kind TEXT NOT NULL, target TEXT NOT NULL, created_ms INTEGER NOT NULL,
    PRIMARY KEY (section_id, kind, target)
);
CREATE TABLE IF NOT EXISTS gdd_stale (section_id TEXT PRIMARY KEY, since_ms INTEGER NOT NULL, reason TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS gdd_findings (
    id INTEGER PRIMARY KEY AUTOINCREMENT, run_ms INTEGER NOT NULL, section_id TEXT NOT NULL,
    claim TEXT NOT NULL, evidence TEXT NOT NULL, suggestion TEXT NOT NULL,
    patch_find TEXT NOT NULL DEFAULT '', patch_replace TEXT NOT NULL DEFAULT '',
    task_title TEXT NOT NULL DEFAULT '', task_detail TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'open', note TEXT, decided_ms INTEGER
);
"#;

fn ensure(db: &Db) -> Result<()> {
    db.with(|c| c.execute_batch(SCHEMA))
}

pub fn gdd_path(root: &Path) -> PathBuf {
    root.join(GDD_REL)
}

// ------------------------------------------------------------------ parsing

/// One heading of the design doc and the text under it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    pub id: String,
    /// Heading text without the anchor.
    pub title: String,
    pub level: u8,
    /// 0-based line of the heading.
    pub line: usize,
    /// Exclusive end of the section's own text (next heading of any level).
    pub body_end: usize,
    /// Exclusive end including subsections (next heading of the same or a higher level).
    pub end: usize,
    /// Own text (between the heading and the next heading), trimmed.
    pub body: String,
    pub parent: Option<String>,
    /// The id comes from an explicit anchor in the file (survives heading renames).
    pub anchored: bool,
}

/// The parsed design doc.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct GddDoc {
    pub text: String,
    pub sections: Vec<Section>,
}

impl GddDoc {
    pub fn section(&self, id: &str) -> Option<&Section> {
        let id = normalize_id(id);
        self.sections.iter().find(|s| s.id == id)
    }
    pub fn ids(&self) -> BTreeSet<String> {
        self.sections.iter().map(|s| s.id.clone()).collect()
    }
    /// Section text including its subsections (for prompts).
    pub fn full_text(&self, id: &str) -> Option<String> {
        let s = self.section(id)?;
        let lines: Vec<&str> = self.text.lines().collect();
        Some(lines[s.line..s.end.min(lines.len())].join("\n"))
    }
}

/// `#combat`, ` Combat ` → `combat`.
pub fn normalize_id(id: &str) -> String {
    id.trim().trim_start_matches('#').trim().to_ascii_lowercase()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Slug of a heading: lowercase ASCII words joined by `-`, leading numbering (`3.`, `2.1`) dropped.
pub fn slug(title: &str) -> String {
    let t = title.trim();
    let t = t.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')');
    let mut out = String::new();
    for ch in t.chars().flat_map(|c| c.to_lowercase()) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let s = out.trim_matches('-');
    let s: String = s.chars().take(48).collect();
    let s = s.trim_end_matches('-').to_owned();
    if s.is_empty() { "section".into() } else { s }
}

/// `(level, title, explicit id)` of an ATX heading line.
fn parse_heading(line: &str) -> Option<(u8, String, Option<String>)> {
    let t = line.trim_end();
    let hashes = t.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 || t.len() == hashes || !t[hashes..].starts_with(' ') {
        return None;
    }
    let mut text = t[hashes..].trim().trim_end_matches('#').trim_end().to_owned();
    let mut id = None;
    if let Some(open) = text.rfind("{#") {
        if text.ends_with('}') {
            let cand = normalize_id(&text[open + 2..text.len() - 1]);
            if valid_id(&cand) {
                id = Some(cand);
                text = text[..open].trim_end().to_owned();
            }
        }
    }
    if id.is_none() {
        if let (Some(a), true) = (text.find("<!--"), text.ends_with("-->")) {
            let inner = text[a + 4..text.len() - 3].trim();
            if let Some(v) = inner.strip_prefix("id:") {
                let cand = normalize_id(v);
                if valid_id(&cand) {
                    id = Some(cand);
                    text = text[..a].trim_end().to_owned();
                }
            }
        }
    }
    Some((hashes as u8, text, id))
}

/// Parse markdown headings (fenced code blocks are skipped) into sections with stable ids.
pub fn parse(text: &str) -> GddDoc {
    let lines: Vec<&str> = text.lines().collect();
    let mut heads: Vec<(usize, u8, String, Option<String>)> = vec![];
    let mut fence: Option<&str> = None;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(if t.starts_with("```") { "```" } else { "~~~" });
            continue;
        }
        if let Some((lvl, title, id)) = parse_heading(l) {
            heads.push((i, lvl, title, id));
        }
    }
    // explicit ids first so slugs never steal them
    let mut used: BTreeSet<String> = heads.iter().filter_map(|h| h.3.clone()).collect();
    let mut sections = Vec::with_capacity(heads.len());
    let mut stack: Vec<(u8, String)> = vec![];
    for (k, (line, level, title, explicit)) in heads.iter().enumerate() {
        let anchored = explicit.is_some();
        let id = match explicit {
            Some(id) => id.clone(),
            None => {
                let base = slug(title);
                let mut id = base.clone();
                let mut n = 2;
                while used.contains(&id) {
                    id = format!("{base}-{n}");
                    n += 1;
                }
                used.insert(id.clone());
                id
            }
        };
        let body_end = heads.get(k + 1).map(|h| h.0).unwrap_or(lines.len());
        let end = heads[k + 1..].iter().find(|h| h.1 <= *level).map(|h| h.0).unwrap_or(lines.len());
        while stack.last().is_some_and(|(l, _)| *l >= *level) {
            stack.pop();
        }
        let parent = stack.last().map(|(_, id)| id.clone());
        stack.push((*level, id.clone()));
        let body = lines[line + 1..body_end].join("\n").trim().to_owned();
        sections.push(Section { id, title: title.clone(), level: *level, line: *line, body_end, end, body, parent, anchored });
    }
    GddDoc { text: text.to_owned(), sections }
}

pub fn load(root: &Path) -> GddDoc {
    parse(&std::fs::read_to_string(gdd_path(root)).unwrap_or_default())
}

fn join_lines(lines: &[String], trailing_newline: bool) -> String {
    let mut s = lines.join("\n");
    if trailing_newline {
        s.push('\n');
    }
    s
}

/// Write `{#id}` anchors on every heading that has none (ids unchanged). Returns the new text and
/// how many headings were pinned.
pub fn pin_ids(text: &str) -> (String, usize) {
    let doc = parse(text);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut n = 0;
    for s in doc.sections.iter().filter(|s| !s.anchored) {
        let l = &mut lines[s.line];
        *l = format!("{} {{#{}}}", l.trim_end(), s.id);
        n += 1;
    }
    (join_lines(&lines, text.ends_with('\n')), n)
}

/// Replace a section's own text (heading kept, subsections untouched).
pub fn replace_body(text: &str, id: &str, new_body: &str) -> Result<String> {
    let doc = parse(text);
    let s = doc.section(id).with_context(|| format!("no section `{id}` in {GDD_REL}"))?;
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut out: Vec<String> = lines[..=s.line].to_vec();
    out.push(String::new());
    let body = new_body.trim();
    if !body.is_empty() {
        out.extend(body.lines().map(str::to_owned));
        out.push(String::new());
    }
    out.extend(lines[s.body_end..].iter().cloned());
    Ok(join_lines(&out, true))
}

/// Apply a find/replace patch inside one section (including its subsections). `find` must occur
/// exactly once there (whitespace-normalised match as a fallback); an empty `find` appends
/// `replace` to the section's own text.
pub fn apply_patch(text: &str, id: &str, find: &str, replace: &str) -> Result<String> {
    let doc = parse(text);
    let s = doc.section(id).with_context(|| format!("no section `{id}` in {GDD_REL}"))?.clone();
    let lines: Vec<&str> = text.lines().collect();
    // byte range of the section (after its heading line) in `text`
    let offset = |line: usize| -> usize { lines[..line.min(lines.len())].iter().map(|l| l.len() + 1).sum::<usize>().min(text.len()) };
    let (start, end) = (offset(s.line + 1), offset(s.end));
    let region = &text[start..end];
    if find.trim().is_empty() {
        if replace.trim().is_empty() {
            bail!("empty patch");
        }
        let own_end = offset(s.body_end);
        let before = text[..own_end].trim_end_matches('\n');
        return Ok(format!("{before}\n{}\n\n{}", replace.trim_end(), &text[own_end..]));
    }
    let hits: Vec<usize> = region.match_indices(find).map(|(i, _)| i).collect();
    let new_region = match hits.len() {
        1 => format!("{}{}{}", &region[..hits[0]], replace, &region[hits[0] + find.len()..]),
        0 => {
            // tolerate re-wrapped whitespace: match on collapsed whitespace, line by line
            let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            let want = norm(find);
            let rl: Vec<&str> = region.split_inclusive('\n').collect();
            let mut found = None;
            'outer: for a in 0..rl.len() {
                if rl[a].trim().is_empty() {
                    continue; // a match starts on a non-blank line (no overlapping duplicates)
                }
                let mut acc = String::new();
                for (b, line) in rl.iter().enumerate().skip(a) {
                    acc.push_str(line);
                    let n = norm(&acc);
                    if n == want {
                        if found.is_some() {
                            bail!("the text to replace occurs more than once in section `{}`", s.id);
                        }
                        found = Some((a, b));
                        continue 'outer;
                    }
                    if n.len() > want.len() {
                        break;
                    }
                }
            }
            let (a, b) = found.with_context(|| format!("the text to replace was not found in section `{}` (the doc changed since the check?)", s.id))?;
            let mut out: String = rl[..a].concat();
            out.push_str(replace.trim_end_matches('\n'));
            out.push('\n');
            out.push_str(&rl[b + 1..].concat());
            out
        }
        _ => bail!("the text to replace occurs {} times in section `{}` — make it unique", hits.len(), s.id),
    };
    Ok(format!("{}{}{}", &text[..start], new_region, &text[end..]))
}

/// A fresh design doc: title + the pitch (if any) as the vision, standard sections with anchors.
pub fn seed(title: &str, pitch: Option<&str>) -> String {
    let title = if title.trim().is_empty() { "Untitled game" } else { title.trim() };
    let vision = pitch
        .map(|p| {
            // drop the pitch's own H1 so the doc has one title
            p.lines().skip_while(|l| l.trim().is_empty()).enumerate().filter(|(i, l)| !(*i == 0 && l.starts_with("# "))).map(|(_, l)| l).collect::<Vec<_>>().join("\n")
        })
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "- **Elevator pitch:** _one or two sentences._\n- **Player fantasy:** _…_".into());
    let mut s = format!("# {title} — Game Design Document {{#title}}\n\n> Living document: section ids (`{{#…}}`) are stable — features, backlog items and decisions link to them.\n\n## Vision {{#vision}}\n\n{vision}\n");
    for (id, t, body) in [
        ("pillars", "Pillars", "1. **Pillar** — _what it means, what it rules out._"),
        ("core-loop", "Core loop", "- **Moment-to-moment:** _…_\n- **Session loop:** _…_\n- **Progression loop:** _…_"),
        ("controls", "Controls", "| action | keyboard & mouse | gamepad |\n|---|---|---|\n| Move | WASD | Left stick |"),
        ("mechanics", "Mechanics", "_One subsection per mechanic; tunables live in ScriptableObjects / balance sheets._"),
        ("progression", "Progression & economy", "_…_"),
        ("content", "Content", "- **Levels:** _…_\n- **Characters & enemies:** _…_\n- **Items & abilities:** _…_"),
        ("art-audio", "Art & audio direction", "See `.gamedev-agent/style-bible/STYLE_BIBLE.md`."),
        ("ui", "UI & HUD", "_…_"),
        ("tech", "Technical notes", "_Save data, platforms, performance targets (60 FPS)._"),
        ("open-questions", "Open questions", "- _…_"),
    ] {
        s += &format!("\n## {t} {{#{id}}}\n\n{body}\n");
    }
    s
}

/// Section catalogue for the orchestrator's developer instructions (blueprint `gddSections`).
pub fn catalog(doc: &GddDoc, max: usize) -> Option<String> {
    if doc.sections.is_empty() {
        return None;
    }
    let mut s = String::from(
        "# DESIGN DOC SECTIONS (Docs/GDD.md)\nWhen you draft a Feature Blueprint, list in `gddSections` the ids of the sections this feature implements or changes (empty if none):\n",
    );
    for sec in doc.sections.iter().filter(|s| s.level >= 2).take(max) {
        s += &format!("- `{}` — {}{}\n", sec.id, "  ".repeat(sec.level.saturating_sub(2) as usize), sec.title);
    }
    Some(s)
}

// -------------------------------------------------------------------- links

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkKind {
    /// An idea / feature (target = idea id).
    Feature,
    /// A backlog item (target = backlog id).
    Backlog,
}

impl LinkKind {
    fn as_str(self) -> &'static str {
        match self {
            LinkKind::Feature => "feature",
            LinkKind::Backlog => "backlog",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "feature" => Some(LinkKind::Feature),
            "backlog" => Some(LinkKind::Backlog),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub section_id: String,
    pub kind: LinkKind,
    pub target: String,
    pub created_ms: i64,
}

pub fn link(db: &Db, section: &str, kind: LinkKind, target: &str) -> Result<bool> {
    ensure(db)?;
    let section = normalize_id(section);
    if !valid_id(&section) || target.trim().is_empty() {
        bail!("bad link {section} → {target}");
    }
    let n = db.with(|c| c.execute("INSERT OR IGNORE INTO gdd_links(section_id,kind,target,created_ms) VALUES(?1,?2,?3,?4)", params![section, kind.as_str(), target.trim(), now_ms()]))?;
    Ok(n > 0)
}

pub fn unlink(db: &Db, section: &str, kind: LinkKind, target: &str) -> Result<bool> {
    ensure(db)?;
    let n = db.with(|c| c.execute("DELETE FROM gdd_links WHERE section_id=?1 AND kind=?2 AND target=?3", params![normalize_id(section), kind.as_str(), target]))?;
    Ok(n > 0)
}

pub fn links(db: &Db) -> Result<Vec<Link>> {
    ensure(db)?;
    db.with(|c| {
        let mut st = c.prepare("SELECT section_id,kind,target,created_ms FROM gdd_links ORDER BY section_id, kind, created_ms")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))?;
        Ok(rows.flatten().filter_map(|(s, k, t, ms)| Some(Link { section_id: s, kind: LinkKind::parse(&k)?, target: t, created_ms: ms })).collect())
    })
}

pub fn sections_for(db: &Db, kind: LinkKind, target: &str) -> Result<Vec<String>> {
    Ok(links(db)?.into_iter().filter(|l| l.kind == kind && l.target == target).map(|l| l.section_id).collect())
}

/// Link the sections a blueprint names in `gddSections` (unknown ids are ignored) to its idea.
pub fn link_blueprint(db: &Db, idea: &str, bp: &FeatureBlueprint, doc: &GddDoc) -> Result<Vec<String>> {
    let known = doc.ids();
    let mut linked = vec![];
    for raw in &bp.gdd_sections {
        let id = normalize_id(raw);
        if known.contains(&id) && !linked.contains(&id) {
            link(db, &id, LinkKind::Feature, idea)?;
            linked.push(id);
        }
    }
    Ok(linked)
}

// -------------------------------------------------------------------- stale

/// Mark every section linked to `idea` as possibly stale (after it was merged). Returns the ids.
pub fn mark_stale_for_feature(db: &Db, idea: &str, reason: &str) -> Result<Vec<String>> {
    let ids = sections_for(db, LinkKind::Feature, idea)?;
    for id in &ids {
        db.with(|c| c.execute("INSERT INTO gdd_stale(section_id,since_ms,reason) VALUES(?1,?2,?3) ON CONFLICT(section_id) DO UPDATE SET reason=excluded.reason", params![id, now_ms(), reason]))?;
    }
    Ok(ids)
}

pub fn clear_stale(db: &Db, section: &str) -> Result<bool> {
    ensure(db)?;
    Ok(db.with(|c| c.execute("DELETE FROM gdd_stale WHERE section_id=?1", [normalize_id(section)]))? > 0)
}

/// Section id → (since ms, reason).
pub fn stale(db: &Db) -> Result<BTreeMap<String, (i64, String)>> {
    ensure(db)?;
    db.with(|c| {
        let mut st = c.prepare("SELECT section_id,since_ms,reason FROM gdd_stale")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, String>(2)?))))?;
        Ok(rows.flatten().collect())
    })
}

// --------------------------------------------------------- consistency check

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Suggestion {
    UpdateDoc,
    CreateTask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingStatus {
    Open,
    Applied,
    Tasked,
    Dismissed,
}

/// One mismatch between the doc and the implementation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: i64,
    pub run_ms: i64,
    pub section_id: String,
    pub claim: String,
    pub evidence: String,
    pub suggestion: Suggestion,
    pub patch_find: String,
    pub patch_replace: String,
    pub task_title: String,
    pub task_detail: String,
    pub status: FindingStatus,
    pub note: Option<String>,
}

/// Output schema of the consistency turn (strict: every object closed, every field required).
pub fn consistency_schema() -> Value {
    let mismatch = strict_object(json!({
        "section": {"type": "string", "description": "section id from the list (without #)"},
        "claim": {"type": "string", "description": "what the doc says (quote or paraphrase)"},
        "evidence": {"type": "string", "description": "what the implementation does, with file:line or asset path"},
        "suggestion": {"type": "string", "enum": ["update-doc", "create-task"]},
        "docPatch": strict_object(json!({
            "find": {"type": "string", "description": "exact text in that section to replace (empty to append)"},
            "replace": {"type": "string"}
        })),
        "task": strict_object(json!({
            "title": {"type": "string"},
            "detail": {"type": "string"}
        }))
    }));
    strict_object(json!({
        "mismatches": {"type": "array", "items": mismatch},
        "summary": {"type": "string"}
    }))
}

/// A merged or in-flight feature, for the consistency prompt.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FeatureNote {
    pub idea: String,
    pub title: String,
    pub summary: String,
    pub sections: Vec<String>,
    pub merged: bool,
}

pub fn consistency_prompt(doc: &GddDoc, features: &[FeatureNote], tunables: &str, stale: &BTreeSet<String>, max_chars: usize) -> String {
    let mut p = String::from(
        "DESIGN DOC CONSISTENCY CHECK (read-only). Compare each section of Docs/GDD.md below with the ACTUAL project: \
         search the code with gdd_and_symbol_indexer / your file tools, read tunables (ScriptableObjects, balance sheets) \
         and the merged features. Report only real mismatches — a claim the implementation contradicts, a number that \
         differs, a mechanic that was built differently or is missing, or a merged feature the doc does not describe. \
         Do not report style, typos or sections that are simply still planned (`planned`, `TBD`, `_…_`).\n\
         For each mismatch choose `update-doc` when the implementation is the intended truth (give a docPatch: `find` \
         must be exact text from that section, `replace` the corrected text) or `create-task` when the code should \
         change to match the doc (give a task title and detail; leave docPatch fields empty). Fill unused fields with \
         empty strings. At most 12 mismatches, most important first. Respond ONLY with JSON matching the output schema.\n",
    );
    if !stale.is_empty() {
        p += &format!("\nSections marked POSSIBLY STALE (a linked feature was merged since they were last edited — check these first): {}\n", stale.iter().cloned().collect::<Vec<_>>().join(", "));
    }
    if !features.is_empty() {
        p += "\nFEATURES (merged = in the user's branch):\n";
        for f in features.iter().take(40) {
            p += &format!("- {} `{}` {}: {}{}\n", if f.merged { "[merged]" } else { "[in progress]" }, f.idea, f.title, truncate(&f.summary, 300), if f.sections.is_empty() { String::new() } else { format!(" (sections: {})", f.sections.join(", ")) });
        }
    }
    if !tunables.trim().is_empty() {
        p += &format!("\nTUNABLES / BALANCE DATA (excerpt):\n{}\n", truncate(tunables, 4000));
    }
    p += "\nSECTIONS (id → text):\n";
    let budget = max_chars.saturating_sub(p.len());
    let mut used = 0;
    for s in &doc.sections {
        let chunk = format!("\n### [{}] {}\n{}\n", s.id, s.title, truncate(&s.body, 1800));
        if used + chunk.len() > budget {
            p += "\n(… more sections omitted — read Docs/GDD.md for the rest)\n";
            break;
        }
        used += chunk.len();
        p += &chunk;
    }
    p
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// A validated mismatch ready to store.
#[derive(Debug, Clone, PartialEq)]
pub struct NewFinding {
    pub section_id: String,
    pub claim: String,
    pub evidence: String,
    pub suggestion: Suggestion,
    pub patch_find: String,
    pub patch_replace: String,
    pub task_title: String,
    pub task_detail: String,
}

/// Validate the agent's JSON against the doc: unknown sections and unusable entries are dropped
/// (with a reason each). An `update-doc` patch whose `find` text is not in its section is
/// downgraded to a `create-task`-less review note (kept, but it cannot be applied blindly).
pub fn parse_findings(v: &Value, doc: &GddDoc) -> Result<(Vec<NewFinding>, Vec<String>)> {
    let arr = v.get("mismatches").and_then(Value::as_array).context("consistency output has no `mismatches` array")?;
    let (mut ok, mut dropped) = (vec![], vec![]);
    let text = |m: &Value, k: &str| m.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    for m in arr.iter().take(50) {
        let section_id = normalize_id(&text(m, "section"));
        let Some(sec) = doc.section(&section_id) else {
            dropped.push(format!("unknown section `{section_id}`"));
            continue;
        };
        let claim = text(m, "claim");
        if claim.is_empty() {
            dropped.push(format!("`{section_id}`: empty claim"));
            continue;
        }
        let suggestion = match m.get("suggestion").and_then(Value::as_str) {
            Some("update-doc") => Suggestion::UpdateDoc,
            Some("create-task") => Suggestion::CreateTask,
            other => {
                dropped.push(format!("`{section_id}`: bad suggestion {other:?}"));
                continue;
            }
        };
        let patch = m.get("docPatch").cloned().unwrap_or(Value::Null);
        let task = m.get("task").cloned().unwrap_or(Value::Null);
        let f = NewFinding {
            section_id: sec.id.clone(),
            claim,
            evidence: text(m, "evidence"),
            suggestion,
            patch_find: patch.get("find").and_then(Value::as_str).unwrap_or_default().to_owned(),
            patch_replace: patch.get("replace").and_then(Value::as_str).unwrap_or_default().to_owned(),
            task_title: text(&task, "title"),
            task_detail: text(&task, "detail"),
        };
        match f.suggestion {
            Suggestion::UpdateDoc if f.patch_replace.trim().is_empty() => {
                dropped.push(format!("`{section_id}`: update-doc without replacement text"));
                continue;
            }
            Suggestion::UpdateDoc if apply_patch(&doc.text, &f.section_id, &f.patch_find, &f.patch_replace).is_err() => {
                dropped.push(format!("`{section_id}`: patch does not apply (find text not unique/present)"));
                continue;
            }
            Suggestion::CreateTask if f.task_title.is_empty() => {
                dropped.push(format!("`{section_id}`: create-task without a title"));
                continue;
            }
            _ => {}
        }
        ok.push(f);
    }
    Ok((ok, dropped))
}

/// Store a run's findings (open findings of earlier runs for the same sections are superseded).
pub fn store_findings(db: &Db, run_ms: i64, found: &[NewFinding]) -> Result<Vec<i64>> {
    ensure(db)?;
    let sections: BTreeSet<&str> = found.iter().map(|f| f.section_id.as_str()).collect();
    let mut ids = vec![];
    db.with(|c| {
        for s in &sections {
            c.execute("UPDATE gdd_findings SET status='dismissed', note='superseded by a newer check', decided_ms=?2 WHERE section_id=?1 AND status='open'", params![s, run_ms])?;
        }
        for f in found {
            c.execute(
                "INSERT INTO gdd_findings(run_ms,section_id,claim,evidence,suggestion,patch_find,patch_replace,task_title,task_detail,status) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'open')",
                params![run_ms, f.section_id, f.claim, f.evidence, match f.suggestion { Suggestion::UpdateDoc => "update-doc", Suggestion::CreateTask => "create-task" }, f.patch_find, f.patch_replace, f.task_title, f.task_detail],
            )?;
            ids.push(c.last_insert_rowid());
        }
        Ok(())
    })?;
    Ok(ids)
}

fn row_to_finding(r: &rusqlite::Row<'_>) -> rusqlite::Result<Finding> {
    let sug: String = r.get(5)?;
    let st: String = r.get(10)?;
    Ok(Finding {
        id: r.get(0)?,
        run_ms: r.get(1)?,
        section_id: r.get(2)?,
        claim: r.get(3)?,
        evidence: r.get(4)?,
        suggestion: if sug == "update-doc" { Suggestion::UpdateDoc } else { Suggestion::CreateTask },
        patch_find: r.get(6)?,
        patch_replace: r.get(7)?,
        task_title: r.get(8)?,
        task_detail: r.get(9)?,
        status: match st.as_str() {
            "applied" => FindingStatus::Applied,
            "tasked" => FindingStatus::Tasked,
            "dismissed" => FindingStatus::Dismissed,
            _ => FindingStatus::Open,
        },
        note: r.get(11)?,
    })
}

const FINDING_COLS: &str = "id,run_ms,section_id,claim,evidence,suggestion,patch_find,patch_replace,task_title,task_detail,status,note";

pub fn findings(db: &Db, only_open: bool) -> Result<Vec<Finding>> {
    ensure(db)?;
    db.with(|c| {
        let sql = format!("SELECT {FINDING_COLS} FROM gdd_findings {} ORDER BY id DESC LIMIT 300", if only_open { "WHERE status='open'" } else { "" });
        let mut st = c.prepare(&sql)?;
        let rows = st.query_map([], row_to_finding)?;
        Ok(rows.flatten().collect())
    })
}

pub fn finding(db: &Db, id: i64) -> Result<Option<Finding>> {
    ensure(db)?;
    db.with(|c| c.query_row(&format!("SELECT {FINDING_COLS} FROM gdd_findings WHERE id=?1"), [id], row_to_finding).optional())
}

pub fn set_finding_status(db: &Db, id: i64, status: FindingStatus, note: Option<&str>) -> Result<()> {
    ensure(db)?;
    let s = match status {
        FindingStatus::Open => "open",
        FindingStatus::Applied => "applied",
        FindingStatus::Tasked => "tasked",
        FindingStatus::Dismissed => "dismissed",
    };
    let n = db.with(|c| c.execute("UPDATE gdd_findings SET status=?2, note=COALESCE(?3, note), decided_ms=?4 WHERE id=?1", params![id, s, note, now_ms()]))?;
    if n == 0 {
        bail!("no finding #{id}");
    }
    Ok(())
}

// ------------------------------------------------------------- rendering

/// Inline span style for the in-app markdown renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inline {
    Plain,
    Bold,
    Italic,
    Code,
}

/// Block of the simple markdown renderer used by the Design doc tab.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading(u8, String),
    Paragraph(Vec<(Inline, String)>),
    /// (indent level, ordered marker or bullet, spans)
    Item(usize, String, Vec<(Inline, String)>),
    Code(String),
    /// A table row (cells as plain text); `header` for the first row.
    TableRow { cells: Vec<String>, header: bool },
    Quote(Vec<(Inline, String)>),
    Rule,
}

/// Split `**bold**`, `*italic*` / `_italic_` and `` `code` `` spans (no nesting).
pub fn inline_spans(s: &str) -> Vec<(Inline, String)> {
    let mut out: Vec<(Inline, String)> = vec![];
    let push = |out: &mut Vec<(Inline, String)>, k: Inline, t: &str| {
        if t.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last.0 == k {
                last.1.push_str(t);
                return;
            }
        }
        out.push((k, t.to_owned()));
    };
    let mut rest = s;
    while !rest.is_empty() {
        let next = [("`", Inline::Code), ("**", Inline::Bold), ("*", Inline::Italic), ("_", Inline::Italic)]
            .iter()
            .filter_map(|(m, k)| {
                let a = rest.find(m)?;
                // `_` only at word boundaries (snake_case stays plain)
                if *m == "_" && a > 0 && rest[..a].chars().last().is_some_and(|c| c.is_alphanumeric()) {
                    return None;
                }
                let b = rest[a + m.len()..].find(m)? + a + m.len();
                (b > a + m.len()).then_some((a, b, m.len(), *k))
            })
            .min_by_key(|(a, _, len, _)| (*a, std::cmp::Reverse(*len)));
        match next {
            Some((a, b, len, k)) => {
                push(&mut out, Inline::Plain, &rest[..a]);
                push(&mut out, k, &rest[a + len..b]);
                rest = &rest[b + len..];
            }
            None => {
                push(&mut out, Inline::Plain, rest);
                break;
            }
        }
    }
    out
}

/// Anchors (`{#id}`, `<!-- id: x -->`) removed — for display.
pub fn strip_anchors(line: &str) -> String {
    match parse_heading(line) {
        Some((_, t, _)) => t,
        None => line.to_owned(),
    }
}

/// Tiny markdown → blocks renderer (headings, lists, bold/italic/code, fenced code, tables as text, quotes).
pub fn render_blocks(md: &str) -> Vec<Block> {
    let mut out = vec![];
    let mut para: Vec<String> = vec![];
    let mut code: Option<Vec<String>> = None;
    let mut table_rows = 0;
    let flush = |para: &mut Vec<String>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(Block::Paragraph(inline_spans(&para.join(" "))));
            para.clear();
        }
    };
    for line in md.lines() {
        if let Some(buf) = code.as_mut() {
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                out.push(Block::Code(buf.join("\n")));
                code = None;
            } else {
                buf.push(line.to_owned());
            }
            continue;
        }
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            flush(&mut para, &mut out);
            code = Some(vec![]);
            continue;
        }
        if t.is_empty() {
            flush(&mut para, &mut out);
            table_rows = 0;
            continue;
        }
        if let Some((lvl, title, _)) = parse_heading(line) {
            flush(&mut para, &mut out);
            out.push(Block::Heading(lvl, title));
            continue;
        }
        if t == "---" || t == "***" || t == "___" {
            flush(&mut para, &mut out);
            out.push(Block::Rule);
            continue;
        }
        if t.starts_with('|') {
            flush(&mut para, &mut out);
            let cells: Vec<String> = t.trim_matches('|').split('|').map(|c| c.trim().to_owned()).collect();
            if cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))) {
                continue; // separator row
            }
            out.push(Block::TableRow { cells, header: table_rows == 0 });
            table_rows += 1;
            continue;
        }
        if let Some(q) = t.strip_prefix('>') {
            flush(&mut para, &mut out);
            out.push(Block::Quote(inline_spans(q.trim())));
            continue;
        }
        let indent = (line.len() - line.trim_start().len()) / 2;
        if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
            flush(&mut para, &mut out);
            let (marker, rest) = match rest.strip_prefix("[ ] ").map(|r| ("☐", r)).or_else(|| rest.strip_prefix("[x] ").map(|r| ("☑", r))) {
                Some((m, r)) => (m.to_owned(), r),
                None => ("•".to_owned(), rest),
            };
            out.push(Block::Item(indent, marker, inline_spans(rest)));
            continue;
        }
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && t[digits..].starts_with(". ") {
            flush(&mut para, &mut out);
            out.push(Block::Item(indent, format!("{}.", &t[..digits]), inline_spans(&t[digits + 2..])));
            continue;
        }
        para.push(t.to_owned());
    }
    if let Some(buf) = code {
        out.push(Block::Code(buf.join("\n")));
    }
    flush(&mut para, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# Sky Rogue — GDD\n\n> living\n\n## 1. Vision\n\nFly fast.\n\n## Combat {#combat}\n\nPlayer has **3** lives.\nDash costs 20 stamina.\n\n### Dash <!-- id: dash -->\n\nCooldown 1.5 s.\n\n```\n## not a heading\n```\n\n## Vision\n\nDuplicate title.\n";

    const DASH_BODY: &str = "Cooldown 1.5 s.\n\n```\n## not a heading\n```";

    #[test]
    fn sections_ids_anchors_and_ranges() {
        let d = parse(DOC);
        let ids: Vec<&str> = d.sections.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["sky-rogue-gdd", "vision", "combat", "dash", "vision-2"], "numbering dropped, fenced heading skipped, duplicate deduped");
        let c = d.section("#Combat").unwrap();
        assert!(c.anchored && c.title == "Combat" && c.level == 2);
        assert_eq!(c.body, "Player has **3** lives.\nDash costs 20 stamina.");
        let dash = d.section("dash").unwrap();
        assert!(dash.anchored && dash.title == "Dash" && dash.parent.as_deref() == Some("combat"));
        assert_eq!(dash.body, DASH_BODY, "a fenced `##` line stays body text");
        assert!(d.full_text("combat").unwrap().contains("Cooldown 1.5 s."), "full text includes subsections");
        assert!(!d.section("vision").unwrap().anchored);
        assert_eq!(d.section("vision").unwrap().parent.as_deref(), Some("sky-rogue-gdd"));
        // explicit anchors win over slugs even when they appear later
        let d2 = parse("## Combat\n\n## Fight {#combat}\n");
        assert_eq!(d2.sections.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["combat-2", "combat"]);
    }

    #[test]
    fn pin_ids_is_idempotent_and_keeps_ids() {
        let before = parse(DOC).ids();
        let (pinned, n) = pin_ids(DOC);
        assert_eq!(n, 3, "title, vision, vision-2 had no anchors");
        assert!(pinned.contains("## 1. Vision {#vision}"));
        assert!(pinned.contains("## Combat {#combat}") && pinned.contains("<!-- id: dash -->"));
        assert_eq!(parse(&pinned).ids(), before);
        assert!(parse(&pinned).sections.iter().all(|s| s.anchored));
        let (again, n2) = pin_ids(&pinned);
        assert_eq!((again.as_str(), n2), (pinned.as_str(), 0));
        // renaming an anchored heading keeps its id
        let renamed = pinned.replace("## Combat {#combat}", "## Fighting {#combat}");
        assert_eq!(parse(&renamed).section("combat").unwrap().title, "Fighting");
    }

    #[test]
    fn patches_apply_inside_one_section_only() {
        let p = apply_patch(DOC, "combat", "Dash costs 20 stamina.", "Dash costs 25 stamina.").unwrap();
        assert!(p.contains("Dash costs 25 stamina.") && !p.contains("20 stamina"));
        assert_eq!(p.len(), DOC.len());
        // subsection text is in range
        let p = apply_patch(DOC, "combat", "Cooldown 1.5 s.", "Cooldown 1.2 s.").unwrap();
        assert!(p.contains("Cooldown 1.2 s."));
        // text of another section is not
        assert!(apply_patch(DOC, "combat", "Fly fast.", "x").is_err());
        assert!(apply_patch(DOC, "nope", "a", "b").is_err());
        // whitespace-tolerant match (re-wrapped lines)
        let p = apply_patch(DOC, "combat", "Player has **3** lives.   Dash costs 20 stamina.", "Player has **5** lives.").unwrap();
        assert!(p.contains("Player has **5** lives.\n") && !p.contains("Dash costs 20"));
        // ambiguous find is refused
        let dup = "## A {#a}\n\nx\nx\n";
        assert!(format!("{:#}", apply_patch(dup, "a", "x", "y").unwrap_err()).contains("2 times"));
        // empty find appends to the section's own text (before its subsections)
        let p = apply_patch(DOC, "combat", "", "Parry window 0.2 s.").unwrap();
        let d = parse(&p);
        assert!(d.section("combat").unwrap().body.ends_with("Parry window 0.2 s."));
        assert_eq!(d.section("dash").unwrap().body, DASH_BODY);
    }

    #[test]
    fn replace_body_keeps_heading_and_subsections() {
        let p = replace_body(DOC, "combat", "New combat text.").unwrap();
        let d = parse(&p);
        assert_eq!(d.section("combat").unwrap().body, "New combat text.");
        assert_eq!(d.section("dash").unwrap().body, DASH_BODY);
        assert_eq!(d.section("vision").unwrap().body, "Fly fast.");
    }

    #[test]
    fn links_and_stale_marks() {
        let db = Db::open_in_memory().unwrap();
        let doc = parse(DOC);
        let mut bp = crate::blueprint::quick_edit_blueprint("dash tweak");
        bp.gdd_sections = vec!["#Combat".into(), "dash".into(), "made-up".into(), "combat".into()];
        let linked = link_blueprint(&db, "idea-0001-dash", &bp, &doc).unwrap();
        assert_eq!(linked, ["combat", "dash"], "unknown ids ignored, duplicates once");
        assert!(link(&db, "vision", LinkKind::Backlog, "7").unwrap());
        assert!(!link(&db, "vision", LinkKind::Backlog, "7").unwrap(), "idempotent");
        assert!(link(&db, "Bad Id!", LinkKind::Backlog, "7").is_err());
        assert_eq!(sections_for(&db, LinkKind::Feature, "idea-0001-dash").unwrap(), ["combat", "dash"]);
        assert_eq!(links(&db).unwrap().len(), 3);

        let marked = mark_stale_for_feature(&db, "idea-0001-dash", "merged Dash tweak").unwrap();
        assert_eq!(marked.len(), 2);
        let st = stale(&db).unwrap();
        assert!(st.contains_key("combat") && st.contains_key("dash") && !st.contains_key("vision"));
        assert_eq!(st["combat"].1, "merged Dash tweak");
        assert!(mark_stale_for_feature(&db, "idea-9999", "x").unwrap().is_empty());
        assert!(clear_stale(&db, "combat").unwrap());
        assert!(!stale(&db).unwrap().contains_key("combat"));
        assert!(unlink(&db, "vision", LinkKind::Backlog, "7").unwrap());
        assert_eq!(links(&db).unwrap().len(), 2);
    }

    fn walk_strict(v: &Value) {
        if v.get("type") == Some(&json!("object")) {
            assert_eq!(v["additionalProperties"], json!(false));
            let req: Vec<&str> = v["required"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
            for (k, p) in v["properties"].as_object().unwrap() {
                assert!(req.contains(&k.as_str()), "{k} not required");
                walk_strict(p);
            }
        }
        if let Some(items) = v.get("items") {
            walk_strict(items);
        }
    }

    #[test]
    fn consistency_schema_and_parsing() {
        walk_strict(&consistency_schema());
        let doc = parse(DOC);
        let out = json!({
            "summary": "2 issues",
            "mismatches": [
                {"section": "combat", "claim": "Dash costs 20 stamina", "evidence": "DashAbility.cs:14 cost = 25", "suggestion": "update-doc",
                 "docPatch": {"find": "Dash costs 20 stamina.", "replace": "Dash costs 25 stamina."}, "task": {"title": "", "detail": ""}},
                {"section": "#dash", "claim": "Cooldown 1.5 s", "evidence": "not implemented", "suggestion": "create-task",
                 "docPatch": {"find": "", "replace": ""}, "task": {"title": "Add dash cooldown", "detail": "1.5 s per GDD"}},
                {"section": "ghost", "claim": "x", "evidence": "", "suggestion": "update-doc", "docPatch": {"find": "a", "replace": "b"}, "task": {"title": "", "detail": ""}},
                {"section": "combat", "claim": "lives", "evidence": "", "suggestion": "update-doc", "docPatch": {"find": "not there", "replace": "b"}, "task": {"title": "", "detail": ""}},
                {"section": "vision", "claim": "y", "evidence": "", "suggestion": "create-task", "docPatch": {"find": "", "replace": ""}, "task": {"title": "", "detail": ""}},
                {"section": "vision", "claim": "z", "evidence": "", "suggestion": "rewrite", "docPatch": {"find": "", "replace": ""}, "task": {"title": "", "detail": ""}}
            ]
        });
        let (ok, dropped) = parse_findings(&out, &doc).unwrap();
        assert_eq!(ok.len(), 2, "{dropped:?}");
        assert_eq!(dropped.len(), 4);
        assert_eq!(ok[1].section_id, "dash");
        assert!(parse_findings(&json!({"nope": 1}), &doc).is_err());

        let db = Db::open_in_memory().unwrap();
        let ids = store_findings(&db, 1, &ok).unwrap();
        assert_eq!(findings(&db, true).unwrap().len(), 2);
        // a newer run supersedes open findings of the same sections
        store_findings(&db, 2, &ok[..1]).unwrap();
        let open = findings(&db, true).unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(finding(&db, ids[0]).unwrap().unwrap().status, FindingStatus::Dismissed);
        set_finding_status(&db, ids[1], FindingStatus::Tasked, Some("backlog #4")).unwrap();
        let f = finding(&db, ids[1]).unwrap().unwrap();
        assert_eq!((f.status, f.note.as_deref()), (FindingStatus::Tasked, Some("backlog #4")));
        assert!(set_finding_status(&db, 999, FindingStatus::Applied, None).is_err());
        // applying a stored patch
        let latest = open.iter().find(|f| f.suggestion == Suggestion::UpdateDoc).unwrap();
        let patched = apply_patch(&doc.text, &latest.section_id, &latest.patch_find, &latest.patch_replace).unwrap();
        assert!(patched.contains("Dash costs 25 stamina."));
    }

    #[test]
    fn prompt_and_catalog() {
        let doc = parse(DOC);
        let stale: BTreeSet<String> = ["combat".to_string()].into();
        let feats = [FeatureNote { idea: "idea-0001-dash".into(), title: "Dash".into(), summary: "air dash".into(), sections: vec!["combat".into()], merged: true }];
        let p = consistency_prompt(&doc, &feats, "dash_cost = 25", &stale, 20_000);
        assert!(p.contains("[combat] Combat") && p.contains("POSSIBLY STALE") && p.contains("[merged] `idea-0001-dash`") && p.contains("dash_cost = 25"));
        let small = consistency_prompt(&doc, &[], "", &BTreeSet::new(), 900);
        assert!(small.contains("more sections omitted"));
        let c = catalog(&doc, 50).unwrap();
        assert!(c.contains("`combat` — Combat") && c.contains("`dash` —   Dash") && !c.contains("sky-rogue-gdd"));
        assert!(catalog(&parse(""), 5).is_none());
    }

    #[test]
    fn seed_has_stable_sections() {
        let s = seed("Sky Rogue", Some("# Sky Rogue\n\nA roguelite about pirates in the clouds."));
        let d = parse(&s);
        assert!(d.sections.iter().all(|s| s.anchored));
        assert!(d.section("vision").unwrap().body.contains("pirates in the clouds") && !d.section("vision").unwrap().body.contains("# Sky Rogue"));
        for id in ["pillars", "core-loop", "controls", "mechanics", "open-questions"] {
            assert!(d.section(id).is_some(), "{id}");
        }
        assert!(parse(&seed("", None)).section("vision").unwrap().body.contains("Elevator pitch"));
    }

    #[test]
    fn markdown_blocks() {
        let b = render_blocks("# T {#t}\n\nSome **bold** and _it_ and `code` and snake_case.\nnext line\n\n- a\n  - b\n1. one\n- [x] done\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```\nlet x;\n```\n> quote\n---\n");
        assert_eq!(b[0], Block::Heading(1, "T".into()));
        let Block::Paragraph(spans) = &b[1] else { panic!("{b:?}") };
        assert!(spans.contains(&(Inline::Bold, "bold".into())) && spans.contains(&(Inline::Italic, "it".into())) && spans.contains(&(Inline::Code, "code".into())));
        assert!(spans.iter().any(|(k, t)| *k == Inline::Plain && t.contains("snake_case.") && t.contains("next line")), "{spans:?}");
        assert_eq!(b[2], Block::Item(0, "•".into(), vec![(Inline::Plain, "a".into())]));
        assert_eq!(b[3], Block::Item(1, "•".into(), vec![(Inline::Plain, "b".into())]));
        assert_eq!(b[4], Block::Item(0, "1.".into(), vec![(Inline::Plain, "one".into())]));
        assert_eq!(b[5], Block::Item(0, "☑".into(), vec![(Inline::Plain, "done".into())]));
        assert_eq!(b[6], Block::TableRow { cells: vec!["a".into(), "b".into()], header: true });
        assert_eq!(b[7], Block::TableRow { cells: vec!["1".into(), "2".into()], header: false });
        assert_eq!(b[8], Block::Code("let x;".into()));
        assert!(matches!(&b[9], Block::Quote(_)) && b[10] == Block::Rule);
        assert_eq!(strip_anchors("## Combat {#combat}"), "Combat");
    }
}
