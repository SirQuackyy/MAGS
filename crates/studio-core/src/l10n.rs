//! Localization autopilot.
//!
//! `[localization]` in `.gamedev-agent/project.toml` lists the source locale and the target
//! locales. "Translate missing strings":
//!
//! 1. exports every String Table Collection through the bridge (`localization_tables export`;
//!    works in batch mode when the Editor is closed),
//! 2. asks the 2D / UI Design agent (read-only session, structured output) to translate every
//!    missing (key, locale), following `Docs/GLOSSARY.md` (created if missing),
//! 3. flags placeholder mismatches, strings much longer than the source and — via the app's
//!    UXML layout check (`ui_resolution_matrix_renderer` with the longest translation per key) —
//!    real text overflow,
//! 4. queues the result in `.gamedev-studio/l10n/pending.json` for review; **Accept** per
//!    locale imports it (`localization_tables import`, creating missing locales/tables),
//!    **Reject** drops it.
//!
//! Also: pseudo-localization (`en-XA`: accented letters, ≥ 30 % longer, placeholders kept) and
//! a CSV round trip for human translators (`Docs/Localization/<collection>.csv`).

use crate::capabilities::ProjectCapabilities;
use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use crate::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const PENDING_FILE: &str = ".gamedev-studio/l10n/pending.json";
pub const CSV_DIR: &str = "Docs/Localization";
pub const PSEUDO_LOCALE: &str = "en-XA";
const SETTINGS_TABLE: &str = "localization";

// ------------------------------------------------------------------ settings

/// `[localization]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct L10nSettings {
    /// Locale the strings are authored in.
    pub source: String,
    /// Target locale codes (`fr`, `de`, `ja`, `pt-BR`, …).
    pub locales: Vec<String>,
    /// Keep the `en-XA` pseudo-locale up to date on every run (imported without review).
    pub pseudo: bool,
    /// Glossary the translator must follow.
    pub glossary: String,
    /// Translations (key × locale) per agent turn.
    pub batch_size: usize,
    /// Flag translations longer than the source by more than this many percent.
    pub max_growth_pct: u32,
}

impl Default for L10nSettings {
    fn default() -> Self {
        Self { source: "en".into(), locales: vec![], pseudo: false, glossary: "Docs/GLOSSARY.md".into(), batch_size: 120, max_growth_pct: 60 }
    }
}

impl L10nSettings {
    pub fn load(root: &Path) -> Self {
        ProjectCapabilities::feature(root, SETTINGS_TABLE)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        ProjectCapabilities::set_feature(root, SETTINGS_TABLE, self)
    }

    pub fn validate(&self) -> Result<()> {
        if !valid_locale(&self.source) {
            bail!("source locale `{}` is not a locale code (e.g. en, fr, pt-BR)", self.source);
        }
        for l in &self.locales {
            if !valid_locale(l) {
                bail!("`{l}` is not a locale code (e.g. fr, de, ja, pt-BR, zh-Hans)");
            }
            if l == &self.source {
                bail!("`{l}` is the source locale");
            }
        }
        Ok(())
    }

    /// Parse a comma/space separated list (`fr, de ja`), dropping duplicates and the source.
    pub fn parse_locales(&self, text: &str) -> Result<Vec<String>> {
        let mut out: Vec<String> = vec![];
        for l in text.split([',', ' ', ';', '\n']).map(str::trim).filter(|l| !l.is_empty()) {
            if !valid_locale(l) {
                bail!("`{l}` is not a locale code (e.g. fr, de, ja, pt-BR, zh-Hans)");
            }
            if l != self.source && !out.iter().any(|o| o == l) {
                out.push(l.to_owned());
            }
        }
        Ok(out)
    }
}

/// BCP-47-ish: `fr`, `pt-BR`, `zh-Hans`, `en-XA`.
pub fn valid_locale(code: &str) -> bool {
    let mut parts = code.split('-');
    let Some(lang) = parts.next() else { return false };
    (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_alphabetic())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

// ------------------------------------------------------------------ tables

/// `localization_tables export` result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tables {
    pub available: bool,
    pub locales: Vec<String>,
    pub collections: Vec<Collection>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    pub name: String,
    pub locales: Vec<String>,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub key: String,
    pub id: i64,
    pub smart: bool,
    pub values: BTreeMap<String, String>,
}

impl Entry {
    pub fn value(&self, locale: &str) -> Option<&str> {
        self.values.get(locale).map(String::as_str).filter(|v| !v.trim().is_empty())
    }
}

/// A source string that lacks one or more target locales.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Missing {
    pub collection: String,
    pub key: String,
    pub source: String,
    pub smart: bool,
    pub locales: Vec<String>,
}

/// Every (collection, key) with a source text and at least one empty/missing target locale.
pub fn missing(tables: &Tables, source: &str, targets: &[String]) -> Vec<Missing> {
    let mut out = vec![];
    for c in &tables.collections {
        for e in &c.entries {
            let Some(src) = e.value(source) else { continue };
            let locales: Vec<String> = targets.iter().filter(|l| e.value(l).is_none()).cloned().collect();
            if !locales.is_empty() {
                out.push(Missing { collection: c.name.clone(), key: e.key.clone(), source: src.to_owned(), smart: e.smart, locales });
            }
        }
    }
    out
}

// ------------------------------------------------------------------ proposals

/// One translation waiting for review.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Proposal {
    pub collection: String,
    pub key: String,
    pub locale: String,
    pub source: String,
    pub text: String,
    /// `agent`, `csv` or `pseudo`.
    pub origin: String,
    /// Review hints: placeholder mismatch, much longer than the source, UXML overflow.
    pub flags: Vec<String>,
}

/// Unity values that were visible when the translator opened a locale review.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewedTable {
    #[serde(rename = "sourceLocale")]
    source_locale: String,
    locale: String,
    cells: Vec<ReviewedCell>,
    #[serde(skip)]
    can_apply: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ReviewedCell {
    collection: String,
    key: String,
    id: i64,
    source: String,
    current: Option<String>,
    text: String,
}

