//! Whether a writer's check may run: it refuses what cannot fail or what does not test the game.

use std::collections::HashMap;

use sb_js::{JsError, JsString, trim_units};

use crate::campaign::scope_types::{AcceptanceCheckBody, RequirementKind, RequirementRow};

use super::csharp::lexer::{
    SplitOn, ascii, balanced, blank_groups, check_parts, is_prototype_key, matching_close,
    scan_csharp, split_cs_lines, split_top_level,
};
use super::csharp::{INHERITED_CALLS, UnrootedNamesOptions, system_asserts_row, unrooted_in};
use super::harness::HARNESS_FAULT_TAG;
use super::render::ACCEPTANCE_HARNESS_MEMBERS;
use super::{AcceptanceFilesError, MAX_ACCEPTANCE_BODY_LINES};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptanceLintResult {
    pub ok: bool,
    /// One sentence each, for the writer's regeneration prompt.
    pub problems: Vec<String>,
}

/// Constructs no acceptance body may contain, wherever it sits.
fn forbidden() -> [(crate::re::Pattern, &'static str); 16] {
    [
        (
            re!(r"\bAssert\s*\.\s*(?:Pass|Ignore|Inconclusive|Warn)\b", ""),
            "Assert.Pass, Assert.Ignore, Assert.Inconclusive and Assert.Warn end a test without judging the game",
        ),
        // What Assert.Pass/Ignore/Inconclusive throw.
        (
            re!(r"\b(?:Success|Ignore|Inconclusive)Exception\b", ""),
            "SuccessException, IgnoreException and InconclusiveException end a test without judging the game",
        ),
        (
            re!(r"\bAssume\s*\.", ""),
            "Assume turns a failure into an inconclusive result",
        ),
        (
            re!(r"\bWarn\s*\.\s*(?:If|Unless)\b", ""),
            "Warn.If/Warn.Unless never fail",
        ),
        (
            re!(
                r"\[[^[\]]*\b(?:Ignore|Explicit|Category)(?:Attribute)?\b[^[\]]*\]|\b(?:Ignore|Explicit|Category)Attribute\b",
                ""
            ),
            "[Ignore], [Explicit] and [Category] change which tests run; the system sets the attributes",
        ),
        (
            re!(r"\bcatch\b", ""),
            "catch can swallow the failure the test exists to report",
        ),
        (
            re!(r"^[ \t]*#", "m"),
            "preprocessor directives (#if …) compile a different test than the one reviewed",
        ),
        (
            re!(r"\bSystem\s*\.\s*IO\b", ""),
            "System.IO: a check reads the game, not files",
        ),
        (
            re!(
                r"\bSystem\s*\.\s*Diagnostics\s*\.\s*Process\b|\bProcess\s*\.\s*(?:Start|GetCurrentProcess|GetProcesses\w*)\b|\bnew\s+Process\s*\(|\bProcessStartInfo\b",
                ""
            ),
            "Process: a check does not start or stop processes",
        ),
        (
            re!(
                r"\bApplication\s*\.\s*Quit\b|\bEnvironment\s*\.\s*(?:Exit|FailFast)\b",
                ""
            ),
            "quitting ends the whole run",
        ),
        (
            re!(r"\bUnityEditor\b", ""),
            "UnityEditor: a check reads the running game; the editor's API can stop play mode or edit assets",
        ),
        (
            re!(r"\bignoreFailingMessages\b", ""),
            "LogAssert.ignoreFailingMessages hides the errors the game logs",
        ),
        (
            re!(r"\byield\s+break\b", ""),
            "yield break ends the test before it judges anything",
        ),
        (
            re!(r"\.\s*Act\s*\(", ""),
            ".Act( drives the game through its play-through driver, not as a player",
        ),
        (
            re!(r"\bIPlaythroughDriver\b", ""),
            "IPlaythroughDriver: read the game through the harness's read-only Driver",
        ),
        (
            re!(
                r"\b(?:GetMethods?|GetPropert(?:y|ies)|GetFields?|GetMembers?)\s*\([\s\S]*\.\s*(?:Invoke|SetValue|GetValue)\s*\(",
                ""
            ),
            "reflection invocation reaches past the public surface the check was written against",
        ),
    ]
}

/// How many leading arguments of an assertion are its subject.
fn subject_args(method: &str) -> Option<usize> {
    match method {
        "That"
        | "IsTrue"
        | "True"
        | "IsFalse"
        | "False"
        | "IsNull"
        | "Null"
        | "IsNotNull"
        | "NotNull"
        | "IsEmpty"
        | "IsNotEmpty"
        | "IsNaN"
        | "Zero"
        | "NotZero"
        | "Positive"
        | "Negative"
        | "IsInstanceOf"
        | "IsNotInstanceOf"
        | "IsAssignableFrom"
        | "IsNotAssignableFrom" => Some(1),
        "AreEqual" | "AreNotEqual" | "AreSame" | "AreNotSame" | "Greater" | "GreaterOrEqual"
        | "Less" | "LessOrEqual" | "Contains" => Some(2),
        // The original's table answers for these with a member of `Object.prototype`, which
        // slices to nothing.
        name if is_prototype_key(name) => Some(0),
        _ => None,
    }
}

/// The assertions with no subject to judge.
const NO_SUBJECT: [&str; 9] = [
    "Fail",
    "Throws",
    "ThrowsAsync",
    "Catch",
    "CatchAsync",
    "DoesNotThrow",
    "DoesNotThrowAsync",
    "Multiple",
    "MultipleAsync",
];

/// A check spells types from the root, so `global::System.Int32.MaxValue` is a literal as
/// `int.MaxValue` is.
fn literal() -> crate::re::Pattern {
    re!(
        r#"^(?:@?\$?@?"[^"{}]*"|'[^']*'|(?:0[xX][0-9a-fA-F_]+|0[bB][01_]+|(?:\d[\d_]*)?\.?\d[\d_]*(?:[eE][+-]?\d+)?)(?:[fFdDmM]|[uU][lL]?|[lL][uU]?)?|true|false|null|default|(?:string|int|float|double|long|short|byte|decimal|char|(?:global\s*::\s*)?(?:System\s*\.\s*)?(?:String|Int16|Int32|Int64|Single|Double|Decimal|Byte|Char)|(?:global\s*::\s*UnityEngine\s*\.\s*)?Mathf)\s*\.\s*\w+)$"#,
        ""
    )
}

fn reflection_call() -> crate::re::Pattern {
    re!(
        r"\.\s*(?:GetType|GetMethods?|GetInterfaces?|IsAssignableFrom|IsSubclassOf|IsInstanceOfType|GetPropert(?:y|ies)|GetFields?|GetMembers?|GetCustomAttributes?|IsDefined|GetConstructors?|GetEvents?|GetNestedTypes?|GetGenericArguments)\s*\(",
        ""
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubjectKind {
    Literal,
    Reflection,
    Observation,
}

type Locals = HashMap<Vec<u16>, Vec<u16>>;

fn kind_of_all(kinds: &[SubjectKind]) -> SubjectKind {
    if kinds.iter().all(|&k| k == SubjectKind::Literal) {
        SubjectKind::Literal
    } else if kinds.iter().all(|&k| k != SubjectKind::Observation) {
        SubjectKind::Reflection
    } else {
        SubjectKind::Observation
    }
}

/// What an expression is made of: only literals, only reflection and literals, or an observation
/// of the game.
fn subject_kind(expr: &[u16], locals: &Locals, depth: usize) -> Result<SubjectKind, JsError> {
    let kinds = split_top_level(expr, SplitOn::Operators)?
        .into_iter()
        .map(|op| operand_kind(op, locals, depth))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(kind_of_all(&kinds))
}

fn operand_kind(operand: &[u16], locals: &Locals, depth: usize) -> Result<SubjectKind, JsError> {
    let mut s = trim_units(operand);
    while s
        .first()
        .is_some_and(|&u| matches!(ascii(u), '!' | '~' | '+' | '-'))
    {
        s = trim_units(&s[1..]);
    }
    if s.is_empty() || depth > 6 {
        return Ok(SubjectKind::Literal);
    }
    if ascii(s[0]) == '(' && matching_close(s, 0) == Some(s.len() - 1) {
        return subject_kind(&s[1..s.len() - 1], locals, depth + 1);
    }
    // A type as a check spells it: from the root, generic, array, nullable.
    let cast = re!(
        r"^\(\s*(?:global\s*::\s*)?[A-Za-z_][\w.]*(?:<[\w\s.,<>[\]?:]*>)?(?:\[\s*\])*\??\s*\)\s*",
        ""
    );
    if let Some((_, end)) = cast.exec_u(s)?.and_then(|m| m.get(0))
        && re!(r#"^[\w(@"'$!]"#, "").test_u(&s[end..])?
    {
        return operand_kind(&s[end..], locals, depth + 1);
    }
    if literal().test_u(s)?
        || re!(r"^nameof\s*\(", "").test_u(s)?
        || re!(r#"^@?"[^"{}]*"\s*\."#, "").test_u(s)?
    {
        return Ok(SubjectKind::Literal);
    }
    let flat = blank_groups(s);
    if re!(r"^typeof\s*\(", "").test_u(&flat)? || reflection_call().test_u(&flat)? {
        return Ok(SubjectKind::Reflection);
    }
    if re!(r"^[A-Za-z_]\w*$", "").test_u(s)?
        && let Some(local) = locals.get(s)
    {
        return subject_kind(local, locals, depth + 1);
    }
    Ok(SubjectKind::Observation)
}

fn text(units: Option<&[u16]>) -> String {
    units.map(String::from_utf16_lossy).unwrap_or_default()
}

struct Part {
    key: &'static str,
    raw: JsString,
    code: Vec<u16>,
}

/// Whether a writer's check may run: forbidden constructs, an assertion on reflection or literals
/// alone, a harness coroutine that is never yielded, a part that escapes its method, an input row
/// that does not act through the harness, a numeric row that writes its own assertion.
pub fn lint_acceptance_body(
    row: &RequirementRow,
    check: &AcceptanceCheckBody,
) -> Result<AcceptanceLintResult, AcceptanceFilesError> {
    let mut problems: Vec<String> = Vec::new();
    let mut add = |problem: String| {
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    };
    if check.rid != row.rid {
        add(format!(
            "the check answers rid {}, not this row's {}",
            check.rid, row.rid
        ));
    }

    let present: Vec<(&'static str, &JsString)> = check_parts(check)
        .into_iter()
        .filter_map(|(key, value)| value.map(|v| (key, v)))
        .filter(|(_, v)| !trim_units(v.units()).is_empty())
        .collect();
    let has = |key: &str| present.iter().any(|(k, _)| *k == key);
    let numeric = system_asserts_row(row);
    if numeric {
        if !has("observe") {
            add("this row's numbers come from the GDD: return `observe`, one C# expression whose value (in the row's unit) the system asserts against the GDD's bounds".to_owned());
        }
        if has("body") || has("act") {
            add("a row with GDD bounds takes only `observe` (and an optional `setup`); the system writes its assertion".to_owned());
        }
    } else {
        if has("observe") {
            add("only a constant or range row with GDD bounds takes `observe`; this row needs a `body` that asserts".to_owned());
        }
        if !has("body") {
            add("return a `body`: statements that end in an assertion about the game".to_owned());
        }
    }

    let tag = format!("{HARNESS_FAULT_TAG}:");
    let mut scanned = Vec::new();
    for &(key, raw) in &present {
        let scan = scan_csharp(raw.units(), true)?;
        if let Some(error) = scan.error {
            add(format!("`{key}` has {error}"));
        }
        if !balanced(&scan.code) {
            add(format!(
                "`{key}` does not balance its braces, brackets and parentheses: a part is statements inside the test method, nothing more"
            ));
        }
        if raw.index_of(&tag.as_str().into(), 0).is_some() {
            add(format!(
                "the \"[{HARNESS_FAULT_TAG}:…]\" tag marks the harness's own faults; a check may not write it"
            ));
        }
        scanned.push(Part {
            key,
            raw: raw.clone(),
            code: scan.code,
        });
    }
    let newline = u16::from(b'\n');
    let codes: Vec<&[u16]> = scanned.iter().map(|p| p.code.as_slice()).collect();
    let code = codes.join(&newline);

    for (pattern, why) in forbidden() {
        if pattern.test_u(&code)? {
            add(why.to_owned());
        }
    }

    let raws: Vec<&[u16]> = scanned.iter().map(|p| p.raw.units()).collect();
    let bare = unrooted_in(
        &raws.join(&newline),
        &UnrootedNamesOptions {
            allowed: &ACCEPTANCE_HARNESS_MEMBERS,
            var_allowed: true,
            calls: &INHERITED_CALLS,
        },
    )?;
    if !bare.is_empty() {
        let shown: Vec<String> = bare.iter().take(8).map(|n| format!("`{n}`")).collect();
        let more = if bare.len() > 8 { ", …" } else { "" };
        add(format!(
            "{}{more}: a bare name may only be a local, a lambda parameter or a harness member — spell every type and namespace from the root (global::NUnit.Framework.Is, global::UnityEngine.Vector2, the game's global::Namespace.Type): a game namespace or a type declared outside the system's folder could answer a bare one",
            shown.join(", ")
        ));
    }

    let lines: usize = raws.iter().map(|raw| split_cs_lines(raw).len()).sum();
    if lines > MAX_ACCEPTANCE_BODY_LINES {
        add(format!(
            "the check is {lines} lines; at most {MAX_ACCEPTANCE_BODY_LINES}"
        ));
    }

    let harness_call = re!(
        r"(?<![\w.])(Boot|Frames|Seconds|Until|StartSessionForSetup|TapViewport|TapScreen|TapObject|Drag|Press)\s*\(",
        "g"
    );
    let yielded = re!(r"\byield\s+return\s*$", "");
    for m in harness_call.all_u(&code)? {
        let Some((start, _)) = m.get(0) else { continue };
        if !yielded.test_u(&code[..start])? {
            let name = text(m.group(&code, 1));
            add(format!(
                "{name}(…) is a coroutine: write `yield return {name}(…);` or it never runs"
            ));
        }
    }

    let local = re!(
        r"(?:^|[;{}])\s*(?:var|(?:global\s*::\s*)?[A-Za-z_][\w.]*(?:<[\w\s.,<>[\]?:]*>)?(?:\[\s*\])*\??)\s+([A-Za-z_]\w*)\s*=(?![=>])([^;]*);",
        "g"
    );
    let mut locals = Locals::new();
    for m in local.all_u(&code)? {
        if let (Some(name), Some(value)) = (m.group(&code, 1), m.group(&code, 2)) {
            locals.insert(name.to_vec(), value.to_vec());
        }
    }

    if numeric && let Some(observe) = scanned.iter().find(|p| p.key == "observe") {
        let observe = &observe.code;
        if split_top_level(observe, SplitOn::Commas)?.len() > 1
            || re!(r";|\byield\b", "").test_u(&blank_groups(observe))?
        {
            add("`observe` is one expression: no statements, no yield".to_owned());
        }
        match subject_kind(observe, &locals, 0)? {
            SubjectKind::Literal => add(
                "`observe` is literals only: it must read a value the game reports".to_owned(),
            ),
            SubjectKind::Reflection => add(
                "`observe` is reflection only (typeof, GetType(), GetMethods() …): it must read a value the game reports".to_owned(),
            ),
            SubjectKind::Observation => {}
        }
        let statements: Vec<&[u16]> = scanned
            .iter()
            .filter(|p| p.key == "setup")
            .map(|p| p.code.as_slice())
            .collect();
        if re!(r"\bobserved\b", "").test_u(&statements.join(&newline))? {
            add(
                "`observed` is the system's name for the observation; the setup may not use it"
                    .to_owned(),
            );
        }
    }

    let assert_call = re!(
        r"\b(Assert|CollectionAssert|StringAssert)\s*\.\s*([A-Za-z_]\w*)\s*(?:<[^<>()]*(?:<[^<>()]*>[^<>()]*)*>)?\s*\(",
        "g"
    );
    let mut assertions = 0_usize;
    for m in assert_call.all_u(&code)? {
        assertions += 1;
        let class = text(m.group(&code, 1));
        let method = text(m.group(&code, 2));
        if NO_SUBJECT.contains(&method.as_str()) {
            continue;
        }
        let Some((_, end)) = m.get(0) else { continue };
        let open = end - 1;
        let Some(close) = matching_close(&code, open) else {
            continue;
        };
        let args = split_top_level(&code[open + 1..close], SplitOn::Commas)?;
        let count = subject_args(&method).unwrap_or(if class == "Assert" { 1 } else { 2 });
        let kinds = args
            .into_iter()
            .take(count)
            .map(|subject| subject_kind(subject, &locals, 0))
            .collect::<Result<Vec<_>, _>>()?;
        if kinds.is_empty() {
            continue;
        }
        match kind_of_all(&kinds) {
            SubjectKind::Literal => add(format!(
                "{class}.{method}(…) asserts on literals only: its subject must be something the game reports"
            )),
            SubjectKind::Reflection => add(format!(
                "{class}.{method}(…) asserts on reflection only (typeof, GetType(), GetMethods(), GetInterfaces, IsAssignableFrom …): that code is shaped a way is not that the game behaves the GDD's way"
            )),
            SubjectKind::Observation => {}
        }
    }
    if !numeric && assertions == 0 {
        add("the body asserts nothing: every check ends in an NUnit assertion about the game (global::NUnit.Framework.Assert.That(…))".to_owned());
    }

    if row.kind == RequirementKind::Input {
        if re!(r"\bStartSession\w*\s*\(", "").test_u(&code)? {
            add("an input row judges what the player's input does: the session must start from that input, not from StartSession".to_owned());
        }
        let player_input = re!(
            r"(?<![\w.])(?:TapViewport|TapScreen|TapObject|Drag|Press)\s*\(",
            ""
        );
        if !player_input.test_u(&code)? {
            add("an input row must perform the player's input through the harness: TapViewport, TapScreen, TapObject, Drag or Press".to_owned());
        }
    }

    Ok(AcceptanceLintResult {
        ok: problems.is_empty(),
        problems,
    })
}
