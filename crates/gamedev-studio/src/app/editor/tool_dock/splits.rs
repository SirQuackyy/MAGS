//! A dock tree divides the workspace around its existing pane owners.
use super::{tabs::TabGroup, *};
use crate::app::editor::dock_id::DockId;
use gpui::{Bounds, Div, MouseDownEvent};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::editor) enum Pane {
    Scene,
    Tool,
    Context,
    Lower,
    Extra(DockId),
}

impl Pane {
    pub(in crate::app::editor) const COUNT: usize = 4 + DockId::CAPACITY;
    const BUILT_IN: u128 = 0b1111;
    pub(in crate::app::editor) const ALL: [Self; Self::COUNT] = {
        let mut panes = [Self::Scene; Self::COUNT];
        panes[1] = Self::Tool;
        panes[2] = Self::Context;
        panes[3] = Self::Lower;
        let mut i = 4;
        while i < panes.len() {
            panes[i] = Self::Extra(DockId::at(i - 4));
            i += 1;
        }
        panes
    };

    pub(in crate::app::editor) const fn index(self) -> usize {
        match self {
            Self::Scene => 0,
            Self::Tool => 1,
            Self::Context => 2,
            Self::Lower => 3,
            Self::Extra(id) => 4 + id.index(),
        }
    }

    pub(in crate::app::editor) fn bit(self) -> u128 {
        1 << self.index()
    }

    pub(in crate::app::editor) fn present(self, placement: &Placement) -> bool {
        (Self::BUILT_IN | placement.extra_groups()) & self.bit() != 0
    }

    pub(super) fn present_in_tree(self, topology: Option<Topology>) -> bool {
        topology.and_then(Topology::decode).is_some_and(|(_, seen)| seen & self.bit() != 0)
    }

    pub(super) fn extra(self) -> bool {
        Self::BUILT_IN & self.bit() == 0
    }

    pub(in crate::app::editor) fn title(self) -> &'static str {
        match self {
            Self::Scene => "Scene",
            Self::Tool => "Tool",
            Self::Context => "Context",
            Self::Lower => "Lower",
            Self::Extra(id) => &id.names().label,
        }
    }
}

impl Serialize for Pane {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Scene => "scene",
            Self::Tool => "tool",
            Self::Context => "context",
            Self::Lower => "lower",
            Self::Extra(id) => &id.names().key,
        })
    }
}

impl<'de> Deserialize<'de> for Pane {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let key = String::deserialize(deserializer)?;
        match key.as_str() {
            "scene" => Ok(Self::Scene),
            "tool" => Ok(Self::Tool),
            "context" => Ok(Self::Context),
            "lower" => Ok(Self::Lower),
            key => DockId::from_key(key).map(Self::Extra)
                .ok_or_else(|| serde::de::Error::custom("Unknown dock pane")),
        }
    }
}

impl From<TabGroup> for Pane {
    fn from(group: TabGroup) -> Self {
        match group {
            TabGroup::Tool => Self::Tool,
            TabGroup::Context => Self::Context,
            TabGroup::Lower => Self::Lower,
            TabGroup::Extra(id) => Self::Extra(id),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::editor) enum Edge {
    Left,
    Right,
    Above,
    Below,
}

impl Edge {
    pub(in crate::app::editor) const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Above, Self::Below];

    pub(in crate::app::editor) fn title(self) -> &'static str {
        match self {
            Self::Left => "Left of",
            Self::Right => "Right of",
            Self::Above => "Above",
            Self::Below => "Below",
        }
    }

