//! Bounded, read-only evidence. No reindex, index creation, stale paths or
//! source bodies enter a running agent's decision packet.
use super::*;
use rusqlite::OpenFlags;
use std::collections::BTreeSet;
pub(crate) fn symbols(state: &Path, ids: &BTreeSet<String>) -> Result<Vec<(String, String, i64)>> {
    let Some(dir) = state.parent().filter(|d| d.ends_with(".gamedev-studio")) else {
        return Ok(vec![]);
    };
    let Some(root) = dir.parent() else {
        return Ok(vec![]);
    };
    let file = dir.join("index.db");
    if !file.is_file() || file.is_symlink() {
        return Ok(vec![]);
    }
    let query = ids
        .iter()
        .filter(|s| s.len() <= 96 && s.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .take(16)
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    if query.is_empty() {
        return Ok(vec![]);
    }
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(15))?;
    let root = root.canonicalize()?;
    let mut stmt = db.prepare(
        "SELECT s.name,s.file,s.line,f.mtime FROM symbols s JOIN files f ON s.file=f.path
            WHERE s.name MATCH ? ORDER BY bm25(symbols),s.file,s.line,s.name LIMIT 24",
    )?;
    let rows = stmt.query_map([query], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (name, path, line, time) = r?;
        if !ids.contains(&name.to_ascii_lowercase())
            || time <= 0
            || path.len() > 512
            || line < 1
            || !path.ends_with(".cs")
        {
            continue;
        }
        let Ok(full) = root.join(&path).canonicalize() else {
            continue;
        };
        if !full.starts_with(&root)
            || rel(&root, &full) != path
            || !full.is_file()
            || time != mtime(&full)
        {
            continue;
        }
        out.push((name, path, line));
        if out.len() == 5 {
            break;
        }
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignore_missing_and_rewritten_symbols() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let state = root.join(".gamedev-studio/studio.db");
        let ids = BTreeSet::from(["checkedinput".into()]);
        assert!(symbols(&state, &ids)?.is_empty());
        assert!(!root.join(".gamedev-studio").exists());
        let f = root.join("Assets/Game.cs");
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(&f, "public class CheckedInput {}")?;
        let mut idx = SymbolIndex::open(&root)?;
        idx.refresh()?;
        assert_eq!(symbols(&state, &ids)?.len(), 1);
        idx.conn.execute("UPDATE files SET mtime=mtime-1", [])?;
        assert!(symbols(&state, &ids)?.is_empty());
        std::fs::remove_file(&f)?;
        assert!(symbols(&state, &ids)?.is_empty());
        Ok(())
    }
}
