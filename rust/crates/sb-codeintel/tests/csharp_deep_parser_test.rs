//! `intelligence/csharp-deep-parser.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_codeintel::intelligence::csharp_deep_parser::*;
use sb_js::JsString;

fn parse(code: &str) -> CSharpAst {
    parse_deep(&code.encode_utf16().collect::<Vec<u16>>(), "t.cs").unwrap()
}

fn text(s: &JsString) -> String {
    s.to_string_lossy()
}

fn texts(items: &[JsString]) -> Vec<String> {
    items.iter().map(text).collect()
}

fn has(items: &[JsString], wanted: &str) -> bool {
    items.iter().any(|i| text(i) == wanted)
}

fn first_class(code: &str) -> ClassDecl {
    get_classes(&parse(code))[0].clone()
}

fn first_struct(code: &str) -> StructDecl {
    get_structs(&parse(code))[0].clone()
}

fn first_method(code: &str) -> MethodDecl {
    get_methods(&first_class(code))[0].clone()
}

fn first_property(code: &str) -> PropertyDecl {
    get_properties(&first_class(code))[0].clone()
}

#[test]
fn returns_empty_ast_for_oversized_files() {
    let ast = parse(&"x".repeat(1024 * 1024 + 1));
    assert!(ast.usings.is_empty());
    assert!(ast.namespaces.is_empty());
    assert!(ast.types.is_empty());
}

#[test]
fn marks_an_oversized_file_as_not_parsed() {
    let huge = format!("public class Big {{ }}\n{}", "// filler\n".repeat(120_000));
    assert!(huge.chars().count() > 1024 * 1024);
    let not_parsed = parse(&huge).not_parsed.unwrap();
    assert_eq!(NotParsed::REASON, "file-too-large");
    assert_eq!(not_parsed.content_length, huge.chars().count());
    assert_eq!(not_parsed.limit, 1024 * 1024);
    assert!(parse("public class Small { }").not_parsed.is_none());
}

#[test]
fn parses_using_directives() {
    let ast = parse("\nusing System;\nusing System.Collections.Generic;\nusing UnityEngine;\n");
    let names: Vec<String> = ast.usings.iter().map(|u| text(&u.namespace)).collect();
    assert_eq!(
        names,
        ["System", "System.Collections.Generic", "UnityEngine"]
    );
}

#[test]
fn parses_using_static() {
    let ast = parse("using static System.Math;");
    assert!(ast.usings[0].is_static);
    assert_eq!(text(&ast.usings[0].namespace), "System.Math");
}

#[test]
fn parses_using_alias() {
    let ast = parse("using Vec3 = UnityEngine.Vector3;");
    assert_eq!(text(ast.usings[0].alias.as_ref().unwrap()), "Vec3");
    assert_eq!(text(&ast.usings[0].namespace), "UnityEngine.Vector3");
}

fn one_namespace(code: &str, file_scoped: bool) {
    let ast = parse(code);
    assert_eq!(ast.namespaces.len(), 1);
    assert_eq!(text(&ast.namespaces[0].name), "Game.Combat");
    assert_eq!(ast.namespaces[0].is_file_scoped, file_scoped);
    assert_eq!(ast.namespaces[0].members.len(), 1);
}

#[test]
fn parses_block_namespace() {
    one_namespace(
        "\nnamespace Game.Combat\n{\n    public class DamageSystem { }\n}",
        false,
    );
}

#[test]
fn parses_file_scoped_namespace() {
    one_namespace(
        "\nnamespace Game.Combat;\n\npublic class DamageSystem { }\n",
        true,
    );
}

#[test]
fn parses_simple_class() {
    let ast = parse("public class Player { }");
    let classes = get_classes(&ast);
    assert_eq!(classes.len(), 1);
    assert_eq!(text(&classes[0].name), "Player");
    assert!(has(&classes[0].modifiers, "public"));
}

#[test]
fn parses_abstract_class() {
    let class = first_class("public abstract class BaseSystem { }");
    assert!(has(&class.modifiers, "abstract"));
}

#[test]
fn parses_static_class() {
    let class = first_class("public static class Utils { }");
    assert!(has(&class.modifiers, "static"));
}

#[test]
fn parses_partial_class() {
    let class = first_class("public partial class Player { }");
    assert!(has(&class.modifiers, "partial"));
}

