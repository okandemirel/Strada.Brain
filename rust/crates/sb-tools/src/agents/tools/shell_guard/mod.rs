//! Parts of one tool file of the original.
//!
//! The words of a shell command, read and expanded as the shell will, held as UTF-16 units
//! so that every cut and position is the original's.

pub mod bindings;
pub mod expand;
pub mod glob_fs;
pub mod judge;
pub mod prepare;

use sb_js::jsre::{Match, RegExp};
use sb_js::{JsError, JsString};

/// Stand-ins for characters the lexer would act on (see `prepare`).
pub(crate) const OPEN: u16 = 0xE000;
pub(crate) const CLOSE: u16 = 0xE001;
pub(crate) const TARGET: u16 = 0xE002;
pub(crate) const EXT_CLOSE: u16 = 0xE003;
pub(crate) const EXT_BAR: u16 = 0xE004;
pub(crate) const EXT_KINDS: [u8; 5] = *b"?*+@!";
pub(crate) const EXT_OPENS: [u16; 5] = [0xE010, 0xE011, 0xE012, 0xE013, 0xE014];

pub(crate) const MAX_VARIANTS: usize = 64;
pub(crate) const MAX_VARIABLE_DEPTH: u32 = 3;

pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Lone surrogates become U+FFFD, as Node writes them to the system.
pub(crate) fn lossy(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// A fixed expression of the original.
pub(crate) fn fixed_re(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(re) => re,
        Err(e) => panic!(
            "a fixed expression does not compile: {source}: {}",
            e.message
        ),
    }
}

/// A `static` expression, compiled on first use.
macro_rules! fixed {
    ($name:ident, $source:expr, $flags:expr) => {
        static $name: std::sync::LazyLock<sb_js::jsre::RegExp> = std::sync::LazyLock::new(|| {
            $crate::agents::tools::shell_guard::fixed_re($source, $flags)
        });
    };
}
pub(crate) use fixed;

/// `re.test(text)`.
pub(crate) fn test(re: &RegExp, text: &[u16]) -> Result<bool, JsError> {
    re.clone().try_test(text)
}

/// `re.exec(text)`, from the start of the text.
pub(crate) fn exec(re: &RegExp, text: &[u16]) -> Result<Option<Match>, JsError> {
    re.clone().try_exec(text)
}

/// Group `i` of a match, `undefined` as `None`.
pub(crate) fn group(found: &Match, text: &[u16], i: usize) -> Option<Vec<u16>> {
    found.group(text, i).map(<[u16]>::to_vec)
}

/// any: unknown text (an opaque variable); deep: `**`; star: `*`; one: `?` or `[…]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wild {
    Any,
    Deep,
    Star,
    One,
}

/// A word as a sequence of known text and parts only the shell can fill in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Text(Vec<u16>),
    Wild {
        wild: Wild,
        raw: Vec<u16>,
        cls: Option<Vec<u16>>,
    },
}

pub(crate) type Pattern = Vec<Part>;

pub(crate) fn any_pattern() -> Pattern {
    vec![Part::Wild {
        wild: Wild::Any,
        raw: Vec::new(),
        cls: None,
    }]
}

/// A lexer word, its value in units.
#[derive(Clone, Debug)]
pub(crate) struct Word {
    pub value: Vec<u16>,
    pub raw: String,
    pub expands: Vec<String>,
    pub glob: bool,
}

pub(crate) fn merge(parts: Vec<Part>) -> Pattern {
    let mut out: Pattern = Vec::new();
    for part in parts {
        match (part, out.last_mut()) {
            (Part::Text(text), Some(Part::Text(last))) => last.extend(text),
            (Part::Text(text), _) if text.is_empty() => {}
            (part, _) => out.push(part),
        }
    }
    out
}

pub(crate) fn lead_text(p: &[Part]) -> &[u16] {
    match p.first() {
        Some(Part::Text(text)) => text,
        _ => &[],
    }
}

