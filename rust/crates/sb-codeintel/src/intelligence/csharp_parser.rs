//! `intelligence/csharp-parser.ts`: the regex-based reader of a C# file's structure. Captured
//! text is UTF-16, since a bounded or negated class can end anywhere.

use std::collections::HashSet;

use sb_js::jsre::{Match, RegExp};
use sb_js::{ErrorKind, JsError, JsString, trim_units};

use crate::intelligence::text::{is_own_upper, strip_angles};

/// The largest file read, in code units.
const MAX_PARSE_FILE_SIZE: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedClass {
    pub name: JsString,
    pub namespace: JsString,
    pub base_class: Option<JsString>,
    pub interfaces: Vec<JsString>,
    pub generic_args: Vec<JsString>,
    pub is_abstract: bool,
    pub is_partial: bool,
    pub is_static: bool,
    pub modifiers: Vec<JsString>,
    pub file_path: String,
    pub line_number: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedStruct {
    pub name: JsString,
    pub namespace: JsString,
    pub interfaces: Vec<JsString>,
    pub is_readonly: bool,
    pub file_path: String,
    pub line_number: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedMethod {
    pub name: JsString,
    pub return_type: JsString,
    pub parameters: Vec<JsString>,
    pub modifiers: Vec<JsString>,
    pub line_number: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedAttribute {
    pub name: JsString,
    pub arguments: JsString,
    pub line_number: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedConstructor {
    pub class_name: JsString,
    pub parameters: Vec<JsString>,
    pub dependencies: Vec<JsString>,
    pub line_number: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CSharpFileInfo {
    pub file_path: String,
    pub namespace: JsString,
    pub classes: Vec<ParsedClass>,
    pub structs: Vec<ParsedStruct>,
    pub methods: Vec<ParsedMethod>,
    pub attributes: Vec<ParsedAttribute>,
    pub constructors: Vec<ParsedConstructor>,
}

/// One file: its units, and where each line starts.
struct File<'a> {
    content: &'a [u16],
    path: &'a str,
    line_starts: Vec<usize>,
}

impl File<'_> {
    fn line_at(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&start| start <= offset)
    }

    /// Every match of a `gm` pattern, as `while ((m = re.exec(content)))` finds them.
    fn each(
        &self,
        pattern: &str,
        mut found: impl FnMut(&Match) -> Result<(), JsError>,
    ) -> Result<(), JsError> {
        let mut regex = RegExp::from_str(pattern, "gm")?;
        while let Some(m) = regex.try_exec(self.content)? {
            found(&m)?;
        }
        Ok(())
    }

    fn group(&self, m: &Match, i: usize) -> Option<JsString> {
        m.group(self.content, i)
            .map(|units| JsString::from_units(units.to_vec()))
    }

    fn required(&self, m: &Match, i: usize) -> JsString {
        self.group(m, i).unwrap_or_default()
    }
}

/// `s.trim()`.
fn trimmed(units: &[u16]) -> JsString {
    JsString::from_units(trim_units(units).to_vec())
}

/// `s.split(",").map((s) => s.trim())`.
fn comma_list(list: &JsString) -> Vec<JsString> {
    list.units()
        .split(|&u| u == u16::from(b','))
        .map(trimmed)
        .collect()
}

/// `s.split(/\s+/)` of a trimmed string.
fn words(units: &[u16]) -> Vec<JsString> {
    units
        .split(|&u| char::from_u32(u32::from(u)).is_some_and(sb_js::is_js_space))
        .filter(|w| !w.is_empty())
        .map(|w| JsString::from_units(w.to_vec()))
        .collect()
}

fn modifiers_of(raw: Option<JsString>) -> Vec<JsString> {
    words(raw.unwrap_or_default().units())
}

/// The `TypeError` of `text[n].toUpperCase()` past the end.
fn no_character() -> JsError {
    JsError {
        kind: ErrorKind::TypeError,
        message: "Cannot read properties of undefined (reading 'toUpperCase')".to_owned(),
    }
}

/// Reads a C# file's structure. A file over 1MB gives nothing.
///
/// # Errors
///
/// The `TypeError` of an empty item in a base list or a parameter typed `I`, and the
/// `RangeError` of a pattern that runs out of backtracking stack.
pub fn parse_csharp_file(content: &[u16], file_path: &str) -> Result<CSharpFileInfo, JsError> {
    let mut info = CSharpFileInfo {
        file_path: file_path.to_owned(),
        namespace: JsString::new(),
        classes: Vec::new(),
        structs: Vec::new(),
        methods: Vec::new(),
        attributes: Vec::new(),
        constructors: Vec::new(),
    };
    if content.len() > MAX_PARSE_FILE_SIZE {
        return Ok(info);
    }
    let newlines = content
        .iter()
        .enumerate()
        .filter(|&(_, &u)| u == u16::from(b'\n'))
        .map(|(i, _)| i + 1);
    let file = File {
        content,
        path: file_path,
        line_starts: std::iter::once(0).chain(newlines).collect(),
    };
    info.namespace = namespace(&file)?;
    info.classes = classes(&file, &info.namespace)?;
    info.structs = structs(&file, &info.namespace)?;
    info.methods = methods(&file)?;
    info.attributes = attributes(&file)?;
    info.constructors = constructors(&file, &info.classes)?;
    Ok(info)
}

/// The first block namespace, else the first file-scoped one.
fn namespace(file: &File<'_>) -> Result<JsString, JsError> {
    for pattern in [
        r"^[ \t]*namespace\s+([\w.]+)\s*\{",
        r"^[ \t]*namespace\s+([\w.]+)\s*;",
    ] {
        if let Some(m) = RegExp::from_str(pattern, "m")?.try_exec(file.content)? {
            return Ok(file.required(&m, 1));
        }
    }
    Ok(JsString::new())
}

fn classes(file: &File<'_>, namespace: &JsString) -> Result<Vec<ParsedClass>, JsError> {
    let mut found = Vec::new();
    file.each(
        r"^([ \t]*)((?:public|private|protected|internal|abstract|sealed|static|partial)\s+)*class\s+(\w+)(?:<([^>]{1,200})>)?(?:\s*:\s*(.+?))?(?:\s*where\b|\s*\{)",
        |m| {
            let modifiers = modifiers_of(file.group(m, 2));
            let name = file.required(m, 3);
            let generic_args = file.group(m, 4).map_or_else(Vec::new, |g| comma_list(&g));
            let inheritance = file.group(m, 5).map_or_else(Vec::new, |g| comma_list(&g));
            // The first item that does not read as an interface is the base class.
            let mut base_class: Option<JsString> = None;
            let mut interfaces = Vec::new();
            for item in inheritance {
                let clean = trimmed(strip_angles(&item).units());
                let base = base_class.as_ref().is_none_or(JsString::is_empty)
                    && clean.units().first() != Some(&u16::from(b'I'));
                if base && is_own_upper(*clean.units().first().ok_or_else(no_character)?) {
                    base_class = Some(item);
                } else {
                    interfaces.push(item);
                }
            }
            let has = |word: &str| modifiers.iter().any(|m| m == word);
            found.push(ParsedClass {
                is_abstract: has("abstract"),
                is_partial: has("partial"),
                is_static: has("static"),
                name,
                namespace: namespace.clone(),
                base_class,
                interfaces,
                generic_args,
                modifiers,
                file_path: file.path.to_owned(),
                line_number: file.line_at(m.index),
            });
            Ok(())
        },
    )?;
    Ok(found)
}

fn structs(file: &File<'_>, namespace: &JsString) -> Result<Vec<ParsedStruct>, JsError> {
    let mut found = Vec::new();
    file.each(
        r"^([ \t]*)((?:public|private|protected|internal|readonly)\s+)*struct\s+(\w+)(?:\s*:\s*(.+?))?(?:\s*where\b|\s*\{)",
        |m| {
            // The last modifier only, as a repeated group holds.
            let modifier = trimmed(file.group(m, 2).unwrap_or_default().units());
            found.push(ParsedStruct {
                name: file.required(m, 3),
                namespace: namespace.clone(),
                interfaces: file.group(m, 4).map_or_else(Vec::new, |g| comma_list(&g)),
                is_readonly: modifier.to_string_lossy().contains("readonly"),
                file_path: file.path.to_owned(),
                line_number: file.line_at(m.index),
            });
            Ok(())
        },
    )?;
    Ok(found)
}

// The bracketed spans below may cross lines, so each is capped.

fn methods(file: &File<'_>) -> Result<Vec<ParsedMethod>, JsError> {
    let mut found = Vec::new();
    file.each(
        r"^[ \t]*((?:public|private|protected|internal|static|virtual|override|abstract|async|sealed)\s+)*(\w+(?:<[^>]{1,200}>)?)\s+(\w+)\s*\(([^)]{0,1000})\)",
        |m| {
            let name = file.required(m, 3);
            let parameters = trimmed(file.required(m, 4).units());
            let keyword = ["if", "while", "for", "foreach", "switch", "catch", "using", "lock"]
                .iter()
                .any(|k| name == *k);
            if !keyword {
                found.push(ParsedMethod {
                    name,
                    return_type: file.required(m, 2),
                    parameters: if parameters.is_empty() {
                        Vec::new()
                    } else {
                        comma_list(&parameters)
                    },
                    modifiers: modifiers_of(file.group(m, 1)),
                    line_number: file.line_at(m.index),
                });
            }
            Ok(())
        },
    )?;
    Ok(found)
}

fn attributes(file: &File<'_>) -> Result<Vec<ParsedAttribute>, JsError> {
    let mut found = Vec::new();
    file.each(r"^[ \t]*\[(\w+)(?:\(([^)]{0,1000})\))?\]", |m| {
        let name = file.required(m, 1);
        // Brackets that are array indices.
        if !["0", "1", "2", "i", "j", "k", "index"]
            .iter()
            .any(|k| name == *k)
        {
            found.push(ParsedAttribute {
                name,
                arguments: file.group(m, 2).unwrap_or_default(),
                line_number: file.line_at(m.index),
            });
        }
        Ok(())
    })?;
    Ok(found)
}

fn constructors(
    file: &File<'_>,
    classes: &[ParsedClass],
) -> Result<Vec<ParsedConstructor>, JsError> {
    let mut found = Vec::new();
    let class_names: HashSet<&[u16]> = classes.iter().map(|c| c.name.units()).collect();
    file.each(
        r"^[ \t]*(?:public|private|protected|internal)\s+(\w+)\s*\(([^)]{0,1000})\)",
        |m| {
            let name = file.required(m, 1);
            let parameter_text = trimmed(file.required(m, 2).units());
            if !class_names.contains(name.units()) {
                return Ok(());
            }
            let parameters = if parameter_text.is_empty() {
                Vec::new()
            } else {
                comma_list(&parameter_text)
            };
            // Parameters typed as interfaces are the DI dependencies.
            let mut dependencies = Vec::new();
            for parameter in &parameters {
                let mut parts = words(parameter.units()).into_iter();
                if let (Some(type_name), Some(_)) = (parts.next(), parts.next())
                    && type_name.units().first() == Some(&u16::from(b'I'))
                    && is_own_upper(*type_name.units().get(1).ok_or_else(no_character)?)
                {
                    dependencies.push(type_name);
                }
            }
            found.push(ParsedConstructor {
                class_name: name,
                parameters,
                dependencies,
                line_number: file.line_at(m.index),
            });
            Ok(())
        },
    )?;
    Ok(found)
}

/// `typeName.replace(/<[^>]+>/g, "")`.
pub fn strip_generic_args(type_name: &JsString) -> JsString {
    strip_angles(type_name)
}
