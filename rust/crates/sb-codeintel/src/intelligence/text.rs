//! What the parsers share of JavaScript's string methods.

use sb_js::JsString;

/// `name.replace(/<[^>]+>/g, "")`.
pub(crate) fn strip_angles(name: &JsString) -> JsString {
    let units = name.units();
    let (open, close) = (u16::from(b'<'), u16::from(b'>'));
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    // Where the next `>` is: looked for again only once it is behind, so that a run of `<`
    // costs no square of its length.
    let mut next_close = None::<usize>;
    let mut none_left = false;
    while let Some(&unit) = units.get(i) {
        if unit == open && !none_left {
            if next_close.is_none_or(|at| at <= i) {
                next_close = units
                    .iter()
                    .skip(i + 1)
                    .position(|&u| u == close)
                    .map(|at| at + i + 1);
                none_left = next_close.is_none();
            }
            if let Some(at) = next_close.filter(|&at| at > i + 1) {
                i = at + 1;
                continue;
            }
        }
        out.push(unit);
        i += 1;
    }
    JsString::from_units(out)
}

/// `s.replace("?", "")` for one unit: the first only.
pub(crate) fn replace_first(s: &JsString, unit: u16) -> JsString {
    let mut units = s.units().to_vec();
    if let Some(at) = units.iter().position(|&u| u == unit) {
        units.remove(at);
    }
    JsString::from_units(units)
}

/// `c === c.toUpperCase()` for one code unit.
pub(crate) fn is_own_upper(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_none_or(|c| {
        let mut bytes = [0; 4];
        let c = c.encode_utf8(&mut bytes);
        sb_js::to_upper_case(c) == *c
    })
}
