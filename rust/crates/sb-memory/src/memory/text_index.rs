//! `memory/text-index.ts`: term extraction and TF-IDF scoring.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use sb_js::json::{Object, Value};

use super::js_math;

const STOP_WORDS: &[&str] = &[
    // English
    "a",
    "an",
    "the",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "being",
    "have",
    "has",
    "had",
    "do",
    "does",
    "did",
    "will",
    "would",
    "shall",
    "should",
    "may",
    "might",
    "can",
    "could",
    "must",
    "need",
    "to",
    "of",
    "in",
    "for",
    "on",
    "with",
    "at",
    "by",
    "from",
    "as",
    "into",
    "through",
    "during",
    "before",
    "after",
    "above",
    "below",
    "between",
    "out",
    "off",
    "over",
    "under",
    "again",
    "further",
    "then",
    "once",
    "here",
    "there",
    "when",
    "where",
    "why",
    "how",
    "all",
    "both",
    "each",
    "few",
    "more",
    "most",
    "other",
    "some",
    "such",
    "no",
    "nor",
    "not",
    "only",
    "own",
    "same",
    "so",
    "than",
    "too",
    "very",
    "just",
    "because",
    "but",
    "and",
    "or",
    "if",
    "while",
    "about",
    "up",
    "it",
    "its",
    "this",
    "that",
    "i",
    "me",
    "my",
    "we",
    "our",
    "you",
    "your",
    "he",
    "him",
    "his",
    "she",
    "her",
    "they",
    "them",
    "their",
    "what",
    "which",
    "who",
    "whom",
    // C# noise words
    "using",
    "namespace",
    "class",
    "struct",
    "public",
    "private",
    "protected",
    "internal",
    "static",
    "void",
    "return",
    "new",
    "var",
    "get",
    "set",
    "value",
    "true",
    "false",
    "null",
];

/// A term -> weight record. Its order is that of a JavaScript object: array-index terms
/// ascending, then the rest as added. The float sums below depend on it.
pub type TermRecord = Object;

/// Lowercase, split on non-alphanumeric, filter stop words.
pub fn extract_terms(text: &str) -> Vec<String> {
    sb_js::to_lower_case(text)
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|t| sb_js::len16(t) >= 2 && !STOP_WORDS.contains(t))
        .map(str::to_owned)
        .collect()
}

fn number(value: &Value) -> f64 {
    value.as_number().unwrap_or(f64::NAN)
}

/// Term frequency, normalised by the largest count.
pub fn compute_tf(terms: &[String]) -> TermRecord {
    let mut order: Vec<&str> = Vec::new();
    let mut freq: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
    let mut max_freq = 1.0;
    for term in terms {
        let count = freq.entry(term.as_str()).or_insert_with(|| {
            order.push(term);
            0.0
        });
        *count += 1.0;
        if *count > max_freq {
            max_freq = *count;
        }
    }
    let mut tf = Object::new();
    for term in order {
        let count = freq.get(term).copied().unwrap_or_default();
        tf.insert(term, Value::Number(count / max_freq));
    }
    tf
}

/// Cosine similarity between two term vectors.
pub fn cosine_similarity(a: &TermRecord, b: &TermRecord) -> f64 {
    let mut dot_product = 0.0;
    let mut norm_a = 0.0;
    let mut norm_b = 0.0;

    let (smaller, larger) = if a.len() <= b.len() { (a, b) } else { (b, a) };

    for (term, weight) in smaller.iter() {
        if let Some(other) = larger.get(term.clone()) {
            dot_product += number(weight) * number(other);
        }
    }
    for (_, w) in a.iter() {
        norm_a += number(w) * number(w);
    }
    for (_, w) in b.iter() {
        norm_b += number(w) * number(w);
    }

    let denominator = f64::sqrt(norm_a) * f64::sqrt(norm_b);
    if denominator == 0.0 {
        return 0.0;
    }
    dot_product / denominator
}

/// What [`TextIndex::serialize`] gives and [`TextIndex::deserialize`] takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextIndexData {
    pub df: Object,
    pub doc_count: f64,
}

