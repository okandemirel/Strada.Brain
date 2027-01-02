//! `agents/context/strada-core-api-fidelity.test.ts`: the framework block, the code conventions and
//! the learning seeds name only what Core declares, and say truly when `[Inject]` runs and when an
//! `EntityCommandBuffer` plays back; and what the checks themselves read. The `STRADA_API` reference and the work division are not
//! checked here.
//!
//! As in the original, the checkout comes from `STRADA_CORE_PATH`, else a sibling
//! `../Strada.Core`, else `/tmp/Strada.Core-ci`. The original skips without one; here the texts
//! are then held to stand-ins: the `[Inject]` lines to the small Core that never runs member
//! injection, on which each must say that only newer Core does, and the rest to a small Core that
//! declares what they name.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use sb_codeintel::intelligence::framework::framework_extractor_csharp::CSharpFrameworkExtractor;
use sb_codeintel::intelligence::framework::framework_package_configs::core_package_config;
use sb_contracts::agents::tools::tool_core_interface::IToolBase;
use sb_js::JsString;
use sb_js::glob::{Glob, Ignore, glob};
use sb_js::json::Value;
use sb_js::jsre::{RegExp, match_all};
use sb_learning::learning::seeds::strada_core_seeds::STRADA_SEEDS;
use sb_prompt::agents::context::strada_knowledge::{
    STRADA_AGENT_PREAMBLE, STRADA_STATIC_FRAMEWORK_KNOWLEDGE,
};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::system_create::SystemCreateTool;
use sb_verify::agents::autonomy::scene_wiring::assess_framework_bypass;

