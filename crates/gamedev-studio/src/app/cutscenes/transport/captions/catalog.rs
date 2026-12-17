//! Read the same local translator exports as the Localization workspace.
//! They are snapshots, never a claim about installed locales or live subtitles.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
};
use studio_core::l10n;

type Checked<T> = Result<T, &'static str>;
const LARGE: &str = "Translation preview limit reached";
const INVALID: &str = "Check the localization CSV format";
const CHANGED: &str = "Localization files changed · Refresh";
const LOCAL: &str = "Use local unlinked CSV files";
const MISSING: &str = "No matching keys in Docs/Localization";
const FILE_LIMIT: u64 = 512 * 1024;
const TOTAL_LIMIT: u64 = 2 * 1024 * 1024;
const MAX_TEXT: usize = 4096;

struct Translation {
    table: String,
    cells: BTreeMap<String, String>,
}

#[derive(Default)]
struct Exports {
    // A line id names no collection. Never silently choose the first matching row.
    rows: BTreeMap<String, Option<Translation>>,
    locales: Vec<String>,
}

fn files(root: &Path) -> Checked<Vec<PathBuf>> {
    let mut folder = root.to_owned();
    for part in l10n::CSV_DIR.split('/') {
        folder.push(part);
        match folder.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(MISSING),
            Ok(m) if m.is_dir() && folder.canonicalize().ok().as_ref() == Some(&folder) => (),
            _ => return Err(LOCAL),
        }
    }
    let mut paths = Vec::new();
    for (n, entry) in fs::read_dir(folder).map_err(|_| LOCAL)?.enumerate() {
        if n >= 256 {
            return Err(LARGE);
        }
        let path = entry.map_err(|_| CHANGED)?.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
        {
            if paths.len() >= 32 {
                return Err(LARGE);
            }
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

fn stamp(path: &Path) -> Checked<waves::Stamp> {
    let meta = path.symlink_metadata().map_err(|_| CHANGED)?;
    if !meta.is_file() || path.canonicalize().ok().as_deref() != Some(path) {
        return Err(LOCAL);
    }
    if meta.len() > FILE_LIMIT {
        return Err(LARGE);
    }
    waves::Stamp::file(&meta).map_err(|_| CHANGED)
}

// l10n::from_csv is intentionally permissive for imports. For on-screen
// attribution also reject broken quoting, ambiguous headers and ragged lines.
fn sheet(text: &str) -> Checked<l10n::Sheet> {
    let mut quoted = false;
    let mut start = true;
    let mut closed = false;
    let mut cells = 1;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
            }
            '"' if quoted => {
                quoted = false;
                closed = true;
            }
            _ if quoted => (),
            '"' if start => {
                quoted = true;
                start = false;
            }
            ',' | '\n' | '\r' => {
                cells += 1;
                if cells > 65536 {
                    return Err(LARGE);
                }
                start = true;
                closed = false;
            }
            '"' => return Err(INVALID),
            _ if closed => return Err(INVALID),
            _ => start = false,
        }
    }
    if quoted || text.contains('\0') {
        return Err(INVALID);
    }
    let rows = l10n::parse_csv(text);
    let header = rows.first().ok_or(INVALID)?;
    if header.len() > 34 || rows.len() > 16385 {
        return Err(LARGE);
    }
    if header
        .iter()
        .filter(|h| h.trim().eq_ignore_ascii_case("key"))
        .count()
        != 1
        || header.iter().any(|h| h.trim().is_empty())
        || rows.iter().any(|r| r.len() != header.len())
    {
        return Err(INVALID);
    }
    drop(rows);
    let sheet = l10n::from_csv(text).map_err(|_| INVALID)?;
    let codes: BTreeSet<_> = sheet
        .locales
        .iter()
        .map(|l| l.to_ascii_lowercase())
        .collect();
    if codes.len() != sheet.locales.len() || codes.is_empty() || codes.iter().any(|c| c.len() > 24)
    {
        return Err(INVALID);
    }
    Ok(sheet)
}

