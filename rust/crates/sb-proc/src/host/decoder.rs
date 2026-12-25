//! Node's `StringDecoder` for UTF-8 (`src/string_decoder.cc`): what `setEncoding` does to the
//! chunks of a pipe.

/// Holds back the bytes of a character a chunk ends inside.
#[derive(Default)]
pub struct Utf8Decoder {
    held: Vec<u8>,
    missing: usize,
}

impl Utf8Decoder {
    pub fn write(&mut self, mut data: &[u8]) -> String {
        let mut out = String::new();
        if self.missing > 0 {
            // A byte that should continue the character and does not ends it there.
            if let Some(i) = data
                .iter()
                .take(self.missing)
                .position(|byte| byte & 0xC0 != 0x80)
            {
                self.missing = 0;
                self.held
                    .extend_from_slice(data.get(..i).unwrap_or_default());
                data = data.get(i..).unwrap_or_default();
            }
            let found = data.len().min(self.missing);
            self.held
                .extend_from_slice(data.get(..found).unwrap_or_default());
            data = data.get(found..).unwrap_or_default();
            self.missing -= found;
            if self.missing == 0 {
                out.push_str(&String::from_utf8_lossy(&self.held));
                self.held.clear();
            }
        }
        if data.is_empty() {
            return out;
        }
        // Where the last character starts, if the chunk ends inside it.
        let mut cut = data.len();
        let mut buffered = 0;
        if data.last().is_some_and(|byte| byte & 0x80 != 0) {
            for (i, byte) in data.iter().enumerate().rev() {
                buffered += 1;
                if byte & 0xC0 == 0x80 {
                    if buffered >= 4 || i == 0 {
                        break;
                    }
                    continue;
                }
                let length = match byte {
                    b if b & 0xE0 == 0xC0 => 2,
                    b if b & 0xF0 == 0xE0 => 3,
                    b if b & 0xF8 == 0xF0 => 4,
                    _ => break,
                };
                if buffered < length {
                    self.missing = length - buffered;
                    cut = i;
                }
                break;
            }
        }
        out.push_str(&String::from_utf8_lossy(
            data.get(..cut).unwrap_or_default(),
        ));
        self.held
            .extend_from_slice(data.get(cut..).unwrap_or_default());
        out
    }

    /// The end of the stream: what was held back is decoded as it is.
    pub fn end(&mut self) -> String {
        let out = String::from_utf8_lossy(&self.held).into_owned();
        self.held.clear();
        self.missing = 0;
        out
    }
}