fn regex(source: &str, flags: &str) -> RegExp {
    RegExp::from_str(source, flags).unwrap()
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

// ---- what Core declares of member injection ------------------------------------------------

/// `stripCode`: C# without comments, string and char literals or preprocessor lines; with
/// `keep_strings` the string literals stay, for the defaults Core writes in them.
fn strip_code(src: &[u16], keep_strings: bool) -> Vec<u16> {
    let is = |i: usize, c: char| src.get(i).is_some_and(|&u| u32::from(u) == u32::from(c));
    let literal = regex(r"^'(?:\\[^']+|[^'\\\n])'", "");
    let mut out = Vec::new();
    let mut i = 0;
    let mut line_start = true;
    while i < src.len() {
        let c = src[i];
        if is(i, '/') && is(i + 1, '/') {
            while i < src.len() && !is(i, '\n') {
                i += 1;
            }
            continue;
        }
        if is(i, '/') && is(i + 1, '*') {
            let mut end = i + 2;
            while end < src.len() && !(is(end, '*') && is(end + 1, '/')) {
                end += 1;
            }
            i = (end + 2).min(src.len());
            out.push(u16::from(b' '));
            continue;
        }
        if is(i, '#') && line_start {
            while i < src.len() && !is(i, '\n') {
                i += 1;
            }
            continue;
        }
        let verbatim = if is(i, '@') && is(i + 1, '"') {
            Some(2)
        } else if ((is(i, '@') && is(i + 1, '$')) || (is(i, '$') && is(i + 1, '@')))
            && is(i + 2, '"')
        {
            Some(3)
        } else {
            None
        };
        if let Some(opening) = verbatim {
            let start = i;
            i += opening;
            while i < src.len() && !(is(i, '"') && !is(i + 1, '"')) {
                i += if is(i, '"') { 2 } else { 1 };
            }
            i += 1;
            if keep_strings {
                out.extend_from_slice(&src[start..i.min(src.len())]);
            } else {
                out.extend(units("\"\""));
            }
            continue;
        }
        if is(i, '"') {
            let start = i;
            i += 1;
            while i < src.len() && !is(i, '"') && !is(i, '\n') {
                i += if is(i, '\\') { 2 } else { 1 };
            }
            i += 1;
            if keep_strings {
                out.extend_from_slice(&src[start..i.min(src.len())]);
            } else {
                out.extend(units("\"\""));
            }
            continue;
        }
        if is(i, '\'') {
            let ahead = &src[i..(i + 12).min(src.len())];
            if let Some((_, end)) = literal.clone().exec(ahead).and_then(|m| m.get(0)) {
                i += end;
                out.extend(units("' '"));
                continue;
            }
        }
        if is(i, '\n') {
            line_start = true;
        } else if !(is(i, ' ') || is(i, '\t') || is(i, '\r')) {
            line_start = false;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// The methods declared directly in the type whose body opens at `open`, with their bodies.
fn methods_in(code: &[u16], depth: &[i32], open: usize, close: usize) -> Vec<(String, Vec<u16>)> {
    let inner = depth[open] + 1;
    let at = |i: usize, c: u8| code.get(i) == Some(&u16::from(c));
    let mut header = regex(r"\b(\w+)\s*(?:<[^>]*>)?\s*\([^)]*\)[^{;=]*(\{|=>)", "g");
    header.last_index = open + 1;
    let mut found = Vec::new();
    while let Some(m) = header.exec(code) {
        let (from, to) = m.get(0).unwrap();
        if from >= close {
            break;
        }
        let opener = m.group(code, 2).unwrap();
        let start = to - opener.len();
        if depth[start] != inner {
            continue;
        }
        let block = opener.len() == 1;
        let mut end = start + opener.len();
        while end < close
            && !(if block {
                at(end, b'}') && depth[end] == inner + 1
            } else {
                at(end, b';') && depth[end] == inner
            })
        {
            end += 1;
        }
        let name = string(m.group(code, 1).unwrap());
        found.push((name, code[start..end.max(start)].to_vec()));
    }
    found
}

fn simple_name(name: &str) -> String {
    let name = name.trim().split('<').next().unwrap();
    let name = name.strip_suffix('?').unwrap_or(name);
    name.rsplit('.').next().unwrap().trim().to_owned()
}

const GENERIC: &str = r"<(?:[^<>{};]|<(?:[^<>{};]|<[^<>{};]*>)*>)*>";
const MODIFIERS: &str = "public protected internal private static readonly override virtual abstract sealed async extern unsafe event const partial volatile";
const KEYWORDS: &str = "as base break case catch checked class continue default delegate do else enum explicit finally fixed for foreach goto \
    if implicit in interface is lock namespace new operator out params ref return sizeof stackalloc struct switch throw try \
    typeof unchecked using while yield await var when where nameof get set init add remove value record";

fn one_of(words: &str, word: &str) -> bool {
    words.split(' ').any(|w| w == word)
}

#[derive(Default)]
struct TypeSurface {
    members: HashSet<String>,
    bases: HashSet<String>,
}

/// `CoreSurface`.
#[derive(Default)]
struct Surface {
    /// The files read, relative to the checkout.
    files: Vec<String>,
    namespaces: HashSet<String>,
    types: HashMap<String, TypeSurface>,
    /// Extension methods by the simple name of the type they extend.
    extensions: HashMap<String, HashSet<String>>,
    attribute_uses: HashSet<String>,
    /// Identifiers Core's code uses but never declares: BCL and Unity names.
    external: HashSet<String>,
    generated_namespaces: HashSet<String>,
    module_folders: HashSet<String>,
    member_injecting: BTreeSet<String>,
    command_buffer_playback: Option<&'static str>,
}

impl Surface {
    fn has_member(&self, type_name: &str, member: &str, seen: &mut HashSet<String>) -> bool {
        let name = simple_name(type_name);
        if !seen.insert(name.clone()) {
            return false;
        }
        if self
            .extensions
            .get(&name)
            .is_some_and(|e| e.contains(member))
        {
            return true;
        }
        let Some(found) = self.types.get(&name) else {
            return false;
        };
        found.members.contains(member)
            || found
                .bases
                .iter()
                .any(|base| self.has_member(base, member, seen))
    }

    fn has(&self, type_name: &str, member: &str) -> bool {
        self.has_member(type_name, member, &mut HashSet::new())
    }
}

/// Every match of `re` in `text`, as the whole match's bounds and its groups.
fn matches_of(text: &[u16], re: &RegExp) -> Vec<(usize, usize, Vec<Option<String>>)> {
    match_all(text, re)
        .unwrap()
        .iter()
        .map(|m| {
            let (start, end) = m.get(0).unwrap();
            let groups = (1..6).map(|g| m.group(text, g).map(string)).collect();
            (start, end, groups)
        })
        .collect()
}

fn group(found: &(usize, usize, Vec<Option<String>>), n: usize) -> &str {
    found.2[n - 1].as_deref().unwrap_or_default()
}

/// `readCoreSurface(root)`.
fn read_surface(root: &str) -> Surface {
    let config = core_package_config();
    let ignored: Vec<&str> = config.ignore_globs.iter().map(String::as_str).collect();
    let mut options = Glob::new(Path::new(root));
    options.ignore = Ignore::Patterns(&ignored);
    // `posix: true`.
    let files: Vec<String> = glob(&[config.file_glob.as_str()], &options)
        .unwrap()
        .iter()
        .map(|file| file.replace(std::path::MAIN_SEPARATOR, "/"))
        .collect();

    let type_re = regex(
        &format!(
            r"\b(class|struct|interface|enum|record)\s+(\w+)\s*(?:{GENERIC})?\s*(?:\([^)]*\))?\s*(?::\s*([^{{;]*?))?\s*(?:where\b[^{{;]*)?\{{"
        ),
        "g",
    );
    let member_re = regex(
        &format!(r"(\w+|{GENERIC}|[\]?])\s+(\w+)\s*(?:{GENERIC})?\s*(?:\(|\{{|=>|=|;)"),
        "g",
    );
    let extension_re = regex(
        &format!(
            r"\bstatic\s+[^;{{}}()=]*?\s(\w+)\s*(?:{GENERIC})?\s*\(\s*this\s+(?:ref\s+|in\s+)?([\w.]+)"
        ),
        "g",
    );
    let delegate_re = regex(
        &format!(r"\bdelegate\s+[\w<>\[\],.?\s]+?\s(\w+)\s*(?:{GENERIC})?\s*\("),
        "g",
    );
    let namespace_default = regex(r#"\b\w*[Nn]amespace\s*=\s*"([A-Za-z_][\w.]*)""#, "g");
    let folder_entry = regex(r#"\bnew\s+FolderEntry\s*\{\s*Path\s*=\s*"([^"]+)""#, "g");
    let word_re = regex(r"\b[A-Za-z_]\w*\b", "g");
    let namespace_re = regex(r"\bnamespace\s+([\w.]+)", "g");
    let attribute_re = regex(r"\[\s*(?:\w+\s*:\s*)?([A-Z]\w*)\s*[\](,]", "g");
    let nested_re = regex(r"\b(?:class|struct|interface|enum|record)\s+(\w+)", "g");
    let brackets = regex(r"\[[^\]]*\]", "gu");
    let entry_re = regex(r"^\s*(\w+)", "u");
    let base_separator = regex(r",(?![^<]*>)", "g");
    let registers = regex(r"\bRegisterWithMemberInjection\b", "u");

    let mut surface = Surface::default();
    surface.files.clone_from(&files);
    let mut words: HashSet<String> = HashSet::new();
    for file in &files {
        let source = units(&std::fs::read_to_string(Path::new(root).join(file)).unwrap());
        let with_strings = strip_code(&source, true);
        for m in matches_of(&with_strings, &namespace_default) {
            surface.generated_namespaces.insert(group(&m, 1).to_owned());
        }
        for m in matches_of(&with_strings, &folder_entry) {
            surface.module_folders.insert(group(&m, 1).to_owned());
        }
        let code = strip_code(&source, false);
        for m in match_all(&code, &word_re).unwrap() {
            let (start, end) = m.get(0).unwrap();
            words.insert(string(&code[start..end]));
        }
        for m in matches_of(&code, &namespace_re) {
            surface.namespaces.insert(group(&m, 1).to_owned());
        }
        for m in matches_of(&code, &attribute_re) {
            surface.attribute_uses.insert(group(&m, 1).to_owned());
        }

        let mut depth = vec![0; code.len() + 1];
        let mut d = 0;
        for (i, &u) in code.iter().enumerate() {
            depth[i] = d;
            if u == u16::from(b'{') {
                d += 1;
            } else if u == u16::from(b'}') {
                d -= 1;
            }
        }

        for m in match_all(&code, &type_re).unwrap() {
            let kind = string(m.group(&code, 1).unwrap());
            let name = string(m.group(&code, 2).unwrap());
            let open = m.get(0).unwrap().1 - 1;
            let inner = depth[open] + 1;
            let mut close = open + 1;
            while close < code.len() && !(code[close] == u16::from(b'}') && depth[close] == inner) {
                close += 1;
            }
            let body = &code[open + 1..close];
            let found = surface.types.entry(name.clone()).or_default();
            if let Some(list) = m.group(&code, 3) {
                let mut from = 0;
                let mut cuts: Vec<(usize, usize)> = match_all(list, &base_separator)
                    .unwrap()
                    .iter()
                    .filter_map(|c| c.get(0))
                    .collect();
                cuts.push((list.len(), list.len()));
                for (start, end) in cuts {
                    let base = string(&list[from..start]);
                    if !base.trim().is_empty() {
                        found.bases.insert(simple_name(&base));
                    }
                    from = end;
                }
            }
            if kind == "enum" {
                let mut bare = string(body);
                for (start, end, _) in matches_of(body, &brackets).into_iter().rev() {
                    bare = string(&body[..start]) + " " + &string(&units(&bare)[end..]);
                }
                for entry in bare.split(',') {
                    let entry = units(entry);
                    if let Some(id) = entry_re
                        .clone()
                        .exec(&entry)
                        .and_then(|m| m.group(&entry, 1).map(string))
                    {
                        found.members.insert(id);
                    }
                }
                continue;
            }
            for mm in match_all(body, &member_re).unwrap() {
                // Only declarations directly in this type's body; method bodies are deeper.
                if depth[open + 1 + mm.get(0).unwrap().1 - 1] != inner {
                    continue;
                }
                let before = string(mm.group(body, 1).unwrap());
                let member = string(mm.group(body, 2).unwrap());
                if one_of(KEYWORDS, &before)
                    || one_of(KEYWORDS, &member)
                    || one_of(MODIFIERS, &member)
                {
                    continue;
                }
                found.members.insert(member);
            }
            for nested in matches_of(body, &nested_re) {
                found.members.insert(group(&nested, 1).to_owned());
            }

            // A registration runs [Inject] when its body asks the container to.
            if found.bases.contains("IModuleBuilder") {
                for (method, text) in methods_in(&code, &depth, open, close) {
                    if method.starts_with("Register") && registers.clone().test(&text) {
                        surface.member_injecting.insert(method);
                    }
                }
            }
            // Whether a job system plays its command buffer back before it schedules this
            // update's jobs, which defers what those jobs record to the next one.
            if name == "JobSystemBase" {
                let update = methods_in(&code, &depth, open, close)
                    .into_iter()
                    .find(|(method, _)| method == "OnUpdate")
                    .map(|(_, text)| string(&text))
                    .unwrap_or_default();
                if let (Some(playback), Some(schedule)) =
                    (update.find(".Playback("), update.find("OnSchedule("))
                {
                    surface.command_buffer_playback = Some(if playback < schedule {
                        "next update"
                    } else {
                        "same update"
                    });
                }
            }
        }
        for m in matches_of(&code, &delegate_re) {
            surface.types.entry(group(&m, 1).to_owned()).or_default();
        }
        for m in matches_of(&code, &extension_re) {
            surface
                .extensions
                .entry(simple_name(group(&m, 2)))
                .or_default()
                .insert(group(&m, 1).to_owned());
        }
    }
    let mut declared: HashSet<&str> = surface.types.keys().map(String::as_str).collect();
    declared.extend(surface.namespaces.iter().flat_map(|n| n.split('.')));
    declared.extend(
        surface
            .types
            .values()
            .flat_map(|t| t.members.iter().map(String::as_str)),
    );
    declared.extend(surface.extensions.values().flatten().map(String::as_str));
    surface.external = words
        .iter()
        .filter(|w| !declared.contains(w.as_str()))
        .cloned()
        .collect();
    surface
}

// ---- what the texts claim -----------------------------------------------------------------------

struct Claim {
    place: String,
    text: String,
    /// Code (a backtick span) or prose around it.
    code: bool,
    /// A folder a directory tree puts inside a module, relative to it.
    module_folder: bool,
}

/// `/^T(?:\d+|[A-Z]\w*)?$/u`: a type parameter stands for the caller's type.
fn is_type_parameter(name: &str) -> bool {
    regex(r"^T(?:\d+|[A-Z]\w*)?$", "u").test(&units(name))
}

/// Core types a passage names: the owners its unqualified calls must belong to.
fn owners_in(core: &Surface, texts: &[String]) -> Vec<String> {
    let name_re = regex(r"\b[A-Z]\w*\b", "g");
    let mut owners: Vec<String> = Vec::new();
    for text in texts {
        let text = units(text);
        for m in match_all(&text, &name_re).unwrap() {
            let (start, end) = m.get(0).unwrap();
            let name = string(&text[start..end]);
            if core.types.contains_key(&name)
                && !is_type_parameter(&name)
                && !owners.contains(&name)
            {
                owners.push(name);
            }
        }
    }
    owners
}

/// Prose names a type only in code shape: `EventBus`, not "Every" or "IDs".
fn is_code_shaped(name: &str) -> bool {
    let name = units(name);
    regex(r"^[A-Z][a-z0-9]+[A-Z]", "u").test(&name) || regex(r"^I[A-Z][a-z]\w+$", "u").test(&name)
}

const NAMESPACE_SPAN: &str = r"^([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)\.(?:\*|<\w+>)$";

fn at_or_above(names: &HashSet<String>, name: &str, separator: &str) -> bool {
    names
        .iter()
        .any(|n| n == name || n.starts_with(&format!("{name}{separator}")))
}

/// `text.replace(re, …)`: what `with` gives for each match takes its place.
fn replaced(
    text: &str,
    re: &RegExp,
    mut with: impl FnMut(&str, &(usize, usize, Vec<Option<String>>)) -> String,
) -> String {
    let all = units(text);
    let mut out: Vec<u16> = Vec::new();
    let mut from = 0;
    for m in matches_of(&all, re) {
        out.extend_from_slice(&all[from..m.0]);
        out.extend(units(&with(&string(&all[m.0..m.1]), &m)));
        from = m.1;
    }
    out.extend_from_slice(&all[from..]);
    string(&out)
}

/// `problemsIn`.
fn problems_in(core: &Surface, claim: &Claim, owners: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut say = |what: String| {
        let shown = units(claim.text.trim());
        let shown = string(&shown[..shown.len().min(140)]);
        problems.push(format!("{}: {what}  ← {shown:?}", claim.place));
    };
    let owned_by = |name: &str| owners.iter().any(|o| core.has(o, name));

    if claim.module_folder {
        if !at_or_above(&core.module_folders, &claim.text, "/") {
            say(format!(
                "Strada.Core's module layout has no {}/ folder",
                claim.text
            ));
        }
        return problems;
    }
    let trimmed = units(claim.text.trim());
    let namespace = claim
        .code
        .then(|| regex(NAMESPACE_SPAN, "u").exec(&trimmed))
        .flatten()
        .and_then(|m| m.group(&trimmed, 1).map(string));
    if let Some(namespace) = namespace {
        if !at_or_above(&core.namespaces, &namespace, ".")
            && !at_or_above(&core.generated_namespaces, &namespace, ".")
        {
            say(format!(
                "namespace {namespace} is neither declared in Strada.Core nor the one its module generator gives game code"
            ));
        }
        return problems;
    }

    // typeof(X) names the caller's own type.
    let text = replaced(&claim.text, &regex(r"typeof\([^)]*\)", "gu"), |_, _| {
        "typeof()".to_owned()
    });

    let text = replaced(
        &text,
        &regex(r"\bStrada(?:\.\w+)+(\.\*)?", "gu"),
        |ns, m| {
            let wildcard = m.2[0].is_some();
            let name = ns.strip_suffix(".*").unwrap_or(ns);
            let declared = if wildcard {
                at_or_above(&core.namespaces, name, ".")
            } else {
                core.namespaces.contains(name)
            };
            if !declared && name != "Strada.Core" {
                say(format!("namespace {name} is not declared in Strada.Core"));
            }
            " ".to_owned()
        },
    );

    let text = replaced(&text, &regex(r"\[([A-Z]\w*)(?=\s*[\](])", "gu"), |_, m| {
        let name = group(m, 1);
        let full = if name.ends_with("Attribute") {
            name.to_owned()
        } else {
            format!("{name}Attribute")
        };
        if !core.types.contains_key(&full) && !core.attribute_uses.contains(name) {
            say(format!(
                "[{name}] is not an attribute Strada.Core declares or uses"
            ));
        }
        "[ ".to_owned()
    });

    // A call is written against its name with no space: "Configure(", "Send<T>(".
    let call_re = regex(
        &format!(r"(?:\b([A-Za-z_]\w*)\.)?\b([A-Z]\w*)({GENERIC})?\("),
        "gu",
    );
    let text = replaced(&text, &call_re, |_, m| {
        let (qualifier, name) = (m.2[0].as_deref(), group(m, 2));
        if sb_js::len16(name) == 1 {
            return " ".to_owned(); // O(1)
        }
        let owner = match qualifier {
            Some(q) if q.starts_with(|c: char| c.is_ascii_uppercase()) => Some(q),
            // What ModuleConfig.Configure receives.
            Some("builder") => Some("IModuleBuilder"),
            _ => None,
        };
        if let Some(owner) = owner {
            if !core.types.contains_key(&simple_name(owner)) {
                say(format!(
                    "{owner} is not a Strada.Core type (called as {owner}.{name})"
                ));
            } else if !core.has(owner, name) {
                say(format!("{owner}.{name} does not exist in Strada.Core"));
            }
        } else if !core.types.contains_key(name) && !owned_by(name) {
            say(if owners.is_empty() {
                format!(
                    "{name}() is called but the passage names no Strada.Core type it belongs to"
                )
            } else {
                format!("{name}() is not a member of {}", owners.join(", "))
            });
        }
        format!(" {}(", group(m, 3))
    });

    let text = replaced(
        &text,
        &regex(r"\b([A-Z]\w*)\.([A-Za-z_]\w*)\b", "gu"),
        |whole, m| {
            let (owner, member) = (group(m, 1), group(m, 2));
            if core.types.contains_key(owner) {
                if !core.has(owner, member) {
                    say(format!("{owner}.{member} does not exist in Strada.Core"));
                }
            } else if is_code_shaped(owner)
                && !(core.external.contains(owner) && core.external.contains(member))
            {
                say(format!(
                    "{whole} is neither Strada.Core's nor a BCL/Unity name Core uses"
                ));
            }
            " ".to_owned()
        },
    );

    let text = units(&text);
    for m in matches_of(&text, &regex(r"(?<![.\w-])([A-Z]\w*)\b", "gu")) {
        let name = group(&m, 1);
        if is_type_parameter(name) || (!claim.code && !is_code_shaped(name)) {
            continue;
        }
        if core.types.contains_key(name) || owned_by(name) || core.external.contains(name) {
            continue;
        }
        say(if owners.is_empty() {
            format!("{name} is not a Strada.Core type nor a BCL/Unity name Core uses")
        } else {
            format!(
                "{name} is not a Strada.Core type, not a member of {}, and not a BCL/Unity name Core uses",
                owners.join(", ")
            )
        });
    }
    problems
}

/// `treeClaims`: a directory tree's folders inside a module, and the notes beside its entries.
fn tree_claims(place: &str, tree: &str) -> Vec<Claim> {
    let line_re = regex(r"^((?:[│ ] {3})*)([├└]── )?(.*?)\s*(?:\((.*)\))?\s*$", "u");
    let siblings = regex(r"\s{2,}", "gu");
    let mut claims = Vec::new();
    let mut open: Vec<String> = Vec::new();
    let claim = |text: String, code: bool, module_folder: bool| Claim {
        place: place.to_owned(),
        text,
        code,
        module_folder,
    };
    for line in tree.split('\n') {
        let line = units(line);
        let Some(m) = line_re.clone().exec(&line) else {
            continue;
        };
        let entries = m.group(&line, 3).map(string).unwrap_or_default();
        if entries.is_empty() {
            continue;
        }
        let depth = m.group(&line, 1).map_or(0, <[u16]>::len) / 4
            + usize::from(m.group(&line, 2).is_some());
        let parts = replaced(&entries, &siblings, |_, _| "\n".to_owned());
        for entry in parts.split('\n') {
            let Some(folder) = entry.strip_suffix('/') else {
                continue;
            };
            open.resize(depth + 1, String::new());
            folder.clone_into(&mut open[depth]);
            if open.len() > 3 && open[0] == "Assets" && open[1] == "Modules" {
                claims.push(claim(open[3..].join("/"), true, true));
            }
        }
        if let Some(note) = m.group(&line, 4).map(string).filter(|n| !n.is_empty()) {
            claims.push(claim(note, false, false));
        }
    }
    claims
}

/// `sectionClaims`: each `##`/`###` section's code spans and, where `prose`, its prose.
fn section_claims(source: &str, block: &str, prose: bool) -> Vec<(Vec<Claim>, Vec<String>)> {
    let heading_re = regex(r"^#{2,3} (.*)$", "mu");
    let mut sections: Vec<String> = vec![String::new()];
    for line in block.split_inclusive('\n') {
        let starts = line.starts_with("## ") || line.starts_with("### ");
        if starts && !sections.last().unwrap().is_empty() {
            sections.push(String::new());
        }
        sections.last_mut().unwrap().push_str(line);
    }
    sections
        .iter()
        .map(|section| {
            let all = units(section);
            let heading = heading_re
                .clone()
                .exec(&all)
                .and_then(|m| m.group(&all, 1).map(string))
                .unwrap_or_else(|| "(preamble)".to_owned());
            let place = format!("{source} § {heading}");
            let mut claims = Vec::new();
            let mut spans: Vec<String> = Vec::new();
            // A fenced block in these prompts is a directory tree, not code.
            let body = replaced(
                section,
                &regex(r"```[^\n]*\n([\s\S]*?)```", "gu"),
                |_, m| {
                    claims.extend(tree_claims(&place, group(m, 1)));
                    " ".to_owned()
                },
            );
            let rest = replaced(&body, &regex(r"`([^`]+)`", "gu"), |_, m| {
                let span = group(m, 1);
                let all = units(span);
                // Paths and file globs are not APIs; a namespace with a wildcard is.
                if regex(NAMESPACE_SPAN, "u").test(&all)
                    || !regex(r"[/*]|^\.", "u").test(&all)
                    || span.contains('(')
                {
                    spans.push(span.to_owned());
                }
                " ".to_owned()
            });
            let claim = |text: &str, code: bool| Claim {
                place: place.clone(),
                text: text.to_owned(),
                code,
                module_folder: false,
            };
            claims.extend(spans.iter().map(|span| claim(span, true)));
            if prose {
                claims.extend(
                    rest.split('\n')
                        .filter(|l| !l.trim().is_empty())
                        .map(|l| claim(l, false)),
                );
            }
            let mut texts = vec![heading];
            texts.extend(spans);
            (claims, texts)
        })
        .collect()
}

/// `injectProblems`.
fn inject_problems(injecting: &BTreeSet<String>, place: &str, text: &str) -> Vec<String> {
    let text16 = units(text);
    let say = |what: String| {
        let shown = units(text.trim());
        let shown = string(&shown[..shown.len().min(160)]);
        vec![format!("{place}: {what}  ← {shown:?}")]
    };
    if injecting.is_empty() {
        return if regex(r"\bnewer Core\b", "u").test(&text16) {
            Vec::new()
        } else {
            say(
                "this Core never runs [Inject], and the text does not say only newer Core does"
                    .to_owned(),
            )
        };
    }
    let runs = injecting.iter().cloned().collect::<Vec<_>>().join(", ");
    let mut named: Vec<String> = Vec::new();
    for m in match_all(&text16, &regex(r"\b(Register\w+)", "gu")).unwrap() {
        let name = string(m.group(&text16, 1).unwrap());
        if !named.contains(&name) {
            named.push(name);
        }
    }
    if named.is_empty() {
        return say(format!(
            "names no registration; Core runs [Inject] only for {runs}"
        ));
    }
    let wrong: Vec<String> = named
        .into_iter()
        .filter(|n| !injecting.contains(n))
        .collect();
    if wrong.is_empty() {
        Vec::new()
    } else {
        say(format!(
            "{} never run [Inject]; Core runs it only for {runs}",
            wrong.join(", ")
        ))
    }
}

// ---- small Cores ---------------------------------------------------------------------------

const MODULE_BUILDER: &str = "Runtime/Modules/ModuleBuilder.cs";

const SMALL_CORE: [(&str, &str); 2] = [
    (
        "Runtime/ECS/Systems/SystemBase.cs",
        "namespace Strada.Core.ECS.Systems { public abstract class SystemBase { } }",
    ),
    (
        MODULE_BUILDER,
        r#"namespace Strada.Core.Modules {
  public interface IModuleBuilder { }
  public sealed class ModuleBuilder : IModuleBuilder {
    public IModuleBuilder Register<TInterface, TImplementation>(Lifetime lifetime) where TImplementation : class { return this; }
    public IModuleBuilder RegisterModel<TInterface, TImplementation>() { return Register<TInterface, TImplementation>(Lifetime.Singleton); }
    public IModuleBuilder RegisterController<T>() where T : class
    {
      _builder.RegisterWithMemberInjection(typeof(T), typeof(T), Lifetime.Singleton);
      return this;
    }
  }
}"#,
    ),
];

/// The small Core; with `injection` false, the same Core before it ran member injection.
fn small_core(injection: bool) -> TempDir {
    let dir = TempDir::new().unwrap();
    for (path, source) in SMALL_CORE {
        let source = if injection {
            source.to_owned()
        } else {
            source.replace(
                "_builder.RegisterWithMemberInjection(typeof(T), typeof(T), Lifetime.Singleton);",
                "_builder.Register(typeof(T), typeof(T), Lifetime.Singleton);",
            )
        };
        common::put(&dir.path(), path, &source);
    }
    dir
}

fn core_root() -> Option<String> {
    let given = std::env::var("STRADA_CORE_PATH").ok();
    let given = given.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty());
    given.or_else(|| {
        let sibling = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../Strada.Core");
        [
            sibling.to_string_lossy().into_owned(),
            "/tmp/Strada.Core-ci".to_owned(),
        ]
        .into_iter()
        .find(|p| Path::new(p).join("Runtime").exists())
    })
}

// ---- the checks ----------------------------------------------------------------------------

#[test]
fn what_brain_says_about_when_inject_runs() {
    let project = TempDir::new().unwrap();
    common::put(
        &project.path(),
        "Assets/A.cs",
        "GameBootstrapper.Services?.TryGet(out _a);\nGameBootstrapper.Services?.TryGet(out _b);",
    );
    let locator = assess_framework_bypass(&project.path(), None, None)
        .unwrap()
        .into_iter()
        .find(|f| f.what.contains("service-locator"))
        .map(|f| f.instead)
        .unwrap_or_default();
    let schema = Value::Object(SystemCreateTool.input_schema());
    let described = schema
        .get("properties")
        .and_then(|p| p.get("inject_services"))
        .and_then(|p| p.get("description"))
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy();
    let lines = |place: &'static str, block: &str| -> Vec<(&'static str, String)> {
        block
            .split('\n')
            .filter(|line| line.contains("[Inject]"))
            .map(|line| (place, line.to_owned()))
            .collect()
    };
    let mut texts = lines("STRADA_AGENT_PREAMBLE", STRADA_AGENT_PREAMBLE);
    texts.extend(lines(
        "STRADA_STATIC_FRAMEWORK_KNOWLEDGE",
        STRADA_STATIC_FRAMEWORK_KNOWLEDGE,
    ));
    texts.push(("strada_create_system inject_services", described));
    texts.push(("the service-locator advice", locator));
    assert!(texts.len() >= 4, "{texts:?}");

    let stand_in = small_core(false);
    let root = core_root().unwrap_or_else(|| stand_in.path());
    let injecting = read_surface(&root).member_injecting;
    let problems: Vec<String> = texts
        .iter()
        .flat_map(|(place, text)| inject_problems(&injecting, place, text))
        .collect();
    assert!(
        problems.is_empty(),
        "says [Inject] runs where Strada.Core does not run it:\n{}",
        problems.join("\n")
    );
}

#[test]
fn holds_inject_claims_to_the_registrations_whose_body_runs_it() {
    let one = |injecting: &BTreeSet<String>, text: &str, part: &str| {
        let problems = inject_problems(injecting, "t", text);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains(part), "{problems:?}");
    };
    let newer = "`[Inject]` runs only in newer Core builds, for `RegisterController<T>()`";
    let none: [String; 0] = [];

    let core = small_core(true);
    let injecting = read_surface(&core.path()).member_injecting;
    assert_eq!(injecting.iter().collect::<Vec<_>>(), ["RegisterController"]);
    assert_eq!(inject_problems(&injecting, "t", newer), none);
    one(
        &injecting,
        "`[Inject]` runs only in newer Core builds, for types registered through `IModuleBuilder`",
        "names no registration; Core runs [Inject] only for RegisterController",
    );
    one(
        &injecting,
        "`[Inject]` runs for `RegisterController<T>()` and `RegisterModel<TInterface, TImpl>()`",
        "RegisterModel never run [Inject]",
    );

    let core = small_core(false);
    let injecting = read_surface(&core.path()).member_injecting;
    assert!(injecting.is_empty(), "{injecting:?}");
    assert_eq!(inject_problems(&injecting, "t", newer), none);
    one(
        &injecting,
        "`[Inject]` runs for `RegisterController<T>()`",
        "this Core never runs [Inject]",
    );
}

#[test]
fn the_core_extractor_skips_the_root_tests_and_tools_trees() {
    let dir = TempDir::new().unwrap();
    for (path, source) in [
        (
            "Runtime/Bus/Relay.cs",
            "namespace Strada.Core.Bus { public sealed class Relay { } }",
        ),
        (
            "Editor/Tools/LayoutTool.cs",
            "namespace Strada.Core.Editor { public class LayoutTool { } }",
        ),
        (
            "Tests/Runtime/RelayTests.cs",
            "namespace Strada.Core.Tests { public class RelayTests { } }",
        ),
        (
            "Tools/bench~/Fixtures.cs",
            "namespace Bench { public sealed class T1 { } public sealed class ForeignContainer { } }",
        ),
    ] {
        common::put(&dir.path(), path, source);
    }
    let extractor = CSharpFrameworkExtractor::new(dir.path(), core_package_config(), "local");
    let snapshot = sb_rt::run(async move { extractor.extract().await })
        .unwrap()
        .unwrap();
    let mut names: Vec<String> = snapshot
        .classes
        .iter()
        .map(|c| JsString::to_string_lossy(&c.name))
        .collect();
    names.sort();
    assert_eq!(names, ["LayoutTool", "Relay"]);
}

// ---- the framework block, the seeds and the playback ---------------------------------------------

/// What the checks below read of a Core, for a machine with no checkout: `SMALL_CORE`, the module
/// generator's defaults, a job system, and declarations of what the texts name.
const NAMED_BY_THE_TEXTS: &[(&str, &str)] = &[
    (
        "Editor/ModuleGenerator/ModuleLayout.cs",
        r#"namespace Strada.Core.Editor.ModuleGenerator {
  public class FolderEntry { public string Path; }
  public static class ModuleLayout {
    public static FolderEntry[] DefaultEntries() => new[] {
      new FolderEntry { Path = "Scripts" },
      new FolderEntry { Path = "Scripts/Interfaces" },
      new FolderEntry { Path = "Scripts/Services" },
      new FolderEntry { Path = "Scripts/Systems" },
      new FolderEntry { Path = "Scripts/Components" },
      new FolderEntry { Path = "Scripts/Data" },
      new FolderEntry { Path = "Scripts/Data/UnityObjects" },
      new FolderEntry { Path = "Scripts/Data/ValueObjects" },
      new FolderEntry { Path = "Scripts/Editor" },
      new FolderEntry { Path = "Tests" },
      new FolderEntry { Path = "Tests/Runtime" },
      new FolderEntry { Path = "Tests/Editor" },
      new FolderEntry { Path = "Art" },
      new FolderEntry { Path = "Art/Models" },
      new FolderEntry { Path = "Art/Textures" },
      new FolderEntry { Path = "Art/Materials" },
      new FolderEntry { Path = "Art/Prefabs" },
      new FolderEntry { Path = "Prefabs" },
      new FolderEntry { Path = "Resources" },
      new FolderEntry { Path = "Scriptables" },
      new FolderEntry { Path = "Settings" }
    };
  }
}"#,
    ),
    (
        "Runtime/Modules/Named.cs",
        "namespace Strada.Core.Modules {
  public abstract class ModuleConfig : ScriptableObject {
    public int Priority; public object Systems; public object Services; public object Dependencies;
    public void Install(IModuleBuilder builder) { } protected void Configure(IModuleBuilder builder) { }
    public void Initialize(IServiceLocator services) { } public void Shutdown() { }
  }
  public partial interface IModuleBuilder {
    void RegisterService<TInterface, TImpl>(); void RegisterController<T>(); void RegisterModel<TInterface, TImpl>();
    void RegisterInstance<T>(T instance); void Register<TInterface, TImpl>(Lifetime lifetime);
  }
  public class StradaSystemAttribute : System.Attribute { }
  public class ExecutionOrderAttribute : System.Attribute { }
  public class UpdatePhaseAttribute : System.Attribute { }
  public class RunBeforeAttribute : System.Attribute { }
  public class RunAfterAttribute : System.Attribute { }
  public class RequiresSystemAttribute : System.Attribute { }
  public enum UpdatePhase { Initialization, Update, LateUpdate, FixedUpdate }
}",
    ),
    (
        "Runtime/DI/Named.cs",
        "namespace Strada.Core.DI {
  public enum Lifetime { Singleton, Transient, Scoped }
  public class ContainerBuilder { public Container Build() { return null; } }
  public class Container { public T Resolve<T>() { Interlocked.CompareExchange(ref _slot, null, null); return default; } }
  public interface IServiceLocator { T Get<T>(); }
  public class TypeId<T> { }
  public class DirectFactory<T> { }
}
namespace Strada.Core.DI.Attributes {
  public class InjectAttribute : System.Attribute { }
  public class AutoRegisterAttribute : System.Attribute { }
  public class AutoRegisterSingletonAttribute : System.Attribute { }
  public class AutoRegisterTransientAttribute : System.Attribute { }
  public class AutoRegisterScopedAttribute : System.Attribute { }
}
namespace Strada.SourceGeneration { public class Generator { } }",
    ),
    (
        "Runtime/ECS/Named.cs",
        "namespace Strada.Core.ECS {
  public class EntityManager { public NativeArray<int> Versions; }
  public class ComponentStore { } public class SparseSet<T> { }
  public interface IComponentStorage { } public interface IComponent { } public interface IJobComponent { }
  public class EntityCommandBuffer { }
  public class QueryBuilder {
    public void ForEach<T1, T2>(object action) { } public FilteredQueryBuilder Filter<T>() { return null; }
    public EntityQuery<T1, T2> Select<T1, T2>() { return null; }
  }
  public class FilteredQueryBuilder {
    public FilteredQueryBuilder Also<T>() { return this; } public FilteredQueryBuilder None<T>() { return this; }
    public void ForEach(object action) { }
  }
  public class EntityQuery<T1, T2> { }
}
namespace Strada.Core.ECS.Systems {
  public partial class SystemBase {
    public EntityManager EntityManager; public EventBus EventBus;
    protected virtual void OnInitialize() { } protected virtual void OnUpdate(float deltaTime) { } protected virtual void OnDispose() { }
    protected virtual void OnUpdateEntity() { }
    public QueryBuilder Query() { return null; } public void ForEach<T1, T2>(object action) { }
  }
  public class SystemBase<T1> : SystemBase { } public class SystemBase<T1, T8> : SystemBase { }
  public class BurstSystem<TJob, T1> : SystemBase { }
  public partial class JobSystemBase { public EntityCommandBuffer CommandBuffer; }
  public class SystemRunner { }
}",
    ),
    (
        "Runtime/Patterns/Named.cs",
        "namespace Strada.Core.Patterns {
  public class Model { } public class View : MonoBehaviour { } public class Controller<TModel> { }
  public class TickableController { public void Tick(float deltaTime) { } }
  public class FullTickController { public void Tick(float deltaTime) { } public void FixedTick() { } public void LateTick() { } }
  public class Service { } public class TickableService { public void Tick(float deltaTime) { } }
  public class ReactiveProperty<T> {
    public object Select() { return null; } public object Where() { return null; } public object CombineLatest() { return null; }
    public object Throttle() { return null; } public object DistinctUntilChanged() { return null; }
  }
  public class MappedProperty<TIn, TOut> { } public class FilteredProperty<T> { }
  public class CombinedProperty<T1, T2, TOut> { } public class ThrottledProperty<T> { }
}
namespace Strada.Core.Sync {
  public class EntityMediator<TView> { public void SyncBindings() { } public void PushBindings() { } public void OnComponentChanged<T>() { } }
  public class ComponentBinding<TComponent, TProperty> { } public class AutoSyncBinding<T> { }
  public struct ComponentChanged<T> { }
}",
    ),
    (
        "Runtime/Communication/Named.cs",
        "namespace Strada.Core.Communication {
  public interface IEventBus { }
  public class EventBus : IEventBus {
    public void Publish<T>() { } public void Subscribe<T>() { } public void Send<T>() { } public void RegisterSignalHandler<T>() { }
    public TResult Query<TQuery, TResult>() { return default; } public void RegisterQueryHandler<TQuery, TResult>() { }
    public ValueTask SendAsync<T>(CancellationToken token) { return default; } public ValueTask QueryAsync<TQuery, TResult>() { return default; }
    public void RegisterAsyncSignalHandler<T>() { } public void RegisterAsyncQueryHandler<TQuery, TResult>() { }
  }
  public interface IQuery<TResult> { } public interface IAsyncQuery<TResult> { } public class SubscriptionToken { }
  public class SignalSequence { public void Then(object signal) { } public void ThenIf(object predicate, object signal) { } public void Execute() { } }
}",
    ),
    (
        "Runtime/Services/Named.cs",
        "namespace Strada.Core.Pooling {
  public class ObjectPool<T> { public T Spawn() { return default; } public void Despawn() { } public void Prewarm(int count) { } }
  public interface IPoolable { void OnSpawn(); void OnDespawn(); }
  public class PoolRegistry {
    public object GetOrCreate<T>() { return null; } public object Get<T>() { return null; } public T Spawn<T>() { return default; }
    public void Despawn() { } public void Clear() { }
  }
}
namespace Strada.Core.Logging {
  public static class StradaLog { public static void Log(string m, LogModule module) { } public static void LogWarning() { } public static void LogError() { } }
  public enum LogModule { General, Core, ECS, DI, Modules, Sync, Bootstrap, Editor }
  public class StradaLogSettings { public int MaxLogEntries; }
}
namespace Strada.Core.Data {
  public class ConfigDatabase { public T Get<T>() { return default; } public object GetByGuid() { return null; } }
  public class ConfigData { } public class AssetRegistry : ScriptableObject { } public class RuntimeAssetDatabase { }
}
namespace Strada.Core.Bootstrap {
  [DefaultExecutionOrder(-1000)]
  public class GameBootstrapper : MonoBehaviour {
    public static object Container; public static object Services; public static object World; public static object Systems;
  }
  public struct Layout { [StructLayout(LayoutKind.Sequential)] public int X; }
}",
    ),
    (
        "Editor/Named.cs",
        "namespace Strada.Core.Editor {
  public class ArchitectureValidator { } public class HotReloadManager { } public class SystemProfiler { } public class BenchmarkRunner { }
}",
    ),
    (
        "Editor/ModuleGenerator/ModuleDefinition.cs",
        r#"namespace Strada.Core.Editor.ModuleGenerator { public class ModuleDefinition { public string Namespace = "Game.Modules"; } }"#,
    ),
    (
        "Runtime/ECS/Systems/JobSystemBase.cs",
        "namespace Strada.Core.ECS.Systems {
  public abstract class JobSystemBase : SystemBase {
    protected sealed override void OnUpdate(float deltaTime)
    {
      _lastJobHandle.Complete();
      if (_commandBufferCreated) { _commandBuffer.Playback(EntityManager); }
      _lastJobHandle = OnSchedule(deltaTime, _lastJobHandle);
    }
    protected abstract JobHandle OnSchedule(float deltaTime, JobHandle dependency);
  }
}",
    ),
];

