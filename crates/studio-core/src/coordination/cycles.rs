use std::collections::{BTreeMap, HashSet};
pub type Edges = BTreeMap<String, Vec<String>>;

/// Iterative Kosaraju. Report only cycle members, never downstream consumers.
pub fn cycles(edges: &Edges) -> Vec<Vec<String>> {
    let mut reverse = Edges::new();
    for (k, ds) in edges {
        for d in ds {
            reverse.entry(d.clone()).or_default().push(k.clone());
        }
    }
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    for k in edges.keys() {
        let mut stack = vec![(k, false)];
        while let Some((id, exit)) = stack.pop() {
            if exit {
                order.push(id);
                continue;
            }
            if !seen.insert(id) {
                continue;
            }
            stack.push((id, true));
            if let Some(ds) = edges.get(id) {
                stack.extend(ds.iter().map(|d| (d, false)));
            }
        }
    }
    let mut found = vec![];
    let mut visited = HashSet::new();
    for id in order.into_iter().rev() {
        // A vertex already included in a larger component may also have a
        // self-edge. It must not emit an additional, empty component.
        if visited.contains(id) {
            continue;
        }
        let mut part = vec![];
        let mut stack = vec![id];
        while let Some(k) = stack.pop() {
            if !visited.insert(k) {
                continue;
            }
            part.push(k.clone());
            if let Some(ds) = reverse.get(k) {
                stack.extend(ds);
            }
        }
        if part.len() > 1 || edges.get(id).is_some_and(|ds| ds.contains(id)) {
            part.sort();
            found.push(part);
        }
    }
    found.sort();
    found
}

#[cfg(test)]
#[test]
fn self_edge_in_a_larger_cycle_does_not_create_a_phantom_blocker() {
    let graph = Edges::from([
        ("a".into(), vec!["b".into(), "a".into()]),
        ("b".into(), vec!["a".into(), "b".into()]),
        ("c".into(), vec!["b".into()]),
    ]);
    assert_eq!(cycles(&graph), vec![vec!["a", "b"]]);
}
