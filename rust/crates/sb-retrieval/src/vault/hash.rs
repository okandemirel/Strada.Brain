//! `vault/hash.ts`.

use sb_js::JsString;
use sb_js::number::number_to_string;
use sha2::{Digest, Sha256};

const XX_SEED: u64 = 0x00c0_ffee;

const P1: u64 = 0x9E37_79B1_85EB_CA87;
const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const P3: u64 = 0x1656_67B1_9E37_79F9;
const P4: u64 = 0x85EB_CA77_C2B2_AE63;
const P5: u64 = 0x27D4_EB2F_1656_67C5;

fn round(acc: u64, input: u64) -> u64 {
    acc.wrapping_add(input.wrapping_mul(P2))
        .rotate_left(31)
        .wrapping_mul(P1)
}

fn merge(hash: u64, acc: u64) -> u64 {
    (hash ^ round(0, acc)).wrapping_mul(P1).wrapping_add(P4)
}

fn word<const N: usize>(bytes: &[u8]) -> u64 {
    let mut out = [0u8; 8];
    for (to, from) in out.iter_mut().zip(bytes.iter().take(N)) {
        *to = *from;
    }
    u64::from_le_bytes(out)
}

/// XXH64.
fn xxh64(data: &[u8], seed: u64) -> u64 {
    let (stripes, mut rest) = data.as_chunks::<32>();
    let mut hash = if stripes.is_empty() {
        seed.wrapping_add(P5)
    } else {
        let mut v = [
            seed.wrapping_add(P1).wrapping_add(P2),
            seed.wrapping_add(P2),
            seed,
            seed.wrapping_sub(P1),
        ];
        for stripe in stripes {
            for (acc, lane) in v.iter_mut().zip(stripe.as_chunks::<8>().0) {
                *acc = round(*acc, u64::from_le_bytes(*lane));
            }
        }
        let [a, b, c, d] = v;
        let mixed = a
            .rotate_left(1)
            .wrapping_add(b.rotate_left(7))
            .wrapping_add(c.rotate_left(12))
            .wrapping_add(d.rotate_left(18));
        v.iter().fold(mixed, |h, acc| merge(h, *acc))
    };
    hash = hash.wrapping_add(data.len() as u64);
    while let Some((head, tail)) = rest.split_first_chunk::<8>() {
        hash = (hash ^ round(0, u64::from_le_bytes(*head)))
            .rotate_left(27)
            .wrapping_mul(P1)
            .wrapping_add(P4);
        rest = tail;
    }
    if let Some((head, tail)) = rest.split_first_chunk::<4>() {
        hash = (hash ^ word::<4>(head).wrapping_mul(P1))
            .rotate_left(23)
            .wrapping_mul(P2)
            .wrapping_add(P3);
        rest = tail;
    }
    for byte in rest {
        hash = (hash ^ u64::from(*byte).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
    }
    hash = (hash ^ (hash >> 33)).wrapping_mul(P2);
    hash = (hash ^ (hash >> 29)).wrapping_mul(P3);
    hash ^ (hash >> 32)
}

/// `xxhash64Hex` of a buffer; a string is hashed as its UTF-8 bytes.
pub fn xxhash64_hex(input: &[u8]) -> String {
    format!("{:016x}", xxh64(input, XX_SEED))
}

/// The first 32 hex digits of the SHA-256 over path, offset and body. A lone surrogate is hashed
/// as U+FFFD, as Node encodes it.
pub fn chunk_id_for(path: &str, offset: f64, body: &JsString) -> String {
    let digest = Sha256::new()
        .chain_update(path.as_bytes())
        .chain_update([0])
        .chain_update(number_to_string(offset).as_bytes())
        .chain_update([0])
        .chain_update(body.to_string_lossy().as_bytes())
        .finalize();
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}
