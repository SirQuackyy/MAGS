//! Narrative & dialogue tooling for projects that write their story in **ink**
//! (inkle's ink-unity-integration, MIT — the `ink` capability installs it).
//!
//! * [`ink`] — a parser for the ink subset the lints need,
//! * [`check`] — graph lints (unknown diverts, unreachable knots, loose ends, unused variables),
//! * [`lines`] — spoken-line extraction (`#speaker:` / `Name:`) and stable `#id:` line tags,
//! * [`characters`] — character bibles in `Design/characters/<name>.md`,
//! * [`voice`] — which lines need (re)generated voice clips (text-hash skipping),
//! * [`graph`] — findings + the node/edge graph and layered layout shared with
//!   [`crate::progression`].
//!
//! Conventions: scripts live in `Assets/_Project/Narrative/**/*.ink` (any `.ink` under
//! `Assets/` is scanned); the writer is the **2D / UI Design** agent in narrative mode (it owns
//! player-facing text and the localization tables); subtitles go to the `Dialogue` string
//! table, key = line id, so the voice clip `<id>.wav`, the subtitle and the ink line share
//! one id.

pub mod characters;
pub mod check;
pub mod graph;
pub mod ink;
pub mod lines;
pub mod playback;
pub mod reviewed_ids;
pub mod voice;

use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub const NARRATIVE_DIR: &str = "Assets/_Project/Narrative";
pub const SUBTITLE_TABLE: &str = "Dialogue";
const MAX_INK_BYTES: u64 = 4 << 20;

