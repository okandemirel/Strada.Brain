//! `vault/symbol-extractor/csharp-extractor.test.ts`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_codeintel::vault::symbol_extractor::csharp_extractor::CSharpSymbolExtractor;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::*;
use sb_contracts::vault::vault_interface::*;

fn extract_at(content: &str, path: &str) -> ExtractOutput {
    let input = ExtractInput {
        path: path.to_owned(),
        content: content.into(),
        lang: ExtractLang::Csharp,
    };
    let got =
        sb_rt::run(async move { CSharpSymbolExtractor.extract(input).await.map(Rc::new).ok() });
    Rc::into_inner(got.unwrap().unwrap()).unwrap()
}

fn extract(content: &str) -> ExtractOutput {
    extract_at(content, "Assets/Test.cs")
}

fn find(out: &ExtractOutput, name: &str) -> Option<VaultSymbol> {
    out.symbols.iter().find(|s| s.name == name).cloned()
}

fn symbol(out: &ExtractOutput, name: &str) -> VaultSymbol {
    find(out, name).unwrap()
}

fn edges(out: &ExtractOutput, kind: &str) -> Vec<VaultEdge> {
    out.edges
        .iter()
        .filter(|e| e.kind.as_str() == kind)
        .cloned()
        .collect()
}

fn doc(symbol: &VaultSymbol) -> String {
    symbol.doc.as_ref().unwrap().to_string_lossy()
}

fn method_ids(out: &ExtractOutput) -> Vec<String> {
    out.symbols
        .iter()
        .filter(|s| s.kind.as_str() == "method")
        .map(|s| s.symbol_id.clone())
        .collect()
}

/// The part of each method's id after the last `::`.
fn tails(out: &ExtractOutput) -> Vec<String> {
    method_ids(out)
        .iter()
        .map(|id| id.rsplit("::").next().unwrap_or_default().to_owned())
        .collect()
}

fn ends(ids: &[String], suffix: &str) -> bool {
    ids.iter().any(|id| id.ends_with(suffix))
}

fn distinct(ids: &[String]) -> usize {
    ids.iter().collect::<std::collections::HashSet<_>>().len()
}

const USINGS: &str = "using System;\nusing UnityEngine;\n\npublic class Foo {}";
const NAMESPACE: &str = "namespace Strada.Core {\n  public class Manager {}\n}";
const CONTROLLER: &str = "public class PlayerController {\n  public void Start() {\n    Debug.Log(\"started\");\n  }\n\n  public void Update() {}\n}";
const MOVABLE: &str =
    "namespace Strada {\n  public interface IMovable {\n    void Move(float dx, float dy);\n  }\n}";
const ALPHA: &str = "public class Alpha {\n  public void Beta() {}\n}";

#[test]
fn reports_lang_as_csharp() {
    assert_eq!(CSharpSymbolExtractor.lang(), ExtractLang::Csharp);
}

#[test]
fn returns_only_the_module_virtual_symbol_for_empty_content() {
    let out = extract("");
    assert!(out.symbols.iter().all(|s| s.name == "<module>"));
    assert!(out.wikilinks.is_empty());
}

#[test]
fn emits_a_module_namespace_symbol_at_line_1() {
    let module = symbol(&extract("// just a comment"), "<module>");
    assert_eq!(module.kind.as_str(), "namespace");
    assert_eq!(module.start_line, 1.0);
    assert!(module.symbol_id.contains("csharp::"));
    assert!(module.symbol_id.contains("<module>"));
}

#[test]
fn emits_import_edges_for_each_using_directive() {
    assert!(edges(&extract(USINGS), "imports").len() >= 2);
}

#[test]
fn import_edges_originate_from_the_module_symbol() {
    for edge in edges(&extract(USINGS), "imports") {
        assert!(edge.from_symbol.contains("<module>"));
    }
}

#[test]
fn import_edge_targets_include_the_imported_namespace() {
    let imports = edges(&extract(USINGS), "imports");
    for wanted in ["System", "UnityEngine"] {
        assert!(
            imports.iter().any(|e| e.to_symbol.contains(wanted)),
            "{wanted}"
        );
    }
}

#[test]
fn extracts_the_namespace_as_a_symbol() {
    let out = extract(NAMESPACE);
    let namespace = find(&out, "Strada.Core")
        .or_else(|| find(&out, "Core"))
        .unwrap();
    assert_eq!(namespace.kind.as_str(), "namespace");
}