    fn split(self, pane: Branch, anchor: Branch, portion: u8) -> Branch {
        match self {
            Self::Left => Branch::split(false, portion, pane, anchor),
            Self::Right => Branch::split(false, 100 - portion, anchor, pane),
            Self::Above => Branch::split(true, portion, pane, anchor),
            Self::Below => Branch::split(true, 100 - portion, anchor, pane),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Node {
    Pane(Pane),
    Split { vertical: bool, first: u8 },
}

/// Bounded preorder storage. Both older four-pane trees and trees with extra
/// dock groups use the same JSON array of actual nodes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app::editor) struct Topology([Node; MAX_NODES], usize);
const MAX_NODES: usize = 2 * Pane::COUNT - 1;

impl Serialize for Topology {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0[..self.1].serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Topology {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Tree;
        impl<'de> serde::de::Visitor<'de> for Tree {
            type Value = Topology;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "a dock tree containing at most {MAX_NODES} nodes")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Topology, A::Error> {
                let mut nodes = [Node::Pane(Pane::Scene); MAX_NODES];
                for (index, slot) in nodes.iter_mut().enumerate() {
                    let Some(node) = seq.next_element()? else { return Ok(Topology(nodes, index)) };
                    *slot = node;
                }
                if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                    return Err(serde::de::Error::invalid_length(MAX_NODES + 1, &self));
                }
                Ok(Topology(nodes, MAX_NODES))
            }
        }
        deserializer.deserialize_seq(Tree)
    }
}

#[derive(Debug)]
pub(in crate::app::editor) enum Branch {
    Leaf(Pane),
    Split {
        vertical: bool,
        first: u8,
        index: usize,
        children: Box<[Branch; 2]>,
    },
}

impl Topology {
    fn encode(root: Branch) -> Self {
        fn write<'a>(branch: Branch, nodes: &mut impl Iterator<Item = &'a mut Node>) {
            let slot = nodes.next().expect("dock groups fit their storage");
            match branch {
                Branch::Leaf(pane) => *slot = Node::Pane(pane),
                Branch::Split { vertical, first, children, .. } => {
                    *slot = Node::Split { vertical, first };
                    for child in *children {
                        write(child, nodes);
                    }
                }
            }
        }
        let mut nodes = [Node::Pane(Pane::Scene); MAX_NODES];
        let mut remaining = nodes.iter_mut();
        write(root, &mut remaining);
        let len = MAX_NODES - remaining.len();
        Self(nodes, len)
    }

    fn decode(self) -> Option<(Branch, u128)> {
        fn read(nodes: &[Node], cursor: &mut usize, seen: &mut u128) -> Option<Branch> {
            let index = *cursor;
            *cursor += 1;
            match *nodes.get(index)? {
                Node::Pane(pane) => {
                    let bit = pane.bit();
                    if *seen & bit != 0 {
                        return None;
                    }
                    *seen |= bit;
                    Some(Branch::Leaf(pane))
                }
                Node::Split { vertical, first } if (15..=85).contains(&first) => Some(Branch::Split {
                    vertical,
                    first,
                    index,
                    children: Box::new([read(nodes, cursor, seen)?, read(nodes, cursor, seen)?]),
                }),
                _ => None,
            }
        }

        let (mut cursor, mut seen) = (0, 0);
        let root = read(&self.0[..self.1], &mut cursor, &mut seen)?;
        (cursor == self.1 && seen & Pane::BUILT_IN == Pane::BUILT_IN).then_some((root, seen))
    }

    pub(super) fn valid(self, extra: u128) -> bool {
        self.decode().is_some_and(|(_, seen)| seen == Pane::BUILT_IN | extra)
    }

    pub(in crate::app::editor) fn view(self, lower: bool) -> Option<Branch> {
        self.view_without(lower, 0)
    }

    pub(in crate::app::editor) fn view_without(self, lower: bool, hidden: u128) -> Option<Branch> {
        let (mut root, _) = self.decode()?;
        for pane in Pane::ALL {
            if hidden & pane.bit() != 0 || pane == Pane::Lower && !lower {
                root = root.remove(pane)?;
            }
        }
        Some(root)
    }

    pub(in crate::app::editor) fn move_pane(
        self, pane: Pane, anchor: Pane, edge: Edge,
    ) -> Option<Self> {
        if pane == anchor {
            return None;
        }
        let (root, seen) = self.decode()?;
        if seen & pane.bit() == 0 || seen & anchor.bit() == 0 {
            return None;
        }
        Some(Self::encode(root.remove(pane)?.insert(pane, anchor, edge)))
    }

