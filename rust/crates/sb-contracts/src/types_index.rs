//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum ImageSource {
    Base64(Box<crate::types_index::ImageSourceBase64>),
    Url(Box<crate::types_index::ImageSourceUrl>),
}

#[derive(Clone)]
pub struct ImageSourceBase64 {
    pub r#type: String,
    pub media_type: String,
    pub data: String,
}

#[derive(Clone)]
pub struct ImageSourceUrl {
    pub r#type: String,
    pub url: String,
}

pub type JsonObject = Vec<(String, crate::types_index::JsonValue)>;

pub type JsonValue = Option<crate::types_index::JsonValue_>;

#[derive(Clone)]
pub enum JsonValue_ {
    V0(Box<String>),
    V1(Box<f64>),
    V2(Box<bool>),
    V3(Box<bool>),
    Array(Box<Vec<crate::types_index::JsonValue>>),
    V5(Box<Vec<(String, crate::types_index::JsonValue)>>),
}
