//! Align the three bounded index excerpts, never the working file. All work
//! runs alongside blob decoding on the background executor. A full pair of
//! 1,024-line excerpts uses 1,025² u16 cells, released before the next pair.
use std::collections::HashMap;

const LIMIT: usize = 1024;
type Row = [Option<usize>; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Same,
    Added,
    Removed,
    Replaced,
}

#[derive(Default)]
pub(super) struct Aligned {
    pub(super) rows: Vec<Row>,
    pub(super) blocks: Vec<usize>,
    // Added, removed and replaced against the common base for each side.
    pub(super) counts: [[usize; 3]; 2],
}

struct Projection {
    matched: Vec<Option<usize>>,
    inserted: Vec<Vec<usize>>,
}

// Longest common subsequence anchors. Zip differing runs between anchors
// into substitutions first, then keep every remaining insertion/deletion.
fn project(a: &[u16], b: &[u16]) -> Projection {
    let width = b.len() + 1;
    let mut lengths = vec![0u16; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        let start = i * width;
        for j in (0..b.len()).rev() {
            let p = start + j;
            lengths[p] = if a[i] == b[j] {
                1 + lengths[p + width + 1]
            } else {
                lengths[p + width].max(lengths[p + 1])
            };
        }
    }
    let mut result = Projection {
        matched: vec![None; a.len()],
        inserted: vec![Vec::new(); a.len() + 1],
    };
    let (mut i, mut j) = (0, 0);
    loop {
        let (ia, ib) = (i, j);
        while i < a.len() && j < b.len() && a[i] != b[j] {
            let p = i * width + j;
            if lengths[p + width] >= lengths[p + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
        let end = i == a.len() || j == b.len();
        if end {
            i = a.len();
            j = b.len();
        }
        let edits = (i - ia).min(j - ib);
        for k in 0..edits {
            result.matched[ia + k] = Some(ib + k);
        }
        result.inserted[i].extend(ib + edits..j);
        if end {
            break;
        }
        result.matched[i] = Some(j);
        i += 1;
        j += 1;
    }
    result
}

pub(super) fn change<T: Eq>(base: Option<&T>, side: Option<&T>) -> Change {
    match (base, side) {
        (None, Some(_)) => Change::Added,
        (Some(_), None) => Change::Removed,
        (Some(a), Some(b)) if a != b => Change::Replaced,
        _ => Change::Same,
    }
}

impl Aligned {
    pub(super) fn new(text: [&[String]; 3]) -> Option<Self> {
        if text.iter().any(|s| s.len() > LIMIT) {
            return None;
        }
        // Symbols avoid rescanning long common prefixes in the quadratic step.
        let mut symbols = HashMap::new();
        let ids = text.map(|lines| {
            lines
                .iter()
                .map(|line| {
                    let key = symbols.len() as u16;
                    *symbols.entry(line.as_str()).or_insert(key)
                })
                .collect::<Vec<_>>()
        });
        let ours = project(&ids[0], &ids[1]);
        let theirs = project(&ids[0], &ids[2]);
        let mut aligned = Self::default();
        let mut editing = false;
        for i in 0..=ids[0].len() {
            let left = &ours.inserted[i];
            let right = &theirs.inserted[i];
            if !left.is_empty() || !right.is_empty() {
                // Align concurrent additions at the same anchor with each
                // other, including the case of two new files with no base.
                let projection = project(
                    &left.iter().map(|&k| ids[1][k]).collect::<Vec<_>>(),
                    &right.iter().map(|&k| ids[2][k]).collect::<Vec<_>>(),
                );
                for (p, inserted) in projection.inserted.iter().enumerate() {
                    for &k in inserted {
                        aligned.push([None, None, Some(right[k])], &ids, &mut editing);
                    }
                    if let Some(&l) = left.get(p) {
                        aligned.push(
                            [None, Some(l), projection.matched[p].map(|k| right[k])],
                            &ids,
                            &mut editing,
                        );
                    }
                }
            }
            if i < ids[0].len() {
                aligned.push(
                    [Some(i), ours.matched[i], theirs.matched[i]],
                    &ids,
                    &mut editing,
                );
            }
        }
        Some(aligned)
    }
    fn push(&mut self, row: Row, ids: &[Vec<u16>; 3], editing: &mut bool) {
        let mut changed = false;
        for side in 1..=2 {
            let count = match change(row[0].map(|i| &ids[0][i]), row[side].map(|i| &ids[side][i])) {
                Change::Same => continue,
                Change::Added => 0,
                Change::Removed => 1,
                Change::Replaced => 2,
            };
            self.counts[side - 1][count] += 1;
            changed = true;
        }
        if changed && !*editing {
            self.blocks.push(self.rows.len());
        }
        *editing = changed;
        self.rows.push(row);
    }
    pub(super) fn starts(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.blocks.iter().map(|n| n.saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn alignment(a: &str, b: &str, c: &str) -> Aligned {
        let parts = [a, b, c].map(|s| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
        Aligned::new(parts.each_ref().map(Vec::as_slice)).unwrap()
    }
    #[test]
    fn insertion_does_not_mark_the_rest_of_the_file() {
        let result = alignment("A B C D E F G", "A new B C D E F G", "A B C D F ! G");
        assert_eq!(result.counts, [[1, 0, 0], [1, 1, 0]]);
        assert_eq!(result.blocks, [1, 5, 7]);
        assert_eq!(result.starts().collect::<Vec<_>>(), [0, 4, 6]);
        assert_eq!(result.rows[1], [None, Some(1), None]);
        assert_eq!(result.rows.last(), Some(&[Some(6), Some(7), Some(6)]));
    }
    #[test]
    fn replacements_and_shared_insertions_preserve_every_stage() {
        let result = alignment("A B C", "A X C z", "A Y C extra z");
        assert_eq!(result.counts, [[1, 0, 1], [2, 0, 1]]);
        assert_eq!(result.rows[1], [Some(1), Some(1), Some(1)]);
        assert_eq!(result.rows.last(), Some(&[None, Some(3), Some(4)]));
        let added = alignment("", "same end", "only same end");
        assert_eq!(
            added.rows,
            [
                [None, None, Some(0)],
                [None, Some(0), Some(1)],
                [None, Some(1), Some(2)]
            ]
        );
        let absent = alignment("A B", "", "A B");
        assert_eq!(absent.counts, [[0, 2, 0], [0, 0, 0]]);
    }
    #[test]
    fn repeated_lines_noop_and_input_bounds() {
        let same = alignment("a a a", "a a a", "a a a");
        assert!(same.blocks.is_empty());
        let repeated = alignment("a b b a c", "a b a c", "a b b b a c");
        assert_eq!(repeated.counts, [[0, 1, 0], [1, 0, 0]]);
        let mut max = vec!["A".to_owned(); LIMIT];
        let minus = vec!["B".to_owned(); LIMIT];
        let wide = Aligned::new([&max, &minus, &max]).unwrap();
        assert_eq!(wide.counts, [[0, 0, LIMIT], [0, 0, 0]]);
        max.push("A".into());
        assert!(Aligned::new([&max, &minus, &max]).is_none());
    }
    #[test]
    fn each_column_round_trips_for_all_short_binary_inputs() {
        let inputs: Vec<Vec<String>> = (1..16usize)
            .map(|n| (0..n.ilog2()).map(|k| ((n >> k) & 1).to_string()).collect())
            .collect();
        for a in &inputs {
            for b in &inputs {
                for c in &inputs {
                    let items = [a.as_slice(), b.as_slice(), c.as_slice()];
                    let aligned = Aligned::new(items).unwrap();
                    for side in 0..3 {
                        let recovered = aligned
                            .rows
                            .iter()
                            .filter_map(|row| row[side])
                            .collect::<Vec<_>>();
                        assert_eq!(recovered, (0..items[side].len()).collect::<Vec<_>>());
                    }
                    assert!(aligned.rows.iter().all(|r| r.iter().any(Option::is_some)));
                    assert_eq!(aligned.blocks.is_empty(), a == b && b == c);
                }
            }
        }
    }
}