    pub(super) fn add_group(self, group: Pane, anchor: Pane, edge: Edge) -> Option<Self> {
        let (root, seen) = self.decode()?;
        if !group.extra() || seen & group.bit() != 0 || seen & anchor.bit() == 0 {
            return None;
        }
        Some(Self::encode(root.insert(group, anchor, edge)))
    }

    pub(super) fn remove_group(self, group: Pane) -> Option<Self> {
        if !group.extra() {
            return None;
        }
        Some(Self::encode(self.decode()?.0.remove(group)?))
    }

    pub(in crate::app::editor) fn automatic(
        placement: Placement, lower_fraction: f32, under_tool: bool,
    ) -> Self {
        use Branch::Leaf;
        use Pane::{Context, Lower, Scene, Tool};
        let tool_side = if placement.leading { Edge::Left } else { Edge::Right };
        let tool_below = if placement.leading { Edge::Above } else { Edge::Below };
        let lower_percent = (lower_fraction * 100.).round().clamp(15., 55.) as u8;
        let root = if placement.below {
            let upper = tool_below.split(Leaf(Tool), Leaf(Scene), (placement.lower_fraction * 100.).round() as u8);
            Edge::Right.split(Leaf(Context), upper, 25)
        } else {
            let scene = Edge::Below.split(Leaf(Context), Leaf(Scene), 32);
            let tool = if under_tool {
                Edge::Below.split(Leaf(Lower), Leaf(Tool), lower_percent)
            } else {
                Leaf(Tool)
            };
            tool_side.split(tool, scene, (placement.side_fraction * 100.).round() as u8)
        };
        Self::encode(if under_tool && !placement.below {
            root
        } else {
            Edge::Below.split(Leaf(Lower), root, lower_percent)
        })
    }

    fn resized(mut self, index: usize, first: u8) -> Self {
        if let Some(Node::Split { first: value, .. }) = self.0.get_mut(index) {
            *value = first.clamp(15, 85);
        }
        self
    }
}

impl Branch {
    fn split(vertical: bool, first: u8, a: Self, b: Self) -> Self {
        Self::Split { vertical, first, index: 0, children: Box::new([a, b]) }
    }

    fn remove(self, pane: Pane) -> Option<Self> {
        match self {
            Self::Leaf(current) => (current != pane).then_some(self),
            Self::Split { vertical, first, index, children } => {
                let [a, b] = *children;
                match (a.remove(pane), b.remove(pane)) {
                    (Some(a), Some(b)) => Some(Self::Split { vertical, first, index, children: Box::new([a, b]) }),
                    (one, other) => one.or(other),
                }
            }
        }
    }

    fn insert(self, pane: Pane, anchor: Pane, edge: Edge) -> Self {
        match self {
            Self::Leaf(current) if current == anchor => edge.split(Self::Leaf(pane), self, 50),
            Self::Leaf(_) => self,
            Self::Split { vertical, first, children, .. } => {
                let [a, b] = *children;
                Self::split(vertical, first, a.insert(pane, anchor, edge), b.insert(pane, anchor, edge))
            }
        }
    }

    pub(in crate::app::editor) fn rectangles(&self, width: f32, height: f32) -> [Option<[f32; 4]>; Pane::COUNT] {
        fn walk(branch: &Branch, [x, y, width, height]: [f32; 4], rects: &mut [Option<[f32; 4]>; Pane::COUNT]) {
            match branch {
                Branch::Leaf(pane) => rects[pane.index()] = Some([x, y, width, height]),
                Branch::Split { vertical, first, children, .. } => {
                    let ratio = f32::from(*first) / 100.;
                    if *vertical {
                        let seam = height * ratio;
                        walk(&children[0], [x, y, width, seam], rects);
                        walk(&children[1], [x, y + seam + 5., width, height - seam - 5.], rects);
                    } else {
                        let seam = width * ratio;
                        walk(&children[0], [x, y, seam, height], rects);
                        walk(&children[1], [x + seam + 5., y, width - seam - 5., height], rects);
                    }
                }
            }
        }
        let mut rects = [None; Pane::COUNT];
        walk(self, [0., 0., width, height], &mut rects);
        rects
    }

