//! Names that go into generated C#.

use sb_js::{JsError, len16};

use crate::re::{fixed, test};

fixed!(IDENTIFIER, r"^[A-Za-z_][A-Za-z0-9_]*$", "");
fixed!(
    DOTTED,
    r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)*$",
    ""
);
fixed!(TYPE_NAME, r"^[A-Za-z_][A-Za-z0-9_<>, \[\].?]*$", "");

/// With `allow_dots`, namespaces such as `Game.Modules.Combat`.
pub fn is_valid_csharp_identifier(name: &str, allow_dots: bool) -> Result<bool, JsError> {
    if name.is_empty() || len16(name) > 256 {
        return Ok(false);
    }
    test(if allow_dots { &DOTTED } else { &IDENTIFIER }, name)
}

/// A type name, generic arguments and arrays included.
pub fn is_valid_csharp_type(type_name: &str) -> Result<bool, JsError> {
    if type_name.is_empty() || len16(type_name) > 256 {
        return Ok(false);
    }
    if type_name.contains([';', '{', '}', '(', ')', '=', '\n', '\r']) {
        return Ok(false);
    }
    test(&TYPE_NAME, type_name)
}
