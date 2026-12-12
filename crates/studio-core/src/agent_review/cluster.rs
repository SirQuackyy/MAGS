//! Common failure patterns: a small, deterministic TF-IDF keyword grouping of review feedback,
//! gate messages and blueprint rejections. Each text goes to the cluster of its strongest
//! "anchor" term (a term that occurs in at least two texts); texts without one are left out.
//! Good enough to answer "what keeps going wrong for this role" without an embedding service.

use crate::roles::Role;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureCluster {
    /// Top terms, e.g. "getcomponent · update · cache".
    pub label: String,
    pub count: usize,
    pub roles: Vec<Role>,
    /// Up to three example texts (shortest first, trimmed).
    pub examples: Vec<String>,
}

const STOP: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "to", "in", "on", "for", "with", "is", "are", "was", "were", "be", "it", "this", "that", "these", "those", "as", "at", "by", "from", "not", "no", "but", "if",
    "then", "than", "so", "too", "very", "can", "could", "should", "would", "will", "just", "into", "out", "up", "down", "more", "less", "its", "it's", "has", "have", "had", "do", "does", "did",
    "we", "you", "i", "they", "them", "their", "our", "your", "my", "me", "please", "also", "all", "any", "some", "use", "uses", "used", "need", "needs", "make", "made", "fix", "file", "line",
    "assets", "project", "scripts", "cs", "new", "one", "two", "only", "still", "again", "via", "see", "per", "each", "there", "here", "what", "which", "when", "where", "how", "why",
];

/// Lower-case word tokens (letters/digits/_), length 3..=30, minus stop words and pure numbers.
pub fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map(|w| w.to_lowercase())
        .filter(|w| (3..=30).contains(&w.chars().count()) && !w.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(&w.as_str()))
        .collect()
}

/// Group `texts` (with their roles) into at most `max` clusters, biggest first.
pub fn cluster(texts: &[(Option<Role>, String)], max: usize) -> Vec<FailureCluster> {
    let docs: Vec<Vec<String>> = texts.iter().map(|(_, t)| tokens(t)).collect();
    let n = docs.len() as f64;
    if docs.is_empty() {
        return vec![];
    }
    let mut df: BTreeMap<&str, usize> = BTreeMap::new();
    for d in &docs {
        for t in d.iter().map(String::as_str).collect::<BTreeSet<_>>() {
            *df.entry(t).or_insert(0) += 1;
        }
    }
    // terms in every text say nothing; terms in one text don't group anything
    let anchor_ok = |t: &str| df.get(t).is_some_and(|&c| c >= 2 && (c as f64) < n.max(3.0) * 0.9);
    let idf = |t: &str| (n / *df.get(t).unwrap_or(&1) as f64).ln() + 1.0;
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, d) in docs.iter().enumerate() {
        let mut tf: BTreeMap<&str, usize> = BTreeMap::new();
        for t in d {
            *tf.entry(t.as_str()).or_insert(0) += 1;
        }
        // strongest anchor: highest tf·idf weighted by how many texts share it, ties by name
        let best = tf
            .iter()
            .filter(|(t, _)| anchor_ok(t))
            .map(|(t, c)| (*t, *c as f64 * idf(t) * (*df.get(t).unwrap_or(&1) as f64).ln_1p()))
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(a.0)));
        if let Some((t, _)) = best {
            groups.entry(t.to_owned()).or_default().push(i);
        }
    }
    let mut out: Vec<FailureCluster> = groups
        .into_iter()
        .filter(|(_, ix)| ix.len() >= 2)
        .map(|(anchor, ix)| {
            // label: the anchor plus the two terms most shared inside the cluster
            let mut inner: BTreeMap<&str, usize> = BTreeMap::new();
            for &i in &ix {
                for t in docs[i].iter().map(String::as_str).collect::<BTreeSet<_>>() {
                    if t != anchor {
                        *inner.entry(t).or_insert(0) += 1;
                    }
                }
            }
            let mut extra: Vec<(&str, usize)> = inner.into_iter().filter(|(_, c)| *c >= 2).collect();
            extra.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
            let mut label = vec![anchor.clone()];
            label.extend(extra.iter().take(2).map(|(t, _)| t.to_string()));
            let roles: BTreeSet<Role> = ix.iter().filter_map(|&i| texts[i].0).collect();
            let mut ex: Vec<String> = ix.iter().map(|&i| texts[i].1.trim().chars().take(200).collect::<String>()).collect();
            ex.sort_by_key(|e| e.len());
            ex.dedup();
            FailureCluster { label: label.join(" · "), count: ix.len(), roles: roles.into_iter().collect(), examples: ex.into_iter().take(3).collect() }
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
    out.truncate(max);
    out
}
