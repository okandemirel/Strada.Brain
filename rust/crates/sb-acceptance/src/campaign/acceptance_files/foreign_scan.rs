//! What outside the system's folder could answer for an acceptance test.

use sb_js::{JsError, json, to_lower_case};

use super::csharp::lexer::{ascii, decoded, scan_csharp, units, without_directives};
use super::render::acceptance_guid;
use super::unity_project::{READ_LIMIT, read_text, resolve_root, walk_project};
use super::{ACCEPTANCE_ASMDEF_PATH, ACCEPTANCE_ASSEMBLY_NAME, AcceptanceFilesError};

/// Whether a brace sits inside an `#if` group. Which branch compiles decides what it opens or
/// closes, so no walk over the text can say what is nested.
fn braces_under_conditional(code: &[u16]) -> Result<bool, JsError> {
    let directive = re!(r"^[ \t]*#[ \t]*(if|elif|else|endif)\b", "");
    let any_directive = re!(r"^[ \t]*#", "");
    let mut depth = 0_usize;
    for line in code.split(|&u| u == u16::from(b'\n')) {
        if let Some(m) = directive.exec_u(line)? {
            let word = m.group(line, 1).map(String::from_utf16_lossy);
            match word.as_deref() {
                Some("if") => depth += 1,
                Some("endif") => depth = depth.saturating_sub(1),
                _ => {}
            }
        } else if depth > 0
            && !any_directive.test_u(line)?
            && line.iter().any(|&u| matches!(ascii(u), '{' | '}'))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A type C# would give a check's `var` local: these names bind to a type in scope before their
/// own meaning. A delegate's name is the one before its parameters.
fn declares_such_a_type(text: &[u16]) -> Result<bool, JsError> {
    Ok(re!(
        r"\b(?:class|struct|interface|enum|record)\s+(?:var|dynamic|nint|nuint)\b",
        ""
    )
    .test_u(text)?
        || re!(
            r"\bdelegate\b[^;{}]*?\b(?:var|dynamic|nint|nuint)\s*(?:<[^;{}()]*>)?\s*\(",
            ""
        )
        .test_u(text)?)
}

/// Whether the code declares such a type directly in a namespace or the global one. Fails closed:
/// when the nesting is not known or the braces do not balance, a declaration anywhere counts.
fn declares_type_like_name(code: &[u16], nesting_known: bool) -> Result<bool, JsError> {
    if !nesting_known {
        return declares_such_a_type(code);
    }
    let namespace_header = re!(
        r"\bnamespace\s+[\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}]+(?:\s*\.\s*[\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}]+)*\s*$",
        "u"
    );
    // Per open brace: whether it opened a namespace's body.
    let mut opened: Vec<bool> = Vec::new();
    // How many of them did not.
    let mut others = 0_usize;
    let mut start = 0;
    for (i, &unit) in code.iter().enumerate() {
        let c = ascii(unit);
        if !matches!(c, '{' | '}' | ';') {
            continue;
        }
        let segment = &code[start..i];
        start = i + 1;
        let in_namespace = others == 0;
        if in_namespace && c != '}' && declares_such_a_type(segment)? {
            return Ok(true);
        }
        if c == '{' {
            let namespace = in_namespace && namespace_header.test_u(segment)?;
            others += usize::from(!namespace);
            opened.push(namespace);
        } else if c == '}' {
            match opened.pop() {
                Some(namespace) => others -= usize::from(!namespace),
                None => return declares_such_a_type(code),
            }
        }
    }
    if opened.is_empty() {
        return Ok(false);
    }
    declares_such_a_type(code)
}

/// Identifiers as the compiler reads them: a verbatim `@Strada`, one spelled with Unicode
/// escapes, or one carrying a formatting character is `Strada`.
fn identifier_spelling(code: &[u16]) -> Result<Vec<u16>, JsError> {
    re!(r"@(?=[A-Za-z_])", "g").replace_u(&decoded(code)?, "")
}

/// An asmref that compiles its folder into the acceptance assembly: by name, or by the `GUID:`
/// of its asmdef.
fn targets_acceptance_assembly(text: &str) -> bool {
    let name = to_lower_case(ACCEPTANCE_ASSEMBLY_NAME);
    let guid = acceptance_guid(ACCEPTANCE_ASMDEF_PATH);
    match json::parse(text) {
        Ok(json::Value::Null) | Err(_) => {
            // Unity's reader is not JSON.parse: an asmref it might still read is judged by what
            // it names.
            let lower = to_lower_case(text);
            lower.contains(&name) || lower.contains(&guid)
        }
        Ok(parsed) => {
            let reference = parsed.as_object().and_then(|o| o.get("reference"));
            let value = reference
                .and_then(json::Value::as_str)
                .map_or_else(String::new, |r| {
                    to_lower_case(sb_js::trim(&r.to_string_lossy()))
                });
            value == name || value == format!("guid:{guid}")
        }
    }
}

/// C# that declares the acceptance namespace or names a test into it, C# that declares a type a
/// check's `var` would bind to, and an `.asmref` that compiles its folder into the acceptance
/// assembly. Each hit is tamper, but the file is the worker's.
pub fn scan_foreign_acceptance_namespace(
    project_root: &str,
) -> Result<Vec<String>, AcceptanceFilesError> {
    let root = resolve_root(project_root);
    let namespace = re!(
        r"\bnamespace\s+Strada\s*\.\s*Acceptance\b|\bnamespace\s+Strada\s*[{;][\s\S]*\bnamespace\s+Acceptance\b",
        ""
    );
    // A string that names a test into the namespace: NUnit's TestName/SetName.
    let name_literal = re!(r#""\s*Strada\s*\.\s*Acceptance\s*\."#, "g");
    let mut hits = Vec::new();
    for top in ["Assets", "Packages"] {
        walk_project(&root, top, &mut |rel, abs| {
            let asmref = rel.ends_with(".asmref");
            if !asmref && !rel.ends_with(".cs") {
                return Ok(());
            }
            let Some(text) = read_text(abs, READ_LIMIT) else {
                return Ok(());
            };
            if asmref {
                if targets_acceptance_assembly(&text) {
                    hits.push(rel.to_owned());
                }
                return Ok(());
            }
            let text = units(&text);
            let code = scan_csharp(&text, true)?.code;
            // The scan keeps a literal's quotes and blanks comments, so a quote that survives it
            // opens a string.
            let named = name_literal.all_u(&text)?.iter().any(|m| {
                m.get(0)
                    .is_some_and(|(at, _)| code.get(at) == Some(&u16::from(b'"')))
            });
            let spelled = identifier_spelling(&without_directives(&code)?)?;
            if named
                || namespace.test_u(&spelled)?
                || declares_type_like_name(&spelled, !braces_under_conditional(&code)?)?
            {
                hits.push(rel.to_owned());
            }
            Ok(())
        })?;
    }
    hits.sort_by(|a, b| sb_js::cmp16(a, b));
    Ok(hits)
}
