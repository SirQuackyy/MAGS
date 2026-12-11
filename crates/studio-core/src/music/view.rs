//! View-model helpers for the Music tab (pure functions, unit-tested — the gpui view only
//! draws what these return): lane/grid geometry, waveform resampling, range bars, the state
//! graph and human labels.

use super::{mix, timing, Cue, Issue, Layer, Level, MusicProject, Target, ANY};
use crate::narrative::graph::{Graph, Severity};
use std::collections::BTreeMap;

/// Waveform columns drawn per bar (lanes stay readable from 1 to ~32 bars).
pub fn cols_per_bar(bars: u32) -> usize {
    match bars {
        0..=4 => 16,
        5..=8 => 10,
        9..=16 => 6,
        17..=32 => 3,
        _ => 1,
    }
}

/// Bar labels of the ruler: every bar up to 16 bars, then every 2nd/4th.
pub fn ruler_labels(bars: u32) -> Vec<Option<String>> {
    let every = match bars {
        0..=16 => 1,
        17..=32 => 2,
        33..=64 => 4,
        _ => 8,
    };
    (0..bars).map(|b| (b % every == 0).then(|| (b + 1).to_string())).collect()
}

/// Resample peak pairs (min, max) to `cols` column heights 0..1 (max |amplitude| per column).
pub fn resample_peaks(peaks: &[(f32, f32)], cols: usize) -> Vec<f32> {
    if cols == 0 {
        return vec![];
    }
    if peaks.is_empty() {
        return vec![0.0; cols];
    }
    (0..cols)
        .map(|c| {
            let a = c * peaks.len() / cols;
            let b = (((c + 1) * peaks.len()).div_ceil(cols)).max(a + 1).min(peaks.len());
            peaks[a..b].iter().map(|(lo, hi)| lo.abs().max(hi.abs())).fold(0.0f32, f32::max).min(1.0)
        })
        .collect()
}

/// Column of the playhead for a position (seconds into the cue).
pub fn playhead_col(pos_s: f64, cue_len_s: f64, cols: usize) -> Option<usize> {
    if cue_len_s <= 0.0 || cols == 0 || pos_s < 0.0 {
        return None;
    }
    let f = (pos_s % cue_len_s) / cue_len_s;
    Some(((f * cols as f64) as usize).min(cols - 1))
}

/// Clickable slider: cell `i` of `n` ↔ value 0..1 (cell centres; first = 0, last = 1).
pub fn cell_value(i: usize, n: usize) -> f32 {
    if n <= 1 {
        0.0
    } else {
        (i.min(n - 1) as f32 / (n - 1) as f32 * 100.0).round() / 100.0
    }
}

pub fn value_cell(v: f32, n: usize) -> usize {
    if n <= 1 {
        0
    } else {
        ((v.clamp(0.0, 1.0) * (n - 1) as f32).round() as usize).min(n - 1)
    }
}

/// Fractions 0..1 of the intensity axis for a layer's range bar: fade-in, full, fade-out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeBar {
    pub fade_in: (f32, f32),
    pub full: (f32, f32),
    pub fade_out: (f32, f32),
}

pub fn range_bar(l: &Layer) -> RangeBar {
    let (min, max) = (l.min.clamp(0.0, 1.0), l.max.clamp(0.0, 1.0).max(l.min.clamp(0.0, 1.0)));
    let f = l.fade.max(0.0);
    let fi = if min <= 0.0 { (0.0, 0.0) } else { ((min - f).max(0.0), min) };
    let fo = if max >= 1.0 { (1.0, 1.0) } else { (max, (max + f).min(1.0)) };
    RangeBar { fade_in: fi, full: (min, max), fade_out: fo }
}

/// Segments to draw left→right as (width fraction, kind): 0 = empty, 1 = fading, 2 = full.
pub fn range_segments(l: &Layer) -> Vec<(f32, u8)> {
    let r = range_bar(l);
    let pts = [(0.0, r.fade_in.0, 0u8), (r.fade_in.0, r.fade_in.1, 1), (r.full.0, r.full.1, 2), (r.fade_out.0, r.fade_out.1, 1), (r.fade_out.1, 1.0, 0)];
    pts.iter().filter(|(a, b, _)| b - a > 1e-4).map(|(a, b, k)| (b - a, *k)).collect()
}

pub fn fmt_duration(s: f64) -> String {
    if s < 60.0 {
        format!("{s:.1} s")
    } else {
        let m = (s / 60.0).floor();
        format!("{}:{:04.1}", m as u32, s - m * 60.0)
    }
}

