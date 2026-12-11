//! Graph lints for parsed ink stories (`dialogue_check`):
//!
//! * `unknown-target` — a divert / tunnel / thread to a knot, stitch or label that doesn't exist,
//! * `unreachable` — a knot or stitch no divert can reach from the top of the story,
//! * `loose-end` — flow that runs out at the end of a section without `-> END` / `-> DONE` /
//!   a divert (ink stops with "ran out of content" there),
//! * `choice-nowhere` — a choice whose content doesn't divert and has no gather below it,
//! * `unused-variable` / `unused-function`, `missing-include`, `no-start`.
//!
//! The loose-end analysis follows the weave: choices at depth *d* flow into the next gather of
//! depth ≤ *d*; nested choices hand their parent's flow to their own bodies.

use super::graph::{sort_findings, Finding, Graph, Severity};
use super::ink::{logic_identifiers, DivertKind, ItemKind, Section, SectionKind, Story};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Where a divert target resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// `END` / `DONE`.
    Terminal,
    /// A section index (for labels: the section holding the label).
    Section(usize),
    /// A variable / parameter holding a divert target — known only at run time.
    Dynamic,
    Unknown,
}

pub struct Resolver<'a> {
    story: &'a Story,
    by_path: BTreeMap<&'a str, usize>,
    labels: BTreeMap<String, usize>,
    vars: BTreeSet<&'a str>,
}

impl<'a> Resolver<'a> {
    pub fn new(story: &'a Story) -> Self {
        let by_path = story.sections.iter().enumerate().filter(|(_, s)| !s.path.is_empty()).map(|(i, s)| (s.path.as_str(), i)).collect();
        let vars = story.vars.iter().map(|v| v.name.as_str()).collect();
        Self { story, by_path, labels: story.labels(), vars }
    }

    /// Resolve `target` as seen from section `from` (ink looks in the current stitch, then the
    /// current knot, then the whole story).
    pub fn resolve(&self, target: &str, from: usize) -> Resolved {
        if target == "END" || target == "DONE" {
            return Resolved::Terminal;
        }
        let sec = &self.story.sections[from];
        let knot = sec.knot();
        let mut candidates: Vec<String> = vec![];
        if !sec.path.is_empty() {
            candidates.push(format!("{}.{target}", sec.path)); // label in this stitch / knot
        }
        if let Some(k) = knot {
            candidates.push(format!("{k}.{target}")); // stitch or knot-level label
        }
        candidates.push(target.to_owned()); // knot, full path, root label
        for c in &candidates {
            if let Some(&i) = self.by_path.get(c.as_str()) {
                return Resolved::Section(i);
            }
            if let Some(&i) = self.labels.get(c) {
                return Resolved::Section(i);
            }
        }
        let first = target.split('.').next().unwrap_or(target);
        let is_param = sec.params.iter().any(|p| p == first) || self.story.sections.iter().filter(|s| s.knot() == knot && knot.is_some()).any(|s| s.params.iter().any(|p| p == first));
        let is_temp = sec.items.iter().any(|i| i.kind == ItemKind::Logic && i.content.trim_start().strip_prefix("temp").map(|r| r.trim_start().starts_with(first)).unwrap_or(false));
        if self.vars.contains(first) || is_param || is_temp {
            return Resolved::Dynamic;
        }
        Resolved::Unknown
    }
}

/// Story graph for the Narrative panel: one node per section, edges for diverts (tunnels,
/// threads and references dashed).
pub fn story_graph(story: &Story) -> Graph {
    let r = Resolver::new(story);
    let mut g = Graph::default();
    for s in &story.sections {
        let kind = match s.kind {
            SectionKind::Root => "root",
            SectionKind::Knot => "knot",
            SectionKind::Stitch => "stitch",
            SectionKind::Function => "function",
        };
        g.add_node(node_id(s), s.display(), kind);
    }
    for (ix, s) in story.sections.iter().enumerate() {
        for e in edges_of(story, &r, ix) {
            if let EdgeTo::Section(t, kind) = e {
                g.add_edge(node_id(s), node_id(&story.sections[t]), "", kind != DivertKind::Divert);
            }
        }
    }
    g
}

pub fn node_id(s: &Section) -> String {
    if s.path.is_empty() {
        "(root)".into()
    } else {
        s.path.clone()
    }
}

enum EdgeTo {
    Section(usize, DivertKind),
    Unknown(String, String, usize),
}