impl ReviewedTable {
    pub fn can_apply(&self) -> bool {
        self.can_apply
    }

    pub fn current(&self, index: usize) -> Option<&str> {
        self.cells.get(index)?.current.as_deref()
    }
}

/// `.gamedev-studio/l10n/pending.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Pending {
    pub updated_ms: i64,
    pub proposals: Vec<Proposal>,
}

impl Pending {
    pub fn load(root: &Path) -> Self {
        Self::read(root).unwrap_or_default()
    }

    fn read(root: &Path) -> Result<Self> {
        match std::fs::read_to_string(root.join(PENDING_FILE)) {
            Ok(text) => serde_json::from_str(&text).context("invalid pending localization file"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).context("could not read pending localization file"),
        }
    }

    fn verify_review(&self, locale: &str, reviewed: &[Proposal]) -> Result<()> {
        if reviewed.is_empty() || !self.for_locale(locale).into_iter().eq(reviewed) {
            bail!("The pending translations for {locale} changed. Open Review again before deciding.");
        }
        Ok(())
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let p = root.join(PENDING_FILE);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        crate::unity::atomic_write(&p, serde_json::to_string_pretty(self)?.as_bytes())
    }

    /// Add proposals; a newer one for the same (collection, key, locale) replaces the older.
    pub fn merge(&mut self, new: Vec<Proposal>) {
        for p in new {
            self.proposals.retain(|o| !(o.collection == p.collection && o.key == p.key && o.locale == p.locale));
            self.proposals.push(p);
        }
        self.proposals.sort_by(|a, b| (&a.locale, &a.collection, &a.key).cmp(&(&b.locale, &b.collection, &b.key)));
        self.updated_ms = crate::db::now_ms();
    }

    /// Locale → (proposals, flagged).
    pub fn locales(&self) -> BTreeMap<String, (usize, usize)> {
        let mut m: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for p in &self.proposals {
            let e = m.entry(p.locale.clone()).or_default();
            e.0 += 1;
            if !p.flags.is_empty() {
                e.1 += 1;
            }
        }
        m
    }

    pub fn for_locale(&self, locale: &str) -> Vec<&Proposal> {
        self.proposals.iter().filter(|p| p.locale == locale).collect()
    }

    pub fn remove_locale(&mut self, locale: &str) -> usize {
        let before = self.proposals.len();
        self.proposals.retain(|p| p.locale != locale);
        self.updated_ms = crate::db::now_ms();
        before - self.proposals.len()
    }

    fn contains(&self, collection: &str, key: &str, locale: &str) -> bool {
        self.proposals.iter().any(|p| p.collection == collection && p.key == key && p.locale == locale)
    }
}

/// `localization_tables import` payload.
pub fn import_payload(props: &[&Proposal]) -> Value {
    let mut by: BTreeMap<&str, BTreeMap<&str, BTreeMap<&str, &str>>> = BTreeMap::new();
    for p in props {
        by.entry(&p.collection).or_default().entry(&p.key).or_default().insert(&p.locale, &p.text);
    }
    let collections: Vec<Value> = by
        .into_iter()
        .map(|(name, keys)| json!({ "name": name, "entries": keys.into_iter().map(|(k, v)| json!({ "key": k, "values": v })).collect::<Vec<_>>() }))
        .collect();
    json!({ "collections": collections })
}

// ------------------------------------------------------------------ checks

