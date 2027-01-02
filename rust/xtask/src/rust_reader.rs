//! What the two checks of commits read in a Rust file: its test cases, assertions and skip
//! markers, the code outside its tests, and the pinned numbers of a `const`. Read from the
//! file's tokens, so a comment or a string is never taken for code.

use std::str::FromStr;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

use crate::ratchets::is_rust_source;
use crate::support::{matches, re};
use crate::test_integrity::{Counts, PinValue};

/// A commented-out case or assertion.
const COMMENTED: &str =
    r"^\s*(?:\/\/|\*|\/\*)\s*(?:#\[\s*(?:test|ignore)\b|(?:debug_)?assert(?:_\w+)?!\s*\()";

#[must_use]
pub fn is_rust(path: &str) -> bool {
    path.ends_with(".rs")
}

/// A Rust file that is a test as a whole: one the ratchets do not count as a source, or a
/// `tests_*.rs` module.
#[must_use]
pub fn is_test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    is_rust(path) && (!is_rust_source(path) || name.starts_with("tests_"))
}

/// One file, split into what is test code and what is not.
#[derive(Debug, Default)]
pub struct RustFile {
    pub cases: usize,
    pub skips: usize,
    /// The skips that are `ignore`: never run on any system.
    pub ignored: usize,
    /// Every assertion of the test code, as its tokens.
    pub assertions: Vec<String>,
    /// The tokens outside the top-level test items, doc comments left out.
    pub product: String,
    /// The lines (first, last; from 1) of the top-level test items.
    pub regions: Vec<(usize, usize)>,
    /// The tokens of the test code.
    pub tests: String,
}

impl RustFile {
    /// Whether the file holds test code.
    #[must_use]
    pub fn has_tests(&self) -> bool {
        !self.tests.is_empty()
    }
}

/// Reads `text`, all of it test code when `whole`. A text that is no Rust tokens is all
/// product, or all tests when `whole`.
#[must_use]
pub fn read(text: &str, whole: bool) -> RustFile {
    let mut file = RustFile::default();
    match TokenStream::from_str(text) {
        Ok(tokens) => {
            let tokens = trees(tokens);
            // `#![cfg(test)]` makes the file a test.
            let whole = whole
                || matches!(attribute(&tokens, 0), Some((body, true, _)) if is_cfg_test(&body));
            walk(&tokens, whole, true, &mut file);
        }
        Err(_) if whole => text.clone_into(&mut file.tests),
        Err(_) => text.clone_into(&mut file.product),
    }
    file
}

/// The counts a commit is judged by.
#[must_use]
pub fn measure(path: &str, text: &str) -> Counts {
    let file = read(text, is_test_file(path));
    let mut commented = re(COMMENTED, "");
    Counts {
        cases: file.cases,
        assertions: file.assertions.len(),
        skips: file.skips,
        commented: text
            .split('\n')
            .filter(|l| matches(&mut commented, l))
            .count(),
    }
}

/// The assertions of `before` that `after` no longer holds word for word.
#[must_use]
pub fn rewritten_assertions(path: &str, before: &str, after: &str) -> usize {
    let whole = is_test_file(path);
    let mut left = read(after, whole).assertions;
    read(before, whole)
        .assertions
        .iter()
        .filter(|a| match left.iter().position(|b| b == *a) {
            Some(at) => {
                left.swap_remove(at);
                false
            }
            None => true,
        })
        .count()
}

/// `parent` with the test items of `head` in place of its own: a revert that keeps the
/// fix commit's inline tests.
#[must_use]
pub fn keep_tests(parent: &str, head: &str) -> String {
    let kept = read(head, false).regions;
    if kept.is_empty() {
        return parent.to_owned();
    }
    let inside = |regions: &[(usize, usize)], line: usize| {
        regions
            .iter()
            .any(|(from, to)| (*from..=*to).contains(&line))
    };
    let own = read(parent, false).regions;
    let lines = parent.split_inclusive('\n').enumerate();
    let mut out: String = lines
        .filter(|(i, _)| !inside(&own, i + 1))
        .map(|(_, l)| l)
        .collect();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.extend(
        head.split_inclusive('\n')
            .enumerate()
            .filter(|(i, _)| inside(&kept, i + 1))
            .map(|(_, l)| l),
    );
    out
}

fn trees(stream: TokenStream) -> Vec<TokenTree> {
    stream.into_iter().collect()
}

