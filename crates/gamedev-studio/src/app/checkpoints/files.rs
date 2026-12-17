//! Inspect a saved task checkout without changing the order applied by Git.
use std::cmp::Reverse;
use studio_core::checkpoint::review::{Change, Difference};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) enum Scope {
    #[default]
    All,
    Replaced,
    Removed,
    Added,
    Mode,
}

impl Scope {
    pub(super) const GROUPS: [(Scope, &'static str); 4] = [
        (Scope::Removed, "Removed"),
        (Scope::Replaced, "Replaced"),
        (Scope::Added, "Added"),
        (Scope::Mode, "Mode only"),
    ];
    fn includes(self, row: &Change) -> bool {
        self == Self::All
            || self
                == match row.difference {
                    Difference::Added => Self::Added,
                    Difference::Removed => Self::Removed,
                    Difference::ModeOnly => Self::Mode,
                    Difference::Byte(_) | Difference::TextLine(_) => Self::Replaced,
                }
    }
    pub(super) fn count(self, changes: &[Change]) -> usize {
        changes.iter().filter(|c| self.includes(c)).count()
    }
}

pub(super) fn changed_count(n: usize) -> String {
    format!("{n} changed file{}", if n == 1 { "" } else { "s" })
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) struct Files {
    pub scope: Scope,
    pub page: usize,
    pub loss_first: bool,
}

impl Files {
    pub(super) fn ordered(self, changes: &[Change]) -> Vec<(usize, &Change)> {
        let mut rows: Vec<_> = changes
            .iter()
            .enumerate()
            .filter(|(_, f)| self.scope.includes(f))
            .collect();
        if self.loss_first {
            // Even a zero-byte removal can break import or a reference.
            rows.sort_by_key(|(_, f)| {
                let category = match f.difference {
                    Difference::Removed => 0,
                    Difference::Byte(_) | Difference::TextLine(_) => 1,
                    Difference::ModeOnly => 2,
                    Difference::Added => 3,
                };
                (category, Reverse(f.before_bytes))
            });
        }
        rows
    }

    pub(super) fn allows(self, painted: Self, next: Self, rows: &[Change]) -> bool {
        if self != painted {
            return false;
        }
        let count = next.scope.count(rows);
        if next.scope != self.scope {
            return next.page == 0 && count > 0 && next.loss_first == self.loss_first;
        }
        self.accepts(painted, next, count)
    }

    fn accepts(self, painted: Self, next: Self, count: usize) -> bool {
        self == painted
            && next.page.saturating_mul(super::PAGE) < count
            && if next.loss_first != self.loss_first {
                next.page == 0 && count > 1
            } else {
                next.page.abs_diff(self.page) == 1
            }
    }
}

pub(super) fn detail(f: &Change) -> String {
    let detail = match f.difference {
        Difference::Added => return format!("New file · {} B", f.bytes),
        Difference::Removed => return format!("{} B removed", f.before_bytes),
        Difference::ModeOnly => return format!("{} B · Executable flag only", f.bytes),
        Difference::TextLine(n) => format!("First change at line {n}"),
        Difference::Byte(n) => format!("First change at byte {n}"),
    };
    let size = if f.bytes == f.before_bytes {
        format!("{} B · Same size", f.bytes)
    } else {
        format!("{} → {} B", f.before_bytes, f.bytes)
    };
    let mode = if f.mode_changed {
        " · Executable flag changes"
    } else {
        ""
    };
    format!("{size} · {detail}{mode}")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(difference: Difference, old: usize, new: usize) -> Change {
        Change {
            path: "Script.cs".into(),
            action: "Replace",
            before: Some("old".into()),
            after: Some("new".into()),
            before_bytes: old,
            bytes: new,
            mode_changed: false,
            difference,
        }
    }

    #[test]
    fn loss_order_is_stable_and_never_mutates_the_plan() {
        let changes = [
            sample(Difference::Added, 0, 9999),
            sample(Difference::TextLine(3), 8, 8),
            sample(Difference::ModeOnly, 90, 90),
            sample(Difference::Removed, 0, 0),
            sample(Difference::Byte(3), 8, 8),
            sample(Difference::Removed, 1, 0),
            sample(Difference::Byte(3), 15, 8),
        ];
        let indices = |loss_first| {
            Files {
                page: 0,
                loss_first,
                ..Default::default()
            }
            .ordered(&changes)
            .into_iter()
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
        };
        assert_eq!(indices(true), [5, 3, 6, 1, 4, 2, 0]);
        assert_eq!(indices(false), [0, 1, 2, 3, 4, 5, 6]);
        assert!(detail(&changes[1]).contains("Same size · First change at line 3"));
        assert!(detail(&changes[3]).contains("0 B removed"));
        assert!(detail(&changes[6]).contains("15 → 8 B · First change at byte 3"));
    }

    #[test]
    fn navigation_rejects_stale_page_and_order_or_invalid_ranges() {
        let start = Files::default();
        let loss = Files {
            loss_first: true,
            ..start
        };
        let second = Files { page: 1, ..start };
        assert!(start.accepts(start, second, 7));
        assert!(second.accepts(second, loss, 7));
        assert!(!loss.accepts(start, second, 7));
        assert!(!second.accepts(start, loss, 7));
        assert!(!start.accepts(start, second, 6));
        assert!(!start.accepts(start, loss, 1));
        assert!(!loss.accepts(loss, second, 7));
        assert!(!start.accepts(
            start,
            Files {
                page: usize::MAX,
                ..start
            },
            7
        ));
    }

    #[test]
    fn subsets_keep_real_indices_and_cannot_authorize_stale_pages() {
        let mut changes: Vec<_> = (0..8)
            .map(|i| sample(Difference::TextLine(i + 1), 4, 7))
            .collect();
        changes.insert(2, sample(Difference::Removed, 0, 0));
        changes.push(sample(Difference::ModeOnly, 0, 0));
        let all = Files::default();
        let page = Files { page: 1, ..all };
        let removed = Files {
            scope: Scope::Removed,
            ..all
        };
        let replaced = Files {
            scope: Scope::Replaced,
            ..all
        };
        assert_eq!(removed.ordered(&changes)[0].0, 2);
        assert_eq!(Scope::Replaced.count(&changes), 8);
        assert_eq!(Scope::Mode.count(&changes), 1);
        assert!(page.allows(page, removed, &changes));
        assert!(removed.allows(removed, all, &changes));
        assert!(replaced.allows(
            replaced,
            Files {
                page: 1,
                ..replaced
            },
            &changes
        ));
        assert!(!all.allows(page, removed, &changes));
        assert!(!page.allows(page, Files { page: 1, ..removed }, &changes));
        assert!(!removed.allows(removed, Files { page: 1, ..removed }, &changes));
        assert!(!all.allows(
            all,
            Files {
                scope: Scope::Added,
                ..all
            },
            &changes
        ));
        assert!(!all.allows(
            all,
            Files {
                loss_first: true,
                ..removed
            },
            &changes
        ));
        assert_eq!(changed_count(1), "1 changed file");
        assert_eq!(changed_count(0), "0 changed files");
        assert_eq!(changed_count(2), "2 changed files");
    }
}
