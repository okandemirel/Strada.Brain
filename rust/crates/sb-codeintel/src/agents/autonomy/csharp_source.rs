//! `agents/autonomy/csharp-source.ts`: what the autonomy gates read out of C# source and Unity
//! project paths.

use sb_js::jsre::{self, RegExp};
use sb_js::{DepthGuard, JsError, JsString};

use crate::depth::deeper;

/// The interpolation holes within holes that Node's stack holds.
const HOLE_DEPTH: usize = 3485;

struct Stripper<'a> {
    source: &'a [u16],
    blank: bool,
    out: Vec<u16>,
    i: usize,
    holes: DepthGuard,
}

fn is(unit: Option<u16>, c: u8) -> bool {
    unit == Some(u16::from(c))
}

impl Stripper<'_> {
    fn at(&self, i: usize) -> Option<u16> {
        self.source.get(i).copied()
    }

    fn keep(&mut self, units: impl IntoIterator<Item = u16>) {
        self.out.extend(units);
    }

    /// A unit of a literal, which is dropped when strings are blanked.
    fn body(&mut self, units: impl IntoIterator<Item = u16>) {
        if !self.blank {
            self.out.extend(units);
        }
    }

    fn char_literal(&mut self) {
        self.keep([u16::from(b'\'')]);
        self.i += 1;
        while let Some(d) = self.at(self.i) {
            if is(Some(d), b'\\') {
                let next = self.at(self.i + 1);
                self.body(std::iter::once(d).chain(next));
                self.i += 2;
                continue;
            }
            // An unterminated literal ends at the line.
            if is(Some(d), b'\n') {
                return;
            }
            self.i += 1;
            if is(Some(d), b'\'') {
                self.keep([d]);
                return;
            }
            self.body([d]);
        }
    }

    fn string_literal(&mut self) -> Result<(), JsError> {
        let (mut verbatim, mut interpolated) = (false, false);
        while let Some(c) = self
            .at(self.i)
            .filter(|&c| is(Some(c), b'@') || is(Some(c), b'$'))
        {
            if is(Some(c), b'@') {
                verbatim = true;
            } else {
                interpolated = true;
            }
            self.keep([c]);
            self.i += 1;
        }
        self.keep([u16::from(b'"')]);
        self.i += 1;
        while let Some(d) = self.at(self.i) {
            let next = self.at(self.i + 1);
            let brace = is(Some(d), b'{') || is(Some(d), b'}');
            if !verbatim && is(Some(d), b'\\') {
                self.body(std::iter::once(d).chain(next));
                self.i += 2;
            } else if (verbatim && is(Some(d), b'"') && is(next, b'"'))
                || (interpolated && brace && next == Some(d))
            {
                self.body([d, d]);
                self.i += 2;
            } else if interpolated && is(Some(d), b'{') {
                self.keep([d]);
                self.i += 1;
                deeper(self, |s| &mut s.holes, 1, |s| s.code(true))?;
                if is(self.at(self.i), b'}') {
                    self.keep([u16::from(b'}')]);
                    self.i += 1;
                }
            } else if is(Some(d), b'"') {
                self.keep([d]);
                self.i += 1;
                return Ok(());
            } else if !verbatim && is(Some(d), b'\n') {
                return Ok(());
            } else {
                self.body([d]);
                self.i += 1;
            }
        }
        Ok(())
    }

    /// Code up to the end, or up to the `}` closing an interpolation hole.
    fn code(&mut self, in_hole: bool) -> Result<(), JsError> {
        let mut depth = 0_i64;
        while let Some(c) = self.at(self.i) {
            let next = self.at(self.i + 1);
            if in_hole && is(Some(c), b'}') && depth == 0 {
                return Ok(());
            }
            if is(Some(c), b'/') && is(next, b'/') {
                while self.at(self.i).is_some_and(|u| !is(Some(u), b'\n')) {
                    self.i += 1;
                }
            } else if is(Some(c), b'/') && is(next, b'*') {
                self.i = self.end_of_comment(self.i + 2);
                self.keep([u16::from(b' ')]);
            } else if is(Some(c), b'"')
                || ((is(Some(c), b'@') || is(Some(c), b'$')) && self.starts_string(self.i))
            {
                self.string_literal()?;
            } else if is(Some(c), b'\'') {
                self.char_literal();
            } else {
                if in_hole && is(Some(c), b'{') {
                    depth += 1;
                }
                if in_hole && is(Some(c), b'}') {
                    depth -= 1;
                }
                self.keep([c]);
                self.i += 1;
            }
        }
        Ok(())
    }

    /// Past the `*/` at or after `from`, or the end.
    fn end_of_comment(&self, from: usize) -> usize {
        self.source
            .get(from..)
            .and_then(|rest| rest.windows(2).position(|w| w == [42, 47]))
            .map_or(self.source.len(), |at| from + at + 2)
    }

    /// `"`, `@"`, `$"`, `$@"` or `@$"` starting at `at`.
    fn starts_string(&self, at: usize) -> bool {
        let mut j = at;
        while j < at + 2 && (is(self.at(j), b'@') || is(self.at(j), b'$')) {
            j += 1;
        }
        j > at && is(self.at(j), b'"')
    }
}

