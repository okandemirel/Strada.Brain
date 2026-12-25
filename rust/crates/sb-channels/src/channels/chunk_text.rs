//! `channels/chunk-text.ts`: splits a long message into pieces no longer than a limit, counted
//! in UTF-16 units.

use sb_js::JsString;
use sb_js::number::number_to_string;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ChunkTextError {
    /// The original throws a `RangeError`.
    #[error("chunkText: max must be a positive number, got {}", number_to_string(*.0))]
    Max(f64),
}

pub fn chunk_text(text: &JsString, max: f64) -> Result<Vec<JsString>, ChunkTextError> {
    if !max.is_finite() || max <= 0.0 {
        return Err(ChunkTextError::Max(max));
    }
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let over = |len: usize| len as f64 > max;
    if !over(text.len()) {
        return Ok(vec![text.clone()]);
    }

    // `lastIndexOf` and `slice` truncate a fraction of `max`.
    let at = max as usize;
    let mut chunks: Vec<Vec<u16>> = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    let flush = |chunks: &mut Vec<Vec<u16>>, current: &mut Vec<u16>| {
        if !current.is_empty() {
            chunks.push(std::mem::take(current));
        }
    };

    for line in text.units().split(|&u| u == u16::from(b'\n')) {
        if over(line.len()) {
            flush(&mut chunks, &mut current);
            let mut rest = line;
            while over(rest.len()) {
                // A usable space is one after the first unit and at or before the limit.
                let window = rest.get(..=at.min(rest.len() - 1)).unwrap_or_default();
                let cut = window
                    .iter()
                    .rposition(|&u| u == u16::from(b' '))
                    .filter(|&space| space > 0)
                    .unwrap_or(at);
                let (head, tail) = rest.split_at(cut.min(rest.len()));
                chunks.push(head.to_vec());
                rest = tail.strip_prefix(&[u16::from(b' ')]).unwrap_or(tail);
            }
            current = rest.to_vec();
            continue;
        }

        let joined = if current.is_empty() {
            line.len()
        } else {
            current.len() + 1 + line.len()
        };
        if over(joined) {
            flush(&mut chunks, &mut current);
            current = line.to_vec();
        } else {
            if !current.is_empty() {
                current.push(u16::from(b'\n'));
            }
            current.extend_from_slice(line);
        }
    }

    flush(&mut chunks, &mut current);
    Ok(chunks.into_iter().map(JsString::from_units).collect())
}