/// "100 BPM · 4/4 · 16 bars (38.4 s) · D minor · loops"
pub fn cue_subtitle(c: &Cue) -> String {
    let mut parts = vec![format!("{} BPM", super::fmt_num(c.bpm)), format!("{}/4", c.beats_per_bar), format!("{} bars ({})", c.bars, fmt_duration(c.length_s()))];
    if !c.key.is_empty() {
        parts.push(c.key.clone());
    }
    parts.push(if c.looped { "loops".into() } else { "plays once".into() });
    parts.join(" · ")
}

pub fn intensity_word(x: f32) -> &'static str {
    match x {
        x if x < 0.2 => "calm",
        x if x < 0.45 => "building",
        x if x < 0.75 => "intense",
        _ => "full power",
    }
}

/// "At 0.65 (intense) you hear: drums, bass, lead"
pub fn hearing_line(cue: &Cue, params: &BTreeMap<String, f32>) -> String {
    let x = params.get(super::INTENSITY).copied().unwrap_or(0.0);
    let heard = mix::audible_layers(cue, params);
    if heard.is_empty() {
        format!("At {x:.2} ({}) nothing plays — lower a layer's start or raise the intensity", intensity_word(x))
    } else {
        format!("At {x:.2} ({}) you hear: {}", intensity_word(x), heard.join(", "))
    }
}

/// "Drums — audible from 0.30 to 1.00, fades over 0.10 (smooth)"
pub fn layer_range_text(l: &Layer) -> String {
    let follows = if l.param == super::INTENSITY { String::new() } else { format!(" of {}", l.param) };
    let fade = if l.fade > 0.0 { format!(", fades over {:.2} ({})", l.fade, l.curve.label().to_lowercase()) } else { ", switches on/off instantly".into() };
    if l.min <= 0.0 && l.max >= 1.0 {
        format!("always audible{follows}")
    } else {
        format!("audible from {:.2} to {:.2}{follows}{fade}", l.min, l.max)
    }
}

/// Lane colour by instrument role (theme-compatible pastel accents).
pub fn role_color(role: &str) -> u32 {
    match role {
        "drums" | "percussion" => 0xf38ba8,
        "bass" => 0xfab387,
        "pads" | "chords" => 0x89b4fa,
        "melody" | "lead" => 0xa6e3a1,
        "fx" => 0xcba6f7,
        _ => 0x94e2d5,
    }
}

// ------------------------------------------------------------------ issues

pub fn issues_for<'a>(issues: &'a [Issue], t: &Target) -> Vec<&'a Issue> {
    issues.iter().filter(|i| &i.target == t).collect()
}

/// Issues about a cue or any of its layers.
pub fn cue_issues<'a>(issues: &'a [Issue], cue: &str) -> Vec<&'a Issue> {
    issues.iter().filter(|i| matches!(&i.target, Target::Cue(c) if c == cue) || matches!(&i.target, Target::Layer(c, _) if c == cue)).collect()
}

pub fn worst(issues: &[&Issue]) -> Option<Level> {
    issues.iter().map(|i| i.level).min()
}

/// Headline for the project ("Ready to build into Unity" / "2 problems to fix before building").
pub fn headline(issues: &[Issue]) -> (String, Level) {
    let e = issues.iter().filter(|i| i.level == Level::Error).count();
    let w = issues.iter().filter(|i| i.level == Level::Warning).count();
    match (e, w) {
        (0, 0) => ("Ready to build into Unity".into(), Level::Info),
        (0, w) => (format!("Can be built — {w} thing{} to look at", if w == 1 { "" } else { "s" }), Level::Warning),
        (e, _) => (format!("{e} problem{} to fix before building", if e == 1 { "" } else { "s" }), Level::Error),
    }
}

// ------------------------------------------------------------------ state graph

pub const ANY_NODE: &str = "*any";

/// States as nodes (the starting state is the root), rules as labelled edges; `*` rules come
/// from/go to an "any state" node.
pub fn state_graph(p: &MusicProject, issues: &[Issue]) -> Graph {
    let mut g = Graph::default();
    if p.transitions.iter().any(|t| t.from == ANY || t.to == ANY) {
        g.add_node(ANY_NODE, "any state", "flag");
    }
    let mut order: Vec<&super::MusicState> = p.states.iter().collect();
    order.sort_by_key(|s| s.id != p.default_state);
    for s in order {
        let kind = if s.id == p.default_state { "root" } else { "knot" };
        let label = format!("{} · {}", s.id, p.cue(&s.cue).map(|c| c.display().to_owned()).unwrap_or_else(|| "?".into()));
        g.add_node(&s.id, label, kind);
        let mine = issues_for(issues, &super::Target::State(s.id.clone()));
        if let Some(n) = g.nodes.iter_mut().find(|n| n.id == s.id) {
            n.severity = worst(&mine).map(level_severity);
        }
    }
    for t in &p.transitions {
        let node = |id: &str| if id == ANY { ANY_NODE.to_owned() } else { id.to_owned() };
        let (a, b) = (node(&t.from), node(&t.to));
        if g.nodes.iter().any(|n| n.id == a) && g.nodes.iter().any(|n| n.id == b) {
            g.edges.push(crate::narrative::graph::Edge { from: a, to: b, label: timing::describe(t), weak: t.from == ANY || t.to == ANY });
        }
    }
    g
}

