//! `src/vault/hash.test.ts`.

use sb_js::{JsString, len16};
use sb_retrieval::vault::hash::{chunk_id_for, xxhash64_hex};

fn is_lower_hex(text: &str, length: usize) -> bool {
    len16(text) == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn chunk_id(path: &str, offset: f64, body: &str) -> String {
    chunk_id_for(path, offset, &JsString::from(body))
}

#[test]
fn xxhash64_hex_is_deterministic_for_the_same_input() {
    assert_eq!(xxhash64_hex(b"hello"), xxhash64_hex(b"hello"));
}

#[test]
fn xxhash64_hex_returns_exactly_16_lowercase_hex_characters() {
    assert!(is_lower_hex(&xxhash64_hex(b"hello"), 16));
    assert!(is_lower_hex(&xxhash64_hex(b""), 16));
}

#[test]
fn xxhash64_hex_differs_for_different_inputs() {
    assert_ne!(xxhash64_hex(b"hello"), xxhash64_hex(b"hello!"));
}

/// The port takes bytes only; a string goes in as its UTF-8 bytes.
#[test]
fn xxhash64_hex_hashes_equal_string_and_buffer_inputs_identically() {
    let text = String::from("hello");
    let buffer: Vec<u8> = vec![0x68, 0x65, 0x6c, 0x6c, 0x6f];
    assert_eq!(xxhash64_hex(text.as_bytes()), xxhash64_hex(&buffer));
}

#[test]
fn chunk_id_for_returns_32_hex_characters() {
    assert!(is_lower_hex(&chunk_id("notes/a.md", 0.0, "# body"), 32));
}

#[test]
fn chunk_id_for_is_stable_across_calls() {
    assert_eq!(
        chunk_id("notes/a.md", 0.0, "# body"),
        chunk_id("notes/a.md", 0.0, "# body")
    );
}

#[test]
fn chunk_id_for_differs_when_path_offset_or_body_differs() {
    let base = chunk_id("notes/a.md", 0.0, "# body");
    assert_ne!(chunk_id("notes/b.md", 0.0, "# body"), base);
    assert_ne!(chunk_id("notes/a.md", 1.0, "# body"), base);
    assert_ne!(chunk_id("notes/a.md", 0.0, "# other"), base);
}