/// C# source with its comments removed, and with `blank_strings` every string and char literal
/// emptied. Strings are walked, not pattern-matched, and interpolation holes are code.
///
/// # Errors
///
/// The `RangeError` of holes nested deeper than Node's stack.
pub fn strip_cs_comments(source: &[u16], blank_strings: bool) -> Result<JsString, JsError> {
    let mut stripper = Stripper {
        source,
        blank: blank_strings,
        out: Vec::with_capacity(source.len()),
        i: 0,
        holes: DepthGuard::new(HOLE_DEPTH),
    };
    stripper.code(false)?;
    Ok(JsString::from_units(stripper.out))
}

const TEST_ATTRIBUTES: [&str; 4] = ["Test", "UnityTest", "TestCase", "TestCaseSource"];

/// Whether the source declares a test NUnit will run. Reads attribute sections, not the text.
///
/// # Errors
///
/// As [`strip_cs_comments`], and the `RangeError` of a pattern out of backtracking stack.
pub fn declares_cs_test(source: &[u16]) -> Result<bool, JsError> {
    // `new[]` / `int[]` would split `[TestCase(new[] { 1 })]` in two.
    let stripped = strip_cs_comments(source, true)?;
    let mut empty = RegExp::from_str(r"\[\s*\]", "gu")?;
    let code = jsre::try_replace(stripped.units(), &mut empty, &[])?;
    let mut sections = RegExp::from_str(r"\[([^[\]]*)\]", "gu")?;
    let mut name = RegExp::from_str(
        r"^\s*(?:[A-Za-z_][\w.]*\.)?([A-Za-z_]\w*?)(?:Attribute)?\s*(?:\(|$)",
        "u",
    )?;
    while let Some(section) = sections.try_exec(&code)? {
        for item in split_top_level(section.group(&code, 1).unwrap_or_default()) {
            let found = name.try_exec(item)?;
            let found = found.as_ref().and_then(|m| m.group(item, 1));
            if found.is_some_and(|n| {
                TEST_ATTRIBUTES
                    .iter()
                    .any(|t| t.encode_utf16().eq(n.iter().copied()))
            }) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Splits an attribute list at commas outside parentheses.
fn split_top_level(list: &[u16]) -> Vec<&[u16]> {
    let mut depth = 0_i64;
    list.split(|&c| {
        match u8::try_from(c) {
            Ok(b'(') => depth += 1,
            Ok(b')') => depth -= 1,
            _ => {}
        }
        c == u16::from(b',') && depth == 0
    })
    .collect()
}

/// Whether this is code the project did not write: third-party plugins and packages.
pub fn is_vendor_path(file_path: &str) -> bool {
    let normalized: Vec<u16> = file_path.replace('\\', "/").encode_utf16().collect();
    let test = |pattern: &str, flags: &str| {
        // Fixed patterns over a path: they compile, and do not run out of stack.
        RegExp::from_str(pattern, flags).is_ok_and(|mut r| r.test(&normalized))
    };
    // Under Assets/ only Plugins/ is vendor.
    if test(r"(^|\/)Assets\/", "iu") {
        return test(r"(^|\/)Assets\/Plugins\/", "iu");
    }
    test(r"(^|\/)(?:Packages|Library\/PackageCache)\/", "u")
}
