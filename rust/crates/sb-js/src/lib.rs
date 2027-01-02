//! JavaScript semantics that the app's data depends on: what Node does with a string, a number,
//! a JSON text, a sort, a date and a regular expression.

mod collate;
pub mod date;
mod depth;
pub mod dir;
mod error;
pub mod glob;
mod inspect;
mod js_string;
pub mod json;
#[allow(clippy::all, clippy::disallowed_methods, clippy::string_slice)]
pub mod jsre;
mod log10;
pub mod number;
pub mod path;
mod regex;
mod sort;
mod template;
pub mod test_clock;
mod text;
mod timer;
pub mod unicode;
pub mod uri;
mod utf16;
mod uuid;
pub mod whatwg_url;
pub mod zod;

pub use collate::locale_compare;
pub use depth::DepthGuard;
pub use error::{ErrorKind, JsError};
pub use inspect::{inspect_js, inspect_str, inspect_value};
pub use js_string::{JsString, js_concat, js_join};
pub use log10::log10;
pub use regex::{Captures, Regex};
pub use sort::sort_by;
pub use template::{template_js, template_string};
pub use text::{
    is_js_space, to_locale_lower_case_tr, to_lower_case, to_lower_case_js, to_upper_case, trim,
    trim_end, trim_start, trim_units,
};
pub use timer::timer_delay;
pub use utf16::{
    char_code_at, cmp16, index_of16, last_index_of_units, last_index_of16, len16, slice16,
    substring16,
};
pub use uuid::uuid_v4;