/// The small Core that declares what the texts name, beside a test suite and a build tool.
fn named_core() -> TempDir {
    let dir = small_core(true);
    for (path, source) in NAMED_BY_THE_TEXTS {
        common::put(&dir.path(), path, source);
    }
    for (path, source) in [
        (
            "Tests/Runtime/BusTests.cs",
            "namespace Strada.Core.Tests { public class BusTests { } }",
        ),
        (
            "Tools/bench~/Fixtures.cs",
            "namespace Bench { public sealed class T1 { } public sealed class ForeignContainer { } }",
        ),
    ] {
        common::put(&dir.path(), path, source);
    }
    dir
}

/// The checkout, or else the stand-in.
fn whole_core() -> Surface {
    match core_root() {
        Some(root) => read_surface(&root),
        None => read_surface(&named_core().path()),
    }
}

fn assert_none(problems: &[String]) {
    assert!(
        problems.is_empty(),
        "names Strada.Core does not have:\n{}",
        problems.join("\n")
    );
}

#[test]
fn reads_cores_api_not_its_test_suites_or_build_tools() {
    let core = whole_core();
    assert!(core.files.iter().any(|f| f.starts_with("Runtime/")));
    assert!(core.types.contains_key("EventBus"));
    let outside = |f: &&String| f.starts_with("Tests/") || f.starts_with("Tools/");
    assert_eq!(core.files.iter().find(outside), None);
    // The table the preamble's directory tree is held to.
    assert!(!core.module_folders.is_empty());
}

