//! Shared lint + graph types for the Narrative and Progression panels: a [`Finding`] list and
//! a small node/edge [`Graph`] with a deterministic layered layout ([`layout`]) the gpui graph
//! view draws.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub severity: Severity,
    /// Stable kind slug (`unknown-target`, `unreachable`, `loose-end`, `softlock`, …).
    pub kind: String,
    /// What it is about (`knot.stitch`, `quest:find_key`, a variable name).
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub message: String,
    /// How to fix it.
    pub hint: String,
}

impl Finding {
    pub fn new(severity: Severity, kind: &str, subject: impl Into<String>, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self { severity, kind: kind.into(), subject: subject.into(), file: None, line: None, message: message.into(), hint: hint.into() }
    }

    pub fn at(mut self, file: &str, line: usize) -> Self {
        self.file = Some(file.to_owned());
        self.line = (line > 0).then_some(line);
        self
    }

    /// `file:line` when known.
    pub fn location(&self) -> String {
        match (&self.file, self.line) {
            (Some(f), Some(l)) => format!("{f}:{l}"),
            (Some(f), None) => f.clone(),
            _ => String::new(),
        }
    }
}

/// Errors first, then warnings, then info; stable within a severity.
pub fn sort_findings(f: &mut [Finding]) {
    f.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.file.cmp(&b.file)).then_with(|| a.line.cmp(&b.line)).then_with(|| a.subject.cmp(&b.subject)));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub label: String,
    /// `root`, `knot`, `stitch`, `function`, `quest`, `area`, `item`, `ability`, `flag`, …
    pub kind: String,
    /// Worst finding on this node (drawn as the border colour).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Dashed in the view (tunnels, threads, references, one-way connections…).
    #[serde(default)]
    pub weak: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Graph {
    pub fn add_node(&mut self, id: impl Into<String>, label: impl Into<String>, kind: &str) {
        let id = id.into();
        if !self.nodes.iter().any(|n| n.id == id) {
            self.nodes.push(Node { id, label: label.into(), kind: kind.into(), severity: None });
        }
    }

    pub fn add_edge(&mut self, from: impl Into<String>, to: impl Into<String>, label: impl Into<String>, weak: bool) {
        let e = Edge { from: from.into(), to: to.into(), label: label.into(), weak };
        if !self.edges.contains(&e) {
            self.edges.push(e);
        }
    }

    /// Mark nodes with the worst severity of the findings whose subject is the node id.
    pub fn mark(&mut self, findings: &[Finding]) {
        for n in &mut self.nodes {
            n.severity = findings.iter().filter(|f| f.subject == n.id).map(|f| f.severity).min();
        }
    }
}

/// Node position in the layered layout: `layer` = column (longest distance from a root along
/// edges, cycles broken by visiting order), `row` within the column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pos {
    pub layer: usize,
    pub row: usize,
}

/// Deterministic layered layout: BFS layers from the roots (nodes without incoming edges, or
/// the first node when everything is in a cycle), then every unplaced node goes after its
/// placed predecessors. Rows follow node order within a layer.
pub fn layout(g: &Graph) -> BTreeMap<String, Pos> {
    let n = g.nodes.len();
    let index: BTreeMap<&str, usize> = g.nodes.iter().enumerate().map(|(i, x)| (x.id.as_str(), i)).collect();
    let mut incoming = vec![0usize; n];
    let mut out: Vec<Vec<usize>> = vec![vec![]; n];
    for e in &g.edges {
        if let (Some(&a), Some(&b)) = (index.get(e.from.as_str()), index.get(e.to.as_str())) {
            if a != b {
                incoming[b] += 1;
                out[a].push(b);
            }
        }
    }
    let mut layer: Vec<Option<usize>> = vec![None; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    for i in 0..n {
        if incoming[i] == 0 {
            layer[i] = Some(0);
            q.push_back(i);
        }
    }
    loop {
        while let Some(v) = q.pop_front() {
            let l = layer[v].unwrap_or(0);
            for &w in &out[v] {
                if layer[w].is_none() {
                    layer[w] = Some(l + 1);
                    q.push_back(w);
                }
            }
        }
        // a pure cycle (or a component only reachable through one): seed its first node
        match (0..n).find(|i| layer[*i].is_none()) {
            Some(i) => {
                layer[i] = Some(0);
                q.push_back(i);
            }
            None => break,
        }
    }
    let mut rows: BTreeMap<usize, usize> = BTreeMap::new();
    let mut pos = BTreeMap::new();
    for (i, node) in g.nodes.iter().enumerate() {
        let l = layer[i].unwrap_or(0);
        let r = rows.entry(l).or_default();
        pos.insert(node.id.clone(), Pos { layer: l, row: *r });
        *r += 1;
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(nodes: &[&str], edges: &[(&str, &str)]) -> Graph {
        let mut g = Graph::default();
        for n in nodes {
            g.add_node(*n, *n, "knot");
        }
        for (a, b) in edges {
            g.add_edge(*a, *b, "", false);
        }
        g
    }

    #[test]
    fn layers_are_bfs_depth_and_deterministic() {
        let gr = g(&["a", "b", "c", "d", "x", "y"], &[("a", "b"), ("a", "c"), ("b", "d"), ("c", "d"), ("x", "y"), ("y", "x")]);
        let p = layout(&gr);
        assert_eq!(p["a"], Pos { layer: 0, row: 0 });
        assert_eq!((p["b"].layer, p["c"].layer, p["d"].layer), (1, 1, 2));
        assert_eq!((p["b"].row, p["c"].row), (0, 1));
        // the x<->y cycle has no root: seeded at x
        assert_eq!((p["x"].layer, p["y"].layer), (0, 1));
        assert_eq!(layout(&gr), p);
    }

    #[test]
    fn findings_sort_and_mark() {
        let mut f = vec![
            Finding::new(Severity::Info, "unused", "b", "m", "h"),
            Finding::new(Severity::Error, "unknown-target", "a", "m", "h").at("x.ink", 3),
            Finding::new(Severity::Warning, "loose-end", "a", "m", "h"),
        ];
        sort_findings(&mut f);
        assert_eq!(f.iter().map(|x| x.severity).collect::<Vec<_>>(), vec![Severity::Error, Severity::Warning, Severity::Info]);
        assert_eq!(f[0].location(), "x.ink:3");
        let mut gr = g(&["a", "b", "c"], &[]);
        gr.mark(&f);
        assert_eq!(gr.nodes[0].severity, Some(Severity::Error));
        assert_eq!(gr.nodes[1].severity, Some(Severity::Info));
        assert_eq!(gr.nodes[2].severity, None);
    }
}
