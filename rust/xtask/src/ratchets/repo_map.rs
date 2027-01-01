//! `scripts/repo-map-doctor.mjs`: keeps a repo map true to the code, and routes a task to the
//! module cards it needs. Where the modules are and what their imports are is the [`Layout`]'s;
//! everything read from the map is the original's.

use std::collections::BTreeMap;
use std::path::Path;

use sb_js::json::{Value, parse, stringify};
use sb_js::jsre::{self, RegExp};

use crate::support::{Ctx, Result, entries, join, string_of, text, units};

/// Where a map and its modules are. The original's is [`Layout::typescript`].
#[derive(Clone, Copy)]
pub struct Layout {
    pub map_path: &'static str,
    /// A module `m` is the directory `<prefix>m` of the checkout.
    pub prefix: &'static str,
    pub fix_command: &'static str,
    /// The layer every module may import.
    pub foundation: &'static [&'static str],
    pub usage: &'static str,
    /// The words of this tree's path noise, filler beside the shared [`FILLER`].
    pub path_filler: &'static str,
}

impl Layout {
    /// The original's: a module is a directory under `src/`.
    #[must_use]
    pub const fn typescript() -> Layout {
        Layout {
            map_path: "docs/architecture/repo_map.yaml",
            prefix: "src/",
            fix_command: "node scripts/repo-map-doctor.mjs --write",
            foundation: &["types", "utils", "common", "security", "config"],
            usage: "usage: repo-map-doctor.mjs [--write | --route <words…>] [--root <dir>]",
            path_filler: "src ts tsx js mjs cjs",
        }
    }

    /// The Rust tree: a module `m` is the crate `rust/crates/sb-m`.
    #[must_use]
    pub const fn rust() -> Layout {
        Layout {
            map_path: "rust/repo_map.yaml",
            prefix: "rust/crates/sb-",
            fix_command: "cargo xtask repo-map --write",
            foundation: &[
                "js",
                "log",
                "rt",
                "values",
                "contracts",
                "config",
                "security",
                "sqlite",
                "net",
                "proc",
            ],
            usage: "usage: cargo xtask repo-map [--write | --route <words…>] [--root <dir>]",
            // `js` is a crate here (sb-js), so it is no noise.
            path_filler: "src rs lib toml rust crates sb",
        }
    }
}

pub const FIELDS: [&str; 9] = [
    "purpose",
    "entrypoints",
    "depends_on",
    "contracts",
    "read_when",
    "skip_when",
    "centers",
    "violations",
    "note",
];
const REQUIRED: [&str; 5] = [
    "purpose",
    "entrypoints",
    "depends_on",
    "contracts",
    "read_when",
];

/// The modules, and for each one the modules it imports with one example import per edge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    pub modules: Vec<String>,
    pub edges: BTreeMap<String, Vec<(String, String)>>,
}

impl Scan {
    fn edges_of(&self, module: &str) -> &[(String, String)] {
        self.edges.get(module).map_or(&[], Vec::as_slice)
    }
}

/// A card: its fields as the object holds them.
pub type Card = Vec<(String, Value)>;

#[derive(Debug, Default)]
pub struct ParsedMap {
    /// In the object's property order.
    pub nodes: Vec<(String, Card)>,
    pub problems: Vec<String>,
}

/// The names an object inherits, of those the map's line shapes can spell.
fn inherited(key: &str) -> bool {
    matches!(key, "constructor" | "__proto__")
}

fn field<'a>(card: &'a Card, key: &str) -> Option<&'a Value> {
    card.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn set(card: &mut Card, key: &str, value: Value) {
    // Assigning `__proto__` sets a prototype, no key.
    if key == "__proto__" {
        return;
    }
    match card.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => card.push((key.to_owned(), value)),
    }
}

/// An integer key comes before the others, in number order, as an object lists it.
fn object_order(nodes: &mut [(String, Card)]) {
    nodes.sort_by_key(|(name, _)| {
        name.parse::<u32>()
            .ok()
            .filter(|n| *n != u32::MAX && n.to_string() == *name)
            .map_or((1, 0), |n| (0, n))
    });
}

