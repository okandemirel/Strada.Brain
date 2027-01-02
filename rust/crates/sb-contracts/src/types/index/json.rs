//! JSON and image shapes, and the branded numbers.

/// JSON values and objects are those of `sb_js`, which keep JavaScript's key order.
pub type JsonValue = sb_js::json::Value;
pub type JsonObject = sb_js::json::Object;

/// The image block a provider message carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageSource {
    Base64 { media_type: String, data: String },
    Url { url: String },
}

pub type TimestampMs = f64;
pub type DurationMs = f64;
pub type Percentage = f64;
pub type NormalizedScore = f64;

/// `Date.now()`.
pub fn now() -> TimestampMs {
    sb_js::test_clock::wall(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64),
    )
}

pub fn duration_ms(ms: f64) -> DurationMs {
    ms
}

/// Vectors; the source's dimension parameter has no run-time value.
pub type Vector = Vec<f64>;
pub type Embedding = Vec<f64>;
