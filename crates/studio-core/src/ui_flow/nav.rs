//! Controller / keyboard navigation check. The `ui-flow` starter kit's router moves focus
//! spatially on d-pad / arrow input with exactly this rule ([`next`]), so the check below is
//! what players get: from the focused element, among focusable elements whose centre lies
//! strictly in the pressed direction, pick the smallest `forward distance + 2 × sideways
//! offset` (document order breaks ties).

use super::{Element, Screen, ScreenKind};
use crate::narrative::graph::{Finding, Severity};
use std::collections::{BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDir {
    Up,
    Down,
    Left,
    Right,
}

impl NavDir {
    pub const ALL: [NavDir; 4] = [NavDir::Up, NavDir::Down, NavDir::Left, NavDir::Right];
}

/// Where focus goes from `elements[from]` when `d` is pressed (indices into `elements`).
pub fn next(elements: &[&Element], from: usize, d: NavDir) -> Option<usize> {
    let (cx, cy) = elements[from].center();
    let mut best: Option<(f32, usize)> = None;
    for (j, e) in elements.iter().enumerate() {
        if j == from {
            continue;
        }
        let (ex, ey) = e.center();
        let (dx, dy) = (ex - cx, ey - cy);
        let (forward, side) = match d {
            NavDir::Right => (dx, dy.abs()),
            NavDir::Left => (-dx, dy.abs()),
            NavDir::Down => (dy, dx.abs()),
            NavDir::Up => (-dy, dx.abs()),
        };
        if forward <= 0.01 {
            continue;
        }
        let score = forward + 2.0 * side;
        if best.is_none_or(|(b, _)| score < b - 1e-4) {
            best = Some((score, j));
        }
    }
    best.map(|(_, j)| j)
}

/// The focusable elements of a screen in document order.
pub fn focusables(s: &Screen) -> Vec<&Element> {
    s.elements.iter().filter(|e| e.kind.focusable()).collect()
}

/// Index (into [`focusables`]) of the element focused when the screen opens: the one marked
/// `focus = true`, else the top-left-most.
pub fn default_focus(f: &[&Element]) -> Option<usize> {
    f.iter().position(|e| e.focus).or_else(|| (0..f.len()).min_by_key(|&i| (f[i].rect[1], f[i].rect[0])))
}

/// Focusable elements reachable with the d-pad from the default focus.
pub fn reachable(s: &Screen) -> BTreeSet<String> {
    let f = focusables(s);
    let mut seen = BTreeSet::new();
    let Some(start) = default_focus(&f) else { return seen };
    let mut q = VecDeque::from([start]);
    let mut visited = vec![false; f.len()];
    while let Some(i) = q.pop_front() {
        if visited[i] {
            continue;
        }
        visited[i] = true;
        seen.insert(f[i].id.clone());
        for d in NavDir::ALL {
            if let Some(j) = next(&f, i, d) {
                if !visited[j] {
                    q.push_back(j);
                }
            }
        }
    }
    seen
}

pub fn check(s: &Screen) -> Vec<Finding> {
    let mut out = vec![];
    if matches!(s.kind, ScreenKind::Hud | ScreenKind::Overlay) {
        return out;
    }
    for e in s.elements.iter().filter(|e| e.focus && !e.kind.focusable()) {
        out.push(Finding::new(
            Severity::Warning,
            "focus-not-focusable",
            &s.id,
            format!("`{}` is a {} and can't take focus", e.id, e.kind.as_str()),
            "put default focus on a button/toggle/slider",
        ));
    }
    let f = focusables(s);
    if f.is_empty() {
        return out;
    }
    let marked = f.iter().filter(|e| e.focus).count();
    if marked == 0 {
        let d = default_focus(&f).map(|i| f[i].id.clone()).unwrap_or_default();
        out.push(Finding::new(Severity::Warning, "no-default-focus", &s.id, format!("no default-focused element (the router picks `{d}`)"), "set focus = true on the element controller players should start on"));
    } else if marked > 1 {
        out.push(Finding::new(Severity::Warning, "multiple-focus", &s.id, format!("{marked} elements have focus = true"), "keep focus = true on one element"));
    }
    let reach = reachable(s);
    let lost: Vec<&str> = f.iter().filter(|e| !reach.contains(&e.id)).map(|e| e.id.as_str()).collect();
    if !lost.is_empty() {
        out.push(Finding::new(
            Severity::Warning,
            "nav-unreachable",
            &s.id,
            format!("controller/d-pad can't reach {}", lost.join(", ")),
            "line elements up in rows/columns so every one has a neighbour above/below or left/right",
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_flow::{ElementKind, Flow};

    fn btn(id: &str, x: u16, y: u16) -> Element {
        Element { action: Some("back".into()), ..Element::new(id, ElementKind::Button, id, [x, y, 6, 2]) }
    }

    #[test]
    fn column_and_grid_navigation() {
        let s = Screen { elements: vec![btn("a", 10, 2), btn("b", 10, 6), btn("c", 10, 10)], ..Screen::new("m", "M", ScreenKind::Full) };
        let f = focusables(&s);
        assert_eq!(next(&f, 0, NavDir::Down), Some(1));
        assert_eq!(next(&f, 1, NavDir::Down), Some(2));
        assert_eq!(next(&f, 2, NavDir::Down), None);
        assert_eq!(next(&f, 2, NavDir::Up), Some(1));
        assert_eq!(next(&f, 0, NavDir::Left), None);
        // a 2×2 grid: right from top-left goes to top-right, not bottom-right
        let g = Screen { elements: vec![btn("tl", 2, 2), btn("tr", 12, 2), btn("bl", 2, 8), btn("br", 12, 8)], ..Screen::new("g", "G", ScreenKind::Full) };
        let f = focusables(&g);
        assert_eq!(next(&f, 0, NavDir::Right), Some(1));
        assert_eq!(next(&f, 0, NavDir::Down), Some(2));
        assert_eq!(reachable(&g).len(), 4);
    }

    #[test]
    fn default_focus_and_unreachable_elements() {
        // nothing focus=true → warning; the top-left element is chosen
        let s = Screen { elements: vec![btn("low", 10, 12), btn("high", 10, 2)], ..Screen::new("m", "M", ScreenKind::Full) };
        let f = focusables(&s);
        assert_eq!(f[default_focus(&f).unwrap()].id, "high");
        let k: Vec<String> = check(&s).iter().map(|x| x.kind.clone()).collect();
        assert!(k.contains(&"no-default-focus".to_string()));
        // every element is reachable in the starter flow
        for scr in &Flow::starter().screens {
            let fs = focusables(scr);
            assert_eq!(reachable(scr).len(), fs.len(), "{}", scr.id);
        }
        // HUDs are not focus targets
        let hud = Screen { elements: vec![btn("x", 1, 1)], ..Screen::new("h", "H", ScreenKind::Hud) };
        assert!(check(&hud).is_empty());
        // two focus=true + a label with focus
        let mut two = Screen { elements: vec![btn("a", 1, 1), btn("b", 1, 5), Element::new("l", ElementKind::Label, "L", [20, 1, 4, 1])], ..Screen::new("t", "T", ScreenKind::Full) };
        for e in &mut two.elements {
            e.focus = true;
        }
        let k: Vec<String> = check(&two).iter().map(|x| x.kind.clone()).collect();
        assert!(k.contains(&"multiple-focus".to_string()) && k.contains(&"focus-not-focusable".to_string()), "{k:?}");
    }

    #[test]
    fn unreachable_by_dpad_is_reported() {
        // b is exactly level with a but to its upper-right corner region; with a third element
        // placed so that every direction from `a` prefers `c`, `b` stays reachable via c — use a
        // degenerate case instead: identical centres (no strict direction) are unreachable.
        let s = Screen { elements: vec![Element { focus: true, ..btn("a", 10, 4) }, btn("b", 10, 4)], ..Screen::new("m", "M", ScreenKind::Full) };
        let k: Vec<String> = check(&s).iter().map(|x| x.kind.clone()).collect();
        assert!(k.contains(&"nav-unreachable".to_string()), "{k:?}");
    }
}
