//! Global search (Ctrl/Cmd+K): one fuzzy ranking over palette actions, tabs, features
//! (ideas), backlog items, the studio docs and the project's asset file names — grouped by
//! kind in the palette. Scoring and grouping are pure and unit-tested.

use super::nav;
use super::palette::Cmd;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, Hash)]
pub enum Kind {
    FavoriteTool,
    Action,
    RecentTool,
    Tab,
    Tool,
    Idea,
    Backlog,
    Doc,
    Asset,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::FavoriteTool => "Favorite tools",
            Kind::Action => "Actions",
            Kind::RecentTool => "Recent tools",
            Kind::Tab => "Tabs",
            Kind::Tool => "Studio tools",
            Kind::Idea => "Features",
            Kind::Backlog => "Backlog",
            Kind::Doc => "Docs",
            Kind::Asset => "Assets",
        }
    }
}

/// One searchable thing.
#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub label: String,
    /// Shown dimmed next to the label (group, path, status…).
    pub detail: String,
    /// Extra words that match but are not shown.
    pub keywords: String,
    pub keys: String,
    pub cmd: Cmd,
}

/// A ranked result.
#[derive(Clone, Debug)]
pub struct Hit {
    pub item: Item,
    pub score: i32,
}

fn word_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    let b = text.as_bytes();
    for i in 1..b.len() {
        let prev = b[i - 1];
        if !(prev as char).is_alphanumeric() && (b[i] as char).is_alphanumeric() {
            v.push(i);
        }
    }
    v
}

/// Subsequence match ("gldn" in "golden tests"): score shrinks with the gaps.
fn subsequence(word: &str, text: &str) -> Option<i32> {
    let mut gaps = 0;
    let mut last: Option<usize> = None;
    let mut it = text.char_indices();
    for wc in word.chars() {
        loop {
            let (i, c) = it.next()?;
            if c == wc {
                if let Some(l) = last {
                    gaps += (i - l - 1) as i32;
                }
                last = Some(i);
                break;
            }
        }
    }
    Some((24 - gaps).max(1))
}

/// Score one query word against a lowercase label and lowercase keywords.
fn word_score(w: &str, label: &str, keywords: &str) -> Option<i32> {
    if let Some(pos) = label.find(w) {
        let mut s = 100 - (pos as i32).min(40);
        if pos == 0 {
            s += 50;
        } else if word_starts(label).contains(&pos) {
            s += 30;
        }
        if label.len() == w.len() {
            s += 40;
        }
        return Some(s);
    }
    if keywords.split(|c: char| !c.is_alphanumeric() && c != '-').any(|k| k.starts_with(w)) {
        return Some(55);
    }
    if keywords.contains(w) {
        return Some(40);
    }
    if w.len() >= 3 {
        return subsequence(w, label);
    }
    None
}

/// Fuzzy score of `query` (every whitespace-separated word must match) against an item's
/// label and keywords; `None` when some word does not match. Empty queries score 0.
pub fn score(query: &str, label: &str, keywords: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let l = label.to_lowercase();
    let k = keywords.to_lowercase();
    let mut total = 0;
    for w in q.split_whitespace() {
        total += word_score(w, &l, &k)?;
    }
    // shorter labels are more specific
    Some(total - (l.chars().count() as i32 / 12))
}

/// Rank items for a query, grouped by kind (groups ordered by their best hit, best first
/// inside a group), at most `per_kind` per group and `total` overall.
pub fn rank(items: &[Item], query: &str, per_kind: usize, total: usize) -> Vec<Hit> {
    let mut hits: Vec<Hit> = items
        .iter()
        .filter_map(|it| score(query, &it.label, &format!("{} {}", it.keywords, it.detail)).map(|s| Hit { item: it.clone(), score: s }))
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.item.kind.cmp(&b.item.kind)));
    let mut order: Vec<Kind> = vec![];
    for h in &hits {
        if !order.contains(&h.item.kind) {
            order.push(h.item.kind);
        }
    }
    if query.trim().is_empty() {
        // Empty query keeps the declared group order and stable order within each group.
        order.sort();
    }
    let mut out = vec![];
    for k in order {
        out.extend(hits.iter().filter(|h| h.item.kind == k).take(per_kind).cloned());
    }
    out.truncate(total);
    out
}