fn json(raw: &str, at: &str, problems: &mut Vec<String>) -> Value {
    match parse(raw) {
        Ok(value) => value,
        Err(_) => {
            problems.push(format!("{at}: value is not JSON: {raw}"));
            Value::Undefined
        }
    }
}

fn captures(re: &mut RegExp, line: &[u16]) -> Option<(String, String)> {
    let m = re.exec(line)?;
    let group = |i| m.group(line, i).map(text).unwrap_or_default();
    Some((group(1), group(2)))
}

/// Cards by module name, plus every line that does not read.
#[must_use]
pub fn parse_map(layout: &Layout, source: &str) -> ParsedMap {
    let mut out = ParsedMap::default();
    let mut blank = jsre::fixed(r"^\s*#", "");
    let mut top = jsre::fixed(r"^([a-z_]+):\s*(.*)$", "");
    let mut card_head = jsre::fixed(r"^ {2}([a-z0-9][a-z0-9-]*):\s*$", "");
    let mut field_line = jsre::fixed(r"^ {4}([a-z_]+):\s*(.*)$", "");
    let mut below = jsre::fixed(r"^ {6}\S", "");
    let mut item = jsre::fixed(r"^ {6}- (.+)$", "");
    let mut entry = jsre::fixed(r"^ {6}([\w./-][\w./*-]*):\s+(.+)$", "");
    let mut in_nodes = false;
    let mut node: Option<usize> = None;
    let mut current: Option<String> = None;
    let mut inline = false;
    for (i, line) in source.replace("\r\n", "\n").split('\n').enumerate() {
        let at = format!("{}:{}", layout.map_path, i + 1);
        let line16 = units(line);
        if sb_js::trim(line).is_empty() || blank.test(&line16) {
            continue;
        }
        let card_match = in_nodes
            .then(|| captures(&mut card_head, &line16))
            .flatten();
        if let Some((key, rest)) = captures(&mut top, &line16) {
            in_nodes = key == "nodes" && rest.is_empty();
            node = None;
            current = None;
        } else if let Some((name, _)) = card_match {
            current = None;
            let existing = out.nodes.iter().position(|(n, _)| *n == name);
            if existing.is_some() || inherited(&name) && name != "__proto__" {
                out.problems
                    .push(format!("{at}: card \"{name}\" appears twice"));
            }
            node = Some(match existing {
                Some(found) => {
                    if let Some((_, card)) = out.nodes.get_mut(found) {
                        card.clear();
                    }
                    found
                }
                None => {
                    out.nodes.push((name, Card::new()));
                    out.nodes.len() - 1
                }
            });
        } else if let Some((name, card)) = node.and_then(|n| out.nodes.get_mut(n)) {
            if let Some((key, rest)) = captures(&mut field_line, &line16) {
                inline = !rest.is_empty();
                if field(card, &key).is_some() || inherited(&key) {
                    out.problems
                        .push(format!("{at}: card \"{name}\" sets \"{key}\" twice"));
                }
                let value = if inline {
                    json(&rest, &at, &mut out.problems)
                } else {
                    Value::Null
                };
                set(card, &key, value);
                current = Some(key);
            } else if let Some(key) = current.as_deref()
                && inline
                && below.test(&line16)
            {
                let hint = if key == "depends_on" {
                    format!(" ({} rewrites it)", layout.fix_command)
                } else {
                    String::new()
                };
                out.problems.push(format!(
                    "{at}: \"{key}\" has a value on its line and items below it — keep one form{hint}"
                ));
            } else if let Some(key) = current.as_deref()
                && let Some((raw, _)) = captures(&mut item, &line16)
            {
                match field(card, key) {
                    Some(Value::Array(list)) => {
                        let mut list = list.clone();
                        list.push(json(&raw, &at, &mut out.problems));
                        set(card, key, Value::Array(list));
                    }
                    Some(Value::Null) | None => {
                        let value = json(&raw, &at, &mut out.problems);
                        set(card, key, Value::Array(vec![value]));
                    }
                    Some(_) => out
                        .problems
                        .push(format!("{at}: \"{key}\" mixes a list with another value")),
                }
            } else if let Some(key) = current.as_deref()
                && let Some((name_of_entry, raw)) = captures(&mut entry, &line16)
            {
                match field(card, key) {
                    Some(Value::Object(_) | Value::Null) | None => {
                        let mut map = match field(card, key) {
                            Some(Value::Object(map)) => map.clone(),
                            _ => sb_js::json::Object::new(),
                        };
                        let value = json(&raw, &at, &mut out.problems);
                        map.insert(sb_js::JsString::from(name_of_entry.as_str()), value);
                        set(card, key, Value::Object(map));
                    }
                    Some(_) => out
                        .problems
                        .push(format!("{at}: \"{key}\" mixes a map with another value")),
                }
            } else {
                out.problems
                    .push(format!("{at}: unreadable line: {}", sb_js::trim(line)));
            }
        } else {
            out.problems
                .push(format!("{at}: unreadable line: {}", sb_js::trim(line)));
        }
    }
    object_order(&mut out.nodes);
    out
}

