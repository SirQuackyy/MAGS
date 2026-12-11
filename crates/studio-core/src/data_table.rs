//! CSV data tables for the Balance panel and the bridge's `data_table` command: one row per
//! ScriptableObject asset (`guid`, `path`, then serialized property paths). RFC 4180 CSV
//! (quoted fields, doubled quotes, CRLF or LF, optional UTF-8 BOM) so the files open in
//! any spreadsheet and round-trip byte-for-byte through the studio.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// Key columns written by the bridge before the property columns.
pub const KEY_COLUMNS: [&str; 2] = ["guid", "path"];

/// Default folder for exported tables, relative to the project root.
pub const TABLES_DIR: &str = "Design/balance/tables";

const MAX_CELLS: usize = 2_000_000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// Parse CSV text. Every row is padded/truncated to the header width; a ragged row is an error
/// only when it is *longer* than the header (data would be lost).
pub fn parse_csv(text: &str) -> Result<Table> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records: Vec<Vec<String>> = vec![];
    let mut field = String::new();
    let mut record: Vec<String> = vec![];
    let mut quoted = false;
    let mut at_field_start = true;
    let mut cells = 0usize;
    let mut chars = text.chars().peekable();
    let mut line = 1usize;
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push('\n');
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if at_field_start => {
                quoted = true;
                at_field_start = false;
            }
            '"' => bail!("line {line}: stray quote inside an unquoted field"),
            ',' => {
                record.push(std::mem::take(&mut field));
                at_field_start = true;
                cells += 1;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
                at_field_start = true;
                cells += 1;
                line += 1;
            }
            _ => {
                field.push(c);
                at_field_start = false;
            }
        }
        if cells > MAX_CELLS {
            bail!("table has more than {MAX_CELLS} cells");
        }
    }
    if quoted {
        bail!("unterminated quoted field at end of file");
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    // drop blank lines
    records.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    let mut it = records.into_iter();
    let header = it.next().unwrap_or_default();
    if header.is_empty() {
        return Ok(Table::default());
    }
    let mut rows = vec![];
    for (i, mut r) in it.enumerate() {
        if r.len() > header.len() {
            bail!("row {} has {} cells but the header has {}", i + 2, r.len(), header.len());
        }
        r.resize(header.len(), String::new());
        rows.push(r);
    }
    Ok(Table { header, rows })
}

fn quote(cell: &str) -> std::borrow::Cow<'_, str> {
    let needs = cell.contains([',', '"', '\n', '\r']) || cell.starts_with(' ') || cell.ends_with(' ');
    if needs {
        format!("\"{}\"", cell.replace('"', "\"\"")).into()
    } else {
        cell.into()
    }
}

