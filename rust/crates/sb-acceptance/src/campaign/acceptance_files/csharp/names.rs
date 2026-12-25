//! The names the compiler would look up, and what a row's own numbers mean for its check.

use std::collections::HashSet;

use sb_js::{JsError, JsString, cmp16, json};

use crate::campaign::scope_types::{AcceptanceCheckBody, RequirementKind, RequirementRow};

use super::super::harness::sha256;
use super::lexer::{
    Token, check_parts, cs_tokens, is_prototype_key, scan_csharp, units, without_directives,
};

/// C#'s reserved words: nothing can be declared under one, so a bare one means what C# says.
const CS_KEYWORDS: &str = "abstract as base bool break byte case catch char checked class const \
continue decimal default delegate do double else enum event explicit extern false finally fixed \
float for foreach goto if implicit in int interface internal is lock long namespace new null \
object operator out override params private protected public readonly ref return sbyte sealed \
short sizeof stackalloc static string struct switch this throw true try typeof uint ulong \
unchecked unsafe ushort using virtual void volatile while";
/// Reserved words that name a type: one before a name declares it.
const CS_TYPE_KEYWORDS: &str =
    "bool byte sbyte char decimal double float int uint long ulong short ushort object string void";
/// Contextual words that are syntax where they stand.
const CS_CONTEXTUAL: &str = "add and ascending async await by descending equals from get global \
group init into join let nameof not notnull on or orderby partial record remove select set \
unmanaged when where with yield";
/// Contextual names C# binds to a type in scope before its own meaning.
const CS_TYPE_LIKE_CONTEXTUAL: &str = "var dynamic nint nuint";

/// What a check may call bare besides its own functions and the harness's: object's methods and
/// Enumerable's statics.
pub(in super::super) const INHERITED_CALLS: [&str; 7] = [
    "ToString",
    "Equals",
    "GetHashCode",
    "ReferenceEquals",
    "Range",
    "Repeat",
    "Empty",
];

fn listed(list: &str, word: &str) -> bool {
    list.split(' ').any(|w| w == word)
}

fn is_keyword(t: Option<&Token>) -> bool {
    t.is_some_and(|t| t.id && !t.verbatim && listed(CS_KEYWORDS, &t.text))
}

fn is_contextual(t: &Token) -> bool {
    t.id && !t.verbatim && listed(CS_CONTEXTUAL, &t.text)
}

/// `tokens[i]`, `undefined` outside.
fn token(tokens: &[Token], i: isize) -> Option<&Token> {
    usize::try_from(i).ok().and_then(|i| tokens.get(i))
}

fn text_at(tokens: &[Token], i: isize) -> &str {
    token(tokens, i).map_or("", |t| &t.text)
}

/// Whether the token before a name is a type, so the name is being declared.
fn type_before(tokens: &[Token], i: isize) -> bool {
    let Some(prev) = token(tokens, i - 1) else {
        return false;
    };
    let word = prev.text.as_str();
    if prev.id {
        return prev.verbatim
            || listed(CS_TYPE_KEYWORDS, word)
            || listed(CS_TYPE_LIKE_CONTEXTUAL, word)
            || (!listed(CS_KEYWORDS, word) && !listed(CS_CONTEXTUAL, word));
    }
    if word == ">" || word == "]" {
        return true;
    }
    // `int? name`, not the `?` of a conditional.
    word == "?"
        && !prev.spaced
        && (token(tokens, i - 2).is_some_and(|t| t.id)
            || matches!(text_at(tokens, i - 2), ">" | "]"))
}

/// The index of the bracket token closing the one at `open` (forward), or -1.
fn closing_token(tokens: &[Token], open: isize) -> isize {
    let mut stack = Vec::new();
    for i in open.. {
        let Some(t) = token(tokens, i) else { break };
        match t.text.as_str() {
            "(" => stack.push(")"),
            "[" => stack.push("]"),
            "{" => stack.push("}"),
            // The original's table of pairs answers for these too, with a value no closer equals.
            name if is_prototype_key(name) => return -1,
            close @ (")" | "]" | "}") => {
                if stack.pop() != Some(close) {
                    return -1;
                }
                if stack.is_empty() {
                    return i;
                }
            }
            _ => {}
        }
    }
    -1
}