fn list_of(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(a)) => a,
        _ => &[],
    }
}

fn is_string_list(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Array(a)) if a.iter().all(|s| matches!(s, Value::String(s) if !sb_js::trim(&s.to_string_lossy()).is_empty())))
}

/// `a === b` of two values of a parsed file: an object is only itself.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(_) | Value::Object(_), _) => false,
        _ => a == b,
    }
}

fn is_key(set: &[(String, String)], key: &str) -> bool {
    set.iter().any(|(k, _)| k == key) || inherited(key)
}

/// Every way the cards disagree with the code, one sentence each.
#[must_use]
pub fn check_map(
    layout: &Layout,
    nodes: &[(String, Card)],
    scan: &Scan,
    root: &Path,
) -> Vec<String> {
    let mut problems = Vec::new();
    let fix = format!("run {}", layout.fix_command);
    for module in &scan.modules {
        if !nodes.iter().any(|(n, _)| n == module) && !inherited(module) {
            problems.push(format!(
                "{}{module}/ has no card — {fix}, then fill in its purpose, entrypoints and read_when",
                layout.prefix
            ));
        }
    }
    let mut arrow = jsre::fixed(r"→\s*([a-z0-9-]+)\s*$", "");
    for (name, card) in nodes {
        let at = format!("card \"{name}\"");
        let home = format!("{}{name}/", layout.prefix);
        if !scan.modules.contains(name) {
            problems.push(format!(
                "{at}: {home} does not exist — remove the card or rename it"
            ));
            continue;
        }
        for (key, _) in card {
            if !FIELDS.contains(&key.as_str()) {
                problems.push(format!(
                    "{at}: unknown field \"{key}\" (fields: {})",
                    FIELDS.join(", ")
                ));
            }
        }
        for key in REQUIRED {
            if matches!(field(card, key), None | Some(Value::Null)) {
                problems.push(format!("{at}: \"{key}\" is missing"));
            }
        }
        if !matches!(field(card, "purpose"), Some(Value::String(s)) if !sb_js::trim(&s.to_string_lossy()).is_empty())
        {
            problems.push(format!("{at}: \"purpose\" must be one non-empty sentence"));
        }
        if !is_string_list(field(card, "read_when")) || list_of(field(card, "read_when")).is_empty()
        {
            problems.push(format!("{at}: \"read_when\" needs at least one line"));
        }
        let entrypoints = list_of(field(card, "entrypoints"));
        if !is_string_list(field(card, "entrypoints"))
            || entrypoints.is_empty()
            || entrypoints.len() > 4
        {
            problems.push(format!("{at}: \"entrypoints\" lists 1 to 4 files"));
        }
        for e in entrypoints {
            let Value::String(e) = e else { continue };
            let e = e.to_string_lossy();
            if !e.starts_with(&home) {
                problems.push(format!("{at}: entrypoint {e} is not inside {home}"));
            } else if !root.join(&e).is_file() {
                problems.push(format!("{at}: entrypoint {e} does not exist"));
            }
        }
        for c in list_of(field(card, "contracts")) {
            let there = matches!(c, Value::String(s) if root
                .join("docs/contracts")
                .join(format!("{}.md", s.to_string_lossy()))
                .exists());
            if !there {
                problems.push(format!(
                    "{at}: contract \"{}\" is not a file in docs/contracts/",
                    string_of(Some(c))
                ));
            }
        }
        for s in list_of(field(card, "skip_when")) {
            let to = match s {
                Value::String(s) => {
                    let line = s.units();
                    arrow.exec(line).and_then(|m| m.group(line, 1).map(text))
                }
                _ => None,
            };
            match to {
                None => problems.push(format!(
                    "{at}: skip_when line must end with \"→ <card>\": {}",
                    stringify(s).unwrap_or_default()
                )),
                Some(to) if !scan.modules.contains(&to) => problems.push(format!(
                    "{at}: skip_when sends to \"{to}\", which has no module"
                )),
                Some(_) => {}
            }
        }
        if let Some(centers) = field(card, "centers")
            && !matches!(centers, Value::Object(_) | Value::Undefined)
        {
            problems.push(format!(
                "{at}: \"centers\" maps a sub-path to what it holds"
            ));
        }
        if let Some(note) = field(card, "note")
            && !matches!(note, Value::String(_) | Value::Undefined)
        {
            problems.push(format!("{at}: \"note\" is one string"));
        }
        for key in [
            "entrypoints",
            "depends_on",
            "contracts",
            "read_when",
            "skip_when",
        ] {
            let list = list_of(field(card, key));
            let mut twice: Vec<&Value> = Vec::new();
            for (i, x) in list.iter().enumerate() {
                if list.iter().take(i).any(|y| same(y, x)) && !twice.iter().any(|y| same(y, x)) {
                    twice.push(x);
                }
            }
            for x in twice {
                problems.push(format!(
                    "{at}: \"{key}\" lists {} twice",
                    stringify(x).unwrap_or_default()
                ));
            }
        }
        let mut declared: Vec<&Value> = Vec::new();
        for d in list_of(field(card, "depends_on")) {
            if !declared.iter().any(|y| same(y, d)) {
                declared.push(d);
            }
        }
        let actual = scan.edges_of(name);
        for (to, example) in actual {
            if !declared
                .iter()
                .any(|d| matches!(d, Value::String(s) if s.to_string_lossy() == *to))
            {
                problems.push(format!(
                    "{at}: imports {to} but depends_on omits it ({example}) — {fix}"
                ));
            }
        }
        for d in declared {
            let to = string_of(Some(d));
            if !is_key(actual, &to) {
                problems.push(format!(
                    "{at}: depends_on lists {to}, which it no longer imports — {fix}"
                ));
            }
        }
        check_violations(layout, name, card, actual, &mut problems);
    }
    problems
}

