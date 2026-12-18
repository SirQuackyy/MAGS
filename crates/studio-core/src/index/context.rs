//! Bounded, read-only evidence. No reindex, index creation, stale paths or
//! source bodies enter a running agent's decision packet.
use super::*;
use rusqlite::OpenFlags;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

// The index is a candidate generator. A restored mtime, branch switch, corrupt
// index or another worktree must not turn an old entry into evidence.
fn declarations(root: &Path, path: &str, parser: &mut Parser) -> Option<BTreeSet<(String, i64)>> {
    const MAX_BYTES: u64 = 256 * 1024;
    if !["Assets/", "Packages/", "Docs/"]
        .iter()
        .any(|p| path.starts_with(p))
        || path
            .split('/')
            .any(|p| p == ".." || p == "." || p.is_empty() || skip_dir(p))
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
    {
        return None;
    }
    let full = root.join(path).canonicalize().ok()?;
    if !full.starts_with(root) || rel(root, &full) != path || !full.is_file() {
        return None;
    }
    let file = std::fs::File::open(&full).ok()?;
    let before = file.metadata().ok()?;
    if !before.is_file() || before.len() > MAX_BYTES {
        return None;
    }
    let mut src = String::new();
    let n = file.take(MAX_BYTES + 1).read_to_string(&mut src).ok()?;
    let after = full.metadata().ok()?;
    if n as u64 != before.len()
        || before.len() != after.len()
        || before.modified().ok()? != after.modified().ok()?
    {
        return None;
    }
    Some(
        parse_csharp(parser, &src, path)
            .into_iter()
            .map(|s| (s.name, s.line))
            .collect(),
    )
}

pub(crate) fn symbols(
    state: &Path,
    ids: &BTreeSet<String>,
    checkout: &Path,
) -> Result<Vec<(String, String, i64)>> {
    let Some(dir) = state.parent().filter(|d| d.ends_with(".gamedev-studio")) else {
        return Ok(vec![]);
    };
    let Some(root) = dir.parent() else {
        return Ok(vec![]);
    };
    if dir.is_symlink() || state.is_symlink() || checkout.is_symlink() {
        return Ok(vec![]);
    }
    let query = ids
        .iter()
        .filter(|s| {
            s.len() <= 96
                && s.chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        })
        .take(16)
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    if query.is_empty() {
        return Ok(vec![]);
    }
    let root = root.canonicalize()?;
    let source = checkout.canonicalize()?;
    if source != root
        && source.parent() != Some(root.join(crate::worktree::WORKTREES_DIR).as_path())
    {
        return Ok(vec![]);
    }
    // MCP indexes the worker checkout. New tasks can use the main index for
    // discovery only when the same declaration exists in their own files.
    if source != root {
        if let Ok(hits) = lookup(&source, &source, ids, &query) {
            if !hits.is_empty() {
                return Ok(hits);
            }
        }
    }
    lookup(&root, &source, ids, &query)
}

fn lookup(
    root: &Path,
    source: &Path,
    ids: &BTreeSet<String>,
    query: &str,
) -> Result<Vec<(String, String, i64)>> {
    let dir = root.join(".gamedev-studio");
    let file = dir.join("index.db");
    if !file.is_file() || file.is_symlink() || dir.is_symlink() || dir.canonicalize()? != dir {
        return Ok(vec![]);
    }
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.pragma_update(None, "trusted_schema", "OFF")?;
    db.pragma_update(None, "query_only", "ON")?;
    db.busy_timeout(std::time::Duration::from_millis(15))?;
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
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into())?;
    let mut checked = BTreeMap::new();
    for r in rows {
        let (name, path, line, time) = r?;
        let lower = name.to_ascii_lowercase();
        if !(ids.contains(&lower)
            || lower
                .rsplit_once('.')
                .is_some_and(|(_, member)| ids.contains(member)))
            || time <= 0
            || path.len() > 512
            || line < 1
            || !path.ends_with(".cs")
        {
            continue;
        }
        if checked.len() >= 5 && !checked.contains_key(&path) {
            continue;
        }
        let found = checked
            .entry(path.clone())
            .or_insert_with(|| declarations(source, &path, &mut parser));
        if !found
            .as_ref()
            .is_some_and(|symbols| symbols.contains(&(name.clone(), line)))
        {
            continue;
        }
        if source == root && time != mtime(&root.join(&path)) {
            continue;
        }
        let item = (name, path, line);
        if !out.contains(&item) {
            out.push(item);
        }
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
        assert!(symbols(&state, &ids, &root)?.is_empty());
        assert!(!root.join(".gamedev-studio").exists());
        let f = root.join("Assets/Game.cs");
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(&f, "public class CheckedInput {}")?;
        let mut idx = SymbolIndex::open(&root)?;
        idx.refresh()?;
        assert_eq!(symbols(&state, &ids, &root)?.len(), 1);
        let saved = f.metadata()?.modified()?;
        std::fs::write(&f, "// public class CheckedInput {}")?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&f)?
            .set_modified(saved)?;
        assert!(symbols(&state, &ids, &root)?.is_empty());
        std::fs::write(&f, "public class CheckedInput {}")?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&f)?
            .set_modified(saved)?;
        let worker = root.join("worktrees/w");
        std::fs::create_dir_all(worker.join("Assets"))?;
        std::fs::write(worker.join("Assets/Game.cs"), "public class Unrelated {}")?;
        assert!(symbols(&state, &ids, &worker)?.is_empty());
        std::fs::copy(&f, worker.join("Assets/Game.cs"))?;
        assert_eq!(symbols(&state, &ids, &worker)?.len(), 1);
        let other = tempfile::tempdir()?;
        assert!(symbols(&state, &ids, other.path())?.is_empty());
        idx.conn.execute("UPDATE files SET mtime=mtime-1", [])?;
        assert!(symbols(&state, &ids, &root)?.is_empty());
        std::fs::remove_file(&f)?;
        assert!(symbols(&state, &ids, &root)?.is_empty());

        // The task can have its own index and a file absent from the main tree.
        let unique = worker.join("Assets/Feature.cs");
        std::fs::write(&unique, "public class LocalFeature {}")?;
        let mut local = SymbolIndex::open(&worker)?;
        local.refresh()?;
        let only = BTreeSet::from(["localfeature".into()]);
        assert_eq!(symbols(&state, &only, &worker)?.len(), 1);
        assert!(symbols(&state, &only, &root)?.is_empty());
        let saved = unique.metadata()?.modified()?;
        std::fs::write(&unique, "public class OtherLocalFeature {}")?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&unique)?
            .set_modified(saved)?;
        assert!(symbols(&state, &only, &worker)?.is_empty());
        assert_eq!(local.refresh()?.files_reindexed, 1);
        assert!(local.search_symbols("LocalFeature", None, 5)?.is_empty());
        assert_eq!(local.search_symbols("OtherLocalFeature", None, 5)?.len(), 1);
        Ok(())
    }
}
