//! Stable Git order. A risk jump moves to a page and never filters the set
//! that the user is reviewing or the adapter will receive.
use studio_core::gitops::inspection::Change;
pub(crate) const SIZE: usize = 5;

pub(super) fn risk(row: &Change) -> bool {
    [row.staged, row.working]
        .iter()
        .any(|kind| matches!(*kind, "Deleted" | "Renamed" | "Type changed"))
}

pub(crate) struct Pages {
    pub last: usize,
    pub risky: usize,
    pub next_risk: Option<usize>,
    pub staged: usize,
    pub working: usize,
}

impl Pages {
    pub fn read(rows: &[Change], current: usize) -> Self {
        let last = rows.len().saturating_sub(1) / SIZE;
        let mut out = Self {
            last,
            risky: 0,
            next_risk: None,
            staged: 0,
            working: 0,
        };
        let mut wrap = None;
        for (index, row) in rows.iter().enumerate() {
            out.staged += usize::from(row.staged != "—");
            out.working += usize::from(row.working != "—");
            if risk(row) {
                out.risky += 1;
                let page = index / SIZE;
                if page > current {
                    out.next_risk.get_or_insert(page);
                }
                if page < current {
                    wrap.get_or_insert(page);
                }
            }
        }
        out.next_risk = out.next_risk.or(wrap);
        out
    }

    pub fn buttons(&self, page: usize) -> [(&'static str, &'static str, Option<usize>); 5] {
        [
            (
                "sync-page-first",
                "First",
                (page > 0 && self.last > 1).then_some(0),
            ),
            ("sync-page-back", "Previous", page.checked_sub(1)),
            (
                "sync-page-next",
                "Next",
                (page < self.last).then_some(page + 1),
            ),
            (
                "sync-page-last",
                "Last",
                (page < self.last && self.last > 1).then_some(self.last),
            ),
            ("sync-page-risk", "Next risk", self.next_risk),
        ]
    }

    pub fn permits(&self, current: usize, painted: usize, target: usize) -> bool {
        current == painted
            && current <= self.last
            && target <= self.last
            && target != current
            && (target == 0
                || target == self.last
                || target.abs_diff(current) == 1
                || Some(target) == self.next_risk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file() -> Change {
        Change {
            path: "light".into(),
            staged: "—",
            working: "Untracked",
        }
    }
    #[test]
    fn last_page_and_risks_beyond_one_hundred_are_reachable() {
        let mut rows = vec![file(); 107];
        rows[101].working = "Deleted";
        rows[101].staged = "Type changed";
        rows[104].staged = "Renamed";
        rows[106].working = "Deleted";
        let first = Pages::read(&rows, 0);
        assert_eq!(
            (first.staged, first.working, first.risky, first.last),
            (2, 107, 3, 21)
        );
        assert_eq!(first.next_risk, Some(20));
        assert_eq!(
            first.buttons(0)[4],
            ("sync-page-risk", "Next risk", Some(20))
        );
        assert_eq!(first.buttons(0)[3], ("sync-page-last", "Last", Some(21)));
        assert!(first.permits(0, 0, 20));
        assert!(first.permits(0, 0, 21));
        assert_eq!(Pages::read(&rows, 20).next_risk, Some(21));
        assert_eq!(Pages::read(&rows, 21).next_risk, Some(20));
    }
    #[test]
    fn next_risk_leaves_first_and_last_available_on_adjacent_pages() {
        let mut rows = vec![file(); 107];
        rows[102].working = "Deleted";
        let start = Pages::read(&rows, 0);
        let risk = start.next_risk.unwrap();
        assert_eq!(risk, 20);
        let p = Pages::read(&rows, risk);
        let end = p.buttons(risk)[3].2.unwrap();
        assert_eq!(end, 21);
        assert!(p.permits(risk, risk, end));
        assert!(!p.permits(risk, 0, end));
        assert_eq!(Pages::read(&rows, end).buttons(end)[0].2, Some(0));
        assert_eq!(Pages::read(&rows, 1).buttons(1)[0].2, Some(0));
        assert_eq!(Pages::read(&rows, 0).buttons(0)[0].2, None);
        assert_eq!(Pages::read(&rows, end).buttons(end)[3].2, None);
        // No duplicate endpoint controls in a two-page review.
        assert_eq!(Pages::read(&rows[..6], 0).buttons(0)[3].2, None);
        assert_eq!(Pages::read(&rows[..6], 1).buttons(1)[0].2, None);
    }

    #[test]
    fn stale_page_or_unpainted_jump_cannot_replace_selection() {
        let rows = vec![file(); 45];
        let p = Pages::read(&rows, 3);
        for n in [0, 2, 4, 8] {
            assert!(p.permits(3, 3, n));
        }
        for n in [1, 3, 5, 7, 9, usize::MAX] {
            assert!(!p.permits(3, 3, n));
        }
        assert!(!p.permits(3, 2, 4));
        assert!(!p.permits(9, 9, 0));
    }
    #[test]
    fn empty_sets_exact_boundaries_and_one_risky_page() {
        for (n, last) in [(0, 0), (1, 0), (5, 0), (6, 1), (10, 1), (4096, 819)] {
            let p = Pages::read(&vec![file(); n], 0);
            assert_eq!(p.last, last);
            assert_eq!(p.next_risk, None);
        }
        let mut rows = vec![file(); 6];
        rows[0].staged = "Deleted";
        rows[0].working = "Untracked";
        let p = Pages::read(&rows, 0);
        assert_eq!(p.risky, 1);
        assert_eq!(p.next_risk, None);
        assert_eq!(Pages::read(&rows, 1).next_risk, Some(0));
    }
}