#[test]
fn the_static_framework_block_and_the_code_conventions() {
    let core = whole_core();
    let mut problems = Vec::new();
    // The framework block describes the API, so its prose is held to Core too; the preamble's
    // prose is conduct, only its code spans name APIs.
    for (source, block, prose) in [
        (
            "STRADA_STATIC_FRAMEWORK_KNOWLEDGE",
            STRADA_STATIC_FRAMEWORK_KNOWLEDGE,
            true,
        ),
        ("STRADA_AGENT_PREAMBLE", STRADA_AGENT_PREAMBLE, false),
    ] {
        for (claims, texts) in section_claims(source, block, prose) {
            let owners = owners_in(&core, &texts);
            for claim in claims {
                problems.extend(problems_in(&core, &claim, &owners));
            }
        }
    }
    assert_none(&problems);
}

#[test]
fn the_learning_seeds() {
    let core = whole_core();
    let rejected = regex(r",?\s+(?:not|instead of)\s+", "u");
    let mut problems = Vec::new();
    for seed in STRADA_SEEDS {
        // The recommendation; what follows "not" names the alternatives it rejects.
        let all = units(seed.description);
        let end = rejected
            .clone()
            .exec(&all)
            .and_then(|m| m.get(0))
            .map_or(all.len(), |(start, _)| start);
        let text = string(&all[..end]);
        let owners = owners_in(&core, std::slice::from_ref(&text));
        let claim = Claim {
            place: format!("seed {}", seed.pattern),
            text,
            code: false,
            module_folder: false,
        };
        problems.extend(problems_in(&core, &claim, &owners));
    }
    assert_none(&problems);
}

