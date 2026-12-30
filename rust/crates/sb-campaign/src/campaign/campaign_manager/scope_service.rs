//! The scope gate's shared types and the read-only replay.

use sb_js::JsString;

/// What a compile check answers; `ran: false` means nothing was measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompileVerdict {
    pub ok: bool,
    pub receipt: Option<JsString>,
    pub ran: bool,
    pub errors: Option<f64>,
    pub detail: Option<JsString>,
    pub refused: Option<JsString>,
}
