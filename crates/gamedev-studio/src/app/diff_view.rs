//! Visual diff review (before "Merge into my project" / "Apply" / "Open PR"):
//! side-by-side or unified hunks with intra-line word highlights, C# syntax colours,
//! foldable hunks and expandable unchanged regions; semantic scene/prefab/material
//! summaries; before/after image heat-maps, model turntables and audio
//! waveform/loudness; per-file "Open in editor" and confirm-then-"Revert file".

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{canvas, div, fill, img, point, prelude::*, px, rgb, rgba, Bounds, Context, HighlightStyle, Pixels, RenderImage, SharedString, Stateful, StyledText};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::events::{Level, StudioEvent};
use studio_core::review_diff::{self as rd, DiffLine, FileKind, FileReview, Gap, KindGroup, LineKind, ReviewDiff, Tok, YamlSummary};

/// Rows rendered per file before the view asks you to open the file instead.
const MAX_ROWS: usize = 3_000;
const YAW: [f32; 4] = [30.0, 120.0, 210.0, 300.0];

const ADD_BG: u32 = 0x1d3325;
const DEL_BG: u32 = 0x3b1f27;
const ADD_WORD: u32 = 0x2f6b40;
const DEL_WORD: u32 = 0x80303f;

pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// Decoded media for one file (built on a worker thread, turned into GPU images on the UI thread).
enum AssetData {
    Image { old: Option<image::RgbaImage>, new: Option<image::RgbaImage>, heat: Option<image::RgbaImage>, stats: String },
    Model { old: [Option<image::RgbaImage>; YAW.len()], new: [Option<image::RgbaImage>; YAW.len()], old_stats: String, new_stats: String },
    Audio { old: Option<(Vec<(f32, f32)>, String)>, new: Option<(Vec<(f32, f32)>, String)> },
}

pub enum AssetView {
    Image { old: Option<Arc<RenderImage>>, new: Option<Arc<RenderImage>>, heat: Option<Arc<RenderImage>>, stats: String },
    Model { old: [Option<Arc<RenderImage>>; YAW.len()], new: [Option<Arc<RenderImage>>; YAW.len()], old_stats: String, new_stats: String },
    Audio { old: Option<(Vec<(f32, f32)>, String)>, new: Option<(Vec<(f32, f32)>, String)> },
}

// Reopening the same idea must never reuse a worker's generation.
fn next_review_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub struct ReviewUi {
    pub idea: String,
    title: String,
    quick: bool,
    pub(super) full_width: bool,
    pub(super) upgrade: bool,
    owner: std::sync::Weak<studio_core::engine::Studio>,
    confirm_discard: bool,
    discard_error: Option<String>,
    /// Bumped on every (re)load so late worker results for an older diff are dropped.
    generation: u64,
    diff: Load<Arc<ReviewDiff>>,
    target: Option<Result<studio_core::engine::CheckedMerge, String>>,
    inspected_run: Option<receipts::Selection>,
    previous_compile: Option<studio_core::engine::QuickCompileHistory>,
    #[cfg(all(debug_assertions, feature = "quick-compile-lab"))]
    active_probe: Option<receipts::active::Probe>,
    #[cfg(debug_assertions)]
    receipt_sample: Option<receipts::sample::Sample>,
    #[cfg(debug_assertions)]
    archived_receipt: Option<receipts::archived::Archive>,
    sel: usize,
    group: Option<KindGroup>,
    split: bool,
    folded: HashSet<(usize, usize)>,
    expanded: HashSet<(usize, usize)>,
    raw_yaml: HashSet<usize>,
    full: HashMap<usize, Load<Arc<Vec<String>>>>,
    assets: HashMap<usize, Load<AssetView>>,
    image_mode: image_compare::Mode,
    model_view: model_compare::View,
    rotation: rotation_compare::View,
    confirm_revert: Option<String>,
    merge_error: Option<String>,
    busy: bool,
    pub(super) applying: bool,
    previewing: bool,
    loading_stage: &'static str,
    rechecking: bool,
    retryable: bool,
    /// Files can be reverted until the feature is merged into your project.
    can_revert: bool,
    /// A blocked workflow previews the candidate ref without allowing changes.
    inspect_candidate: bool,
    /// Read-only review of an arbitrary `(base, head)` commit pair (an agent turn from the
    /// timeline) instead of an idea's integration branch: no merge / revert buttons.
    range: Option<(String, String)>,
}

#[cfg(debug_assertions)]
impl ReviewUi {
    pub(super) fn lab_state(&self) -> serde_json::Value {
        let diff = match &self.diff { Load::Ready(d) => Some(d), _ => None };
        let image = self.assets.get(&self.sel).and_then(|a| match a {
            Load::Ready(AssetView::Image{stats,..})=>Some(stats),
            _=>None,
        });
        serde_json::json!({
            "scene":diff.and_then(|d| d.files.get(self.sel)).and_then(|f|f.yaml.as_ref()),
            "raw":self.raw_yaml.contains(&self.sel), "axes":self.rotation.lab_state(),
            "model":self.assets.get(&self.sel).and_then(|a|match a {
                Load::Ready(AssetView::Model{old,new,old_stats,new_stats}) => Some(serde_json::json!({
                    "view":self.model_view.trace(old,new),"old":old_stats,"new":new_stats
                })),_=>None,
            }),
            "image":image,"mode":format!("{:?}",self.image_mode),
            "id":self.idea,"generation":self.generation,"wide":self.full_width,"previewing":self.previewing,"busy":self.busy || self.rechecking || diff.is_none(),
            "quick":self.quick,"discard":self.confirm_discard,"discard_error":self.discard_error,"confirm":self.confirm_revert,"retry":self.retryable,
            "available":matches!(self.target,Some(Ok(_))),
            "head":diff.map(|d| &d.head), "base":diff.map(|d| &d.base),
            "inspectedRun":self.inspected_run.as_ref().map(|selection| selection.index),
            "receiptSample":self.receipt_sample.as_ref().map(|sample| sample.trace(self)),
            "runChecks":self.target.as_ref().and_then(|t| t.as_ref().ok()).map(|t| t.checks.iter()
                .map(|r| serde_json::json!({"head":t.head,"stage":r.stage,"result":r.result,"log":r.log_sha256}))
                .collect::<Vec<_>>()),
            "destination":self.target.as_ref().and_then(|t| t.as_ref().ok()).map(|t|
                serde_json::json!({"branch": t.branch,"base":t.base,"head":t.head,"checked":t.checked_ms})),
            // A bounded label only. Real merge errors may contain local paths or plugin diagnostics.
            "notice":self.target.as_ref().and_then(|t| t.as_ref().err()).map(|reason| {
                let note = blocker::describe(reason, &self.diff);
                serde_json::json!({"label": note.label,
                    "limit":note.text.contains("Assets/_Project/Scripts/Limit.cs"),
                    "recheck":note.text.to_lowercase().contains("recheck"),
                    "raw":note.text.contains("branch(es)") || note.text.contains("project-base")})
            }),
            "failure":self.target.as_ref().and_then(|t| t.as_ref().err()).map(|reason| {
                if reason.contains("target or integration revision is unchecked") { "moved" }
                else if reason.contains("conflicts:") && reason.contains("project-base") { "conflict" }
                else if reason.contains("Save changes in the candidate checkout") { "dirty" }
                else { "other" }
            }),
            "files":diff.map(|d|d.files.iter().map(|f|&f.path).collect::<Vec<_>>()),
        })
    }
}

fn measure_review(_app: &StudioApp, _name: &'static str, button: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
    #[cfg(debug_assertions)]
    if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-recheck") {
        let targets = _app.editor.lab_targets.clone();
        return button.relative().child(canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                #[cfg(feature = "quick-compile-lab")]
                if std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("active-quick")
                    && (bounds.size.width <= px(8.) || bounds.size.height <= px(8.)
                        || !window.content_mask().bounds.contains(&bounds.center())) { return; }
                let _ = window;
                targets.borrow_mut().insert(_name, bounds);
            },
        ).absolute().top_0().left_0().size_full());
    }
    button
}