#[test]
fn when_the_framework_block_says_an_entity_command_buffer_plays_back() {
    let core = whole_core();
    let playback = core
        .command_buffer_playback
        .expect("JobSystemBase.OnUpdate neither plays back nor schedules");
    let line = STRADA_STATIC_FRAMEWORK_KNOWLEDGE
        .split('\n')
        .find(|l| l.contains("`EntityCommandBuffer`"))
        .unwrap_or_default();
    // A structural change recorded this frame is not visible later in it.
    assert_eq!(
        regex(r"\bnext update\b", "u").test(&units(line)),
        playback == "next update",
        "Core plays back in the {playback}: {line}"
    );
}

// ---- what the checks read in a prompt block ------------------------------------------------------

/// What the checks report for a prompt block read against `core`; each must hold its part.
fn assert_problems(core: &Surface, block: &str, parts: &[&str]) {
    let mut problems = Vec::new();
    for (claims, texts) in section_claims("block", block, false) {
        let owners = owners_in(core, &texts);
        for claim in claims {
            problems.extend(problems_in(core, &claim, &owners));
        }
    }
    assert_eq!(problems.len(), parts.len(), "{problems:?}");
    for (problem, part) in problems.iter().zip(parts) {
        assert!(problem.contains(part), "{problem}");
    }
}