#[test]
fn parses_class_with_inheritance() {
    let class = first_class("public class CombatSystem : SystemBase { }");
    assert_eq!(texts(&class.base_types), ["SystemBase"]);
    assert!(deep_inherits_from(&class, "SystemBase"));
}

#[test]
fn parses_class_with_interfaces() {
    let class = first_class("public class MyService : ServiceBase, IMyService, IDisposable { }");
    assert_eq!(
        texts(&class.base_types),
        ["ServiceBase", "IMyService", "IDisposable"]
    );
    assert!(deep_implements(&class, "IMyService"));
}

#[test]
fn parses_generic_class() {
    let class = first_class("public class Container<T, U> { }");
    assert_eq!(texts(&class.generic_params), ["T", "U"]);
}

#[test]
fn parses_class_with_generic_base_type() {
    let class = first_class("public class PlayerMediator : EntityMediator<PlayerView> { }");
    assert_eq!(texts(&class.base_types), ["EntityMediator<PlayerView>"]);
    assert!(deep_inherits_from(&class, "EntityMediator"));
}

#[test]
fn parses_nested_generics_in_base_type() {
    let class = first_class("public class Repo : Repository<Dictionary<string, List<int>>> { }");
    let base = text(&class.base_types[0]);
    assert!(base.contains("Dictionary") && base.contains("List"));
}

#[test]
fn parses_class_with_attributes() {
    let class = first_class(
        "\n[Serializable]\n[RequireComponent(typeof(Rigidbody))]\npublic class Player { }",
    );
    let names: Vec<String> = class.attributes.iter().map(|a| text(&a.name)).collect();
    assert_eq!(names, ["Serializable", "RequireComponent"]);
}

#[test]
fn parses_nested_class() {
    let ast = parse("\npublic class Outer {\n    public class Inner { }\n}");
    let classes = get_classes(&ast);
    let outer = classes.iter().find(|c| text(&c.name) == "Outer").unwrap();
    assert_eq!(outer.nested_types.len(), 1);
    assert_eq!(text(outer.nested_types[0].name()), "Inner");
}

#[test]
fn calculates_line_numbers() {
    let class = first_class("// line1\n// line2\npublic class ThirdLine { }");
    assert_eq!(class.line, 3);
}

#[test]
fn parses_struct_with_interface() {
    let ast = parse("public struct Health : IComponent { }");
    let structs = get_structs(&ast);
    assert_eq!(structs.len(), 1);
    assert_eq!(text(&structs[0].name), "Health");
    assert!(has(&structs[0].base_types, "IComponent"));
    assert!(deep_implements(structs[0], "IComponent"));
}

#[test]
fn parses_readonly_struct() {
    let found = first_struct("public readonly struct Velocity : IComponent { }");
    assert!(has(&found.modifiers, "readonly"));
}

#[test]
fn parses_interface_with_base_interfaces() {
    let ast = parse("public interface IPlayerService : IService, IDisposable { }");
    let interfaces = get_interfaces(&ast);
    assert_eq!(interfaces.len(), 1);
    assert_eq!(text(&interfaces[0].name), "IPlayerService");
    assert!(has(&interfaces[0].base_types, "IService"));
}

#[test]
fn parses_interface_methods() {
    let ast = parse(
        "\npublic interface IService {\n    void Initialize();\n    Task<bool> ProcessAsync(string input);\n}",
    );
    let methods = get_methods(get_interfaces(&ast)[0]);
    assert_eq!(methods.len(), 2);
    assert_eq!(text(&methods[0].name), "Initialize");
    assert_eq!(text(&methods[0].return_type), "void");
}

#[test]
fn parses_enum_with_values() {
    let ast = parse("\npublic enum Direction {\n    North,\n    South,\n    East,\n    West\n}");
    let enums = get_enums(&ast);
    assert_eq!(enums.len(), 1);
    assert_eq!(text(&enums[0].name), "Direction");
    assert_eq!(texts(&enums[0].values), ["North", "South", "East", "West"]);
}

#[test]
fn parses_enum_with_explicit_values() {
    let ast = parse("\npublic enum Priority {\n    Low = 0,\n    Medium = 5,\n    High = 10\n}");
    assert_eq!(texts(&get_enums(&ast)[0].values), ["Low", "Medium", "High"]);
}