/// Holds a card's `violations` to the edges that leave the foundation layer.
fn check_violations(
    layout: &Layout,
    name: &str,
    card: &Card,
    actual: &[(String, String)],
    problems: &mut Vec<String>,
) {
    let at = format!("card \"{name}\"");
    let foundation = layout.foundation;
    let listed = foundation.join(", ");
    let recorded = match field(card, "violations") {
        None | Some(Value::Null | Value::Undefined) => Vec::new(),
        Some(map @ Value::Object(_)) => entries(map),
        Some(_) => {
            problems.push(format!(
                "{at}: \"violations\" maps the module an edge reaches to why it is wrong and its follow-up ticket"
            ));
            return;
        }
    };
    let in_foundation = foundation.contains(&name);
    if in_foundation {
        for (to, example) in actual {
            if foundation.contains(&to.as_str())
                || recorded.iter().any(|(k, _)| k == to)
                || inherited(to)
            {
                continue;
            }
            problems.push(format!(
                "{at}: imports {to} ({example}), but {name} is a foundation module ({listed}) and {to} is not — \
                 record it under \"violations\" as {to}: \"<why> Follow-up: #<ticket>\", or remove the import"
            ));
        }
    }
    let mut ticket = jsre::fixed(r"#\d+", "");
    for (to, why) in &recorded {
        if !in_foundation {
            problems.push(format!(
                "{at}: violations lists {to}, but only a foundation module's edges are violations ({listed}) — use \"note\""
            ));
        } else if !is_key(actual, to) {
            problems.push(format!(
                "{at}: violations lists {to}, which it no longer imports — remove the entry"
            ));
        } else if foundation.contains(&to.as_str()) {
            problems.push(format!(
                "{at}: violations lists {to}, which is a foundation module — remove the entry"
            ));
        } else if !matches!(why, Value::String(s) if ticket.test(s.units())) {
            problems.push(format!(
                "{at}: the {to} violation must name its follow-up ticket as #<id>"
            ));
        }
    }
}