fn to_render_image(mut img: image::RgbaImage) -> Arc<RenderImage> {
    for p in img.pixels_mut() {
        p.0.swap(0, 2); // gpui expects BGRA
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

impl AssetData {
    fn into_view(self) -> AssetView {
        match self {
            AssetData::Image { old, new, heat, stats } => AssetView::Image { old: old.map(to_render_image), new: new.map(to_render_image), heat: heat.map(to_render_image), stats },
            AssetData::Model { old, new, old_stats, new_stats } => AssetView::Model { old: old.map(|shot| shot.map(to_render_image)), new: new.map(|shot| shot.map(to_render_image)), old_stats, new_stats },
            AssetData::Audio { old, new } => AssetView::Audio { old, new },
        }
    }
}

mod snapshot;
mod apply;
mod first_look;
mod blocker;
mod receipts;
#[cfg(debug_assertions)]
pub(in crate::app) use receipts::archived::replay as replay_verified_receipt;

fn load_asset(root: &Path, checkout: Option<PathBuf>, base: &str, head: &str, f: &FileReview) -> Result<AssetData, String> {
    let old = snapshot::load(root, base, f.old_path.as_deref().unwrap_or(&f.path), f.old_oid.as_deref(), None, f.kind)
        .map_err(|e| format!("Before · {e:#}"))?;
    let new = snapshot::load(root, head, &f.path, f.new_oid.as_deref(), checkout.as_deref(), f.kind)
        .map_err(|e| format!("After · {e:#}"))?;
    match f.kind {
        FileKind::Texture => {
            let dec = |b: &Option<snapshot::Snapshot>| b.as_ref().map(|s| studio_media::image_diff::decode(&s.bytes)).transpose();
            let o = dec(&old).map_err(|e| format!("Cannot decode the previous image · {e}"))?;
            let n = dec(&new).map_err(|e| format!("Cannot decode the proposed image · {e}"))?;
            let (heat, stats) = match (&o, &n) {
                (Some(a), Some(b)) => {
                    let d = studio_media::image_diff::compare(a, b, 2);
                    (Some(d.heatmap), d.stats.describe())
                }
                (None, Some(b)) => (None, format!("new image {}×{}", b.width(), b.height())),
                (Some(a), None) => (None, format!("removed image {}×{}", a.width(), a.height())),
                (None, None) => (None, String::new()),
            };
            Ok(AssetData::Image { old: o, new: n, heat, stats })
        }
        FileKind::Model => {
            let mut previewer = studio_mesh::render::Previewer::new(true);
            let mut side = |snapshot: &Option<snapshot::Snapshot>| -> ([Option<image::RgbaImage>; YAW.len()], String) {
                let Some(snapshot) = snapshot else { return (YAW.map(|_| None), "—".into()) };
                match studio_mesh::scene::load_scene(&snapshot.path) {
                    Ok(scene) => {
                        let Some((min,max)) = studio_mesh::anim::pose_bounds(&scene, &studio_mesh::anim::rest_pose(&scene)) else {
                            return (YAW.map(|_| None), "No geometry".into());
                        };
                        let Some(dimensions) = model_compare::dimensions(scene.triangle_count(), min.to_array(), max.to_array()) else {
                            return (YAW.map(|_| None), "No visible triangle geometry or invalid bounds".into());
                        };
                        // A failed camera keeps its slot. This comparison uses
                        // the measured dimensions and no world-origin grid.
                        let shots = YAW.map(|yaw_deg| previewer.render(&scene, &studio_mesh::render::RenderParams {
                            width: 360, height: 286, yaw_deg, show_grid:false, ..Default::default()
                        }).ok());
                        let stats = format!(
                            "{} tris · {} meshes · {} materials · {} clips · {} joints{dimensions}",
                            scene.triangle_count(),
                            scene.meshes.len(),
                            scene.materials.len(),
                            scene.clips.len(),
                            scene.joint_nodes().len()
                        );
                        (shots, stats)
                    }
                    Err(e) => (YAW.map(|_| None), format!("cannot load: {e:#}")),
                }
            };
            let (o, os) = side(&old);
            let (n, ns) = side(&new);
            #[cfg(debug_assertions)]
            if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-recheck")
                && std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("model") {
                model_compare::record_pixels(&o,&n);
            }
            Ok(AssetData::Model { old: o, new: n, old_stats: os, new_stats: ns })
        }
        FileKind::Audio => {
            let side = |snapshot: &Option<snapshot::Snapshot>| -> Option<(Vec<(f32, f32)>, String)> {
                let p = &snapshot.as_ref()?.path;
                let stats = match studio_media::audio::analyze(p) {
                    Ok(s) => {
                        let db = |v: Option<f64>, unit: &str| v.map(|v| format!("{v:.1} {unit}")).unwrap_or_else(|| format!("— {unit}"));
                        format!(
                            "{:.2} s · {} Hz · {} ch · {} · peak {} · lead/trail silence {:.2}/{:.2} s",
                            s.duration_s,
                            s.sample_rate,
                            s.channels,
                            db(s.integrated_lufs, "LUFS"),
                            db(s.true_peak_dbtp, "dBTP"),
                            s.leading_silence_s,
                            s.trailing_silence_s
                        )
                    }
                    Err(e) => format!("cannot decode: {e:#}"),
                };
                Some((studio_media::audio::waveform(p, 240).unwrap_or_default(), stats))
            };
            Ok(AssetData::Audio { old: side(&old), new: side(&new) })
        }
        _ => Err("no media preview for this file".into()),
    }
}

/// Byte-range highlights for one line: syntax colours, plus a background on the
/// words that differ from the paired line.
fn line_highlights(kind: FileKind, line: &DiffLine) -> Vec<(Range<usize>, HighlightStyle)> {
    let toks = rd::syntax_tokens(kind, &line.text);
    let mut changed: Vec<Range<usize>> = vec![];
    if line.spans.iter().map(|s| s.text.len()).sum::<usize>() == line.text.len() {
        let mut at = 0;
        for s in &line.spans {
            if s.changed {
                changed.push(at..at + s.text.len());
            }
            at += s.text.len();
        }
    }
    if toks.is_empty() && changed.is_empty() {
        return vec![];
    }
    let mut cuts: Vec<usize> = toks.iter().flat_map(|(r, _)| [r.start, r.end]).chain(changed.iter().flat_map(|r| [r.start, r.end])).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let word_bg = if line.kind == LineKind::Added { ADD_WORD } else { DEL_WORD };
    let mut out = vec![];
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b || !line.text.is_char_boundary(a) || !line.text.is_char_boundary(b) {
            continue;
        }
        let tok = toks.iter().find(|(r, _)| r.start <= a && b <= r.end).map(|(_, t)| *t);
        let hot = changed.iter().any(|r| r.start <= a && b <= r.end);
        if tok.is_none() && !hot {
            continue;
        }
        let color = tok.map(|t| {
            rgb(match t {
                Tok::Keyword => 0xc792ea,
                Tok::Type => 0x7fdbca,
                Tok::String => 0xc3e88d,
                Tok::Comment => 0x7f848e,
                Tok::Number => 0xf78c6c,
                Tok::Attribute => 0xffcb6b,
                Tok::Plain => TEXT,
            })
            .into()
        });
        out.push((a..b, HighlightStyle { color, background_color: hot.then(|| rgb(word_bg).into()), ..Default::default() }));
    }
    out
}

/// Tabs → single spaces (keeps byte offsets of the highlights valid).
fn display_text(t: &str) -> String {
    t.replace('\t', " ")
}

fn code_text(kind: FileKind, line: &DiffLine) -> StyledText {
    let text = display_text(&line.text);
    let hl = line_highlights(kind, line);
    let t = StyledText::new(SharedString::from(if text.is_empty() { " ".to_owned() } else { text }));
    if hl.is_empty() {
        t
    } else {
        t.with_highlights(hl)
    }
}

fn num_cell(n: Option<u32>) -> gpui::Div {
    div().w(px(40.)).flex_none().text_right().pr_1().text_color(rgb(MUTED)).child(n.map(|n| n.to_string()).unwrap_or_default())
}

fn line_bg(k: LineKind) -> Option<u32> {
    match k {
        LineKind::Added => Some(ADD_BG),
        LineKind::Removed => Some(DEL_BG),
        LineKind::Context => None,
    }
}

pub(super) fn unified_row(kind: FileKind, l: &DiffLine) -> gpui::Div {
    let marker = match l.kind {
        LineKind::Added => "+",
        LineKind::Removed => "−",
        LineKind::Context => " ",
    };
    div()
        .flex()
        .w_full()
        .when_some(line_bg(l.kind), |d, c| d.bg(rgb(c)))
        .child(num_cell(l.old_no))
        .child(num_cell(l.new_no))
        .child(div().w(px(14.)).flex_none().text_color(rgb(if l.kind == LineKind::Added { OK } else { ERR })).child(marker))
        .child(div().flex_1().min_w_0().text_color(rgb(TEXT)).child(code_text(kind, l)))
}

fn half_cell(kind: FileKind, l: Option<&DiffLine>, old: bool) -> gpui::Div {
    let cell = div().flex().flex_1().min_w_0().w_0();
    match l {
        None => cell.bg(rgb(PANEL)),
        Some(l) => cell
            .when_some(line_bg(l.kind), |d, c| d.bg(rgb(c)))
            .child(num_cell(if old { l.old_no } else { l.new_no }))
            .child(div().flex_1().min_w_0().text_color(rgb(TEXT)).child(code_text(kind, l))),
    }
}

pub(super) fn split_row(kind: FileKind, a: Option<&DiffLine>, b: Option<&DiffLine>) -> gpui::Div {
    div().flex().w_full().gap(px(2.)).child(half_cell(kind, a, true)).child(half_cell(kind, b, false))
}

mod rotation_compare;

fn yaml_panel(app: &StudioApp, rv: &ReviewUi, y: &YamlSummary, cx: &mut Context<StudioApp>) -> gpui::Div {
    let mut d = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(BG)).text_xs().child(div().text_color(rgb(ACCENT)).child(y.headline()));
    if y.is_empty() {
        return d.child(div().text_color(rgb(MUTED)).child("No object or property changes (formatting / ordering only)."));
    }
    for (i, r) in y.rotations.iter().take(100).enumerate() {
        d = d.child(div().flex().flex_col().gap_1().rounded_md().bg(rgb(PANEL)).p_2()
            .child(div().text_color(rgb(TEXT)).child(r.object.clone()))
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(div().text_color(rgb(MUTED)).child(r.property.clone()))
                .child(div().text_color(rgb(TEXT)).child(r.old.clone().unwrap_or_default()))
                .child(div().text_color(rgb(MUTED)).child("→"))
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(OK)).child(r.new.clone().unwrap_or_default())))
            .when_some(y.rotation_pairs.get(i), |panel, pair| panel.child(rotation_compare::render(app,rv,i,*pair,cx))));
    }
    for a in y.added.iter().take(100) {
        d = d.child(div().text_color(rgb(OK)).child(format!("+ {a}")));
    }
    for r in y.removed.iter().take(100) {
        d = d.child(div().text_color(rgb(ERR)).child(format!("− {r}")));
    }
    let mut last: Option<&str> = None;
    for (index,c) in y.changed.iter().take(400).enumerate() {
        if last != Some(c.object.as_str()) {
            d = d.child(div().mt_1().text_color(rgb(TEXT)).child(c.object.clone()));
            last = Some(c.object.as_str());
        }
        d = d.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .pl_3()
                .font_family(MONO)
                .child(div().id(("review-property",index)).text_color(rgb(MUTED))
                    .tooltip(crate::app::perf::tip(c.property.clone()))
                    .child(c.property.rsplit_once(":m_LocalRotation.")
                        .and_then(|(_,end)|end.strip_suffix("].value"))
                        .filter(|axis| matches!(*axis,"x"|"y"|"z"|"w"))
                        .map(|axis|format!("Quaternion {}",axis.to_uppercase()))
                        .unwrap_or_else(||c.property.clone())))
                .child(div().text_color(rgb(ERR)).child(c.old.clone().unwrap_or_else(|| "∅".into())))
                .child(div().text_color(rgb(MUTED)).child("→"))
                .child(div().text_color(rgb(OK)).child(c.new.clone().unwrap_or_else(|| "∅".into()))),
        );
    }
    if y.truncated || y.changed.len() > 400 {
        d = d.child(div().text_color(rgb(MUTED)).child("… more changes not shown"));
    }
    d
}

