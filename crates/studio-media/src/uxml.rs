//! `ui_resolution_matrix_renderer`: lay out a UI Toolkit `.uxml` screen (with
//! its `.uss` style sheets) at several resolutions and flag layout problems.
//!
//! UI Toolkit uses Yoga (flexbox); this module approximates it with `taffy`:
//!
//! * UI Toolkit defaults are applied: `flex-direction: column`,
//!   `position: relative`, `flex-shrink: 1`, `align-items: stretch`,
//!   border-box sizing, font-size 12 px, plus rough default-theme padding /
//!   margins for `Button`, `Label` and base fields.
//! * USS subset: type / `.class` / `#name` / `*` selectors, descendant and `>`
//!   combinators, `:root`; rules with interactive pseudo-classes (`:hover`,
//!   `:active`, `:focus`, `:checked`, `:disabled`) are ignored because they do
//!   not apply at rest. Custom properties (`--x`) inherit and resolve through
//!   `var(--x, fallback)`. `font-size`, `visibility` and `white-space` inherit.
//! * Text is measured with a fixed-advance estimate: width = chars × font-size
//!   × 0.55, line height = font-size × 1.25.
//! * Panel scaling mirrors `PanelSettings` (Constant Pixel Size / Scale With
//!   Screen Size with a width/height match factor).
//!
//! Checks per resolution:
//! * **overlaps** — visible *siblings* whose boxes intersect by > 1 px².
//!   Elements carrying the class `overlay` are intentionally layered and are
//!   ignored (use it for absolute-positioned HUD overlays, tooltips, modals).
//! * **offscreen** — boxes extending past the screen edge (descendants of a
//!   `ScrollView` are exempt; children of an already-offscreen element are
//!   not re-reported).
//! * **textOverflow** — estimated text does not fit its content box.
//! * **safeZoneViolations** — leaf elements intruding into the outer
//!   `safe_zone_pct` band (full-screen backgrounds and elements with class
//!   `overlay` / `safe-zone-exempt` are exempt). Reported, but does not fail
//!   `pass`.
//!
//! `hardcodedPositions` lists `left/top/right/bottom/translate` set in px.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use image::{Rgba, RgbaImage};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::Serialize;
use taffy::prelude::*;
use taffy::{compute_leaf_layout, AlignContent, AlignItems, LayoutOutput, Position};

// ---------------------------------------------------------------------------
// Public options / reports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

impl Resolution {
    pub fn new(name: impl Into<String>, width: u32, height: u32) -> Self {
        Self { name: name.into(), width, height }
    }
}

/// 1080p 16:9, 4K 16:9, Ultrawide 21:9 (2560×1080), 16:10 (1920×1200).
pub fn default_matrix() -> Vec<Resolution> {
    vec![
        Resolution::new("1080p 16:9", 1920, 1080),
        Resolution::new("4K 16:9", 3840, 2160),
        Resolution::new("Ultrawide 21:9", 2560, 1080),
        Resolution::new("16:10", 1920, 1200),
    ]
}

/// Mirrors `PanelSettings.scaleMode`.
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ScaleMode {
    ConstantPixelSize { scale: f32 },
    ScaleWithScreenSize { reference: (u32, u32), match_width_or_height: f32 },
}

impl Default for ScaleMode {
    fn default() -> Self {
        ScaleMode::ScaleWithScreenSize { reference: (1920, 1080), match_width_or_height: 0.5 }
    }
}