fn flow(list: &[String]) -> String {
    let quoted: Vec<String> = list
        .iter()
        .map(|s| stringify(&Value::String(s.as_str().into())).unwrap_or_default())
        .collect();
    format!("[{}]", quoted.join(", "))
}

/// The map with every depends_on set to the imports, and a skeleton card for each module that
/// has none.
#[must_use]
pub fn write_depends_on(layout: &Layout, source: &str, scan: &Scan) -> String {
    let mut lines: Vec<String> = source
        .replace("\r\n", "\n")
        .split('\n')
        .map(str::to_owned)
        .collect();
    let derived = |module: &str| {
        let mut to: Vec<String> = scan
            .edges_of(module)
            .iter()
            .map(|(m, _)| m.clone())
            .collect();
        to.sort_by(|a, b| sb_js::cmp16(a, b));
        flow(&to)
    };
    let mut top = jsre::fixed(r"^[a-z_]+:", "");
    let mut nodes_key = jsre::fixed(r"^nodes:\s*$", "");
    let mut card_head = jsre::fixed(r"^ {2}([a-z0-9][a-z0-9-]*):\s*$", "");
    let mut outdent = jsre::fixed(r"^[^\s#]", "");
    let mut depends = jsre::fixed(r"^ {4}depends_on:", "");
    let mut deeper = jsre::fixed(r"^ {6}", "");
    let mut headers: Vec<(String, usize)> = Vec::new();
    let mut in_nodes = false;
    for (i, line) in lines.iter().enumerate() {
        let line = units(line);
        if top.test(&line) {
            in_nodes = nodes_key.test(&line);
        }
        if in_nodes && let Some((name, _)) = captures(&mut card_head, &line) {
            headers.push((name, i));
        }
    }
    // Last card first, so a line added or removed in one card does not move the cards still to come.
    for k in (0..headers.len()).rev() {
        let Some((name, line)) = headers.get(k).cloned() else {
            continue;
        };
        if !scan.modules.contains(&name) {
            continue;
        }
        let mut end = line + 1;
        let limit = headers.get(k + 1).map_or(lines.len(), |(_, l)| *l);
        while end < limit && lines.get(end).is_some_and(|l| !outdent.test(&units(l))) {
            end += 1;
        }
        let at = lines
            .get(line + 1..end)
            .unwrap_or_default()
            .iter()
            .position(|l| depends.test(&units(l)));
        let written = format!("    depends_on: {}", derived(&name));
        let Some(at) = at else {
            lines.insert((line + 1).min(lines.len()), written);
            continue;
        };
        // The old value may go on below its key as block items; they go with it.
        let mut after = line + 2 + at;
        while after < end && lines.get(after).is_some_and(|l| deeper.test(&units(l))) {
            after += 1;
        }
        lines.splice(line + 1 + at..after, [written]);
    }
    let mut out = lines.join("\n");
    // No map yet, or one without its `nodes:` key.
    if !jsre::fixed(r"^nodes:\s*$", "m").test(&units(&out)) {
        let head = sb_js::trim_end(&out).to_owned();
        let versioned = jsre::fixed(r"^version:", "m").test(&units(&out));
        out = format!(
            "{head}{}{}nodes:\n",
            if head.is_empty() { "" } else { "\n\n" },
            if versioned { "" } else { "version: 1\n\n" }
        );
    }
    let have: Vec<String> = parse_map(layout, &out)
        .nodes
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    for module in &scan.modules {
        if have.contains(module) {
            continue;
        }
        let card = [
            format!("  {module}:"),
            "    purpose: \"\"".to_owned(),
            "    entrypoints: []".to_owned(),
            format!("    depends_on: {}", derived(module)),
            "    contracts: []".to_owned(),
            "    read_when: []".to_owned(),
        ];
        let mut next: Vec<String> = out.split('\n').map(str::to_owned).collect();
        let before = next.iter().position(|l| {
            captures(&mut card_head, &units(l))
                .is_some_and(|(name, _)| sb_js::cmp16(&name, module).is_gt())
        });
        match before {
            Some(before) => {
                next.splice(before..before, card.into_iter().chain([String::new()]));
            }
            None => {
                while next.last().is_some_and(String::is_empty) {
                    next.pop();
                }
                next.push(String::new());
                next.extend(card);
                next.push(String::new());
            }
        }
        out = next.join("\n");
    }
    out
}

