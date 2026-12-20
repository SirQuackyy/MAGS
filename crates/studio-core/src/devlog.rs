//! Devlog drafts: what happened in the project (merged features, decisions, closed bugs,
//! performance and build-size changes, playtests) turned into a post for players or
//! developers, with the best GIFs / screenshots the project already has.
//!
//! Drafts are Markdown files with front-matter under `Docs/Devlog/<date>-<slug>.md`. They are
//! only ever exported as text (Markdown, Steam event BBCode, HTML for rich-text editors such as
//! itch.io's) — posting stays a manual step; the studio never posts or stores store credentials.

use crate::perf::{BuildRun, PerfRun};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEVLOG_DIR: &str = "Docs/Devlog";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tone {
    #[default]
    Casual,
    Technical,
    PatchNotes,
}

impl Tone {
    pub const ALL: [Tone; 3] = [Tone::Casual, Tone::Technical, Tone::PatchNotes];

    pub fn label(self) -> &'static str {
        match self {
            Tone::Casual => "Casual",
            Tone::Technical => "Technical",
            Tone::PatchNotes => "Patch notes",
        }
    }

    fn guide(self) -> &'static str {
        match self {
            Tone::Casual => "friendly and enthusiastic, first person plural (\"we\"), short paragraphs, a little personality, no hype words like \"revolutionary\"",
            Tone::Technical => "precise and matter-of-fact; explain how things work and why decisions were made; name systems, numbers and trade-offs",
            Tone::PatchNotes => "terse patch-notes style: every section is a bullet list of changes (Added / Changed / Fixed), no prose intro beyond one line",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Audience {
    #[default]
    Players,
    Developers,
}

impl Audience {
    pub const ALL: [Audience; 2] = [Audience::Players, Audience::Developers];

    pub fn label(self) -> &'static str {
        match self {
            Audience::Players => "Players",
            Audience::Developers => "Developers",
        }
    }

    fn guide(self) -> &'static str {
        match self {
            Audience::Players => "players and wishlisters: describe what they will see and feel in the game; never mention internal tools, agents, branches, commits, file paths or code",
            Audience::Developers => "fellow game developers: behind-the-scenes, how features were built, tools and techniques, lessons learned",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Length {
    Short,
    #[default]
    Medium,
    Long,
}

impl Length {
    pub const ALL: [Length; 3] = [Length::Short, Length::Medium, Length::Long];

    pub fn label(self) -> &'static str {
        match self {
            Length::Short => "Short",
            Length::Medium => "Medium",
            Length::Long => "Long",
        }
    }

    pub fn words(self) -> u32 {
        match self {
            Length::Short => 150,
            Length::Medium => 400,
            Length::Long => 800,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DevlogOptions {
    pub tone: Tone,
    pub audience: Audience,
    pub length: Length,
    /// Window start (default: Monday 00:00 of this week, local time).
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    /// Optional angle ("the boss fight", "performance week").
    pub focus: Option<String>,
}

// ------------------------------------------------------------------ activity

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureNote {
    pub idea: String,
    pub title: String,
    pub summary: String,
    pub merged_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionNote {
    pub id: String,
    pub title: String,
    pub decision: String,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BugNote {
    pub title: String,
    pub finished_ms: i64,
}

/// Everything that happened in a window — the devlog's raw material.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub since_ms: i64,
    pub until_ms: i64,
    pub features: Vec<FeatureNote>,
    pub decisions: Vec<DecisionNote>,
    pub bugs_closed: Vec<BugNote>,
    /// `Main: p95 frame time 18.2 → 14.1 ms`, `windows64 build: 312 MB → 280 MB`
    pub perf: Vec<String>,
    /// `AI playtest Dec 10: 3 bugs, 1 soft-lock`, `Playtest "boss-fight" (4 min, no errors)`
    pub playtests: Vec<String>,
    /// Queued backlog items (what's next).
    pub next_up: Vec<String>,
    pub media: Vec<MediaItem>,
}

impl Activity {
    pub fn is_empty(&self) -> bool {
        self.features.is_empty() && self.decisions.is_empty() && self.bugs_closed.is_empty() && self.perf.is_empty() && self.playtests.is_empty()
    }

    /// Short stats line for the panel.
    pub fn headline(&self) -> String {
        format!(
            "{} feature(s) · {} decision(s) · {} bug fix(es) · {} perf/build note(s) · {} playtest(s) · {} media file(s)",
            self.features.len(),
            self.decisions.len(),
            self.bugs_closed.len(),
            self.perf.len(),
            self.playtests.len(),
            self.media.len()
        )
    }
}

pub fn in_window(ms: i64, since: i64, until: i64) -> bool {
    ms >= since && ms <= until
}

/// Monday 00:00 (local time in `tz`) of the week containing `now_ms`.
pub fn week_start_ms(now_ms: i64, tz: &jiff::tz::TimeZone) -> i64 {
    let fallback = now_ms - 7 * 86_400_000;
    let Ok(t) = jiff::Timestamp::from_millisecond(now_ms) else { return fallback };
    let z = t.to_zoned_datetime(tz.clone());
    let back = z.weekday().to_monday_zero_offset() as i64;
    z.start_of_day().ok().and_then(|d| d.checked_sub(jiff::Span::new().days(back)).ok()).map(|d| d.timestamp().as_millisecond()).unwrap_or(fallback)
}

/// `[start, end]` of the previous full week (Monday 00:00 → Monday 00:00).
pub fn last_week(now_ms: i64, tz: &jiff::tz::TimeZone) -> (i64, i64) {
    let this = week_start_ms(now_ms, tz);
    (week_start_ms(this - 1, tz), this - 1)
}

pub fn date_of(ms: i64, tz: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_millisecond(ms).map(|t| t.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%d").to_string()).unwrap_or_else(|_| "1970-01-01".into())
}

/// Performance and build-size changes inside the window, compared with the last run before it.
pub fn perf_lines(perf: &[(String, Vec<PerfRun>)], builds: &[(String, Vec<BuildRun>)], since: i64, until: i64) -> Vec<String> {
    let mut out = vec![];
    for (scene, runs) in perf {
        let mut r: Vec<&PerfRun> = runs.iter().filter(|r| r.p95_ms.is_some()).collect();
        r.sort_by_key(|r| r.ts_ms);
        let inside: Vec<&&PerfRun> = r.iter().filter(|x| in_window(x.ts_ms, since, until)).collect();
        let Some(last) = inside.last() else { continue };
        let before = r.iter().rev().find(|x| x.ts_ms < since).or(inside.first().copied()).copied();
        let (a, b) = (before.and_then(|x| x.p95_ms).unwrap_or(0.0), last.p95_ms.unwrap_or(0.0));
        let name = scene.rsplit('/').next().unwrap_or(scene).trim_end_matches(".unity");
        if before.is_some_and(|x| x.id != last.id) && (a - b).abs() >= 0.05 * a.max(0.001) {
            out.push(format!("{name}: p95 frame time {a:.1} → {b:.1} ms"));
        } else {
            out.push(format!("{name}: p95 frame time {b:.1} ms"));
        }
    }
    for (target, runs) in builds {
        let mut r: Vec<&BuildRun> = runs.iter().filter(|r| r.ok && r.size_bytes.is_some()).collect();
        r.sort_by_key(|r| r.ts_ms);
        let inside: Vec<&&BuildRun> = r.iter().filter(|x| in_window(x.ts_ms, since, until)).collect();
        let Some(last) = inside.last() else { continue };
        let before = r.iter().rev().find(|x| x.ts_ms < since).copied();
        let mb = |b: i64| b as f64 / 1_048_576.0;
        match before {
            Some(p) if p.size_bytes != last.size_bytes => out.push(format!("{target} build: {:.0} MB → {:.0} MB", mb(p.size_bytes.unwrap_or(0)), mb(last.size_bytes.unwrap_or(0)))),
            _ => out.push(format!("{target} build: {:.0} MB", mb(last.size_bytes.unwrap_or(0)))),
        }
    }
    out
}

// ------------------------------------------------------------------ media

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaKind {
    Gif,
    Image,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaSource {
    StoreKit,
    Golden,
    Heatmap,
    Playtest,
    Devlog,
}

impl MediaSource {
    pub fn label(self) -> &'static str {
        match self {
            MediaSource::StoreKit => "store kit",
            MediaSource::Golden => "golden screenshot",
            MediaSource::Heatmap => "heatmap",
            MediaSource::Playtest => "playtest shot",
            MediaSource::Devlog => "devlog media",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    /// Project-relative, `/` separators.
    pub path: String,
    pub kind: MediaKind,
    pub source: MediaSource,
    pub modified_ms: i64,
    pub bytes: u64,
    pub score: f64,
}

fn media_kind(path: &str) -> Option<MediaKind> {
    let e = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match e.as_str() {
        "gif" => Some(MediaKind::Gif),
        "png" | "jpg" | "jpeg" | "webp" => Some(MediaKind::Image),
        "mp4" | "webm" | "mov" => Some(MediaKind::Video),
        _ => None,
    }
}

fn source_of(rel: &str) -> Option<MediaSource> {
    if rel.starts_with("Marketing/") {
        Some(MediaSource::StoreKit)
    } else if rel.starts_with("Tests/Golden/") || rel.contains("/Golden/") {
        Some(MediaSource::Golden)
    } else if rel.starts_with("Docs/Playtests/") {
        Some(MediaSource::Heatmap)
    } else if rel.starts_with("Tests/Replays/") || rel.starts_with("Tests/Playtests/") {
        Some(MediaSource::Playtest)
    } else if rel.starts_with(DEVLOG_DIR) {
        Some(MediaSource::Devlog)
    } else {
        None
    }
}

/// Media files under the project's marketing / test / playtest folders changed since `since_ms`.
pub fn scan_media(root: &Path, since_ms: i64) -> Vec<MediaItem> {
    let mut out = vec![];
    for dir in ["Marketing", "Tests/Golden", "Tests/Replays", "Tests/Playtests", "Docs/Playtests", DEVLOG_DIR] {
        let base = root.join(dir);
        if !base.is_dir() {
            continue;
        }
        for e in walkdir::WalkDir::new(&base).max_depth(6).into_iter().filter_entry(|e| e.file_name() != "frames").flatten() {
            if !e.file_type().is_file() {
                continue;
            }
            let rel = e.path().strip_prefix(root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
            let (Some(kind), Some(source)) = (media_kind(&rel), source_of(&rel)) else { continue };
            let Ok(md) = e.metadata() else { continue };
            let modified_ms = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            if modified_ms < since_ms {
                continue;
            }
            out.push(MediaItem { path: rel, kind, source, modified_ms, bytes: md.len(), score: 0.0 });
        }
    }
    out
}

/// Score and sort media: GIFs first, store-kit output over raw playtest shots, newer files,
/// file names that mention a feature; oversized files (posts load slowly) and near-duplicate
/// shots from the same folder (at most two per folder) are pushed down / dropped.
pub fn rank_media(mut items: Vec<MediaItem>, keywords: &[String], since_ms: i64, until_ms: i64) -> Vec<MediaItem> {
    let span = (until_ms - since_ms).max(1) as f64;
    let words: Vec<String> = keywords.iter().flat_map(|k| k.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 4).map(str::to_ascii_lowercase).collect::<Vec<_>>()).collect();
    for m in &mut items {
        let kind = match m.kind {
            MediaKind::Gif => 3.0,
            MediaKind::Video => 2.0,
            MediaKind::Image => 1.5,
        };
        let source = match m.source {
            MediaSource::StoreKit => 2.0,
            MediaSource::Devlog => 1.6,
            MediaSource::Golden => 1.2,
            MediaSource::Heatmap => 1.0,
            MediaSource::Playtest => 0.8,
        };
        let fresh = ((m.modified_ms - since_ms) as f64 / span).clamp(0.0, 1.0);
        let name = m.path.rsplit('/').next().unwrap_or(&m.path).to_ascii_lowercase();
        let relevant = if words.iter().any(|w| name.contains(w.as_str()) || m.path.to_ascii_lowercase().contains(&format!("/{w}"))) { 1.5 } else { 0.0 };
        let size = if m.bytes > 10 * 1024 * 1024 { 0.3 } else { 1.0 };
        m.score = ((kind * source) + relevant) * (1.0 + 0.5 * fresh) * size;
    }
    items.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then(b.modified_ms.cmp(&a.modified_ms)).then(a.path.cmp(&b.path)));
    let mut per_dir: BTreeMap<String, usize> = BTreeMap::new();
    items.retain(|m| {
        let dir = m.path.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
        let n = per_dir.entry(dir).or_default();
        *n += 1;
        *n <= 2
    });
    items
}

// ------------------------------------------------------------------ the draft

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DraftSection {
    pub heading: String,
    pub body: String,
    /// Project-relative media paths shown under the section.
    pub media: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DevlogDraft {
    pub title: String,
    pub date: String,
    pub intro: String,
    pub sections: Vec<DraftSection>,
    pub next_up: Vec<String>,
    pub tags: Vec<String>,
    pub tone: Tone,
    pub audience: Audience,
    /// Cover image (project-relative).
    pub cover: Option<String>,
}

/// Structured-output schema for the writer turn.
pub fn devlog_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "intro", "sections", "nextUp", "tags", "cover"],
        "properties": {
            "title": {"type": "string"},
            "intro": {"type": "string"},
            "sections": {"type": "array", "items": {
                "type": "object", "additionalProperties": false,
                "required": ["heading", "body", "media"],
                "properties": {
                    "heading": {"type": "string"},
                    "body": {"type": "string", "description": "Markdown: paragraphs and/or - bullet lists; no headings, no images"},
                    "media": {"type": "array", "items": {"type": "string"}, "description": "paths from the media list only"}
                }
            }},
            "nextUp": {"type": "array", "items": {"type": "string"}},
            "tags": {"type": "array", "items": {"type": "string"}},
            "cover": {"type": ["string", "null"], "description": "one path from the media list, or null"}
        }
    })
}

/// The writer prompt (an Ideation read-only turn; no tools needed).
pub fn devlog_prompt(a: &Activity, o: &DevlogOptions, project: &str, tz: &jiff::tz::TimeZone) -> String {
    let mut s = format!(
        "Write a devlog post for the game project \"{project}\" covering {} to {}.\n\nAudience: {}.\nTone: {}.\nLength: about {} words in total.\n",
        date_of(a.since_ms, tz),
        date_of(a.until_ms, tz),
        o.audience.guide(),
        o.tone.guide(),
        o.length.words()
    );
    if let Some(f) = o.focus.as_deref().filter(|f| !f.trim().is_empty()) {
        s += &format!("Angle / focus: {}\n", f.trim());
    }
    s += "\nRules: only use the facts below — never invent features, numbers or dates. One section per merged feature (group tiny ones), then optional sections for fixes, performance and playtesting. Attach media only from the MEDIA list (exact paths), at most two per section, and only where it plausibly shows that section; pick the best one as cover. `nextUp` comes from the queued backlog (rephrase for the audience; drop internal chores for players). Tags: 3–6 short lowercase words.\n";
    s += "\nMERGED FEATURES\n";
    for f in &a.features {
        s += &format!("- {} ({}): {}\n", f.title, date_of(f.merged_ms, tz), one_line(&f.summary, 400));
    }
    if a.features.is_empty() {
        s += "- (none)\n";
    }
    s += "\nDECISIONS\n";
    for d in &a.decisions {
        s += &format!("- {} {}: {}\n", d.id, d.title, one_line(&d.decision, 300));
    }
    s += "\nBUGS FIXED\n";
    for b in &a.bugs_closed {
        s += &format!("- {}\n", one_line(&b.title, 200));
    }
    s += "\nPERFORMANCE / BUILD SIZE\n";
    for p in &a.perf {
        s += &format!("- {p}\n");
    }
    s += "\nPLAYTESTS\n";
    for p in &a.playtests {
        s += &format!("- {p}\n");
    }
    s += "\nQUEUED NEXT\n";
    for n in a.next_up.iter().take(8) {
        s += &format!("- {}\n", one_line(n, 200));
    }
    s += "\nMEDIA (best first)\n";
    for m in a.media.iter().take(20) {
        s += &format!("- {} ({:?}, {})\n", m.path, m.kind, m.source.label());
    }
    s
}

fn one_line(s: &str, max: usize) -> String {
    let t: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > max {
        format!("{}…", t.chars().take(max).collect::<String>())
    } else {
        t
    }
}

/// Validate the writer's JSON into a draft (media limited to files that were offered).
pub fn draft_from_json(v: &Value, a: &Activity, o: &DevlogOptions, date: &str) -> Result<DevlogDraft> {
    let mut d: DevlogDraft = serde_json::from_value(v.clone()).context("the writer returned an unexpected shape")?;
    if d.title.trim().is_empty() || d.sections.is_empty() {
        bail!("the writer returned an empty devlog");
    }
    let offered: std::collections::HashSet<&str> = a.media.iter().map(|m| m.path.as_str()).collect();
    for s in &mut d.sections {
        s.media.retain(|m| offered.contains(m.as_str()));
        s.media.truncate(2);
    }
    d.cover = d.cover.filter(|c| offered.contains(c.as_str()));
    d.tags = d.tags.into_iter().map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).take(6).collect();
    d.date = date.to_owned();
    d.tone = o.tone;
    d.audience = o.audience;
    Ok(d)
}

/// A no-agent draft straight from the facts (also the fallback when no agent is available).
pub fn template_draft(a: &Activity, o: &DevlogOptions, date: &str) -> DevlogDraft {
    let mut sections = vec![];
    let mut media = a.media.iter().map(|m| m.path.clone());
    for f in &a.features {
        let body = if o.tone == Tone::PatchNotes { format!("- {}", one_line(&f.summary, 300)) } else { one_line(&f.summary, 600) };
        sections.push(DraftSection { heading: f.title.clone(), body, media: media.next().into_iter().collect() });
    }
    if !a.bugs_closed.is_empty() {
        sections.push(DraftSection { heading: "Fixes".into(), body: a.bugs_closed.iter().map(|b| format!("- {}", one_line(&b.title, 200))).collect::<Vec<_>>().join("\n"), media: vec![] });
    }
    if !a.perf.is_empty() {
        sections.push(DraftSection { heading: "Performance".into(), body: a.perf.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n"), media: vec![] });
    }
    if o.audience == Audience::Developers && !a.decisions.is_empty() {
        sections.push(DraftSection { heading: "Decisions".into(), body: a.decisions.iter().map(|d| format!("- **{}** — {}", d.title, one_line(&d.decision, 200))).collect::<Vec<_>>().join("\n"), media: vec![] });
    }
    if !a.playtests.is_empty() {
        sections.push(DraftSection { heading: "Playtesting".into(), body: a.playtests.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n"), media: vec![] });
    }
    let title = match a.features.len() {
        0 => format!("Devlog — week of {date}"),
        1 => format!("Devlog: {}", a.features[0].title),
        n => format!("Devlog: {} and {} more", a.features[0].title, n - 1),
    };
    DevlogDraft {
        title,
        date: date.to_owned(),
        intro: format!("Here is what changed this week: {}.", a.headline()),
        sections,
        next_up: a.next_up.iter().take(5).cloned().collect(),
        tags: vec!["devlog".into()],
        tone: o.tone,
        audience: o.audience,
        cover: a.media.first().map(|m| m.path.clone()),
    }
}

fn yaml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `![](…)` link from `Docs/Devlog/<file>.md` to a project-relative media path.
fn media_link(path: &str) -> String {
    format!("../../{path}")
}

pub fn render_markdown(d: &DevlogDraft) -> String {
    let mut s = String::from("---\n");
    s += &format!("title: {}\n", yaml_str(&d.title));
    s += &format!("date: {}\n", d.date);
    s += &format!("tone: {}\n", serde_json::to_value(d.tone).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default());
    s += &format!("audience: {}\n", serde_json::to_value(d.audience).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default());
    s += &format!("tags: [{}]\n", d.tags.iter().map(|t| yaml_str(t)).collect::<Vec<_>>().join(", "));
    if let Some(c) = &d.cover {
        s += &format!("cover: {}\n", yaml_str(c));
    }
    s += "status: draft\n---\n\n";
    s += &format!("# {}\n\n", d.title.trim());
    if let Some(c) = &d.cover {
        s += &format!("![cover]({})\n\n", media_link(c));
    }
    if !d.intro.trim().is_empty() {
        s += &format!("{}\n\n", d.intro.trim());
    }
    for sec in &d.sections {
        s += &format!("## {}\n\n{}\n\n", sec.heading.trim(), sec.body.trim());
        for m in &sec.media {
            if Some(m) != d.cover.as_ref() {
                s += &format!("![{}]({})\n\n", m.rsplit('/').next().unwrap_or(m), media_link(m));
            }
        }
    }
    if !d.next_up.is_empty() {
        s += "## What's next\n\n";
        for n in &d.next_up {
            s += &format!("- {}\n", n.trim());
        }
        s.push('\n');
    }
    s.trim_end().to_owned() + "\n"
}

/// Front-matter key/values and the Markdown body after it.
pub fn front_matter(md: &str) -> (BTreeMap<String, String>, &str) {
    let mut fm = BTreeMap::new();
    let Some(rest) = md.strip_prefix("---\n").or_else(|| md.strip_prefix("---\r\n")) else { return (fm, md) };
    let Some(end) = rest.find("\n---") else { return (fm, md) };
    for l in rest[..end].lines() {
        if let Some((k, v)) = l.split_once(':') {
            fm.insert(k.trim().to_owned(), v.trim().trim_matches('"').to_owned());
        }
    }
    (fm, rest[end + 4..].trim_start_matches(['\r', '\n']))
}

/// `Docs/Devlog/<date>-<slug>.md`, numbered when the name is taken.
pub fn draft_path(root: &Path, d: &DevlogDraft) -> PathBuf {
    let dir = root.join(DEVLOG_DIR);
    let slug = crate::db::slugify(&d.title, 48);
    let slug = if slug.is_empty() { "devlog".to_owned() } else { slug };
    let mut p = dir.join(format!("{}-{slug}.md", d.date));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{}-{slug}-{n}.md", d.date));
        n += 1;
    }
    p
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftInfo {
    /// Project-relative.
    pub path: String,
    pub title: String,
    pub date: String,
    pub words: usize,
    pub status: String,
}

pub fn list_drafts(root: &Path) -> Vec<DraftInfo> {
    let mut out = vec![];
    let Ok((directory, _)) = crate::guard::resolve_in_root(root, DEVLOG_DIR) else { return out };
    let Ok(rd) = std::fs::read_dir(directory) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let rel = format!("{DEVLOG_DIR}/{}", e.file_name().to_string_lossy());
        let Ok(checked) = checked_draft_path(root, &rel) else { continue };
        let Ok(text) = std::fs::read_to_string(checked) else { continue };
        let (fm, body) = front_matter(&text);
        out.push(DraftInfo {
            title: fm.get("title").cloned().unwrap_or_else(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
            date: fm.get("date").cloned().unwrap_or_default(),
            words: body.split_whitespace().filter(|w| !w.starts_with('#') && !w.starts_with("![")).count(),
            status: fm.get("status").cloned().unwrap_or_else(|| "draft".into()),
            path: rel,
        });
    }
    out.sort_by(|a, b| b.date.cmp(&a.date).then(b.path.cmp(&a.path)));
    out
}

/// A project-relative draft path the panel may read / write (`Docs/Devlog/*.md`, no `..`).
pub fn checked_draft_path(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = rel.replace('\\', "/");
    if !rel.starts_with(&format!("{DEVLOG_DIR}/")) || !rel.ends_with(".md") || rel.split('/').any(|c| c == ".." || c.is_empty()) || rel[DEVLOG_DIR.len() + 1..].contains('/') {
        bail!("devlog drafts live in {DEVLOG_DIR}/*.md");
    }
    let (path, _) = crate::guard::resolve_in_root(root, &rel)?;
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() => bail!("Devlog drafts must use regular files in the project."),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(path)
}

// ------------------------------------------------------------------ export

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportFormat {
    /// The draft as Markdown without front-matter.
    Markdown,
    /// Steam event / announcement body (BBCode).
    SteamBbcode,
    /// HTML for rich-text editors (itch.io devlogs and other blogs accept pasted HTML).
    Html,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 3] = [ExportFormat::Markdown, ExportFormat::SteamBbcode, ExportFormat::Html];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "Markdown",
            ExportFormat::SteamBbcode => "Steam event (BBCode)",
            ExportFormat::Html => "HTML (itch.io / blogs)",
        }
    }
}

/// `[text](url)` at the start of `r` → (text, url, bytes consumed).
fn parse_link(r: &str) -> Option<(&str, &str, usize)> {
    let close = r.find("](")?;
    let op = r[close..].find(')')? + close;
    let t = &r[1..close];
    if t.contains('[') {
        return None;
    }
    Some((t, &r[close + 2..op], op + 1))
}

/// Inline Markdown → BBCode / HTML (bold, italic, code, links, images).
fn inline(text: &str, html: bool, images: &mut Vec<String>) -> String {
    let esc = |s: &str| if html { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") } else { s.to_owned() };
    let mut out = String::new();
    let mut i = 0;
    'scan: while i < text.len() {
        let r = &text[i..];
        if let Some(rest) = r.strip_prefix('!') {
            if let Some((alt, src, len)) = rest.starts_with('[').then(|| parse_link(rest)).flatten() {
                let file = src.rsplit('/').next().unwrap_or(src);
                images.push(src.trim_start_matches("../../").to_owned());
                out += &if html { format!("<img src=\"{}\" alt=\"{}\">", esc(file), esc(alt)) } else { format!("[img]{file}[/img]") };
                i += 1 + len;
                continue;
            }
        }
        if r.starts_with('[') {
            if let Some((t, u, len)) = parse_link(r) {
                out += &if html { format!("<a href=\"{}\">{}</a>", esc(u), inline(t, html, images)) } else { format!("[url={u}]{}[/url]", inline(t, html, images)) };
                i += len;
                continue;
            }
        }
        for (md, bb, ht) in [("**", "b", "strong"), ("`", "code", "code"), ("*", "i", "em"), ("_", "i", "em")] {
            let Some(after) = r.strip_prefix(md) else { continue };
            let Some(end) = after.find(md) else { continue };
            let inner = &after[..end];
            let prev = text[..i].chars().last();
            let next = after[end + md.len()..].chars().next();
            let boundary = md != "_" || (prev.is_none_or(|c| !c.is_alphanumeric()) && next.is_none_or(|c| !c.is_alphanumeric()));
            if inner.is_empty() || inner.starts_with(' ') || inner.ends_with(' ') || !boundary {
                continue;
            }
            out += &if md == "`" {
                if html {
                    format!("<code>{}</code>", esc(inner))
                } else {
                    format!("[noparse]{inner}[/noparse]")
                }
            } else {
                let body = inline(inner, html, images);
                if html {
                    format!("<{ht}>{body}</{ht}>")
                } else {
                    format!("[{bb}]{body}[/{bb}]")
                }
            };
            i += md.len() * 2 + end;
            continue 'scan;
        }
        let c = r.chars().next().expect("non-empty");
        out += &esc(c.encode_utf8(&mut [0u8; 4]));
        i += c.len_utf8();
    }
    out
}

/// Export a draft (with or without front-matter). Returns the text and the media files the
/// target needs uploaded by hand (Steam / itch.io host their own images).
pub fn export(md: &str, fmt: ExportFormat) -> (String, Vec<String>) {
    let (_, body) = front_matter(md);
    let mut images = vec![];
    if fmt == ExportFormat::Markdown {
        let mut imgs = vec![];
        for l in body.lines() {
            let _ = inline(l, true, &mut imgs);
        }
        return (body.trim().to_owned() + "\n", imgs);
    }
    let html = fmt == ExportFormat::Html;
    let mut out: Vec<String> = vec![];
    let mut list: Option<&str> = None; // "ul" | "ol"
    let mut para: Vec<String> = vec![];
    let mut code = false;
    let close_list = |out: &mut Vec<String>, list: &mut Option<&str>| {
        if let Some(k) = list.take() {
            out.push(if html { format!("</{k}>") } else if k == "ol" { "[/olist]".into() } else { "[/list]".into() });
        }
    };
    let flush = |out: &mut Vec<String>, para: &mut Vec<String>| {
        if !para.is_empty() {
            let p = para.join(" ");
            out.push(if html { format!("<p>{p}</p>") } else { p });
            para.clear();
        }
    };
    for raw in body.lines() {
        let l = raw.trim_end();
        if l.trim_start().starts_with("```") {
            flush(&mut out, &mut para);
            close_list(&mut out, &mut list);
            code = !code;
            out.push(if html { (if code { "<pre><code>" } else { "</code></pre>" }).into() } else { (if code { "[code]" } else { "[/code]" }).into() });
            continue;
        }
        if code {
            out.push(if html { l.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } else { l.to_owned() });
            continue;
        }
        let t = l.trim();
        if t.is_empty() {
            flush(&mut out, &mut para);
            close_list(&mut out, &mut list);
            continue;
        }
        if t == "---" || t == "***" {
            flush(&mut out, &mut para);
            close_list(&mut out, &mut list);
            out.push(if html { "<hr>".into() } else { "[hr][/hr]".into() });
            continue;
        }
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            flush(&mut out, &mut para);
            close_list(&mut out, &mut list);
            let lvl = hashes.min(3);
            let text = inline(t[hashes..].trim(), html, &mut images);
            out.push(if html { format!("<h{lvl}>{text}</h{lvl}>") } else { format!("[h{lvl}]{text}[/h{lvl}]") });
            continue;
        }
        let ordered = t.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).map(|(_, r)| r);
        let bullet = t.strip_prefix("- ").or_else(|| t.strip_prefix("* "));
        if let Some(item) = bullet.or(ordered) {
            flush(&mut out, &mut para);
            let kind = if bullet.is_some() { "ul" } else { "ol" };
            if list != Some(kind) {
                close_list(&mut out, &mut list);
                out.push(if html { format!("<{kind}>") } else if kind == "ol" { "[olist]".into() } else { "[list]".into() });
                list = Some(kind);
            }
            let text = inline(item, html, &mut images);
            out.push(if html { format!("<li>{text}</li>") } else { format!("[*]{text}") });
            continue;
        }
        close_list(&mut out, &mut list);
        para.push(inline(t, html, &mut images));
    }
    flush(&mut out, &mut para);
    close_list(&mut out, &mut list);
    let sep = if html { "\n" } else { "\n\n" };
    let mut text = out.join(sep);
    // BBCode lists read better without blank lines between items
    if !html {
        text = text.replace("\n\n[*]", "\n[*]").replace("[list]\n\n", "[list]\n").replace("[olist]\n\n", "[olist]\n").replace("\n\n[/list]", "\n[/list]").replace("\n\n[/olist]", "\n[/olist]");
    }
    (text.trim().to_owned() + "\n", images)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act() -> Activity {
        Activity {
            since_ms: 1_000,
            until_ms: 9_000,
            features: vec![
                FeatureNote { idea: "idea-1".into(), title: "Dash ability".into(), summary: "Press Shift to dash through enemies.".into(), merged_ms: 2_000 },
                FeatureNote { idea: "idea-2".into(), title: "Boss fight".into(), summary: "A three-phase boss in the crypt.".into(), merged_ms: 3_000 },
            ],
            bugs_closed: vec![BugNote { title: "Player falls through the bridge".into(), finished_ms: 4_000 }],
            perf: vec!["Main: p95 frame time 18.2 → 14.1 ms".into()],
            next_up: vec!["Inventory screen".into()],
            media: vec![MediaItem { path: "Marketing/2026-12-11/clips/dash.gif".into(), kind: MediaKind::Gif, source: MediaSource::StoreKit, modified_ms: 5_000, bytes: 100, score: 1.0 }],
            ..Default::default()
        }
    }

    #[test]
    fn weeks_start_on_local_monday() {
        let tz = jiff::tz::TimeZone::UTC;
        // Thursday 2026-12-10 15:00 UTC
        let now = jiff::Timestamp::from_second(1_796_914_800).unwrap().as_millisecond();
        assert_eq!(date_of(now, &tz), "2026-12-10");
        let ws = week_start_ms(now, &tz);
        assert_eq!(date_of(ws, &tz), "2026-12-07");
        assert_eq!(ws % 86_400_000, 0, "midnight");
        let (a, b) = last_week(now, &tz);
        assert_eq!((date_of(a, &tz).as_str(), date_of(b, &tz).as_str()), ("2026-11-30", "2026-12-06"));
        assert!(in_window(ws, ws, now) && !in_window(ws - 1, ws, now));
    }

    #[test]
    fn perf_lines_compare_with_the_run_before_the_window() {
        let run = |id, ts, p95| PerfRun { id, ts_ms: ts, idea_id: None, scene: "Assets/Scenes/Main.unity".into(), frames: 300, p50_ms: None, p95_ms: Some(p95), p99_ms: None, gc_alloc_bytes: None, draw_calls: None, pass: true, alert: None };
        let build = |id, ts, mb: i64| BuildRun { id, ts_ms: ts, idea_id: None, target: "windows64".into(), output: None, size_bytes: Some(mb * 1_048_576), duration_s: 1.0, ok: true, alert: None };
        let perf = vec![("Assets/Scenes/Main.unity".to_owned(), vec![run(1, 500, 18.2), run(2, 2_000, 16.0), run(3, 3_000, 14.1)])];
        let builds = vec![("windows64".to_owned(), vec![build(1, 100, 312), build(2, 4_000, 280)])];
        let l = perf_lines(&perf, &builds, 1_000, 9_000);
        assert_eq!(l, ["Main: p95 frame time 18.2 → 14.1 ms", "windows64 build: 312 MB → 280 MB"]);
        assert!(perf_lines(&perf, &builds, 10_000, 20_000).is_empty(), "nothing in the window");
    }

    #[test]
    fn media_ranking_prefers_gifs_store_kit_relevance_and_caps_folders() {
        let m = |p: &str, kind, source, t, bytes| MediaItem { path: p.into(), kind, source, modified_ms: t, bytes, score: 0.0 };
        let items = vec![
            m("Tests/Replays/run1/shots/001.png", MediaKind::Image, MediaSource::Playtest, 8_000, 10),
            m("Tests/Replays/run1/shots/002.png", MediaKind::Image, MediaSource::Playtest, 8_000, 10),
            m("Tests/Replays/run1/shots/003.png", MediaKind::Image, MediaSource::Playtest, 8_000, 10),
            m("Marketing/2026-12-11/clips/highlight.gif", MediaKind::Gif, MediaSource::StoreKit, 2_000, 1_000),
            m("Marketing/2026-12-11/store/dash_capsule.png", MediaKind::Image, MediaSource::StoreKit, 2_000, 1_000),
            m("Marketing/2026-12-11/clips/huge.gif", MediaKind::Gif, MediaSource::StoreKit, 9_000, 50 * 1024 * 1024),
        ];
        let r = rank_media(items, &["Dash ability".into()], 1_000, 9_000);
        assert_eq!(r[0].path, "Marketing/2026-12-11/clips/highlight.gif");
        assert!(r.iter().position(|x| x.path.ends_with("dash_capsule.png")).unwrap() < r.iter().position(|x| x.path.ends_with("001.png")).unwrap(), "feature name in the file name ranks up");
        assert!(r.iter().position(|x| x.path.ends_with("huge.gif")).unwrap() > 0, "oversized GIF is pushed down");
        assert_eq!(r.iter().filter(|x| x.path.starts_with("Tests/Replays/run1/shots/")).count(), 2, "two per folder");
    }

    #[test]
    fn markdown_has_front_matter_media_links_and_round_trips_metadata() {
        let a = act();
        let d = template_draft(&a, &DevlogOptions::default(), "2026-12-11");
        let md = render_markdown(&d);
        assert!(md.starts_with("---\ntitle: \"Devlog: Dash ability and 1 more\"\ndate: 2026-12-11\ntone: casual\naudience: players\n"), "{md}");
        assert!(md.contains("## Dash ability\n\nPress Shift to dash through enemies."));
        assert!(md.contains("![cover](../../Marketing/2026-12-11/clips/dash.gif)"));
        assert!(md.contains("## Fixes\n\n- Player falls through the bridge"));
        assert!(md.contains("## What's next\n\n- Inventory screen"));
        let (fm, body) = front_matter(&md);
        assert_eq!(fm.get("title").map(String::as_str), Some("Devlog: Dash ability and 1 more"));
        assert_eq!(fm.get("status").map(String::as_str), Some("draft"));
        assert!(body.starts_with("# Devlog"));
    }

    #[test]
    fn writer_json_is_validated() {
        let a = act();
        let v = json!({
            "title": "Dashing into the crypt",
            "intro": "Big week!",
            "sections": [{"heading": "Dash", "body": "Zoom.", "media": ["Marketing/2026-12-11/clips/dash.gif", "C:/secret.png"]}],
            "nextUp": ["Inventory"],
            "tags": ["Action", " roguelite ", ""],
            "cover": "not/offered.png"
        });
        let d = draft_from_json(&v, &a, &DevlogOptions { tone: Tone::Technical, ..Default::default() }, "2026-12-11").unwrap();
        assert_eq!(d.sections[0].media, ["Marketing/2026-12-11/clips/dash.gif"], "only offered media");
        assert_eq!(d.cover, None);
        assert_eq!(d.tags, ["action", "roguelite"]);
        assert_eq!(d.tone, Tone::Technical);
        assert!(draft_from_json(&json!({"title": "", "intro": "", "sections": [], "nextUp": [], "tags": [], "cover": null}), &a, &DevlogOptions::default(), "x").is_err());
        let p = devlog_prompt(&a, &DevlogOptions::default(), "Crypt", &jiff::tz::TimeZone::UTC);
        assert!(p.contains("- Dash ability (1970-01-01): Press Shift") && p.contains("MEDIA (best first)\n- Marketing/2026-12-11/clips/dash.gif"));
        assert!(p.contains("never mention internal tools"));
    }

    #[test]
    fn exports_to_steam_bbcode_and_html() {
        let md = "---\ntitle: \"x\"\n---\n\n# Big week\n\nWe added a **dash** and *new* `code` — see [the page](https://example.com).\n\n## Fixes\n\n- Bridge collision\n- Camera _jitter_\n\n1. one\n2. two\n\n![dash](../../Marketing/clips/dash.gif)\n\n---\n";
        let (bb, imgs) = export(md, ExportFormat::SteamBbcode);
        assert!(bb.starts_with("[h1]Big week[/h1]"), "{bb}");
        assert!(bb.contains("We added a [b]dash[/b] and [i]new[/i] [noparse]code[/noparse] — see [url=https://example.com]the page[/url]."), "{bb}");
        assert!(bb.contains("[h2]Fixes[/h2]\n\n[list]\n[*]Bridge collision\n[*]Camera [i]jitter[/i]\n[/list]"), "{bb}");
        assert!(bb.contains("[olist]\n[*]one\n[*]two\n[/olist]"), "{bb}");
        assert!(bb.contains("[img]dash.gif[/img]") && bb.contains("[hr][/hr]"));
        assert_eq!(imgs, ["Marketing/clips/dash.gif"]);
        let (html, _) = export(md, ExportFormat::Html);
        assert!(html.contains("<h1>Big week</h1>") && html.contains("<strong>dash</strong>") && html.contains("<a href=\"https://example.com\">the page</a>"), "{html}");
        assert!(html.contains("<ul>\n<li>Bridge collision</li>\n<li>Camera <em>jitter</em></li>\n</ul>"), "{html}");
        let (plain, imgs) = export(md, ExportFormat::Markdown);
        assert!(plain.starts_with("# Big week") && !plain.contains("title:"));
        assert_eq!(imgs.len(), 1);
        // snake_case words are not italicised
        let (bb, _) = export("use my_var_name here\n", ExportFormat::SteamBbcode);
        assert_eq!(bb, "use my_var_name here\n");
        // non-ASCII text survives
        let (bb, _) = export("Café **über** ✨\n", ExportFormat::SteamBbcode);
        assert_eq!(bb, "Café [b]über[/b] ✨\n");
    }

    #[test]
    fn draft_paths_stay_inside_the_devlog_folder() {
        let t = tempfile::tempdir().unwrap();
        let d = DevlogDraft { title: "Dash & Boss!".into(), date: "2026-12-11".into(), ..Default::default() };
        let p = draft_path(t.path(), &d);
        assert!(p.ends_with("Docs/Devlog/2026-12-11-dash-boss.md"), "{}", p.display());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, render_markdown(&d)).unwrap();
        assert!(draft_path(t.path(), &d).ends_with("2026-12-11-dash-boss-2.md"));
        let l = list_drafts(t.path());
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].title, "Dash & Boss!");
        for bad in ["Docs/Devlog/../x.md", "Docs/x.md", "Docs/Devlog/a/b.md", "Docs/Devlog/a.txt"] {
            assert!(checked_draft_path(t.path(), bad).is_err(), "{bad}");
        }
        assert!(checked_draft_path(t.path(), "Docs/Devlog/2026-12-11-dash-boss.md").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn ignores_symlinked_drafts_and_external_draft_directories() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let directory = project.path().join(DEVLOG_DIR);
        std::fs::create_dir_all(&directory).unwrap();
        let actual = directory.join("actual.md");
        std::fs::write(&actual, "A local draft").unwrap();
        let link = directory.join("alias.md");
        std::os::unix::fs::symlink(&actual, &link).unwrap();
        assert!(checked_draft_path(project.path(), "Docs/Devlog/alias.md").is_err());
        assert_eq!(list_drafts(project.path()).len(), 1);
        std::fs::remove_file(link).unwrap();
        std::fs::remove_file(actual).unwrap();
        std::fs::remove_dir(&directory).unwrap();

        std::fs::write(outside.path().join("outside.md"), "Outside the project").unwrap();
        std::os::unix::fs::symlink(outside.path(), directory).unwrap();
        assert!(list_drafts(project.path()).is_empty());
        assert!(checked_draft_path(project.path(), "Docs/Devlog/outside.md").is_err());
        assert!(checked_draft_path(project.path(), "Docs/Devlog/new.md").is_err());
    }
}