impl ScaleMode {
    /// Screen pixels per panel (logical) pixel.
    pub fn scale_for(&self, width: u32, height: u32) -> f32 {
        match *self {
            ScaleMode::ConstantPixelSize { scale } => scale.max(0.01),
            ScaleMode::ScaleWithScreenSize { reference: (rw, rh), match_width_or_height: m } => {
                let lw = (width as f32 / rw.max(1) as f32).log2();
                let lh = (height as f32 / rh.max(1) as f32).log2();
                2f32.powf(lw + (lh - lw) * m.clamp(0.0, 1.0))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct MatrixOptions {
    pub resolutions: Vec<Resolution>,
    pub scale_mode: ScaleMode,
    /// Where wireframe PNGs are written (`<stem>__<resolution>.png`); `None` = no PNGs.
    pub out_dir: Option<PathBuf>,
    /// Outer band (percent of each dimension) that HUD content should avoid.
    pub safe_zone_pct: f32,
}

impl Default for MatrixOptions {
    fn default() -> Self {
        Self { resolutions: default_matrix(), scale_mode: ScaleMode::default(), out_dir: None, safe_zone_pct: 5.0 }
    }
}

/// `[x, y, width, height]` in screen pixels.
pub type Rect4 = [f32; 4];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overlap {
    pub a: String,
    pub b: String,
    pub area_px: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementRect {
    pub element: String,
    pub rect: Rect4,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextOverflow {
    pub element: String,
    pub text: String,
    /// Estimated `[width, height]` the text needs (screen px).
    pub needed_px: [f32; 2],
    /// Content box `[width, height]` available (screen px).
    pub available_px: [f32; 2],
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolutionReport {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Panel scale (screen px per logical px).
    pub scale: f32,
    /// Number of visible elements laid out.
    pub elements: usize,
    pub overlaps: Vec<Overlap>,
    pub offscreen: Vec<ElementRect>,
    pub text_overflow: Vec<TextOverflow>,
    pub safe_zone_violations: Vec<ElementRect>,
    pub png_path: Option<PathBuf>,
    /// Every visible element's box (screen px), document order.
    pub boxes: Vec<ElementRect>,
    pub pass: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardcodedPosition {
    pub element: String,
    pub property: String,
    pub value: String,
    /// Computed `position` of the element (`relative` / `absolute`).
    pub position: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixReport {
    pub uxml: PathBuf,
    pub stylesheets: Vec<PathBuf>,
    pub per_resolution: Vec<ResolutionReport>,
    pub hardcoded_positions: Vec<HardcodedPosition>,
    pub warnings: Vec<String>,
    /// No overlaps, offscreen elements or text overflow at any resolution.
    pub pass: bool,
}

// ---------------------------------------------------------------------------
// Document model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    pub prop: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct Element {
    /// Local type name (`Button`, `Label`, `VisualElement`, …).
    pub tag: String,
    pub name: Option<String>,
    pub classes: Vec<String>,
    pub inline_style: Vec<Declaration>,
    pub attrs: BTreeMap<String, String>,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
    /// Style sheets (indices into [`Document::stylesheets`]) attached here.
    pub sheets: Vec<usize>,
    /// Position among the parent's children (1-based).
    pub index_in_parent: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Document {
    pub elements: Vec<Element>,
    pub roots: Vec<usize>,
    pub stylesheets: Vec<StyleSheet>,
    pub stylesheet_paths: Vec<PathBuf>,
    /// Sheets attached at the `<UXML>` level (apply to everything).
    pub global_sheets: Vec<usize>,
    pub warnings: Vec<String>,
}

impl Document {
    /// Human-readable element label used in reports.
    pub fn label(&self, i: usize) -> String {
        let e = &self.elements[i];
        if let Some(n) = &e.name {
            return format!("{}#{}", e.tag, n);
        }
        let own = match e.classes.iter().find(|c| !c.starts_with("unity-")) {
            Some(c) => format!("{}.{}({})", e.tag, c, e.index_in_parent),
            None => format!("{}({})", e.tag, e.index_in_parent),
        };
        match e.parent {
            Some(p) => format!("{} > {}", self.label(p), own),
            None => own,
        }
    }

    fn ancestors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.elements[i].parent, move |&p| self.elements[p].parent)
    }
}

// ---------------------------------------------------------------------------
// USS
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct StyleSheet {
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub decls: Vec<Declaration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
}

#[derive(Debug, Clone, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    pseudo: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Selector {
    /// Left-to-right compounds; `parts[i].0` is the combinator *before* compound `i`.
    parts: Vec<(Combinator, Compound)>,
    specificity: (u32, u32, u32),
}

fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parse `prop: value; prop2: value2` (inline style or a rule body).
pub fn parse_declarations(body: &str) -> Vec<Declaration> {
    body.split(';')
        .filter_map(|d| {
            let (p, v) = d.split_once(':')?;
            let p = p.trim().to_ascii_lowercase();
            let v = v.trim().trim_end_matches("!important").trim().to_string();
            if p.is_empty() || v.is_empty() {
                None
            } else {
                Some(Declaration { prop: p, value: v })
            }
        })
        .collect()
}

fn parse_compound(s: &str) -> Option<Compound> {
    let mut c = Compound::default();
    let chars = s.char_indices().peekable();
    let mut cur_kind = 't';
    let mut cur = String::new();
    let flush = |kind: char, buf: &mut String, c: &mut Compound| {
        if buf.is_empty() {
            return;
        }
        let v = std::mem::take(buf);
        match kind {
            't' => {
                if v != "*" {
                    c.tag = Some(v)
                }
            }
            '#' => c.id = Some(v),
            '.' => c.classes.push(v),
            ':' => c.pseudo.push(v.to_ascii_lowercase()),
            _ => {}
        }
    };
    for (_, ch) in chars {
        match ch {
            '#' | '.' | ':' => {
                flush(cur_kind, &mut cur, &mut c);
                cur_kind = ch;
            }
            _ => cur.push(ch),
        }
    }
    flush(cur_kind, &mut cur, &mut c);
    Some(c)
}

fn parse_selector(s: &str) -> Option<Selector> {
    let s = s.replace('>', " > ");
    let mut parts = Vec::new();
    let mut next_comb = Combinator::Descendant;
    for tok in s.split_whitespace() {
        if tok == ">" {
            next_comb = Combinator::Child;
            continue;
        }
        parts.push((next_comb, parse_compound(tok)?));
        next_comb = Combinator::Descendant;
    }
    if parts.is_empty() {
        return None;
    }
    let mut spec = (0, 0, 0);
    for (_, c) in &parts {
        spec.0 += c.id.is_some() as u32;
        spec.1 += c.classes.len() as u32 + c.pseudo.len() as u32;
        spec.2 += c.tag.is_some() as u32;
    }
    Some(Selector { parts, specificity: spec })
}

/// Parse a USS style sheet.
pub fn parse_uss(src: &str) -> StyleSheet {
    let src = strip_comments(src);
    let mut rules = Vec::new();
    let mut rest = src.as_str();
    while let Some(open) = rest.find('{') {
        let sel_text = rest[..open].trim();
        let Some(close_rel) = rest[open + 1..].find('}') else { break };
        let body = &rest[open + 1..open + 1 + close_rel];
        rest = &rest[open + 1 + close_rel + 1..];
        if sel_text.starts_with('@') {
            continue;
        }
        let selectors: Vec<Selector> = sel_text.split(',').filter_map(|s| parse_selector(s.trim())).collect();
        if !selectors.is_empty() {
            rules.push(Rule { selectors, decls: parse_declarations(body) });
        }
    }
    StyleSheet { rules }
}

const AT_REST_FALSE: &[&str] = &["hover", "active", "focus", "checked", "disabled", "inactive", "selected"];

fn compound_matches(doc: &Document, i: usize, c: &Compound) -> bool {
    let e = &doc.elements[i];
    if let Some(t) = &c.tag {
        if t != &e.tag {
            return false;
        }
    }
    if let Some(id) = &c.id {
        if e.name.as_deref() != Some(id.as_str()) {
            return false;
        }
    }
    if !c.classes.iter().all(|cl| e.classes.contains(cl)) {
        return false;
    }
    for p in &c.pseudo {
        if AT_REST_FALSE.contains(&p.as_str()) {
            return false;
        }
        if p == "root" && e.parent.is_some() {
            return false;
        }
    }
    true
}

fn selector_matches(doc: &Document, i: usize, sel: &Selector) -> bool {
    fn rec(doc: &Document, i: usize, parts: &[(Combinator, Compound)]) -> bool {
        let Some(((comb, last), prefix)) = parts.split_last() else { return true };
        if !compound_matches(doc, i, last) {
            return false;
        }
        if prefix.is_empty() {
            return true;
        }
        match comb {
            Combinator::Child => doc.elements[i].parent.is_some_and(|p| rec(doc, p, prefix)),
            Combinator::Descendant => doc.ancestors(i).any(|a| rec(doc, a, prefix)),
        }
    }
    rec(doc, i, &sel.parts)
}

// ---------------------------------------------------------------------------
// UXML parsing
// ---------------------------------------------------------------------------

fn local_type(qname: &str) -> String {
    let s = qname.rsplit(':').next().unwrap_or(qname);
    s.rsplit('.').next().unwrap_or(s).to_string()
}

fn attrs_of(e: &BytesStart) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for a in e.attributes().flatten() {
        let k = a.key.as_ref().to_string();
        let v = quick_xml::escape::unescape(&a.value).map(|c| c.into_owned()).unwrap_or_else(|_| a.value.to_string());
        m.insert(k, v);
    }
    m
}

fn implicit_classes(tag: &str) -> &'static [&'static str] {
    match tag {
        "Button" => &["unity-text-element", "unity-button"],
        "RepeatButton" => &["unity-text-element", "unity-repeat-button"],
        "Label" => &["unity-text-element", "unity-label"],
        "TextElement" => &["unity-text-element"],
        "Toggle" => &["unity-base-field", "unity-toggle"],
        "TextField" => &["unity-base-field", "unity-text-field"],
        "Slider" | "SliderInt" => &["unity-base-field", "unity-slider"],
        "DropdownField" => &["unity-base-field", "unity-popup-field"],
        "ScrollView" => &["unity-scroll-view"],
        "ProgressBar" => &["unity-progress-bar"],
        "Image" => &["unity-image"],
        "Foldout" => &["unity-foldout"],
        _ => &[],
    }
}

/// Resolve a UXML/USS `src` reference (relative, `/Assets/…`, or `project://database/Assets/…?…`).
pub fn resolve_src(base_dir: &Path, src: &str) -> Option<PathBuf> {
    let mut s = src.trim();
    if let Some(r) = s.strip_prefix("project://database/") {
        s = r;
    }
    let s = s.split(['?', '#']).next().unwrap_or(s).replace("%20", " ");
    let s = s.as_str();
    let rooted = s.trim_start_matches('/');
    if rooted.starts_with("Assets/") || rooted.starts_with("Packages/") {
        for anc in base_dir.ancestors() {
            let cand = anc.join(rooted);
            if cand.is_file() {
                return Some(cand);
            }
        }
        let fname = Path::new(rooted).file_name()?;
        let cand = base_dir.join(fname);
        return cand.is_file().then_some(cand);
    }
    let cand = base_dir.join(s);
    cand.is_file().then_some(cand)
}

struct Parser<'a> {
    doc: &'a mut Document,
    sheet_cache: HashMap<PathBuf, usize>,
}

impl Parser<'_> {
    fn load_sheet(&mut self, path: PathBuf) -> Option<usize> {
        if let Some(&i) = self.sheet_cache.get(&path) {
            return Some(i);
        }
        match std::fs::read_to_string(&path) {
            Ok(src) => {
                let idx = self.doc.stylesheets.len();
                self.doc.stylesheets.push(parse_uss(&src));
                self.doc.stylesheet_paths.push(path.clone());
                self.sheet_cache.insert(path, idx);
                Some(idx)
            }
            Err(e) => {
                self.doc.warnings.push(format!("cannot read style sheet {}: {e}", path.display()));
                None
            }
        }
    }

    fn add_element(&mut self, tag: String, attrs: BTreeMap<String, String>, parent: Option<usize>) -> usize {
        let mut classes: Vec<String> = implicit_classes(&tag).iter().map(|s| s.to_string()).collect();
        if let Some(c) = attrs.get("class") {
            classes.extend(c.split_whitespace().map(str::to_string));
        }
        let inline_style = attrs.get("style").map(|s| parse_declarations(s)).unwrap_or_default();
        let idx = self.doc.elements.len();
        let index_in_parent = match parent {
            Some(p) => self.doc.elements[p].children.len() + 1,
            None => self.doc.roots.len() + 1,
        };
        self.doc.elements.push(Element {
            tag,
            name: attrs.get("name").cloned(),
            classes,
            inline_style,
            attrs,
            children: Vec::new(),
            parent,
            sheets: Vec::new(),
            index_in_parent,
        });
        match parent {
            Some(p) => self.doc.elements[p].children.push(idx),
            None => self.doc.roots.push(idx),
        }
        idx
    }

    /// Parse `path`, attaching its top-level elements under `parent`.
    fn parse_file(&mut self, path: &Path, parent: Option<usize>, depth: usize) -> Result<()> {
        if depth > 8 {
            self.doc.warnings.push(format!("template nesting too deep at {}", path.display()));
            return Ok(());
        }
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut reader = Reader::from_str(&text);
        reader.config_mut().trim_text(true);
        let mut stack: Vec<Option<usize>> = Vec::new(); // None = non-element wrapper (UXML, skipped)
        let mut templates: HashMap<String, PathBuf> = HashMap::new();
        let mut skip_depth = 0usize;

        loop {
            let ev = reader.read_event().map_err(|e| anyhow!("{}: XML error: {e}", path.display()))?;
            let (start, empty) = match &ev {
                Event::Start(e) => (Some(e.clone()), false),
                Event::Empty(e) => (Some(e.clone()), true),
                Event::End(_) => {
                    if skip_depth > 0 {
                        skip_depth -= 1;
                    } else {
                        stack.pop();
                    }
                    continue;
                }
                Event::Eof => break,
                _ => continue,
            };
            let Some(e) = start else { continue };
            if skip_depth > 0 {
                if !empty {
                    skip_depth += 1;
                }
                continue;
            }
            let tag = local_type(e.name().as_ref());
            let attrs = attrs_of(&e);
            let current = stack.iter().rev().find_map(|x| *x).or(parent);
            match tag.as_str() {
                "UXML" => {
                    if !empty {
                        stack.push(None);
                    }
                }
                "Style" => {
                    if let Some(src) = attrs.get("src").or_else(|| attrs.get("path")) {
                        match resolve_src(&base, src) {
                            Some(p) => {
                                if let Some(si) = self.load_sheet(p) {
                                    match current {
                                        Some(el) => self.doc.elements[el].sheets.push(si),
                                        None => self.doc.global_sheets.push(si),
                                    }
                                }
                            }
                            None => self.doc.warnings.push(format!("style sheet not found: {src}")),
                        }
                    }
                    if !empty {
                        skip_depth = 1;
                    }
                }
                "Template" => {
                    if let (Some(n), Some(src)) = (attrs.get("name"), attrs.get("src").or_else(|| attrs.get("path"))) {
                        match resolve_src(&base, src) {
                            Some(p) => {
                                templates.insert(n.clone(), p);
                            }
                            None => self.doc.warnings.push(format!("template not found: {src}")),
                        }
                    }
                    if !empty {
                        skip_depth = 1;
                    }
                }
                "AttributeOverrides" => {
                    if !empty {
                        skip_depth = 1;
                    }
                }
                "Instance" => {
                    let el = self.add_element("TemplateContainer".into(), attrs.clone(), current);
                    if let Some(t) = attrs.get("template") {
                        match templates.get(t).cloned() {
                            Some(p) => self.parse_file(&p, Some(el), depth + 1)?,
                            None => self.doc.warnings.push(format!("unknown template '{t}'")),
                        }
                    }
                    if !empty {
                        stack.push(Some(el));
                    }
                }
                _ => {
                    let el = self.add_element(tag, attrs, current);
                    if !empty {
                        stack.push(Some(el));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Parse a `.uxml` file (following `<Style>` and `<Template>`/`<Instance>` references).
pub fn parse_document(uxml: &Path) -> Result<Document> {
    let mut doc = Document::default();
    {
        let mut p = Parser { doc: &mut doc, sheet_cache: HashMap::new() };
        p.parse_file(uxml, None, 0)?;
    }
    Ok(doc)
}

// ---------------------------------------------------------------------------
// Cascade
// ---------------------------------------------------------------------------

type Props = HashMap<String, String>;

const INHERITED: &[&str] = &["font-size", "visibility", "white-space", "-unity-font-style", "color"];

fn ua_defaults(tag: &str) -> Vec<Declaration> {
    let d = |p: &str, v: &str| Declaration { prop: p.into(), value: v.into() };
    match tag {
        "Button" | "RepeatButton" => vec![d("margin", "1px 3px"), d("padding", "1px 6px"), d("border-width", "1px")],
        "Label" | "TextElement" => vec![d("padding", "1px 2px"), d("margin", "1px 3px")],
        "Toggle" | "TextField" | "Slider" | "SliderInt" | "DropdownField" | "IntegerField" | "FloatField" => {
            vec![d("margin", "1px 3px"), d("min-height", "18px")]
        }
        _ => vec![],
    }
}

fn expand_box(prefix: &str, suffix: &str, value: &str, out: &mut Props) {
    let v: Vec<&str> = value.split_whitespace().collect();
    let (t, r, b, l) = match v.len() {
        1 => (v[0], v[0], v[0], v[0]),
        2 => (v[0], v[1], v[0], v[1]),
        3 => (v[0], v[1], v[2], v[1]),
        n if n >= 4 => (v[0], v[1], v[2], v[3]),
        _ => return,
    };
    for (side, val) in [("top", t), ("right", r), ("bottom", b), ("left", l)] {
        out.insert(format!("{prefix}-{side}{suffix}"), val.to_string());
    }
}

fn apply_decl(prop: &str, value: &str, out: &mut Props) {
    match prop {
        "margin" => expand_box("margin", "", value, out),
        "padding" => expand_box("padding", "", value, out),
        "border-width" => expand_box("border", "-width", value, out),
        "flex" => {
            let v: Vec<&str> = value.split_whitespace().collect();
            match v.as_slice() {
                ["none"] => {
                    out.insert("flex-grow".into(), "0".into());
                    out.insert("flex-shrink".into(), "0".into());
                    out.insert("flex-basis".into(), "auto".into());
                }
                ["auto"] => {
                    out.insert("flex-grow".into(), "1".into());
                    out.insert("flex-shrink".into(), "1".into());
                    out.insert("flex-basis".into(), "auto".into());
                }
                [g] => {
                    out.insert("flex-grow".into(), g.to_string());
                    out.insert("flex-shrink".into(), "1".into());
                    out.insert("flex-basis".into(), "0%".into());
                }
                [g, s] => {
                    out.insert("flex-grow".into(), g.to_string());
                    out.insert("flex-shrink".into(), s.to_string());
                    out.insert("flex-basis".into(), "0%".into());
                }
                [g, s, b, ..] => {
                    out.insert("flex-grow".into(), g.to_string());
                    out.insert("flex-shrink".into(), s.to_string());
                    out.insert("flex-basis".into(), b.to_string());
                }
                _ => {}
            }
        }
        _ => {
            out.insert(prop.to_string(), value.to_string());
        }
    }
}

/// Resolve `var(--x, fallback)` occurrences (nested, up to 8 passes).
fn resolve_vars(value: &str, custom: &Props) -> String {
    let mut v = value.to_string();
    for _ in 0..8 {
        let Some(start) = v.find("var(") else { break };
        // find matching paren
        let mut depth = 0;
        let mut end = None;
        for (i, ch) in v[start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(start + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else { break };
        let inner = &v[start + 4..end];
        let (name, fallback) = match inner.split_once(',') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        let rep = custom.get(name).cloned().or_else(|| fallback.map(str::to_string)).unwrap_or_default();
        v.replace_range(start..=end, &rep);
    }
    v
}

/// Final computed properties of every element (same cascade as the layout pass, inherited
/// `color` / `font-size` / `-unity-font-style` included). Used by the accessibility audit.
pub fn computed_styles(doc: &Document) -> Vec<HashMap<String, String>> {
    cascade(doc)
}

/// Compute final property maps for every element.
fn cascade(doc: &Document) -> Vec<Props> {
    let n = doc.elements.len();
    let mut computed: Vec<Props> = vec![Props::new(); n];
    let mut customs: Vec<Props> = vec![Props::new(); n];
    // Document order guarantees parents before children.
    for i in 0..n {
        let e = &doc.elements[i];
        // Applicable sheets: global + own + ancestors'.
        let mut sheet_ids: Vec<usize> = doc.global_sheets.clone();
        let mut chain: Vec<usize> = doc.ancestors(i).collect();
        chain.reverse();
        chain.push(i);
        for &a in &chain {
            sheet_ids.extend(doc.elements[a].sheets.iter().copied());
        }
        let mut seen = HashSet::new();
        sheet_ids.retain(|s| seen.insert(*s));

        // (specificity, sheet order, rule order) → decls
        let mut matched: Vec<((u32, u32, u32), usize, usize, &Vec<Declaration>)> = Vec::new();
        for (order_s, &si) in sheet_ids.iter().enumerate() {
            for (ri, rule) in doc.stylesheets[si].rules.iter().enumerate() {
                if let Some(spec) =
                    rule.selectors.iter().filter(|s| selector_matches(doc, i, s)).map(|s| s.specificity).max()
                {
                    matched.push((spec, order_s, ri, &rule.decls));
                }
            }
        }
        matched.sort_by_key(|a| (a.0, a.1, a.2));

        let ua = ua_defaults(&e.tag);
        let mut ordered: Vec<&Declaration> = ua.iter().collect();
        for m in &matched {
            ordered.extend(m.3.iter());
        }
        ordered.extend(e.inline_style.iter());

        let mut custom = e.parent.map(|p| customs[p].clone()).unwrap_or_default();
        for d in &ordered {
            if d.prop.starts_with("--") {
                custom.insert(d.prop.clone(), d.value.clone());
            }
        }
        // Resolve var() inside custom props themselves.
        let snapshot = custom.clone();
        for v in custom.values_mut() {
            if v.contains("var(") {
                *v = resolve_vars(v, &snapshot);
            }
        }

        let mut props = Props::new();
        if let Some(p) = e.parent {
            for k in INHERITED {
                if let Some(v) = computed[p].get(*k) {
                    props.insert(k.to_string(), v.clone());
                }
            }
        }
        for d in &ordered {
            if d.prop.starts_with("--") {
                continue;
            }
            let v = if d.value.contains("var(") { resolve_vars(&d.value, &custom) } else { d.value.clone() };
            if v.trim().is_empty() || v == "initial" || v == "unset" {
                continue;
            }
            apply_decl(&d.prop, v.trim(), &mut props);
        }
        computed[i] = props;
        customs[i] = custom;
    }
    computed
}

// ---------------------------------------------------------------------------
// Values → taffy
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Len {
    Px(f32),
    Pct(f32),
    Auto,
}

fn parse_len(v: &str) -> Option<Len> {
    let v = v.trim();
    if v == "auto" {
        return Some(Len::Auto);
    }
    if v == "none" {
        return None;
    }
    if let Some(p) = v.strip_suffix('%') {
        return p.trim().parse::<f32>().ok().map(|x| Len::Pct(x / 100.0));
    }
    let num = v.strip_suffix("px").unwrap_or(v);
    num.trim().parse::<f32>().ok().map(Len::Px)
}

fn dim(v: Option<&String>) -> Dimension {
    match v.and_then(|s| parse_len(s)) {
        Some(Len::Px(x)) => Dimension::length(x),
        Some(Len::Pct(x)) => Dimension::percent(x),
        _ => Dimension::auto(),
    }
}

fn lpa(v: Option<&String>, default: LengthPercentageAuto) -> LengthPercentageAuto {
    match v.and_then(|s| parse_len(s)) {
        Some(Len::Px(x)) => LengthPercentageAuto::length(x),
        Some(Len::Pct(x)) => LengthPercentageAuto::percent(x),
        Some(Len::Auto) => LengthPercentageAuto::auto(),
        None => default,
    }
}

fn lp(v: Option<&String>) -> LengthPercentage {
    match v.and_then(|s| parse_len(s)) {
        Some(Len::Px(x)) => LengthPercentage::length(x),
        Some(Len::Pct(x)) => LengthPercentage::percent(x),
        _ => LengthPercentage::length(0.0),
    }
}

fn num(v: Option<&String>, default: f32) -> f32 {
    v.and_then(|s| s.trim().parse::<f32>().ok()).unwrap_or(default)
}

fn align_items(v: Option<&String>, default: AlignItems) -> AlignItems {
    match v.map(|s| s.trim()) {
        Some("flex-start") => AlignItems::FLEX_START,
        Some("flex-end") => AlignItems::FLEX_END,
        Some("center") => AlignItems::CENTER,
        Some("stretch") => AlignItems::STRETCH,
        _ => default,
    }
}

fn align_content(v: Option<&String>, default: AlignContent) -> AlignContent {
    match v.map(|s| s.trim()) {
        Some("flex-start") => AlignContent::FLEX_START,
        Some("flex-end") => AlignContent::FLEX_END,
        Some("center") => AlignContent::CENTER,
        Some("stretch") => AlignContent::STRETCH,
        Some("space-between") => AlignContent::SPACE_BETWEEN,
        Some("space-around") => AlignContent::SPACE_AROUND,
        Some("space-evenly") => AlignContent::SPACE_EVENLY,
        _ => default,
    }
}

fn font_size(props: &Props) -> f32 {
    props
        .get("font-size")
        .and_then(|v| match parse_len(v) {
            Some(Len::Px(x)) => Some(x),
            _ => None,
        })
        .unwrap_or(12.0)
}

fn to_taffy_style(props: &Props) -> Style {
    let g = |k: &str| props.get(k);
    let mut s = Style::default();
    s.display = if g("display").map(|v| v.trim()) == Some("none") { Display::None } else { Display::Flex };
    s.position = if g("position").map(|v| v.trim()) == Some("absolute") { Position::Absolute } else { Position::Relative };
    s.inset = Rect {
        left: lpa(g("left"), LengthPercentageAuto::auto()),
        right: lpa(g("right"), LengthPercentageAuto::auto()),
        top: lpa(g("top"), LengthPercentageAuto::auto()),
        bottom: lpa(g("bottom"), LengthPercentageAuto::auto()),
    };
    s.size = Size { width: dim(g("width")), height: dim(g("height")) };
    s.min_size = Size {
        width: lpa(g("min-width"), LengthPercentageAuto::auto()),
        height: lpa(g("min-height"), LengthPercentageAuto::auto()),
    };
    s.max_size = Size {
        width: lpa(g("max-width"), LengthPercentageAuto::auto()),
        height: lpa(g("max-height"), LengthPercentageAuto::auto()),
    };
    let zero = LengthPercentageAuto::length(0.0);
    s.margin = Rect {
        left: lpa(g("margin-left"), zero),
        right: lpa(g("margin-right"), zero),
        top: lpa(g("margin-top"), zero),
        bottom: lpa(g("margin-bottom"), zero),
    };
    s.padding = Rect {
        left: lp(g("padding-left")),
        right: lp(g("padding-right")),
        top: lp(g("padding-top")),
        bottom: lp(g("padding-bottom")),
    };
    s.border = Rect {
        left: lp(g("border-left-width")),
        right: lp(g("border-right-width")),
        top: lp(g("border-top-width")),
        bottom: lp(g("border-bottom-width")),
    };
    s.flex_direction = match g("flex-direction").map(|v| v.trim()) {
        Some("row") => FlexDirection::Row,
        Some("row-reverse") => FlexDirection::RowReverse,
        Some("column-reverse") => FlexDirection::ColumnReverse,
        _ => FlexDirection::Column,
    };
    s.flex_wrap = match g("flex-wrap").map(|v| v.trim()) {
        Some("wrap") => FlexWrap::Wrap,
        Some("wrap-reverse") => FlexWrap::WrapReverse,
        _ => FlexWrap::NoWrap,
    };
    s.flex_grow = num(g("flex-grow"), 0.0);
    s.flex_shrink = num(g("flex-shrink"), 1.0);
    s.flex_basis = dim(g("flex-basis"));
    s.justify_content = align_content(g("justify-content"), AlignContent::FLEX_START);
    s.align_items = align_items(g("align-items"), AlignItems::STRETCH);
    s.align_self = match g("align-self").map(|v| v.trim()) {
        None | Some("auto") => None,
        v => Some(align_items(v.map(|x| x.to_string()).as_ref(), AlignItems::STRETCH)),
    };
    s.align_content = align_content(g("align-content"), AlignContent::FLEX_START);
    s
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct TextCtx {
    text_w: f32,
    longest_word_w: f32,
    line_h: f32,
    wrap: bool,
}

const CHAR_ADVANCE: f32 = 0.55;
const LINE_HEIGHT: f32 = 1.25;

fn text_of(e: &Element) -> Option<String> {
    let t = match e.tag.as_str() {
        "Label" | "Button" | "RepeatButton" | "TextElement" | "Foldout" => e.attrs.get("text"),
        "Toggle" => e.attrs.get("label").or_else(|| e.attrs.get("text")),
        _ => None,
    }?;
    (!t.is_empty()).then(|| t.clone())
}

fn text_ctx(text: &str, fs: f32, wrap: bool, extra_w: f32) -> TextCtx {
    let adv = fs * CHAR_ADVANCE;
    let longest = text.split_whitespace().map(|w| w.chars().count()).max().unwrap_or(0) as f32 * adv;
    TextCtx {
        text_w: text.chars().count() as f32 * adv + extra_w,
        longest_word_w: longest + extra_w,
        line_h: fs * LINE_HEIGHT,
        wrap,
    }
}

fn lines_for(ctx: &TextCtx, width: f32) -> f32 {
    if !ctx.wrap || width <= 0.0 || ctx.text_w <= width + 0.01 {
        1.0
    } else {
        (ctx.text_w / width).ceil()
    }
}

fn measure(ctx: Option<&TextCtx>, known: Size<Option<f32>>, avail: Size<AvailableSpace>) -> Size<f32> {
    let Some(c) = ctx else { return Size::ZERO };
    let width = match known.width {
        Some(w) => w,
        None => match avail.width {
            AvailableSpace::Definite(w) => {
                if c.wrap {
                    c.text_w.min(w).max(c.longest_word_w.min(w))
                } else {
                    c.text_w
                }
            }
            AvailableSpace::MinContent => {
                if c.wrap {
                    c.longest_word_w
                } else {
                    c.text_w
                }
            }
            AvailableSpace::MaxContent => c.text_w,
        },
    };
    let height = known.height.unwrap_or_else(|| lines_for(c, width) * c.line_h);
    Size { width, height }
}

/// Laid-out element boxes for one resolution (screen pixels).
#[derive(Debug, Clone)]
pub struct LayoutResult {
    pub scale: f32,
    pub width: u32,
    pub height: u32,
    /// Per element: `Some(rect)` when laid out (display ≠ none).
    pub rects: Vec<Option<Rect4>>,
    /// Content boxes (inside padding+border), screen px.
    pub content: Vec<Option<Rect4>>,
    pub visible: Vec<bool>,
}

/// Lay the document out for one screen size.
pub fn layout(doc: &Document, res: &Resolution, scale_mode: &ScaleMode) -> Result<LayoutResult> {
    let computed = cascade(doc);
    layout_with(doc, &computed, res, scale_mode)
}

fn layout_with(doc: &Document, computed: &[Props], res: &Resolution, scale_mode: &ScaleMode) -> Result<LayoutResult> {
    let scale = scale_mode.scale_for(res.width, res.height);
    let pw = res.width as f32 / scale;
    let ph = res.height as f32 / scale;
    let mut tree: TaffyTree<Option<TextCtx>> = TaffyTree::new();
    let n = doc.elements.len();
    let mut node_of: Vec<Option<NodeId>> = vec![None; n];

    fn build(
        doc: &Document,
        computed: &[Props],
        tree: &mut TaffyTree<Option<TextCtx>>,
        node_of: &mut [Option<NodeId>],
        i: usize,
    ) -> Result<NodeId> {
        let e = &doc.elements[i];
        let props = &computed[i];
        let style = to_taffy_style(props);
        let node = if e.children.is_empty() {
            let ctx = text_of(e).map(|t| {
                let fs = font_size(props);
                let wrap = props.get("white-space").map(|v| v.trim()) != Some("nowrap");
                let extra = if e.tag == "Toggle" { fs * 1.5 } else { 0.0 };
                text_ctx(&t, fs, wrap, extra)
            });
            tree.new_leaf_with_context(style, ctx).map_err(|e| anyhow!("taffy: {e:?}"))?
        } else {
            let kids: Vec<NodeId> = e
                .children
                .iter()
                .map(|&c| build(doc, computed, tree, node_of, c))
                .collect::<Result<_>>()?;
            tree.new_with_children(style, &kids).map_err(|e| anyhow!("taffy: {e:?}"))?
        };
        node_of[i] = Some(node);
        Ok(node)
    }

    let mut root_kids = Vec::new();
    for &r in &doc.roots {
        root_kids.push(build(doc, computed, &mut tree, &mut node_of, r)?);
    }
    let root_style = Style {
        size: Size { width: Dimension::length(pw), height: Dimension::length(ph) },
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::STRETCH,
        position: Position::Relative,
        ..Style::default()
    };
    let root = tree.new_with_children(root_style, &root_kids).map_err(|e| anyhow!("taffy: {e:?}"))?;
    tree.compute_layout_with_measure(
        root,
        Size { width: AvailableSpace::Definite(pw), height: AvailableSpace::Definite(ph) },
        |inputs, _node, ctx, style| -> LayoutOutput {
            let c = ctx.and_then(|c| c.clone());
            compute_leaf_layout(inputs, style, |_, _| 0.0, move |known, avail| measure(c.as_ref(), known, avail))
        },
    )
    .map_err(|e| anyhow!("taffy layout: {e:?}"))?;

    let mut rects = vec![None; n];
    let mut content = vec![None; n];
    let mut visible = vec![false; n];
    fn walk(
        doc: &Document,
        computed: &[Props],
        tree: &TaffyTree<Option<TextCtx>>,
        node_of: &[Option<NodeId>],
        i: usize,
        origin: (f32, f32),
        parent_visible: bool,
        scale: f32,
        out: (&mut [Option<Rect4>], &mut [Option<Rect4>], &mut [bool]),
    ) {
        let Some(node) = node_of[i] else { return };
        let Ok(l) = tree.layout(node) else { return };
        let props = &computed[i];
        let disp_none = props.get("display").map(|v| v.trim()) == Some("none");
        if disp_none {
            return;
        }
        let x = origin.0 + l.location.x;
        let y = origin.1 + l.location.y;
        let hidden = props.get("visibility").map(|v| v.trim()) == Some("hidden")
            || props.get("opacity").and_then(|o| o.trim().parse::<f32>().ok()) == Some(0.0);
        let vis = parent_visible && !hidden && l.size.width > 0.5 && l.size.height > 0.5;
        out.0[i] = Some([x * scale, y * scale, l.size.width * scale, l.size.height * scale]);
        let cx = x + l.padding.left + l.border.left;
        let cy = y + l.padding.top + l.border.top;
        let cw = (l.size.width - l.padding.left - l.padding.right - l.border.left - l.border.right).max(0.0);
        let ch = (l.size.height - l.padding.top - l.padding.bottom - l.border.top - l.border.bottom).max(0.0);
        out.1[i] = Some([cx * scale, cy * scale, cw * scale, ch * scale]);
        out.2[i] = vis;
        for &c in &doc.elements[i].children {
            walk(doc, computed, tree, node_of, c, (x, y), parent_visible && !hidden, scale, (&mut *out.0, &mut *out.1, &mut *out.2));
        }
    }
    let root_loc = tree.layout(root).map(|l| (l.location.x, l.location.y)).unwrap_or((0.0, 0.0));
    for &r in &doc.roots {
        walk(doc, computed, &tree, &node_of, r, root_loc, true, scale, (&mut rects, &mut content, &mut visible));
    }
    Ok(LayoutResult { scale, width: res.width, height: res.height, rects, content, visible })
}

// ---------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------

fn intersect(a: &Rect4, b: &Rect4) -> f32 {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    ((x1 - x0).max(0.0)) * ((y1 - y0).max(0.0))
}

fn has_class(e: &Element, c: &str) -> bool {
    e.classes.iter().any(|x| x == c)
}

struct Findings {
    overlaps: Vec<(usize, usize, f32)>,
    offscreen: Vec<usize>,
    text_overflow: Vec<(usize, String, [f32; 2], [f32; 2])>,
    safe_zone: Vec<usize>,
}

fn check(doc: &Document, computed: &[Props], lay: &LayoutResult, safe_zone_pct: f32) -> Findings {
    let n = doc.elements.len();
    let w = lay.width as f32;
    let h = lay.height as f32;
    let mut f = Findings { overlaps: vec![], offscreen: vec![], text_overflow: vec![], safe_zone: vec![] };

    // Sibling overlaps.
    let mut groups: Vec<Vec<usize>> = vec![doc.roots.clone()];
    groups.extend(doc.elements.iter().map(|e| e.children.clone()));
    for g in groups {
        let cand: Vec<usize> =
            g.into_iter().filter(|&i| lay.visible[i] && !has_class(&doc.elements[i], "overlay")).collect();
        for (ai, &a) in cand.iter().enumerate() {
            for &b in &cand[ai + 1..] {
                let (Some(ra), Some(rb)) = (lay.rects[a], lay.rects[b]) else { continue };
                let area = intersect(&ra, &rb);
                if area > 1.0 {
                    f.overlaps.push((a, b, area));
                }
            }
        }
    }

    // Offscreen.
    let mut reported: HashSet<usize> = HashSet::new();
    for i in 0..n {
        if !lay.visible[i] {
            continue;
        }
        if doc.ancestors(i).any(|a| doc.elements[a].tag == "ScrollView" || reported.contains(&a)) {
            continue;
        }
        let Some(r) = lay.rects[i] else { continue };
        if r[0] < -1.0 || r[1] < -1.0 || r[0] + r[2] > w + 1.0 || r[1] + r[3] > h + 1.0 {
            f.offscreen.push(i);
            reported.insert(i);
        }
    }

    // Text overflow.
    for i in 0..n {
        if !lay.visible[i] || !doc.elements[i].children.is_empty() {
            continue;
        }
        let Some(text) = text_of(&doc.elements[i]) else { continue };
        let Some(c) = lay.content[i] else { continue };
        // Compare in logical px with a 1 px tolerance: layout snaps boxes to
        // whole logical pixels (as Yoga does), the text estimate does not.
        const TOL: f32 = 1.0;
        let s = lay.scale;
        let fs = font_size(&computed[i]);
        let wrap = computed[i].get("white-space").map(|v| v.trim()) != Some("nowrap");
        let extra = if doc.elements[i].tag == "Toggle" { fs * 1.5 } else { 0.0 };
        let ctx = text_ctx(&text, fs, wrap, extra);
        let (cw, ch) = (c[2] / s, c[3] / s);
        let lines = if !wrap || ctx.text_w <= cw + TOL { 1.0 } else { (ctx.text_w / cw.max(1.0)).ceil() };
        let need_w = if wrap { ctx.longest_word_w.max(ctx.text_w.min(cw)) } else { ctx.text_w };
        let need_h = lines * ctx.line_h;
        if need_w > cw + TOL || need_h > ch + TOL {
            f.text_overflow.push((i, text, [need_w * s, need_h * s], [c[2], c[3]]));
        }
    }

    // Safe zone.
    let bx = w * safe_zone_pct / 100.0;
    let by = h * safe_zone_pct / 100.0;
    if safe_zone_pct > 0.0 {
        for i in 0..n {
            if !lay.visible[i] {
                continue;
            }
            let e = &doc.elements[i];
            if e.children.iter().any(|&c| lay.visible[c]) {
                continue; // containers
            }
            if has_class(e, "overlay") || has_class(e, "safe-zone-exempt") {
                continue;
            }
            let Some(r) = lay.rects[i] else { continue };
            if r[2] >= 0.9 * w && r[3] >= 0.9 * h {
                continue; // full-screen background
            }
            if r[0] < bx - 0.5 || r[1] < by - 0.5 || r[0] + r[2] > w - bx + 0.5 || r[1] + r[3] > h - by + 0.5 {
                f.safe_zone.push(i);
            }
        }
    }
    f
}

fn hardcoded_positions(doc: &Document, computed: &[Props]) -> Vec<HardcodedPosition> {
    let mut out = Vec::new();
    for (i, props) in computed.iter().enumerate() {
        for prop in ["left", "top", "right", "bottom", "translate"] {
            let Some(v) = props.get(prop) else { continue };
            let is_px = v.split_whitespace().any(|tok| match parse_len(tok) {
                Some(Len::Px(x)) => x != 0.0,
                _ => false,
            });
            if is_px {
                out.push(HardcodedPosition {
                    element: doc.label(i),
                    property: prop.to_string(),
                    value: v.clone(),
                    position: props.get("position").cloned().unwrap_or_else(|| "relative".into()),
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// PNG wireframe
// ---------------------------------------------------------------------------

fn blend(img: &mut RgbaImage, x: i64, y: i64, c: Rgba<u8>) {
    if x < 0 || y < 0 || x >= img.width() as i64 || y >= img.height() as i64 {
        return;
    }
    let p = img.get_pixel_mut(x as u32, y as u32);
    let a = c[3] as f32 / 255.0;
    for k in 0..3 {
        p[k] = (p[k] as f32 * (1.0 - a) + c[k] as f32 * a).round() as u8;
    }
    p[3] = 255;
}

fn outline(img: &mut RgbaImage, r: [f32; 4], s: f32, c: Rgba<u8>, thick: i64) {
    let x0 = (r[0] * s).round() as i64;
    let y0 = (r[1] * s).round() as i64;
    let x1 = ((r[0] + r[2]) * s).round() as i64 - 1;
    let y1 = ((r[1] + r[3]) * s).round() as i64 - 1;
    for t in 0..thick {
        for x in x0..=x1 {
            blend(img, x, y0 + t, c);
            blend(img, x, y1 - t, c);
        }
        for y in y0..=y1 {
            blend(img, x0 + t, y, c);
            blend(img, x1 - t, y, c);
        }
    }
}

fn fill(img: &mut RgbaImage, r: [f32; 4], s: f32, c: Rgba<u8>) {
    let x0 = (r[0] * s).round().max(0.0) as i64;
    let y0 = (r[1] * s).round().max(0.0) as i64;
    let x1 = (((r[0] + r[2]) * s).round() as i64).min(img.width() as i64);
    let y1 = (((r[1] + r[3]) * s).round() as i64).min(img.height() as i64);
    for y in y0..y1 {
        for x in x0..x1 {
            blend(img, x, y, c);
        }
    }
}

fn render_png(doc: &Document, lay: &LayoutResult, f: &Findings, safe_zone_pct: f32, path: &Path) -> Result<()> {
    let s = (960.0 / lay.width as f32).min(1.0);
    let iw = ((lay.width as f32 * s).round() as u32).max(1);
    let ih = ((lay.height as f32 * s).round() as u32).max(1);
    let mut img = RgbaImage::from_pixel(iw, ih, Rgba([30, 30, 34, 255]));
    // Safe-zone guide.
    let bx = lay.width as f32 * safe_zone_pct / 100.0;
    let by = lay.height as f32 * safe_zone_pct / 100.0;
    outline(&mut img, [bx, by, lay.width as f32 - 2.0 * bx, lay.height as f32 - 2.0 * by], s, Rgba([200, 200, 80, 90]), 1);
    let depth = |i: usize| doc.ancestors(i).count();
    for i in 0..doc.elements.len() {
        if let (true, Some(r)) = (lay.visible[i], lay.rects[i]) {
            let d = depth(i) as u8;
            outline(&mut img, r, s, Rgba([90u8.saturating_add(d * 25), 160, 255, 200]), 1);
        }
    }
    for &(a, b, _) in &f.overlaps {
        for i in [a, b] {
            if let Some(r) = lay.rects[i] {
                fill(&mut img, r, s, Rgba([255, 40, 40, 60]));
                outline(&mut img, r, s, Rgba([255, 60, 60, 255]), 2);
            }
        }
    }
    for &i in &f.offscreen {
        if let Some(r) = lay.rects[i] {
            outline(&mut img, r, s, Rgba([255, 150, 0, 255]), 2);
        }
    }
    for (i, ..) in &f.text_overflow {
        if let Some(r) = lay.rects[*i] {
            outline(&mut img, r, s, Rgba([230, 60, 230, 255]), 2);
        }
    }
    img.save(path).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Lay out `uxml` at every resolution in `opts` and report problems.
pub fn render_matrix(uxml: &Path, opts: &MatrixOptions) -> Result<MatrixReport> {
    let doc = parse_document(uxml)?;
    let computed = cascade(&doc);
    let stem = uxml.file_stem().and_then(|s| s.to_str()).unwrap_or("screen").to_string();
    if let Some(d) = &opts.out_dir {
        std::fs::create_dir_all(d).with_context(|| format!("create {}", d.display()))?;
    }
    let mut per = Vec::new();
    for res in &opts.resolutions {
        let lay = layout_with(&doc, &computed, res, &opts.scale_mode)?;
        let f = check(&doc, &computed, &lay, opts.safe_zone_pct);
        let png_path = match &opts.out_dir {
            Some(d) => {
                let p = d.join(format!("{stem}__{}.png", slug(&res.name)));
                render_png(&doc, &lay, &f, opts.safe_zone_pct, &p)?;
                Some(p)
            }
            None => None,
        };
        let er = |i: usize| ElementRect { element: doc.label(i), rect: lay.rects[i].unwrap_or_default() };
        let pass = f.overlaps.is_empty() && f.offscreen.is_empty() && f.text_overflow.is_empty();
        per.push(ResolutionReport {
            name: res.name.clone(),
            width: res.width,
            height: res.height,
            scale: lay.scale,
            elements: lay.visible.iter().filter(|v| **v).count(),
            overlaps: f
                .overlaps
                .iter()
                .map(|&(a, b, area)| Overlap { a: doc.label(a), b: doc.label(b), area_px: area })
                .collect(),
            offscreen: f.offscreen.iter().map(|&i| er(i)).collect(),
            text_overflow: f
                .text_overflow
                .iter()
                .map(|(i, t, need, avail)| TextOverflow {
                    element: doc.label(*i),
                    text: t.clone(),
                    needed_px: *need,
                    available_px: *avail,
                })
                .collect(),
            safe_zone_violations: f.safe_zone.iter().map(|&i| er(i)).collect(),
            png_path,
            boxes: (0..doc.elements.len()).filter(|&i| lay.visible[i]).map(er).collect(),
            pass,
        });
    }
    let pass = per.iter().all(|r| r.pass);
    Ok(MatrixReport {
        uxml: uxml.to_path_buf(),
        stylesheets: doc.stylesheet_paths.clone(),
        per_resolution: per,
        hardcoded_positions: hardcoded_positions(&doc, &computed),
        warnings: doc.warnings.clone(),
        pass,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MENU_UXML: &str = r#"<ui:UXML xmlns:ui="UnityEngine.UIElements" editor-extension-mode="False">
    <Style src="project://database/Assets/UI/menu.uss?fileID=7433441132597879392&amp;guid=abc&amp;type=3#menu" />
    <ui:VisualElement name="root" class="screen">
        <ui:Label name="title" text="Grapple Knight" />
        <ui:VisualElement class="menu">
            <ui:Button text="Play" name="play" />
            <ui:Button text="Options" name="options" />
            <ui:Button text="Quit" name="quit" />
        </ui:VisualElement>
    </ui:VisualElement>
</ui:UXML>"#;

    const MENU_USS: &str = r#"
:root { --btn-w: 300px; --accent: #ff8800; }
.screen { flex-grow: 1; justify-content: center; align-items: center; }
/* buttons */
.menu > Button { width: var(--btn-w); height: 60px; margin: 8px; font-size: 24px; }
#title { font-size: 48px; margin-bottom: 40px; }
Button:hover { width: 2000px; }
"#;

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Assets/UI")).unwrap();
        std::fs::create_dir_all(dir.path().join("_Staging/idea-0001-menu/ui")).unwrap();
        std::fs::write(dir.path().join("Assets/UI/menu.uss"), MENU_USS).unwrap();
        dir
    }

    #[test]
    fn three_button_column_passes_everywhere() {
        let dir = project();
        let ux = dir.path().join("_Staging/idea-0001-menu/ui/menu.uxml");
        std::fs::write(&ux, MENU_UXML).unwrap();
        let out = dir.path().join("previews");
        let opts = MatrixOptions { out_dir: Some(out.clone()), ..Default::default() };
        let r = render_matrix(&ux, &opts).unwrap();
        assert_eq!(r.stylesheets.len(), 1, "{:?}", r.warnings);
        assert_eq!(r.per_resolution.len(), 4);
        for res in &r.per_resolution {
            assert!(res.pass, "{}: {:?} {:?} {:?}", res.name, res.overlaps, res.offscreen, res.text_overflow);
            assert!(res.png_path.as_ref().unwrap().is_file());
            assert_eq!(res.elements, 6);
            // The buttons got their USS width via var(): 300 logical px × scale.
            let play = res.boxes.iter().find(|b| b.element == "Button#play").unwrap();
            assert!((play.rect[2] - 300.0 * res.scale).abs() < 1.0, "{} {:?}", res.name, play.rect);
            // centred horizontally
            let cx = play.rect[0] + play.rect[2] / 2.0;
            assert!((cx - res.width as f32 / 2.0).abs() < 2.0, "{} cx={cx}", res.name);
        }
        let k4 = &r.per_resolution[1];
        assert!((k4.scale - 2.0).abs() < 1e-3);
        assert!(r.hardcoded_positions.is_empty());
        assert!(r.pass);
    }

    #[test]
    fn absolute_overlap_and_hardcoded_px_detected() {
        let dir = tempfile::tempdir().unwrap();
        let ux = dir.path().join("hud.uxml");
        std::fs::write(
            &ux,
            r#"<ui:UXML xmlns:ui="UnityEngine.UIElements">
  <ui:VisualElement name="hud" style="flex-grow: 1;">
    <ui:Label name="health" text="HP 100" style="position: absolute; left: 100px; top: 100px; width: 200px; height: 50px;" />
    <ui:Label name="ammo" text="Ammo 30" style="position: absolute; left: 150px; top: 120px; width: 200px; height: 50px;" />
    <ui:VisualElement name="flash" class="overlay" style="position: absolute; left: 0; top: 0; right: 0; bottom: 0;" />
    <ui:Label name="wide" text="This label is absurdly long and never wraps at all because nowrap" style="white-space: nowrap; width: 100px; position: absolute; left: 600px; top: 600px;" />
    <ui:Label name="edge" text="X" style="position: absolute; left: 1900px; top: 10px; width: 100px; height: 20px;" />
  </ui:VisualElement>
</ui:UXML>"#,
        )
        .unwrap();
        let opts = MatrixOptions {
            resolutions: vec![Resolution::new("1080p", 1920, 1080)],
            scale_mode: ScaleMode::ConstantPixelSize { scale: 1.0 },
            out_dir: Some(dir.path().join("png")),
            safe_zone_pct: 5.0,
        };
        let r = render_matrix(&ux, &opts).unwrap();
        let res = &r.per_resolution[0];
        assert!(!r.pass);
        assert_eq!(res.overlaps.len(), 1, "{:?}", res.overlaps);
        let o = &res.overlaps[0];
        assert_eq!((o.a.as_str(), o.b.as_str()), ("Label#health", "Label#ammo"));
        assert!((o.area_px - 150.0 * 30.0).abs() < 2.0, "{}", o.area_px);
        assert!(res.text_overflow.iter().any(|t| t.element == "Label#wide"));
        assert!(res.offscreen.iter().any(|e| e.element == "Label#edge"));
        assert!(res.safe_zone_violations.iter().any(|e| e.element == "Label#edge"));
        assert!(r.hardcoded_positions.iter().any(|h| h.element == "Label#health" && h.property == "left"));
        assert!(!r.hardcoded_positions.iter().any(|h| h.element == "VisualElement#flash"));
        assert!(res.png_path.as_ref().unwrap().is_file());
    }

    #[test]
    fn uss_selectors_and_specificity() {
        let css = parse_uss(".a .b { width: 10px; } #x { width: 20px; } Button.b{width:30px}");
        assert_eq!(css.rules.len(), 3);
        assert_eq!(css.rules[1].selectors[0].specificity, (1, 0, 0));
        assert_eq!(css.rules[2].selectors[0].specificity, (0, 1, 1));
    }

    #[test]
    fn scale_modes() {
        let m = ScaleMode::default();
        assert!((m.scale_for(1920, 1080) - 1.0).abs() < 1e-5);
        assert!((m.scale_for(3840, 2160) - 2.0).abs() < 1e-5);
        assert!(m.scale_for(2560, 1080) > 1.0);
        assert_eq!(ScaleMode::ConstantPixelSize { scale: 1.5 }.scale_for(10, 10), 1.5);
    }

    #[test]
    fn templates_are_expanded() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("card.uxml"),
            r#"<ui:UXML xmlns:ui="UnityEngine.UIElements"><ui:Label name="card-title" text="Card"/></ui:UXML>"#,
        )
        .unwrap();
        let main = dir.path().join("main.uxml");
        std::fs::write(
            &main,
            r#"<ui:UXML xmlns:ui="UnityEngine.UIElements">
<ui:Template name="Card" src="card.uxml"/>
<ui:Instance template="Card" name="c1"><AttributeOverrides element-name="card-title" text="X"/></ui:Instance>
</ui:UXML>"#,
        )
        .unwrap();
        let doc = parse_document(&main).unwrap();
        assert_eq!(doc.elements.len(), 2, "{:?}", doc.elements);
        assert_eq!(doc.elements[0].tag, "TemplateContainer");
        assert_eq!(doc.elements[1].name.as_deref(), Some("card-title"));
        assert_eq!(doc.elements[1].parent, Some(0));
    }
}