/// Words that say nothing about where code lives.
const FILLER: &str = "a an the and or nor but not no of to in on at by for from with into onto about over as if so \
is are was were be been being am it its this that these those there here \
i we you my our your me us they them their he she his her \
do does did done has have had can could should would will shall may might must \
when where what which who whom whose why how \
fix fixes fixed fixing bug bugs issue issues problem broken wrong \
add adds added adding change changes changed changing update updates updated updating make makes making \
use uses using new \
strada brain";

fn replaced(s: &[u16], source: &str, flags: &str, with: &str) -> Vec<u16> {
    jsre::replace(s, &mut jsre::fixed(source, flags), &units(with))
}

/// The words of a text, the same for a query and a card.
fn words_of(s: &str) -> Vec<String> {
    let s = replaced(&units(s), "(^|[^A-Za-z0-9])([A-Za-z])#", "g", "$1$2sharp");
    let s = replaced(&s, "[a-z]+n['’]t\\b", "gi", " ");
    let s = replaced(&s, "['’](?:s|d|ll|re|ve|m)\\b", "gi", "");
    let mut out = Vec::new();
    for token in s.split(|&c| !u8::try_from(c).is_ok_and(|b| b.is_ascii_alphanumeric())) {
        if token.is_empty() {
            continue;
        }
        let parts = replaced(token, "([a-z0-9])([A-Z])", "g", "$1 $2");
        let parts =
            text(&replaced(&parts, "([A-Z]+)([A-Z][a-z])", "g", "$1 $2")).to_ascii_lowercase();
        let parts: Vec<String> = parts.split(' ').map(str::to_owned).collect();
        let many = parts.len() > 1;
        out.extend(parts);
        if many {
            out.push(text(token).to_ascii_lowercase());
        }
    }
    out
}

/// The words of a query that can say where code lives.
#[must_use]
pub fn terms_of<S: AsRef<str>>(layout: &Layout, words: &[S]) -> Vec<String> {
    words
        .iter()
        .flat_map(|w| words_of(w.as_ref()))
        .filter(|w| {
            !FILLER
                .split(' ')
                .chain(layout.path_filler.split(' '))
                .any(|f| f == w)
        })
        .collect()
}

/// The word and every singular its spelling allows.
#[must_use]
pub fn singulars(w: &str) -> Vec<String> {
    let mut out = vec![w.to_owned()];
    let len = sb_js::len16(w);
    if len > 4 && w.ends_with("ies") {
        out.push(format!("{}y", sb_js::slice16(w, 0, Some(-3))));
    }
    if jsre::fixed("(?:s|x|z|ch|sh)es$", "").test(&units(w)) {
        out.push(sb_js::slice16(w, 0, Some(-2)).into_owned());
    }
    if len > 3 && jsre::fixed("[^isu]s$", "").test(&units(w)) {
        out.push(sb_js::slice16(w, 0, Some(-1)).into_owned());
    }
    out
}

