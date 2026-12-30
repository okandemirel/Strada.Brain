//! The answers of two calls part 1 makes into part 4 (the methods are in `delivery`).

use sb_js::JsString;

/// What `amendApprovedGdd` answers when it took the document on disk.
#[derive(Clone, Debug)]
pub struct Amended {
    pub hash: String,
    pub note: Option<JsString>,
}

/// What `readNamedGdd` answers.
#[derive(Clone, Debug)]
pub enum NamedGdd {
    Read {
        text: JsString,
        path: String,
        source: String,
    },
    Refusal(JsString),
}
