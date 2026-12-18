//! Bounded local retrieval. Learn term vectors from co-occurrence in prior
//! project tasks using random indexing. No prompts leave the machine.
//! Similarity is evidence for review, never a scheduling or approval gate.
use std::cmp::Reverse;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, BinaryHeap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
fn hash<T: Hash + ?Sized>(x: &T) -> u64 {
    let mut h = DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}
const D: usize = 96;
type Vector = [f32; D];
fn unit(v: &mut Vector) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(0.0001);
    for x in v {
        *x /= norm
    }
}
fn cosine(a: &Vector, b: &Vector) -> i32 {
    (a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() * 10000.).round() as i32
}
// Keep the former approximate path available for reproducible comparisons only.
// The production window is bounded to 512. Rebuilding this graph per query was
// more expensive than exact scoring and could miss a true top-eight result.
#[cfg(test)]
// Keep the top layer sparse and cap the number of outgoing links per node.
#[derive(Default)]
struct Network {
    vectors: Vec<Vector>,
    links: Vec<Vec<Vec<usize>>>,
    entry: usize,
}
#[cfg(test)]
impl Network {
    fn beam(&self, q: &Vector, entry: usize, level: usize, ef: usize) -> Vec<(i32, usize)> {
        let first = (cosine(q, &self.vectors[entry]), entry);
        let mut best = BinaryHeap::from([Reverse(first)]);
        let mut todo = BinaryHeap::from([first]);
        let mut seen = HashSet::from([entry]);
        while let Some((score, i)) = todo.pop() {
            if best.len() == ef && score < best.peek().unwrap().0 .0 {
                break;
            }
            for &n in &self.links[i][level] {
                if !seen.insert(n) {
                    continue;
                }
                let hit = (cosine(q, &self.vectors[n]), n);
                if best.len() < ef || hit > best.peek().unwrap().0 {
                    todo.push(hit);
                    best.push(Reverse(hit));
                    if best.len() > ef {
                        best.pop();
                    }
                }
            }
        }
        best.into_sorted_vec().into_iter().map(|v| v.0).collect()
    }
    fn insert(&mut self, v: Vector) {
        let k = self.vectors.len();
        let height = (hash(&k).trailing_zeros() as usize / 2).min(6) + 1;
        let mut levels = vec![vec![]; height];
        let mut at = self.entry;
        let top = if k == 0 { 0 } else { self.links[at].len() };
        self.vectors.push(v);
        for level in (0..top).rev() {
            let nearest = self.beam(&v, at, level, if level >= height { 1 } else { 16 });
            at = nearest[0].1;
            if level >= height {
                continue;
            }
            for (_, i) in nearest.into_iter().take(8) {
                levels[level].push(i);
                let links = &mut self.links[i][level];
                links.push(k);
                if links.len() > 12 {
                    links.sort_by_cached_key(|j| {
                        Reverse(cosine(&self.vectors[i], &self.vectors[*j]))
                    });
                    links.truncate(12);
                }
            }
        }
        self.links.push(levels);
        if height > top {
            self.entry = k
        }
    }
    fn search(&self, q: &Vector) -> Vec<(i32, usize)> {
        if self.links.is_empty() {
            return vec![];
        }
        let mut at = self.entry;
        for level in (1..self.links[at].len()).rev() {
            at = self.beam(q, at, level, 1)[0].1
        }
        self.beam(q, at, 0, 32)
    }
}
/// The complete representation is immutable after build. Document positions and
/// corpus frequencies both affect the weights, so a single insertion invalidates
/// every vector. A deterministic limit also bounds adversarial vocabularies.
#[derive(Default)]
pub(super) struct Encoder {
    terms: HashMap<String, (usize, Vector)>,
    vectors: Vec<Vector>,
}
impl Encoder {
    pub(super) fn build(sets: &[HashSet<String>]) -> Self {
        if sets.len() < 3 {
            return Self::default();
        }
        let mut out = Self::default();
        for (i, doc) in sets.iter().enumerate() {
            let basis = (0..8).map(|j| hash(&(i, j))).collect::<Vec<_>>();
            for key in doc.iter().collect::<BTreeSet<_>>() {
                if out.terms.len() >= 32768 && !out.terms.contains_key(key) {
                    continue;
                }
                let (count, v) = out.terms.entry(key.clone()).or_insert((0, [0.; D]));
                *count += 1;
                for &h in &basis {
                    v[(h as usize) % D] += if h >> 63 == 0 { 1. } else { -1. }
                }
            }
        }
        for (count, v) in out.terms.values_mut() {
            unit(v);
            let weight = ((sets.len() + 1) as f32 / (*count + 1) as f32).ln();
            for x in v {
                *x *= weight;
            }
        }
        out.vectors = sets.iter().map(|doc| out.encode(doc)).collect();
        out
    }
    fn encode(&self, doc: &HashSet<String>) -> Vector {
        let mut v = [0.; D];
        for key in doc.iter().collect::<BTreeSet<_>>() {
            if let Some((_, data)) = self.terms.get(key.as_str()) {
                for (x, y) in v.iter_mut().zip(data) {
                    *x += y;
                }
            }
        }
        unit(&mut v);
        v
    }
    pub(super) fn search(&self, q: &HashSet<String>) -> Vec<(usize, usize)> {
        let needle = self.encode(q);
        let mut top = BinaryHeap::with_capacity(9);
        for (i, v) in self.vectors.iter().enumerate() {
            let score = cosine(&needle, v);
            if score >= 3400 {
                top.push(Reverse((score as usize, i)));
                if top.len() > 8 {
                    top.pop();
                }
            }
        }
        top.into_sorted_vec().into_iter().map(|hit| hit.0).collect()
    }
}
// MinHash banding limits comparisons. Confirm every hit with the actual
// bigram Jaccard score so a hash collision cannot identify a duplicate.
#[derive(Default)]
pub(super) struct Similar {
    bins: HashMap<(usize, [u64; 3]), Vec<usize>>,
    rows: Vec<(String, BTreeSet<(String, String)>)>,
}
impl Similar {
    pub fn add(&mut self, id: &str, body: &str) -> Vec<String> {
        let words: Vec<_> = body
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .take(600)
            .map(str::to_lowercase)
            .collect();
        if words.len() < 10 {
            return vec![];
        }
        let shingles: BTreeSet<_> = words
            .windows(2)
            .map(|v| (v[0].clone(), v[1].clone()))
            .collect();
        let mut sig = [u64::MAX; 48];
        for shingle in &shingles {
            let h = hash(shingle);
            for (i, v) in sig.iter_mut().enumerate() {
                *v = (*v).min(hash(&(h, i)));
            }
        }
        let mut candidates = BTreeSet::new();
        for (i, part) in sig.chunks_exact(3).enumerate() {
            let list = self
                .bins
                .entry((i, [part[0], part[1], part[2]]))
                .or_default();
            candidates.extend(list.iter().rev().take(64).copied());
            list.push(self.rows.len());
        }
        let mut hits = vec![];
        for k in candidates {
            let (peer, s) = &self.rows[k];
            let overlap = s.intersection(&shingles).count();
            if overlap * 100 >= 78 * (s.len() + shingles.len() - overlap) {
                hits.push(peer.clone())
            }
        }
        self.rows.push((id.into(), shingles));
        hits
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neighbors_are_sorted_and_self_match() {
        let mut n = Network::default();
        for i in 0..96 {
            let mut v = [0.; D];
            v[i] = 1.;
            v[(i + 1) % D] = 0.3;
            unit(&mut v);
            n.insert(v)
        }
        assert_eq!(n.search(&n.vectors[35])[0].1, 35);
        assert!(n.links[n.entry].len() > 1);
    }
    fn corpus(size: usize) -> Vec<HashSet<String>> {
        (0..size)
            .map(|i| {
                (0..35)
                    .map(|j| format!("module-{}", (i * 41 + j * 7) % 313))
                    .chain([format!("system-{i}")])
                    .collect()
            })
            .collect()
    }
    #[test]
    fn exact_matches_full_scan_and_stable_tie_order() {
        for size in [0, 2, 3, 32, 128, 512] {
            let sets = corpus(size);
            let encoder = Encoder::build(&sets);
            for q in sets.iter().step_by(11) {
                let query = encoder.encode(q);
                let mut expected = encoder
                    .vectors
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| {
                        let score = cosine(&query, v);
                        (score >= 3400).then_some((score as usize, i))
                    })
                    .collect::<Vec<_>>();
                expected.sort_unstable_by(|a, b| b.cmp(a));
                expected.truncate(8);
                assert_eq!(encoder.search(q), expected);
            }
        }
    }
    #[test]
    #[ignore = "isolated synthetic timing comparison, run with --ignored --nocapture"]
    fn retrieval_benchmark() {
        for size in [32, 72, 128, 256, 512] {
            let sets = corpus(size);
            let start = std::time::Instant::now();
            let encoder = Encoder::build(&sets);
            let build = start.elapsed();
            let mut graph = Network::default();
            let start = std::time::Instant::now();
            for &v in &encoder.vectors {
                graph.insert(v);
            }
            let graph_build = start.elapsed();
            let start = std::time::Instant::now();
            let exact = sets
                .iter()
                .take(32)
                .map(|q| encoder.search(q))
                .collect::<Vec<_>>();
            let exact_time = start.elapsed();
            let start = std::time::Instant::now();
            let approx = sets
                .iter()
                .take(32)
                .map(|q| {
                    graph
                        .search(&encoder.encode(q))
                        .into_iter()
                        .filter(|(s, _)| *s >= 3400)
                        .take(8)
                        .map(|(s, i)| (s as usize, i))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            let approx_time = start.elapsed();
            let matched = exact
                .iter()
                .zip(&approx)
                .map(|(a, b)| a.iter().filter(|hit| b.contains(hit)).count())
                .sum::<usize>();
            println!("n={size} encode={build:?} graph_build={graph_build:?} exact32={exact_time:?} graph32={approx_time:?} recall={matched}/{}",exact.iter().map(Vec::len).sum::<usize>());
        }
    }
    #[test]
    fn similar_wording_is_advisory() {
        let mut s = Similar::default();
        let task="build one shared dispatcher for asset import retries with stable ids and exact scope for each verified revision";
        assert!(s.add("a", task).is_empty());
        assert_eq!(s.add("b", &format!("{task} today")), ["a"]);
        assert!(s
            .add(
                "c",
                "show a scene with the new model and enable two buttons for the character"
            )
            .is_empty());
    }
}