pub fn level_severity(l: Level) -> Severity {
    match l {
        Level::Error => Severity::Error,
        Level::Warning => Severity::Warning,
        Level::Info => Severity::Info,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{template, validate, Template};
    use super::*;

    #[test]
    fn grid_geometry() {
        assert_eq!(cols_per_bar(8) * 8, 80);
        let r = ruler_labels(20);
        assert_eq!(r.len(), 20);
        assert_eq!(r[0].as_deref(), Some("1"));
        assert_eq!(r[1], None);
        assert_eq!(r[2].as_deref(), Some("3"));
        assert_eq!(playhead_col(0.0, 10.0, 100), Some(0));
        assert_eq!(playhead_col(5.0, 10.0, 100), Some(50));
        assert_eq!(playhead_col(19.99, 10.0, 100), Some(99), "wraps and clamps");
        assert_eq!(playhead_col(1.0, 0.0, 100), None);
    }

    #[test]
    fn peaks_resample() {
        let peaks: Vec<(f32, f32)> = (0..400).map(|i| (-(i as f32) / 400.0, i as f32 / 800.0)).collect();
        let c = resample_peaks(&peaks, 4);
        assert_eq!(c.len(), 4);
        assert!(c.windows(2).all(|w| w[0] <= w[1]));
        assert!((c[3] - 399.0 / 400.0).abs() < 1e-6);
        assert_eq!(resample_peaks(&[(0.0, 0.5)], 3), vec![0.5, 0.5, 0.5], "fewer peaks than columns");
        assert_eq!(resample_peaks(&[], 2), vec![0.0, 0.0]);
    }

    #[test]
    fn slider_cells_round_trip() {
        for i in 0..21 {
            assert_eq!(value_cell(cell_value(i, 21), 21), i);
        }
        assert_eq!(cell_value(10, 21), 0.5);
        assert_eq!(value_cell(2.0, 21), 20);
    }

    #[test]
    fn range_bars() {
        let mut l = Layer::new("drums", "drums", 0.3, 0.8);
        l.fade = 0.1;
        let segs = range_segments(&l);
        let total: f32 = segs.iter().map(|s| s.0).sum();
        assert!((total - 1.0).abs() < 1e-5);
        assert_eq!(segs.iter().map(|s| s.1).collect::<Vec<_>>(), vec![0, 1, 2, 1, 0]);
        let full = Layer::new("pads", "pads", 0.0, 1.0);
        assert_eq!(range_segments(&full), vec![(1.0, 2)]);
        assert_eq!(layer_range_text(&full), "always audible");
        assert!(layer_range_text(&l).contains("from 0.30 to 0.80, fades over 0.10 (smooth)"));
    }

    #[test]
    fn labels() {
        let p = template(Template::Action, "M");
        assert_eq!(cue_subtitle(&p.cues[0]), "100 BPM · 4/4 · 16 bars (38.4 s) · loops");
        assert_eq!(fmt_duration(65.0), "1:05.0");
        let params = mix::param_values(&p, 0.65, &BTreeMap::new());
        assert_eq!(hearing_line(&p.cues[1], &params), "At 0.65 (intense) you hear: bass, drums, lead");
        let (h, lvl) = headline(&validate(&p, None));
        assert_eq!(lvl, Level::Warning, "{h}");
        assert!(h.starts_with("Can be built"));
    }

    #[test]
    fn graph_has_states_rules_and_any_node() {
        let mut p = template(Template::Action, "M");
        p.states[1].cue = "nope".into();
        let issues = validate(&p, None);
        let g = state_graph(&p, &issues);
        assert_eq!(g.nodes[0].id, ANY_NODE);
        assert_eq!(g.nodes[1].id, "explore", "starting state first");
        assert_eq!(g.nodes[1].kind, "root");
        assert_eq!(g.nodes.iter().find(|n| n.id == "tension").unwrap().severity, Some(Severity::Error));
        let e = g.edges.iter().find(|e| e.to == "combat").unwrap();
        assert_eq!(e.from, ANY_NODE);
        assert!(e.weak && e.label.contains("stinger alert"));
        assert_eq!(g.edges.len(), p.transitions.len());
    }
}