fn punct(tree: Option<&TokenTree>, c: char) -> bool {
    matches!(tree, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

/// An attribute at `at`: its body, whether it is an inner one, and the index behind it.
fn attribute(tokens: &[TokenTree], at: usize) -> Option<(Vec<TokenTree>, bool, usize)> {
    if !punct(tokens.get(at), '#') {
        return None;
    }
    let inner = punct(tokens.get(at + 1), '!');
    let body = at + if inner { 2 } else { 1 };
    match tokens.get(body) {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket => {
            Some((trees(g.stream()), inner, body + 1))
        }
        _ => None,
    }
}

/// The last name of the attribute's path: `test` of `#[sb::test(..)]`.
fn name(body: &[TokenTree]) -> String {
    let mut name = String::new();
    for tree in body {
        match tree {
            TokenTree::Ident(i) => name = i.to_string(),
            TokenTree::Punct(p) if p.as_char() == ':' => {}
            _ => break,
        }
    }
    name
}

/// `test` named by a predicate itself or by an `all(..)` in it.
fn asks_for_test(predicate: &[TokenTree]) -> bool {
    predicate.iter().enumerate().any(|(i, tree)| match tree {
        TokenTree::Ident(id) if id == "test" => true,
        TokenTree::Group(g) => {
            let all =
                i > 0 && matches!(predicate.get(i - 1), Some(TokenTree::Ident(id)) if id == "all");
            all && asks_for_test(&trees(g.stream()))
        }
        _ => false,
    })
}

fn is_cfg_test(body: &[TokenTree]) -> bool {
    name(body) == "cfg"
        && matches!(body.get(1), Some(TokenTree::Group(g)) if asks_for_test(&trees(g.stream())))
}

fn mentions(stream: &[TokenTree], ident: &str) -> bool {
    stream.iter().any(|tree| match tree {
        TokenTree::Ident(i) => i == ident,
        TokenTree::Group(g) => mentions(&trees(g.stream()), ident),
        _ => false,
    })
}

/// Behind the item that starts at `at`: its first braces, with a `;` right behind them (a `use`
/// list), or the `;` that ends it.
fn item_end(tokens: &[TokenTree], at: usize) -> usize {
    let end = tokens
        .iter()
        .enumerate()
        .skip(at)
        .find(|(_, tree)| match tree {
            TokenTree::Group(g) => g.delimiter() == Delimiter::Brace,
            TokenTree::Punct(p) => p.as_char() == ';',
            _ => false,
        })
        .map_or(tokens.len(), |(i, _)| i + 1);
    end + usize::from(punct(tokens.get(end), ';'))
}

/// The tokens of `tree` as text, its doc comments left out.
fn plain(tree: &TokenTree) -> String {
    let TokenTree::Group(group) = tree else {
        return tree.to_string();
    };
    let tokens = trees(group.stream());
    let mut text = String::new();
    let mut at = 0;
    while let Some(tree) = tokens.get(at) {
        match attribute(&tokens, at) {
            Some((body, _, after)) if name(&body) == "doc" => at = after,
            _ => {
                push(&mut text, &plain(tree));
                at += 1;
            }
        }
    }
    let (open, close) = match group.delimiter() {
        Delimiter::Parenthesis => ("(", ")"),
        Delimiter::Brace => ("{", "}"),
        Delimiter::Bracket => ("[", "]"),
        Delimiter::None => ("", ""),
    };
    format!("{open}{text}{close}")
}

fn is_assertion(tokens: &[TokenTree], at: usize) -> Option<String> {
    let Some(TokenTree::Ident(id)) = tokens.get(at) else {
        return None;
    };
    let word = id.to_string();
    let named = ["assert", "debug_assert", "prop_assert"]
        .iter()
        .any(|p| word == *p || word.strip_prefix(p).is_some_and(|r| r.starts_with('_')));
    if !named {
        return None;
    }
    let defined = at > 0 && matches!(tokens.get(at - 1), Some(TokenTree::Ident(i)) if i == "fn");
    let arguments = if punct(tokens.get(at + 1), '!') {
        tokens.get(at + 2)
    } else if word == "assert_replay" && !defined {
        tokens.get(at + 1)
    } else {
        None
    };
    match arguments {
        Some(TokenTree::Group(g)) => Some(format!("{word} {g}")),
        _ => None,
    }
}

/// Goes over one level of tokens; `test` says they are test code already.
fn walk(tokens: &[TokenTree], test: bool, top: bool, file: &mut RustFile) {
    let mut at = 0;
    while let Some(tree) = tokens.get(at) {
        let mut attributes = Vec::new();
        let mut next = at;
        while let Some((body, inner, after)) = attribute(tokens, next) {
            attributes.push((body, inner));
            next = after;
        }
        if attributes.is_empty() {
            if test {
                push(&mut file.tests, &plain(tree));
                if let Some(assertion) = is_assertion(tokens, at) {
                    file.assertions.push(assertion);
                }
            } else if top {
                push(&mut file.product, &plain(tree));
            }
            if let TokenTree::Group(g) = tree {
                // A group's own tokens are already in its parent's text.
                let mut inside = RustFile::default();
                walk(&trees(g.stream()), test, false, &mut inside);
                if test {
                    inside.tests.clear();
                }
                file.absorb(inside);
            }
            at += 1;
            continue;
        }
        let is_case = attributes.iter().any(|(b, _)| name(b) == "test");
        let opens = is_case || attributes.iter().any(|(b, inner)| !inner && is_cfg_test(b));
        for (body, inner) in &attributes {
            match name(body).as_str() {
                "test" => file.cases += 1,
                "ignore" => file.ignore(),
                "cfg_attr" if mentions(body, "ignore") => file.ignore(),
                // The markers of a case that runs on some systems only.
                "cfg" if !is_cfg_test(body) && (is_case || (*inner && test)) => file.skips += 1,
                _ => {}
            }
        }
        let own_attributes: String = attributes
            .iter()
            .filter(|(b, _)| name(b) != "doc")
            .map(|(b, inner)| {
                let bang = if *inner { "!" } else { "" };
                let body: TokenStream = b.iter().cloned().collect();
                format!("#{bang}[{body}] ")
            })
            .collect();
        if attributes.iter().any(|(_, inner)| *inner) {
            push(
                if test {
                    &mut file.tests
                } else {
                    &mut file.product
                },
                &own_attributes,
            );
            at = next;
            continue;
        }
        let end = item_end(tokens, next);
        let item = tokens.get(next..end).unwrap_or_default();
        let mut found = RustFile::default();
        walk(item, test || opens, false, &mut found);
        let text: String = item.iter().map(|t| plain(t) + " ").collect();
        if test || opens {
            push(
                &mut file.tests,
                format!("{own_attributes}{text}").trim_end(),
            );
            found.tests.clear();
            if top
                && !test
                && let (Some(first), Some(last)) = (tokens.get(at), item.last())
            {
                file.regions
                    .push((first.span().start().line, last.span().end().line));
            }
        } else if top {
            push(
                &mut file.product,
                format!("{own_attributes}{text}").trim_end(),
            );
        }
        file.absorb(found);
        at = end.max(next);
    }
}

fn push(text: &mut String, more: &str) {
    text.push_str(more);
    text.push(' ');
}

impl RustFile {
    fn ignore(&mut self) {
        self.skips += 1;
        self.ignored += 1;
    }

    /// What was found below one level: counts and test code, not product text.
    fn absorb(&mut self, below: RustFile) {
        self.cases += below.cases;
        self.skips += below.skips;
        self.ignored += below.ignored;
        self.assertions.extend(below.assertions);
        self.tests.push_str(&below.tests);
    }
}

/// The value of `const name` in `text`: a number, a `&[("path", n), ..]` list or a
/// `Type { field: n, .. }` literal. `None` when there is no such `const` or it is none of these.
#[must_use]
pub fn read_const(text: &str, wanted: &str) -> Option<PinValue> {
    find_const(&trees(TokenStream::from_str(text).ok()?), wanted)
}

fn find_const(tokens: &[TokenTree], wanted: &str) -> Option<PinValue> {
    for (at, tree) in tokens.iter().enumerate() {
        match tree {
            TokenTree::Ident(id)
                if id == "const"
                    && matches!(tokens.get(at + 1), Some(TokenTree::Ident(n)) if n == wanted) =>
            {
                let rest = tokens.get(at + 2..).unwrap_or_default();
                let end = rest.iter().position(|t| punct(Some(t), ';'))?;
                let declaration = rest.get(..end)?;
                let equals = declaration.iter().position(|t| punct(Some(t), '='))?;
                return value(declaration.get(equals + 1..)?);
            }
            TokenTree::Group(g) => {
                if let Some(found) = find_const(&trees(g.stream()), wanted) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

/// A decimal integer literal, its suffix and `_` left out. Of no other literal is the value read.
fn number(tree: Option<&TokenTree>) -> Option<f64> {
    let Some(TokenTree::Literal(l)) = tree else {
        return None;
    };
    let text = l.to_string().replace('_', "");
    let suffix = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = text.strip_suffix(suffix)?;
    (suffix.is_empty() || suffix.starts_with(['u', 'i'])).then(|| digits.parse().ok())?
}

/// The items between the commas of a group.
fn parts(tokens: &[TokenTree]) -> impl Iterator<Item = &[TokenTree]> {
    tokens
        .split(|t| punct(Some(t), ','))
        .filter(|p| !p.is_empty())
}

fn value(expression: &[TokenTree]) -> Option<PinValue> {
    match expression {
        [literal @ TokenTree::Literal(_)] => Some(PinValue::Number(number(Some(literal))?)),
        [reference, TokenTree::Group(list)]
            if punct(Some(reference), '&') && list.delimiter() == Delimiter::Bracket =>
        {
            let list = trees(list.stream());
            let mut record: Vec<(String, f64)> = Vec::new();
            for entry in parts(&list) {
                let [TokenTree::Group(pair)] = entry else {
                    return None;
                };
                let pair = trees(pair.stream());
                let mut fields = parts(&pair);
                let (Some([TokenTree::Literal(key)]), Some([count])) =
                    (fields.next(), fields.next())
                else {
                    return None;
                };
                let key = key.to_string();
                let key = key.strip_prefix('"')?.strip_suffix('"')?.to_owned();
                record.push((key, number(Some(count))?));
            }
            Some(PinValue::Record(record))
        }
        [.., TokenTree::Group(fields)] if fields.delimiter() == Delimiter::Brace => {
            let fields = trees(fields.stream());
            let mut record = Vec::new();
            for field in parts(&fields) {
                let [TokenTree::Ident(key), colon, count] = field else {
                    return None;
                };
                if !punct(Some(colon), ':') {
                    return None;
                }
                record.push((key.to_string(), number(Some(count))?));
            }
            Some(PinValue::Record(record))
        }
        _ => None,
    }
}