    pub(in crate::app::editor) fn sizes(&self, width: f32, height: f32) -> [Option<(f32, f32)>; Pane::COUNT] {
        self.rectangles(width, height).map(|r| r.map(|[_, _, width, height]| (width, height)))
    }

    pub(in crate::app::editor) fn diagram(&self) -> Div {
        let width = 420.;
        let height = 180.;
        div().relative().w(px(width)).h(px(height)).children(
            Pane::ALL.into_iter().zip(self.rectangles(width, height)).filter_map(|(pane, rect)| {
                let [x, y, width, height] = rect?;
                Some(div().absolute().left(px(x)).top(px(y)).w(px(width.max(0.))).h(px(height.max(0.)))
                    .overflow_hidden().rounded_sm().bg(rgb(if pane == Pane::Scene { 0x28549b } else { 0x303b4d }))
                    .flex().items_center().justify_center().text_xs().child(pane.title()))
            }),
        )
    }

    fn minimum(&self) -> (f32, f32) {
        match self {
            Self::Leaf(Pane::Scene) => (220., 165.),
            Self::Leaf(Pane::Tool) => (260., 180.),
            Self::Leaf(Pane::Context) => (208., 140.),
            Self::Leaf(Pane::Lower) => (260., 146.),
            Self::Leaf(_) => (230., 165.),
            Self::Split { vertical, children, .. } => {
                let (aw, ah) = children[0].minimum();
                let (bw, bh) = children[1].minimum();
                if *vertical { (aw.max(bw), ah + bh + 5.) } else { (aw + bw + 5., ah.max(bh)) }
            }
        }
    }

    /// Fit the render tree to the window without rewriting the user's ratios.
    pub(in crate::app::editor) fn fit(self, width: f32, height: f32) -> Option<Self> {
        let (min_w, min_h) = self.minimum();
        if width < min_w || height < min_h {
            return None;
        }
        let Self::Split { vertical, first, index, children } = self else {
            return Some(self);
        };
        let [a, b] = *children;
        let (aw, ah) = a.minimum();
        let (bw, bh) = b.minimum();
        let (axis, left, right) = if vertical { (height, ah, bh) } else { (width, aw, bw) };
        let low = ((left / axis) * 100.).ceil() as u8;
        let high = (((axis - right - 5.) / axis) * 100.).floor() as u8;
        if low > high {
            return None;
        }
        let effective = first.clamp(low, high);
        let seam = axis * (f32::from(effective) / 100.);
        let rest = axis - seam - 5.;
        let children = if vertical {
            [a.fit(width, seam)?, b.fit(width, rest)?]
        } else {
            [a.fit(seam, height)?, b.fit(rest, height)?]
        };
        Some(Self::Split { vertical, first: effective, index, children: Box::new(children) })
    }

