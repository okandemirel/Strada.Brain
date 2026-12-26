//! `agents/context/strada-core-api-fidelity.test.ts`, the cases this unit's generators can be
//! held to. What the whole framework block, the preamble and the learning seeds name is not checked
//! here; their `[Inject]` lines are.
//!
//! As in the original, the checkout comes from `STRADA_CORE_PATH`, else a sibling
//! `../Strada.Core`, else `/tmp/Strada.Core-ci`. The original skips without one; here the texts
//! are then held to the small Core that never runs member injection, on which each must say that
//! only newer Core does.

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

/// `stripCode`: C# without comments, string and char literals or preprocessor lines.
fn strip_code(src: &[u16]) -> Vec<u16> {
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
            i += opening;
            while i < src.len() && !(is(i, '"') && !is(i + 1, '"')) {
                i += if is(i, '"') { 2 } else { 1 };
            }
            i += 1;
            out.extend(units("\"\""));
            continue;
        }
        if is(i, '"') {
            i += 1;
            while i < src.len() && !is(i, '"') && !is(i, '\n') {
                i += if is(i, '\\') { 2 } else { 1 };
            }
            i += 1;
            out.extend(units("\"\""));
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

/// `readCoreSurface(root).memberInjecting`: the IModuleBuilder registrations whose body asks
/// the container to run member injection.
fn member_injecting(root: &str) -> BTreeSet<String> {
    let config = core_package_config();
    let ignored: Vec<&str> = config.ignore_globs.iter().map(String::as_str).collect();
    let mut options = Glob::new(Path::new(root));
    options.absolute = true;
    options.ignore = Ignore::Patterns(&ignored);
    let files = glob(&[config.file_glob.as_str()], &options).unwrap();

    let generic = r"<(?:[^<>{};]|<(?:[^<>{};]|<[^<>{};]*>)*>)*>";
    let type_re = regex(
        &format!(
            r"\b(class|struct|interface|enum|record)\s+(\w+)\s*(?:{generic})?\s*(?:\([^)]*\))?\s*(?::\s*([^{{;]*?))?\s*(?:where\b[^{{;]*)?\{{"
        ),
        "g",
    );
    let base_separator = regex(r",(?![^<]*>)", "g");
    let registers = regex(r"\bRegisterWithMemberInjection\b", "u");

    let mut bases: HashMap<String, HashSet<String>> = HashMap::new();
    let mut injecting = BTreeSet::new();
    for file in files {
        let code = strip_code(&units(&std::fs::read_to_string(file).unwrap()));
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
            let open = m.get(0).unwrap().1 - 1;
            let inner = depth[open] + 1;
            let mut close = open + 1;
            while close < code.len() && !(code[close] == u16::from(b'}') && depth[close] == inner) {
                close += 1;
            }
            let known = bases.entry(string(m.group(&code, 2).unwrap())).or_default();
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
                        known.insert(simple_name(&base));
                    }
                    from = end;
                }
            }
            if string(m.group(&code, 1).unwrap()) != "enum" && known.contains("IModuleBuilder") {
                for (name, body) in methods_in(&code, &depth, open, close) {
                    if name.starts_with("Register") && registers.clone().test(&body) {
                        injecting.insert(name);
                    }
                }
            }
        }
    }
    injecting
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
    let injecting = member_injecting(&root);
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
    let injecting = member_injecting(&core.path());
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
    let injecting = member_injecting(&core.path());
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