#[test]
fn extracts_a_class_inside_the_namespace() {
    assert_eq!(
        symbol(&extract(NAMESPACE), "Manager").kind.as_str(),
        "class"
    );
}

#[test]
fn extracts_the_class_symbol_with_kind_class() {
    assert_eq!(
        symbol(&extract(CONTROLLER), "PlayerController")
            .kind
            .as_str(),
        "class"
    );
}

#[test]
fn extracts_method_declarations_from_the_class_body() {
    let out = extract(CONTROLLER);
    assert_eq!(symbol(&out, "Start").kind.as_str(), "method");
    assert_eq!(symbol(&out, "Update").kind.as_str(), "method");
}

#[test]
fn emits_call_edges_for_method_invocations() {
    assert!(!edges(&extract(CONTROLLER), "calls").is_empty());
}

#[test]
fn extracts_an_interface_symbol() {
    assert_eq!(
        symbol(&extract(MOVABLE), "IMovable").kind.as_str(),
        "interface"
    );
}

#[test]
fn extracts_method_declarations_from_interface_body() {
    assert_eq!(symbol(&extract(MOVABLE), "Move").kind.as_str(), "method");
}

#[test]
fn extracts_a_struct_as_a_class_kind_symbol() {
    assert_eq!(
        symbol(
            &extract("public struct Vector2 {\n  public float x;\n  public float y;\n}"),
            "Vector2"
        )
        .kind
        .as_str(),
        "class"
    );
}

#[test]
fn emits_inherits_edges_for_base_types() {
    let out = extract(
        "public class Enemy : MonoBehaviour, IDamageable {\n  public void TakeDamage(int amount) {}\n}",
    );
    let inherits = edges(&out, "inherits");
    assert!(inherits.len() >= 2);
    for wanted in ["MonoBehaviour", "IDamageable"] {
        assert!(
            inherits.iter().any(|e| e.to_symbol.contains(wanted)),
            "{wanted}"
        );
    }
}

#[test]
fn extracts_constructor_as_a_method_kind_symbol() {
    let out = extract("public class GameManager {\n  public GameManager() {\n    Init();\n  }\n}");
    assert!(
        out.symbols
            .iter()
            .any(|s| s.name == "GameManager" && s.kind.as_str() == "method")
    );
}

#[test]
fn captures_leading_triple_slash_comments_as_the_doc_field() {
    let out = extract(
        "/// <summary>\n/// Manages game state.\n/// </summary>\npublic class StateManager {}",
    );
    assert!(doc(&symbol(&out, "StateManager")).contains("Manages game state"));
}

#[test]
fn doc_is_null_when_no_leading_triple_slash_comment() {
    let out = extract("// regular comment\npublic class Plain {}");
    assert_eq!(symbol(&out, "Plain").doc, None);
}

#[test]
fn includes_the_file_path_in_the_symbol_id() {
    let out = extract_at("public class Foo {}", "Assets/Scripts/Foo.cs");
    let id = symbol(&out, "Foo").symbol_id;
    assert!(id.contains("Assets/Scripts/Foo.cs") && id.contains("Foo"));
}

#[test]
fn prefixes_all_symbol_ids_with_csharp() {
    for found in extract("public class Foo {}").symbols {
        assert!(found.symbol_id.starts_with("csharp::"));
    }
}

#[test]
fn reports_correct_start_line_for_a_top_level_class() {
    assert_eq!(symbol(&extract(ALPHA), "Alpha").start_line, 1.0);
}

#[test]
fn reports_end_line_not_before_start_line() {
    for found in extract(ALPHA).symbols {
        assert!(found.end_line >= found.start_line);
    }
}

#[test]
fn always_returns_empty_wikilinks_array() {
    assert!(extract("public class Foo {}").wikilinks.is_empty());
}

