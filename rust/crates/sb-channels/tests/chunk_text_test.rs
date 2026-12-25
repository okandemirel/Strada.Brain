//! `channels/chunk-text.test.ts`.
#![allow(clippy::unwrap_used)]

use sb_channels::channels::chunk_text::{ChunkTextError, chunk_text};
use sb_js::{JsString, len16};

fn chunks(text: &str, max: f64) -> Vec<String> {
    chunk_text(&JsString::from(text), max)
        .unwrap()
        .iter()
        .map(JsString::to_string_lossy)
        .collect()
}

#[test]
fn returns_no_chunks_for_empty_input() {
    assert_eq!(chunks("", 100.0), Vec::<String>::new());
}

#[test]
fn returns_the_text_unchanged_when_within_the_limit() {
    assert_eq!(chunks("hello", 100.0), ["hello"]);
    assert_eq!(chunks(&"x".repeat(100), 100.0), ["x".repeat(100)]);
}

#[test]
fn throws_on_a_non_positive_max() {
    let text = JsString::from("hi");
    assert!(matches!(
        chunk_text(&text, 0.0),
        Err(ChunkTextError::Max(_))
    ));
    assert!(matches!(
        chunk_text(&text, -5.0),
        Err(ChunkTextError::Max(_))
    ));
}

#[test]
fn never_produces_a_chunk_longer_than_max() {
    let text = (0..50)
        .map(|i| format!("line {i} {}", "word ".repeat(20)))
        .collect::<Vec<_>>()
        .join("\n");
    let chunks = chunks(&text, 80.0);
    assert!(chunks.len() > 1);
    for c in &chunks {
        assert!(len16(c) <= 80);
        assert!(!c.is_empty());
    }
}

#[test]
fn preserves_line_content_chunks_rejoin_to_the_original_when_no_hard_split_is_needed() {
    let text = (0..30)
        .map(|i| format!("short line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(chunks(&text, 40.0).join("\n"), text);
}

#[test]
fn hard_splits_a_single_oversized_token_with_no_spaces() {
    let text = "a".repeat(250);
    let chunks = chunks(&text, 100.0);
    assert_eq!(chunks, ["a".repeat(100), "a".repeat(100), "a".repeat(50)]);
    assert_eq!(chunks.concat(), text);
}

#[test]
fn breaks_an_oversized_line_on_a_word_boundary_when_possible() {
    let text = "alpha ".repeat(30).trim().to_owned();
    let chunks = chunks(&text, 50.0);
    for c in &chunks {
        assert!(len16(c) <= 50);
        assert!(!c.starts_with(' '));
    }
    let tokens = chunks
        .join(" ")
        .split_whitespace()
        .filter(|w| *w == "alpha")
        .count();
    assert_eq!(tokens, 30);
}
