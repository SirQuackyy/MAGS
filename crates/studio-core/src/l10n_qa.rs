//! Localization visual QA: every UI screen × every locale, captured and checked for text that
//! overflows or gets truncated, characters the font cannot draw, right-to-left text the UI
//! cannot shape, and elements pushed outside their parent.
//!
//! Two capture modes:
//! * **Unity** — the bridge `l10n_capture` renders each UI Toolkit screen (UI flow screens +
//!   UXML documents) in Play Mode into a RenderTexture with the translated strings
//!   substituted, and measures every text element (preferred size vs. its box, ellipsis,
//!   missing glyphs from the element's font asset). uGUI / TextMeshPro scenes are measured too.
//! * **Offline** (Editor closed) — the studio's own UXML layout (`ui_resolution_matrix_renderer`)
//!   with the same substitutions, plus a glyph check against the project's `.ttf/.otf` fonts.
//!   An estimate: real font metrics only come from Unity.
//!
//! Translations come from the Unity Localization string tables (`localization_tables export`,
//! source text → locale text) or, offline, from the translator CSVs in `Docs/Localization/`.
//! The `en-XA` pseudo-locale is generated on the fly (accented, ~30 % longer) for early runs.
//! Runs live in `.gamedev-studio/l10n-qa/<id>/run.json` (+ `shots/`); the latest also goes to
//! `Docs/QA/l10n-visual-qa.md` / `.json`.

use crate::capabilities::ProjectCapabilities;
use crate::l10n::{self, Proposal, Tables, PSEUDO_LOCALE};
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const RUNS_DIR: &str = ".gamedev-studio/l10n-qa";
pub const REPORT_MD: &str = "Docs/QA/l10n-visual-qa.md";
pub const REPORT_JSON: &str = "Docs/QA/l10n-visual-qa.json";
const SETTINGS_TABLE: &str = "l10n_qa";
/// Cap on screens × locales × resolutions per run (each is one render).
pub const MAX_RENDERS: usize = 600;

// ------------------------------------------------------------------ settings

/// `[l10n_qa]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QaSettings {
    /// Extra screens: `Assets/….uxml` documents or `Assets/….unity` scenes (uGUI / TextMeshPro).
    pub screens: Vec<String>,
    /// Folders searched for UXML documents.
    pub uxml_dirs: Vec<String>,
    /// Include the UI flow designer's screens (`Design/ui/flow.toml`).
    pub include_flow: bool,
    /// Render sizes, `WIDTHxHEIGHT`.
    pub resolutions: Vec<String>,
    /// Locales to check; empty = `[localization]` source + targets (+ `en-XA` when enabled).
    pub locales: Vec<String>,
    /// Overflow under this many pixels is ignored (anti-aliasing / rounding).
    pub tolerance_px: f32,
    pub max_screens: usize,
    /// Font files for the offline glyph check; empty = every `.ttf/.otf` under `Assets/`.
    pub fonts: Vec<String>,
}

impl Default for QaSettings {
    fn default() -> Self {
        Self {
            screens: vec![],
            uxml_dirs: vec!["Assets/_Project/UI".into()],
            include_flow: true,
            resolutions: vec!["1920x1080".into(), "1280x720".into()],
            locales: vec![],
            tolerance_px: 1.0,
            max_screens: 40,
            fonts: vec![],
        }
    }
}

impl QaSettings {
    pub fn load(root: &Path) -> Self {
        ProjectCapabilities::feature(root, SETTINGS_TABLE)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        ProjectCapabilities::set_feature(root, SETTINGS_TABLE, self)
    }

    pub fn validate(&self) -> Result<()> {
        for r in &self.resolutions {
            parse_resolution(r).with_context(|| format!("l10n_qa.resolutions: `{r}` must look like 1920x1080"))?;
        }
        for l in &self.locales {
            if !l10n::valid_locale(l) {
                bail!("l10n_qa.locales: `{l}` is not a locale code");
            }
        }
        if !(0.0..=50.0).contains(&self.tolerance_px) {
            bail!("l10n_qa.tolerance_px must be 0–50");
        }
        Ok(())
    }

    pub fn resolution_list(&self) -> Vec<(u32, u32)> {
        let v: Vec<(u32, u32)> = self.resolutions.iter().filter_map(|r| parse_resolution(r)).collect();
        if v.is_empty() { vec![(1920, 1080)] } else { v }
    }

    /// Locales to check: explicit list, else source + targets (+ pseudo when enabled).
    pub fn effective_locales(&self, l10n: &l10n::L10nSettings, pseudo: bool) -> Vec<String> {
        let mut out: Vec<String> = if self.locales.is_empty() {
            std::iter::once(l10n.source.clone()).chain(l10n.locales.iter().cloned()).collect()
        } else {
            self.locales.clone()
        };
        if (pseudo || l10n.pseudo) && !out.iter().any(|l| l == PSEUDO_LOCALE) {
            out.push(PSEUDO_LOCALE.into());
        }
        let mut seen = BTreeSet::new();
        out.retain(|l| seen.insert(l.clone()));
        out
    }
}

pub fn parse_resolution(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.trim().split_once(['x', 'X', '×'])?;
    let (w, h) = (w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?);
    ((64..=8192).contains(&w) && (64..=8192).contains(&h)).then_some((w, h))
}

pub fn resolution_label(w: u32, h: u32) -> String {
    format!("{w}x{h}")
}

// ------------------------------------------------------------------ screens

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenKind {
    Uxml,
    Scene,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub path: String,
    pub kind: ScreenKind,
    /// Display name (UI flow title or file stem).
    pub title: String,
}

fn screen_for(path: &str, title: Option<&str>) -> Option<Screen> {
    let p = path.replace('\\', "/");
    let lower = p.to_ascii_lowercase();
    let kind = if lower.ends_with(".uxml") {
        ScreenKind::Uxml
    } else if lower.ends_with(".unity") {
        ScreenKind::Scene
    } else {
        return None;
    };
    if !p.starts_with("Assets/") || p.split('/').any(|c| c == "..") {
        return None;
    }
    let stem = Path::new(&p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Some(Screen { title: title.filter(|t| !t.is_empty()).map(str::to_owned).unwrap_or(stem), path: p, kind })
}

/// Screens to check: explicit list, UI flow screens, then UXML documents under `uxml_dirs`
/// (dot-files and the studio's temporary copies skipped), capped at `max_screens`.
pub fn discover_screens(root: &Path, st: &QaSettings) -> Vec<Screen> {
    let mut out: Vec<Screen> = st.screens.iter().filter_map(|s| screen_for(s, None)).collect();
    if st.include_flow {
        if let Ok(Some(flow)) = crate::ui_flow::load(root) {
            for s in &flow.screens {
                let rel = crate::ui_flow::gen::uxml_rel(s);
                if root.join(&rel).is_file() {
                    out.extend(screen_for(&rel, Some(&s.title)));
                }
            }
        }
    }
    for dir in &st.uxml_dirs {
        let base = root.join(dir);
        let mut found = vec![];
        walk_uxml(&base, root, &mut found, 0);
        found.sort();
        out.extend(found.iter().filter_map(|p| screen_for(p, None)));
    }
    let mut seen = BTreeSet::new();
    out.retain(|s| seen.insert(s.path.clone()));
    out.truncate(st.max_screens.max(1));
    out
}

fn walk_uxml(dir: &Path, root: &Path, out: &mut Vec<String>, depth: usize) {
    if depth > 8 || out.len() > 2000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk_uxml(&p, root, out, depth + 1);
        } else if name.to_ascii_lowercase().ends_with(".uxml") {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

// ------------------------------------------------------------------ translations

/// Source text → text in `locale` for every string-table entry (the pseudo-locale is
/// generated from the source). Entries without a translation are left out (the UI keeps the
/// source text there, which `missing_translations` reports separately).
pub fn locale_texts(tables: &Tables, source: &str, locale: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for c in &tables.collections {
        for e in &c.entries {
            let Some(src) = e.value(source) else { continue };
            let text = if locale == PSEUDO_LOCALE {
                e.value(locale).map(str::to_owned).unwrap_or_else(|| l10n::pseudo_localize(src))
            } else if locale == source {
                src.to_owned()
            } else {
                match e.value(locale) {
                    Some(t) => t.to_owned(),
                    None => continue,
                }
            };
            m.insert(src.to_owned(), text);
        }
    }
    m
}

/// Tables from the translator CSVs (`Docs/Localization/<collection>.csv`) when the Editor is
/// closed. The source column must be present for the substitution to work.
pub fn tables_from_csv(root: &Path) -> Tables {
    let mut t = Tables { available: true, ..Default::default() };
    let Ok(rd) = std::fs::read_dir(root.join(l10n::CSV_DIR)) else { return t };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("csv"))).collect();
    files.sort();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let Ok(sheet) = l10n::from_csv(&text) else { continue };
        let name = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let entries = sheet.rows.into_iter().map(|(key, values)| l10n::Entry { key, values, ..Default::default() }).collect();
        for l in &sheet.locales {
            if !t.locales.contains(l) {
                t.locales.push(l.clone());
            }
        }
        t.collections.push(l10n::Collection { name, locales: sheet.locales, entries });
    }
    t
}