    pub(in crate::app::editor) fn render(
        self, panes: &mut [Option<Div>; Pane::COUNT], topology: Topology, e: &Editor, cx: &mut Context<StudioApp>,
    ) -> Div {
        match self {
            Self::Leaf(pane) => panes[pane.index()].take().unwrap_or_else(div).size_full().overflow_hidden(),
            Self::Split { vertical, first, index, children } => {
                let [a, b] = *children;
                let fraction = gpui::relative(f32::from(first) / 100.);
                let a = div().min_w_0().min_h_0().overflow_hidden().flex_none()
                    .when(vertical, |d| d.h(fraction).w_full())
                    .when(!vertical, |d| d.w(fraction).h_full())
                    .child(a.render(panes, topology, e, cx));
                let b = div().min_w_0().min_h_0().overflow_hidden().flex_1()
                    .child(b.render(panes, topology, e, cx));
                let rule = div().flex_none().bg(rgb(0x111318))
                    .when(vertical, |d| d.h(px(5.)))
                    .when(!vertical, |d| d.w(px(5.)));
                let measured: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
                let paint = measured.clone();
                let rule = rule.id(("workspace-split", index)).relative()
                    .when(vertical, |d| d.cursor_ns_resize())
                    .when(!vertical, |d| d.cursor_ew_resize())
                    .hover(|d| d.bg(rgb(0x2858c9)))
                    .children(edges::mark(e, [
                        "workspace-split-0", "workspace-split-1", "workspace-split-2",
                        "workspace-split-3", "workspace-split-4", "workspace-split-5", "workspace-split-6",
                        "workspace-split-7", "workspace-split-8", "workspace-split-9", "workspace-split-10",
                        "workspace-split-11", "workspace-split-12", "workspace-split-13", "workspace-split-14",
                    ][index]))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |s, ev: &MouseDownEvent, w, cx| {
                        if !s.editor_unobstructed() {
                            return;
                        }
                        let focus = s.pane_focus(w);
                        w.focus(&focus, cx);
                        if !focus.is_focused(w) {
                            return;
                        }
                        let e = &mut s.editor;
                        let Some(bounds) = measured.get() else { return };
                        if !w.is_window_active() || e.windows.main != Some(w.window_handle())
                            || e.layouts.tools[e.mode as usize].topology != Some(topology)
                            || e.resizing.is_some()
                        {
                            return;
                        }
                        let span = if vertical { bounds.size.height } else { bounds.size.width };
                        let start = if vertical { ev.position.y } else { ev.position.x };
                        e.dock.split_resize = Some(Resize {
                            mode: e.mode, topology, draft: topology, vertical, index, span, start,
                            shown_first: first,
                            visit: std::sync::Arc::downgrade(&e.dock.visit_token),
                            viewport: w.viewport_size(),
                            focus,
                        });
                        e.resizing = Some(5);
                        cx.stop_propagation();
                    }));
                div().relative().flex().size_full().overflow_hidden()
                    .when(vertical, |d| d.flex_col())
                    .child(gpui::canvas(|_, _, _| {}, move |bounds, _, _, _| paint.set(Some(bounds)))
                        .absolute().inset_0().size_full())
                    .child(a).child(rule).child(b)
            }
        }
    }
}

pub(in crate::app::editor) struct Resize {
    mode: Mode,
    topology: Topology,
    draft: Topology,
    visit: std::sync::Weak<()>,
    viewport: gpui::Size<Pixels>,
    focus: gpui::FocusHandle,
    vertical: bool,
    index: usize,
    shown_first: u8,
    span: Pixels,
    start: Pixels,
}

impl Resize {
    pub(in crate::app::editor) fn draft(&self, editor: &Editor, window: &Window) -> Option<Topology> {
        (window.viewport_size() == self.viewport && self.focus.is_focused(window) && self.mode == editor.mode
            && editor.layouts.tools[editor.mode as usize].topology == Some(self.topology)
            && self.visit.ptr_eq(&std::sync::Arc::downgrade(&editor.dock.visit_token))
            && self.topology != self.draft).then_some(self.draft)
    }

    pub(in crate::app::editor) fn update(&mut self, position: gpui::Point<Pixels>) {
        if self.span < px(1.) {
            return;
        }
        let at = if self.vertical { position.y } else { position.x };
        let change = f32::from(at - self.start) / f32::from(self.span);
        let first = (f32::from(self.shown_first) + change * 100.).round().clamp(15., 85.) as u8;
        self.draft = self.topology.resized(self.index, first);
    }
}


impl Editor {
    pub(in crate::app::editor) fn cancel_split_resize(&mut self) -> bool {
        if self.resizing == Some(5) {
            self.resizing = None;
        }
        self.dock.split_resize.take().is_some()
    }
}