/// A term matches a whole word, its plural or singular; from five letters on also the start of
/// a longer word.
fn matches(term: &str, word: &str) -> bool {
    let forms = singulars(term);
    singulars(word).iter().any(|x| forms.contains(x))
        || forms
            .iter()
            .any(|t| sb_js::len16(t) >= 5 && word.starts_with(t.as_str()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    pub name: String,
    pub score: f64,
}

fn shown(card: &Card, key: &str) -> String {
    match field(card, key) {
        None | Some(Value::Null | Value::Undefined) => String::new(),
        some => string_of(some),
    }
}

/// Cards ranked by how many of the words they match; no meaningful word matched is a miss.
#[must_use]
pub fn route<S: AsRef<str>>(layout: &Layout, nodes: &[(String, Card)], words: &[S]) -> Vec<Ranked> {
    let terms = terms_of(layout, words);
    let mut ranked = Vec::new();
    for (name, card) in nodes {
        let named = words_of(name);
        let centers = match field(card, "centers") {
            None | Some(Value::Null | Value::Undefined) => "{}".to_owned(),
            Some(v) => stringify(v).unwrap_or_default(),
        };
        let fields = [
            (3.0, named.clone()),
            (
                2.0,
                words_of(&format!(
                    "{} {}",
                    shown(card, "purpose"),
                    join(list_of(field(card, "read_when")), " ")
                )),
            ),
            (
                1.0,
                words_of(&format!(
                    "{} {centers}",
                    join(list_of(field(card, "entrypoints")), " ")
                )),
            ),
        ];
        let weigh = |t: &String| {
            fields
                .iter()
                .map(|(w, ws)| {
                    if ws.contains(t) {
                        *w
                    } else if ws.iter().any(|x| matches(t, x)) {
                        w - 0.5
                    } else {
                        0.0
                    }
                })
                .fold(0.0f64, f64::max)
        };
        let in_full =
            !named.is_empty() && named.iter().all(|n| terms.iter().any(|t| matches(t, n)));
        let score =
            terms.iter().fold(0.0, |sum, t| sum + weigh(t)) + if in_full { 1.0 } else { 0.0 };
        if score > 0.0 {
            ranked.push(Ranked {
                name: name.clone(),
                score,
            });
        }
    }
    ranked.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| sb_js::locale_compare(&a.name, &b.name))
    });
    ranked
}

/// One card as an agent reads it before opening any file.
#[must_use]
pub fn format_card(name: &str, card: &Card) -> String {
    let mut out = vec![
        format!("## {name} — {}", shown(card, "purpose")),
        format!(
            "  open first: {}",
            join(list_of(field(card, "entrypoints")), ", ")
        ),
    ];
    let contracts: Vec<String> = list_of(field(card, "contracts"))
        .iter()
        .map(|c| format!("docs/contracts/{}.md", string_of(Some(c))))
        .collect();
    out.push(format!(
        "  contracts:  {}",
        if contracts.is_empty() {
            "(none beyond the repo-wide ones)".to_owned()
        } else {
            contracts.join(", ")
        }
    ));
    let hop = join(list_of(field(card, "depends_on")), ", ");
    out.push(format!(
        "  1 hop:      {}",
        if hop.is_empty() {
            "(imports no other module)".to_owned()
        } else {
            hop
        }
    ));
    for r in list_of(field(card, "read_when")) {
        out.push(format!("  read when:  {}", string_of(Some(r))));
    }
    for s in list_of(field(card, "skip_when")) {
        out.push(format!("  skip when:  {}", string_of(Some(s))));
    }
    for (key, label) in [
        ("centers", "  center:     "),
        ("violations", "  violation:  → "),
    ] {
        if let Some(map) = field(card, key) {
            for (k, v) in entries(map) {
                out.push(format!("{label}{k} — {}", string_of(Some(&v))));
            }
        }
    }
    if let Some(note) = field(card, "note")
        && sb_js::json::truthy(note)
    {
        out.push(format!("  note:       {}", string_of(Some(note))));
    }
    out.join("\n")
}

