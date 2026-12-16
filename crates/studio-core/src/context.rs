//! `game_context_snapshot`: a compact digest of GDD pillars, existing C#
//! systems and event channels, asset inventory, role memories and the
//! rejected-ideas log — sized to stay cheap in every agent's context.

use crate::db::Db;
use crate::index::SymbolIndex;
use crate::roles::{Role, ALL_ROLES};
use anyhow::Result;
use std::fmt::Write as _;
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub struct SnapshotOptions {
    pub max_chars: usize,
    pub include_memories: bool,
    pub max_types: usize,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self { max_chars: 14_000, include_memories: true, max_types: 80 }
    }
}

fn section(md: &str, names: &[&str], max: usize) -> Option<String> {
    let lower = md.to_lowercase();
    for n in names {
        for (i, line) in lower.lines().enumerate() {
            if line.starts_with('#') && line.contains(n) {
                let body: Vec<&str> = md.lines().skip(i + 1).take_while(|l| !l.starts_with('#')).collect();
                let s = body.join("\n").trim().to_owned();
                if !s.is_empty() {
                    return Some(s.chars().take(max).collect());
                }
            }
        }
    }
    None
}

pub fn snapshot(root: &Path, db: Option<&Db>, opts: SnapshotOptions) -> Result<String> {
    let mut s = String::from("# GAME CONTEXT SNAPSHOT\n");
    let gdd = std::fs::read_to_string(root.join("Docs/GDD.md")).unwrap_or_default();
    if gdd.trim().is_empty() {
        s += "\n## GDD\n(Docs/GDD.md is missing or empty)\n";
    } else {
        for (title, keys) in [
            ("Pillars", &["pillar"][..]),
            ("Player fantasy", &["fantasy", "pitch", "vision"][..]),
            ("Core loop", &["core loop", "loop"][..]),
            ("Systems", &["system", "mechanic"][..]),
            ("Milestones", &["milestone", "roadmap"][..]),
        ] {
            if let Some(body) = section(&gdd, keys, 900) {
                let _ = write!(s, "\n## {title}\n{body}\n");
            }
        }
    }

    let mut idx = SymbolIndex::open(root)?;
    let stats = idx.refresh()?;
    let types = idx.types(opts.max_types)?;
    s += "\n## Existing C# types (namespace · kind · base)\n";
    let mut last_ns = String::new();
    for t in &types {
        if t.namespace != last_ns {
            let _ = writeln!(s, "- **{}**", if t.namespace.is_empty() { "(global)" } else { &t.namespace });
            last_ns = t.namespace.clone();
        }
        let flavour = if t.base.contains("MonoBehaviour") {
            "MonoBehaviour"
        } else if t.base.contains("ScriptableObject") {
            "ScriptableObject"
        } else {
            &t.kind
        };
        let _ = writeln!(
            s,
            "  - `{}` {flavour}{}{}",
            t.name,
            if t.base.is_empty() { String::new() } else { format!(" : {}", t.base) },
            if t.doc.is_empty() { String::new() } else { format!(" — {}", t.doc.chars().take(90).collect::<String>()) }
        );
    }
    let channels: Vec<&str> = types
        .iter()
        .filter(|t| t.name.ends_with("EventChannel") || t.name.ends_with("Channel") || t.base.contains("EventChannel"))
        .map(|t| t.name.as_str())
        .collect();
    if !channels.is_empty() {
        let _ = write!(s, "\n## Event channels\n{}\n", channels.join(", "));
    }
    let inv = idx.asset_inventory()?;
    if !inv.is_empty() {
        s += "\n## Asset inventory (by extension)\n";
        s += &inv.iter().take(16).map(|(e, n)| format!("{e}: {n}")).collect::<Vec<_>>().join(" · ");
        s += "\n";
    }
    let _ = write!(s, "\n(index: {} symbols, {} assets, refreshed in {} ms)\n", stats.symbols, stats.assets, stats.ms);

    if let Some(db) = db {
        let rejected: Vec<String> = db
            .pitches()?
            .into_iter()
            .filter(|p| p.status == "rejected")
            .take(20)
            .map(|p| format!("- {} — {}", p.title, p.reason.unwrap_or_default()))
            .collect();
        if !rejected.is_empty() {
            let _ = write!(s, "\n## Rejected ideas (never re-pitch)\n{}\n", rejected.join("\n"));
        }
        let ideas: Vec<String> = db.ideas()?.into_iter().take(10).map(|i| format!("- `{}` {} [{:?}]", i.id, i.title, i.gate)).collect();
        if !ideas.is_empty() {
            let _ = write!(s, "\n## Recent ideas\n{}\n", ideas.join("\n"));
        }
    }

    if opts.include_memories {
        s += "\n## Agent memories\n";
        let per = (opts.max_chars.saturating_sub(s.len()) / ALL_ROLES.len()).clamp(200, 1600);
        for r in ALL_ROLES {
            let mut local = crate::instructions::read_memory(root, r);
            if let Some(db)=db {local.push('\n');local.push_str(&db.role_notes(r)?);}
            let m = match shared_notes(root, r) {
                Some(notes) if notes.trim() != local.trim() => {
                    // Keep room for the Mac's private notes even in a long-lived project.
                    let recent: String = notes.chars().rev().take(per / 2).collect::<Vec<_>>().into_iter().rev().collect();
                    format!("Shared project notes (reference only)\n{}\nLocal notes\n{}", recent, local)
                }
                _ => local,
            };
            let trimmed: String = m.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n");
            if !trimmed.is_empty() {
                let _ = write!(s, "\n### {}\n{}\n", r.dir(), trimmed.chars().take(per).collect::<String>());
            }
        }
    }
    if s.len() > opts.max_chars {
        let cut = s.char_indices().take_while(|(i, _)| *i < opts.max_chars).last().map(|(i, _)| i).unwrap_or(0);
        s.truncate(cut);
        s += "\n…(truncated)\n";
    }
    Ok(s)
}