/// Outgoing edges of a section: its diverts, function calls, and the implicit jump into the
/// first stitch of a knot that has no content of its own.
fn edges_of(story: &Story, r: &Resolver, ix: usize) -> Vec<EdgeTo> {
    let s = &story.sections[ix];
    let mut out = vec![];
    for it in &s.items {
        for d in &it.diverts {
            if d.kind == DivertKind::TunnelReturn {
                continue;
            }
            match r.resolve(&d.target, ix) {
                Resolved::Section(t) => out.push(EdgeTo::Section(t, d.kind)),
                Resolved::Unknown => out.push(EdgeTo::Unknown(d.target.clone(), it.file.clone(), it.line)),
                _ => {}
            }
        }
        // function calls: name( in logic
        for id in logic_identifiers(it) {
            if let Some((fi, _)) = story.sections.iter().enumerate().find(|(_, f)| f.kind == SectionKind::Function && f.path == id) {
                if it.raw.contains(&format!("{id}(")) {
                    out.push(EdgeTo::Section(fi, DivertKind::Tunnel));
                }
            }
        }
    }
    if s.kind == SectionKind::Knot && !s.has_content() {
        let first = format!("{}.", s.path);
        if let Some((t, _)) = story.sections.iter().enumerate().find(|(_, x)| x.kind == SectionKind::Stitch && x.path.starts_with(&first)) {
            out.push(EdgeTo::Section(t, DivertKind::Divert));
        }
    }
    out
}

/// Sections reachable from the root (BFS over diverts, tunnels, threads, references, calls).
pub fn reachable(story: &Story) -> BTreeSet<usize> {
    let r = Resolver::new(story);
    let mut seen = BTreeSet::from([0usize]);
    let mut q = VecDeque::from([0usize]);
    while let Some(i) = q.pop_front() {
        for e in edges_of(story, &r, i) {
            if let EdgeTo::Section(t, _) = e {
                if seen.insert(t) {
                    q.push_back(t);
                }
                // reaching a stitch means its knot is in play too
                if let Some(k) = story.sections[t].knot().filter(|_| story.sections[t].kind == SectionKind::Stitch) {
                    if let Some(ki) = story.sections.iter().position(|x| x.path == k) {
                        seen.insert(ki);
                    }
                }
            }
        }
    }
    seen
}

/// Loose ends of one section's weave: (line of the dangling choice or section end, is_choice).
pub fn loose_ends(s: &Section) -> Vec<(usize, bool)> {
    struct Frame {
        depth: usize,
        line: usize,
        diverted: bool,
    }
    let mut frames: Vec<Frame> = vec![];
    let mut pending: Vec<(usize, usize)> = vec![]; // (depth, line) choices whose flow fell out of their body
    let mut main_open = true;
    let mut last_line = s.line;
    let terminates = |it: &super::ink::Item| it.diverts.iter().any(|d| d.kind.terminates());
    for it in &s.items {
        if it.kind == ItemKind::Tag {
            continue;
        }
        last_line = it.line;
        match it.kind {
            ItemKind::Choice { depth, .. } => {
                while frames.last().is_some_and(|f| f.depth >= depth) {
                    let f = frames.pop().unwrap();
                    if !f.diverted {
                        pending.push((f.depth, f.line));
                    }
                }
                match frames.last_mut() {
                    Some(parent) => parent.diverted = true, // the parent's flow continues in its nested choices
                    None => main_open = false,
                }
                frames.push(Frame { depth, line: it.line, diverted: terminates(it) });
            }
            ItemKind::Gather { depth } => {
                while frames.last().is_some_and(|f| f.depth >= depth) {
                    let f = frames.pop().unwrap();
                    if !f.diverted {
                        pending.push((f.depth, f.line));
                    }
                }
                let before = pending.len();
                pending.retain(|(d, _)| *d < depth);
                let flowed_in = pending.len() < before;
                if flowed_in || (frames.is_empty() && main_open) {
                    match frames.last_mut() {
                        Some(parent) => parent.diverted = false,
                        None => main_open = true,
                    }
                }
                if terminates(it) {
                    match frames.last_mut() {
                        Some(parent) => parent.diverted = true,
                        None => main_open = false,
                    }
                }
            }
            _ => {
                if terminates(it) {
                    match frames.last_mut() {
                        Some(f) => f.diverted = true,
                        None => main_open = false,
                    }
                }
            }
        }
    }
    while let Some(f) = frames.pop() {
        if !f.diverted {
            pending.push((f.depth, f.line));
        }
    }
    let mut out: Vec<(usize, bool)> = pending.into_iter().map(|(_, l)| (l, true)).collect();
    out.sort();
    out.dedup();
    if main_open {
        out.push((last_line, false));
    }
    out
}