pub(crate) fn drop_lead(p: &[Part], chars: usize) -> Pattern {
    let lead = lead_text(p);
    let mut parts = vec![Part::Text(lead.get(chars..).unwrap_or_default().to_vec())];
    parts.extend(p.iter().skip(1).cloned());
    merge(parts)
}

/// What the command itself does to its variables.
#[derive(Debug, Default)]
pub(crate) struct Bindings {
    /// Literal assignments and `for` lists: every value a name is given.
    pub assigned: std::collections::HashMap<String, Vec<Word>>,
    /// Names set by something this reader cannot evaluate (`read`, `printf -v`, `let`…).
    pub opaque: std::collections::HashSet<String>,
    /// `eval`/`source` can set any variable.
    pub everything: bool,
    /// `set --`, `shift` or a function body: the positional parameters are unknown.
    pub positional: bool,
}

pub(crate) struct Scope<'a> {
    pub cwd: &'a str,
    pub home: String,
    pub cmd: bool,
    pub env: &'a [(String, String)],
    pub vars: Bindings,
    /// A leading `*`/`?` can match a leading dot (dotglob, GLOBIGNORE, cmd.exe programs).
    pub dot_matches: bool,
    pub globstar: bool,
    pub nocase: bool,
    pub glob_entry_budget: f64,
}

/// `env[name]` of a plain object: its own entry, else what `Object.prototype` holds.
pub(crate) enum Lookup<'a> {
    Value(&'a str),
    Undefined,
    /// A function or object of the prototype: the original throws once it splits its text.
    Prototype,
}

/// The names every plain object answers for.
pub(crate) const PROTOTYPE_NAMES: [&str; 12] = [
    "constructor",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

pub(crate) fn lookup<'a>(env: &'a [(String, String)], name: &str) -> Lookup<'a> {
    match env.iter().find(|(key, _)| key == name) {
        Some((_, value)) => Lookup::Value(value),
        None if PROTOTYPE_NAMES.contains(&name) => Lookup::Prototype,
        None => Lookup::Undefined,
    }
}

/// Text of outside input with its lone surrogates stood in for, so that code over `str` reads
/// it as the original reads the units, and gives them back to what is shown.
pub(crate) struct Carried {
    pub text: String,
    pub(crate) marks: Vec<(char, u16)>,
}

impl Carried {
    pub(crate) fn new(input: &JsString) -> Self {
        if let Some(text) = input.to_utf8() {
            return Carried {
                text,
                marks: Vec::new(),
            };
        }
        let mut free = ('\u{F700}'..='\u{F8FF}').filter(|&c| !input.units().contains(&(c as u16)));
        let mut marks: Vec<(char, u16)> = Vec::new();
        let text = char::decode_utf16(input.units().iter().copied())
            .map(|read| match read {
                Ok(c) => c,
                Err(lone) => {
                    let unit = lone.unpaired_surrogate();
                    match marks.iter().find(|(_, held)| *held == unit) {
                        Some(&(mark, _)) => mark,
                        None => {
                            let mark = free.next().unwrap_or('\u{FFFD}');
                            marks.push((mark, unit));
                            mark
                        }
                    }
                }
            })
            .collect();
        Carried { text, marks }
    }

    /// `text`, made of this input, with the lone surrogates back.
    pub(crate) fn restore(&self, text: &str) -> JsString {
        if self.marks.is_empty() {
            return JsString::from(text);
        }
        let units = text
            .encode_utf16()
            .map(|u| {
                self.marks
                    .iter()
                    .find(|(mark, _)| *mark as u32 == u32::from(u))
                    .map_or(u, |&(_, lone)| lone)
            })
            .collect();
        JsString::from_units(units)
    }

    /// `text` as Node hands it to the system.
    pub(crate) fn for_system(&self, text: &str) -> String {
        self.restore(text).to_string_lossy()
    }
}
