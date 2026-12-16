//! Connect C# syntax declarations to serialized components via their
//! importer GUID. Never parse display names as IDs or edit Unity files.
use super::*;
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};
static HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^--- !u!(\d+) &(-?\d+)(?: stripped)?\s*$").unwrap());
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*m_Script:\s*\{fileID:\s*11500000,\s*guid:\s*([a-fA-F0-9]{32})[,}]").unwrap()
});
static OWNER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*m_GameObject:\s*\{fileID:\s*(-?\d+)\}").unwrap());
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub source: String,
    pub asset: String,
    pub guid: String,
    pub component: String,
    pub game_object: Option<String>,
}
pub(super) fn record(c: &Connection, path: &str, file: &Path) -> Result<()> {
    if std::fs::metadata(file)?.len() > 64 * 1024 * 1024 {
        return Ok(());
    }
    let Ok(text) = std::fs::read_to_string(file) else {
        return Ok(());
    };
    if !text.starts_with("%YAML") {
        return Ok(());
    }
    let mut component = None;
    let mut guid = None;
    let mut owner = None;
    let mut insert = c.prepare_cached(
        "INSERT OR IGNORE INTO bindings(asset,component,owner,guid) VALUES(?,?,?,?)",
    )?;
    for line in text.lines().chain(["--- !u!0 &0"]) {
        if let Some(h) = HEADER.captures(line) {
            if let (Some(id), Some(g)) = (component.take(), guid.take()) {
                insert.execute(params![path, id, owner.take(), g])?;
            }
            owner = None;
            guid = None;
            component = (&h[1] == "114").then(|| h[2].to_string());
        } else if component.is_some() {
            if let Some(s) = SCRIPT.captures(line) {
                guid = Some(s[1].to_ascii_lowercase())
            }
            if let Some(o) = OWNER.captures(line) {
                owner = Some(o[1].to_owned())
            }
        }
    }
    Ok(())
}
impl SymbolIndex {
    pub fn bindings(&self, hits: &[Symbol], limit: usize) -> Result<Vec<Binding>> {
        let mut q=self.conn.prepare("SELECT b.asset,b.component,b.owner,b.guid FROM assets a JOIN bindings b ON b.guid=lower(a.guid) WHERE a.path=? ORDER BY b.asset,b.component LIMIT ?")?;
        let mut rows = vec![];
        for file in hits.iter().map(|s| &s.file).collect::<BTreeSet<_>>() {
            if rows.len() >= limit {
                break;
            }
            let matches = q.query_map(params![file, (limit - rows.len()) as i64], |r| {
                Ok(Binding {
                    source: file.clone(),
                    asset: r.get(0)?,
                    component: r.get(1)?,
                    game_object: r.get(2)?,
                    guid: r.get(3)?,
                })
            })?;
            rows.extend(matches.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        Ok(rows)
    }
}
#[test]
fn object_links_follow_script_and_disappear_on_delete() -> Result<()> {
    let d = tempfile::tempdir()?;
    let r = d.path();
    std::fs::create_dir(r.join("Assets"))?;
    std::fs::write(r.join("Assets/Foo.cs"), "class Foo {}")?;
    std::fs::write(
        r.join("Assets/Foo.cs.meta"),
        "guid: 00112233445566778899001122334455\n",
    )?;
    let scene = r.join("Assets/A.unity");
    std::fs::write(&scene,"%YAML 1.1\n--- !u!114 &17\nMonoBehaviour:\n  m_GameObject: {fileID: 4}\n  m_Script: {fileID: 11500000, guid: 00112233445566778899001122334455, type: 3}\n")?;
    let mut idx = SymbolIndex::open(r)?;
    idx.refresh()?;
    let hits = idx.search_symbols("Foo", None, 20)?;
    let rows = idx.bindings(&hits, 10)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].component, "17");
    assert_eq!(rows[0].game_object.as_deref(), Some("4"));
    std::fs::remove_file(scene)?;
    idx.refresh()?;
    assert!(idx.bindings(&hits, 10)?.is_empty());
    Ok(())
}