impl Exports {
    fn read(root: &Path, lines: &BTreeSet<&str>) -> Checked<Self> {
        let paths = files(root)?;
        let mut bytes = 0;
        let mut exports = Self::default();
        let mut seen = Vec::new();
        for path in &paths {
            let before = stamp(path)?;
            let file = fs::File::open(path).map_err(|_| CHANGED)?;
            let meta = file.metadata().map_err(|_| CHANGED)?;
            if waves::Stamp::file(&meta).map_err(|_| CHANGED)? != before {
                return Err(CHANGED);
            }
            bytes += meta.len();
            if bytes > TOTAL_LIMIT {
                return Err(LARGE);
            }
            let mut body = String::new();
            file.take(meta.len() + 1)
                .read_to_string(&mut body)
                .map_err(|_| INVALID)?;
            if body.len() as u64 != meta.len() {
                return Err(CHANGED);
            }
            seen.push(before);
            let name = path
                .file_name()
                .and_then(|p| p.to_str())
                .filter(|s| s.len() <= 160 && !s.chars().any(char::is_control))
                .ok_or(INVALID)?;
            let deck = sheet(&body)?;
            let mut matched = false;
            for (line, cells) in deck.rows {
                if lines.contains(line.as_str()) {
                    matched = true;
                    exports
                        .rows
                        .entry(line)
                        .and_modify(|v| *v = None)
                        .or_insert_with(|| {
                            Some(Translation {
                                table: name.to_owned(),
                                cells,
                            })
                        });
                }
            }
            if matched {
                for locale in deck.locales {
                    if exports
                        .locales
                        .iter()
                        .any(|old| old.eq_ignore_ascii_case(&locale) && *old != locale)
                    {
                        return Err(INVALID);
                    }
                    if !exports.locales.contains(&locale) {
                        if exports.locales.len() == 32 {
                            return Err(LARGE);
                        }
                        exports.locales.push(locale);
                    }
                }
            }
        }
        if files(root)? != paths || paths.iter().zip(seen).any(|(p, s)| stamp(p) != Ok(s)) {
            return Err(CHANGED);
        }
        if exports.locales.is_empty() {
            return Err(MISSING);
        }
        Ok(exports)
    }
}

struct Line {
    speaker: Option<String>,
    text: Option<String>,
}

pub(super) struct Catalog {
    lines: BTreeMap<String, BTreeMap<String, Option<Line>>>,
    exports: Checked<Exports>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Caption {
    pub(super) heading: String,
    pub(super) text: String,
    pub(super) source: String,
    pub(super) warning: bool,
}

fn limit(s: &str, cap: usize) -> String {
    let mut chars = s.chars();
    let mut label: String = chars.by_ref().take(cap).collect();
    if chars.next().is_some() {
        label.push('…');
    }
    label
}

impl Catalog {
    pub(super) fn read(root: &Path, script: CutsceneScript) -> Self {
        let mut lines = BTreeMap::new();
        for shot in script.shots {
            let mut by_key = BTreeMap::new();
            for line in shot.dialogue {
                by_key
                    .entry(line.line)
                    .and_modify(|v| *v = None)
                    .or_insert_with(|| {
                        Some(Line {
                            speaker: line.speaker,
                            text: line.text,
                        })
                    });
            }
            lines.insert(shot.id, by_key);
        }
        let keys = lines
            .values()
            .flat_map(|set| set.keys().map(String::as_str))
            .collect();
        let exports = Exports::read(root, &keys);
        Self { lines, exports }
    }

    pub(super) fn locales(&self) -> &[String] {
        self.exports
            .as_ref()
            .map_or(&[], |db| db.locales.as_slice())
    }

    pub(super) fn preview(
        &self,
        shot: &str,
        key: &str,
        time: f64,
        locale: Option<&str>,
    ) -> Caption {
        let line = self
            .lines
            .get(shot)
            .and_then(|s| s.get(key))
            .and_then(Option::as_ref);
        let mut out = Caption {
            heading: format!("{key} · {time:.3} s"),
            text: "Missing or ambiguous dialogue ID".into(),
            source: "Saved script".into(),
            warning: true,
        };
        let Some(line) = line else {
            return out;
        };
        if let Some(speaker) = line.speaker.as_deref().filter(|v| !v.trim().is_empty()) {
            out.heading = format!("{} · {}", limit(speaker, 64), out.heading);
        }
        let original = line.text.as_deref().filter(|v| !v.trim().is_empty());
        out.text = limit(original.unwrap_or("No script subtitle"), MAX_TEXT);
        let db = match &self.exports {
            Ok(db) => db,
            Err(reason) => {
                out.source = format!("Saved script · {reason}");
                return out;
            }
        };
        let Some(code) = locale else {
            out.warning = original.is_none();
            return out;
        };
        let reason = match db.rows.get(key) {
            Some(None) => "Duplicate CSV key",
            Some(Some(row)) => match row.cells.get(code).filter(|s| !s.trim().is_empty()) {
                Some(text) => {
                    out.source = format!("CSV snapshot · {}", row.table);
                    out.text = limit(text, MAX_TEXT);
                    out.warning = false;
                    return out;
                }
                None => "Missing translation",
            },
            None => "Missing CSV key",
        };
        out.source = format!(
            "{reason} · {}",
            if original.is_some() {
                "Using script"
            } else {
                "No fallback"
            }
        );
        out
    }
}