/// A TF-IDF index over a corpus of documents.
#[derive(Clone, Debug, Default)]
pub struct TextIndex {
    /// Document frequency of each term.
    df: Object,
    doc_count: f64,
    /// Counts the changes to the corpus, each of which changes every IDF.
    idf_version: u64,
    /// The IDF of a term under the present corpus.
    idf_cache: RefCell<HashMap<String, f64>>,
}

fn unique(terms: &[String]) -> impl Iterator<Item = &String> {
    let mut seen = HashSet::new();
    terms.iter().filter(move |t| seen.insert(t.as_str()))
}

impl TextIndex {
    pub fn new() -> Self {
        Self::default()
    }

    fn doc_freq(&self, term: &str) -> Option<f64> {
        self.df.get(term).map(number)
    }

    pub fn add_document(&mut self, terms: &[String]) {
        for term in unique(terms) {
            let count = self.doc_freq(term).unwrap_or(0.0);
            self.df.insert(term.as_str(), Value::Number(count + 1.0));
        }
        self.doc_count += 1.0;
        self.corpus_changed();
    }

    pub fn remove_document(&mut self, terms: &[String]) {
        for term in unique(terms) {
            if let Some(count) = self.doc_freq(term) {
                if count <= 1.0 {
                    self.df.remove(term.as_str());
                } else {
                    self.df.insert(term.as_str(), Value::Number(count - 1.0));
                }
            }
        }
        self.doc_count = f64::max(0.0, self.doc_count - 1.0);
        self.corpus_changed();
    }

    fn corpus_changed(&mut self) {
        self.idf_cache.get_mut().clear();
        self.idf_version += 1;
    }

    /// A vector computed at one version stays right while the version is that one.
    pub fn idf_version(&self) -> u64 {
        self.idf_version
    }

    fn idf(&self, term: &str) -> f64 {
        if let Some(cached) = self.idf_cache.borrow().get(term) {
            return *cached;
        }
        let doc_freq = self.doc_freq(term).unwrap_or(0.0);
        let idf = js_math::log((self.doc_count + 1.0) / (doc_freq + 1.0)) + 1.0;
        self.idf_cache.borrow_mut().insert(term.to_owned(), idf);
        idf
    }

    /// The file store's `computeTFIDFOptimized`: the term frequency is divided by the number of
    /// terms, not by the largest count. A cosine of two such vectors differs from one of
    /// [`Self::compute_tfidf`] in the last bits only.
    pub fn compute_tfidf_by_length(&self, terms: &[String]) -> TermRecord {
        let mut order: Vec<&str> = Vec::new();
        let mut counts: HashMap<&str, f64> = HashMap::new();
        for term in terms {
            *counts.entry(term.as_str()).or_insert_with(|| {
                order.push(term);
                0.0
            }) += 1.0;
        }
        let length = terms.len() as f64;
        let mut tfidf = Object::new();
        for term in order {
            let tf = counts.get(term).copied().unwrap_or_default() / length;
            tfidf.insert(term, Value::Number(tf * self.idf(term)));
        }
        tfidf
    }

    pub fn compute_tfidf(&self, terms: &[String]) -> TermRecord {
        let tf = compute_tf(terms);
        let mut tfidf = Object::new();
        for (term, tf_value) in tf.iter() {
            let doc_freq = self.df.get(term.clone()).map_or(0.0, number);
            let idf = js_math::log((self.doc_count + 1.0) / (doc_freq + 1.0)) + 1.0;
            tfidf.insert(term.clone(), Value::Number(number(tf_value) * idf));
        }
        tfidf
    }

    pub fn serialize(&self) -> TextIndexData {
        TextIndexData {
            df: self.df.clone(),
            doc_count: self.doc_count,
        }
    }

    pub fn deserialize(data: &TextIndexData) -> TextIndex {
        TextIndex {
            df: data.df.clone(),
            doc_count: data.doc_count,
            ..TextIndex::default()
        }
    }
}
