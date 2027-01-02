//! `tests/vault/hash.test.ts`, the three cases on the original's own inputs.

use sb_js::len16;
use sb_retrieval::vault::hash::{chunk_id_for, xxhash64_hex};

#[test]
fn xxhash64_hex_is_deterministic_and_16_hex_chars() {
    let first = xxhash64_hex(b"hello");
    assert_eq!(first, xxhash64_hex(b"hello"));
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    assert!(len16(&first) == 16 && first.bytes().all(hex));
}

#[test]
fn xxhash64_hex_differs_for_different_inputs() {
    assert_ne!(xxhash64_hex(b"a"), xxhash64_hex(b"b"));
}

#[test]
fn chunk_id_for_is_deterministic_and_path_sensitive() {
    let id = |path: &str| chunk_id_for(path, 10.0, &"body".into());
    assert_eq!(id("path/a.ts"), id("path/a.ts"));
    assert_ne!(id("path/a.ts"), id("path/b.ts"));
}
