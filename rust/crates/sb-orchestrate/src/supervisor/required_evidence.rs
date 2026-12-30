//! `supervisor/required-evidence.ts`: evidence a task demanded by name, checked against what
//! actually ran.
//!
//! A tool the task names with "run" is a mechanical requirement: a successful call of it must
//! be in the node's own trace, or the node is not done, whatever the report says.

use std::cell::RefCell;
use std::collections::HashSet;
use std::thread::LocalKey;

use sb_js::json::{self, Value};
use sb_js::jsre::{self, Match, RegExp};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString, template_string, trim_units};
use sb_values::campaign::negation_scope::{Governed, negation_before};
use sb_values::campaign::producer_evidence::MAX_SESSIONS_PER_RUN;

use crate::supervisor::text::lower;

/// A pattern of the original, compiled once.
macro_rules! re {
    ($name:ident, $source:expr, $flags:expr) => {
        thread_local! {
            static $name: RefCell<RegExp> = RefCell::new(jsre::fixed($source, $flags));
        }
    };
}

type Pattern = &'static LocalKey<RefCell<RegExp>>;

re!(
    CONDITIONAL_RE,
    r"\b(?:if|unless|as needed|if needed|where necessary|only\s+(?:if|when)|in case)\b",
    "i"
);
re!(
    THRESHOLD_LOOP_RE,
    r"\b(?:repeat|loop|continue|keep going|again)\b[^.\n]{0,80}?\buntil\b[^.\n]{0,80}?\b(?:below|under|fewer|less than|at most|reaches|drops|<=?|zero|none)\b",
    "i"
);
re!(CLAUSE_BREAK, r"[.\n;—–]", "");
re!(SUB_CLAUSE_BREAK, r"[.\n;,—–]", "");
re!(
    REMINDER_RE,
    r"\b(?:forget|fail|omit|neglect|skip|hesitate)\b",
    "i"
);
re!(
    DOUBLE_DENIAL_RE,
    r"(?:\b(?:not|never|cannot|no)\b|n['’]t\b)[^.\n;,]*\bwithout\b",
    "i"
);
re!(
    REPORTS_DONE_RE,
    r"(?<!\b(?:be|is|are|gets)\s(?:\w+ly\s)?)\b(?:built|created|made|generated|produced|assembled|written|saved|placed|added|spawned|imported|configured)\b(?:\s+[\w'-]+){0,2}\s*$",
    "i"
);
re!(
    CHECKS_A_DENIAL_RE,
    r"\b(?:make\s+sure|ensure|verify|check|confirm|prove)\b[^.\n;]*?(?:\b(?:not|no|never|nothing|without)\b|n['’]t\b)",
    "i"
);
re!(NEGATIVE_WORD_RE, r"\b(?:no|not|never)\b", "i");
re!(TURNING_WORD_RE, r"\b(?:before|until|then|after)\b", "i");
re!(METHOD_WORD_RE, r"^(?:using|via|through)\b", "i");
re!(
    TOOL_CALL_RE,
    r#"\b(?:run|execute|invoke|call|use|using|via|through)\b(?:\s+(?!unity_)[a-z'-]+){0,4}\s*[`'"*_]*\s*(unity_[a-z0-9_]+)"#,
    "gi"
);
re!(LINE_BREAK_RE, r"\r?\n", "");
re!(DECLARED_NAME_RE, r"^(unity_[a-z0-9_]+)", "i");
re!(
    DECLARED_ARG_RE,
    r#"([a-z_]+)\s*[:=]\s*"([^"]{1,200})""#,
    "gi"
);
re!(
    NAMED_ARG_RE,
    r#"\b(sessions|filter|categories|target|scene|mode|platform|capture|provider)\b\s*[:=]?\s*"([^"]{1,40})""#,
    "gi"
);
re!(JSON_PUNCTUATION_RE, r"^[:{}\[\],]+$", "");
re!(UNFILTERED_RE, r"\bunfiltered\b", "i");
re!(
    LOOP_GLOBAL_RE,
    r"\b(?:repeat|loop|continue|keep going|again)\b[^.\n]{0,80}?\buntil\b[^.\n]{0,80}?\b(?:below|under|fewer|less than|at most|reaches|drops|<=?|zero|none)\b",
    "gi"
);
re!(PARAGRAPH_RE, r"\n\s*\n", "");
re!(SENTENCE_RE, r"(?<=[.\n])", "");
re!(TOOL_NAME_RE, r"(unity_[a-z0-9_]+)", "gi");
re!(
    WHOLE_SUITE_RE,
    r"^(?:all|any|\*|everything|full|whole(?:\s+suite)?)$",
    "i"
);
re!(RANGE_RE, r"^(\d+)\s*-\s*(\d+)$", "");
re!(DIGITS_RE, r"^\d+$", "");