/// Right-to-left scripts (Arabic, Hebrew, Persian, Urdu, Pashto, Sindhi, Yiddish, Divehi, Uyghur,
/// Kurdish Sorani).
pub fn rtl_locale(code: &str) -> bool {
    let lang = code.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    matches!(lang.as_str(), "ar" | "he" | "iw" | "fa" | "ur" | "ps" | "sd" | "yi" | "dv" | "ug" | "ckb")
}

pub fn has_rtl_chars(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF))
}

// ------------------------------------------------------------------ capture model

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Shot {
    pub screen: String,
    pub locale: String,
    pub resolution: String,
    /// Project-relative PNG.
    pub png: String,
}

/// One text element of one screen × locale × resolution, as measured by the capture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ElementMetric {
    pub screen: String,
    pub locale: String,
    pub resolution: String,
    /// `Type#name` or a hierarchy path.
    pub element: String,
    pub text: String,
    /// Source-locale text the translation replaced (when known).
    pub source_text: Option<String>,
    /// Element box `[x, y, w, h]` (screen px, top-left origin).
    pub rect: [f32; 4],
    /// Space available to the text (content box, px).
    pub content: [f32; 2],
    /// Size the text wants (px); for wrapping text the height at the available width.
    pub preferred: [f32; 2],
    pub wrap: bool,
    /// Shown with an ellipsis (text-overflow: ellipsis / TMP Ellipsis) because it did not fit.
    pub elided: bool,
    pub font: String,
    /// Line count reported by the Canvas text renderer at capture time.
    pub rendered_lines: Option<u32>,
    /// Characters the element's font (and its fallbacks) cannot draw.
    pub missing: Vec<String>,
    /// `Some(true)` when the text component shapes right-to-left text (TMP isRightToLeftText).
    pub rtl_support: Option<bool>,
    /// The parent's box, when the element is clipped by it.
    pub parent: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CaptureResult {
    pub shots: Vec<Shot>,
    pub elements: Vec<ElementMetric>,
    pub warnings: Vec<String>,
}

// ------------------------------------------------------------------ issues

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IssueKind {
    Overflow,
    Truncated,
    MissingGlyphs,
    Rtl,
    Clipped,
}

impl IssueKind {
    pub fn label(self) -> &'static str {
        match self {
            IssueKind::Overflow => "text overflows",
            IssueKind::Truncated => "truncated (…)",
            IssueKind::MissingGlyphs => "missing glyphs",
            IssueKind::Rtl => "right-to-left",
            IssueKind::Clipped => "clipped by parent",
        }
    }

    /// The actions that make sense for this kind of issue.
    pub fn actions(self) -> &'static [QaAction] {
        match self {
            IssueKind::Overflow | IssueKind::Truncated | IssueKind::Clipped => &[QaAction::Shorten, QaAction::Widen],
            IssueKind::MissingGlyphs => &[QaAction::FontFallback],
            IssueKind::Rtl => &[QaAction::FontFallback, QaAction::Widen],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub id: String,
    pub kind: IssueKind,
    pub severity: Severity,
    pub screen: String,
    pub locale: String,
    pub resolution: String,
    pub element: String,
    pub text: String,
    #[serde(default)]
    pub source_text: Option<String>,
    pub detail: String,
    /// How far the text exceeds its box `[w, h]` (px; overflow / clipped).
    #[serde(default)]
    pub over_px: [f32; 2],
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub rect: [f32; 4],
}

fn issue_id(kind: IssueKind, m: &ElementMetric) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (kind, &m.screen, &m.locale, &m.resolution, &m.element, &m.text).hash(&mut h);
    format!("{:016x}", h.finish())
}

/// `[w, h]` by which the text exceeds the space it has, or `None` when it fits within `tol`.
/// Wrapping text may use the full width, so only its height counts.
pub fn overflow_px(m: &ElementMetric, tol: f32) -> Option<[f32; 2]> {
    let w = if m.wrap { 0.0 } else { m.preferred[0] - m.content[0] };
    let h = m.preferred[1] - m.content[1];
    let (w, h) = (if w > tol { w } else { 0.0 }, if h > tol { h } else { 0.0 });
    (w > 0.0 || h > 0.0).then_some([w, h])
}

/// `[w, h]` by which `rect` sticks out of `parent` (0 when inside, within `tol`).
pub fn clipped_px(rect: [f32; 4], parent: [f32; 4], tol: f32) -> Option<[f32; 2]> {
    let left = parent[0] - rect[0];
    let right = (rect[0] + rect[2]) - (parent[0] + parent[2]);
    let top = parent[1] - rect[1];
    let bottom = (rect[1] + rect[3]) - (parent[1] + parent[3]);
    let w = left.max(0.0) + right.max(0.0);
    let h = top.max(0.0) + bottom.max(0.0);
    let (w, h) = (if w > tol { w } else { 0.0 }, if h > tol { h } else { 0.0 });
    (w > 0.0 || h > 0.0).then_some([w, h])
}

/// Turn the measurements into issues.
pub fn analyze(res: &CaptureResult, tol: f32) -> Vec<Issue> {
    let mut out = vec![];
    for m in &res.elements {
        if m.text.trim().is_empty() {
            continue;
        }
        let base = |kind: IssueKind, severity: Severity, detail: String, over: [f32; 2]| Issue {
            id: issue_id(kind, m),
            kind,
            severity,
            screen: m.screen.clone(),
            locale: m.locale.clone(),
            resolution: m.resolution.clone(),
            element: m.element.clone(),
            text: m.text.clone(),
            source_text: m.source_text.clone(),
            detail,
            over_px: over,
            missing: vec![],
            rect: m.rect,
        };
        if m.elided {
            out.push(base(IssueKind::Truncated, Severity::Warning, format!("shown with an ellipsis — the text needs {:.0}×{:.0} px, the element has {:.0}×{:.0}", m.preferred[0], m.preferred[1], m.content[0], m.content[1]), [0.0; 2]));
        } else if let Some(o) = overflow_px(m, tol) {
            let dir = match (o[0] > 0.0, o[1] > 0.0) {
                (true, true) => format!("{:.0} px too wide and {:.0} px too tall", o[0], o[1]),
                (true, false) => format!("{:.0} px too wide", o[0]),
                _ => format!("{:.0} px too tall", o[1]),
            };
            out.push(base(IssueKind::Overflow, Severity::Error, format!("{dir} (needs {:.0}×{:.0}, has {:.0}×{:.0})", m.preferred[0], m.preferred[1], m.content[0], m.content[1]), o));
        }
        if !m.missing.is_empty() {
            let mut i = base(
                IssueKind::MissingGlyphs,
                Severity::Error,
                format!("{} has no glyph for {}", if m.font.is_empty() { "the font" } else { &m.font }, m.missing.iter().take(12).map(|c| format!("'{c}'")).collect::<Vec<_>>().join(" ")),
                [0.0; 2],
            );
            i.missing = m.missing.clone();
            out.push(i);
        }
        if rtl_locale(&m.locale) && has_rtl_chars(&m.text) && m.rtl_support != Some(true) {
            out.push(base(
                IssueKind::Rtl,
                Severity::Warning,
                "right-to-left text in a component that does not shape it — letters may be unjoined / reversed; use an RTL-capable text setup and check the layout is mirrored".into(),
                [0.0; 2],
            ));
        }
        if let Some(p) = m.parent {
            if let Some(c) = clipped_px(m.rect, p, tol) {
                out.push(base(IssueKind::Clipped, Severity::Warning, format!("sticks out of its parent by {:.0}×{:.0} px", c[0], c[1]), c));
            }
        }
    }
    out.sort_by(|a, b| (a.severity, &a.screen, &a.locale, a.kind, &a.element).cmp(&(b.severity, &b.screen, &b.locale, b.kind, &b.element)));
    out.dedup_by(|a, b| a.id == b.id);
    out
}