fn waveform(wf: Vec<(f32, f32)>, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            window.paint_quad(fill(bounds, rgb(BG)));
            let n = wf.len().max(1) as f32;
            let mid = bounds.origin.y + bounds.size.height / 2.0;
            let half = bounds.size.height / 2.0;
            let w = bounds.size.width / n;
            for (i, (lo, hi)) in wf.iter().enumerate() {
                let x = bounds.origin.x + w * i as f32;
                let top = mid - half * hi.clamp(0.0, 1.0);
                let bottom = mid - half * lo.clamp(-1.0, 0.0);
                window.paint_quad(fill(Bounds::new(point(x, top), gpui::size((w - px(0.5)).max(px(1.)), (bottom - top).max(px(1.)))), rgb(color)));
            }
        },
    )
    .w_full()
    .h(px(90.))
}

mod image_compare;
mod model_compare;

fn asset_panel(app: &StudioApp, rv: &ReviewUi, v: &AssetView, cx: &mut Context<StudioApp>) -> gpui::Div {
    match v {
        AssetView::Image {..} => image_compare::render(app,rv,v,cx),
        AssetView::Model {..} => model_compare::render(app,rv,v,cx),
        AssetView::Audio { old, new } => {
            let side = |label: &str, s: &Option<(Vec<(f32, f32)>, String)>, color: u32| {
                let d = div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(label.to_owned()));
                match s {
                    Some((wf, stats)) => d.child(waveform(wf.clone(), color)).child(div().text_xs().text_color(rgb(TEXT)).child(stats.clone())),
                    None => d.child(div().text_xs().text_color(rgb(MUTED)).child("—")),
                }
            };
            div().flex().flex_col().gap_2().child(side("Before", old, MUTED)).child(side("After", new, OK))
        }
    }
}

/// "🔍 Review changes" for the selected idea (feature card and Quick Edit card).
pub(super) fn review_button(cx: &mut Context<StudioApp>) -> Stateful<gpui::Div> {
    review_button_with_label("Review changes", cx)
}

pub(super) fn review_button_with_label(
    label: &'static str,
    cx: &mut Context<StudioApp>,
) -> Stateful<gpui::Div> {
    button("review-diff", label, ACCENT).on_click(cx.listener(|this, _, _, cx| {
        if let Some(idea) = this.model.selected_idea.clone() {
            this.open_diff_review(idea, cx);
        }
    }))
}

impl ReviewUi {
    fn is_receipt_archive(&self) -> bool {
        #[cfg(debug_assertions)]
        if self.archived_receipt.is_some() { return true; }
        false
    }
}