/// The index of the `(` that opens the group a `)` closes (backward), or -1.
fn opening_token(tokens: &[Token], close: isize) -> isize {
    let mut depth = 0_isize;
    for i in (0..=close).rev() {
        match text_at(tokens, i) {
            ")" => depth += 1,
            "(" => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    -1
}

/// Where a `<` that opens type arguments closes, or -1 for a less-than.
fn type_arguments_close(tokens: &[Token], open: isize) -> isize {
    let mut depth = 0_isize;
    for i in open.. {
        let Some(t) = token(tokens, i) else { break };
        match t.text.as_str() {
            "<" => depth += 1,
            ">" => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            "." | "::" | "," | "?" | "[" | "]" => {}
            _ if t.id => {}
            _ => return -1,
        }
    }
    -1
}

/// The identifiers among `tokens[range]`, those followed by one of `followers` when given.
fn add_names(
    declared: &mut HashSet<String>,
    tokens: &[Token],
    range: std::ops::Range<isize>,
    followers: Option<&[&str]>,
) {
    for k in range {
        if let Some(name) = token(tokens, k)
            && name.id
            && followers.is_none_or(|f| f.contains(&text_at(tokens, k + 1)))
        {
            declared.insert(name.text.clone());
        }
    }
}

/// Locals, parameters, members and types the code itself declares: found before any namespace,
/// so never a worker's.
fn declared_names(tokens: &[Token]) -> HashSet<String> {
    let mut declared = HashSet::new();
    let mut switch_braces = HashSet::new();
    let mut open: Vec<isize> = Vec::new();
    for (i, t) in (0_isize..).zip(tokens) {
        let next = token(tokens, i + 1);
        let next_text = text_at(tokens, i + 1);
        if t.text == "{" {
            if text_at(tokens, i - 1) == "switch" {
                switch_braces.insert(i);
            }
            open.push(i);
        } else if t.text == "}" {
            open.pop();
        }
        let in_switch = open.last().is_some_and(|b| switch_braces.contains(b));
        if !t.id || is_keyword(Some(t)) {
            if t.text == "=>" && text_at(tokens, i - 1) == ")" && !in_switch {
                // `(a, b) =>` and `(int a, Game.X b) =>`: the last name of each parameter.
                let from = opening_token(tokens, i - 1);
                for k in from + 1..i - 1 {
                    let after = text_at(tokens, k + 1);
                    if let Some(name) = token(tokens, k)
                        && name.id
                        && matches!(after, "," | ")")
                    {
                        declared.insert(name.text.clone());
                    }
                }
            }
            continue;
        }
        let prev = token(tokens, i - 1);
        let prev_text = text_at(tokens, i - 1);
        let after_declarator = prev.is_some_and(|p| {
            !p.verbatim
                && matches!(
                    p.text.as_str(),
                    "class"
                        | "struct"
                        | "interface"
                        | "enum"
                        | "record"
                        | "delegate"
                        | "from"
                        | "join"
                        | "let"
                        | "into"
                )
        });
        let lambda_parameter = next_text == "=>"
            && !in_switch
            && (prev.is_none()
                || matches!(
                    prev_text,
                    "(" | ","
                        | "="
                        | "return"
                        | "?"
                        | ":"
                        | "??"
                        | "&&"
                        | "||"
                        | "static"
                        | "async"
                ));
        // `T name =`, `T name;`, `(T name)`, `foreach (T name in`, `is T name &&`, `T Method(`.
        let declaration_ends = next.is_some()
            && matches!(
                next_text,
                "=" | ";"
                    | ","
                    | ")"
                    | "in"
                    | ":"
                    | "&&"
                    | "||"
                    | "when"
                    | "{"
                    | "("
                    | "=>"
                    | "<"
                    | "?"
            );
        if after_declarator
            || (prev_text == "where" && next_text == ":")
            || lambda_parameter
            || (declaration_ends && type_before(tokens, i))
        {
            declared.insert(t.text.clone());
        }
        if next_text == "<" && declared.contains(&t.text) {
            // A generic method's or type's own type parameters.
            let close = type_arguments_close(tokens, i + 1);
            add_names(&mut declared, tokens, i + 2..close, None);
        }
        if t.text == "var" && next_text == "(" {
            // `var (a, b) = …`
            let close = closing_token(tokens, i + 1);
            add_names(&mut declared, tokens, i + 2..close, Some(&[",", ")"]));
        }
        if prev_text == "enum" && next_text == "{" {
            let close = closing_token(tokens, i + 1);
            add_names(&mut declared, tokens, i + 2..close, Some(&[",", "}", "="]));
        }
    }
    declared
}

#[derive(Clone, Copy, Debug, Default)]
pub struct UnrootedNamesOptions<'a> {
    /// Names in scope from elsewhere: the harness's members, for code inside a fixture that
    /// derives from it.
    pub allowed: &'a [&'a str],
    /// `var` and its kin as types; a worker's type so named is reported by
    /// `scan_foreign_acceptance_namespace`.
    pub var_allowed: bool,
    /// Names a bare call (`Name(…)`) may use and nothing else may.
    pub calls: &'a [&'a str],
}

