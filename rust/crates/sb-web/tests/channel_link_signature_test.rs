//! `src/channels/web/channel.link-signature.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use common::web::Setup;
use sha2::{Digest, Sha256};

fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// HMAC-SHA256 for a key of at most one block.
fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    assert!(key.len() <= 64);
    let pad = |byte: u8| -> Vec<u8> {
        let mut block = [byte; 64];
        for (slot, k) in block.iter_mut().zip(key) {
            *slot ^= k;
        }
        block.to_vec()
    };
    let inner = Sha256::digest([pad(0x36), data.to_vec()].concat());
    Sha256::digest([pad(0x5c), inner.to_vec()].concat()).to_vec()
}

fn base64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut n = 0u32;
        for (i, byte) in chunk.iter().enumerate() {
            n |= u32::from(*byte) << (16 - 8 * i);
        }
        for i in 0..=chunk.len() {
            out.push(char::from(ABC[(n >> (18 - 6 * i)) as usize & 63]));
        }
    }
    out
}

#[test]
fn keeps_channel_ts_free_of_raw_control_bytes() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/channels/web/channel");
    let mut files = Vec::new();
    sources(&root, &mut files);
    assert!(files.len() > 5, "{files:?}");
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        // Tab, LF and CR are the only control characters source text needs.
        let offending: Vec<char> = source
            .chars()
            .filter(|&c| (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || c == '\u{7f}')
            .collect();
        assert!(offending.is_empty(), "{}: {offending:?}", file.display());
    }
}

#[test]
fn signs_token_nul_profileid_the_bytes_links_were_always_minted_with() {
    sb_rt::run(async {
        let (channel, _dir) = Setup::default().build();
        let key = channel.test_link_scope_key().unwrap();
        let expected = base64url(&hmac_sha256(&key, b"tok-123\0profile-abc"));

        assert_eq!(
            channel
                .test_attachment_link_signature("tok-123", "profile-abc")
                .unwrap(),
            expected
        );
    })
    .unwrap();
}