/// Serialize with LF line endings (Unity and git both keep them stable).
pub fn to_csv(t: &Table) -> String {
    let mut out = String::new();
    for r in std::iter::once(&t.header).chain(&t.rows) {
        let line: Vec<_> = r.iter().map(|c| quote(c)).collect();
        out.push_str(&line.join(","));
        out.push('\n');
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnStats {
    pub column: usize,
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}

/// Parse a numeric cell (invariant culture, as the bridge writes them).
pub fn number(cell: &str) -> Option<f64> {
    let t = cell.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

impl Table {
    pub fn column(&self, name: &str) -> Option<usize> {
        self.header.iter().position(|h| h == name)
    }

    /// True when every non-empty cell parses as a number (and there is at least one).
    pub fn is_numeric(&self, col: usize) -> bool {
        let mut any = false;
        for r in &self.rows {
            let c = r.get(col).map(String::as_str).unwrap_or("");
            if c.trim().is_empty() {
                continue;
            }
            if number(c).is_none() {
                return false;
            }
            any = true;
        }
        any
    }

    /// min / max / mean of a numeric column (`None` for text columns).
    pub fn stats(&self, col: usize) -> Option<ColumnStats> {
        if KEY_COLUMNS.contains(&self.header.get(col)?.as_str()) || !self.is_numeric(col) {
            return None;
        }
        let vals: Vec<f64> = self.rows.iter().filter_map(|r| r.get(col).and_then(|c| number(c))).collect();
        if vals.is_empty() {
            return None;
        }
        let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
        let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        Some(ColumnStats { column: col, count: vals.len(), min, max, mean })
    }

    /// Stable sort by a column: numerically when the column is numeric, else case-insensitively.
    pub fn sort_by(&mut self, col: usize, descending: bool) {
        let numeric = self.is_numeric(col);
        self.rows.sort_by(|a, b| {
            let (x, y) = (a.get(col).map(String::as_str).unwrap_or(""), b.get(col).map(String::as_str).unwrap_or(""));
            let dir = |o: std::cmp::Ordering| if descending { o.reverse() } else { o };
            if numeric {
                // empty cells sort last in both directions
                match (number(x), number(y)) {
                    (Some(p), Some(q)) => dir(p.total_cmp(&q)),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            } else {
                dir(x.to_lowercase().cmp(&y.to_lowercase()))
            }
        });
    }

    /// Row index by asset GUID (column `guid`).
    pub fn row_by_guid(&self, guid: &str) -> Option<usize> {
        let g = self.column("guid")?;
        self.rows.iter().position(|r| r.get(g).map(String::as_str) == Some(guid))
    }

    /// Cells that differ from `base`, matched by GUID: `(guid, column name, old, new)`.
    /// Rows or columns missing from `base` are reported with an empty old value.
    pub fn changes_since(&self, base: &Table) -> Vec<(String, String, String, String)> {
        let Some(g) = self.column("guid") else { return vec![] };
        let mut out = vec![];
        for r in &self.rows {
            let guid = r.get(g).cloned().unwrap_or_default();
            let old = base.row_by_guid(&guid).map(|i| &base.rows[i]);
            for (ci, name) in self.header.iter().enumerate() {
                if KEY_COLUMNS.contains(&name.as_str()) {
                    continue;
                }
                let new = r.get(ci).cloned().unwrap_or_default();
                let before = old.and_then(|o| base.column(name).and_then(|bc| o.get(bc).cloned())).unwrap_or_default();
                if before != new {
                    out.push((guid.clone(), name.clone(), before, new));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_round_trip_is_byte_exact() {
        let t = Table {
            header: vec!["guid".into(), "path".into(), "displayName".into(), "damage".into(), "tags".into()],
            rows: vec![
                vec!["a1".into(), "Assets/_Project/Data/Sword.asset".into(), "Sword, \"Big\"".into(), "12.5".into(), "line1\nline2".into()],
                vec!["b2".into(), "Assets/_Project/Data/Bow.asset".into(), " padded ".into(), "-3".into(), "".into()],
            ],
        };
        let text = to_csv(&t);
        assert_eq!(parse_csv(&text).unwrap(), t);
        assert_eq!(to_csv(&parse_csv(&text).unwrap()), text, "stable on re-save");
        assert!(text.contains("\"Sword, \"\"Big\"\"\""));
    }

    #[test]
    fn csv_parsing_edge_cases() {
        let t = parse_csv("\u{feff}a,b\r\n1,2\r\n\r\n3\n").unwrap();
        assert_eq!(t.header, ["a", "b"]);
        assert_eq!(t.rows, vec![vec!["1", "2"], vec!["3", ""]]);
        assert!(parse_csv("a\n1,2\n").unwrap_err().to_string().contains("row 2"));
        assert!(parse_csv("a\n\"open\n").is_err());
        assert!(parse_csv("a\nx\"y\n").is_err());
        assert_eq!(parse_csv("").unwrap(), Table::default());
        assert_eq!(parse_csv("a,b").unwrap().header, ["a", "b"], "no trailing newline");
    }

    #[test]
    fn stats_sort_and_changes() {
        let mut t = parse_csv("guid,path,name,hp\ng1,p1,Orc,30\ng2,p2,bat,5\ng3,p3,Ant,\ng4,p4,Yeti,120\n").unwrap();
        let hp = t.column("hp").unwrap();
        assert!(t.is_numeric(hp) && !t.is_numeric(2));
        let s = t.stats(hp).unwrap();
        assert_eq!((s.count, s.min, s.max), (3, 5.0, 120.0));
        assert!((s.mean - 155.0 / 3.0).abs() < 1e-9);
        assert!(t.stats(0).is_none(), "key columns have no stats");
        let base = t.clone();
        t.sort_by(hp, false);
        assert_eq!(t.rows.iter().map(|r| r[2].as_str()).collect::<Vec<_>>(), ["bat", "Orc", "Yeti", "Ant"], "numeric, blanks last");
        t.sort_by(2, false);
        assert_eq!(t.rows[0][2], "Ant", "case-insensitive text sort");
        t.sort_by(hp, true);
        assert_eq!(t.rows[0][2], "Yeti");
        let i = t.row_by_guid("g2").unwrap();
        t.rows[i][hp] = "7".into();
        assert_eq!(t.changes_since(&base), vec![("g2".into(), "hp".into(), "5".into(), "7".into())]);
    }
}