/// Tokens a translation must keep: `{…}` (format items / Smart Strings), `%s`/`%1$d`,
/// rich-text tags and escapes.
pub fn placeholders(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '{' if c.get(i + 1) != Some(&'{') => {
                let mut depth = 0;
                let start = i;
                while i < c.len() {
                    match c[i] {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                let tok: String = c[start..(i + 1).min(c.len())].iter().collect();
                // Smart String plural/choice bodies are translated; only the selector is fixed.
                let head: String = tok.split(':').next().unwrap_or(&tok).trim_end_matches('}').to_owned();
                out.insert(if tok.contains(':') { format!("{head}:…}}") } else { tok });
            }
            '%' if c.get(i + 1).is_some_and(|n| n.is_ascii_alphanumeric()) => {
                let start = i;
                i += 1;
                while i < c.len() && (c[i].is_ascii_digit() || c[i] == '$') {
                    i += 1;
                }
                out.insert(c[start..(i + 1).min(c.len())].iter().collect());
            }
            '<' if c[i..].contains(&'>') => {
                let start = i;
                while c[i] != '>' {
                    i += 1;
                }
                let tag: String = c[start..=i].iter().collect();
                // `<color=#fff>` vs `<color=red>` are the same tag for review purposes
                out.insert(tag.split('=').next().unwrap_or(&tag).trim_end_matches('>').to_owned() + ">");
            }
            '\\' if i + 1 < c.len() => {
                out.insert(c[i..=i + 1].iter().collect());
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Review flags for one translation.
pub fn check(p: &mut Proposal, max_growth_pct: u32) {
    let (src, dst) = (placeholders(&p.source), placeholders(&p.text));
    if src != dst {
        let lost: Vec<&String> = src.difference(&dst).collect();
        let extra: Vec<&String> = dst.difference(&src).collect();
        let mut f = String::from("placeholders differ");
        if !lost.is_empty() {
            f += &format!(" — missing {}", lost.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "));
        }
        if !extra.is_empty() {
            f += &format!(" — unexpected {}", extra.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "));
        }
        p.flags.push(f);
    }
    let (ls, lt) = (p.source.chars().count(), p.text.chars().count());
    // short labels grow a lot in relative terms ("Play" → "Spielen"); require a real difference too
    if ls >= 4 && lt >= ls + 4 && lt * 100 > ls * (100 + max_growth_pct as usize) {
        p.flags.push(format!("{}% longer than the source — check the UI fits", (lt * 100 / ls) - 100));
    }
    if p.text.trim().is_empty() {
        p.flags.push("empty translation".into());
    }
}

fn accent(c: char) -> char {
    const FROM: &str = "acdeghijklnorstuwyzACDEGHIJKLNORSTUWYZ";
    const TO: &str = "áçďéğĥíĵķľñöŕšťüŵýžÁÇĎÉĞĤÍĴĶĽÑÖŔŠŤÜŴÝŽ";
    FROM.chars().position(|f| f == c).and_then(|i| TO.chars().nth(i)).unwrap_or(c)
}

/// Pseudo-localize: accented Latin letters (Latin-1 / Extended-A only, so ordinary fonts have
/// the glyphs), placeholders/tags/escapes kept verbatim, wrapped in `[…]` and padded so the
/// result is at least 30 % longer than the source.
pub fn pseudo_localize(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let keep = placeholders(s);
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    'outer: while i < c.len() {
        for tok in keep.iter().filter(|t| !t.contains('…')) {
            let t: Vec<char> = tok.chars().collect();
            if c[i..].starts_with(&t) {
                out.extend(&t);
                i += t.len();
                continue 'outer;
            }
        }
        // `<color=#ff0>` style tags: copy the whole tag
        if c[i] == '<' && c[i..].contains(&'>') {
            while c[i] != '>' {
                out.push(c[i]);
                i += 1;
            }
            out.push('>');
            i += 1;
            continue;
        }
        // Smart String bodies `{n:plural:…}`: copy verbatim (selectors must not change)
        if c[i] == '{' {
            let mut depth = 0;
            while i < c.len() {
                out.push(c[i]);
                match c[i] {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            continue 'outer;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        out.push(accent(c[i]));
        i += 1;
    }
    let len = c.len();
    let target = (len * 13).div_ceil(10).max(len + 1);
    let pad = target.saturating_sub(len + 2);
    format!("[{out}{}]", "~".repeat(pad))
}

// ------------------------------------------------------------------ CSV

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// One collection as `Key,<source>,<locale>…` (UTF-8 with BOM so spreadsheet apps detect it;
/// the bridge's `localization_sync` reads the same header).
pub fn to_csv(c: &Collection, locales: &[String]) -> String {
    let mut out = String::from("\u{feff}");
    out += &std::iter::once("Key".to_owned()).chain(locales.iter().map(|l| csv_field(l))).collect::<Vec<_>>().join(",");
    out += "\n";
    for e in &c.entries {
        let mut row = vec![csv_field(&e.key)];
        row.extend(locales.iter().map(|l| csv_field(e.values.get(l).map(String::as_str).unwrap_or(""))));
        out += &row.join(",");
        out += "\n";
    }
    out
}

/// RFC 4180 records (quoted fields, `""`, embedded newlines, optional BOM, CRLF).
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = vec![];
    let mut rec: Vec<String> = vec![];
    let mut field = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut it = text.chars().peekable();
    while let Some(ch) = it.next() {
        if quoted {
            if ch == '"' {
                if it.peek() == Some(&'"') {
                    field.push('"');
                    it.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' => {
                quoted = true;
                started = true;
            }
            ',' => {
                rec.push(std::mem::take(&mut field));
                started = true;
            }
            '\r' => {}
            '\n' => {
                rec.push(std::mem::take(&mut field));
                if rec.len() > 1 || !rec[0].is_empty() {
                    records.push(std::mem::take(&mut rec));
                } else {
                    rec.clear();
                }
                started = false;
            }
            _ => {
                field.push(ch);
                started = true;
            }
        }
    }
    if started || !field.is_empty() || !rec.is_empty() {
        rec.push(field);
        if rec.len() > 1 || !rec[0].is_empty() {
            records.push(rec);
        }
    }
    records
}

/// A translator sheet: locale columns and `(key, locale → text)` rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sheet {
    pub locales: Vec<String>,
    pub rows: Vec<(String, BTreeMap<String, String>)>,
}

/// Header `Key,<code>…`; `English(en)` style headers are accepted too. `Id` columns are ignored.
pub fn from_csv(text: &str) -> Result<Sheet> {
    let recs = parse_csv(text);
    let header = recs.first().context("the CSV is empty")?;
    let key_col = header.iter().position(|h| h.trim().eq_ignore_ascii_case("key")).context("the CSV header needs a `Key` column")?;
    let mut cols = vec![];
    for (i, h) in header.iter().enumerate() {
        let h = h.trim();
        if i == key_col || h.eq_ignore_ascii_case("id") || h.is_empty() {
            continue;
        }
        let code = match (h.rfind('('), h.ends_with(')')) {
            (Some(o), true) => &h[o + 1..h.len() - 1],
            _ => h,
        };
        if !valid_locale(code) {
            bail!("CSV column `{h}` is not a locale (use the code, e.g. `fr` or `French(fr)`)");
        }
        cols.push((i, code.to_owned()));
    }
    let mut rows = vec![];
    for r in recs.iter().skip(1) {
        let Some(key) = r.get(key_col).map(|k| k.trim()).filter(|k| !k.is_empty()) else { continue };
        let values = cols.iter().filter_map(|(i, code)| r.get(*i).map(|v| (code.clone(), v.clone()))).collect();
        rows.push((key.to_owned(), values));
    }
    Ok(Sheet { locales: cols.into_iter().map(|(_, c)| c).collect(), rows })
}

/// Cells of `sheet` that differ from `current` for target locales (new or changed, non-empty).
pub fn csv_proposals(sheet: &Sheet, current: &Collection, source: &str) -> Vec<Proposal> {
    let mut out = vec![];
    for (key, values) in &sheet.rows {
        let Some(entry) = current.entries.iter().find(|e| &e.key == key) else { continue };
        let Some(src) = entry.value(source) else { continue };
        for (locale, text) in values {
            if locale == source || text.trim().is_empty() || entry.values.get(locale) == Some(text) {
                continue;
            }
            out.push(Proposal {
                collection: current.name.clone(),
                key: key.clone(),
                locale: locale.clone(),
                source: src.to_owned(),
                text: text.clone(),
                origin: "csv".into(),
                flags: vec![],
            });
        }
    }
    out
}

/// `Docs/Localization/<collection>.csv` (unsafe file-name characters replaced).
pub fn csv_rel(collection: &str) -> String {
    let safe: String = collection.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' }).collect();
    format!("{CSV_DIR}/{}.csv", safe.trim())
}

// ------------------------------------------------------------------ agent turn

pub const GLOSSARY_TEMPLATE: &str = "# Glossary\n\n\
Terms the localization autopilot and human translators must keep consistent — one row per term.\n\
`DO NOT TRANSLATE` keeps the term unchanged in every language. Add tone notes below the table.\n\n\
| Term | Meaning / context | Translations |\n\
|---|---|---|\n\
| (game title) | the game's name | DO NOT TRANSLATE |\n\n\
## Tone\n\n- (e.g. playful, informal \"you\"; short imperative button labels)\n";

/// `Docs/GLOSSARY.md` (created from [`GLOSSARY_TEMPLATE`] when missing) and its text.
pub fn ensure_glossary(root: &Path, rel: &str) -> Result<(PathBuf, String, bool)> {
    let p = root.join(rel);
    if let Ok(t) = std::fs::read_to_string(&p) {
        return Ok((p, t, false));
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, GLOSSARY_TEMPLATE).with_context(|| format!("writing {}", p.display()))?;
    Ok((p, GLOSSARY_TEMPLATE.to_owned(), true))
}

pub fn translation_schema() -> Value {
    let item = json!({
        "type": "object", "additionalProperties": false,
        "required": ["collection", "key", "locale", "text"],
        "properties": {
            "collection": {"type": "string"}, "key": {"type": "string"},
            "locale": {"type": "string"}, "text": {"type": "string"}
        }
    });
    json!({ "type": "object", "additionalProperties": false, "required": ["translations"], "properties": { "translations": { "type": "array", "items": item } } })
}

/// Agent prompts, each with at most `batch` (key × locale) translations.
pub fn translation_prompts(items: &[Missing], source: &str, glossary: &str, batch: usize) -> Vec<String> {
    let batch = batch.clamp(10, 1000);
    let mut chunks: Vec<Vec<&Missing>> = vec![];
    let mut units = 0;
    for m in items {
        if chunks.is_empty() || units + m.locales.len() > batch {
            chunks.push(vec![]);
            units = 0;
        }
        chunks.last_mut().unwrap().push(m);
        units += m.locales.len();
    }
    let n = chunks.len();
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, chunk)| {
            let lines: Vec<String> = chunk
                .iter()
                .map(|m| json!({ "collection": m.collection, "key": m.key, "source": m.source, "locales": m.locales, "smart": m.smart }).to_string())
                .collect();
            format!(
                "Translate the player-facing strings of this Unity game (batch {}/{n}) from `{source}`.\n\n\
                 Read Docs/GDD.md for setting and tone if it exists. Follow this glossary strictly:\n\n{glossary}\n\n\
                 Rules:\n\
                 - Return exactly one translation per requested (collection, key, locale) — use the locale codes as given.\n\
                 - Keep every placeholder byte-for-byte: {{0}}, {{name}}, Smart String selectors such as {{count:plural:…}} (translate only the plural forms inside), %s / %d, rich-text tags (<b>, <color=…>, <sprite=…>) and escapes like \\n.\n\
                 - UI space is limited: prefer the shortest natural phrasing; button labels stay short imperatives. More than ~1.3× the source length is likely to overflow.\n\
                 - Keep names and terms marked DO NOT TRANSLATE; use the glossary's translation for every listed term.\n\
                 - Match the source's capitalisation style and punctuation; use the locale's typographic conventions (e.g. French « » and spaces before ! ?).\n\
                 - Do not edit any file; just return the JSON.\n\n\
                 Strings (one JSON object per line: collection, key, source text, locales needed, smart = Smart String):\n{}",
                i + 1,
                lines.join("\n")
            )
        })
        .collect()
}

/// Keep only translations that were asked for (and are non-empty); attach review flags.
pub fn parse_translations(outs: &[Value], asked: &[Missing], max_growth_pct: u32) -> Vec<Proposal> {
    let want: HashSet<(&str, &str, &str)> =
        asked.iter().flat_map(|m| m.locales.iter().map(move |l| (m.collection.as_str(), m.key.as_str(), l.as_str()))).collect();
    let mut seen = HashSet::new();
    let mut out = vec![];
    for v in outs {
        for t in v["translations"].as_array().into_iter().flatten() {
            let (c, k, l, text) = (t["collection"].as_str(), t["key"].as_str(), t["locale"].as_str(), t["text"].as_str());
            let (Some(c), Some(k), Some(l), Some(text)) = (c, k, l, text) else { continue };
            if !want.contains(&(c, k, l)) || text.trim().is_empty() || !seen.insert((c.to_owned(), k.to_owned(), l.to_owned())) {
                continue;
            }
            let src = asked.iter().find(|m| m.collection == c && m.key == k).map(|m| m.source.clone()).unwrap_or_default();
            let mut p = Proposal { collection: c.into(), key: k.into(), locale: l.into(), source: src, text: text.into(), origin: "agent".into(), flags: vec![] };
            check(&mut p, max_growth_pct);
            out.push(p);
        }
    }
    out
}

/// UXML overflow check supplied by the app (`studio-media`'s layout renderer); it appends a
/// flag to every proposal whose text overflows its element.
pub type OverflowCheck = Arc<dyn Fn(&Path, &mut [Proposal]) + Send + Sync>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct L10nRunReport {
    pub strings: usize,
    pub missing: usize,
    pub proposed: usize,
    pub flagged: usize,
    pub pseudo: usize,
    pub glossary_created: bool,
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static REVIEW_QUEUE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn pseudo_proposals(tables: &Tables, source: &str) -> Vec<Proposal> {
    let mut out = vec![];
    for c in &tables.collections {
        for e in &c.entries {
            let Some(src) = e.value(source) else { continue };
            let text = pseudo_localize(src);
            if e.values.get(PSEUDO_LOCALE) == Some(&text) {
                continue;
            }
            out.push(Proposal { collection: c.name.clone(), key: e.key.clone(), locale: PSEUDO_LOCALE.into(), source: src.into(), text, origin: "pseudo".into(), flags: vec![] });
        }
    }
    out
}

impl Studio {
    fn l10n_bridge(&self, batch: bool) -> (UnityBridge, CallOptions) {
        let cfg = self.config();
        let b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        (b, CallOptions { timeout: Duration::from_secs(600), role: "studio".into(), allow_batch: batch && cfg.unity.allow_batch })
    }

    /// All string tables (Editor open, or batch mode when allowed).
    pub async fn l10n_export(&self) -> Result<Tables> {
        let (b, o) = self.l10n_bridge(true);
        let result = b.call("localization_tables", json!({ "action": "export" }), &o).await?;
        Self::read_localization_export(result.into_result()?)
    }

    pub(crate) async fn l10n_export_attached(&self) -> Result<Tables> {
        Self::read_localization_export(self.l10n_live_export().await?)
    }

    async fn l10n_live_export(&self) -> Result<Value> {
        let (b, mut o) = self.l10n_bridge(false);
        o.timeout = Duration::from_secs(15);
        if !b.is_online() {
            bail!("Attach the Unity Editor to load string tables");
        }
        let result = b.call_live("localization_tables", json!({ "action": "export" }), &o).await?;
        result.into_result()
    }

    fn read_localization_export(value: serde_json::Value) -> Result<Tables> {
        let t: Tables = serde_json::from_value(value).context("unexpected localization_tables result")?;
        if !t.available {
            bail!("com.unity.localization is not installed in this project — add it (Package Manager) and create Localization Settings first");
        }
        Ok(t)
    }

    async fn l10n_import(&self, props: &[&Proposal]) -> Result<Value> {
        let (b, o) = self.l10n_bridge(true);
        let args = json!({ "action": "import", "data": import_payload(props), "createLocales": true, "createCollections": false });
        b.call("localization_tables", args, &o).await?.into_result()
    }

    /// Translate every missing string into the configured locales and queue it for review.
    pub async fn l10n_translate_missing(self: Arc<Self>, overflow: Option<OverflowCheck>) -> Result<L10nRunReport> {
        if RUNNING.swap(true, Ordering::SeqCst) {
            bail!("a localization run is already in progress");
        }
        let _g = Guard;
        let root = self.paths.root.clone();
        let st = L10nSettings::load(&root);
        st.validate()?;
        if st.locales.is_empty() && !st.pseudo {
            bail!("add target locales first (Localization tab → Locales)");
        }
        let (_, glossary, created) = ensure_glossary(&root, &st.glossary)?;
        let tables = self.l10n_export().await?;
        let mut report = L10nRunReport { glossary_created: created, strings: tables.collections.iter().map(|c| c.entries.len()).sum(), ..Default::default() };
        if created {
            self.log(Level::Info, "l10n", format!("created {} — add your game's terms so translations stay consistent", st.glossary));
        }
        if st.pseudo {
            let ps = pseudo_proposals(&tables, &st.source);
            if !ps.is_empty() {
                let refs: Vec<&Proposal> = ps.iter().collect();
                self.l10n_import(&refs).await?;
            }
            report.pseudo = ps.len();
        }
        let pending = Pending::read(&root)?;
        let todo: Vec<Missing> = missing(&tables, &st.source, &st.locales)
            .into_iter()
            .filter_map(|mut m| {
                m.locales.retain(|l| !pending.contains(&m.collection, &m.key, l));
                (!m.locales.is_empty()).then_some(m)
            })
            .collect();
        report.missing = todo.iter().map(|m| m.locales.len()).sum();
        if todo.is_empty() {
            self.log(Level::Info, "l10n", format!("nothing to translate ({} strings, {} locale(s){})", report.strings, st.locales.len(), if report.pseudo > 0 { format!(", {} pseudo-localized", report.pseudo) } else { String::new() }));
            return Ok(report);
        }
        self.log(Level::Info, "l10n", format!("translating {} string(s) into {} …", report.missing, st.locales.join(", ")));
        let prompts = translation_prompts(&todo, &st.source, &glossary, st.batch_size);
        let outs = self.structured_turns(Role::UiDesign2d, "l10n", &prompts, translation_schema()).await?;
        let mut props = parse_translations(&outs, &todo, st.max_growth_pct);
        if let Some(check) = overflow {
            let r = root.clone();
            props = tokio::task::spawn_blocking(move || {
                check(&r, &mut props);
                props
            })
            .await?;
        }
        let _queue = REVIEW_QUEUE.lock().await;
        let mut pending = Pending::read(&root)?;
        props.retain(|p| !pending.contains(&p.collection, &p.key, &p.locale));
        report.proposed = props.len();
        report.flagged = props.iter().filter(|p| !p.flags.is_empty()).count();
        pending.merge(props);
        pending.save(&root)?;
        self.toast("Translations ready for review", &format!("{} translation(s), {} flagged — Localization tab", report.proposed, report.flagged));
        Ok(report)
    }

    pub fn l10n_pending(&self) -> Pending {
        Pending::load(&self.paths.root)
    }

    pub async fn l10n_review(&self, locale: String, proposals: &[Proposal]) -> Result<ReviewedTable> {
        let source_locale = L10nSettings::load(&self.paths.root).source;
        if !valid_locale(&locale) || !valid_locale(&source_locale) || locale.eq_ignore_ascii_case(&source_locale) {
            bail!("Choose different valid source and target locales.");
        }
        let value = self.l10n_live_export().await?;
        let supports_review = value["reviewedImport"] == true;
        let tables = Self::read_localization_export(value)?;
        let mut keys = HashSet::new();
        let mut cells = Vec::with_capacity(proposals.len());
        for proposal in proposals {
            if proposal.locale != locale || !keys.insert((&proposal.collection, &proposal.key)) {
                bail!("The reviewed batch contains a duplicate key or a different locale.");
            }
            let entry = tables.collections.iter()
                .find(|c| c.name == proposal.collection)
                .and_then(|c| c.entries.iter().find(|e| e.key == proposal.key))
                .filter(|e| e.values.get(&source_locale) == Some(&proposal.source))
                .with_context(|| format!(
                    "The Unity source changed for {} / {}. Refresh the proposal before applying.",
                    proposal.collection, proposal.key
                ))?;
            cells.push(ReviewedCell {
                collection: proposal.collection.clone(),
                key: proposal.key.clone(),
                id: entry.id,
                source: proposal.source.clone(),
                current: entry.values.get(&locale).cloned(),
                text: proposal.text.clone(),
            });
        }
        Ok(ReviewedTable { source_locale, locale, cells, can_apply: supports_review })
    }

    /// Import one locale's pending translations into the string tables.
    pub async fn l10n_accept(&self, locale: &str, reviewed: &[Proposal], tables: ReviewedTable) -> Result<usize> {
        let _queue = REVIEW_QUEUE.try_lock().context("Another localization operation is updating the review queue")?;
        let root = self.paths.root.clone();
        Pending::read(&root)?.verify_review(locale, reviewed)?;
        if !tables.can_apply {
            bail!("Update AgentBridge in the attached Unity project to apply translations.");
        }
        if tables.locale != locale || tables.source_locale != L10nSettings::load(&root).source
            || tables.cells.len() != reviewed.len() || tables.cells.iter().zip(reviewed).any(|(cell, row)| {
            cell.collection != row.collection || cell.key != row.key || cell.source != row.source || cell.text != row.text
        }) {
            bail!("The Unity review changed. Open Review again before applying.");
        }
        let (bridge, mut options) = self.l10n_bridge(false);
        options.timeout = Duration::from_secs(30);
        let args = json!({ "action": "import_reviewed", "review": tables });
        let r = bridge.call_live("localization_tables", args, &options).await?.into_result()?;
        let n = reviewed.len();
        let confirmed = ["added", "updated", "unchanged"].into_iter().try_fold(0u64, |count, field| {
            count.checked_add(r[field].as_u64()?)
        });
        if confirmed != Some(n as u64) || !r["skipped"].as_array().is_some_and(Vec::is_empty) {
            bail!("Unity did not confirm every reviewed translation. The queue was retained. Check the Unity tables and Console before retrying.");
        }
        let mut pending = Pending::read(&root)?;
        pending.verify_review(locale, reviewed).context("Unity confirmed the import, but the pending file changed. The queue was retained.")?;
        pending.remove_locale(locale);
        pending.save(&root)?;
        self.log(Level::Info, "l10n", format!("{locale}: {n} translation(s) confirmed by Unity ({} added, {} updated, {} unchanged)", r["added"], r["updated"], r["unchanged"]));
        Ok(n)
    }

    pub fn l10n_reject(&self, locale: &str, reviewed: &[Proposal]) -> Result<usize> {
        let _queue = REVIEW_QUEUE.try_lock().context("Another localization operation is updating the review queue")?;
        let mut pending = Pending::read(&self.paths.root)?;
        pending.verify_review(locale, reviewed)?;
        let n = pending.remove_locale(locale);
        pending.save(&self.paths.root)?;
        self.log(Level::Info, "l10n", format!("{locale}: {n} pending translation(s) rejected"));
        Ok(n)
    }

    /// Pseudo-localize every source string into `en-XA` now (no review).
    pub async fn l10n_pseudo(&self) -> Result<usize> {
        let st = L10nSettings::load(&self.paths.root);
        let tables = self.l10n_export().await?;
        let ps = pseudo_proposals(&tables, &st.source);
        if !ps.is_empty() {
            let refs: Vec<&Proposal> = ps.iter().collect();
            self.l10n_import(&refs).await?;
        }
        self.log(Level::Info, "l10n", format!("{PSEUDO_LOCALE}: {} pseudo-localized string(s) — switch the game to {PSEUDO_LOCALE} to spot hard-coded text and tight layouts", ps.len()));
        Ok(ps.len())
    }

    /// Write `Docs/Localization/<collection>.csv` (source + target locales) for translators.
    pub async fn l10n_export_csv(&self) -> Result<Vec<String>> {
        let st = L10nSettings::load(&self.paths.root);
        let tables = self.l10n_export().await?;
        let mut locales = vec![st.source.clone()];
        locales.extend(st.locales.iter().cloned());
        let mut written = vec![];
        for c in &tables.collections {
            let mut cols = locales.clone();
            for l in &c.locales {
                if !cols.contains(l) && l != PSEUDO_LOCALE {
                    cols.push(l.clone());
                }
            }
            let rel = csv_rel(&c.name);
            let p = self.paths.root.join(&rel);
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d)?;
            }
            crate::unity::atomic_write(&p, to_csv(c, &cols).as_bytes())?;
            written.push(rel);
        }
        self.log(Level::Info, "l10n", format!("wrote {} — send them to translators, then Import CSV", written.join(", ")));
        Ok(written)
    }

    /// Read `Docs/Localization/*.csv`; changed target cells become pending proposals.
    pub async fn l10n_import_csv(&self, overflow: Option<OverflowCheck>) -> Result<usize> {
        let root = self.paths.root.clone();
        let st = L10nSettings::load(&root);
        let tables = self.l10n_export().await?;
        let mut props = vec![];
        for c in &tables.collections {
            let p = root.join(csv_rel(&c.name));
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            let sheet = from_csv(&text).with_context(|| format!("reading {}", p.display()))?;
            props.extend(csv_proposals(&sheet, c, &st.source));
        }
        for p in &mut props {
            check(p, st.max_growth_pct);
        }
        if let Some(check) = overflow {
            let r = root.clone();
            props = tokio::task::spawn_blocking(move || {
                check(&r, &mut props);
                props
            })
            .await?;
        }
        let n = props.len();
        let _queue = REVIEW_QUEUE.lock().await;
        let mut pending = Pending::read(&root)?;
        pending.merge(props);
        pending.save(&root)?;
        self.log(Level::Info, "l10n", format!("{n} changed translation(s) from {CSV_DIR}/ queued for review"));
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_review_expires_when_one_of_its_proposals_changes() {
        let mut pending = Pending::default();
        let french = Proposal {
            collection: "UI".into(), key: "start".into(), locale: "fr".into(),
            source: "Start".into(), text: "Démarrer".into(), ..Default::default()
        };
        let reviewed = vec![french.clone()];
        pending.merge(reviewed.clone());
        assert!(pending.verify_review("fr", &reviewed).is_ok());
        pending.merge(vec![Proposal { locale: "it".into(), text: "Avvia".into(), ..french.clone() }]);
        assert!(pending.verify_review("fr", &reviewed).is_ok());
        pending.merge(vec![Proposal { text: "Commencer".into(), ..french }]);
        assert!(pending.verify_review("fr", &reviewed).is_err());
        assert!(pending.verify_review("fr", &[]).is_err());
    }

    fn tables() -> Tables {
        serde_json::from_value(json!({
            "available": true, "locales": ["en", "fr"],
            "collections": [{
                "name": "UI", "locales": ["en", "fr"],
                "entries": [
                    {"key": "menu.play", "id": 1, "values": {"en": "Play", "fr": "Jouer"}},
                    {"key": "menu.quit", "id": 2, "values": {"en": "Quit, then \"rest\"", "fr": ""}},
                    {"key": "hud.coins", "id": 3, "smart": true, "values": {"en": "{count:plural:1 coin|{} coins}"}},
                    {"key": "orphan", "id": 4, "values": {"fr": "seul"}}
                ]
            }]
        }))
        .unwrap()
    }

    #[test]
    fn missing_strings_per_locale() {
        let m = missing(&tables(), "en", &["fr".into(), "de".into()]);
        assert_eq!(m.len(), 3, "orphan has no source text");
        assert_eq!((m[0].key.as_str(), m[0].locales.clone()), ("menu.play", vec!["de".to_string()]));
        assert_eq!(m[1].locales, ["fr", "de"], "empty values count as missing");
        assert!(m[2].smart);
    }

    #[test]
    fn csv_round_trip() {
        let t = tables();
        let cols: Vec<String> = ["en", "fr", "de"].map(String::from).to_vec();
        let csv = to_csv(&t.collections[0], &cols);
        assert!(csv.starts_with("\u{feff}Key,en,fr,de\n"));
        assert!(csv.contains("menu.quit,\"Quit, then \"\"rest\"\"\",,\n"), "{csv}");
        let sheet = from_csv(&csv).unwrap();
        assert_eq!(sheet.locales, cols);
        assert_eq!(sheet.rows.len(), 4);
        for (e, (key, values)) in t.collections[0].entries.iter().zip(&sheet.rows) {
            assert_eq!(&e.key, key);
            for l in &cols {
                assert_eq!(values.get(l).map(String::as_str).unwrap_or(""), e.values.get(l).map(String::as_str).unwrap_or(""), "{key}/{l}");
            }
        }
        // translators fill cells (CRLF line endings, embedded newline, French(fr) header) → proposals for changed cells only
        let edited = "Key,English(en),French(fr),de\r\nmenu.play,Play,Jouer,Spielen\r\nmenu.quit,\"Quit, then \"\"rest\"\"\",\"Quitter,\npuis repos\",\r\nunknown,x,y,z\r\n";
        let sheet = from_csv(edited).unwrap();
        assert_eq!(sheet.locales, ["en", "fr", "de"]);
        let props = csv_proposals(&sheet, &t.collections[0], "en");
        let got: Vec<(&str, &str, &str)> = props.iter().map(|p| (p.key.as_str(), p.locale.as_str(), p.text.as_str())).collect();
        assert_eq!(got, [("menu.play", "de", "Spielen"), ("menu.quit", "fr", "Quitter,\npuis repos")]);
        assert!(props.iter().all(|p| p.origin == "csv" && !p.source.is_empty()));
        assert!(from_csv("Name,fr\nx,y\n").is_err(), "Key column required");
        assert!(from_csv("Key,Notes\nx,y\n").is_err(), "non-locale column");
        assert_eq!(csv_rel("UI/Menus: Main"), "Docs/Localization/UI_Menus_ Main.csv");
    }

    #[test]
    fn pseudo_localization_is_accented_longer_and_keeps_placeholders() {
        let p = pseudo_localize("Hello {name}, you have %d <b>coins</b>\\n");
        assert!(p.starts_with("[Ĥéľľö {name}, ýöü ĥávé %d <b>çöíñš</b>\\n"), "{p}");
        assert!(p.contains("{name}") && p.contains("%d") && p.contains("<b>") && p.contains("</b>") && p.contains("\\n"), "{p}");
        assert!(p.ends_with(']'));
        let src_len = "Hello {name}, you have %d <b>coins</b>\\n".chars().count();
        assert!(p.chars().count() * 10 >= src_len * 13, "≥ 30 % longer: {p}");
        assert_eq!(placeholders(&p), placeholders("Hello {name}, you have %d <b>coins</b>\\n"));
        // Smart String bodies stay verbatim; tags with values too
        let s = pseudo_localize("{count:plural:1 coin|{} coins} <color=#ff0>gold</color>");
        assert!(s.contains("{count:plural:1 coin|{} coins}") && s.contains("<color=#ff0>"), "{s}");
        assert!(pseudo_localize("OK").chars().count() >= 3);
        assert_eq!(pseudo_localize(""), "");
        // only Latin-1 / Latin Extended-A output (common game fonts have these glyphs)
        assert!(pseudo_localize("The quick brown fox jumps over the lazy dog").chars().all(|c| (c as u32) < 0x180));
    }

    #[test]
    fn review_flags() {
        let mut p = Proposal { source: "Score: {0}".into(), text: "Punkte: {1}".into(), ..Default::default() };
        check(&mut p, 60);
        assert_eq!(p.flags.len(), 1);
        assert!(p.flags[0].contains("missing {0}") && p.flags[0].contains("unexpected {1}"), "{:?}", p.flags);
        let mut long = Proposal { source: "Start".into(), text: "Commencer la partie maintenant".into(), ..Default::default() };
        check(&mut long, 60);
        assert!(long.flags[0].contains("% longer than the source"), "{:?}", long.flags);
        let mut ok = Proposal { source: "Start game".into(), text: "Spiel starten".into(), ..Default::default() };
        check(&mut ok, 60);
        assert!(ok.flags.is_empty());
        // Smart String plural bodies may change, selectors may not
        assert_eq!(placeholders("{count:plural:1 coin|{} coins}"), placeholders("{count:plural:1 pièce|{} pièces}"));
        assert_ne!(placeholders("{count:plural:a|b}"), placeholders("{n:plural:a|b}"));
        assert_eq!(placeholders("<color=red>x</color>"), placeholders("<color=#f00>y</color>"));
    }

    #[test]
    fn translations_are_filtered_to_what_was_asked() {
        let asked = missing(&tables(), "en", &["fr".into(), "de".into()]);
        let outs = vec![json!({"translations": [
            {"collection": "UI", "key": "menu.quit", "locale": "fr", "text": "Quitter"},
            {"collection": "UI", "key": "menu.quit", "locale": "fr", "text": "Dupe"},
            {"collection": "UI", "key": "menu.play", "locale": "fr", "text": "Not asked"},
            {"collection": "UI", "key": "menu.play", "locale": "de", "text": "Spielen"},
            {"collection": "UI", "key": "hud.coins", "locale": "de", "text": "{count:plural:1 Münze|{} Münzen}"},
            {"collection": "UI", "key": "menu.quit", "locale": "de", "text": "  "},
            {"collection": "Other", "key": "menu.quit", "locale": "de", "text": "x"}
        ]})];
        let props = parse_translations(&outs, &asked, 60);
        let got: Vec<(&str, &str, &str)> = props.iter().map(|p| (p.key.as_str(), p.locale.as_str(), p.text.as_str())).collect();
        assert_eq!(got, [("menu.quit", "fr", "Quitter"), ("menu.play", "de", "Spielen"), ("hud.coins", "de", "{count:plural:1 Münze|{} Münzen}")]);
        assert!(props.iter().all(|p| p.flags.is_empty() && !p.source.is_empty()), "{props:?}");
        // prompts are chunked by (key × locale) units and carry the glossary
        let prompts = translation_prompts(&asked, "en", "| Coin | currency | DO NOT TRANSLATE |", 10);
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("DO NOT TRANSLATE") && prompts[0].contains("\"key\":\"menu.quit\""));
        let many: Vec<Missing> = (0..25).map(|i| Missing { collection: "UI".into(), key: format!("k{i}"), source: "x".into(), smart: false, locales: vec!["fr".into()] }).collect();
        assert_eq!(translation_prompts(&many, "en", "", 10).len(), 3);
        assert_eq!(translation_schema()["properties"]["translations"]["items"]["required"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn pending_review_queue() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let mut pend = Pending::load(root);
        assert!(pend.proposals.is_empty());
        let p = |k: &str, l: &str, t: &str| Proposal { collection: "UI".into(), key: k.into(), locale: l.into(), text: t.into(), ..Default::default() };
        pend.merge(vec![p("a", "fr", "un"), p("b", "fr", "deux"), p("a", "de", "eins")]);
        pend.merge(vec![Proposal { flags: vec!["x".into()], ..p("a", "fr", "UN") }]);
        pend.save(root).unwrap();
        let mut pend = Pending::load(root);
        assert_eq!(pend.proposals.len(), 3, "same key+locale replaced");
        assert_eq!(pend.for_locale("fr").iter().find(|p| p.key == "a").unwrap().text, "UN");
        assert_eq!(pend.locales(), BTreeMap::from([("de".to_string(), (1, 0)), ("fr".to_string(), (2, 1))]));
        let payload = import_payload(&pend.for_locale("fr"));
        assert_eq!(payload, json!({"collections": [{"name": "UI", "entries": [{"key": "a", "values": {"fr": "UN"}}, {"key": "b", "values": {"fr": "deux"}}]}]}));
        assert_eq!(pend.remove_locale("fr"), 2);
        assert_eq!(pend.proposals.len(), 1);
        // pseudo proposals skip strings already up to date
        let mut t = tables();
        t.collections[0].entries[0].values.insert(PSEUDO_LOCALE.into(), pseudo_localize("Play"));
        let ps = pseudo_proposals(&t, "en");
        assert_eq!(ps.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), ["menu.quit", "hud.coins"]);
    }

    #[test]
    fn settings_and_glossary() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let mut s = L10nSettings::load(root);
        assert_eq!(s, L10nSettings::default());
        s.locales = s.parse_locales("fr, de ja;pt-BR fr en").unwrap();
        assert_eq!(s.locales, ["fr", "de", "ja", "pt-BR"]);
        assert!(s.parse_locales("french").is_err());
        s.pseudo = true;
        s.save(root).unwrap();
        assert_eq!(L10nSettings::load(root), s);
        let bad = L10nSettings { locales: vec!["en".into()], ..Default::default() };
        assert!(bad.save(root).is_err(), "target = source");
        for ok in ["en", "fr", "pt-BR", "zh-Hans", "en-XA", "es-419"] {
            assert!(valid_locale(ok), "{ok}");
        }
        for bad in ["", "e", "english", "en_US", "en-", "fr-ü"] {
            assert!(!valid_locale(bad), "{bad}");
        }
        let (p, text, created) = ensure_glossary(root, "Docs/GLOSSARY.md").unwrap();
        assert!(created && p.is_file() && text.contains("DO NOT TRANSLATE"));
        std::fs::write(&p, "# mine").unwrap();
        let (_, text, created) = ensure_glossary(root, "Docs/GLOSSARY.md").unwrap();
        assert!(!created && text == "# mine", "never overwritten");
    }
}