impl Placement {
    pub(super) fn move_at_scene(&mut self, pane: Pane, edge: Edge, editing_tree: bool) -> bool {
        if let Some(tree) = self.topology.filter(|_| editing_tree) {
            let updated = tree.move_pane(pane, Pane::Scene, edge);
            if updated.is_some_and(|next| next != tree) {
                self.topology = updated;
                return true;
            }
            return false;
        }
        let below = matches!(edge, Edge::Above | Edge::Below);
        let leading = matches!(edge, Edge::Left | Edge::Above);
        let changed = (self.below, self.leading) != (below, leading);
        (self.below, self.leading) = (below, leading);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_moves_and_folding_preserve_each_pane_owner() {
        let original = Topology::automatic(Placement::default(), 0.25, false);
        for source in Pane::ALL.into_iter().filter(|pane| !pane.extra()) {
            for anchor in Pane::ALL.into_iter().filter(|&pane| pane != source && !pane.extra()) {
                for edge in Edge::ALL {
                    let moved = original.move_pane(source, anchor, edge).unwrap();
                    let full = moved.view(true).unwrap().rectangles(1400., 900.);
                    assert!(full[..4].iter().all(Option::is_some));
                    let a = full[source.index()].unwrap();
                    let b = full[anchor.index()].unwrap();
                    let distance = match edge {
                        Edge::Left => b[0] - (a[0] + a[2]),
                        Edge::Right => a[0] - (b[0] + b[2]),
                        Edge::Above => b[1] - (a[1] + a[3]),
                        Edge::Below => a[1] - (b[1] + b[3]),
                    };
                    assert!((distance - 5.).abs() < 0.01);
                    let folded = moved.view(false).unwrap().rectangles(1400., 900.);
                    assert!(folded[Pane::Lower.index()].is_none());
                    assert!(folded[..3].iter().all(Option::is_some));
                    let encoded = serde_json::to_vec(&moved).unwrap();
                    assert_eq!(serde_json::from_slice::<Topology>(&encoded).unwrap(), moved);
                }
            }
        }
    }

    #[test]
    fn a_pane_drop_rebalances_the_view_to_keep_tools_usable() {
        let baseline = Placement { below: true, ..Placement::default() };
        let topology = Topology::automatic(baseline, 0.25, false)
            .move_pane(Pane::Tool, Pane::Context, Edge::Left).unwrap();
        let preserved = serde_json::to_vec(&topology).unwrap();
        let fitted = topology.view(false).unwrap().fit(1060., 780.).unwrap();
        let rects = fitted.rectangles(1060., 780.);
        assert!(rects[Pane::Tool.index()].unwrap()[2] >= 260.);
        assert!(rects[Pane::Context.index()].unwrap()[2] >= 208.);
        assert!(rects[Pane::Scene.index()].unwrap()[2] >= 220.);
        assert!(topology.view(false).unwrap().fit(670., 780.).is_none());
        assert_eq!(serde_json::to_vec(&topology).unwrap(), preserved);
    }

    #[test]
    fn moving_a_fallback_pane_does_not_discard_or_rearrange_the_saved_tree() {
        let mut placement = Placement::default();
        let tree = Topology::automatic(placement, 0.25, false)
            .move_pane(Pane::Tool, Pane::Context, Edge::Above).unwrap();
        placement.topology = Some(tree);
        assert!(placement.move_at_scene(Pane::Tool, Edge::Below, false));
        assert!(placement.below);
        assert_eq!(placement.topology, Some(tree));
        assert!(placement.move_at_scene(Pane::Tool, Edge::Left, true));
        assert_ne!(placement.topology, Some(tree));
        assert!(placement.below);
    }

    #[test]
    fn invalid_trees_do_not_pass_layout_validation() {
        let original = Topology::automatic(Placement::default(), 0.25, false);
        let mut duplicate = original;
        let tool = duplicate.0.iter_mut().find(|node| **node == Node::Pane(Pane::Tool)).unwrap();
        *tool = Node::Pane(Pane::Scene);
        let mut invalid_ratio = original;
        invalid_ratio.0[0] = Node::Split { vertical: true, first: 0 };
        let bad = |topology| Placement { topology: Some(topology), ..Placement::default() };
        assert!(!bad(duplicate).valid());
        assert!(!bad(invalid_ratio).valid());
        assert!(bad(original).valid());
    }
}
