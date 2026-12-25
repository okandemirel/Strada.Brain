//! The frames of the pipe: a length, four bytes big endian, and that many bytes of JSON.

use sb_js::json::{Value, parse, stringify};

/// The largest frame taken from the helper.
const MAX_FRAME: usize = 256 * 1024 * 1024;

#[allow(clippy::disallowed_methods)] // lengths of bytes, or of ASCII
pub(super) fn encode(value: &Value) -> Option<Vec<u8>> {
    let body = stringify(value).ok()?;
    let length = u32::try_from(body.len()).ok()?;
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(body.as_bytes());
    Some(out)
}

/// The bytes received that are not yet a whole frame, and the frames cut from them.
#[derive(Default)]
pub(super) struct Decoder(Vec<u8>);

impl Decoder {
    pub(super) fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    /// `Ok(None)` while a frame is incomplete; `Err` for bytes that are no frame.
    pub(super) fn next(&mut self) -> Result<Option<Value>, ()> {
        let Some(head) = self.0.first_chunk::<4>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*head) as usize;
        if length > MAX_FRAME {
            return Err(());
        }
        let Some(body) = self.0.get(4..4 + length) else {
            return Ok(None);
        };
        let value = std::str::from_utf8(body)
            .ok()
            .and_then(|text| parse(text).ok())
            .ok_or(())?;
        self.0.drain(..4 + length);
        Ok(Some(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::disallowed_methods)] // lengths of bytes, or of ASCII
    fn a_frame_split_anywhere_is_one_frame() {
        let value = Value::from("é");
        let bytes = encode(&value).unwrap_or_default();
        for at in 0..bytes.len() {
            let mut decoder = Decoder::default();
            let (a, b) = bytes.split_at(at);
            decoder.push(a);
            assert_eq!(decoder.next(), Ok(None));
            decoder.push(b);
            assert_eq!(decoder.next(), Ok(Some(value.clone())));
            assert_eq!(decoder.next(), Ok(None));
        }
    }
}