/// Every `.ink` file under `Assets/` (project-relative, `/`-separated, sorted) with its text.
pub fn ink_files(root: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
    let assets = root.join("Assets");
    for e in walkdir::WalkDir::new(&assets).follow_links(false).into_iter().flatten() {
        let p = e.path();
        if !e.file_type().is_file() || p.extension().and_then(|x| x.to_str()) != Some("ink") {
            continue;
        }
        if e.metadata().map(|m| m.len() > MAX_INK_BYTES).unwrap_or(true) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(p) {
            out.push((p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/"), text));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorySummary {
    pub main_file: String,
    pub files: Vec<String>,
    pub knots: usize,
    pub stitches: usize,
    pub functions: usize,
    pub choices: usize,
    pub lines: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NarrativeReport {
    pub stories: Vec<StorySummary>,
    pub findings: Vec<graph::Finding>,
    pub lines: Vec<lines::DialogueLine>,
    /// One graph per story (same order as `stories`).
    pub graphs: Vec<graph::Graph>,
    pub characters: Vec<characters::Character>,
    /// Speakers used in the script without a character bible.
    pub unknown_speakers: Vec<String>,
}

impl NarrativeReport {
    pub fn errors(&self) -> usize {
        self.findings.iter().filter(|f| f.severity == graph::Severity::Error).count()
    }
}

/// Parse + lint every ink story in the project (no Editor needed).
pub fn analyze(root: &Path) -> NarrativeReport {
    analyze_files(&ink_files(root), characters::load(root))
}

pub fn analyze_files(files: &[(String, String)], chars: Vec<characters::Character>) -> NarrativeReport {
    let known = characters::known_names(&chars);
    let stories = ink::parse_stories(files);
    let mut r = NarrativeReport { characters: chars, ..Default::default() };
    let mut seen_lines = std::collections::BTreeSet::new();
    for s in &stories {
        let mut fs = check::check_story(s);
        let mut g = check::story_graph(s);
        g.mark(&fs);
        let ls = lines::extract(s, &known);
        r.stories.push(StorySummary {
            main_file: s.main_file.clone(),
            files: s.files.clone(),
            knots: s.sections.iter().filter(|x| x.kind == ink::SectionKind::Knot).count(),
            stitches: s.sections.iter().filter(|x| x.kind == ink::SectionKind::Stitch).count(),
            functions: s.functions().count(),
            choices: ls.iter().filter(|l| l.kind == lines::LineKind::Choice).count(),
            lines: ls.iter().filter(|l| l.kind == lines::LineKind::Line).count(),
        });
        r.findings.append(&mut fs);
        r.graphs.push(g);
        for l in ls {
            if seen_lines.insert((l.file.clone(), l.line)) {
                r.lines.push(l);
            }
        }
    }
    // duplicate ids break voice/subtitle lookups
    let mut ids: BTreeMap<&str, Vec<&lines::DialogueLine>> = BTreeMap::new();
    for l in &r.lines {
        if let Some(id) = &l.id {
            ids.entry(id.as_str()).or_default().push(l);
        }
    }
    let mut extra = vec![];
    for (id, ls) in ids.iter().filter(|(_, v)| v.len() > 1) {
        for l in ls.iter().skip(1) {
            extra.push(graph::Finding::new(graph::Severity::Error, "duplicate-id", l.section.clone(), format!("line id `{id}` is used more than once"), "Give each line its own #id: (delete the copy's tag and run Add missing line ids).").at(&l.file, l.line));
        }
    }
    let mut unknown: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for l in &r.lines {
        if let Some(sp) = &l.speaker {
            if !r.characters.iter().any(|c| c.is(sp)) {
                unknown.insert(sp.clone());
            }
        }
    }
    if !r.characters.is_empty() || !unknown.is_empty() {
        for sp in &unknown {
            extra.push(graph::Finding::new(graph::Severity::Info, "unknown-speaker", sp.clone(), format!("speaker `{sp}` has no character bible"), format!("Create {}/{}.md (Narrative tab → New character) so the writer and voice generation know them.", characters::CHARACTERS_DIR, characters::slug(sp).unwrap_or_else(|_| "name".into()))));
        }
    }
    r.findings.extend(extra);
    graph::sort_findings(&mut r.findings);
    r.unknown_speakers = unknown.into_iter().collect();
    r
}

fn missing_id_edit(root: &Path) -> (BTreeMap<String, String>, lines::IdEdit) {
    let files = ink_files(root);
    let stories = ink::parse_stories(&files);
    let known = characters::known_names(&characters::load(root));
    let sources: BTreeMap<String, String> = files.into_iter().collect();
    let edit = lines::add_missing_ids(&stories, &sources, &known);
    (sources, edit)
}

/// Add missing `#id:` tags to every story's spoken lines and write the changed files.
pub fn write_missing_ids(root: &Path) -> Result<lines::IdEdit> {
    let (_, edit) = missing_id_edit(root);
    for (rel, text) in &edit.files {
        let (p, _) = crate::guard::resolve_in_root(root, rel)?;
        std::fs::write(&p, text).with_context(|| format!("writing {rel}"))?;
    }
    Ok(edit)
}

/// `localization_tables import` payload for the `Dialogue` table: key = line id, value = the
/// spoken text in the source locale (choices included — they are on-screen text too). Dynamic
/// lines keep their ink `{…}` markup out: they are skipped.
pub fn subtitle_payload(lines: &[lines::DialogueLine], source_locale: &str) -> (Value, usize) {
    let mut entries = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for l in lines {
        let Some(id) = &l.id else { continue };
        if l.dynamic || !seen.insert(id.clone()) {
            continue;
        }
        let text = match &l.speaker {
            Some(s) if l.kind == lines::LineKind::Line => format!("{s}: {}", l.text),
            _ => l.text.clone(),
        };
        entries.push(json!({ "key": id, "values": { source_locale: text } }));
    }
    let n = entries.len();
    (json!({ "collections": [ { "name": SUBTITLE_TABLE, "entries": entries } ] }), n)
}

/// Prompt for the writer (2D / UI Design agent in narrative mode).
pub fn writer_prompt(brief: &str, chars: &[characters::Character], files: &[String]) -> String {
    let mut s = format!(
        "NARRATIVE TASK (2D / UI Design agent, narrative mode).\n\nBrief from the developer:\n{brief}\n\n\
         Write or extend the ink script under {NARRATIVE_DIR}/ (one .ink per chapter or scene; INCLUDE them from main.ink).\n\
         Rules:\n\
         - Every spoken line: `#speaker:Name` (a character from Design/characters) and leave ids to the tool — call dialogue_lines with addIds=true when done.\n\
         - Stay in each character's Voice and Vocabulary; serve their Goals. Narration has no speaker tag.\n\
         - Every knot ends in a divert (`-> knot`, `-> END`/`-> DONE`); every choice either diverts or flows into a gather (`- `).\n\
         - Keep state in VARs declared at the top of main.ink; no game logic in ink beyond simple flags/counters.\n\
         - Call dialogue_check and fix every error and warning before you finish (unknown-target, unreachable, loose-end, choice-nowhere).\n\
         - New characters: create Design/characters/<name>.md from the existing bibles' format (voiceId empty — the audio agent fills it in).\n\
         - Finish with a summary: files changed, knots added, open questions.\n"
    );
    if chars.is_empty() {
        s.push_str("\nNo character bibles exist yet — create one per speaking character first.\n");
    } else {
        s.push_str("\nCharacter bibles:\n");
        for c in chars {
            let body: String = c.body.chars().take(1500).collect();
            s.push_str(&format!("\n--- {} ({}) ---\n{body}\n", c.name, c.path));
        }
    }
    if !files.is_empty() {
        s.push_str(&format!("\nExisting ink files: {}\n", files.join(", ")));
    }
    s
}

/// One-task blueprint for the writer (Quick-Edit fast path: the result is a reviewable diff).
pub fn writer_blueprint(brief: &str, chars: &[characters::Character], files: &[String]) -> crate::blueprint::FeatureBlueprint {
    use crate::blueprint::*;
    let first: String = brief.lines().next().unwrap_or(brief).trim().chars().take(60).collect();
    let detail = writer_prompt(brief, chars, files);
    FeatureBlueprint {
        title: format!("Dialogue: {first}"),
        summary: brief.to_owned(),
        activated_agents: vec![crate::Role::UiDesign2d],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(), id: QUICK_EDIT_TASK.into(), role: crate::Role::UiDesign2d, title: format!("Write dialogue: {first}"), detail, deps: vec![], produces_assets: vec![], consumes_assets: vec![], persona: None }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 0, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Narrative only: .ink files and character bibles; dialogue_check clean".into()],
        alternatives: vec![], gdd_sections: vec![],
    }
}

impl Studio {
    fn narrative_bridge(&self) -> (UnityBridge, CallOptions) {
        let cfg = self.config();
        let b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        (b, CallOptions { timeout: Duration::from_secs(600), role: "studio".into(), allow_batch: cfg.unity.allow_batch })
    }

    /// Write every line id + text into the `Dialogue` string table (creating it), so subtitles
    /// exist for every voiced line. Needs com.unity.localization.
    pub async fn narrative_sync_subtitles(&self) -> Result<usize> {
        let report = analyze(&self.paths.root);
        let source = crate::l10n::L10nSettings::load(&self.paths.root).source;
        let (payload, n) = subtitle_payload(&report.lines, &source);
        if n == 0 {
            bail!("no lines with #id: tags yet — run \"Add missing line ids\" first");
        }
        let (b, o) = self.narrative_bridge();
        let r = b.call("localization_tables", json!({ "action": "import", "data": payload, "createLocales": true, "createCollections": true }), &o).await?.into_result()?;
        self.log(Level::Info, "narrative", format!("subtitles: {n} line(s) → {SUBTITLE_TABLE} table ({} added, {} updated)", r["added"], r["updated"]));
        Ok(n)
    }

    /// Start the writer agent on a brief (Quick-Edit path, reviewable diff).
    pub fn narrative_write(self: &std::sync::Arc<Self>, brief: &str) -> Result<String> {
        if brief.trim().is_empty() {
            bail!("describe the scene or dialogue to write");
        }
        let root = &self.paths.root;
        let chars = characters::load(root);
        let files: Vec<String> = ink_files(root).into_iter().map(|(p, _)| p).collect();
        self.start_quick_task(writer_blueprint(brief, &chars, &files), brief, Some("narrative".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyze_project_end_to_end() {
        let d = tempfile::tempdir().unwrap();
        let n = d.path().join(NARRATIVE_DIR);
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join("main.ink"), "INCLUDE ch1.ink\n-> ch1\n").unwrap();
        std::fs::write(n.join("ch1.ink"), "=== ch1 ===\n#speaker:Ann\nHello. #id:ch1_a\nZed: Who? #id:ch1_a\n-> lost\n").unwrap();
        characters::create(d.path(), "Ann").unwrap();
        let r = analyze(d.path());
        assert_eq!(r.stories.len(), 1);
        assert_eq!(r.stories[0].files.len(), 2);
        let kinds: Vec<&str> = r.findings.iter().map(|f| f.kind.as_str()).collect();
        assert!(kinds.contains(&"unknown-target") && kinds.contains(&"duplicate-id"), "{kinds:?}");
        assert_eq!(r.graphs[0].nodes.iter().find(|x| x.id == "ch1").unwrap().severity, Some(graph::Severity::Error));
        assert_eq!(r.errors(), 2);
        // `Zed:` isn't a known character → no speaker, so no unknown-speaker either
        assert!(r.unknown_speakers.is_empty());
        let (payload, count) = subtitle_payload(&r.lines, "en");
        assert_eq!(count, 1, "duplicate ids are written once");
        assert_eq!(payload["collections"][0]["name"], SUBTITLE_TABLE);
        assert_eq!(payload["collections"][0]["entries"][0]["values"]["en"], "Ann: Hello.");
    }

    #[test]
    fn writes_ids_into_files() {
        let d = tempfile::tempdir().unwrap();
        let n = d.path().join(NARRATIVE_DIR);
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join("main.ink"), "Hi. #speaker:Ann\n-> END\n").unwrap();
        let e = write_missing_ids(d.path()).unwrap();
        assert_eq!(e.inserted.len(), 1);
        let text = std::fs::read_to_string(n.join("main.ink")).unwrap();
        assert!(text.starts_with("Hi. #speaker:Ann #id:main_"), "{text}");
        assert!(write_missing_ids(d.path()).unwrap().inserted.is_empty());
    }

    #[test]
    fn writer_prompt_carries_bibles_and_rules() {
        let c = characters::parse("Design/characters/ann.md", "---\nname: Ann\n---\n# Ann\n## Voice\nDry wit.");
        let p = writer_prompt("Ann meets the player at the docks", &[c], &["Assets/_Project/Narrative/main.ink".into()]);
        assert!(p.contains("Dry wit.") && p.contains("dialogue_check") && p.contains("#speaker:Name") && p.contains("main.ink"));
        let bp = writer_blueprint("Ann meets the player", &[], &[]);
        assert_eq!(bp.tasks[0].role, crate::Role::UiDesign2d);
        assert!(bp.to_dag().is_ok());
    }
}
