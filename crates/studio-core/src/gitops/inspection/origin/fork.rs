//! Compare two verified single-parent paths without fetching either tip.
//! The joint list is all-or-nothing. It makes no prediction about Git's merge.
use super::super::transfer::TransferRisk;
use super::*;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    pub base: String,
    pub local_commits: usize,
    pub origin_commits: usize,
    pub paths: Vec<ForkPath>,
}

type Entry = Option<(i32, String)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkPath {
    pub path: String,
    pub base: Entry,
    pub local: Entry,
    pub origin: Entry,
    pub risk: TransferRisk,
}

impl ForkPath {
    pub fn different_edits(&self) -> bool {
        self.local != self.base && self.origin != self.base && self.local != self.origin
    }
}

fn combine(local: Vec<OriginChange>, origin: Vec<OriginChange>) -> Option<Vec<ForkPath>> {
    let mut rows = BTreeMap::new();
    // Two individually safe trees may still introduce incompatible names
    // across the two forks (including case-only directory aliases).
    let mut names = BTreeMap::new();
    for (group, from_local) in [(local, true), (origin, false)] {
        for file in group {
            let mut prefix = String::new();
            let mut parts = file.path.split('/').peekable();
            while let Some(part) = parts.next() {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(part);
                let file_name = parts.peek().is_none();
                if names
                    .entry(prefix.to_lowercase())
                    .or_insert((prefix.clone(), file_name))
                    != &(prefix.clone(), file_name)
                {
                    return None;
                }
            }
            let item = rows.entry(file.path.clone()).or_insert_with(|| ForkPath {
                path: file.path,
                base: file.before.clone(),
                local: file.before.clone(),
                origin: file.before.clone(),
                risk: file.risk,
            });
            if item.base != file.before || item.risk != file.risk {
                return None;
            }
            if from_local {
                item.local = file.after;
            } else {
                item.origin = file.after;
            }
        }
    }
    let mut rows: Vec<_> = rows.into_values().collect();
    rows.sort_by_key(|row| !row.different_edits());
    Some(rows)
}

pub(super) fn review(
    plan: &OriginReview,
    root: &Path,
    bare: &Path,
    checkout: &Source,
    origin: &Source,
    base: Oid,
    distance: (usize, usize),
) -> Option<Divergence> {
    let base = base.to_string();
    let changes = |src| net::changes(plan, root, bare, src, &base).ok().flatten();
    let paths = combine(changes(checkout)?, changes(origin)?)?;
    Some(Divergence {
        base,
        local_commits: distance.0,
        origin_commits: distance.1,
        paths,
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::transfer::LocalRisk;
    use super::*;

    fn item(path: &str, data: Option<&str>) -> OriginChange {
        OriginChange {
            path: path.into(),
            change: "Fixture",
            before: Some((0o100644, "start".into())),
            after: data.map(|id| (0o100644, id.into())),
            risk: TransferRisk {
                file: LocalRisk::NoReportedChange,
                companion: None,
                operation: false,
            },
        }
    }
    #[test]
    fn show_overlaps_before_single_sided_paths_and_keep_identical_edits_distinct() {
        let rows = combine(
            vec![item("A", None), item("C", Some("same")), item("Z", None)],
            vec![
                item("B", Some("remote")),
                item("C", Some("same")),
                item("Z", Some("different")),
            ],
        )
        .unwrap();
        assert_eq!(
            rows.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(),
            ["Z", "A", "B", "C"]
        );
        assert!(rows[0].different_edits());
        assert!(rows[0].local.is_none());
        assert_eq!(rows[1].origin, rows[1].base);
        assert_eq!(rows[2].local, rows[2].base);
        assert_eq!(rows[3].local, rows[3].origin);
        assert!(!rows[1..].iter().any(ForkPath::different_edits));
        assert_eq!(combine(vec![], vec![]), Some(vec![]));
    }
    #[test]
    fn incompatible_file_names_or_changed_checkout_evidence_hide_both_sides() {
        for (a, b) in [
            ("A", "a"),
            ("A", "A/nested"),
            ("Assets/A", "assets/B"),
            ("A/a", "A"),
        ] {
            assert_eq!(combine(vec![item(a, None)], vec![item(b, None)]), None);
        }
        let a = item("A", None);
        let mut b = a.clone();
        b.risk.file = LocalRisk::Working;
        assert_eq!(combine(vec![a.clone()], vec![b]), None);
        let mut b = a.clone();
        b.before = None;
        assert_eq!(combine(vec![a], vec![b]), None);
    }
}