/// Studio documentation shipped in the repo (title per file). A test keeps this in step with
/// `docs/*.md`.
pub const DOCS: &[(&str, &str)] = &[
    ("SETUP.md", "Setting up MAGS"),
    ("cloud-sync.md", "Cloud sync and iPhone pairing"),
    ("companion-recovery.md", "Companion recovery, pause, task handoff and results"),
    ("FEATURES.md", "Features — the full catalog"),
    ("project-layout.md", "Project layout & role ownership"),
    ("agentbridge-protocol.md", "Unity bridge protocol"),
    ("agent-tool-parity.md", "Agent tool parity"),
    ("merge-recovery.md", "Recover a blocked merge, compare files and review agent proposals"),
    ("devlog-video.md", "Film a workflow and watch on your phone"),
    ("SHIPPING.md", "Shipping: builds, WebGL preview, publishing, GitHub sync"),
    ("RELEASING.md", "Releasing MAGS"),
    ("plugins.md", "Plugins"),
    ("blueprint-scheduling.md", "Blueprint planning, dependencies, approval, specialist assignments and failure recovery"),
    ("budgets.md", "Token budgets"),
    ("local-models.md", "Local models"),
    ("runners.md", "Remote runners"),
    ("narrative.md", "Narrative, dialogue & progression"),
    ("ui-flow.md", "UI flow designer and sketch-to-level"),
    ("items.md", "Items, crafting & loot"),
    ("jam.md", "Game jam mode"),
    ("adaptive-music.md", "Adaptive music"),
    ("lipsync-and-dubbing.md", "Lip-sync and localized voice dubbing"),
    ("cutscenes.md", "Cutscenes and playtest heatmaps"),
    ("cameras-and-abilities.md", "Gameplay cameras & abilities"),
    ("enemy-ai.md", "Enemy AI — behaviour trees"),
    ("execution-evidence.md", "Task evidence, worker slots, usage resets and verified merges"),
    ("feel-tuner.md", "Feel tuner — character movement in designer terms"),
    ("environment-and-vehicles.md", "Weather, day/night & water — and vehicles"),
    ("golden-and-soak.md", "Golden-image tests and soak tests"),
    ("accessibility-and-store-kit.md", "Accessibility audit and store kit"),
    ("devices-and-steam.md", "Device testing and Steam features"),
    ("game-ci-and-licenses.md", "Game CI and the license audit"),
    ("UPGRADES.md", "Unity upgrades and dependency updates"),
    ("scene-merge-and-devlog.md", "Smart scene merge & devlog drafts"),
    ("release-and-agent-review.md", "Release manager & agent review"),
    ("upscale-and-external-models.md", "Texture upscaling and external models"),
    ("l10n-qa-and-workspace.md", "Localization visual QA and the multi-project workspace"),
];

/// The feature catalog, compiled in so search works offline.
const FEATURES_MD: &str = include_str!("../../../../docs/FEATURES.md");

/// (feature name, one-line description, docs file to open).
pub fn feature_rows() -> Vec<(String, String, String)> {
    let mut out = vec![];
    for line in FEATURES_MD.lines() {
        let Some(rest) = line.strip_prefix("| **") else { continue };
        let Some(end) = rest.find("**") else { continue };
        let name = rest[..end].trim().to_owned();
        let cells: Vec<&str> = line.split(" | ").collect();
        let desc = cells.get(1).map(|c| c.trim_end_matches(" |").trim()).unwrap_or("");
        let desc: String = desc.chars().take(140).collect();
        // first link to a docs page in the row, else the catalog itself
        let doc = line
            .match_indices("](")
            .filter_map(|(i, _)| {
                let t = &line[i + 2..];
                let e = t.find(')')?;
                let f = &t[..e];
                (f.ends_with(".md") && !f.contains('/') && !f.starts_with("http")).then(|| f.to_owned())
            })
            .next()
            .unwrap_or_else(|| "FEATURES.md".into());
        out.push((name, desc, doc));
    }
    out
}