#[test]
fn holds_a_namespace_with_a_wildcard_to_the_namespaces_core_declares() {
    let core = read_surface(&named_core().path());
    let framework = "- Namespace: `Strada.Core.*` for framework";
    assert_problems(&core, framework, &[]);
    assert_problems(
        &core,
        &format!("{framework}, `YourGame.*` for game code"),
        &["namespace YourGame is neither declared"],
    );
    assert_problems(
        &core,
        "- `Strada.Kernel.*`",
        &["namespace Strada.Kernel is neither declared"],
    );
}

#[test]
fn accepts_the_namespace_cores_module_generator_gives_game_code_and_no_other() {
    let core = read_surface(&named_core().path());
    assert_problems(&core, "- game code: `Game.Modules.<name>`", &[]);
    assert_problems(
        &core,
        "- game code: `Studio.Modules.<name>`",
        &["namespace Studio.Modules is neither declared"],
    );
}

#[test]
fn holds_a_module_trees_folders_to_cores_module_layout_and_its_notes_to_cores_types() {
    let core = read_surface(&named_core().path());
    let tree = |module: &str| {
        format!("### Layout\n```\nAssets/\n└── Modules/\n    └── CombatModule/\n{module}\n```")
    };
    let held = "        ├── Scripts/
        │   └── Systems/
        │       └── DamageSystem.cs        (SystemBase)
        └── Tests/                         (own assemblies)
            └── Runtime/";
    assert_problems(&core, &tree(held), &[]);
    let drifted = "        └── Scripts/
            ├── Commands/
            └── Systems/                   (SystemTicker)";
    assert_problems(
        &core,
        &tree(drifted),
        &[
            "module layout has no Scripts/Commands/ folder",
            "SystemTicker is not a Strada.Core type",
        ],
    );
}

#[test]
fn reads_when_a_job_system_plays_back_its_command_buffer_from_the_order_of_its_update() {
    let dir = named_core();
    let playback = || read_surface(&dir.path()).command_buffer_playback;
    assert_eq!(playback(), Some("next update"));
    let path = "Runtime/ECS/Systems/JobSystemBase.cs";
    let (_, source) = NAMED_BY_THE_TEXTS.iter().find(|(p, _)| *p == path).unwrap();
    let first = "      if (_commandBufferCreated) { _commandBuffer.Playback(EntityManager); }
      _lastJobHandle = OnSchedule(deltaTime, _lastJobHandle);";
    assert!(source.contains(first));
    let schedule_first = source.replace(
        first,
        "      _lastJobHandle = OnSchedule(deltaTime, _lastJobHandle);
      _lastJobHandle.Complete(); _commandBuffer.Playback(EntityManager);",
    );
    common::put(&dir.path(), path, &schedule_first);
    assert_eq!(playback(), Some("same update"));
}