fn test(re: Pattern, text: &[u16]) -> bool {
    re.with_borrow_mut(|re| {
        re.last_index = 0;
        re.test(text)
    })
}

fn exec(re: Pattern, text: &[u16]) -> Option<Match> {
    re.with_borrow_mut(|re| {
        re.last_index = 0;
        re.exec(text)
    })
}

/// `text.matchAll(re)` of a global pattern none of whose matches is empty.
fn matches(re: Pattern, text: &[u16]) -> Vec<Match> {
    re.with_borrow_mut(|re| {
        re.last_index = 0;
        std::iter::from_fn(|| re.exec(text)).collect()
    })
}

/// `text.split(re)`.
fn split(re: Pattern, text: &[u16]) -> Vec<Vec<u16>> {
    re.with_borrow_mut(|re| {
        re.last_index = 0;
        jsre::try_split(text, re, None)
            .unwrap_or_default()
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect()
    })
}

fn units(text: &[u16], from: usize, to: usize) -> &[u16] {
    text.get(from..to.max(from).min(text.len()))
        .unwrap_or_default()
}

fn break_at(re: Pattern, unit: Option<&u16>) -> bool {
    unit.is_some_and(|u| test(re, std::slice::from_ref(u)))
}

/// Does a condition govern the instruction at `at`? A condition reaches forward, and only as
/// far as the clause it introduces: it counts when it is in the instruction's own clause or in
/// the clause immediately before it inside the same sentence.
fn instruction_is_conditional(text: &[u16], at: usize) -> bool {
    let mut from = 0;
    for i in (0..=at).rev() {
        if break_at(&SUB_CLAUSE_BREAK, text.get(i)) {
            from = i + 1;
            break;
        }
    }
    let own_end = exec(&SUB_CLAUSE_BREAK, units(text, at, text.len()));
    let to = own_end.map_or(text.len(), |m| at + m.index);
    if test(&CONDITIONAL_RE, units(text, from, to)) {
        return true;
    }
    if from == 0 {
        return false;
    }
    let separator = text.get(from - 1).copied();
    if separator == Some(u16::from(b'.')) || separator == Some(u16::from(b'\n')) {
        return false; // a sentence of its own
    }
    let mut previous_from = 0;
    for i in (0..(from - 1)).rev() {
        if break_at(&SUB_CLAUSE_BREAK, text.get(i)) {
            previous_from = i + 1;
            break;
        }
    }
    test(&CONDITIONAL_RE, units(text, previous_from, from - 1))
}

/// One "run <tool>" of the prompt.
struct ToolCall {
    tool: String,
    at: usize,
    after: usize,
    words: Vec<u16>,
}

/// Is the instruction a prohibition, or no instruction at all?
fn instruction_is_denied(text: &[u16], call: &ToolCall) -> bool {
    if test(&NEGATIVE_WORD_RE, &call.words) {
        return true;
    }
    // A denial stops at "until"/"before": "do not report done until you run X".
    let near = units(text, call.at.saturating_sub(120), call.at);
    let before = split(&TURNING_WORD_RE, near).pop().unwrap_or_default();
    let method = test(&METHOD_WORD_RE, &call.words);
    if method && test(&REPORTS_DONE_RE, &before) {
        return true;
    }
    // Two denials demand: "never deliver without using unity_x".
    if test(&REMINDER_RE, &before) || test(&DOUBLE_DENIAL_RE, &before) {
        return false;
    }
    if method && test(&CHECKS_A_DENIAL_RE, &before) {
        return false;
    }
    let governed = if method {
        Governed::Method
    } else {
        Governed::Verb
    };
    negation_before(&JsString::from_units(before), governed).negated
}