/// All lints for one story.
pub fn check_story(story: &Story) -> Vec<Finding> {
    let mut f = vec![];
    let r = Resolver::new(story);
    for (file, line, inc) in &story.missing_includes {
        f.push(Finding::new(Severity::Error, "missing-include", inc.clone(), format!("INCLUDE {inc}: file not found"), "Fix the path (relative to the including file) or add the file.").at(file, *line));
    }
    for (ix, s) in story.sections.iter().enumerate() {
        for e in edges_of(story, &r, ix) {
            if let EdgeTo::Unknown(t, file, line) = e {
                f.push(
                    Finding::new(Severity::Error, "unknown-target", node_id(s), format!("divert to `{t}` — no knot, stitch or label has that name"), "Check the spelling, or create the knot/stitch; labels need `(name)` on a choice or gather.")
                        .at(&file, line),
                );
            }
        }
    }
    let root = story.root();
    if !root.items.iter().any(|i| !i.diverts.is_empty() || matches!(i.kind, ItemKind::Text | ItemKind::Choice { .. })) && story.sections.len() > 1 {
        f.push(
            Finding::new(Severity::Warning, "no-start", "(root)", "the main file has no top-level content, so the story ends immediately", "Add `-> first_knot` at the top of the main .ink file (before the first knot).")
                .at(&story.main_file, 1),
        );
    }
    let seen = reachable(story);
    for (ix, s) in story.sections.iter().enumerate() {
        match s.kind {
            SectionKind::Root => {}
            SectionKind::Function => {
                if !seen.contains(&ix) {
                    f.push(Finding::new(Severity::Info, "unused-function", node_id(s), format!("function `{}` is never called", s.path), "Remove it, or call it from a `~` line or `{ … }`.").at(&s.file, s.line));
                }
            }
            SectionKind::Knot | SectionKind::Stitch => {
                if !seen.contains(&ix) {
                    let what = if s.kind == SectionKind::Knot { "knot" } else { "stitch" };
                    f.push(
                        Finding::new(Severity::Warning, "unreachable", node_id(s), format!("{what} `{}` is never diverted to — players can't reach it", s.path), format!("Add `-> {}` from a choice or another knot, or delete it.", s.path))
                            .at(&s.file, s.line),
                    );
                }
            }
        }
        // weave loose ends (functions return implicitly; a knot that only holds stitches jumps into the first)
        if s.kind == SectionKind::Function || (s.kind == SectionKind::Knot && !s.has_content() && story.sections.iter().any(|x| x.kind == SectionKind::Stitch && x.path.starts_with(&format!("{}.", s.path)))) {
            continue;
        }
        if s.kind == SectionKind::Root && !s.has_content() {
            continue;
        }
        for (line, choice) in loose_ends(s) {
            let fnd = if choice {
                Finding::new(Severity::Warning, "choice-nowhere", node_id(s), format!("a choice in `{}` leads nowhere: its content doesn't divert and no gather (`-`) follows", s.display()), "End the choice with `-> knot` / `-> END`, or add a gather line (`- …`) after the choices.")
            } else {
                Finding::new(Severity::Warning, "loose-end", node_id(s), format!("`{}` runs out of content without a divert", s.display()), "End the flow with `-> END`, `-> DONE` or a divert to the next knot.")
            };
            f.push(fnd.at(&s.file, line));
        }
    }
    // variables declared but never read or written by any logic
    let mut used: BTreeSet<String> = BTreeSet::new();
    for s in &story.sections {
        for it in &s.items {
            used.extend(logic_identifiers(it));
            // `-> next` where `next` holds a divert target
            used.extend(it.diverts.iter().filter_map(|d| d.target.split('.').next()).map(str::to_owned));
        }
    }
    for v in &story.vars {
        let elsewhere = story.vars.iter().any(|o| o.name != v.name && o.value.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| w == v.name));
        if !used.contains(&v.name) && !elsewhere {
            f.push(
                Finding::new(Severity::Info, "unused-variable", v.name.clone(), format!("`{}` is declared but no ink logic uses it", v.name), "Delete it — or ignore this if game code reads it via story.variablesState[\"…\"].")
                    .at(&v.file, v.line),
            );
        }
    }
    sort_findings(&mut f);
    f
}

