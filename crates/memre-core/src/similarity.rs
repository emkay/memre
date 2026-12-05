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
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Tuning for the graph; the `[similarity]` section of `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Params {
    /// How much shared wording counts (0..1).
    pub text_weight: f32,
    /// How much shared tags count (0..1).
    pub tag_weight: f32,
    /// Added (capped at 1.0) when the notes link to each other.
    pub link_bonus: f32,
    /// Edges scoring below this are dropped (links always stay).
    pub min_score: f32,
    /// Each note keeps at most this many of its strongest edges.
    pub max_neighbors: usize,
}

impl Params {
    /// Reject values that can't be meant (a negative weight, a cutoff above 1).
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("text_weight", self.text_weight),
            ("tag_weight", self.tag_weight),
            ("link_bonus", self.link_bonus),
            ("min_score", self.min_score),
        ] {
            if !(0.0..=1.0).contains(&value) {
                bail!("similarity.{name} must be between 0 and 1, not {value}");
            }
        }
        Ok(())
    }
}

impl Default for Params {
    fn default() -> Self {
        // min_score 0.10: measured on a realistic set of notes, lower cutoffs
        // mostly add pairs that only share a broad tag (#recipe, #reference).
        Self { text_weight: 0.6, tag_weight: 0.4, link_bonus: 0.3, min_score: 0.10, max_neighbors: 8 }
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

/// Sparse, L2-normalised TF-IDF vectors, one per note. Sorted by term so
/// every float sum below runs in the same order and scores are identical
/// from run to run.
fn tfidf(notes: &[&Note]) -> Vec<BTreeMap<String, f32>> {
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
            let mut v: BTreeMap<String, f32> = c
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

/// Note indices `(i, j)` with `i < j`.
type Pair = (usize, usize);

fn pair(i: usize, j: usize) -> Pair {
    (i.min(j), i.max(j))
}

/// Every pair from `members` (indices of notes sharing something).
fn pairs_within(members: &[usize]) -> impl Iterator<Item = Pair> + '_ {
    members.iter().enumerate().flat_map(move |(x, &i)| members[x + 1..].iter().map(move |&j| pair(i, j)))
}

/// Build the graph. `resolve` maps a wikilink slug to a note id.
pub fn build(notes: &[&Note], resolve: impl Fn(&str) -> Option<String>, params: Params) -> Graph {
    if notes.len() < 2 {
        return Graph::default();
    }
    let text = text_scores(notes);
    let tags = TagWeights::new(notes);
    let linked = linked_pairs(notes, resolve);

    // Score every pair that shares a term, a tag or a link.
    let candidates: HashSet<Pair> = text.keys().copied().chain(tags.pairs()).chain(linked.iter().copied()).collect();
    let mut edges: Vec<Edge> = candidates
        .into_iter()
        .map(|(i, j)| score_pair(notes[i], notes[j], text.get(&(i, j)).copied().unwrap_or(0.0), &tags, linked.contains(&(i, j)), params))
        .filter(|e| e.score >= params.min_score)
        .collect();
    edges.sort_by(|x, y| y.score.total_cmp(&x.score).then_with(|| (&x.source, &x.target).cmp(&(&y.source, &y.target))));

    let edges = prune(edges, params.max_neighbors);
    let mut neighbors: HashMap<String, Vec<usize>> = HashMap::new();
    for (k, e) in edges.iter().enumerate() {
        neighbors.entry(e.source.clone()).or_default().push(k);
        neighbors.entry(e.target.clone()).or_default().push(k);
    }
    Graph { edges, neighbors }
}

/// TF-IDF cosine for every pair sharing at least one term, accumulated
/// through an inverted index so unrelated pairs are never visited.
fn text_scores(notes: &[&Note]) -> HashMap<Pair, f32> {
    let vectors = tfidf(notes);
    let mut postings: BTreeMap<&str, Vec<(usize, f32)>> = BTreeMap::new();
    for (i, v) in vectors.iter().enumerate() {
        for (term, &w) in v {
            postings.entry(term).or_default().push((i, w));
        }
    }
    let mut scores: HashMap<Pair, f32> = HashMap::new();
    for list in postings.values() {
        for (x, &(i, wi)) in list.iter().enumerate() {
            for &(j, wj) in &list[x + 1..] {
                *scores.entry(pair(i, j)).or_default() += wi * wj;
            }
        }
    }
    scores
}

/// Tag rarity across the notes: a tag on few notes weighs more.
struct TagWeights<'a> {
    notes: usize,
    df: HashMap<&'a str, f32>,
    members: HashMap<&'a str, Vec<usize>>,
}

impl<'a> TagWeights<'a> {
    fn new(notes: &[&'a Note]) -> Self {
        let mut df: HashMap<&str, f32> = HashMap::new();
        let mut members: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, note) in notes.iter().enumerate() {
            for tag in &note.tags {
                *df.entry(tag).or_default() += 1.0;
                members.entry(tag).or_default().push(i);
            }
        }
        TagWeights { notes: notes.len(), df, members }
    }

    fn weight(&self, tag: &str) -> f32 {
        (1.0 + self.notes as f32 / self.df[tag]).ln()
    }

    /// Pairs of notes sharing at least one tag.
    fn pairs(&self) -> impl Iterator<Item = Pair> + '_ {
        self.members.values().flat_map(|m| pairs_within(m))
    }

    /// Weighted Jaccard overlap (0..1) and the shared tags.
    fn overlap(&self, a: &Note, b: &Note) -> (f32, Vec<String>) {
        let shared: Vec<String> = a.tags.iter().filter(|t| b.tags.contains(t)).cloned().collect();
        let union: f32 = a.tags.iter().chain(b.tags.iter().filter(|t| !a.tags.contains(t))).map(|t| self.weight(t)).sum();
        if union <= 0.0 {
            return (0.0, shared);
        }
        // An empty f32 sum is -0.0, hence the max.
        let score = (shared.iter().map(|t| self.weight(t)).sum::<f32>() / union).max(0.0);
        (score, shared)
    }
}

/// Pairs where either note `[[links]]` to the other.
fn linked_pairs(notes: &[&Note], resolve: impl Fn(&str) -> Option<String>) -> HashSet<Pair> {
    let index: HashMap<&str, usize> = notes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let mut linked = HashSet::new();
    for (i, note) in notes.iter().enumerate() {
        for slug in &note.links {
            if let Some(j) = resolve(slug).and_then(|id| index.get(id.as_str()).copied())
                && i != j
            {
                linked.insert(pair(i, j));
            }
        }
    }
    linked
}

fn score_pair(a: &Note, b: &Note, text: f32, tags: &TagWeights, linked: bool, params: Params) -> Edge {
    let text = text.min(1.0);
    let (tag_score, shared_tags) = tags.overlap(a, b);
    // Tags say nothing about a pair where neither note has any, so don't let
    // their absence drag the score down.
    let mut score = if a.tags.is_empty() && b.tags.is_empty() {
        text
    } else {
        params.text_weight * text + params.tag_weight * tag_score
    };
    if linked {
        score = (score + params.link_bonus).min(1.0);
    }
    Edge { source: a.id.clone(), target: b.id.clone(), score, text, tags: tag_score, linked, shared_tags }
}

/// Keep an edge if it's among either endpoint's strongest `max_neighbors`
/// (`edges` must be sorted strongest first). Explicit links always stay.
fn prune(edges: Vec<Edge>, max_neighbors: usize) -> Vec<Edge> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    edges
        .into_iter()
        .filter(|e| {
            let mut within = |id: &str| {
                let count = seen.entry(id.to_string()).or_default();
                *count += 1;
                *count <= max_neighbors
            };
            // Count both ends; don't short-circuit.
            let a = within(&e.source);
            let b = within(&e.target);
            a || b || e.linked
        })
        .collect()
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

    /// Every HashMap gets its own random seed, so two builds in one process
    /// would differ in the last float bits if any sum depended on hash order.
    #[test]
    fn scores_are_identical_between_builds() {
        // Varied vocabulary and counts, so the order floats are added in
        // actually changes the low bits.
        let notes: Vec<Note> = (0..30)
            .map(|i: usize| {
                let words: Vec<String> = (0..25).map(|k| format!("word{}", (i * 7 + k * k * 3) % 61)).collect();
                note(&format!("n{i}"), &format!("---\ntags: [t{}, common]\n---\n{}", i % 4, words.join(" ")))
            })
            .collect();
        let a = graph(&notes, Params::default());
        let b = graph(&notes, Params::default());
        let bits = |g: &Graph| g.edges.iter().map(|e| (e.source.clone(), e.target.clone(), e.score.to_bits(), e.text.to_bits())).collect::<Vec<_>>();
        assert!(!a.edges.is_empty());
        assert_eq!(bits(&a), bits(&b));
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