/// GitHub URL of a docs page (the repo comes from Settings → Updates).
pub fn doc_url(repo: &str, file: &str) -> String {
    format!("https://github.com/{repo}/blob/main/docs/{file}")
}

/// Project-relative paths of files under `Assets/` (no `.meta`, no hidden folders), capped.
pub fn index_assets(root: &Path, cap: usize) -> Vec<String> {
    let mut out = vec![];
    let mut stack = vec![root.join("Assets")];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.ends_with(".meta") || name.ends_with('~') {
                continue;
            }
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
                if out.len() >= cap {
                    return out;
                }
            }
        }
    }
    out
}

/// Search items for every fixed tab (label + group, keywords from the nav table).
pub fn tab_items(editor_visible: bool) -> Vec<Item> {
    nav::ALL
        .iter()
        .map(|t| {
            let m = nav::meta(*t);
            let title = if editor_visible { super::editor::routes::title(*t) } else { m.label };
            let keywords = if title == m.label {
                m.keywords.to_owned()
            } else {
                format!("{} {}", m.label, m.keywords)
            };
            Item { kind: Kind::Tab, label: format!("{} {title}", m.icon), detail: m.group.label().to_owned(), keywords, keys: String::new(), cmd: Cmd::Tab(*t) }
        })
        .collect()
}

pub fn doc_items(repo: &str) -> Vec<Item> {
    let mut v: Vec<Item> = DOCS
        .iter()
        .map(|(f, title)| Item { kind: Kind::Doc, label: (*title).to_owned(), detail: format!("docs/{f}"), keywords: f.replace(['-', '.'], " "), keys: String::new(), cmd: Cmd::OpenUrl(doc_url(repo, f)) })
        .collect();
    v.extend(feature_rows().into_iter().map(|(name, desc, doc)| Item {
        kind: Kind::Doc,
        label: name,
        detail: format!("docs/{doc}"),
        keywords: desc,
        keys: String::new(),
        cmd: Cmd::OpenUrl(doc_url(repo, &doc)),
    }));
    v
}