/// The offset at which the clause containing `from` ends.
fn clause_end(text: &[u16], from: usize) -> usize {
    exec(&CLAUSE_BREAK, units(text, from, text.len())).map_or(text.len(), |m| from + m.index)
}

/// The ASCII name a match of `unity_[a-z0-9_]+` holds, lower-cased.
fn tool_name(found: &[u16]) -> String {
    String::from_utf16_lossy(found).to_ascii_lowercase()
}

/// Every "run <tool>" the prompt writes, with where it sits.
fn tool_calls(prompt: &[u16]) -> Vec<ToolCall> {
    matches(&TOOL_CALL_RE, prompt)
        .iter()
        .filter_map(|m| {
            let name = m.group(prompt, 1)?;
            let whole = m.as_slice(prompt);
            Some(ToolCall {
                tool: tool_name(name),
                at: m.index,
                after: m.end,
                words: units(whole, 0, whole.len().saturating_sub(name.len())).to_vec(),
            })
        })
        .collect()
}

/// The marker a system-written prompt uses to state its evidence outright:
/// `STRADA-REQUIRED-EVIDENCE: unity_playthrough sessions="all"; unity_build_player`.
///
/// Declared requirements are added to whatever the prose demands and are not waived by a
/// threshold loop.
pub const REQUIRED_EVIDENCE_PREFIX: &str = "STRADA-REQUIRED-EVIDENCE:";

/// One named argument of a tool.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedArgument {
    pub key: String,
    pub value: JsString,
}

/// One instruction's arguments, kept together: a call that used the target of one instruction
/// and the scene of another satisfies neither.
#[derive(Clone, Debug, PartialEq)]
pub struct RequiredArgumentGroup {
    pub tool: String,
    pub args: Vec<NamedArgument>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeclaredEvidence {
    pub tools: Vec<String>,
    /// One entry per declaration, with its arguments kept together.
    pub groups: Vec<RequiredArgumentGroup>,
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|have| have == item) {
        list.push(item.to_owned());
    }
}

/// What the prompt's own STRADA-REQUIRED-EVIDENCE lines declare.
pub fn declared_evidence(prompt: &JsString) -> DeclaredEvidence {
    let mut declared = DeclaredEvidence::default();
    let marker: Vec<u16> = REQUIRED_EVIDENCE_PREFIX.encode_utf16().collect();
    let marker_text = JsString::from_units(marker.clone());
    for line in split(&LINE_BREAK_RE, prompt.units()) {
        let line = JsString::from_units(line);
        let Some(at) = line.index_of(&marker_text, 0) else {
            continue;
        };
        // Split outside quotes: a value may hold a semicolon.
        let mut declarations: Vec<Vec<u16>> = Vec::new();
        let mut current: Vec<u16> = Vec::new();
        let mut in_quote = false;
        for &unit in units(line.units(), at + marker.len(), line.len()) {
            if unit == u16::from(b'"') {
                in_quote = !in_quote;
            } else if unit == u16::from(b';') && !in_quote {
                declarations.push(std::mem::take(&mut current));
                continue;
            }
            current.push(unit);
        }
        declarations.push(current);
        for entry in declarations {
            let text = trim_units(&entry);
            if text.is_empty() {
                continue;
            }
            let Some(name) = exec(&DECLARED_NAME_RE, text) else {
                continue;
            };
            let Some(found) = name.group(text, 1) else {
                continue;
            };
            let tool = tool_name(found);
            push_unique(&mut declared.tools, &tool);
            let rest = units(text, name.end, text.len());
            let args: Vec<NamedArgument> = matches(&DECLARED_ARG_RE, rest)
                .iter()
                .filter_map(|a| {
                    let key = tool_name(a.group(rest, 1)?);
                    let value = trim_units(a.group(rest, 2)?);
                    (!value.is_empty()).then(|| NamedArgument {
                        key,
                        value: JsString::from_units(value.to_vec()),
                    })
                })
                .collect();
            // One declaration, one call: the same rule the prose path follows.
            if !args.is_empty() {
                declared.groups.push(RequiredArgumentGroup { tool, args });
            }
        }
    }
    declared
}