impl StudioApp {
    pub(super) fn open_diff_review(&mut self, idea: String, cx: &mut Context<Self>) {
        if self.diff_review.as_ref().is_some_and(|r|r.applying) {return;}
        let v = self.model.ideas.get(&idea);
        let title = v.and_then(|v| v.blueprint.as_ref().map(|b| b.title.clone())).filter(|t| !t.is_empty()).unwrap_or_else(|| idea.clone());
        let quick = self.backend.studio().is_some_and(|s| s.is_quick_edit(&idea));
        let inspect_candidate = v.and_then(|v| v.merge.as_ref()).is_some_and(|(_, ok)| !ok);
        let can_revert = !inspect_candidate && v.is_some_and(|v| v.merged_commit.is_none() && v.merge_revert.is_none() && !v.discarded);
        self.diff_review = Some(ReviewUi {
            idea,
            title,
            quick,
            generation: 0,
            diff: Load::Loading,
            target: None,
            inspected_run: None,
            previous_compile: None,
            #[cfg(all(debug_assertions, feature = "quick-compile-lab"))]
            active_probe: None,
            #[cfg(debug_assertions)]
            receipt_sample: None,
            #[cfg(debug_assertions)]
            archived_receipt: None,
            sel: 0,
            group: None,
            split: !self.editor_visible(),
            full_width: false,
            upgrade: false,
            owner: self.backend.studio().map(|s| Arc::downgrade(&s)).unwrap_or_default(),
            confirm_discard: false,
            discard_error: None,
            folded: HashSet::new(),
            expanded: HashSet::new(),
            raw_yaml: HashSet::new(),
            full: HashMap::new(),
            assets: HashMap::new(),
            image_mode: Default::default(),
            model_view: Default::default(),
            rotation: Default::default(),
            confirm_revert: None,
            merge_error: None,
            busy: false,
            applying: false,
            previewing: false,
            loading_stage: "Comparing files and scene changes…",
            rechecking: false,
            retryable: false,
            can_revert,
            inspect_candidate,
            range: None,
        });
        self.reload_diff_review(cx);
        cx.notify();
    }

    /// Review `base..head` read-only (e.g. what one agent turn changed). `key` identifies the
    /// review for late worker results; it is not an idea id.
    pub(super) fn open_range_review(&mut self, key: String, title: String, base: String, head: String, cx: &mut Context<Self>) {
        if self.diff_review.as_ref().is_some_and(|r|r.applying) {return;}
        self.prepare_range_review(key, title, base, head);
        self.reload_diff_review(cx);
        cx.notify();
    }

    fn prepare_range_review(&mut self, key: String, title: String, base: String, head: String) {
        self.diff_review = Some(ReviewUi {
            idea: key,
            title,
            quick: false,
            generation: 0,
            diff: Load::Loading,
            target: None,
            inspected_run: None,
            previous_compile: None,
            #[cfg(all(debug_assertions, feature = "quick-compile-lab"))]
            active_probe: None,
            #[cfg(debug_assertions)]
            receipt_sample: None,
            #[cfg(debug_assertions)]
            archived_receipt: None,
            sel: 0,
            group: None,
            split: !self.editor_visible(),
            full_width: false,
            upgrade: false,
            owner: self.backend.studio().map(|s| Arc::downgrade(&s)).unwrap_or_default(),
            confirm_discard: false,
            discard_error: None,
            folded: HashSet::new(),
            expanded: HashSet::new(),
            raw_yaml: HashSet::new(),
            full: HashMap::new(),
            assets: HashMap::new(),
            image_mode: Default::default(),
            model_view: Default::default(),
            rotation: Default::default(),
            confirm_revert: None,
            merge_error: None,
            busy: false,
            applying: false,
            previewing: false,
            loading_stage: "Comparing files and scene changes…",
            rechecking: false,
            retryable: false,
            can_revert: false,
            inspect_candidate: false,
            range: Some((base, head)),
        });
    }