#[cfg(test)]
mod tests {
    use super::super::ink::parse_stories;
    use super::*;

    fn story(text: &str) -> Story {
        parse_stories(&[("Assets/_Project/Narrative/main.ink".into(), text.into())]).remove(0)
    }

    fn kinds(f: &[Finding]) -> Vec<(String, String)> {
        f.iter().map(|x| (x.kind.clone(), x.subject.clone())).collect()
    }

    #[test]
    fn clean_story_has_no_findings() {
        let s = story(
            "VAR trust = 0\n-> meet\n=== meet ===\nAnn: Hello. #speaker:Ann\n* [Wave]\n  ~ trust++\n  She smiles.\n* [Ignore]\n  She frowns. -> leave\n- (after) You talk a while.\n{ trust > 0: -> friends | -> leave }\n=== friends ===\nFriends!\n-> END\n=== leave ===\n= go\nBye.\n-> END\n",
        );
        let f = check_story(&s);
        assert!(f.is_empty(), "{f:#?}");
    }

    #[test]
    fn unknown_unreachable_and_unused() {
        let s = story("VAR gold = 0\nVAR spare = 1\n-> start\n=== start ===\n{gold > 0: Rich.}\n-> nowhere\n=== lost ===\nNobody comes here. -> END\n=== function helper() ===\n~ return 1\n");
        let k = kinds(&check_story(&s));
        assert!(k.contains(&("unknown-target".into(), "start".into())), "{k:?}");
        assert!(k.contains(&("unreachable".into(), "lost".into())));
        assert!(k.contains(&("unused-variable".into(), "spare".into())));
        assert!(!k.iter().any(|(kind, s)| kind == "unused-variable" && s == "gold"));
        assert!(k.contains(&("unused-function".into(), "helper".into())));
    }

    #[test]
    fn loose_ends_and_choices_leading_nowhere() {
        // section end without divert
        let s = story("-> a\n=== a ===\nJust talk.\n");
        assert!(kinds(&check_story(&s)).contains(&("loose-end".into(), "a".into())));
        // a choice without divert and no gather after it
        let s = story("-> a\n=== a ===\n* [One] -> END\n* [Two]\n  Hmm.\n");
        let f = check_story(&s);
        let c: Vec<_> = f.iter().filter(|x| x.kind == "choice-nowhere").collect();
        assert_eq!(c.len(), 1, "{f:#?}");
        assert_eq!(c[0].line, Some(4));
        // the same choices with a gather are fine
        let s = story("-> a\n=== a ===\n* [One]\n* [Two]\n- Then. -> END\n");
        assert!(check_story(&s).is_empty(), "{:#?}", check_story(&s));
        // nested choices flowing into a nested gather, then the outer body diverts
        let s = story("-> a\n=== a ===\n* [Ask]\n  * * [Why?]\n  * * [How?]\n  - - Fine. -> END\n* [Leave] -> END\n");
        assert!(check_story(&s).is_empty(), "{:#?}", check_story(&s));
        // tunnels return, so they don't end a flow
        let s = story("-> a\n=== a ===\n-> t ->\n=== t ===\nInside. ->->\n");
        assert!(kinds(&check_story(&s)).contains(&("loose-end".into(), "a".into())));
    }

    #[test]
    fn resolution_scopes_and_knot_first_stitch() {
        let s = story("-> k\n=== k ===\n= one\n-> two\n= two\n* (pick) [x] -> pick_more\n- (pick_more) -> other.inner\n=== other ===\n= inner\nDone. -> END\n");
        let f = check_story(&s);
        assert!(f.is_empty(), "{f:#?}");
        let r = Resolver::new(&s);
        let two = s.sections.iter().position(|x| x.path == "k.two").unwrap();
        assert_eq!(r.resolve("pick", two), Resolved::Section(two));
        assert_eq!(r.resolve("END", two), Resolved::Terminal);
        assert_eq!(r.resolve("k.one", 0), Resolved::Section(s.sections.iter().position(|x| x.path == "k.one").unwrap()));
        // the graph has the implicit knot → first stitch edge
        let g = story_graph(&s);
        assert!(g.edges.iter().any(|e| e.from == "k" && e.to == "k.one"));
    }

    #[test]
    fn divert_variables_are_dynamic_not_unknown() {
        let s = story("VAR next = -> a\n-> go(-> a)\n=== go(target) ===\n-> target\n=== a ===\n-> next\n");
        let f = check_story(&s);
        assert!(f.is_empty(), "{f:#?}");
    }
}