#[test]
fn parses_public_method_with_parameters() {
    let class =
        first_class("\npublic class A {\n    public void Process(int x, string name) { }\n}");
    let methods = get_methods(&class);
    assert_eq!(methods.len(), 1);
    assert_eq!(text(&methods[0].name), "Process");
    assert_eq!(text(&methods[0].return_type), "void");
    assert_eq!(methods[0].parameters.len(), 2);
    assert_eq!(text(&methods[0].parameters[0].type_name), "int");
    assert_eq!(text(&methods[0].parameters[0].name), "x");
}

#[test]
fn parses_async_method() {
    let method = first_method(
        "\npublic class A {\n    public async Task<bool> LoadAsync() { return true; }\n}",
    );
    assert!(has(&method.modifiers, "async"));
}

#[test]
fn parses_override_method() {
    let method =
        first_method("\npublic class A {\n    public override void OnUpdate(float dt) { }\n}");
    assert!(has(&method.modifiers, "override"));
    assert_eq!(text(&method.name), "OnUpdate");
}

#[test]
fn parses_expression_bodied_method() {
    let method = first_method("\npublic class A {\n    public int GetValue() => 42;\n}");
    assert_eq!(text(&method.name), "GetValue");
    assert_eq!(text(&method.return_type), "int");
}

#[test]
fn parses_method_with_default_parameters() {
    let method = first_method(
        "\npublic class A {\n    public void Setup(int count = 10, string name = \"test\") { }\n}",
    );
    let defaults: Vec<bool> = method.parameters.iter().map(|p| p.has_default).collect();
    assert_eq!(defaults, [true, true]);
}

#[test]
fn parses_method_with_generic_return_type() {
    let method =
        first_method("\npublic class A {\n    public List<string> GetItems() { return new(); }\n}");
    assert!(text(&method.return_type).contains("List"));
}

#[test]
fn parses_constructor_with_di_parameters() {
    let class = first_class(
        "\npublic class GameService {\n    public GameService(ILogger logger, IEventBus eventBus) { }\n}",
    );
    let constructors = get_constructors(&class);
    assert_eq!(constructors.len(), 1);
    assert_eq!(text(&constructors[0].class_name), "GameService");
    assert_eq!(constructors[0].parameters.len(), 2);
    let dependencies = get_dependencies(&class);
    assert!(has(&dependencies, "ILogger") && has(&dependencies, "IEventBus"));
}

#[test]
fn parses_constructor_with_base_call() {
    let class = first_class(
        "\npublic class CombatSystem : SystemBase {\n    public CombatSystem(IEntityManager em) : base(em) { }\n}",
    );
    let constructors = get_constructors(&class);
    assert_eq!(constructors.len(), 1);
    assert_eq!(constructors[0].parameters.len(), 1);
}

#[test]
fn parses_private_field() {
    let class = first_class("\npublic class A {\n    private readonly int _count;\n}");
    let fields = get_fields(&class);
    assert_eq!(fields.len(), 1);
    assert_eq!(text(&fields[0].name), "_count");
    assert_eq!(text(&fields[0].type_name), "int");
    assert!(has(&fields[0].modifiers, "readonly"));
}

#[test]
fn parses_field_with_initializer() {
    let class = first_class("\npublic class A {\n    private string _name = \"default\";\n}");
    let fields = get_fields(&class);
    assert_eq!(text(&fields[0].name), "_name");
    assert_eq!(text(&fields[0].type_name), "string");
}

#[test]
fn parses_auto_property() {
    let class = first_class("\npublic class A {\n    public string Name { get; set; }\n}");
    let properties = get_properties(&class);
    assert_eq!(properties.len(), 1);
    assert_eq!(text(&properties[0].name), "Name");
    assert_eq!(text(&properties[0].type_name), "string");
    assert!(properties[0].has_getter && properties[0].has_setter);
}

#[test]
fn parses_read_only_property() {
    let property = first_property("\npublic class A {\n    public int Count { get; }\n}");
    assert!(property.has_getter && !property.has_setter);
}

#[test]
fn parses_expression_bodied_property() {
    let property = first_property("\npublic class A {\n    public int Total => _items.Count;\n}");
    assert!(property.has_getter && !property.has_setter);
}