// ------------------------------------------------------------------ runs + aggregation

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Unity,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QaRun {
    pub id: String,
    pub started_ms: i64,
    pub finished_ms: i64,
    pub mode: Mode,
    pub source_locale: String,
    pub locales: Vec<String>,
    pub resolutions: Vec<String>,
    pub screens: Vec<Screen>,
    pub shots: Vec<Shot>,
    pub issues: Vec<Issue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub canvas_text_layouts: Vec<CanvasTextLayout>,
    /// Locale → source strings without a translation (shown as source text on screen).
    #[serde(default)]
    pub untranslated: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasTextLayout {
    pub screen: String,
    pub locale: String,
    pub resolution: String,
    pub element: String,
    pub rect: [f32; 4],
    pub font: String,
    pub rendered_lines: u32,
}

fn captured_canvas_layouts(capture: &CaptureResult, screens: &[Screen]) -> Vec<CanvasTextLayout> {
    let scenes: BTreeSet<_> = screens.iter().filter(|screen| screen.kind == ScreenKind::Scene)
        .map(|screen| screen.path.as_str()).collect();
    let frames: BTreeSet<_> = capture.shots.iter()
        .map(|shot| (shot.screen.as_str(), shot.locale.as_str(), shot.resolution.as_str())).collect();
    capture.elements.iter().filter_map(|element| {
        let lines = element.rendered_lines.filter(|lines| *lines > 0)?;
        let frame = (element.screen.as_str(), element.locale.as_str(), element.resolution.as_str());
        if !scenes.contains(frame.0) || !frames.contains(&frame) {
            return None;
        }
        Some(CanvasTextLayout {
            screen: element.screen.clone(),
            locale: element.locale.clone(),
            resolution: element.resolution.clone(),
            element: element.element.clone(),
            rect: element.rect,
            font: element.font.clone(),
            rendered_lines: lines,
        })
    }).collect()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CellCounts {
    pub errors: usize,
    pub warnings: usize,
    pub by_kind: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub errors: usize,
    pub warnings: usize,
    pub by_kind: BTreeMap<String, usize>,
    /// `screen` → `locale` → counts.
    pub cells: BTreeMap<String, BTreeMap<String, CellCounts>>,
    /// Locales ordered by errors (worst first).
    pub worst_locales: Vec<(String, usize)>,
}

pub fn summarize(run: &QaRun) -> Summary {
    let mut s = Summary::default();
    for sc in &run.screens {
        let row = s.cells.entry(sc.path.clone()).or_default();
        for l in &run.locales {
            row.entry(l.clone()).or_default();
        }
    }
    let mut per_locale: BTreeMap<String, usize> = BTreeMap::new();
    for i in &run.issues {
        let k = i.kind.label().to_owned();
        *s.by_kind.entry(k.clone()).or_default() += 1;
        let c = s.cells.entry(i.screen.clone()).or_default().entry(i.locale.clone()).or_default();
        *c.by_kind.entry(k).or_default() += 1;
        match i.severity {
            Severity::Error => {
                s.errors += 1;
                c.errors += 1;
                *per_locale.entry(i.locale.clone()).or_default() += 1;
            }
            Severity::Warning => {
                s.warnings += 1;
                c.warnings += 1;
            }
        }
    }
    let mut w: Vec<(String, usize)> = per_locale.into_iter().collect();
    w.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    s.worst_locales = w;
    s
}

pub fn new_run_id(now_ms: i64) -> String {
    let ts = jiff::Timestamp::from_millisecond(now_ms).map(|t| t.strftime("%Y%m%d-%H%M%S").to_string()).unwrap_or_else(|_| now_ms.to_string());
    format!("{ts}-{:03}", now_ms.rem_euclid(1000))
}

pub fn safe_run_id(id: &str) -> Result<&str> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("bad localization QA run id `{id}`");
    }
    Ok(id)
}

pub fn run_dir(root: &Path, id: &str) -> PathBuf {
    root.join(RUNS_DIR).join(id)
}

pub fn shots_rel(id: &str) -> String {
    format!("{RUNS_DIR}/{id}/shots")
}

pub fn save_run(root: &Path, run: &QaRun) -> Result<()> {
    let d = run_dir(root, safe_run_id(&run.id)?);
    std::fs::create_dir_all(&d)?;
    crate::unity::atomic_write(&d.join("run.json"), serde_json::to_string_pretty(run)?.as_bytes())
}

pub fn load_run(root: &Path, id: &str) -> Result<QaRun> {
    let p = run_dir(root, safe_run_id(id)?).join("run.json");
    serde_json::from_slice(&std::fs::read(&p).with_context(|| format!("no localization QA run `{id}`"))?).context("unreadable run.json")
}

/// Run ids, newest first.
pub fn list_runs(root: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(root.join(RUNS_DIR))
        .map(|rd| rd.flatten().filter(|e| e.path().join("run.json").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    ids.sort();
    ids.reverse();
    ids
}

pub fn latest_run(root: &Path) -> Option<QaRun> {
    list_runs(root).first().and_then(|id| load_run(root, id).ok())
}

pub fn shot_for<'a>(run: &'a QaRun, screen: &str, locale: &str, resolution: Option<&str>) -> Option<&'a Shot> {
    run.shots.iter().find(|s| {
        s.screen == screen
            && s.locale == locale
            && resolution.is_none_or(|r| s.resolution == r)
            // Older runs could point different cells at the same overwritten file.
            && !run.shots.iter().any(|other| {
                other.png.eq_ignore_ascii_case(&s.png)
                    && (other.screen != s.screen || other.locale != s.locale || other.resolution != s.resolution)
            })
    })
}