#[test]
fn gives_each_overload_its_own_symbol_separated_by_parameter_types() {
    let out = extract(
        "
namespace Game {
  public class Repo {
    /// <summary>by id</summary>
    public void Save(int id) { }
    /// <summary>by name</summary>
    public void Save(string name) { }
    public void Save() { }
    public T Load<T>(string key, int version) { return default(T); }
  }
}
",
    );
    let ids = method_ids(&out);
    assert_eq!(distinct(&ids), ids.len());
    for suffix in [
        "Game.Repo.Save(int)",
        "Game.Repo.Save(string)",
        "Game.Repo.Save()",
    ] {
        assert!(ends(&ids, suffix), "{suffix}");
    }
    assert!(
        ids.iter()
            .any(|id| id.contains("Game.Repo.Load`1(string,int)"))
    );
    let methods: Vec<&VaultSymbol> = out
        .symbols
        .iter()
        .filter(|s| s.kind.as_str() == "method")
        .collect();
    assert!(methods.iter().all(|s| s.name == "Save" || s.name == "Load"));
    let by = |suffix: &str| {
        methods
            .iter()
            .find(|s| s.symbol_id.ends_with(suffix))
            .unwrap()
    };
    let (by_id, by_name) = (by("Save(int)"), by("Save(string)"));
    assert_eq!(by_name.display, "Save(string)");
    assert!(doc(by_id).contains("by id"));
    assert!(doc(by_name).contains("by name"));
    assert_ne!(by_id.start_line, by_name.start_line);
}

#[test]
fn separates_a_ref_parameter_from_its_by_value_overload() {
    let out = extract(
        "
public class P {
  public void Try(int v) { }
  public void Try(ref int v) { }
  public void Plain() { }
}
",
    );
    let ids = method_ids(&out);
    for suffix in ["P.Try(int)", "P.Try(ref int)", "P.Plain()"] {
        assert!(ends(&ids, suffix), "{suffix}");
    }
}

#[test]
fn a_call_edge_still_leaves_the_methods_own_symbol_as_its_source() {
    let out =
        extract("\npublic class C {\n  public void A(int x) { B(); }\n  public void B() { }\n}\n");
    let a = out
        .symbols
        .iter()
        .find(|s| s.symbol_id.ends_with("C.A(int)"))
        .unwrap();
    assert!(
        edges(&out, "calls")
            .iter()
            .any(|e| e.from_symbol == a.symbol_id)
    );
}

#[test]
fn separates_params_overloads_from_each_other_and_from_the_empty_one() {
    let out = extract(
        "
public class C {
  public void F() { }
  public void F(params int[] args) { }
  public void F(params string[] args) { }
}
",
    );
    let ids = method_ids(&out);
    assert_eq!(distinct(&ids), 3);
    for suffix in ["C.F()", "C.F(params int[])", "C.F(params string[])"] {
        assert!(ends(&ids, suffix), "{suffix}");
    }
}

#[test]
fn reads_generics_attributes_defaults_and_out_ref_the_same_way() {
    let out = extract(
        r#"
using System.Collections.Generic;
public class C {
  public void M(Dictionary<int, string> map) { }
  public void M(List<int> items, int count = 3) { }
  public void M(out int written) { written = 0; }
  public T Conv<T>(T value, int n) { return value; }
  public void Attr([CallerMemberName] string caller = "") { }
}
"#,
    );
    let ids = tails(&out);
    for wanted in [
        "C.M(Dictionary<int,string>)",
        "C.M(List<int>,int)",
        "C.M(out int)",
        "C.Conv`1(T,int)",
        "C.Attr(string)",
    ] {
        assert!(ids.iter().any(|id| id == wanted), "{wanted}");
    }
}

#[test]
fn keeps_a_quoted_comma_angle_bracket_or_parenthesis_out_of_the_signature() {
    let out = extract(
        r#"
public class C {
  public void F(string s = "a,b", int n = 0) { }
  public void G(string s = "a<b", int n = 0) { }
  public void H(string s) { }
  public void I(int[] xs, string s = ")") { }
}
"#,
    );
    let ids = tails(&out);
    for wanted in [
        "C.F(string,int)",
        "C.G(string,int)",
        "C.H(string)",
        "C.I(int[],string)",
    ] {
        assert!(ids.iter().any(|id| id == wanted), "{wanted}");
    }
    assert_eq!(distinct(&ids), ids.len());
}

#[test]
fn the_same_method_with_and_without_a_default_is_the_same_callable() {
    let with_default = extract("public class C { public void F(int a = 3) { } }");
    let without = extract("public class C { public void F(int a) { } }");
    assert_eq!(method_ids(&with_default)[0], method_ids(&without)[0]);
}
