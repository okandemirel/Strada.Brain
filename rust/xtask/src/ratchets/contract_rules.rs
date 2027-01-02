//! The Rust form of two contract rules, over test files.
//!
//! `dist-reader-says-so`: a test that builds a path into the repository's `dist/` fails, when it
//! is missing, asking for the build first. A path is followed from `repo_root()`,
//! `repository_root()`, `env!("CARGO_MANIFEST_DIR")` or a function of the file that returns one
//! of them, through `let`, `const`, `concat!`, `format!` and `.join("…")`. A root or a part that
//! is only known at run time is not followed.
//!
//! `repo-scan-carries-its-limit`: cargo test has no per-test time limit, so a test that walks the
//! repository needs none of its own. The rule holds as long as no limit is put on the checks.

use std::collections::BTreeMap;
use std::str::FromStr;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

use crate::dist_build::READS_BUILD;
use crate::support::{matches, re};

type Segments = Vec<String>;

const ROOTS: [&str; 2] = ["repo_root", "repository_root"];

/// Methods that give the same path back.
const SAME: [&str; 10] = [
    "unwrap",
    "expect",
    "canonicalize",
    "clone",
    "to_path_buf",
    "to_owned",
    "to_string",
    "as_path",
    "as_str",
    "into",
];

fn join(base: &Segments, part: &str) -> Segments {
    let mut out = base.clone();
    for piece in part.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other.to_owned()),
        }
    }
    out
}

fn string_of(tree: Option<&TokenTree>) -> Option<String> {
    let TokenTree::Literal(literal) = tree? else {
        return None;
    };
    let text = literal.to_string();
    let (prefix, rest) = text.split_once('"')?;
    let (inside, _) = rest.rsplit_once('"')?;
    prefix
        .chars()
        .all(|c| c == 'r' || c == '#')
        .then(|| inside.to_owned())
}

fn word(tree: Option<&TokenTree>) -> Option<String> {
    match tree? {
        TokenTree::Ident(i) => Some(i.to_string()),
        _ => None,
    }
}

