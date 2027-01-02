//! The core-fidelity census: Strada.Core patterns in the game's own C#. It is text processing,
//! in UTF-16 units.

use std::collections::{HashMap, HashSet};

use sb_js::json::{Object, Value};
use sb_js::jsre::{self, RegExp};
use sb_js::{JsString, locale_compare};

use super::js::{ScoreError, exec, group, lossy, match_all, regex, sort_strings, units};

/// Same exclusions as the core-fidelity census, plus the system's own acceptance tests.
pub const NON_GAME_DIRS: [&str; 6] = [
    "Tests",
    "Test",
    "Editor",
    "Strada.Generated",
    "Plugins",
    "StradaAcceptance",
];
pub const REGISTRATION_EXCLUDED_DIRS: [&str; 4] = ["Tests", "Test", "Editor", "StradaAcceptance"];
pub const SKIP_DIRS: [&str; 8] = [
    "Library",
    "Temp",
    "Logs",
    "obj",
    "UserSettings",
    ".git",
    "node_modules",
    ".strada",
];
/// `FRAMEWORK_DIR`.
const FRAMEWORK_DIR: &str = r"^(?:Strada\.(Core|Modules|MCP)|com\.strada\.(core|modules|mcp))$";

const SYSTEM_RE: &str = r"\bclass\s+([A-Za-z_]\w*)(?:\s*<[^>{]*>)?\s*:\s*(?:[\w.]+\.)?(?:SystemBase|JobSystemBase|BurstSystem)\b";
const SERVICE_RE: &str = r"\bclass\s+([A-Za-z_]\w*)(?:\s*<[^>{]*>)?\s*:\s*(?:[\w.]+\.)?(?:Service|TickableService|FixedTickableService|OrderedService)\b";
const MODULE_CONFIG_RE: &str = r"\bclass\s+([A-Za-z_]\w*)\s*:\s*(?:[\w.]+\.)?ModuleConfig\b";
const TYPE_DECL_RE: &str = r"\b(?:class|struct|interface|enum)\s+([A-Za-z_]\w*)";
const FIND_OBJECT_RE: &str = r"\b(?:FindObjectOfType|FindFirstObjectByType|FindAnyObjectByType|FindObjectsOfType|FindObjectsByType|GameObject\s*\.\s*(?:FindGameObjectsWithTag|FindGameObjectWithTag|FindWithTag|Find))\b";
const NEW_SERVICE_RE: &str = r"\bnew\s+(?:[\w.]+\.)?([A-Za-z_]\w*Service)\s*\(";
const REGISTER_CALL_RE: &str = r"\bRegister\w*\s*(?:<([^;(){}]*)>)?\s*\(([^;]*)";
const HAND_ROLLED_SCREEN_RE: &str =
    r"^I?\w*Screen(?:Manager|Service|Navigator|Router|Switcher|Stack|Controller)$";
/// An assignment, not a comparison: what the game asks the player loop for.
const TARGET_FRAME_RATE_RE: &str =
    r"\bApplication\s*\.\s*targetFrameRate\s*=(?!=)\s*([^;{}]+?)\s*;";
/// A named whole number the assignment can use instead of a literal.
const INT_CONSTANT_RE: &str =
    r"\b(?:const|static\s+readonly)\s+int\s+([A-Za-z_]\w*)\s*=\s*(-?\d+)\s*;";

/// `frameworkKind`: which framework a folder of this name holds.
pub fn framework_kind(name: &str) -> Result<Option<String>, ScoreError> {
    let mut re = regex(FRAMEWORK_DIR, "i")?;
    let name = units(name);
    Ok(exec(&mut re, &name)?.and_then(|m| {
        let kind = m.group(&name, 1).or_else(|| m.group(&name, 2))?;
        Some(sb_js::to_lower_case(&lossy(kind)))
    }))
}

/// `reportPath`: a printed path in one spelling, slashes forward.
#[must_use]
pub fn report_path(p: &str) -> String {
    p.replace('\\', "/")
}

