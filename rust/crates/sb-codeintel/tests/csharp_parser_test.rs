//! `intelligence/csharp-parser.test.ts`.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use sb_codeintel::intelligence::csharp_parser::*;
use sb_js::JsString;

fn parse(code: &str) -> CSharpFileInfo {
    parse_csharp_file(&code.encode_utf16().collect::<Vec<u16>>(), "t.cs").unwrap()
}

fn text(s: &JsString) -> String {
    s.to_string_lossy()
}

fn texts(items: &[JsString]) -> Vec<String> {
    items.iter().map(text).collect()
}

fn first_class(code: &str) -> ParsedClass {
    parse(code).classes[0].clone()
}

#[test]
fn returns_empty_result_for_files_exceeding_1mb() {
    let result = parse(&"x".repeat(1024 * 1024 + 1));
    assert!(result.classes.is_empty());
    assert!(result.structs.is_empty());
    assert!(result.methods.is_empty());
    assert_eq!(text(&result.namespace), "");
}

#[test]
fn parses_a_complete_c_sharp_file() {
    let code = "
using Strada.Core.ECS;
using UnityEngine;

namespace Game.Combat
{
    public class CombatSystem : SystemBase
    {
        public override void OnUpdate(float deltaTime)
        {
        }
    }
}";
    let units: Vec<u16> = code.encode_utf16().collect();
    let result = parse_csharp_file(&units, "CombatSystem.cs").unwrap();
    assert_eq!(result.file_path, "CombatSystem.cs");
    assert_eq!(text(&result.namespace), "Game.Combat");
    assert_eq!(result.classes.len(), 1);
    assert_eq!(text(&result.classes[0].name), "CombatSystem");
    assert_eq!(
        text(result.classes[0].base_class.as_ref().unwrap()),
        "SystemBase"
    );
}

#[test]
fn extracts_block_namespace() {
    let result = parse("namespace MyApp.Core {\n}");
    assert_eq!(text(&result.namespace), "MyApp.Core");
}

#[test]
fn extracts_file_scoped_namespace() {
    let result = parse("namespace MyApp.Core;");
    assert_eq!(text(&result.namespace), "MyApp.Core");
}

#[test]
fn returns_empty_when_no_namespace() {
    assert_eq!(text(&parse("class A {}").namespace), "");
}

#[test]
fn extracts_simple_class() {
    let result = parse("public class Player {\n}");
    assert_eq!(result.classes.len(), 1);
    assert_eq!(text(&result.classes[0].name), "Player");
    assert!(!result.classes[0].is_abstract);
}

#[test]
fn extracts_abstract_class() {
    let class = first_class("public abstract class BaseSystem {\n}");
    assert!(class.is_abstract);
    assert!(texts(&class.modifiers).contains(&"abstract".to_owned()));
}

#[test]
fn extracts_static_class() {
    assert!(first_class("public static class Utils {\n}").is_static);
}

#[test]
fn extracts_partial_class() {
    assert!(first_class("public partial class Player {\n}").is_partial);
}

#[test]
fn extracts_generic_class() {
    let class = first_class("public class Container<T, U> {\n}");
    assert_eq!(texts(&class.generic_args), ["T", "U"]);
}

#[test]
fn extracts_class_with_inheritance_and_interfaces() {
    let class = first_class("public class PlayerSystem : SystemBase, IDisposable {\n}");
    assert_eq!(text(class.base_class.as_ref().unwrap()), "SystemBase");
    assert!(texts(&class.interfaces).contains(&"IDisposable".to_owned()));
}

#[test]
fn detects_i_prefix_as_interface_not_base_class() {
    let class = first_class("public class MyService : IService, IDisposable {\n}");
    assert_eq!(class.base_class, None);
    assert_eq!(texts(&class.interfaces), ["IService", "IDisposable"]);
}

#[test]
fn calculates_line_numbers() {
    let class = first_class("// line1\n// line2\npublic class ThirdLine {\n}");
    assert_eq!(class.line_number, 3);
}

#[test]
fn extracts_struct_with_interface() {
    let result = parse("public struct Health : IComponent {\n}");
    assert_eq!(result.structs.len(), 1);
    assert_eq!(text(&result.structs[0].name), "Health");
    assert_eq!(texts(&result.structs[0].interfaces), ["IComponent"]);
}