pub fn report_markdown(run: &QaRun) -> String {
    let s = summarize(run);
    let mut md = format!(
        "# Localization visual QA\n\nRun `{}` · {} · {} screen(s) × {} locale(s) × {} · **{} error(s), {} warning(s)**\n\n",
        run.id,
        match run.mode {
            Mode::Unity => "captured in Unity (real font metrics)",
            Mode::Offline => "offline estimate (studio layout + font files)",
        },
        run.screens.len(),
        run.locales.len(),
        run.resolutions.join(", "),
        s.errors,
        s.warnings
    );
    if !run.untranslated.is_empty() {
        md.push_str("Untranslated strings (shown in the source language): ");
        md.push_str(&run.untranslated.iter().map(|(l, n)| format!("{l} {n}")).collect::<Vec<_>>().join(", "));
        md.push_str("\n\n");
    }
    md.push_str("## Screens × locales (errors / warnings)\n\n| screen |");
    for l in &run.locales {
        md.push_str(&format!(" {l} |"));
    }
    md.push_str("\n|---|");
    for _ in &run.locales {
        md.push_str("---|");
    }
    md.push('\n');
    for sc in &run.screens {
        md.push_str(&format!("| {} |", sc.title));
        for l in &run.locales {
            let c = s.cells.get(&sc.path).and_then(|r| r.get(l)).cloned().unwrap_or_default();
            md.push_str(&if c.errors + c.warnings == 0 { " ✓ |".to_string() } else { format!(" {} / {} |", c.errors, c.warnings) });
        }
        md.push('\n');
    }
    if !run.issues.is_empty() {
        md.push_str("\n## Issues\n\n");
        for i in run.issues.iter().take(300) {
            md.push_str(&format!(
                "- **{}** `{}` {} · {} · {} — {} — “{}”\n",
                match i.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                },
                i.locale,
                i.kind.label(),
                Path::new(&i.screen).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                i.element,
                i.detail,
                i.text.chars().take(80).collect::<String>()
            ));
        }
        if run.issues.len() > 300 {
            md.push_str(&format!("- … {} more in {REPORT_JSON}\n", run.issues.len() - 300));
        }
    }
    if !run.warnings.is_empty() {
        md.push_str("\n## Notes\n\n");
        for w in &run.warnings {
            md.push_str(&format!("- {w}\n"));
        }
    }
    md
}

pub fn write_reports(root: &Path, run: &QaRun) -> Result<()> {
    let md = root.join(REPORT_MD);
    std::fs::create_dir_all(md.parent().unwrap())?;
    crate::unity::atomic_write(&md, report_markdown(run).as_bytes())?;
    let summary = summarize(run);
    crate::unity::atomic_write(&root.join(REPORT_JSON), serde_json::to_string_pretty(&json!({ "run": run, "summary": summary }))?.as_bytes())
}

// ------------------------------------------------------------------ capture

/// What one capture should render.
#[derive(Debug, Clone, Default)]
pub struct RunRequest {
    pub locales: Option<Vec<String>>,
    /// Only screens whose path or title contains one of these.
    pub screens: Option<Vec<String>>,
    /// Add `en-XA` even when the project does not keep it.
    pub pseudo: bool,
    /// Skip Unity even when the Editor is online.
    pub offline: bool,
    /// Keep Docs/QA untouched (agents whose role may not write there).
    pub skip_reports: bool,
}

/// `l10n_capture` arguments: screens, per-locale substitutions, resolutions, output folder.
pub fn capture_args(screens: &[Screen], locales: &[(String, BTreeMap<String, String>)], resolutions: &[(u32, u32)], out_rel: &str, rtl: &BTreeSet<String>) -> Value {
    json!({
        "screens": screens.iter().map(|s| json!({"path": s.path, "kind": s.kind})).collect::<Vec<_>>(),
        "locales": locales.iter().map(|(code, texts)| json!({"code": code, "texts": texts, "rtl": rtl.contains(code)})).collect::<Vec<_>>(),
        "resolutions": resolutions.iter().map(|(w, h)| json!([w, h])).collect::<Vec<_>>(),
        "out": out_rel,
    })
}

fn filter_screens(mut screens: Vec<Screen>, only: Option<&Vec<String>>) -> Vec<Screen> {
    if let Some(f) = only.filter(|f| !f.is_empty()) {
        let f: Vec<String> = f.iter().map(|s| s.to_ascii_lowercase()).collect();
        screens.retain(|s| f.iter().any(|x| s.path.to_ascii_lowercase().contains(x) || s.title.to_ascii_lowercase().contains(x)));
    }
    screens
}

/// Fonts for the offline glyph check: settings list, else every `.ttf/.otf` under `Assets/`.
pub fn offline_fonts(root: &Path, st: &QaSettings) -> Vec<(String, studio_media::font_charset::Charset)> {
    let mut paths: Vec<String> = st.fonts.clone();
    if paths.is_empty() {
        let mut found = vec![];
        walk_fonts(&root.join("Assets"), root, &mut found, 0);
        found.sort();
        paths = found;
    }
    paths.into_iter().take(16).filter_map(|p| studio_media::font_charset::load(&root.join(&p)).ok().map(|c| (p, c))).collect()
}