/// Whether a path under Assets sits in a framework copy.
pub fn in_framework_copy(assets_rel: &str) -> Result<bool, ScoreError> {
    let path = report_path(assets_rel);
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for dir in parts {
        if framework_kind(dir)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `walkFiles`: the files under `root`, links left alone, sorted.
#[must_use]
pub fn walk_files(root: &str, skip: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = sb_js::dir::read_dir_sorted(&dir) else {
            continue;
        };
        for e in entries {
            let p = sb_js::path::join(&[&dir, &e.name]);
            match e.kind {
                sb_js::dir::Kind::Directory => {
                    if !skip.contains(&e.name.as_str()) {
                        stack.push(p);
                    }
                }
                sb_js::dir::Kind::File => out.push(p),
                _ => {}
            }
        }
    }
    out.sort_by(|a, b| sb_js::cmp16(a, b));
    out
}

/// `readFileSync(path, "utf8")`, with a limit the first that many bytes; `None` when it fails.
#[must_use]
pub fn read_text(path: &str, limit: Option<u64>) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(sb_js::path::named(path)).ok()?;
    let mut out = Vec::new();
    file.take(limit.unwrap_or(u64::MAX))
        .read_to_end(&mut out)
        .ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// `stripCSharp` over UTF-16 units.
#[must_use]
pub fn strip_csharp_units(src: &[u16]) -> Vec<u16> {
    const SLASH: u16 = b'/' as u16;
    const STAR: u16 = b'*' as u16;
    const AT: u16 = b'@' as u16;
    const DOLLAR: u16 = b'$' as u16;
    const QUOTE: u16 = b'"' as u16;
    const TICK: u16 = b'\'' as u16;
    const BACK: u16 = b'\\' as u16;
    const NEWLINE: u16 = b'\n' as u16;
    let mut out = Vec::new();
    let mut i = 0;
    let n = src.len();
    let at = |i: usize| src.get(i).copied();
    while i < n {
        let c = at(i);
        let d = at(i + 1);
        if c == Some(SLASH) && d == Some(SLASH) {
            while i < n && at(i) != Some(NEWLINE) {
                i += 1;
            }
            continue;
        }
        if c == Some(SLASH) && d == Some(STAR) {
            let end = (i + 2..n).find(|&j| at(j) == Some(STAR) && at(j + 1) == Some(SLASH));
            let stop = end.map_or(n, |end| end + 2);
            out.extend(
                src.get(i..stop)
                    .unwrap_or_default()
                    .iter()
                    .filter(|&&u| u == NEWLINE),
            );
            i = stop;
            continue;
        }
        let short = c == Some(AT) && d == Some(QUOTE);
        let both = (c == Some(DOLLAR) && d == Some(AT)) || (c == Some(AT) && d == Some(DOLLAR));
        if short || (both && at(i + 2) == Some(QUOTE)) {
            i += if short { 2 } else { 3 };
            while i < n {
                if at(i) == Some(QUOTE) && at(i + 1) == Some(QUOTE) {
                    i += 2;
                } else if at(i) == Some(QUOTE) {
                    break;
                } else {
                    i += 1;
                }
            }
            i += 1;
            out.extend([QUOTE, QUOTE]);
            continue;
        }
        if c == Some(QUOTE) || (c == Some(DOLLAR) && d == Some(QUOTE)) {
            i += if c == Some(DOLLAR) { 2 } else { 1 };
            while i < n && at(i) != Some(QUOTE) && at(i) != Some(NEWLINE) {
                i += if at(i) == Some(BACK) { 2 } else { 1 };
            }
            i += 1;
            out.extend([QUOTE, QUOTE]);
            continue;
        }
        if c == Some(TICK) {
            let mut j = i + 1;
            while j < n && j - i < 12 && at(j) != Some(TICK) && at(j) != Some(NEWLINE) {
                j += if at(j) == Some(BACK) { 2 } else { 1 };
            }
            if at(j) == Some(TICK) {
                out.extend([TICK, TICK]);
                i = j + 1;
                continue;
            }
        }
        out.extend(c);
        i += 1;
    }
    out
}

/// `stripCSharp`: comments removed and string and char literals emptied.
#[must_use]
pub fn strip_csharp(src: &JsString) -> JsString {
    JsString::from_units(strip_csharp_units(src.units()))
}

/// The text between the brace at or after `from` and its match.
fn block_after(src: &[u16], from: usize) -> Option<&[u16]> {
    let open = from
        + src
            .get(from..)?
            .iter()
            .position(|&u| u == u16::from(b'{'))?;
    let mut depth = 0_i64;
    for (i, &u) in src.iter().enumerate().skip(open) {
        if u == u16::from(b'{') {
            depth += 1;
        } else if u == u16::from(b'}') {
            depth -= 1;
            if depth == 0 {
                return src.get(open + 1..i);
            }
        }
    }
    src.get(open + 1..)
}

/// The declaration text in front of a `class` keyword: modifiers and attributes.
fn declaration_prefix(src: &[u16], class_index: usize) -> &[u16] {
    let mut start = class_index;
    let mut depth = 0_i64;
    while start > 0 {
        let ch = src.get(start - 1).copied().unwrap_or_default();
        if ch == u16::from(b']') {
            depth += 1;
        } else if ch == u16::from(b'[') {
            depth -= 1;
        } else if depth == 0 && [b';', b'{', b'}'].iter().any(|&b| ch == u16::from(b)) {
            break;
        }
        start -= 1;
    }
    src.get(start..class_index).unwrap_or_default()
}

/// The number an `Application.targetFrameRate` assignment sets: a literal, or a constant the
/// game declares with one value only.
fn frame_rate_value(
    expr: &[u16],
    constants: &HashMap<String, Vec<f64>>,
) -> Result<Option<f64>, ScoreError> {
    let mut parens = regex(r"^\(\s*|\s*\)$", "g")?;
    let replaced = jsre::try_replace(expr, &mut parens, &[])?;
    let e = units(sb_js::trim(&lossy(&replaced)));
    if exec(&mut regex(r"^-?\d+$", "")?, &e)?.is_some() {
        return Ok(Some(sb_js::number::to_number(&lossy(&e))));
    }
    let mut named = regex(r"^(?:[A-Za-z_]\w*\s*\.\s*)*([A-Za-z_]\w*)$", "")?;
    let values = exec(&mut named, &e)?
        .map(|m| lossy(&group(&m, &e, 1).into_units()))
        .and_then(|name| constants.get(&name));
    Ok(match values.map(Vec::as_slice) {
        Some([value]) => Some(*value),
        _ => None,
    })
}

fn module_of(assets_rel: &str) -> String {
    let path = report_path(assets_rel);
    let parts: Vec<&str> = path.split('/').collect();
    let part = match parts.as_slice() {
        ["Modules", name, _, ..] => name,
        _ => parts.first().unwrap_or(&""),
    };
    (*part).to_owned()
}

const GUID_LINE: &str = r"^guid:\s*([0-9a-f]{32})";

/// The guid of a file's `.meta`.
pub fn guid_of_meta(path: &str) -> Result<Option<String>, ScoreError> {
    let Some(text) = read_text(&format!("{path}.meta"), Some(600)) else {
        return Ok(None);
    };
    let text = units(&text);
    let mut re = regex(GUID_LINE, "m")?;
    Ok(exec(&mut re, &text)?.map(|m| lossy(group(&m, &text, 1).units())))
}

/// A named thing and the game file that declares it.
#[derive(Clone, Debug)]
pub struct Declared {
    pub name: String,
    pub file: String,
}

#[derive(Clone, Debug)]
pub struct System {
    pub name: String,
    pub file: String,
    pub has_on_update: bool,
    pub empty_on_update: bool,
}

#[derive(Clone, Debug)]
pub struct Duplicate {
    pub name: String,
    pub modules: Vec<JsString>,
}

#[derive(Clone, Debug)]
pub struct FrameRate {
    pub file: String,
    pub expr: JsString,
    pub value: Option<f64>,
}

impl FrameRate {
    #[must_use]
    pub fn json(&self) -> Value {
        let mut out = Object::new();
        out.insert("file", self.file.as_str());
        out.insert("expr", self.expr.clone());
        out.insert("value", self.value.map_or(Value::Null, Value::Number));
        Value::Object(out)
    }
}

/// What `scanGameCode` answers.
#[derive(Clone, Debug, Default)]
pub struct Code {
    pub game_files: usize,
    pub without_core: usize,
    pub duplicates: Vec<Duplicate>,
    pub systems: Vec<System>,
    pub empty_on_update: Vec<System>,
    pub services: Vec<Declared>,
    pub unregistered_services: Vec<Declared>,
    pub module_configs: Vec<Declared>,
    /// File and number of calls.
    pub find_object: Vec<(String, usize)>,
    /// File and type.
    pub new_service: Vec<(String, String)>,
    pub reflection_bootstrap: Vec<String>,
    pub modules_refs: Vec<String>,
    pub screen_types: Vec<JsString>,
    pub target_frame_rates: Vec<FrameRate>,
}

struct GameFile {
    rel: String,
    module: String,
    src: Vec<u16>,
}

/// The name a match captured; every capture of a name here is ASCII.
fn captured(m: &jsre::Match, src: &[u16], i: usize) -> String {
    lossy(group(m, src, i).units())
}

pub fn scan_game_code(assets: &str) -> Result<Code, ScoreError> {
    let files: Vec<String> = walk_files(assets, &SKIP_DIRS)
        .into_iter()
        .filter(|f| f.ends_with(".cs"))
        .collect();
    let mut code = Code::default();
    let mut game = Vec::new();
    let mut registered: HashSet<String> = HashSet::new();
    let mut auto_registered: HashSet<String> = HashSet::new();
    let register_call = regex(REGISTER_CALL_RE, "g")?;
    let identifier = regex(r"[A-Za-z_]\w*", "g")?;
    let constructed = regex(r"\b(?:typeof\s*\(|new\s+)\s*([\w.]+)", "g")?;
    for file in &files {
        let rel = report_path(&sb_js::path::relative(assets, file, super::sqlite_ro::cwd));
        if in_framework_copy(&rel)? {
            continue;
        }
        let mut dirs: Vec<String> = rel.split('/').map(str::to_owned).collect();
        dirs.pop();
        let Some(raw) = read_text(file, None) else {
            continue;
        };
        let src = strip_csharp_units(&units(&raw));
        if !dirs
            .iter()
            .any(|d| REGISTRATION_EXCLUDED_DIRS.contains(&d.as_str()))
        {
            for m in match_all(&register_call, &src)? {
                let generics = group(&m, &src, 1).into_units();
                for id in match_all(&identifier, &generics)? {
                    registered.insert(captured(&id, &generics, 0));
                }
                let args = group(&m, &src, 2).into_units();
                for t in match_all(&constructed, &args)? {
                    let name = captured(&t, &args, 1);
                    registered.insert(name.rsplit('.').next().unwrap_or_default().to_owned());
                }
            }
        }
        if dirs.iter().any(|d| NON_GAME_DIRS.contains(&d.as_str())) {
            continue;
        }
        game.push(GameFile {
            module: module_of(&rel),
            rel,
            src,
        });
    }

    // Insertion-ordered: the names, then the modules each was seen in.
    let mut type_names: Vec<(String, Vec<String>)> = Vec::new();
    let mut type_index: HashMap<String, usize> = HashMap::new();
    let mut screen_types: Vec<String> = Vec::new();
    let mut frame_rates: Vec<(String, JsString)> = Vec::new();
    let mut int_constants: HashMap<String, Vec<f64>> = HashMap::new();

    let core = regex(r"\bStrada\.Core\b", "")?;
    let modules = regex(r"\bStrada\.Modules\b", "")?;
    let frame_rate = regex(TARGET_FRAME_RATE_RE, "g")?;
    let int_constant = regex(INT_CONSTANT_RE, "g")?;
    let init_method = regex(r"\[\s*RuntimeInitializeOnLoadMethod\b", "")?;
    let bootstrapper = regex(r"\bGameBootstrapper\b", "")?;
    let reflection = regex(r"\bBindingFlags\b|\.\s*GetField\s*\(", "")?;
    let type_decl = regex(TYPE_DECL_RE, "g")?;
    let hand_rolled = regex(HAND_ROLLED_SCREEN_RE, "")?;
    let system = regex(SYSTEM_RE, "g")?;
    let on_update = regex(r"\bvoid\s+OnUpdate\s*\([^)]*\)\s*\{", "")?;
    let service = regex(SERVICE_RE, "g")?;
    let abstract_word = regex(r"\babstract\b", "")?;
    let auto_register = regex(r"\[\s*(?:[\w.]+\.)?AutoRegister\w*", "")?;
    let module_config = regex(MODULE_CONFIG_RE, "g")?;
    let find_object = regex(FIND_OBJECT_RE, "g")?;
    let new_service = regex(NEW_SERVICE_RE, "g")?;
    let test = |re: &RegExp, text: &[u16]| -> Result<bool, ScoreError> {
        Ok(exec(&mut re.clone(), text)?.is_some())
    };
    let spaces = units(" ");

    for f in &game {
        let (src, rel) = (f.src.as_slice(), &f.rel);
        if !test(&core, src)? {
            code.without_core += 1;
        }
        if test(&modules, src)? {
            code.modules_refs.push(rel.clone());
        }
        for m in match_all(&frame_rate, src)? {
            let expr = group(&m, src, 1).into_units();
            let mut gaps = regex(r"\s+", "g")?;
            let printed = jsre::try_replace(&expr, &mut gaps, &spaces)?;
            frame_rates.push((rel.clone(), JsString::from_units(printed)));
        }
        for m in match_all(&int_constant, src)? {
            let set = int_constants.entry(captured(&m, src, 1)).or_default();
            let value = sb_js::number::to_number(&captured(&m, src, 2));
            if !set.contains(&value) {
                set.push(value);
            }
        }
        // The bootstrap bypass: a static entry point that reaches into GameBootstrapper by
        // reflection.
        if test(&init_method, src)? && test(&bootstrapper, src)? && test(&reflection, src)? {
            code.reflection_bootstrap.push(rel.clone());
        }
        for m in match_all(&type_decl, src)? {
            let name = captured(&m, src, 1);
            // `where T : class` followed by another constraint clause.
            if name == "where" || name == "new" {
                continue;
            }
            let i = *type_index.entry(name.clone()).or_insert_with(|| {
                type_names.push((name.clone(), Vec::new()));
                type_names.len() - 1
            });
            if let Some((_, mods)) = type_names.get_mut(i)
                && !mods.contains(&f.module)
            {
                mods.push(f.module.clone());
            }
            if test(&hand_rolled, &units(&name))? {
                screen_types.push(name);
            }
        }
        for m in match_all(&system, src)? {
            let body = block_after(src, m.end).unwrap_or_default();
            let found = exec(&mut on_update.clone(), body)?;
            let update_body = found
                .as_ref()
                .and_then(|u| block_after(body, u.end.saturating_sub(1)));
            code.systems.push(System {
                name: captured(&m, src, 1),
                file: rel.clone(),
                has_on_update: found.is_some(),
                empty_on_update: update_body.is_some_and(|b| sb_js::trim_units(b).is_empty()),
            });
        }
        for m in match_all(&service, src)? {
            let prefix = declaration_prefix(src, m.index);
            if test(&abstract_word, prefix)? {
                continue;
            }
            let name = captured(&m, src, 1);
            if test(&auto_register, prefix)? {
                auto_registered.insert(name.clone());
            }
            code.services.push(Declared {
                name,
                file: rel.clone(),
            });
        }
        for m in match_all(&module_config, src)? {
            code.module_configs.push(Declared {
                name: captured(&m, src, 1),
                file: rel.clone(),
            });
        }
        let finds = match_all(&find_object, src)?.len();
        if finds > 0 {
            code.find_object.push((rel.clone(), finds));
        }
        for m in match_all(&new_service, src)? {
            code.new_service.push((rel.clone(), captured(&m, src, 1)));
        }
    }
    for (name, mods) in type_names {
        if mods.len() > 1 {
            let mut modules: Vec<JsString> =
                mods.iter().map(|m| JsString::from(m.as_str())).collect();
            sort_strings(&mut modules);
            code.duplicates.push(Duplicate { name, modules });
        }
    }
    code.duplicates
        .sort_by(|a, b| locale_compare(&a.name, &b.name));
    code.unregistered_services = code
        .services
        .iter()
        .filter(|s| !registered.contains(&s.name) && !auto_registered.contains(&s.name))
        .cloned()
        .collect();
    code.empty_on_update = code
        .systems
        .iter()
        .filter(|s| s.empty_on_update)
        .cloned()
        .collect();
    code.game_files = game.len();
    let mut screens: Vec<JsString> = screen_types
        .iter()
        .map(|s| JsString::from(s.as_str()))
        .collect();
    sort_strings(&mut screens);
    screens.dedup();
    code.screen_types = screens;
    for (file, printed) in frame_rates {
        // The value is read from the expression as it is printed.
        let value = frame_rate_value(printed.units(), &int_constants)?;
        code.target_frame_rates.push(FrameRate {
            file,
            expr: printed,
            value,
        });
    }
    Ok(code)
}
