//! The note graph: lexical similarity between every pair of notes.
//!
//! Each edge's score blends
//! - **text**: cosine similarity of TF-IDF vectors (title counted twice),
//! - **tags**: IDF-weighted Jaccard overlap, so sharing a rare tag counts
//!   for more than sharing a common one,
//! - **link**: a bonus when either note `[[links]]` to the other.
//!
//! Only each note's strongest `max_neighbors` edges at or above `min_score`
//! are kept, so the graph stays readable.

use crate::note::Note;
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub text_weight: f32,
    pub tag_weight: f32,
    /// Added (capped at 1.0) when the notes link to each other.
    pub link_bonus: f32,
    pub min_score: f32,
    pub max_neighbors: usize,
}

impl Default for Params {
    fn default() -> Self {
        Self { text_weight: 0.6, tag_weight: 0.4, link_bonus: 0.3, min_score: 0.15, max_neighbors: 8 }
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Edge {
    pub source: String,
    pub target: String,
    pub score: f32,
    /// TF-IDF cosine, 0..1.
    pub text: f32,
    /// Weighted tag overlap, 0..1.
    pub tags: f32,
    pub linked: bool,
    pub shared_tags: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Graph {
    pub edges: Vec<Edge>,
    /// id → indices into `edges`, strongest first.
    neighbors: HashMap<String, Vec<usize>>,
}

impl Graph {
    /// Edges touching `id`, strongest first.
    pub fn neighbors(&self, id: &str) -> impl Iterator<Item = &Edge> {
        self.neighbors.get(id).into_iter().flatten().map(|&i| &self.edges[i])
    }

    pub fn degree(&self, id: &str) -> usize {
        self.neighbors.get(id).map_or(0, Vec::len)
    }
}

const STOPWORDS: &[&str] = &[
    "about", "above", "after", "again", "against", "all", "also", "and", "any", "are", "because", "been", "before",
    "being", "below", "between", "both", "but", "can", "could", "did", "does", "doing", "down", "during", "each",
    "few", "for", "from", "further", "had", "has", "have", "having", "her", "here", "hers", "him", "his", "how",
    "into", "its", "itself", "just", "like", "more", "most", "much", "must", "not", "now", "off", "once", "only",
    "other", "our", "out", "over", "own", "same", "she", "should", "some", "such", "than", "that", "the", "their",
    "them", "then", "there", "these", "they", "this", "those", "through", "too", "under", "until", "use", "used",
    "using", "very", "was", "way", "were", "what", "when", "where", "which", "while", "who", "whom", "why", "will",
    "with", "would", "you", "your", "yours", "yet", "get", "got", "one", "two", "may", "might", "make", "made",
    "see", "via", "etc", "thing", "things",
];

/// Lowercased words of 3+ letters, minus stopwords, with plural `s` folded.
pub fn tokenize(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !w.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_lowercase)
        .filter(|w| !STOPWORDS.contains(&w.as_str()))
        .map(|mut w| {
            if w.len() > 4 && w.ends_with('s') && !w.ends_with("ss") {
                w.pop();
            }
            w
        })
}

/// Sparse, L2-normalised TF-IDF vectors, one per note.
fn tfidf(notes: &[&Note]) -> Vec<HashMap<String, f32>> {
    let counts: Vec<HashMap<String, f32>> = notes
        .iter()
        .map(|n| {
            let mut c: HashMap<String, f32> = HashMap::new();
            for t in tokenize(&n.title).chain(tokenize(&n.title)).chain(tokenize(&n.plain_text)) {
                *c.entry(t).or_default() += 1.0;
            }
            c
        })
        .collect();
    let mut df: HashMap<&str, f32> = HashMap::new();
    for c in &counts {
        for t in c.keys() {
            *df.entry(t).or_default() += 1.0;
        }
    }
    let n = notes.len() as f32;
    counts
        .iter()
        .map(|c| {
            let mut v: HashMap<String, f32> = c
                .iter()
                // Sublinear tf; a term in every note gets idf 0 and drops out.
                .map(|(t, &tf)| (t.clone(), (1.0 + tf.ln()) * ((1.0 + n) / (1.0 + df[t.as_str()])).ln()))
                .filter(|(_, w)| *w > 0.0)
                .collect();
            let norm = v.values().map(|w| w * w).sum::<f32>().sqrt();
            if norm > 0.0 {
                v.values_mut().for_each(|w| *w /= norm);
            }
            v
        })
        .collect()
}

/// `resolve` maps a wikilink slug to a note id.
pub fn build(notes: &[&Note], resolve: impl Fn(&str) -> Option<String>, params: Params) -> Graph {
    let n = notes.len();
    if n < 2 {
        return Graph::default();
    }

    // Text: accumulate dot products through an inverted index, so only pairs
    // sharing at least one term are visited.
    let vectors = tfidf(notes);
    let mut postings: HashMap<&str, Vec<(usize, f32)>> = HashMap::new();
    for (i, v) in vectors.iter().enumerate() {
        for (t, &w) in v {
            postings.entry(t).or_default().push((i, w));
        }
    }
    let mut text: HashMap<(usize, usize), f32> = HashMap::new();
    for list in postings.values() {
        for (x, &(i, wi)) in list.iter().enumerate() {
            for &(j, wj) in &list[x + 1..] {
                *text.entry((i.min(j), i.max(j))).or_default() += wi * wj;
            }
        }
    }

    // Tags.
    let mut tag_df: HashMap<&str, f32> = HashMap::new();
    for note in notes {
        for t in &note.tags {
            *tag_df.entry(t).or_default() += 1.0;
        }
    }
    let tag_weight = |t: &str| (1.0 + n as f32 / tag_df[t]).ln();
    let mut tag_pairs: HashSet<(usize, usize)> = HashSet::new();
    let mut by_tag: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, note) in notes.iter().enumerate() {
        for t in &note.tags {
            by_tag.entry(t).or_default().push(i);
        }
    }
    for members in by_tag.values() {
        for (x, &i) in members.iter().enumerate() {
            for &j in &members[x + 1..] {
                tag_pairs.insert((i.min(j), i.max(j)));
            }
        }
    }

    // Links, either direction.
    let index: HashMap<&str, usize> = notes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let mut linked: HashSet<(usize, usize)> = HashSet::new();
    for (i, note) in notes.iter().enumerate() {
        for slug in &note.links {
            if let Some(j) = resolve(slug).and_then(|id| index.get(id.as_str()).copied())
                && i != j
            {
                linked.insert((i.min(j), i.max(j)));
            }
        }
    }

    let pairs: HashSet<(usize, usize)> =
        text.keys().copied().chain(tag_pairs.iter().copied()).chain(linked.iter().copied()).collect();
    let mut candidates: Vec<Edge> = pairs
        .into_iter()
        .filter_map(|(i, j)| {
            let (a, b) = (notes[i], notes[j]);
            let text = text.get(&(i, j)).copied().unwrap_or(0.0).min(1.0);
            let shared: Vec<String> = a.tags.iter().filter(|t| b.tags.contains(t)).cloned().collect();
            let union: f32 = a.tags.iter().chain(b.tags.iter().filter(|t| !a.tags.contains(t))).map(|t| tag_weight(t)).sum();
            // (An empty f32 sum is -0.0, hence the max.)
            let tags = if union > 0.0 { (shared.iter().map(|t| tag_weight(t)).sum::<f32>() / union).max(0.0) } else { 0.0 };
            let is_linked = linked.contains(&(i, j));
            // Tags say nothing about a pair where neither note has any, so
            // don't let their absence drag the score down.
            let mut score = if a.tags.is_empty() && b.tags.is_empty() {
                text
            } else {
                params.text_weight * text + params.tag_weight * tags
            };
            if is_linked {
                score = (score + params.link_bonus).min(1.0);
            }
            (score >= params.min_score).then(|| Edge {
                source: a.id.clone(),
                target: b.id.clone(),
                score,
                text,
                tags,
                linked: is_linked,
                shared_tags: shared,
            })
        })
        .collect();
    candidates.sort_by(|x, y| y.score.total_cmp(&x.score).then_with(|| (&x.source, &x.target).cmp(&(&y.source, &y.target))));

    // Keep an edge if it's among either endpoint's top `max_neighbors`.
    // Explicit links are always kept.
    let mut rank: HashMap<&str, usize> = HashMap::new();
    let mut keep = vec![false; candidates.len()];
    for (k, e) in candidates.iter().enumerate() {
        let ra = rank.entry(&e.source).or_default();
        let a_ok = *ra < params.max_neighbors;
        *ra += 1;
        let rb = rank.entry(&e.target).or_default();
        let b_ok = *rb < params.max_neighbors;
        *rb += 1;
        keep[k] = a_ok || b_ok || e.linked;
    }

    let edges: Vec<Edge> = candidates.into_iter().zip(keep).filter_map(|(e, k)| k.then_some(e)).collect();
    let mut neighbors: HashMap<String, Vec<usize>> = HashMap::new();
    for (k, e) in edges.iter().enumerate() {
        neighbors.entry(e.source.clone()).or_default().push(k);
        neighbors.entry(e.target.clone()).or_default().push(k);
    }
    Graph { edges, neighbors }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::path::Path;

    fn note(slug: &str, text: &str) -> Note {
        let mut n = Note::parse(Path::new(&format!("/n/{slug}.md")), text, Utc::now()).unwrap();
        n.id = slug.to_string();
        n
    }

    fn graph(notes: &[Note], params: Params) -> Graph {
        let refs: Vec<&Note> = notes.iter().collect();
        build(&refs, |s| notes.iter().any(|n| n.slug == s).then(|| s.to_string()), params)
    }

    fn edge<'a>(g: &'a Graph, a: &str, b: &str) -> Option<&'a Edge> {
        g.edges.iter().find(|e| (e.source == a && e.target == b) || (e.source == b && e.target == a))
    }

    #[test]
    fn tokenizer() {
        let t: Vec<_> = tokenize("The Graphs of notes, 2024 and C++ ok").collect();
        assert_eq!(t, vec!["graph", "note"]);
    }

    #[test]
    fn related_text_scores_higher() {
        let notes = vec![
            note("a", "# Rust borrow checker\n\nLifetimes and the borrow checker in rust."),
            note("b", "# Borrow checker tips\n\nFighting the borrow checker with lifetimes."),
            note("c", "# Sourdough\n\nFlour, water, salt and a starter."),
            note("d", "# Bread\n\nBaking bread with a sourdough starter."),
        ];
        let g = graph(&notes, Params::default());
        let ab = edge(&g, "a", "b").expect("a-b");
        assert!(ab.text > 0.3, "{ab:?}");
        assert!(edge(&g, "a", "c").is_none());
        assert!(edge(&g, "c", "d").is_some());
    }

    #[test]
    fn rare_shared_tags_beat_common_ones() {
        let notes = vec![
            note("a", "---\ntags: [common, rare]\n---\nx"),
            note("b", "---\ntags: [common, rare]\n---\ny"),
            note("c", "---\ntags: [common]\n---\nz"),
            note("d", "---\ntags: [common]\n---\nw"),
        ];
        let g = graph(&notes, Params { min_score: 0.0, ..Default::default() });
        let ab = edge(&g, "a", "b").unwrap();
        let cd = edge(&g, "c", "d").unwrap();
        assert_eq!(ab.shared_tags, vec!["common", "rare"]);
        assert!((ab.tags - 1.0).abs() < 1e-6);
        let ac = edge(&g, "a", "c").unwrap();
        assert!(ac.tags < ab.tags && ac.tags > 0.0, "{ac:?}");
        assert!(cd.tags > ac.tags);
    }

    #[test]
    fn links_always_make_an_edge() {
        let notes = vec![note("a", "alpha [[b]]"), note("b", "beta"), note("c", "gamma")];
        let g = graph(&notes, Params { max_neighbors: 0, ..Default::default() });
        let ab = edge(&g, "a", "b").unwrap();
        assert!(ab.linked && ab.score >= 0.3);
        assert_eq!(g.degree("a"), 1);
        assert_eq!(g.degree("c"), 0);
    }

    #[test]
    fn prunes_to_top_neighbors() {
        let mut notes: Vec<Note> = (0..6).map(|i| note(&format!("n{i}"), "---\ntags: [same]\n---\nshared words here")).collect();
        notes.push(note("other", "unrelated"));
        let g = graph(&notes, Params { max_neighbors: 2, ..Default::default() });
        // An edge survives if it's in either endpoint's top 2: every note keeps
        // at least 2, and there are at most 6 × 2 edges (not all 15 pairs).
        assert!(g.edges.len() <= 12, "{}", g.edges.len());
        for i in 0..6 {
            assert!(g.degree(&format!("n{i}")) >= 2);
        }
        assert_eq!(g.degree("other"), 0);
    }
}