/// Shared notes are project data. Never copy them into the private memory file
/// or elevate workspace content into an agent's developer instructions.
fn shared_notes(root: &Path, role: Role) -> Option<String> {
    let mut path = root.canonicalize().ok()?;
    for name in ["Docs", "Studio", "Memory"] {
        path.push(name);
        if !path.symlink_metadata().ok()?.is_dir() {
            return None;
        }
    }
    path.push(format!("{}.md", role.dir()));
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return None;
        }
    }
    let notes = std::fs::read_to_string(path).ok()?;
    (!notes.trim().is_empty()).then_some(notes)
}

/// Append a bullet to a role's MEMORY.md (memory hygiene), under an optional heading.
pub fn memory_append(worktree: &Path, role: Role, bullet: &str, heading: Option<&str>) -> Result<()> {
    let path = worktree.join(".gamedev-agent").join(role.dir()).join("MEMORY.md");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    let bullet = bullet.trim().trim_start_matches("- ").replace('\n', " ");
    if bullet.is_empty() || text.contains(&bullet) {
        return Ok(());
    }
    let line = format!("- {bullet}\n");
    match heading.and_then(|h| text.find(&format!("## {h}")).map(|i| (h, i))) {
        Some((_, i)) => {
            let after = text[i..].find('\n').map(|n| i + n + 1).unwrap_or(text.len());
            let end = text[after..].find("\n## ").map(|n| after + n + 1).unwrap_or(text.len());
            let insert_at = if end > 0 && !text[..end].ends_with('\n') { text.push('\n'); end + 1 } else { end };
            text.insert_str(insert_at, &line);
        }
        None => {
            if let Some(h) = heading {
                if !text.ends_with('\n') && !text.is_empty() {
                    text.push('\n');
                }
                text += &format!("\n## {h}\n");
            } else if !text.ends_with('\n') && !text.is_empty() {
                text.push('\n');
            }
            text += &line;
        }
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_notes_stay_separate_from_local_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let role = Role::IdeationGeneralist;
        let shared = root.join("Docs/Studio/Memory/ideation-generalist.md");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::write(&shared, "- Shared orchard convention\n").unwrap();
        memory_append(root, role, "Local orchard convention", None).unwrap();
        let s = snapshot(root, None, SnapshotOptions::default()).unwrap();
        assert!(s.contains("Shared orchard convention") && s.contains("Local orchard convention"));
        let no_memories = SnapshotOptions { include_memories: false, ..SnapshotOptions::default() };
        assert!(!snapshot(root, None, no_memories).unwrap().contains("orchard convention"));
        assert!(!crate::instructions::read_memory(root, role).contains("Shared orchard"));
        assert!(!std::fs::read_to_string(&shared).unwrap().contains("Local orchard"));
        #[cfg(unix)]
        {
            std::fs::remove_file(&shared).unwrap();
            std::os::unix::fs::symlink(root.join(".gamedev-agent/ideation-generalist/MEMORY.md"), shared).unwrap();
            assert!(shared_notes(root, role).is_none());
        }
    }

    #[test]
    fn snapshot_and_memory_append() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Docs")).unwrap();
        std::fs::create_dir_all(root.join("Assets/_Project/Scripts")).unwrap();
        std::fs::write(root.join("Docs/GDD.md"), "# Pillars\n- Kinetic traversal\n# Core Loop\nRun, grapple, loot.\n").unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/P.cs"), "namespace Game { public class PlayerController : UnityEngine.MonoBehaviour {} public class DamageEventChannel : UnityEngine.ScriptableObject {} }").unwrap();
        memory_append(root, Role::IdeationGeneralist, "Grapple + jetpack combo — rejected: overlaps", Some("Rejected ideas")).unwrap();
        memory_append(root, Role::IdeationGeneralist, "Hub world is a train", Some("Rejected ideas")).unwrap();
        memory_append(root, Role::IdeationGeneralist, "Hub world is a train", Some("Rejected ideas")).unwrap();
        let m = std::fs::read_to_string(root.join(".gamedev-agent/ideation-generalist/MEMORY.md")).unwrap();
        assert_eq!(m.matches("Hub world is a train").count(), 1);
        assert!(m.contains("## Rejected ideas\n- Grapple"));
        let db = Db::open_in_memory().unwrap();
        let s = snapshot(root, Some(&db), SnapshotOptions::default()).unwrap();
        assert!(s.contains("Kinetic traversal"));
        assert!(s.contains("`PlayerController` MonoBehaviour"));
        assert!(s.contains("DamageEventChannel"));
        assert!(s.contains("Hub world is a train"));
    }
}