/// Tools the task's text tells the worker to run.
pub fn required_tools_in_prompt(prompt: &JsString) -> Vec<String> {
    let mut out = declared_evidence(prompt).tools;
    for call in tool_calls(prompt.units()) {
        // A tool named in a conditional instruction is required only when that condition
        // holds; an unconditional mention elsewhere still demands it.
        if instruction_is_conditional(prompt.units(), call.at)
            || instruction_is_denied(prompt.units(), &call)
        {
            continue;
        }
        push_unique(&mut out, &call.tool);
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct EvidenceShortfall {
    pub tool: String,
    pub attempts: f64,
    /// Set when the tool ran but not the way the task named it.
    pub argument: Option<NamedArgument>,
    /// The whole instruction, when it named more than one argument.
    pub combination: Option<Vec<NamedArgument>>,
}

fn argument_seen(seen: &mut HashSet<(String, Vec<u16>)>, key: &str, value: &[u16]) -> bool {
    !seen.insert((key.to_owned(), lower(value)))
}

/// The argument demands the prompt makes, one entry per instruction.
pub fn required_argument_groups(prompt: &JsString) -> Vec<RequiredArgumentGroup> {
    let mut groups = declared_evidence(prompt).groups;
    // The tool, then only what follows it up to the next tool name.
    let calls = tool_calls(prompt.units());
    let text = prompt.units();
    for (c, m) in calls.iter().enumerate() {
        // A conditional instruction demands nothing, and its arguments demand nothing either.
        if instruction_is_conditional(text, m.at) || instruction_is_denied(text, m) {
            continue;
        }
        let from = m.after;
        let to = calls
            .get(c + 1)
            .map_or(text.len(), |next| next.at)
            .min(from + 160)
            .min(clause_end(text, from));
        let window = units(text, from, to);
        let mut args: Vec<NamedArgument> = Vec::new();
        let mut seen = HashSet::new();
        // Known argument names only: an arbitrary word before a quote turned
        // `report "all good"` into a requirement.
        for a in matches(&NAMED_ARG_RE, window) {
            let (Some(key), Some(value)) = (a.group(window, 1), a.group(window, 2)) else {
                continue;
            };
            let key = String::from_utf16_lossy(&lower(key));
            let value = trim_units(value);
            if value.is_empty() || test(&JSON_PUNCTUATION_RE, value) {
                continue; // JSON punctuation, not a value
            }
            let before = JsString::from_units(units(window, 0, a.index).to_vec());
            if negation_before(&before, Governed::Bound).negated {
                continue; // "…but never with target \"iOS\""
            }
            if argument_seen(&mut seen, &key, value) {
                continue;
            }
            args.push(NamedArgument {
                key,
                value: JsString::from_units(value.to_vec()),
            });
        }
        // A bare flag the campaign's own directives use. The window looks backwards too,
        // because the flag usually precedes the tool.
        let flag_window = units(text, m.at.saturating_sub(120), to);
        let flag: Vec<u16> = "true".encode_utf16().collect();
        if test(&UNFILTERED_RE, flag_window) && !seen.contains(&("unfiltered".to_owned(), flag)) {
            args.push(NamedArgument {
                key: "unfiltered".to_owned(),
                value: "true".into(),
            });
        }
        if !args.is_empty() {
            groups.push(RequiredArgumentGroup {
                tool: m.tool.clone(),
                args,
            });
        }
    }
    groups
}

/// The tools named inside a threshold loop's own sentences. A loop whose threshold already
/// holds correctly does not run its body; it has nothing to say about a tool the prompt
/// demands elsewhere.
pub fn threshold_loop_tools(prompt: &JsString) -> Vec<String> {
    let mut tools = Vec::new();
    if !test(&THRESHOLD_LOOP_RE, prompt.units()) {
        return tools;
    }
    let names_in = |text: &[u16]| -> Vec<String> {
        matches(&TOOL_NAME_RE, text)
            .iter()
            .filter_map(|m| m.group(text, 1).map(tool_name))
            .collect()
    };
    for paragraph in split(&PARAGRAPH_RE, prompt.units()) {
        if !test(&THRESHOLD_LOOP_RE, &paragraph) {
            continue;
        }
        // Sentences, in order, so the loop's body can be bounded by the ones that describe it.
        let sentences: Vec<Vec<u16>> = split(&SENTENCE_RE, &paragraph)
            .into_iter()
            .filter(|x| !trim_units(x).is_empty())
            .collect();
        let Some(last) = sentences
            .iter()
            .rposition(|sentence| test(&LOOP_GLOBAL_RE, sentence))
        else {
            continue;
        };
        // The threshold's own sentence is the body; when it names no tool, the body is the
        // nearest sentence before it that does, and no further.
        for sentence in sentences.iter().take(last + 1).rev() {
            let found = names_in(sentence);
            if found.is_empty() {
                continue;
            }
            for tool in found {
                push_unique(&mut tools, &tool);
            }
            break;
        }
    }
    tools
}

/// One row of a node's tool trace, as far as the evidence check reads it.
#[derive(Clone, Copy, Debug)]
pub struct TraceCall<'a> {
    pub tool_name: &'a str,
    pub success: bool,
    pub args: Option<&'a JsString>,
}

/// Required tools without a successful call in the trace, with how many times each was tried.
pub fn missing_required_evidence(
    prompt: &JsString,
    trace: &[TraceCall<'_>],
) -> Vec<EvidenceShortfall> {
    let required = required_tools_in_prompt(prompt);
    let mut shortfalls = Vec::new();
    // A threshold loop's tools are demanded as a set, not one by one. The exemption covers
    // the tools the loop names, not every tool in the prompt.
    let mut loop_tools = threshold_loop_tools(prompt);
    // A declared requirement was not inferred from prose, so no prose loop waives it.
    let declared = declared_evidence(prompt).tools;
    loop_tools.retain(|tool| !declared.contains(tool));
    let ran_something = loop_tools
        .iter()
        .any(|tool| trace.iter().any(|t| t.tool_name == tool && t.success));
    for tool in required {
        let calls: Vec<&TraceCall<'_>> = trace.iter().filter(|t| t.tool_name == tool).collect();
        let attempts = calls.len() as f64;
        if !calls.iter().any(|t| t.success) {
            if loop_tools.contains(&tool) && ran_something {
                continue;
            }
            shortfalls.push(EvidenceShortfall {
                tool,
                attempts,
                argument: None,
                combination: None,
            });
            continue;
        }
        // The tool ran: the way the task named it? One call must satisfy every argument the
        // task named for this tool.
        let groups: Vec<RequiredArgumentGroup> = required_argument_groups(prompt)
            .into_iter()
            .filter(|g| g.tool == tool)
            .collect();
        let Some(first_group) = groups.first() else {
            continue;
        };
        let with_args: Vec<&JsString> = calls
            .iter()
            .filter(|t| t.success)
            .filter_map(|t| t.args)
            .collect();
        if with_args.is_empty() {
            // A call with no recorded arguments cannot show the task's own argument.
            shortfalls.push(EvidenceShortfall {
                tool,
                attempts,
                argument: first_group.args.first().cloned(),
                combination: None,
            });
            continue;
        }
        let used = |args: &JsString, a: &NamedArgument| arg_satisfies(args, &a.key, &a.value);
        // One instruction, one call.
        let Some(unmet) = groups
            .iter()
            .find(|g| !with_args.iter().any(|t| g.args.iter().all(|a| used(t, a))))
        else {
            continue;
        };
        let first_unmet = unmet
            .args
            .iter()
            .find(|a| !with_args.iter().any(|t| used(t, a)))
            .or_else(|| unmet.args.first());
        shortfalls.push(EvidenceShortfall {
            tool,
            attempts,
            argument: first_unmet.cloned(),
            combination: (unmet.args.len() > 1).then(|| unmet.args.clone()),
        });
    }
    shortfalls
}

/// Every filter key the producers accept.
const FILTER_KEYS: [&str; 7] = [
    "filter",
    "categories",
    "testfilter",
    "testnames",
    "categorynames",
    "assemblynames",
    "groupnames",
];

fn type_error(message: &str) -> JsError {
    JsError {
        kind: ErrorKind::TypeError,
        message: message.to_owned(),
    }
}

/// `Object.entries(value)` of parsed JSON; `Err` is the TypeError of `null`.
fn entries(value: &Value) -> Result<Vec<(JsString, Value)>, JsError> {
    Ok(match value {
        Value::Object(object) => object.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (JsString::from(i.to_string().as_str()), v.clone()))
            .collect(),
        Value::String(text) => text
            .units()
            .iter()
            .enumerate()
            .map(|(i, &u)| {
                let one = JsString::from_units(vec![u]);
                (JsString::from(i.to_string().as_str()), Value::String(one))
            })
            .collect(),
        Value::Null | Value::Undefined => {
            return Err(type_error("Cannot convert undefined or null to object"));
        }
        Value::Bool(_) | Value::Number(_) => Vec::new(),
    })
}

fn lower_key(key: &JsString) -> String {
    String::from_utf16_lossy(&lower(key.units()))
}

fn narrows(value: &Value, depth: &mut DepthGuard) -> Result<bool, JsError> {
    for (k, v) in entries(value)? {
        if !FILTER_KEYS.contains(&lower_key(&k).as_str()) {
            continue;
        }
        match &v {
            Value::Undefined | Value::Null => continue,
            // A filter whose value is the whole suite narrows nothing.
            Value::String(s) => {
                let s = trim_units(s.units());
                if s.is_empty() || test(&WHOLE_SUITE_RE, s) {
                    continue;
                }
            }
            Value::Array(items) if items.is_empty() => continue,
            Value::Object(object)
                if object.iter().next().is_none()
                    || !depth.enter(|depth| narrows(&v, depth))?? =>
            {
                continue;
            }
            _ => {}
        }
        return Ok(true);
    }
    Ok(false)
}

/// The arguments the producer ran with narrow a test run, whatever a flag beside them
/// declares. An error is what the original throws: `null`, or an object nested too deep.
pub fn carries_test_filter(parsed: &Value) -> Result<bool, JsError> {
    narrows(parsed, &mut DepthGuard::new(MAX_FILTER_DEPTH))
}

/// Deeper than any arguments a tool is called with.
const MAX_FILTER_DEPTH: usize = 3000;

/// The largest span a session range may cover before it is refused as unparsable.
const MAX_SESSION_SPAN: f64 = 10_000.0;

/// A positive session index the loop below can actually step past.
fn is_session_index(n: f64) -> bool {
    n.fract() == 0.0 && n <= 9_007_199_254_740_991.0 && n > 0.0
}

/// The sessions a spec names, in the order the producer would play them, repeats kept.
fn parse_session_list(spec: &[u16]) -> Option<Vec<f64>> {
    let mut out = Vec::new();
    for raw in spec.split(|&u| u == u16::from(b',')) {
        let token = trim_units(raw);
        let number = |text: &[u16]| sb_js::number::to_number(&String::from_utf16_lossy(text));
        if let Some(range) = exec(&RANGE_RE, token) {
            let a = number(range.group(token, 1)?);
            let b = number(range.group(token, 2)?);
            if !is_session_index(a) || !is_session_index(b) || b < a || b - a > MAX_SESSION_SPAN {
                return None;
            }
            let mut i = a;
            while i <= b {
                out.push(i);
                i += 1.0;
            }
            continue;
        }
        if !test(&DIGITS_RE, token) {
            return None;
        }
        let n = number(token);
        if !is_session_index(n) {
            return None;
        }
        out.push(n);
    }
    (!out.is_empty()).then_some(out)
}

/// Does the `sessions` a call actually ran cover the `sessions` the task declared?
/// Coverage, not spelling: "all" is what the producer plays for "all", sessions
/// 1..min(catalogue, cap).
pub fn sessions_satisfy(declared: &JsString, actual: &JsString) -> bool {
    let want = lower(trim_units(declared.units()));
    let got = lower(trim_units(actual.units()));
    let all: Vec<u16> = "all".encode_utf16().collect();
    let cap = MAX_SESSIONS_PER_RUN as usize;
    // What the producer actually plays of an explicit spec: the first cap sessions in the
    // order named, capped before de-duplication.
    if want == all {
        if got == all {
            return true;
        }
        let Some(named) = parse_session_list(&got) else {
            return false;
        };
        return named.len() >= cap
            && named
                .iter()
                .take(cap)
                .enumerate()
                .all(|(i, &value)| value == (i + 1) as f64);
    }
    let Some(wanted) = parse_session_list(&want) else {
        return false;
    };
    if got == all {
        return wanted.iter().all(|&i| i <= MAX_SESSIONS_PER_RUN);
    }
    let Some(named) = parse_session_list(&got) else {
        return false;
    };
    let ran = named.get(..cap).unwrap_or(&named);
    wanted.iter().all(|i| ran.contains(i))
}

fn satisfies(args: &JsString, key: &str, value: &JsString) -> Result<bool, JsError> {
    let parsed = json::parse_js(args).map_err(|_| type_error("not JSON"))?;
    let wants_whole_suite = sb_js::to_lower_case(key) == "unfiltered";
    // The filter decides before the flag does.
    if wants_whole_suite && carries_test_filter(&parsed)? {
        return Ok(false);
    }
    for (k, v) in entries(&parsed)? {
        if lower_key(&k) != sb_js::to_lower_case(key) {
            continue;
        }
        let shown = match &v {
            Value::String(s) => s.clone(),
            other => JsString::from(
                template_string(other, &mut DepthGuard::new(MAX_FILTER_DEPTH))?.as_str(),
            ),
        };
        let got = lower(shown.units());
        let want = lower(value.units());
        // "unfiltered" is satisfied by the flag being true or by the run carrying no filter.
        if wants_whole_suite {
            return Ok(got == "true".encode_utf16().collect::<Vec<u16>>() || got == want);
        }
        // `sessions` is compared as coverage; every other argument stays literal.
        if sb_js::to_lower_case(key) == "sessions" {
            return Ok(sessions_satisfy(
                &JsString::from_units(want),
                &JsString::from_units(got),
            ));
        }
        return Ok(got == want);
    }
    // The key is absent. For a flag the sibling keys decide; `in` of a primitive throws.
    if wants_whole_suite {
        return Ok(match &parsed {
            Value::Object(object) => {
                object.get("filter").is_none() && object.get("categories").is_none()
            }
            // `"filter" in []`: an array inherits a method of that name.
            _ => false,
        });
    }
    Ok(false)
}

/// Does this recorded argument object carry `key` with `value` (case-insensitive)?
pub fn arg_satisfies(args: &JsString, key: &str, value: &JsString) -> bool {
    satisfies(args, key, value).unwrap_or(false)
}

/// The sentence a rejected node carries, naming each missing proof.
pub fn describe_evidence_shortfall(shortfalls: &[EvidenceShortfall]) -> JsString {
    let mut out = JsString::from("REQUIRED EVIDENCE MISSING: ");
    for (i, s) in shortfalls.iter().enumerate() {
        if i > 0 {
            out.push_str("; ");
        }
        out.push_str("the task says run ");
        out.push_str(&s.tool);
        if let Some(combination) = &s.combination {
            out.push_str(" with ");
            for (j, a) in combination.iter().enumerate() {
                if j > 0 {
                    out.push_str(" and ");
                }
                out.push_str(&a.key);
                out.push_str(" \"");
                out.push(&a.value);
                out.push_str("\"");
            }
            out.push_str(" in ONE call; it ran, but no successful call used them together");
        } else if let Some(a) = &s.argument {
            out.push_str(" with ");
            out.push_str(&a.key);
            out.push_str(" \"");
            out.push(&a.value);
            out.push_str("\"; it ran, but no successful call used that argument");
        } else if s.attempts == 0.0 {
            out.push_str("; it never ran in this node");
        } else {
            out.push_str("; ");
            out.push_str(&sb_js::number::number_to_string(s.attempts));
            out.push_str(" run(s), none ok");
        }
    }
    out.push_str(" — the result is not done whatever the report says.");
    out
}
