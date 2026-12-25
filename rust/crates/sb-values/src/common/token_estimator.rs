//! `common/token-estimator.ts`: the one token heuristic for gating decisions.

const CJK_DIVISOR: f64 = 1.5;
const LATIN_DIVISOR: f64 = 4.0;

fn is_cjk_code(code: u16) -> bool {
    matches!(
        code,
        0x4e00..=0x9fff
            | 0x3400..=0x4dbf
            | 0x3000..=0x303f
            | 0x3040..=0x309f
            | 0x30a0..=0x30ff
            | 0xac00..=0xd7af
    )
}

pub fn estimate_text_tokens(text: &str) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    let mut buckets = TokenBuckets::default();
    buckets.add_text(text);
    buckets.total_tokens()
}

/// `createTokenBuckets()`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokenBuckets {
    latin_chars: f64,
    cjk_chars: f64,
}

impl TokenBuckets {
    pub fn add_text(&mut self, text: &str) {
        for code in text.encode_utf16() {
            if is_cjk_code(code) {
                self.cjk_chars += 1.0;
            } else {
                self.latin_chars += 1.0;
            }
        }
    }

    /// Adds pre-counted characters that are known Latin.
    pub fn add_latin_chars(&mut self, count: f64) {
        self.latin_chars += count;
    }

    pub fn total_tokens(&self) -> f64 {
        if self.latin_chars + self.cjk_chars == 0.0 {
            return 0.0;
        }
        (self.latin_chars / LATIN_DIVISOR + self.cjk_chars / CJK_DIVISOR).ceil()
    }
}