pub fn asset_items(root: &Path, assets: &[String]) -> Vec<Item> {
    assets
        .iter()
        .map(|rel| {
            let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
            Item { kind: Kind::Asset, label: name, detail: rel.clone(), keywords: String::new(), keys: String::new(), cmd: Cmd::RevealPath(root.join(rel)) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: Kind, label: &str, kw: &str) -> Item {
        Item { kind, label: label.into(), detail: String::new(), keywords: kw.into(), keys: String::new(), cmd: Cmd::Send }
    }

    #[test]
    fn scoring_prefers_prefix_word_start_and_exact() {
        let p = score("gold", "Golden tests", "").unwrap();
        let mid = score("gold", "Marigold planter", "").unwrap();
        assert!(p > mid, "prefix beats mid-word");
        let ws = score("tests", "Golden tests", "").unwrap();
        let inner = score("ests", "Golden tests", "").unwrap();
        assert!(ws > inner, "word start beats inside a word");
        assert!(score("vfx", "VFX", "").unwrap() > score("vfx", "VFX presets and more", "").unwrap(), "exact and shorter rank higher");
        assert_eq!(score("", "anything", ""), Some(0));
    }

    #[test]
    fn keywords_subsequences_and_all_words_required() {
        assert!(score("ragdoll", "Physics FX", "ragdoll cloth destruction").is_some());
        assert!(score("gldn", "Golden tests", "").is_some(), "subsequence");
        assert!(score("zq", "Golden tests", "").is_none(), "short non-matching words don't fuzz");
        assert!(score("golden zzz", "Golden tests", "").is_none(), "every word must match");
        assert!(score("GOLDEN", "Golden tests", "").is_some(), "case-insensitive");
        let label = score("music", "Music", "").unwrap();
        let kw = score("music", "Environment", "adaptive music").unwrap();
        assert!(label > kw, "label matches beat keyword matches");
    }

    #[test]
    fn ranking_groups_by_kind_and_caps() {
        let items = vec![
            item(Kind::Doc, "Adaptive music guide", ""),
            item(Kind::Tab, "Music", ""),
            item(Kind::Asset, "music_theme.wav", ""),
            item(Kind::Asset, "music_boss.wav", ""),
            item(Kind::Asset, "music_menu.wav", ""),
            item(Kind::Action, "Build", ""),
        ];
        let r = rank(&items, "music", 2, 10);
        assert_eq!(r[0].item.label, "Music", "the best hit's group comes first");
        let kinds: Vec<Kind> = r.iter().map(|h| h.item.kind).collect();
        assert_eq!(kinds.iter().filter(|k| **k == Kind::Asset).count(), 2, "per-kind cap");
        // grouped: no kind appears again after another kind started
        let mut seen = vec![];
        for k in kinds {
            if seen.last() != Some(&k) {
                assert!(!seen.contains(&k), "kinds are contiguous");
                seen.push(k);
            }
        }
        assert!(!r.iter().any(|h| h.item.label == "Build"));
        assert_eq!(rank(&items, "music", 5, 3).len(), 3, "total cap");
        let empty = rank(&items, "", 1, 10);
        assert_eq!(empty[0].item.kind, Kind::Action, "no query: actions first");
    }

    #[test]
    fn docs_list_matches_the_docs_folder() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        let mut files: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|f| f.ends_with(".md")).collect();
        files.sort();
        let mut listed: Vec<String> = DOCS.iter().map(|(f, _)| (*f).to_owned()).collect();
        listed.sort();
        assert_eq!(listed, files, "add new docs/*.md pages to search::DOCS (and remove deleted ones)");
        let rows = feature_rows();
        assert!(rows.len() > 60, "FEATURES.md rows are parsed: {}", rows.len());
        for (_, _, doc) in &rows {
            assert!(dir.join(doc).is_file(), "{doc} linked from FEATURES.md exists");
        }
        assert!(rows.iter().any(|(n, _, _)| n.contains("Quick Edit")));
        assert_eq!(doc_url("me/repo", "SETUP.md"), "https://github.com/me/repo/blob/main/docs/SETUP.md");
    }

    #[test]
    fn asset_index_skips_meta_and_hidden_and_caps() {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str| {
            let f = t.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b"x").unwrap();
        };
        w("Assets/Art/hero.png");
        w("Assets/Art/hero.png.meta");
        w("Assets/.hidden/x.txt");
        w("Assets/Scripts/Player.cs");
        w("Library/skip.txt");
        let mut a = index_assets(t.path(), 100);
        a.sort();
        assert_eq!(a, vec!["Assets/Art/hero.png", "Assets/Scripts/Player.cs"]);
        assert_eq!(index_assets(t.path(), 1).len(), 1);
        let items = asset_items(t.path(), &a);
        assert_eq!(items[0].label, "hero.png");
        assert!(matches!(&items[0].cmd, Cmd::RevealPath(p) if p.ends_with("Assets/Art/hero.png")));
    }

    #[test]
    fn every_tab_is_searchable_by_name() {
        for editor_visible in [false, true] {
            let items = tab_items(editor_visible);
            for t in nav::ALL {
                let title = if editor_visible { super::super::editor::routes::title(*t) } else { nav::meta(*t).label };
                let r = rank(&items, title, 50, 50);
                assert!(r.iter().take(3).any(|h| matches!(h.item.cmd, Cmd::Tab(x) if x == *t)), "{title} not in the top results for its own name");
            }
        }
        let items = tab_items(false);
        let r = rank(&items, "ragdoll", 5, 5);
        assert!(matches!(r[0].item.cmd, Cmd::Tab(nav::Tab::PhysicsFx)), "keywords find tabs");
    }
}
