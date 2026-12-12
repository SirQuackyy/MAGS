//! Node/edge graph view shared by the Narrative (ink knots), Progression (quests, areas,
//! items) and Enemy AI (behaviour trees) tabs: studio-core's deterministic layered layout, nodes
//! as gpui divs coloured by their worst finding — or by their live status when the kind ends in
//! ` · running` / ` · success` / ` · failure` (the behaviour-tree debugger) — edges as bezier
//! strokes on a canvas (weak edges dimmer).

use super::StudioApp;
use crate::widgets::theme::*;
use gpui::{canvas, div, point, prelude::*, px, rgb, Bounds, Context, PathBuilder, Pixels, SharedString};
use studio_core::narrative::graph::{layout, Graph, Severity};

const W: f32 = 150.0;
const H: f32 = 36.0;
const GX: f32 = 46.0;
const GY: f32 = 10.0;
/// One edge to draw: from, to (node top-left corners), weak, highlighted.
type Segment = ((f32, f32), (f32, f32), bool, bool);

/// Larger graphs are cut (the findings list still covers everything).
pub const MAX_NODES: usize = 400;

fn severity_color(s: Option<Severity>) -> u32 {
    match s {
        Some(Severity::Error) => ERR,
        Some(Severity::Warning) => WARN,
        Some(Severity::Info) => ACCENT,
        None => BORDER,
    }
}

/// Live debugger status encoded in the node kind (`action · running`).
fn live_color(kind: &str) -> Option<u32> {
    let (_, status) = kind.rsplit_once(" · ")?;
    match status {
        "running" => Some(WARN),
        "success" => Some(OK),
        "failure" => Some(ERR),
        _ => None,
    }
}

fn kind_color(kind: &str) -> u32 {
    let kind = kind.split(" · ").next().unwrap_or(kind);
    match kind {
        "selector" | "sequence" | "parallel" | "utility" => ACCENT,
        "inverter" | "succeeder" | "repeater" | "cooldown" => 0xcba6f7,
        "condition" => WARN,
        "action" => OK,
        "root" | "area" => OK,
        "knot" | "quest" => ACCENT,
        "stitch" | "item" => MUTED,
        "function" | "flag" => 0xcba6f7,
        "ability" => WARN,
        // Animator tab
        "state" => ACCENT,
        "entry" | "exit" => OK,
        "any" => 0xcba6f7,
        k if k.starts_with("blend") => WARN,
        // UI flow screens
        "start" => OK,
        "screen" => ACCENT,
        "modal" => 0xcba6f7,
        "hud" => WARN,
        _ => MUTED,
    }
}

/// Render `g`. `selected` gets an accent outline; clicking a node calls `pick(app, node_id)`.
pub fn graph_view(
    id: &'static str,
    g: &Graph,
    height: f32,
    selected: Option<&str>,
    pick: impl Fn(&mut StudioApp, String) + Clone + 'static,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let mut g = g.clone();
    let truncated = g.nodes.len().saturating_sub(MAX_NODES);
    if truncated > 0 {
        g.nodes.truncate(MAX_NODES);
        let keep: std::collections::BTreeSet<String> = g.nodes.iter().map(|n| n.id.clone()).collect();
        g.edges.retain(|e| keep.contains(&e.from) && keep.contains(&e.to));
    }
    let pos = layout(&g);
    let xy = |id: &str| pos.get(id).map(|p| (12.0 + p.layer as f32 * (W + GX), 12.0 + p.row as f32 * (H + GY)));
    let max_x = pos.values().map(|p| p.layer).max().unwrap_or(0) as f32 * (W + GX) + W + 24.0;
    let max_y = pos.values().map(|p| p.row).max().unwrap_or(0) as f32 * (H + GY) + H + 24.0;
    let edges: Vec<Segment> = g
        .edges
        .iter()
        .filter_map(|e| {
            let (a, b) = (xy(&e.from)?, xy(&e.to)?);
            let hot = selected.is_some_and(|s| s == e.from || s == e.to);
            Some((a, b, e.weak, hot))
        })
        .collect();
    let selected = selected.map(str::to_owned);
    div()
        .id(id)
        .h(px(height))
        .w_full()
        .overflow_scroll()
        .bg(rgb(BG))
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .relative()
                .w(px(max_x.max(400.)))
                .h(px(max_y.max(120.)))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds: Bounds<Pixels>, _, window, _| {
                            for ((fx, fy), (tx, ty), weak, hot) in &edges {
                                // forward edges leave on the right; back edges (cycles, loops) arc from the left
                                let back = tx <= fx;
                                let a = point(bounds.origin.x + px(if back { *fx } else { fx + W }), bounds.origin.y + px(fy + H / 2.0));
                                let b = point(bounds.origin.x + px(if back { tx + W } else { *tx }), bounds.origin.y + px(ty + H / 2.0));
                                let bend = if back { -GX } else { GX / 2.0 };
                                let mut pb = PathBuilder::stroke(px(if *hot { 2.0 } else { 1.3 }));
                                pb.move_to(a);
                                pb.cubic_bezier_to(b, point(a.x + px(bend), a.y), point(b.x - px(bend), b.y));
                                if let Ok(path) = pb.build() {
                                    window.paint_path(path, rgb(if *hot { ACCENT } else if *weak { PANEL2 } else { BORDER }));
                                }
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .children(g.nodes.iter().enumerate().map(|(ix, n)| {
                    let (x, y) = xy(&n.id).unwrap_or((0.0, 0.0));
                    let is_sel = selected.as_deref() == Some(n.id.as_str());
                    let nid = n.id.clone();
                    let pick = pick.clone();
                    div()
                        .id(SharedString::from(format!("{id}-n{ix}")))
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(W))
                        .h(px(H))
                        .px_1()
                        .rounded_md()
                        .bg(rgb(if is_sel { PANEL } else { PANEL2 }))
                        .border_1()
                        .border_color(rgb(if is_sel { ACCENT } else { live_color(&n.kind).unwrap_or_else(|| severity_color(n.severity)) }))
                        .when(live_color(&n.kind).is_some() && !is_sel, |d| d.border_2())
                        .cursor_pointer()
                        .child(div().text_xs().text_color(rgb(kind_color(&n.kind))).child(n.kind.clone()))
                        .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(n.label.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            pick(this, nid.clone());
                            cx.notify();
                        }))
                }))
                .when(truncated > 0, |d| {
                    d.child(div().absolute().left(px(12.)).top(px(max_y)).text_xs().text_color(rgb(MUTED)).child(format!("… {truncated} more node(s) not drawn")))
                }),
        )
}