#[test]
fn detects_readonly_struct() {
    let result = parse("public readonly struct Velocity : IComponent {\n}");
    assert!(result.structs[0].is_readonly);
}

#[test]
fn extracts_struct_without_interfaces() {
    let result = parse("public struct Point {\n}");
    assert!(result.structs[0].interfaces.is_empty());
}

#[test]
fn extracts_public_method() {
    let result = parse("class A {\n    public void DoSomething(int x, string y)\n    {\n    }\n}");
    assert_eq!(result.methods.len(), 1);
    assert_eq!(text(&result.methods[0].name), "DoSomething");
    assert_eq!(text(&result.methods[0].return_type), "void");
    assert_eq!(texts(&result.methods[0].parameters), ["int x", "string y"]);
}

#[test]
fn extracts_async_method_modifiers() {
    let result = parse(
        "class A {\n    public async void ProcessAsync(CancellationToken ct)\n    {\n    }\n}",
    );
    let method = &result.methods[0];
    assert!(texts(&method.modifiers).contains(&"async".to_owned()));
    assert_eq!(text(&method.name), "ProcessAsync");
}

#[test]
fn skips_control_flow_keywords() {
    let result = parse(
        "class A {
    public void Run()
    {
        if (x > 0) {}
        while (true) {}
        for (int i = 0; i < 10; i++) {}
        foreach (var item in list) {}
    }
}",
    );
    let names: Vec<String> = result.methods.iter().map(|m| text(&m.name)).collect();
    assert!(names.contains(&"Run".to_owned()));
    for keyword in ["if", "while", "for", "foreach"] {
        assert!(!names.contains(&keyword.to_owned()), "{keyword}");
    }
}

#[test]
fn extracts_method_with_no_parameters() {
    let result = parse("class A {\n    public void Init()\n    {\n    }\n}");
    assert!(result.methods[0].parameters.is_empty());
}

fn lines(make: impl Fn(usize) -> String, target: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut length = 0;
    let mut i = 0;
    while length < target {
        let line = make(i);
        length += line.chars().count() + 1;
        out.push(line);
        i += 1;
    }
    out.join("\n")
}

fn timed(content: &str) -> (Duration, CSharpFileInfo) {
    let started = Instant::now();
    let result = parse(content);
    (started.elapsed(), result)
}

#[test]
fn a_1_mb_generated_class_with_tens_of_thousands_of_fields() {
    let body = lines(
        |i| format!("    public int field{i} = {i};"),
        1_000_000 - 200,
    );
    let (took, result) = timed(&format!(
        "namespace Gen {{\npublic class Big {{\n{body}\n}}\n}}"
    ));
    assert_eq!(result.classes.len(), 1);
    assert_eq!(result.classes[0].line_number, 2);
    assert!(took < Duration::from_secs(3), "{took:?}");
}

#[test]
fn malformed_input_initializers_brackets_blank_runs() {
    let corpus = [
        lines(|i| format!("public int x{i} = 1"), 150_000),
        lines(|i| format!("public void M{i}(int a"), 150_000),
        lines(|i| format!("public List<int y{i};"), 150_000),
        "\n".repeat(150_000),
    ]
    .join("\n");
    let (took, _) = timed(&corpus);
    assert!(took < Duration::from_secs(3), "{took:?}");
}

// Asked through `inheritsFrom` and `implementsInterface` in the original, which are left out.
#[test]
fn strips_generic_arguments_from_base_class() {
    let base = strip_generic_args(&JsString::from("EntityMediator<PlayerView>"));
    assert_eq!(text(&base), "EntityMediator");
}

#[test]
fn strips_generic_arguments() {
    let interface = strip_generic_args(&JsString::from("IService<Player>"));
    assert_eq!(text(&interface), "IService");
}

#[test]
fn a_multi_line_initializer_and_parameter_list_still_parse() {
    let code = [
        "public class Holder {",
        "",
        "",
        "    private readonly int[] values = new int[]",
        "    {",
        "        1, 2, 3",
        "    };",
        "    public void Configure(",
        "        int width,",
        "        int height)",
        "    {",
        "    }",
        "}",
    ]
    .join("\n");
    let result = parse(&code);
    let configure = result
        .methods
        .iter()
        .find(|m| text(&m.name) == "Configure")
        .unwrap();
    assert_eq!(texts(&configure.parameters), ["int width", "int height"]);
    assert_eq!(configure.line_number, 8);
}