fn walk_fonts(dir: &Path, root: &Path, out: &mut Vec<String>, depth: usize) {
    if depth > 10 || out.len() > 64 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        if n.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk_fonts(&p, root, out, depth + 1);
        } else if n.ends_with(".ttf") || n.ends_with(".otf") {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn xml_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Replace `text="<source>"` / `label="<source>"` attribute values by their translation.
/// Returns the new document and `(translated, source)` pairs that were substituted.
pub fn substitute_uxml(doc: &str, texts: &BTreeMap<String, String>) -> (String, Vec<(String, String)>) {
    let mut out = doc.to_owned();
    let mut done = vec![];
    for attr in ["text", "label", "tooltip"] {
        for (src, tr) in texts {
            if src == tr {
                continue;
            }
            let from = format!("{attr}=\"{}\"", xml_attr(src));
            if out.contains(&from) {
                out = out.replace(&from, &format!("{attr}=\"{}\"", xml_attr(tr)));
                done.push((tr.clone(), src.clone()));
            }
        }
    }
    (out, done)
}

/// Offline estimate: render every UXML screen per locale with the studio's layout engine.
pub fn offline_capture(root: &Path, run_id: &str, screens: &[Screen], locales: &[(String, BTreeMap<String, String>)], resolutions: &[(u32, u32)], fonts: &[(String, studio_media::font_charset::Charset)]) -> CaptureResult {
    let mut res = CaptureResult::default();
    let shots_dir = root.join(shots_rel(run_id));
    if fonts.is_empty() {
        res.warnings.push("offline: no .ttf/.otf font files found under Assets/ — glyph coverage not checked (run in Unity for font-asset coverage)".into());
    }
    let scenes = screens.iter().filter(|s| s.kind == ScreenKind::Scene).count();
    if scenes > 0 {
        res.warnings.push(format!("offline: {scenes} scene(s) skipped — uGUI / TextMeshPro screens are only measured in Unity"));
    }
    let opts_res: Vec<studio_media::uxml::Resolution> = resolutions.iter().map(|(w, h)| studio_media::uxml::Resolution::new(resolution_label(*w, *h), *w, *h)).collect();
    for (screen_index, sc) in screens.iter().enumerate().filter(|(_, s)| s.kind == ScreenKind::Uxml) {
        let path = root.join(&sc.path);
        let Ok(doc) = std::fs::read_to_string(&path) else {
            res.warnings.push(format!("{}: unreadable", sc.path));
            continue;
        };
        for (locale_index, (locale, texts)) in locales.iter().enumerate() {
            let (subst, pairs) = substitute_uxml(&doc, texts);
            // Keep the hidden copy beside the original for relative styles. Concurrent runs get
            // separate temp files and Unity ignores their dot-prefixed names.
            let parent = path.parent().unwrap_or(root);
            let staged = tempfile::Builder::new().prefix(".l10nqa-").suffix(".uxml").tempfile_in(parent);
            let tmp = match staged {
                Ok(tmp) => tmp,
                Err(e) => {
                    res.warnings.push(format!("{} ({locale}): {e}", sc.path));
                    continue;
                }
            };
            if let Err(e) = std::fs::write(tmp.path(), &subst) {
                res.warnings.push(format!("{} ({locale}): {e}", sc.path));
                continue;
            }
            let out_dir = shots_dir.join(format!("{screen_index}-{locale_index}"));
            let opts = studio_media::uxml::MatrixOptions { resolutions: opts_res.clone(), out_dir: Some(out_dir), ..Default::default() };
            let report = studio_media::uxml::render_matrix(tmp.path(), &opts);
            let report = match report {
                Ok(r) => r,
                Err(e) => {
                    res.warnings.push(format!("{} ({locale}): {e:#}", sc.path));
                    continue;
                }
            };
            for r in &report.per_resolution {
                if let Some(png) = &r.png_path {
                    if let Ok(rel) = png.strip_prefix(root) {
                        res.shots.push(Shot { screen: sc.path.clone(), locale: locale.clone(), resolution: r.name.clone(), png: rel.to_string_lossy().replace('\\', "/") });
                    }
                }
                for o in &r.text_overflow {
                    res.elements.push(ElementMetric {
                        screen: sc.path.clone(),
                        locale: locale.clone(),
                        resolution: r.name.clone(),
                        element: o.element.clone(),
                        text: o.text.clone(),
                        source_text: pairs.iter().find(|(t, _)| *t == o.text).map(|(_, s)| s.clone()),
                        rect: [0.0, 0.0, o.available_px[0], o.available_px[1]],
                        content: o.available_px,
                        preferred: o.needed_px,
                        ..Default::default()
                    });
                }
            }
            // glyphs: every substituted string against the primary font (offline cannot know
            // which font each element resolves to)
            if let Some((font, cs)) = fonts.first() {
                for (tr, src) in &pairs {
                    let miss = cs.missing(tr);
                    if !miss.is_empty() {
                        res.elements.push(ElementMetric {
                            screen: sc.path.clone(),
                            locale: locale.clone(),
                            resolution: opts_res.first().map(|r| r.name.clone()).unwrap_or_default(),
                            element: "(text)".into(),
                            text: tr.clone(),
                            source_text: Some(src.clone()),
                            font: font.clone(),
                            missing: miss.iter().map(|c| c.to_string()).collect(),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }
    res
}

/// Untranslated source strings per locale (substitution maps that lack an entry).
pub fn untranslated(tables: &Tables, source: &str, locales: &[String]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for l in locales.iter().filter(|l| *l != source && *l != PSEUDO_LOCALE) {
        let n: usize = tables.collections.iter().flat_map(|c| &c.entries).filter(|e| e.value(source).is_some() && e.value(l).is_none()).count();
        if n > 0 {
            out.insert(l.clone(), n);
        }
    }
    out
}

/// Full run against one project folder (the developer's project or an agent worktree):
/// string tables via the bridge (CSV fallback), capture in Unity when the Editor is online
/// (else the offline estimate), analysis, run folder + reports.
pub async fn run(root: &Path, bridge: &UnityBridge, opts: &CallOptions, req: &RunRequest) -> Result<QaRun> {
    let st = QaSettings::load(root);
    st.validate()?;
    let l10n_st = l10n::L10nSettings::load(root);
    let started = crate::db::now_ms();
    let id = new_run_id(started);
    let mut warnings = vec![];
    let screens = filter_screens(discover_screens(root, &st), req.screens.as_ref());
    if screens.is_empty() {
        bail!("no UI screens to check — add UXML under {} or screens to [l10n_qa] in .gamedev-agent/project.toml", st.uxml_dirs.join(", "));
    }
    let locales = req.locales.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| st.effective_locales(&l10n_st, req.pseudo));
    let resolutions = st.resolution_list();
    if screens.len() * locales.len().max(1) * resolutions.len() > MAX_RENDERS {
        bail!("{} screens × {} locales × {} resolutions is more than {MAX_RENDERS} renders — narrow the run (screens / locales filter)", screens.len(), locales.len(), resolutions.len());
    }
    let online = bridge.is_online();
    let tables = match bridge.call("localization_tables", json!({ "action": "export" }), &CallOptions { allow_batch: opts.allow_batch, ..opts.clone() }).await.and_then(|r| r.into_result()) {
        Ok(v) => {
            let t: Tables = serde_json::from_value(v).unwrap_or_default();
            if t.available {
                t
            } else {
                warnings.push("com.unity.localization is not installed — using the translator CSVs in Docs/Localization".into());
                tables_from_csv(root)
            }
        }
        Err(e) => {
            warnings.push(format!("string tables from Docs/Localization CSVs (Unity export unavailable: {e:#})"));
            tables_from_csv(root)
        }
    };
    let maps: Vec<(String, BTreeMap<String, String>)> = locales.iter().map(|l| (l.clone(), locale_texts(&tables, &l10n_st.source, l))).collect();
    let rtl: BTreeSet<String> = locales.iter().filter(|l| rtl_locale(l)).cloned().collect();
    let tol = st.tolerance_px;
    let (mode, capture) = if online && !req.offline {
        let args = capture_args(&screens, &maps, &resolutions, &shots_rel(&id), &rtl);
        let long = CallOptions { timeout: opts.timeout.max(std::time::Duration::from_secs(900)), allow_batch: false, ..opts.clone() };
        let v = bridge.call("l10n_capture", args, &long).await?.into_result().context("l10n_capture failed in the Editor")?;
        let cap: CaptureResult = serde_json::from_value(v).context("unexpected l10n_capture result")?;
        (Mode::Unity, cap)
    } else {
        if !req.offline {
            warnings.push("Unity Editor offline — offline estimate (open the project in Unity for real font metrics and uGUI/TMP scenes)".into());
        }
        let fonts = offline_fonts(root, &st);
        let (root2, id2, screens2, maps2, res2) = (root.to_path_buf(), id.clone(), screens.clone(), maps.clone(), resolutions.clone());
        let cap = tokio::task::spawn_blocking(move || offline_capture(&root2, &id2, &screens2, &maps2, &res2, &fonts)).await?;
        (Mode::Offline, cap)
    };
    warnings.extend(capture.warnings.iter().cloned());
    let issues = analyze(&capture, tol);
    let run = QaRun {
        untranslated: untranslated(&tables, &l10n_st.source, &locales),
        id,
        started_ms: started,
        finished_ms: crate::db::now_ms(),
        mode,
        source_locale: l10n_st.source.clone(),
        locales,
        resolutions: resolutions.iter().map(|(w, h)| resolution_label(*w, *h)).collect(),
        canvas_text_layouts: if mode == Mode::Unity { captured_canvas_layouts(&capture, &screens) } else { Vec::new() },
        screens,
        shots: capture.shots,
        issues,
        warnings,
    };
    save_run(root, &run)?;
    if !req.skip_reports {
        write_reports(root, &run)?;
    }
    Ok(run)
}

// ------------------------------------------------------------------ actions

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QaAction {
    /// Ask the translator agent for a shorter text; it lands in the translation review queue.
    Shorten,
    /// A Unity Systems quick task that gives the element room (wrap, auto-size, min-width).
    Widen,
    /// A quick task that adds a fallback font asset covering the missing characters / RTL.
    FontFallback,
}

impl QaAction {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "shorten" => Some(Self::Shorten),
            "widen" => Some(Self::Widen),
            "font-fallback" | "font_fallback" | "font" => Some(Self::FontFallback),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            QaAction::Shorten => "Shorten translation",
            QaAction::Widen => "Widen element",
            QaAction::FontFallback => "Add font fallback",
        }
    }
}

/// A translation the agent should shorten.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortenTarget {
    pub collection: String,
    pub key: String,
    pub locale: String,
    pub source: String,
    pub current: String,
    pub max_chars: usize,
    pub why: String,
}

/// Characters that fit: the current length scaled by available/needed width (or height for
/// wrapping text), minus 5 % headroom.
pub fn max_chars_for(issue: &Issue, current_len: usize) -> usize {
    let [ow, oh] = issue.over_px;
    let w = issue.rect[2].max(1.0);
    let h = issue.rect[3].max(1.0);
    let ratio = if ow > 0.0 { w / (w + ow) } else if oh > 0.0 { h / (h + oh) } else { 0.85 };
    ((current_len as f32 * ratio * 0.95).floor() as usize).clamp(1, current_len.max(1))
}

/// Map overflow / truncation issues back to string-table entries (by the translated text).
pub fn shorten_targets(issues: &[&Issue], tables: &Tables) -> Vec<ShortenTarget> {
    let mut out: Vec<ShortenTarget> = vec![];
    for i in issues.iter().filter(|i| matches!(i.kind, IssueKind::Overflow | IssueKind::Truncated | IssueKind::Clipped)) {
        if i.locale == PSEUDO_LOCALE {
            continue; // pseudo text is generated, not translated
        }
        for c in &tables.collections {
            for e in &c.entries {
                if e.value(&i.locale) != Some(i.text.as_str()) {
                    continue;
                }
                let len = i.text.chars().count();
                let t = ShortenTarget {
                    collection: c.name.clone(),
                    key: e.key.clone(),
                    locale: i.locale.clone(),
                    source: i.source_text.clone().or_else(|| e.values.values().next().cloned()).unwrap_or_default(),
                    current: i.text.clone(),
                    max_chars: max_chars_for(i, len),
                    why: format!("{} on {} ({}, {})", i.kind.label(), i.element, Path::new(&i.screen).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), i.resolution),
                };
                match out.iter_mut().find(|o| o.collection == t.collection && o.key == t.key && o.locale == t.locale) {
                    Some(o) => o.max_chars = o.max_chars.min(t.max_chars),
                    None => out.push(t),
                }
            }
        }
    }
    out
}

pub fn shorten_schema() -> Value {
    json!({"type":"object","additionalProperties":false,"properties":{"items":{"type":"array","items":{"type":"object","additionalProperties":false,
        "properties":{"key":{"type":"string"},"locale":{"type":"string"},"text":{"type":"string"}},"required":["key","locale","text"]}}},"required":["items"]})
}

pub fn shorten_prompt(targets: &[ShortenTarget], glossary: &str) -> String {
    let mut p = String::from(
        "You are the game's localizer. These translations do not fit their UI element. Rewrite each one so it stays at or under `maxChars` characters, keeps the meaning, tone and every {placeholder} / <tag>, and follows the glossary. Prefer common short forms players know; never drop information the player needs. Return items with the same key and locale.\n\n",
    );
    if !glossary.trim().is_empty() {
        p.push_str("Glossary:\n");
        p.push_str(&glossary.chars().take(4000).collect::<String>());
        p.push_str("\n\n");
    }
    p.push_str("Translations:\n");
    p.push_str(&serde_json::to_string_pretty(&targets.iter().map(|t| json!({"key": t.key, "locale": t.locale, "source": t.source, "current": t.current, "maxChars": t.max_chars, "problem": t.why})).collect::<Vec<_>>()).unwrap_or_default());
    p
}

/// Agent answers → review-queue proposals (over-long answers keep a flag instead of being
/// silently accepted).
pub fn shortened_proposals(out: &Value, targets: &[ShortenTarget]) -> Vec<Proposal> {
    let mut props = vec![];
    for it in out["items"].as_array().into_iter().flatten() {
        let (Some(key), Some(locale), Some(text)) = (it["key"].as_str(), it["locale"].as_str(), it["text"].as_str()) else { continue };
        let Some(t) = targets.iter().find(|t| t.key == key && t.locale == locale) else { continue };
        let text = text.trim();
        if text.is_empty() || text == t.current {
            continue;
        }
        let n = text.chars().count();
        let mut p = Proposal { collection: t.collection.clone(), key: key.into(), locale: locale.into(), source: t.source.clone(), text: text.into(), origin: "visual-qa".into(), flags: vec![] };
        p.flags.push(format!("visual QA: {} — shortened {} → {n} chars (fits ≤ {})", t.why, t.current.chars().count(), t.max_chars));
        if n > t.max_chars {
            p.flags.push(format!("still {} chars over the estimate — check it on screen", n - t.max_chars));
        }
        l10n::check(&mut p, 1000);
        props.push(p);
    }
    props
}

fn issue_lines(issues: &[&Issue]) -> String {
    issues
        .iter()
        .take(40)
        .map(|i| format!("- {} · locale `{}` · {} · element `{}` · {} · text: “{}”", i.screen, i.locale, i.resolution, i.element, i.detail, i.text.chars().take(120).collect::<String>()))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn widen_prompt(issues: &[&Issue]) -> String {
    format!(
        "Localization visual QA found UI elements that are too small for translated text. Give these elements room without breaking the layout in any language: prefer `white-space: normal` (wrapping) with enough height, flexible widths (`flex-grow`, `min-width`, percentages) over fixed px, or auto-sizing text (TextMeshPro auto-size with a sensible min size). Keep the source-language look unchanged. Edit only the UXML/USS (or prefab/scene through the bridge tools) of these screens, then re-check with `l10n_visual_qa {{action:\"run\"}}`.\n\n{}",
        issue_lines(issues)
    )
}

pub fn font_fallback_prompt(issues: &[&Issue]) -> String {
    let mut chars: BTreeSet<String> = BTreeSet::new();
    let mut locales: BTreeSet<&str> = BTreeSet::new();
    for i in issues {
        chars.extend(i.missing.iter().cloned());
        locales.insert(&i.locale);
    }
    format!(
        "Localization visual QA found text the UI fonts cannot draw (locales: {}; characters: {}). Add a fallback font that covers these scripts (a dynamic Font Asset / TMP Font Asset from a font with the right coverage — e.g. a Noto family font with a license that allows shipping) to the font assets these screens use (UI Toolkit: the Font Asset's Fallback list or the Panel Text Settings; TextMeshPro: TMP Settings fallback list), and for right-to-left locales make sure the text component shapes RTL text and the layout mirrors. Record the font's license in Docs/CREDITS.md. Then re-check with `l10n_visual_qa {{action:\"run\"}}`.\n\n{}",
        locales.into_iter().collect::<Vec<_>>().join(", "),
        chars.iter().take(80).map(|c| format!("'{c}'")).collect::<Vec<_>>().join(" "),
        issue_lines(issues)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(locale: &str, text: &str, content: [f32; 2], preferred: [f32; 2]) -> ElementMetric {
        ElementMetric {
            screen: "Assets/_Project/UI/Menu.uxml".into(),
            locale: locale.into(),
            resolution: "1920x1080".into(),
            element: "Button#play".into(),
            text: text.into(),
            rect: [100.0, 100.0, content[0], content[1]],
            content,
            preferred,
            ..Default::default()
        }
    }

    #[test]
    fn overflow_math_respects_wrapping_and_tolerance() {
        let fits = m("fr", "Jouer", [120.0, 40.0], [119.5, 40.4]);
        assert_eq!(overflow_px(&fits, 1.0), None, "sub-pixel differences are rounding");
        let wide = m("de", "Jetzt spielen und gewinnen", [120.0, 40.0], [260.0, 40.0]);
        assert_eq!(overflow_px(&wide, 1.0), Some([140.0, 0.0]));
        let mut wrap = m("de", "Jetzt spielen und gewinnen", [120.0, 40.0], [120.0, 96.0]);
        wrap.wrap = true;
        assert_eq!(overflow_px(&wrap, 1.0), Some([0.0, 56.0]), "wrapping text may use the width, only height counts");
        wrap.preferred = [500.0, 40.0];
        assert_eq!(overflow_px(&wrap, 1.0), None);
        assert_eq!(clipped_px([10.0, 10.0, 50.0, 20.0], [0.0, 0.0, 100.0, 100.0], 1.0), None);
        assert_eq!(clipped_px([80.0, -5.0, 50.0, 20.0], [0.0, 0.0, 100.0, 100.0], 1.0), Some([30.0, 5.0]));
    }

    #[test]
    fn analysis_finds_each_kind_once_and_sorts_errors_first() {
        let font = studio_media::font_charset::synthetic_font(&[(0x20, 0x7E), (0xC0, 0xFF)], &[]);
        let cs = studio_media::font_charset::parse(&font).unwrap();
        let mut glyphs = m("ru", "Играть", [120.0, 40.0], [80.0, 30.0]);
        glyphs.missing = cs.missing(&glyphs.text).iter().map(|c| c.to_string()).collect();
        glyphs.font = "Latin.ttf".into();
        assert_eq!(glyphs.missing.len(), 6, "И г р а т ь: {:?}", glyphs.missing);
        let mut elided = m("de", "Einstellungen…", [90.0, 30.0], [160.0, 30.0]);
        elided.elided = true;
        let rtl = m("ar", "ابدأ اللعب", [200.0, 40.0], [90.0, 30.0]);
        let mut rtl_ok = m("he", "שחק", [200.0, 40.0], [60.0, 30.0]);
        rtl_ok.rtl_support = Some(true);
        let mut clipped = m("fr", "Paramètres", [100.0, 30.0], [90.0, 28.0]);
        clipped.parent = Some([0.0, 0.0, 150.0, 120.0]);
        clipped.rect = [120.0, 100.0, 100.0, 30.0];
        let res = CaptureResult {
            elements: vec![m("fr", "Jouer", [120.0, 40.0], [60.0, 30.0]), m("de", "Abenteuer beginnen", [120.0, 40.0], [210.0, 40.0]), glyphs, elided, rtl, rtl_ok, clipped, m("de", "  ", [1.0, 1.0], [99.0, 99.0])],
            ..Default::default()
        };
        let issues = analyze(&res, 1.0);
        let kinds: Vec<(IssueKind, &str)> = issues.iter().map(|i| (i.kind, i.locale.as_str())).collect();
        assert_eq!(kinds.len(), 5, "{kinds:?}");
        assert!(kinds.contains(&(IssueKind::Overflow, "de")) && kinds.contains(&(IssueKind::MissingGlyphs, "ru")));
        assert!(kinds.contains(&(IssueKind::Truncated, "de")) && kinds.contains(&(IssueKind::Rtl, "ar")) && kinds.contains(&(IssueKind::Clipped, "fr")));
        assert!(!kinds.contains(&(IssueKind::Rtl, "he")), "an RTL-capable component is fine");
        assert!(issues[0].severity == Severity::Error && issues.last().unwrap().severity == Severity::Warning);
        let o = issues.iter().find(|i| i.kind == IssueKind::Overflow).unwrap();
        assert!(o.detail.starts_with("90 px too wide"), "{}", o.detail);
        // stable ids: the same measurement gives the same id
        assert_eq!(analyze(&res, 1.0).iter().map(|i| i.id.clone()).collect::<Vec<_>>(), issues.iter().map(|i| i.id.clone()).collect::<Vec<_>>());
    }

    fn run_with(issues: Vec<Issue>) -> QaRun {
        QaRun {
            id: "20261211-120000-000".into(),
            started_ms: 0,
            finished_ms: 1,
            mode: Mode::Unity,
            source_locale: "en".into(),
            locales: vec!["en".into(), "de".into(), "ja".into()],
            resolutions: vec!["1920x1080".into()],
            screens: vec![
                Screen { path: "Assets/_Project/UI/Menu.uxml".into(), kind: ScreenKind::Uxml, title: "Main menu".into() },
                Screen { path: "Assets/_Project/UI/Hud.uxml".into(), kind: ScreenKind::Uxml, title: "HUD".into() },
            ],
            shots: vec![],
            canvas_text_layouts: vec![],
            issues,
            untranslated: BTreeMap::from([("ja".to_string(), 3)]),
            warnings: vec!["note".into()],
        }
    }

    #[test]
    fn canvas_layouts_require_the_exact_saved_frame_and_support_old_reports() {
        let element = ElementMetric {
            screen: "Assets/Hud.unity".into(), locale: "en".into(), resolution: "1920x1080".into(),
            element: "Text#Canvas/Subtitle".into(), font: "Test font".into(),
            rect: [1.0, 2.0, 300.0, 40.0], rendered_lines: Some(2), ..Default::default()
        };
        let screens = vec![Screen { path: element.screen.clone(), kind: ScreenKind::Scene, title: "HUD".into() }];
        let mut capture = CaptureResult {
            shots: vec![Shot { screen: element.screen.clone(), locale: "en".into(), resolution: "1920x1080".into(), png: "capture.png".into() }],
            elements: vec![
                element.clone(),
                ElementMetric { locale: "fr".into(), ..element.clone() },
                ElementMetric { resolution: "900x600".into(), ..element.clone() },
                ElementMetric { rendered_lines: None, ..element },
            ],
            ..Default::default()
        };
        let mut run = run_with(Vec::new());
        let old = serde_json::to_value(&run).unwrap();
        assert!(old.get("canvasTextLayouts").is_none());
        assert!(serde_json::from_value::<QaRun>(old).unwrap().canvas_text_layouts.is_empty());
        run.canvas_text_layouts = captured_canvas_layouts(&capture, &screens);
        assert_eq!(run.canvas_text_layouts.len(), 1);
        assert_eq!(run.canvas_text_layouts[0].rendered_lines, 2);
        assert_eq!(run.canvas_text_layouts[0].font, "Test font");
        assert_eq!(serde_json::from_value::<QaRun>(serde_json::to_value(&run).unwrap()).unwrap(), run);
        capture.shots.clear();
        assert!(captured_canvas_layouts(&capture, &screens).is_empty());
    }

    #[test]
    fn aggregation_and_report() {
        let res = CaptureResult {
            elements: vec![
                m("de", "Abenteuer beginnen", [120.0, 40.0], [210.0, 40.0]),
                ElementMetric { element: "Label#title".into(), ..m("de", "Hauptmenü des Spiels", [100.0, 30.0], [220.0, 30.0]) },
                ElementMetric { missing: vec!["日".into()], font: "Latin".into(), ..m("ja", "日", [100.0, 30.0], [20.0, 20.0]) },
                ElementMetric { screen: "Assets/_Project/UI/Hud.uxml".into(), elided: true, ..m("ja", "体力", [10.0, 10.0], [40.0, 12.0]) },
            ],
            ..Default::default()
        };
        let run = run_with(analyze(&res, 1.0));
        let s = summarize(&run);
        assert_eq!((s.errors, s.warnings), (3, 1));
        assert_eq!(s.cells["Assets/_Project/UI/Menu.uxml"]["de"].errors, 2);
        assert_eq!(s.cells["Assets/_Project/UI/Menu.uxml"]["en"], CellCounts::default(), "clean cells are present");
        assert_eq!(s.cells["Assets/_Project/UI/Hud.uxml"]["ja"].warnings, 1);
        assert_eq!(s.worst_locales, vec![("de".to_string(), 2), ("ja".to_string(), 1)]);
        assert_eq!(s.by_kind["text overflows"], 2);
        let md = report_markdown(&run);
        assert!(md.contains("| Main menu | ✓ | 2 / 0 | 1 / 0 |"), "{md}");
        assert!(md.contains("| HUD | ✓ | ✓ | 0 / 1 |"), "{md}");
        assert!(md.contains("Untranslated strings (shown in the source language): ja 3"));
        assert!(md.contains("**error** `de` text overflows · Menu.uxml · Button#play"));
        assert!(md.contains("## Notes\n\n- note"));
        // round trip through the run folder
        let d = tempfile::tempdir().unwrap();
        save_run(d.path(), &run).unwrap();
        write_reports(d.path(), &run).unwrap();
        assert_eq!(latest_run(d.path()).unwrap(), run);
        assert!(d.path().join(REPORT_MD).is_file() && d.path().join(REPORT_JSON).is_file());
        assert!(load_run(d.path(), "../x").is_err());
    }

    #[test]
    fn translations_pseudo_and_substitution() {
        let tables = Tables {
            available: true,
            locales: vec!["en".into(), "fr".into()],
            collections: vec![l10n::Collection {
                name: "UI".into(),
                locales: vec!["en".into(), "fr".into()],
                entries: vec![
                    l10n::Entry { key: "play".into(), values: BTreeMap::from([("en".into(), "Play".into()), ("fr".into(), "Jouer".into())]), ..Default::default() },
                    l10n::Entry { key: "quit".into(), values: BTreeMap::from([("en".into(), "Quit".into())]), ..Default::default() },
                ],
            }],
        };
        let fr = locale_texts(&tables, "en", "fr");
        assert_eq!(fr, BTreeMap::from([("Play".to_string(), "Jouer".to_string())]));
        let xa = locale_texts(&tables, "en", PSEUDO_LOCALE);
        assert_eq!(xa.len(), 2);
        assert!(xa["Play"].chars().count() > 4 && xa["Play"] != "Play");
        assert_eq!(untranslated(&tables, "en", &["en".into(), "fr".into(), PSEUDO_LOCALE.into()]), BTreeMap::from([("fr".to_string(), 1)]));
        let doc = r#"<ui:Button text="Play" /><ui:Label text="Play &amp; win" /><ui:Toggle label="Quit" />"#;
        let (out, pairs) = substitute_uxml(doc, &fr);
        assert_eq!(out, r#"<ui:Button text="Jouer" /><ui:Label text="Play &amp; win" /><ui:Toggle label="Quit" />"#);
        assert_eq!(pairs, vec![("Jouer".to_string(), "Play".to_string())]);
        assert!(rtl_locale("ar") && rtl_locale("he-IL") && rtl_locale("fa_IR") && !rtl_locale("de") && !rtl_locale("arn"));
        assert!(has_rtl_chars("abc שלום") && has_rtl_chars("مرحبا") && !has_rtl_chars("Привет"));
    }

    #[test]
    fn shorten_targets_and_proposals() {
        let tables = Tables {
            available: true,
            locales: vec!["en".into(), "de".into()],
            collections: vec![l10n::Collection {
                name: "UI".into(),
                entries: vec![l10n::Entry { key: "play".into(), values: BTreeMap::from([("en".into(), "Play".into()), ("de".into(), "Jetzt spielen".into())]), ..Default::default() }],
                ..Default::default()
            }],
        };
        let mut e = m("de", "Jetzt spielen", [100.0, 40.0], [160.0, 40.0]);
        e.source_text = Some("Play".into());
        let issues = analyze(&CaptureResult { elements: vec![e], ..Default::default() }, 1.0);
        let refs: Vec<&Issue> = issues.iter().collect();
        let t = shorten_targets(&refs, &tables);
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].key.as_str(), t[0].source.as_str(), t[0].max_chars), ("play", "Play", 7), "13 chars × 100/160 × 0.95");
        let p = shorten_prompt(&t, "Play = Spielen");
        assert!(p.contains("\"maxChars\": 7") && p.contains("Glossary:\nPlay = Spielen"));
        let props = shortened_proposals(&json!({"items": [{"key": "play", "locale": "de", "text": "Spielen"}, {"key": "nope", "locale": "de", "text": "x"}, {"key": "play", "locale": "de", "text": "Jetzt spielen"}]}), &t);
        assert_eq!(props.len(), 1, "unknown keys and unchanged text are dropped");
        assert_eq!((props[0].text.as_str(), props[0].origin.as_str()), ("Spielen", "visual-qa"));
        assert!(props[0].flags[0].contains("shortened 13 → 7 chars"), "{:?}", props[0].flags);
        let long = shortened_proposals(&json!({"items": [{"key": "play", "locale": "de", "text": "Jetzt spiel"}]}), &t);
        assert!(long[0].flags.iter().any(|f| f.contains("still 4 chars over")));
        assert!(widen_prompt(&refs).contains("Button#play"));
        assert!(font_fallback_prompt(&refs).contains("locales: de"));
        assert_eq!(QaAction::parse("font-fallback"), Some(QaAction::FontFallback));
        assert_eq!(IssueKind::MissingGlyphs.actions(), &[QaAction::FontFallback]);
    }

    #[test]
    fn settings_screens_and_offline_capture() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ui = root.join("Assets/_Project/UI");
        std::fs::create_dir_all(ui.join("Sub")).unwrap();
        std::fs::write(ui.join("Menu.uxml"), "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">\n  <ui:Button name=\"play\" text=\"Play\" style=\"width: 120px; height: 40px; font-size: 20px; white-space: nowrap;\" />\n</ui:UXML>\n").unwrap();
        std::fs::write(ui.join("Sub/Menu.uxml"), r#"<ui:UXML xmlns:ui="UnityEngine.UIElements"><ui:Label text="Different menu" style="width: 210px; height: 100px;" /></ui:UXML>"#).unwrap();
        std::fs::write(ui.join("Sub/Hud.uxml"), "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\"><ui:Label text=\"HP\" /></ui:UXML>").unwrap();
        std::fs::write(ui.join(".Menu.l10n-check.uxml"), "x").unwrap();
        std::fs::create_dir_all(root.join("Assets/Fonts")).unwrap();
        std::fs::write(root.join("Assets/Fonts/Latin.ttf"), studio_media::font_charset::synthetic_font(&[(0x20, 0x7E), (0xC0, 0xFF)], &[])).unwrap();
        let st = QaSettings { screens: vec!["Assets/Scenes/Main.unity".into(), "Assets/../x.uxml".into()], ..Default::default() };
        let screens = discover_screens(root, &st);
        let paths: Vec<&str> = screens.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["Assets/Scenes/Main.unity", "Assets/_Project/UI/Menu.uxml", "Assets/_Project/UI/Sub/Hud.uxml", "Assets/_Project/UI/Sub/Menu.uxml"]);
        assert_eq!(screens[0].kind, ScreenKind::Scene);
        assert!(st.validate().is_ok());
        assert!(QaSettings { resolutions: vec!["big".into()], ..Default::default() }.validate().is_err());
        let l = l10n::L10nSettings { source: "en".into(), locales: vec!["de".into(), "ru".into()], ..Default::default() };
        assert_eq!(st.effective_locales(&l, true), ["en", "de", "ru", PSEUDO_LOCALE]);
        assert_eq!(parse_resolution("1280x720"), Some((1280, 720)));
        assert_eq!(parse_resolution("10x10"), None);

        let fonts = offline_fonts(root, &st);
        assert_eq!(fonts.len(), 1);
        let maps = vec![
            ("de".to_string(), BTreeMap::from([("Play".to_string(), "Jetzt das Abenteuer beginnen & spielen".to_string())])),
            ("ru".to_string(), BTreeMap::from([("Play".to_string(), "Играть".to_string())])),
        ];
        let cap = offline_capture(root, "r1", &screens, &maps, &[(1920, 1080)], &fonts);
        assert!(cap.warnings.iter().any(|w| w.contains("1 scene(s) skipped")), "{:?}", cap.warnings);
        let issues = analyze(&cap, 1.0);
        assert!(issues.iter().any(|i| i.kind == IssueKind::Overflow && i.locale == "de" && i.source_text.as_deref() == Some("Play")), "{issues:?}");
        assert!(issues.iter().any(|i| i.kind == IssueKind::MissingGlyphs && i.locale == "ru" && i.missing.len() == 6), "{issues:?}");
        assert!(!cap.shots.is_empty() && cap.shots.iter().all(|s| root.join(&s.png).is_file()));
        let menus = cap.shots.iter().filter(|shot| shot.locale == "de" && shot.screen.ends_with("/Menu.uxml")).collect::<Vec<_>>();
        assert_eq!(menus.len(), 2);
        assert_ne!(menus[0].png, menus[1].png);
        assert_ne!(std::fs::read(root.join(&menus[0].png)).unwrap(), std::fs::read(root.join(&menus[1].png)).unwrap());
        // temporary copies are gone
        let left: Vec<String> = std::fs::read_dir(&ui).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("l10nqa")).collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