#[test]
fn parses_a_full_strada_core_system_file() {
    let ast = parse(
        "
using Strada.Core.ECS;
using Strada.Core.Events;
using UnityEngine;

namespace Game.Combat
{
    [SystemPriority(100)]
    public class DamageSystem : SystemBase
    {
        private readonly IEventBus _eventBus;
        private EntityQuery _query;

        public DamageSystem(IEventBus eventBus)
        {
            _eventBus = eventBus;
        }

        public override void OnCreate()
        {
            _query = World.CreateQuery()
                .With<Health>()
                .With<DamageDealer>()
                .Build();
        }

        public override void OnUpdate(float deltaTime)
        {
            foreach (var entity in _query)
            {
                var health = World.Get<Health>(entity);
                var damage = World.Get<DamageDealer>(entity);
                health.Current -= damage.Amount * deltaTime;
                World.Set(entity, health);
            }
        }
    }
}",
    );
    assert_eq!(ast.usings.len(), 3);
    assert_eq!(ast.namespaces.len(), 1);
    assert_eq!(text(&ast.namespaces[0].name), "Game.Combat");
    let classes = get_classes(&ast);
    assert_eq!(classes.len(), 1);
    let class = classes[0];
    assert_eq!(text(&class.name), "DamageSystem");
    assert!(has(&class.base_types, "SystemBase"));
    assert_eq!(text(&class.attributes[0].name), "SystemPriority");
    let constructors = get_constructors(class);
    assert_eq!(constructors.len(), 1);
    assert_eq!(text(&constructors[0].parameters[0].type_name), "IEventBus");
    let methods: Vec<String> = get_methods(class).iter().map(|m| text(&m.name)).collect();
    assert!(methods.len() >= 2);
    assert!(methods.contains(&"OnCreate".to_owned()));
    assert!(methods.contains(&"OnUpdate".to_owned()));
    assert!(!get_fields(class).is_empty());
    assert!(has(&get_dependencies(class), "IEventBus"));
}

#[test]
fn parses_a_strada_component_struct() {
    let ast = parse(
        "
namespace Game.Combat
{
    public struct Health : IComponent
    {
        public float Current;
        public float Max;
        public bool IsAlive => Current > 0;
    }
}",
    );
    let structs = get_structs(&ast);
    assert_eq!(structs.len(), 1);
    assert_eq!(text(&structs[0].name), "Health");
    assert!(deep_implements(structs[0], "IComponent"));
}

#[test]
fn handles_comments_and_strings_without_false_matches() {
    let ast = parse(
        "
// This is a comment with class keyword
/* Another comment with namespace in it */
public class RealClass {
    private string _msg = \"class Fake : Base { }\";
}",
    );
    let classes = get_classes(&ast);
    assert_eq!(classes.len(), 1);
    assert_eq!(text(&classes[0].name), "RealClass");
}

#[test]
fn handles_preprocessor_directives() {
    let ast = parse(
        "\n#if UNITY_EDITOR\npublic class EditorOnly { }\n#endif\npublic class AlwaysPresent { }\n",
    );
    let classes = get_classes(&ast);
    assert!(classes.iter().any(|c| text(&c.name) == "AlwaysPresent"));
}

fn flattened(code: &str) -> Vec<String> {
    let ast = parse(code);
    flatten_types(&ast).iter().map(|t| text(t.name())).collect()
}

const NESTED: &str = "
public class Outer {
    public class Middle {
        public class Inner { }
    }
}";

#[test]
fn collects_types_from_namespaces_and_top_level() {
    let names =
        flattened("\npublic class TopLevel { }\n\nnamespace NS1 {\n    public class Inside { }\n}");
    assert!(names.contains(&"TopLevel".to_owned()));
    assert!(names.contains(&"Inside".to_owned()));
}

#[test]
fn collects_nested_types_recursively() {
    let names = flattened(NESTED);
    for wanted in ["Outer", "Middle", "Inner"] {
        assert!(names.contains(&wanted.to_owned()), "{wanted}");
    }
}

#[test]
fn does_not_duplicate_nested_types_while_flattening() {
    assert_eq!(flattened(NESTED), ["Outer", "Middle", "Inner"]);
}

#[test]
fn matches_simple_base_class() {
    let class = first_class("public class A : SystemBase { }");
    assert!(deep_inherits_from(&class, "SystemBase"));
    assert!(!deep_inherits_from(&class, "Other"));
}

#[test]
fn strips_generics_for_matching() {
    let class = first_class("public class Med : EntityMediator<View> { }");
    assert!(deep_inherits_from(&class, "EntityMediator"));
}

#[test]
fn matches_interface_in_base_types() {
    let class = first_class("public class Svc : ISvc, IDisposable { }");
    assert!(deep_implements(&class, "ISvc"));
    assert!(deep_implements(&class, "IDisposable"));
    assert!(!deep_implements(&class, "INothing"));
}