    /// Run `work` on a blocking worker; `apply` runs on the UI thread if the review it
    /// was started for is still open (same idea and generation).
    fn review_task<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        apply: impl FnOnce(&mut ReviewUi, Result<T, String>) + 'static,
    ) {
        let Some(rv) = self.diff_review.as_ref() else { return };
        let (idea, generation) = (rv.idea.clone(), rv.generation);
        let owner = rv.owner.clone();
        let h = self.backend.rt.spawn_blocking(work);
        cx.spawn(async move |this, cx| {
            let r = h.await.unwrap_or_else(|e| Err(format!("worker failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) { return; }
                if let Some(rv) = app.diff_review.as_mut().filter(|r| r.idea == idea && r.generation == generation && owner.ptr_eq(&r.owner)) {
                    apply(rv, r);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn reload_diff_review(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(rv)) = (self.backend.studio(), self.diff_review.as_mut()) else { return };
        if rv.busy || rv.rechecking || !rv.owner.ptr_eq(&Arc::downgrade(&s)) { return; }
        rv.generation = next_review_generation();
        rv.retryable = false;
        rv.confirm_discard = false;
        rv.discard_error = None;
        rv.confirm_revert = None;
        rv.raw_yaml.clear();
        rv.diff = Load::Loading;
        rv.target = None;
        rv.previous_compile = None;
        rv.inspected_run = None;
        rv.merge_error = None;
        rv.full.clear();
        rv.image_mode = Default::default();
        rv.model_view = Default::default();
        rv.rotation = Default::default();
        rv.assets.clear();
        rv.folded.clear();
        rv.expanded.clear();
        let idea = rv.idea.clone();
        let range = rv.range.clone();
        let generation = rv.generation;
        let inspect_candidate = rv.inspect_candidate;
        let quick_preview = rv.quick && range.is_none() && !inspect_candidate;
        let owner = rv.owner.clone();
        rv.loading_stage = if range.is_some() || quick_preview { "Comparing files and scene changes…" } else { "Checking the reviewed commit and verification records…" };
        let (progress, mut changes) = tokio::sync::mpsc::channel::<first_look::Progress>(3);
        cx.spawn(async move |this, cx| {
            while let Some(update) = changes.recv().await {
                let active = this.update(cx, |app, cx| {
                    if !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) { return false; }
                    let Some(r) = app.diff_review.as_mut().filter(|r| r.generation == generation
                        && owner.ptr_eq(&r.owner) && (matches!(r.diff, Load::Loading) || r.previewing)) else {return false};
                    if let Some(diff) = update.preview {
                        if !r.quick || r.busy || r.target.is_some() || r.range.is_some() { return false; }
                        r.sel = r.sel.min(diff.files.len().saturating_sub(1));
                        r.diff = Load::Ready(diff);
                        r.previewing = true;
                        r.busy = true;
                    }
                    r.loading_stage = update.label;
                    cx.notify();
                    true
                });
                if !matches!(active, Ok(true)) {break;}
            }
        }).detach();
        self.review_task(
            cx,
            move || {
                let (diff, target, history) = match range {
                    Some((base, head)) => (rd::review_diff(&s.paths.root, &base, &head, &rd::GuidIndex::lazy(&s.paths.root)), None, None),
                    None if inspect_candidate => {
                        let branch = studio_core::worktree::candidate_branch(&idea);
                        let diff = rd::review_diff(&s.paths.root, "HEAD", &branch, &rd::GuidIndex::lazy(&s.paths.root));
                        let reason = s.checked_merge_target(&idea).err().map(|err| err.to_string())
                            .unwrap_or_else(|| "Refresh to review the newly checked integration.".into());
                        (diff, Some(Err(reason)), None)
                    }
                    None => {
                        // Do not wait for hashing the complete Editor binary to read a patch.
                        // Keep both independent proof checks around the authoritative diff.
                        let preview = quick_preview.then(|| s.review_diff(&idea).ok().map(Arc::new)).flatten();
                        if let Some(diff) = preview.as_ref() {
                            let _ = progress.try_send(first_look::Progress {
                                label: "Verifying the revision and compiler evidence…",
                                preview: Some(diff.clone()),
                            });
                            #[cfg(debug_assertions)]
                            if first_look::observe_preview() {
                                // Only the disconnected replay delays this blocking worker.
                                std::thread::sleep(std::time::Duration::from_millis(1350));
                            }
                        }
                        let before = s.checked_merge_review(&idea).ok();
                        let _ = progress.try_send(first_look::Progress { label: "Comparing files and scene changes…", preview: None });
                        let diff = s.review_diff(&idea);
                        let _ = progress.try_send(first_look::Progress { label: "Rechecking the branch and compiler evidence…", preview: None });
                        let target = s.checked_merge_target(&idea).map_err(|e| e.to_string()).and_then(|target| {
                            if before.as_ref().map(|(checked, _)| checked) == Some(&target)
                                && diff.as_ref().is_ok_and(|d| d.head == target.head && d.base == target.base) {
                                Ok(target)
                            } else {
                                Err("The project changed while loading. Refresh the review.".to_owned())
                            }
                        });
                        let history = before.filter(|_| target.is_ok()).and_then(|(_, history)| history);
                        if let Ok(checked) = &diff {
                            first_look::same_diff(preview.as_deref(), checked)?;
                        }
                        (diff, Some(target), history)
                    }
                };
                let retryable = matches!(&target, Some(Err(_))) && s.can_recheck_finished_merge(&idea).is_ok();
                diff.map(|diff| (Arc::new(diff), target, retryable, history)).map_err(|e| format!("{e:#}"))
            },
            |rv, r| {
                if rv.previewing {
                    rv.busy = false;
                    rv.previewing = false;
                }
                rv.diff = match r {
                    Ok((d, target, retryable, history)) => {
                        rv.previous_compile = history;
                        rv.target = target;
                        rv.retryable = retryable;
                        rv.sel = rv.sel.min(d.files.len().saturating_sub(1));
                        Load::Ready(d)
                    }
                    Err(e) => Load::Failed(e),
                }
            },
        );
    }

    fn recheck_review(&mut self, generation: u64, cx: &mut Context<Self>) {
        let (Some(studio), Some(rv)) = (self.backend.studio(), self.diff_review.as_mut()) else { return };
        if !rv.owner.ptr_eq(&Arc::downgrade(&studio)) || rv.confirm_discard || rv.generation != generation || !rv.retryable || rv.busy || rv.rechecking
            || rv.range.is_some() || !matches!(rv.target, Some(Err(_))) {
            return;
        }
        rv.rechecking = true;
        rv.confirm_revert = None;
        let idea = rv.idea.clone();
        let bound = Arc::downgrade(&studio);
        let task = self.backend.rt.spawn(async move {
            studio
                .check_finished_merge_from_review(&idea)
                .await
                .map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await.unwrap_or_else(|e| Err(format!("Checks interrupted · {e}")));
            let _ = this.update(cx, |app, cx| {
                let Some(rv) = app.diff_review.as_mut().filter(|rv| rv.generation == generation) else { return };
                if !app.backend.studio().is_some_and(|s| bound.ptr_eq(&Arc::downgrade(&s))) { return; }
                rv.rechecking = false;
                match outcome {
                    Ok(()) => app.reload_diff_review(cx),
                    Err(reason) => rv.target = Some(Err(reason)),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn review_ready(&self) -> Option<Arc<ReviewDiff>> {
        match &self.diff_review.as_ref()?.diff {
            Load::Ready(d) => Some(d.clone()),
            _ => None,
        }
    }

    /// Select a file (or re-check the current one) and start loading its media preview.
    fn select_review_file(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        let (Some(s), Some(d)) = (self.backend.studio(), self.review_ready()) else { return };
        let Some(rv) = self.diff_review.as_mut() else { return };
        if let Some(i) = i {
            rv.confirm_discard = false;
            rv.image_mode = Default::default();
            rv.model_view = Default::default();
            rv.rotation = Default::default();
            rv.sel = i;
            rv.confirm_revert = None;
        }
        let i = rv.sel;
        let Some(f) = d.files.get(i).cloned() else { return };
        if !f.kind.is_media() || rv.assets.contains_key(&i) {
            return;
        }
        rv.assets.insert(i, Load::Loading);
        let root = s.paths.root.clone();
        let checkout = (rv.range.is_none() && !rv.inspect_candidate).then(|| s.worktrees.path_for(&format!("integration-{}", rv.idea)));
        self.review_task(cx, move || load_asset(&root, checkout, &d.base, &d.head, &f), move |rv, r| {
            rv.assets.insert(i, match r {
                Ok(a) => Load::Ready(a.into_view()),
                Err(e) => Load::Failed(e),
            });
        });
    }

    fn expand_gap(&mut self, fi: usize, gi: usize, cx: &mut Context<Self>) {
        let (Some(s), Some(d)) = (self.backend.studio(), self.review_ready()) else { return };
        let Some(rv) = self.diff_review.as_mut() else { return };
        if !rv.expanded.insert((fi, gi)) {
            rv.expanded.remove(&(fi, gi));
            return;
        }
        if rv.full.contains_key(&fi) {
            return;
        }
        let Some(oid) = d.files.get(fi).and_then(|f| f.new_oid.clone().or_else(|| f.old_oid.clone())) else { return };
        rv.full.insert(fi, Load::Loading);
        let root = s.paths.root.clone();
        self.review_task(cx, move || rd::blob_lines(&root, &oid).map(Arc::new).map_err(|e| format!("{e:#}")), move |rv, r| {
            rv.full.insert(fi, match r {
                Ok(l) => Load::Ready(l),
                Err(e) => Load::Failed(e),
            });
        });
    }

    fn revert_review_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(rv) = self.diff_review.as_mut() else { return };
        if !rv.owner.ptr_eq(&Arc::downgrade(&s)) || rv.confirm_discard || !rv.can_revert || rv.busy || rv.rechecking || rv.range.is_some()
            || rv.confirm_revert.as_deref() != Some(path.as_str()) { return; }
        let Some(Ok(target)) = rv.target.clone() else { return };
        let generation = rv.generation;
        rv.busy = true;
        rv.confirm_revert = None;
        let (idea, quick) = (rv.idea.clone(), rv.quick);
        let tx = self.backend.tx.clone();
        let entity = cx.entity().downgrade();
        let h = self.backend.rt.spawn_blocking(move || s.review_revert_checked_file(&idea, &path, &target).map(|r| (idea, path, r)));
        cx.spawn(async move |_, cx| {
            let r = h.await;
            let _ = entity.update(cx, |app, cx| {
                let current = app.diff_review.as_mut().filter(|rv| rv.generation == generation);
                let still_open = current.is_some();
                if let Some(rv) = current { rv.busy = false; }
                match r {
                    Ok(Ok((idea, path, (commit, diff)))) => {
                        let _ = tx.try_send(StudioEvent::log(Level::Info, "review", format!("reverted {path} on {idea} ({}) — it will not be merged", &commit[..8.min(commit.len())])));
                        let _ = tx.try_send(StudioEvent::DiffReady { idea, quick, diff });
                        if still_open { app.reload_diff_review(cx); }
                    }
                    Ok(Err(e)) => {
                        if still_open { app.reload_diff_review(cx); }
                        let _ = tx.try_send(StudioEvent::log(Level::Error, "review", format!("{e:#}")));
                    }
                    Err(e) => {
                        let _ = tx.try_send(StudioEvent::log(Level::Error, "review", format!("revert failed: {e}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_review_file(&self, path: &str, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(rv) = self.diff_review.as_ref() else { return };
        let in_feature = s.worktrees.path_for(&format!("integration-{}", rv.idea)).join(path);
        let target = if in_feature.is_file() { in_feature } else { s.paths.root.join(path) };
        if target.is_file() {
            cx.open_with_system(&target);
        } else {
            self.backend.log(Level::Warn, "review", format!("{} is not checked out (deleted in this feature, or the integration worktree was removed)", target.display()));
        }
    }

    fn review_file_list(&self, d: &ReviewDiff, rv: &ReviewUi, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let chip_btn = |id: &str, label: String, on: bool| button(SharedString::from(id.to_owned()), label, if on { ACCENT } else { MUTED });
        let mut filters = div().flex().flex_wrap().gap_1().child(chip_btn("rv-g-all", format!("All {}", d.files.len()), rv.group.is_none()).on_click(cx.listener(|this, _, _, cx| {
            if let Some(r) = this.diff_review.as_mut() {
                r.group = None;
            }
            cx.notify();
        })));
        for g in KindGroup::ALL {
            let n = d.count(g);
            if n == 0 {
                continue;
            }
            filters = filters.child(chip_btn(&format!("rv-g-{g:?}"), format!("{} {n}", g.label()), rv.group == Some(g)).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(r) = this.diff_review.as_mut() {
                    r.group = Some(g);
                }
                cx.notify();
            })));
        }
        div()
            .id("rv-files")
            .when(!compact, |d| d.w(px(290.)))
            .when(compact, |d| d.w_full().max_h(px(119.)))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .pr_1()
            .overflow_y_scroll()
            .child(filters)
            .children(d.files.iter().enumerate().filter(|(_, f)| rv.group.is_none_or(|g| f.kind.group() == g)).map(|(i, f)| {
                let c = match f.status.as_str() {
                    "added" => OK,
                    "deleted" => ERR,
                    "renamed" => WARN,
                    _ => ACCENT,
                };
                let stat = if f.kind.is_media() || f.binary {
                    f.kind.label().to_owned()
                } else if let Some(y) = f.yaml.as_ref() {
                    format!("{} edits", y.added.len() + y.removed.len() + y.changed.len())
                } else {
                    format!("+{} −{}", f.insertions, f.deletions)
                };
                let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_owned();
                let dir = f.path.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
                div()
                    .id(SharedString::from(format!("rv-f-{i}")))
                    .flex()
                    .flex_col()
                    .px_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == rv.sel, |d| d.bg(rgb(PANEL2)).border_1().border_color(rgb(ACCENT)))
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_review_file(Some(i), cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .text_xs()
                            .child(div().w(px(8.)).h(px(8.)).flex_none().rounded_full().bg(rgb(c)))
                            .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT)).child(name))
                            .child(div().flex_none().text_color(rgb(MUTED)).child(stat)),
                    )
                    .child(div().pl_3().text_xs().truncate().text_color(rgb(MUTED)).child(dir))
            }))
    }

    fn review_hunks(&self, fi: usize, f: &FileReview, rv: &ReviewUi, cx: &mut Context<Self>) -> gpui::Div {
        let mut out = div().flex().flex_col().font_family(MONO).text_xs().rounded_md().bg(rgb(BG)).overflow_hidden();
        let full = match rv.full.get(&fi) {
            Some(Load::Ready(l)) => Some(l.clone()),
            _ => None,
        };
        let mut rows = 0usize;
        let gap_row = |gi: usize, g: Gap, open: bool, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("rv-gap-{fi}-{gi}")))
                .px_2()
                .py(px(1.))
                .bg(rgb(PANEL))
                .text_color(rgb(ACCENT))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(PANEL2)))
                .child(if open { format!("▴ hide {} unchanged lines", g.len) } else { format!("⋯ {} unchanged lines (lines {}–{}) — click to expand", g.len, g.new_start, g.new_start + g.len - 1) })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.expand_gap(fi, gi, cx);
                    cx.notify();
                }))
        };
        for hi in 0..=f.hunks.len() {
            if rows >= MAX_ROWS {
                break;
            }
            if let Some(g) = f.gap_before(hi) {
                let open = rv.expanded.contains(&(fi, hi));
                out = out.child(gap_row(hi, g, open, cx));
                if open {
                    match &full {
                        Some(lines) => {
                            for k in 0..g.len {
                                let text = lines.get((g.new_start + k - 1) as usize).cloned().unwrap_or_default();
                                let l = DiffLine { kind: LineKind::Context, old_no: Some(g.old_start + k), new_no: Some(g.new_start + k), text, spans: vec![] };
                                out = out.child(if rv.split { split_row(f.kind, Some(&l), Some(&l)) } else { unified_row(f.kind, &l) });
                                rows += 1;
                            }
                        }
                        None => out = out.child(div().px_2().text_color(rgb(MUTED)).child("loading…")),
                    }
                }
            }
            let Some(h) = f.hunks.get(hi) else { break };
            let folded = rv.folded.contains(&(fi, hi));
            out = out.child(
                div()
                    .id(SharedString::from(format!("rv-h-{fi}-{hi}")))
                    .flex()
                    .gap_2()
                    .px_2()
                    .py(px(1.))
                    .bg(rgb(PANEL2))
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .child(if folded { "▸" } else { "▾" })
                    .child(format!("@@ −{},{} +{},{} @@", h.old_start, h.old_lines, h.new_start, h.new_lines))
                    .child(div().text_color(rgb(ACCENT)).truncate().child(h.header.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(r) = this.diff_review.as_mut() {
                            if !r.folded.remove(&(fi, hi)) {
                                r.folded.insert((fi, hi));
                            }
                        }
                        cx.notify();
                    })),
            );
            if folded {
                continue;
            }
            if rv.split {
                for (a, b) in h.side_by_side() {
                    out = out.child(split_row(f.kind, a.map(|i| &h.lines[i]), b.map(|i| &h.lines[i])));
                    rows += 1;
                }
            } else {
                for l in &h.lines {
                    out = out.child(unified_row(f.kind, l));
                    rows += 1;
                }
            }
        }
        if rows >= MAX_ROWS || f.truncated {
            out = out.child(div().px_2().py_1().text_color(rgb(WARN)).child("Diff truncated — open the file to see the rest."));
        }
        out
    }

    fn review_file_detail(&self, fi: usize, f: &FileReview, rv: &ReviewUi, decision_open: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let path = f.path.clone();
        let confirm = decision_open && rv.confirm_revert.as_deref() == Some(f.path.as_str());
        let size = |b: Option<u64>| b.map(|b| if b >= 1 << 20 { format!("{:.1} MB", b as f64 / 1048576.0) } else { format!("{:.1} KB", b as f64 / 1024.0) }).unwrap_or_else(|| "—".into());
        let p2 = path.clone();
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(chip(f.status.to_uppercase(), match f.status.as_str() {
                "added" => OK,
                "deleted" => ERR,
                _ => ACCENT,
            }))
            .child(chip(f.kind.label(), MUTED))
            .when(f.lfs, |d| d.child(chip("LFS", WARN)))
            .child(div().id("rv-current-file").flex_1().min_w_0().truncate().text_sm().text_color(rgb(TEXT))
                .tooltip(crate::app::perf::tip(f.display_path())).child(if f.kind.is_media() {
                    f.path.rsplit('/').next().unwrap_or(&f.path).to_owned()
                } else { f.display_path() }))
            .when(f.binary || f.kind.is_media(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} → {}", size(f.old_size), size(f.new_size)))))
            .when(f.status != "deleted" && !rv.is_receipt_archive() && !rv.inspect_candidate, |d| {
                d.child(button("rv-open", "Open in editor", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.open_review_file(&p2, cx))))
            })
            .when(decision_open && rv.can_revert && !rv.confirm_discard && !confirm && !rv.busy && !rv.rechecking && matches!(&rv.target, Some(Ok(_))), |d| {
                let p = path.clone();
                d.child(measure_review(self, "rv-revert", button("rv-revert", "↶ Revert file", WARN)).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(r) = this.diff_review.as_mut() {
                        r.confirm_revert = Some(p.clone());
                    }
                    cx.notify();
                })))
            })
            .when(rv.busy && !rv.applying && !rv.previewing, |d| d.child(chip("reverting…", WARN)));
        let partner = if f.path.ends_with(".meta") { f.path.trim_end_matches(".meta").to_owned() } else { format!("{}.meta", f.path) };
        let with_meta = self.review_ready().is_some_and(|d| d.files.iter().any(|x| x.path == partner));
        let confirm_row = confirm.then(|| {
            let p = path.clone();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(WARN))
                .child(div().text_xs().text_color(rgb(WARN)).child(format!(
                    "Revert {}{} on the feature branch? It goes back to how it is in your project; the feature keeps its other changes. (One commit — the feature's history keeps the old version.)",
                    f.path,
                    if with_meta { " and its .meta" } else { "" }
                )))
                .child(measure_review(self, "rv-revert-yes", primary("rv-revert-yes", "Yes, revert", WARN)).on_click(cx.listener(move |this, _, _, cx| {
                    this.revert_review_file(p.clone(), cx);
                    cx.notify();
                })))
                .child(button("rv-revert-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(r) = this.diff_review.as_mut() {
                        r.confirm_revert = None;
                    }
                    cx.notify();
                })))
        });
        let mut body = div().flex().flex_col().gap_2();
        let selectable = f.yaml.is_some() && !f.hunks.is_empty()
            && !matches!(f.kind, FileKind::Meta | FileKind::Material);
        let raw = selectable && rv.raw_yaml.contains(&fi);
        if let Some(y) = &f.yaml {
            // Place both views at the same scroll position, even for large prefab changes.
            // An old painted control cannot toggle a different file or a refreshed candidate.
            let title = if raw { "RAW YAML DIFF" } else if f.kind == FileKind::Meta {
                "IMPORT SETTINGS"
            } else {
                "WHAT CHANGED"
            };
            let generation = rv.generation;
            let heading = div().flex().flex_wrap().items_center().gap_2().child(section(title))
                .when(selectable, |d| {
                    let label = if raw { "Show object changes" } else { "Show raw YAML diff" };
                    d.child(measure_review(self, "rv-raw", button("rv-raw", label, ACCENT))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(r) = this.diff_review.as_mut() else { return };
                            if r.generation != generation || r.sel != fi || r.raw_yaml.contains(&fi) != raw {
                                return;
                            }
                            if raw {
                                r.raw_yaml.remove(&fi);
                            } else {
                                r.raw_yaml.insert(fi);
                            }
                            cx.notify();
                        })))
                });
            body = body.child(heading);
            if !raw {
                body = body.child(yaml_panel(self, rv, y, cx));
            }
        }
        if f.kind.is_media() {
            body = body.child(section("PREVIEW")).child(match rv.assets.get(&fi) {
                Some(Load::Ready(v)) => asset_panel(self,rv,v,cx),
                Some(Load::Failed(e)) => div().text_xs().text_color(rgb(WARN)).child(e.clone()),
                _ => div().text_xs().text_color(rgb(MUTED)).child("rendering preview…"),
            });
        }
        let show_text = !f.hunks.is_empty() && (!selectable || raw);
        if show_text {
            body = body.child(self.review_hunks(fi, f, rv, cx));
        } else if f.hunks.is_empty() && !f.kind.is_media() && f.yaml.is_none() {
            body = body.child(div().text_xs().text_color(rgb(MUTED)).child(if f.binary { "Binary file — no text diff." } else { "No content changes (mode or rename only)." }));
        }
        div()
            .id("rv-detail")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .child(header)
            .children(confirm_row)
            .child(body)
    }

    /// A menu action only opens the decision. Confirm against the visible revision.
    pub(super) fn review_quick_discard(&mut self, idea: String, cx: &mut Context<Self>) {
        if self.diff_review.as_ref().is_some_and(|r|r.applying) {return;}
        let Some(studio) = self.backend.studio() else { return };
        if !studio.is_quick_edit(&idea) {
            self.backend.log(Level::Warn, "quick-edit", "Select a Quick Edit to discard.".to_string());
            return;
        }
        self.open_diff_review(idea, cx);
        if let Some(r) = &mut self.diff_review { r.confirm_discard = true; }
    }

    fn confirm_quick_discard(&mut self, generation: u64, cx: &mut Context<Self>) {
        let (Some(studio),Some(r)) = (self.backend.studio(), self.diff_review.as_mut()) else { return };
        if r.generation != generation || !r.quick || !r.confirm_discard || r.busy || r.rechecking
            || r.range.is_some() || !r.owner.ptr_eq(&Arc::downgrade(&studio)) { return; }
        let Load::Ready(diff) = &r.diff else { return };
        let idea = r.idea.clone();
        r.confirm_discard = false;
        match studio.discard_reviewed_quick(&idea, &diff.base, &diff.head) {
            Ok(()) => {
                self.model.ideas.entry(idea).or_default().discarded = true;
                self.diff_review = None;
            }
            Err(e) => {
                r.discard_error = Some(format!("{e:#}"));
                r.target = None;
                r.inspected_run = None;
                r.retryable = false;
            }
        }
        cx.notify();
    }

    pub(super) fn cancel_diff_review(&mut self, cx: &mut Context<Self>) {
        if self.diff_review.as_ref().is_some_and(|r|r.applying) { return; }
        if let Some(r) = &mut self.diff_review {
            if !std::mem::take(&mut r.confirm_discard) && r.confirm_revert.take().is_none() && r.inspected_run.take().is_none() {
                self.diff_review = None;
            }
            cx.notify();
        }
    }

    /// The same review occupies the editor tool dock or a full-width overlay.
    pub(super) fn diff_review_overlay(&mut self, docked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        if self.diff_review.as_ref().is_some_and(|r| !self.backend.studio().is_some_and(|s| r.owner.ptr_eq(&Arc::downgrade(&s)))) {
            self.diff_review = None;
            cx.notify();
            return div();
        }
        // the first file's media preview starts once the diff has arrived
        self.select_review_file(None, cx);
        let Some(rv) = self.diff_review.as_ref() else { return div() };
        let merged = self.model.ideas.get(&rv.idea).is_some_and(|v| v.merged_commit.is_some());
        let reverted = self.model.ideas.get(&rv.idea).is_some_and(|v| v.merge_revert.is_some());
        let discarded = self.model.ideas.get(&rv.idea).is_some_and(|v| v.discarded);
        let decision_open = !merged && !reverted && !discarded && !rv.inspect_candidate;
        let headline = match &rv.diff {
            Load::Ready(d) => d.headline(),
            Load::Loading => "loading…".into(),
            Load::Failed(_) => "could not load the diff".into(),
        };
        let split = rv.split;
        let code_selected = matches!(&rv.diff, Load::Ready(d) if d.files.get(rv.sel).is_some_and(|f| !f.kind.is_media() && !f.binary));
        let compact = docked && self.nav.window_width < 920.;
        let generation = rv.generation;
        #[cfg(debug_assertions)]
        let actions = rv.receipt_sample.is_none();
        #[cfg(not(debug_assertions))]
        let actions = true;
        let top = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().min_w_0().max_w_full().truncate().font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT)).child(format!("Review · {}", rv.title)))
            .when(rv.quick, |d| d.child(chip("⚡ QUICK EDIT", WARN)))
            .child(div().text_xs().text_color(rgb(MUTED)).child(headline))
            .child(div().flex_1())
            .when(self.editor_visible(), |d| d.child(measure_review(self, "rv-size",
                button("rv-size", if docked { "Full width" } else { "Beside Scene" }, ACCENT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(r) = this.diff_review.as_mut().filter(|r| r.generation == generation) {
                        r.full_width = !r.full_width;
                        r.confirm_discard = false;
                        r.confirm_revert = None;
                    }
                    cx.notify();
                }))))
            .when(code_selected, |d| d.child(button("rv-split", if split { "Unified" } else { "Side-by-side" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                if let Some(r) = this.diff_review.as_mut() {
                    r.split = !r.split;
                }
                cx.notify();
            }))))
            .when(!rv.busy && !rv.rechecking && !matches!(rv.diff, Load::Loading) && !rv.is_receipt_archive(), |d| d.child(measure_review(self,"rv-reload",button("rv-reload", "⟳ Refresh", MUTED)).on_click(cx.listener(|this, _, _, cx| {
                this.reload_diff_review(cx);
                cx.notify();
            }))))
            .when(rv.range.is_some(), |d| d.child(chip(
                if rv.is_receipt_archive() { "Quick Edit · read-only" } else { "one agent turn · read-only" }, MUTED)))
            .when(rv.inspect_candidate, |d| d.child(chip("candidate preview · read-only", MUTED)))
            .when(rv.quick && decision_open && !rv.busy && !rv.rechecking && !rv.confirm_discard
                && rv.confirm_revert.is_none() && rv.discard_error.is_none() && matches!(&rv.diff, Load::Ready(_)), |d|
                d.child(measure_review(self, "rv-discard", button("rv-discard", "Discard edit…", ERR))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(r) = this.diff_review.as_mut().filter(|r| r.generation == generation && !r.busy && !r.rechecking) {
                            r.confirm_discard = true;
                            cx.notify();
                        }
                    }))))
            .when(actions && decision_open && !rv.busy && !rv.rechecking && !rv.confirm_discard && rv.confirm_revert.is_none()
                && matches!(&rv.target, Some(Ok(_))) &&
                matches!(&rv.diff, Load::Ready(d) if !d.files.is_empty()), |d| {
                let Some(Ok(shown)) = rv.target.clone() else {return d};
                d.child(measure_review(self, "rv-merge", primary("rv-merge", if rv.quick { "✔ Apply to my project" } else { "⤵ Merge into my project" }, OK))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, w, cx| {
                        if w.is_window_active() && event.click_count() <= 1 {
                            this.apply_review(generation, shown.clone(), cx);
                        }
                    })))
            })
            .when(rv.previewing, |d| d.child(chip("Read-only preview", WARN))
                .child(div().text_xs().text_color(rgb(MUTED)).child(rv.loading_stage)))
            .when(rv.applying, |d| d.child(chip(if rv.quick { "Checking and applying edit…" } else { "Checking and merging…" }, ACCENT)))
            .when(merged, |d| d.child(chip("merged into your project", OK)))
            .when(reverted, |d| d.child(chip("Merge reverted · read-only", MUTED)))
            .when(!rv.applying, |d| d.child(measure_review(self, "rv-close", button("rv-close", "✕ Close", MUTED)).on_click(cx.listener(move |this, _, _, cx| {
                if this.diff_review.as_ref().is_some_and(|r| r.generation == generation && !r.applying) {
                    this.diff_review = None;
                    cx.notify();
                }
            }))));
        #[cfg(debug_assertions)]
        let top = top.when_some(rv.archived_receipt.as_ref(), |d, archive| d.child(archive.panel(rv, cx)));
        let body = match &rv.diff {
            Load::Loading => div().text_sm().text_color(rgb(MUTED)).child(rv.loading_stage).into_any_element(),
            Load::Failed(e) => div().text_sm().text_color(rgb(ERR)).child(e.clone()).into_any_element(),
            Load::Ready(d) if d.files.is_empty() => div().text_sm().text_color(rgb(MUTED)).child("No changes against your project.").into_any_element(),
            Load::Ready(d) => {
                let d = d.clone();
                let sel = rv.sel.min(d.files.len() - 1);
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .min_w_0()
                    .when(compact, |d| d.flex_col())
                    .child(self.review_file_list(&d, rv, compact, cx))
                    .child(self.review_file_detail(sel, &d.files[sel], rv, decision_open, cx))
                    .into_any_element()
            }
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .when(!docked, |d| d.bg(rgba(0x000000b0)).p_4())
            .occlude()
            .flex()
            .child(
                div()
                    .id("diff-review")
                    .min_w_0()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .occlude()
                    .child(top)
                    .when_some(rv.discard_error.as_ref(), |d, err| d.child(div().text_xs().text_color(rgb(ERR)).child(err.clone())))
                    .when(decision_open && rv.confirm_discard && rv.quick && !rv.busy && matches!(&rv.diff, Load::Ready(_)), |d|
                        d.child(div().flex().flex_wrap().items_center().gap_2().p_2().bg(rgb(BG)).rounded_md()
                            .child(div().text_xs().text_color(rgb(TEXT)).child("Remove this edit’s worktrees and branches? Your project stays unchanged."))
                            .child(measure_review(self, "rv-discard-no", button("rv-discard-no", "Keep edit", MUTED))
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_diff_review(cx))))
                            .child(measure_review(self, "rv-discard-yes", primary("rv-discard-yes", "Discard Quick Edit", ERR))
                                .on_click(cx.listener(move |this, _, _, cx| this.confirm_quick_discard(generation, cx))))))
                    .when(!merged && !reverted && !discarded && !rv.confirm_discard, |d| d.when_some(rv.target.as_ref(), |d, target| {
                        let row = div().flex().min_w_0().flex_wrap().items_center().gap_2().px_3().py_2().rounded_md().bg(rgb(BG)).text_xs();
                        d.child(match target {
                            Ok(t) => row
                                .child(chip("Queue checked", OK))
                                .child(div().id("review-destination").min_w_0().truncate()
                                    .tooltip(crate::app::perf::tip(format!("{} · {}", t.branch, t.base)))
                                    .text_color(rgb(TEXT)).child(format!("{}  ·  {:.10}", t.branch, t.base)))
                                .child(div().text_color(rgb(MUTED)).child("←"))
                                .child(div().id("review-candidate").tooltip(crate::app::perf::tip(t.head.clone()))
                                    .text_color(rgb(TEXT)).child(format!("Candidate  {:.10}", t.head)))
                                .child(receipts::badges(t, rv, cx))
                                .when_some(receipts::expanded(t, rv, cx), |row, panel| row.child(panel)),
                            Err(_) if rv.rechecking => row.child(chip("Checking integration…", ACCENT))
                                .child(div().text_color(rgb(MUTED)).child("The updated diff will open for review. Your project stays unchanged.")),
                            Err(reason) => {
                                let notice = blocker::describe(reason, &rv.diff);
                                row.child(chip(notice.label, WARN))
                                .child(div().id("review-blocker").min_w_0().flex_1().text_color(rgb(TEXT))
                                    .tooltip(crate::app::perf::tip(reason.clone()))
                                    .child(notice.text.into_owned()))
                                .when(actions && rv.retryable && !rv.busy && rv.range.is_none(), |d| d.child(
                                    measure_review(self, "rv-recheck", button("rv-recheck", "Recheck merge", ACCENT))
                                        .tooltip(crate::app::perf::tip("Run integration checks and refresh the diff. Applying changes is a separate step."))
                                        .on_click(cx.listener(move |this, _, _, cx| this.recheck_review(generation, cx)))))
                            },
                        })
                    }))
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::review_diff::Span;

    #[test]
    fn closed_and_reopened_reviews_cannot_accept_each_others_workers() {
        let before = next_review_generation();
        let refreshed = next_review_generation();
        let reopened = next_review_generation();
        assert_ne!(before, reopened);
        assert_ne!(refreshed, reopened);
    }

    #[test]
    fn highlights_merge_syntax_and_word_changes() {
        let text = "public float jumpHeight = 7f;";
        let (_, spans) = rd::word_diff("public float jumpHeight = 5f;", text);
        let l = DiffLine { kind: LineKind::Added, old_no: None, new_no: Some(3), text: text.into(), spans };
        let hl = line_highlights(FileKind::CSharp, &l);
        let at = |s: &str| hl.iter().find(|(r, _)| &text[r.clone()] == s).map(|(_, h)| *h);
        assert!(at("public").is_some_and(|h| h.color.is_some() && h.background_color.is_none()));
        let seven = at("7f").expect("changed number");
        assert!(seven.color.is_some() && seven.background_color.is_some());
        // ranges are ordered and non-overlapping
        assert!(hl.windows(2).all(|w| w[0].0.end <= w[1].0.start));
        // spans that do not cover the text are ignored rather than mis-highlighting
        let bad = DiffLine { kind: LineKind::Added, old_no: None, new_no: None, text: "abc".into(), spans: vec![Span { text: "x".into(), changed: true }] };
        assert!(line_highlights(FileKind::Text, &bad).is_empty());
        assert_eq!(display_text("\tx"), " x");
    }
}
