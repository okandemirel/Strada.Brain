//! A `RegExp` for Rust text over the vendored engine. Positions are UTF-16 units, as in
//! JavaScript. `lastIndex` is kept for `g` and `y` expressions, so a shared one is stateful as
//! the original's module constants are.
//!
//! The calls that take `&str` encode the whole input first. A loop over one text
//! (`while ((m = re.exec(s)))`) makes a [`JsString`] once and calls [`Regex::exec_js`], or each
//! turn costs the length of the text.

use crate::jsre::{self, RegExp};
use crate::{JsError, JsString};

/// One match: its position, then each group's text (`None` for a group that took no part).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Captures {
    pub index: usize,
    pub groups: Vec<Option<String>>,
    pub named: Vec<(String, Option<String>)>,
}

#[derive(Clone, Debug)]
pub struct Regex {
    inner: RegExp,
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn captures(re: &RegExp, input: &[u16], m: &jsre::Match) -> Captures {
    let group = |i: usize| m.group(input, i).map(text);
    let mut named: Vec<(String, Option<String>)> = Vec::new();
    for (name, _) in re.group_names() {
        let name_text = text(name);
        if named.iter().all(|(seen, _)| *seen != name_text) {
            named.push((name_text, m.named_group(input, name).map(text)));
        }
    }
    Captures {
        index: m.index,
        groups: (0..=re.capture_count()).map(group).collect(),
        named,
    }
}

impl Regex {
    /// `new RegExp(source, flags)`, with V8's error.
    pub fn new(source: &str, flags: &str) -> Result<Self, JsError> {
        Ok(Self {
            inner: RegExp::from_str(source, flags)?,
        })
    }

    pub fn last_index(&self) -> usize {
        self.inner.last_index
    }

    pub fn set_last_index(&mut self, index: usize) {
        self.inner.last_index = index;
    }

    /// `re.source`: the pattern as it can stand between slashes.
    pub fn source(&self) -> JsString {
        JsString::from_units(self.inner.source())
    }

    /// The engine's own object, for calls on UTF-16 text.
    pub fn engine(&mut self) -> &mut RegExp {
        &mut self.inner
    }

    /// `re.test(input)`. A `RangeError` is V8's backtracking stack running out.
    pub fn test(&mut self, input: &str) -> Result<bool, JsError> {
        self.inner.try_test(&units(input))
    }

    /// `re.exec(input)`.
    pub fn exec(&mut self, input: &str) -> Result<Option<Captures>, JsError> {
        let input = units(input);
        let found = self.inner.try_exec(&input)?;
        Ok(found.map(|m| captures(&self.inner, &input, &m)))
    }

    /// [`Regex::test`] on text that is already UTF-16.
    pub fn test_js(&mut self, input: &JsString) -> Result<bool, JsError> {
        self.inner.try_test(input.units())
    }

    /// [`Regex::exec`] on text that is already UTF-16.
    pub fn exec_js(&mut self, input: &JsString) -> Result<Option<Captures>, JsError> {
        let found = self.inner.try_exec(input.units())?;
        Ok(found.map(|m| captures(&self.inner, input.units(), &m)))
    }

    /// `[...input.matchAll(re)]`: a `TypeError` without the `g` flag.
    pub fn match_all(&self, input: &str) -> Result<Vec<Captures>, JsError> {
        let input = units(input);
        let found = jsre::match_all(&input, &self.inner)?;
        Ok(found
            .iter()
            .map(|m| captures(&self.inner, &input, m))
            .collect())
    }

    /// `input.replace(re, replacement)`, `$` patterns included.
    pub fn replace(&mut self, input: &str, replacement: &str) -> Result<String, JsError> {
        let out = jsre::try_replace(&units(input), &mut self.inner, &units(replacement))?;
        Ok(text(&out))
    }

    /// `input.replace(re, f)`.
    pub fn replace_with(
        &mut self,
        input: &str,
        mut f: impl FnMut(&Captures) -> String,
    ) -> Result<String, JsError> {
        let names = self.inner.clone();
        let out = jsre::try_replace_fn(&units(input), &mut self.inner, &mut |m, s| {
            units(&f(&captures(&names, s, m)))
        })?;
        Ok(text(&out))
    }

    /// `input.split(re)`; `None` is a group that took no part.
    pub fn split(&self, input: &str) -> Result<Vec<Option<String>>, JsError> {
        let parts = jsre::try_split(&units(input), &self.inner, None)?;
        Ok(parts.into_iter().map(|p| p.map(|p| text(&p))).collect())
    }
}