/// The command. `scan` reads the modules and imports of a checkout.
pub fn main(
    ctx: &mut Ctx<'_>,
    argv: &[String],
    layout: &Layout,
    scan: &dyn Fn(&Path) -> Result<Scan>,
) -> Result<i32> {
    let root_at = argv.iter().position(|a| a == "--root");
    let root = match root_at {
        Some(at) => {
            let given = argv.get(at + 1).map_or(".", String::as_str);
            ctx.cwd.join(given)
        }
        None => ctx.root.clone(),
    };
    let args: Vec<&str> = argv
        .iter()
        .enumerate()
        .filter(|(i, _)| root_at.is_none_or(|at| *i != at && *i != at + 1))
        .map(|(_, a)| a.as_str())
        .collect();
    let usage = layout.usage;
    let name = "repo-map-doctor";
    if args.contains(&"--help") {
        ctx.log(&format!("{name}: {usage}"));
        return Ok(0);
    }
    let map_file = root.join(layout.map_path);
    let source = if map_file.exists() {
        crate::support::read_text(&map_file)?
    } else {
        String::new()
    };
    if args.first() == Some(&"--route") {
        let words = args.get(1..).unwrap_or_default();
        let query = words.join(" ");
        if terms_of(layout, words).is_empty() {
            ctx.error(&format!(
                "repo-map: no meaningful word in the query \"{query}\": name the module, file or concept you are after.\n{usage}"
            ));
            return Ok(2);
        }
        let parsed = parse_map(layout, &source);
        let hits = route(layout, &parsed.nodes, words);
        if hits.is_empty() {
            ctx.log(&format!(
                "repo-map: no card matches \"{query}\". A miss is a bug in the map: search, then add the words to the right card's read_when in this same change."
            ));
            return Ok(1);
        }
        for hit in hits.iter().take(3) {
            if let Some((_, card)) = parsed.nodes.iter().find(|(n, _)| *n == hit.name) {
                ctx.log(&format!("{}\n", format_card(&hit.name, card)));
            }
        }
        return Ok(0);
    }
    let scanned = scan(&root)?;
    if args.first() == Some(&"--write") {
        if let Some(parent) = map_file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::support::fs_failure(&e, "mkdir", parent))?;
        }
        std::fs::write(&map_file, write_depends_on(layout, &source, &scanned))
            .map_err(|e| crate::support::fs_failure(&e, "open", &map_file))?;
        ctx.log(&format!(
            "repo-map: depends_on rewritten from the imports of {} modules in {}",
            scanned.modules.len(),
            layout.map_path
        ));
        return Ok(0);
    }
    if let Some(first) = args.first() {
        ctx.error(&format!("{name}: unexpected argument {first}\n{usage}"));
        return Ok(2);
    }
    if source.is_empty() {
        ctx.error(&format!("repo-map: {} does not exist", layout.map_path));
        return Ok(1);
    }
    let parsed = parse_map(layout, &source);
    let mut problems = parsed.problems;
    problems.extend(check_map(layout, &parsed.nodes, &scanned, &root));
    let edges: usize = scanned.edges.values().map(Vec::len).sum();
    for p in &problems {
        ctx.error(&format!("repo-map: {p}"));
    }
    ctx.log(&if problems.is_empty() {
        format!(
            "repo-map: clean — {} modules, {edges} import edges, every card matches the code",
            scanned.modules.len()
        )
    } else {
        format!(
            "repo-map: {} problem(s) across {} modules",
            problems.len(),
            scanned.modules.len()
        )
    });
    Ok(i32::from(!problems.is_empty()))
}

/// The crates under `rust/crates/` named `sb-*`, and the crates each one's `[dependencies]`
/// (and `[build-dependencies]`) name: a dev-dependency serves tests, which are no edge.
pub fn scan_crates(root: &Path) -> Result<Scan> {
    let crates = root.join("rust/crates");
    let mut modules: Vec<String> = std::fs::read_dir(&crates)
        .map_err(|e| crate::support::fs_failure(&e, "scandir", &crates))?
        .filter_map(std::result::Result::ok)
        .filter(|e| e.path().join("Cargo.toml").is_file())
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("sb-")
                .map(str::to_owned)
        })
        .collect();
    modules.sort_by(|a, b| sb_js::cmp16(a, b));
    let mut scan = Scan {
        modules: modules.clone(),
        edges: BTreeMap::new(),
    };
    for module in &modules {
        let manifest = format!("rust/crates/sb-{module}/Cargo.toml");
        let source = crate::support::read_text(&root.join(&manifest))?;
        let mut edges: Vec<(String, String)> = Vec::new();
        let mut table = String::new();
        for line in source.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                table = line.to_owned();
                continue;
            }
            let runtime = table.ends_with("dependencies]") && !table.contains("dev-dependencies");
            let Some(rest) = line.strip_prefix("sb-").filter(|_| runtime) else {
                continue;
            };
            let to: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            if to != *module && modules.contains(&to) && !edges.iter().any(|(m, _)| *m == to) {
                edges.push((to.clone(), format!("{manifest} depends on \"sb-{to}\"")));
            }
        }
        scan.edges.insert(module.clone(), edges);
    }
    Ok(scan)
}
