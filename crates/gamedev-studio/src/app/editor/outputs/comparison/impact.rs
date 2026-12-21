//! Order the presentation only. The reviewed file list and its digests stay
//! in their original order for import, recovery and every later decision.
use super::*;
use std::cmp::Reverse;
use studio_core::review::IncludedFile;

pub(in super::super) fn size(bytes: u128) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.2} MiB", bytes as f64 / (1024. * 1024.))
    }
}

fn delta(change: &ImportChange) -> i128 {
    i128::from(change.proposed.bytes) - i128::from(change.current.as_ref().map_or(0, |f| f.bytes))
}

fn signed(amount: i128) -> String {
    if amount == 0 {
        return "0 B".into();
    }
    let sign = if amount > 0 { "+" } else { "−" };
    format!("{sign}{}", size(amount.unsigned_abs()))
}

pub(in super::super) fn difference(change: &ImportChange) -> String {
    match (&change.current, delta(change)) {
        (Some(now), 0) if now == &change.proposed => String::new(),
        (Some(_), 0) => " · Same size".into(),
        (_, n) => format!(" · {}", signed(n)),
    }
}

/// Only report a delta when the entire adjacent manifest still agrees.
fn matches(files: &[IncludedFile], rows: &[ImportChange]) -> bool {
    !files.is_empty()
        && files.len() == rows.len()
        && files
            .iter()
            .zip(rows)
            .all(|(file, row)| *file == row.proposed)
        && files.windows(2).all(|w| w[0].name < w[1].name)
}

fn order(rows: &[ImportChange], impact: bool) -> Vec<usize> {
    let mut indices: Vec<_> = (0..rows.len()).collect();
    if impact {
        indices.sort_by_key(|&i| {
            let row = &rows[i];
            // A same-length replacement or an empty new file is a change too.
            (
                row.current.as_ref() == Some(&row.proposed),
                Reverse(delta(row).unsigned_abs()),
            )
        });
    }
    indices
}

impl Comparison {
    pub(in super::super) fn companions<'a>(
        &'a self,
        files: &[IncludedFile],
    ) -> Option<(&'a [ImportChange], Vec<usize>)> {
        let rows = self.plan.files.get(1..)?;
        (self.selected == 0 && matches(files, rows)).then(|| (rows, order(rows, self.impact_first)))
    }

    pub(in super::super) fn sibling_order(&self, files: &[IncludedFile]) -> Option<Vec<usize>> {
        let rows = self.plan.files.get(1..)?;
        (self.selected != 0 && matches(files, rows)).then(|| order(rows, self.impact_first))
    }

    pub(in super::super) fn summary(&self) -> (String, String) {
        let mut added = 0;
        let mut replaced = 0;
        let mut before = 0u128;
        let mut after = 0u128;
        for f in &self.plan.files {
            match &f.current {
                None => added += 1,
                Some(now) if now != &f.proposed => replaced += 1,
                _ => {}
            }
            before += u128::from(f.current.as_ref().map_or(0, |v| v.bytes));
            after += u128::from(f.proposed.bytes);
        }
        (
            format!(
                "{added} new · {replaced} replaced · {} unchanged",
                self.plan.files.len() - added - replaced
            ),
            format!(
                "{} → {} ({})",
                size(before),
                size(after),
                signed(after as i128 - before as i128)
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, bytes: u64) -> IncludedFile {
        IncludedFile {
            name: name.into(),
            bytes,
            sha256: "a".repeat(64),
        }
    }
    fn sample(name: &str, old: Option<u64>, new: u64) -> ImportChange {
        ImportChange {
            destination: format!("Assets/{name}"),
            current: old.map(|n| file(name, n)),
            proposed: file(name, new),
        }
    }

    #[test]
    fn impact_is_stable_includes_equal_size_replacements_and_never_changes_the_manifest() {
        let mut rows = vec![
            sample("a", Some(50), 50),
            sample("b", Some(10), 10),
            sample("c", None, 4),
            sample("d", Some(20), 3),
            sample("e", None, 17),
            sample("f", None, 0),
        ];
        rows[1].proposed.sha256 = "b".repeat(64);
        let saved = rows.clone();
        assert_eq!(order(&rows, true), [3, 4, 2, 1, 5, 0]);
        assert_eq!(order(&rows, false), [0, 1, 2, 3, 4, 5]);
        assert_eq!(rows, saved);
        assert_eq!(difference(&rows[0]), "");
        assert_eq!(difference(&rows[1]), " · Same size");
        assert_eq!(difference(&rows[3]), " · −17 B");
        assert_eq!(difference(&rows[5]), " · 0 B");
    }

    #[test]
    fn no_partial_pairing_on_reordering_duplicates_or_digest_drift() {
        let rows = [sample("a", None, 1), sample("b", None, 1)];
        let mut files = rows.clone().map(|r| r.proposed);
        assert!(matches(&files, &rows));
        assert!(!matches(&files[..1], &rows));
        files.swap(0, 1);
        assert!(!matches(&files, &rows));
        files.swap(0, 1);
        files[0].sha256 = "b".repeat(64);
        assert!(!matches(&files, &rows));
        let same = [rows[0].clone(), rows[0].clone()];
        assert!(!matches(&same.clone().map(|r| r.proposed), &same));
    }

    #[test]
    fn full_width_signed_sizes_do_not_wrap_or_round_small_changes_to_zero() {
        assert_eq!(signed(-1), "−1 B");
        assert_eq!(signed(0), "0 B");
        assert_eq!(signed(1024), "+1.0 KiB");
        assert_eq!(signed(1048576), "+1.00 MiB");
        assert_eq!(
            delta(&sample("a", Some(u64::MAX), 0)),
            -i128::from(u64::MAX)
        );
    }
}