/// Every name C# would look up by searching namespaces: a bare type or namespace that is not
/// spelled from the root (`global::`), not a keyword, and not something the code or the harness
/// declares.
pub fn unrooted_names(
    source: &JsString,
    opts: &UnrootedNamesOptions<'_>,
) -> Result<Vec<String>, JsError> {
    unrooted_in(source.units(), opts)
}

pub(in super::super) fn unrooted_in(
    source: &[u16],
    opts: &UnrootedNamesOptions<'_>,
) -> Result<Vec<String>, JsError> {
    let tokens = cs_tokens(&without_directives(&scan_csharp(source, true)?.code)?)?;
    let mut declared = declared_names(&tokens);
    // A discard (`out _`) names nothing.
    declared.insert("_".to_owned());
    declared.extend(opts.allowed.iter().map(|&n| n.to_owned()));
    let mut found = HashSet::new();
    for (i, t) in (0_isize..).zip(&tokens) {
        if !t.id || is_keyword(Some(t)) {
            continue;
        }
        let prev = token(&tokens, i - 1);
        let prev_text = text_at(&tokens, i - 1);
        let next = token(&tokens, i + 1);
        let next_text = text_at(&tokens, i + 1);
        if prev.is_some() && matches!(prev_text, "." | "?." | "::" | "->") {
            continue;
        }
        if prev.is_some_and(|p| p.text == "namespace" && !p.verbatim) {
            continue;
        }
        if t.text == "global" && next_text == "::" {
            continue;
        }
        if is_contextual(t) && next_text != "." && next_text != "::" {
            continue;
        }
        if !t.verbatim
            && listed(CS_TYPE_LIKE_CONTEXTUAL, &t.text)
            && opts.var_allowed
            && (next.is_some_and(|n| n.id) || next_text == "(")
        {
            continue;
        }
        // Assigned (`x = …`, an initializer's `Member = …`) or labelled (`name: …`): a value or a
        // member, never a type.
        if next_text == "=" {
            continue;
        }
        if next_text == ":" && prev.is_some() && matches!(prev_text, "(" | "," | "{") {
            continue;
        }
        if declared.contains(&t.text) {
            continue;
        }
        // A call, not a type in call shape: `new Point(…)`, a positional pattern `is Point(…)`.
        let call = next_text == "("
            || (next_text == "<"
                && text_at(&tokens, type_arguments_close(&tokens, i + 1) + 1) == "(");
        if call
            && opts.calls.contains(&t.text.as_str())
            && !matches!(
                prev_text,
                "new" | "stackalloc" | "is" | "case" | "not" | "and" | "or"
            )
        {
            continue;
        }
        found.insert(t.text.clone());
    }
    let mut found: Vec<String> = found.into_iter().collect();
    found.sort_by(|a, b| cmp16(a, b));
    Ok(found)
}

/// Rows whose GDD numbers the system asserts itself: a constant or a range with bounds code
/// parsed. Their check is an observation, never an assertion.
pub fn system_asserts_row(row: &RequirementRow) -> bool {
    matches!(row.kind, RequirementKind::Constant | RequirementKind::Range) && row.bounds.is_some()
}

/// sha256 of the writer's parts, before the system wraps them (`AcceptanceCheckRef.bodySha`).
pub fn check_body_sha(check: &AcceptanceCheckBody) -> String {
    let mut parts = json::Object::new();
    for (key, value) in check_parts(check) {
        if let Some(value) = value {
            parts.insert(key, json::Value::String(value.clone()));
        }
    }
    let text = json::stringify(&json::Value::Object(parts)).expect("a flat object of strings");
    sha256(&units(&text))
}