fn punct(tree: Option<&TokenTree>, c: char) -> bool {
    matches!(tree, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

fn group(tree: Option<&TokenTree>, delimiter: Delimiter) -> Option<Vec<TokenTree>> {
    match tree? {
        TokenTree::Group(g) if g.delimiter() == delimiter => Some(g.stream().into_iter().collect()),
        _ => None,
    }
}

struct Reader {
    /// The folder of the crate the file is of, from the repository root.
    krate: Segments,
    names: BTreeMap<String, Segments>,
    functions: BTreeMap<String, Segments>,
    /// (line, path into dist/)
    found: Vec<(usize, String)>,
}

impl Reader {
    fn note(&mut self, path: &Segments, tree: &TokenTree) {
        if path.first().is_some_and(|first| first == "dist") {
            let hit = (tree.span().start().line, path.join("/"));
            if !self.found.contains(&hit) {
                self.found.push(hit);
            }
        }
    }

    /// The path the tokens from `at` begin with, and where it ends.
    fn path_at(&mut self, trees: &[TokenTree], at: usize) -> Option<(Segments, usize)> {
        let (mut path, mut next) = self.head_at(trees, at)?;
        loop {
            if punct(trees.get(next), '?') {
                next += 1;
                continue;
            }
            if !punct(trees.get(next), '.') {
                break;
            }
            let Some(method) = word(trees.get(next + 1)) else {
                break;
            };
            let Some(args) = group(trees.get(next + 2), Delimiter::Parenthesis) else {
                break;
            };
            if method == "join" {
                let first = usize::from(punct(args.first(), '&'));
                let Some(part) = string_of(args.get(first)) else {
                    break;
                };
                path = join(&path, &part);
                self.note(&path, &trees[next + 1]);
            } else if method == "parent" {
                path.pop();
            } else if !SAME.contains(&method.as_str()) {
                break;
            }
            next += 3;
        }
        Some((path, next))
    }

    fn head_at(&mut self, trees: &[TokenTree], at: usize) -> Option<(Segments, usize)> {
        if punct(trees.get(at), '&') {
            return self.head_at(trees, at + 1);
        }
        let name = word(trees.get(at))?;
        // `helpers::repo_root()`, `std::path::Path::new(…)`: the name behind the modules.
        if name != "Path"
            && name != "PathBuf"
            && punct(trees.get(at + 1), ':')
            && punct(trees.get(at + 2), ':')
        {
            return self.head_at(trees, at + 3);
        }
        let call = group(trees.get(at + 1), Delimiter::Parenthesis);
        if let Some(args) = &call
            && args.is_empty()
        {
            if ROOTS.contains(&name.as_str()) {
                return Some((Vec::new(), at + 2));
            }
            if let Some(path) = self.functions.get(&name) {
                return Some((path.clone(), at + 2));
            }
        }
        if punct(trees.get(at + 1), '!') {
            let args = match trees.get(at + 2) {
                Some(TokenTree::Group(g)) => g.stream().into_iter().collect::<Vec<_>>(),
                _ => return None,
            };
            let path = match name.as_str() {
                "env" if string_of(args.first()).as_deref() == Some("CARGO_MANIFEST_DIR") => {
                    self.krate.clone()
                }
                "concat" => {
                    let (mut path, mut rest) = self.path_at(&args, 0)?;
                    while punct(args.get(rest), ',') {
                        let Some(part) = string_of(args.get(rest + 1)) else {
                            break;
                        };
                        path = join(&path, &part);
                        self.note(&path, &args[rest + 1]);
                        rest += 2;
                    }
                    path
                }
                "format" => {
                    let text = string_of(args.first())?;
                    // `{}/dist/…` or `{root}/dist/…`: what follows the first hole.
                    let (hole, after) = text.strip_prefix('{')?.split_once('}')?;
                    let base = if hole.is_empty() {
                        punct(args.get(1), ',').then_some(())?;
                        self.path_at(&args, 2)?.0
                    } else {
                        self.names.get(hole.split(':').next()?)?.clone()
                    };
                    let after = after.strip_prefix('/')?;
                    // A later hole ends the part that is known.
                    let known = match after.split_once('{') {
                        Some((fixed, _)) => fixed.rsplit_once('/').map_or("", |(whole, _)| whole),
                        None => after,
                    };
                    let path = join(&base, known);
                    self.note(&path, &trees[at]);
                    path
                }
                _ => return None,
            };
            return Some((path, at + 3));
        }
        // `Path::new(…)` and `PathBuf::from(…)`.
        if (name == "Path" || name == "PathBuf") && punct(trees.get(at + 1), ':') {
            let args = group(trees.get(at + 4), Delimiter::Parenthesis)?;
            let (path, _) = self.path_at(&args, 0)?;
            return Some((path, at + 5));
        }
        if call.is_none()
            && let Some(path) = self.names.get(&name)
        {
            return Some((path.clone(), at + 1));
        }
        None
    }

    fn walk(&mut self, trees: &[TokenTree]) {
        let mut at = 0;
        while at < trees.len() {
            let keyword = word(trees.get(at));
            if matches!(keyword.as_deref(), Some("let" | "const" | "static")) {
                let mut name_at = at + 1;
                if word(trees.get(name_at)).as_deref() == Some("mut") {
                    name_at += 1;
                }
                if let Some(name) = word(trees.get(name_at)) {
                    let equals = trees[name_at..]
                        .iter()
                        .take_while(|t| !punct(Some(t), ';'))
                        .position(|t| punct(Some(t), '='));
                    if let Some(equals) = equals {
                        let value = name_at + equals + 1;
                        match self.path_at(trees, value) {
                            Some((path, _)) => self.names.insert(name, path),
                            None => self.names.remove(&name),
                        };
                        at = value;
                        continue;
                    }
                }
            }
            // A function with no arguments whose last expression is a path.
            if keyword.as_deref() == Some("fn")
                && let (Some(name), Some(args)) = (
                    word(trees.get(at + 1)),
                    group(trees.get(at + 2), Delimiter::Parenthesis),
                )
                && let Some(body) = trees[at + 3..]
                    .iter()
                    .find_map(|t| group(Some(t), Delimiter::Brace))
            {
                let outer = self.names.clone();
                self.walk(&body);
                let start = body
                    .iter()
                    .rposition(|t| punct(Some(t), ';'))
                    .map_or(0, |semi| semi + 1);
                if args.is_empty()
                    && let Some((path, end)) = self.path_at(&body, start)
                    && end == body.len()
                {
                    self.functions.insert(name, path);
                }
                self.names = outer;
                at += 3;
                while group(trees.get(at), Delimiter::Brace).is_none() {
                    at += 1;
                }
                at += 1;
                continue;
            }
            // A name that follows a `.` is a field or a method, not a variable.
            let member = at > 0 && punct(trees.get(at - 1), '.');
            if !member && let Some((_, end)) = self.path_at(trees, at) {
                // Arguments inside what was read are read as well.
                for tree in &trees[at..end] {
                    if let TokenTree::Group(g) = tree {
                        self.walk(&g.stream().into_iter().collect::<Vec<_>>());
                    }
                }
                at = end;
                continue;
            }
            if let TokenTree::Group(g) = &trees[at] {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                self.walk(&inner);
            }
            at += 1;
        }
    }
}

/// The folder of the crate `file` is of: `rust/crates/<name>` or `rust/xtask`.
fn crate_of(file: &str) -> Segments {
    let parts: Vec<&str> = file.split('/').collect();
    let depth = if parts.get(1) == Some(&"crates") {
        3
    } else {
        2
    };
    parts.iter().take(depth).map(|p| (*p).to_owned()).collect()
}

/// The lines of `text` that build a path into the repository's `dist/`, with the path. `file` is
/// its path from the repository root. `Err` when the text is no Rust tokens.
pub fn dist_paths(file: &str, text: &str) -> Result<Vec<(usize, String)>, String> {
    let tokens = TokenStream::from_str(text).map_err(|e| e.to_string())?;
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    let mut reader = Reader {
        krate: crate_of(file),
        names: BTreeMap::new(),
        functions: BTreeMap::new(),
        found: Vec::new(),
    };
    // Twice: a function or a `const` may stand below its first use.
    reader.walk(&trees);
    reader.found.clear();
    reader.walk(&trees);
    reader.found.sort();
    Ok(reader.found)
}

/// One test file against `dist-reader-says-so`.
#[must_use]
pub fn dist_reader(file: &str, text: &str) -> Vec<String> {
    if !text.contains("dist") {
        return Vec::new();
    }
    let found = match dist_paths(file, text) {
        Ok(found) => found,
        Err(error) => return vec![format!("{file}: cannot be read as Rust: {error}")],
    };
    if matches(&mut re(READS_BUILD, ""), text) {
        return Vec::new();
    }
    found
        .into_iter()
        .map(|(line, path)| {
            format!(
                "{file}:{line}: reads {path} but does not ask for `npm run build` before the test"
            )
        })
        .collect()
}

/// A time limit on one of the check programs, by its test file or by nextest's configuration.
#[must_use]
pub fn per_test_limit(file: &str, text: &str) -> Option<String> {
    let limited = if file.ends_with(".toml") {
        text.contains("terminate-after")
    } else {
        let mut attribute = re(r"^\s*#\[\s*(?:ntest::)?timeout\b", "m");
        matches(&mut attribute, text)
    };
    limited.then(|| format!("{file}: puts a time limit on tests that walk the repository"))
}
