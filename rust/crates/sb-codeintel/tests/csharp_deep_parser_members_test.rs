//! `intelligence/csharp-deep-parser-members.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_codeintel::intelligence::csharp_deep_parser::*;
use sb_js::JsString;

fn parse(code: &str) -> CSharpAst {
    parse_deep(&code.encode_utf16().collect::<Vec<u16>>(), "Shelf.cs").unwrap()
}

fn texts(items: &[JsString]) -> Vec<String> {
    items.iter().map(JsString::to_string_lossy).collect()
}

fn type_names(members: &[TypeDecl]) -> Vec<String> {
    members.iter().map(|t| t.name().to_string_lossy()).collect()
}

fn class(t: &TypeDecl) -> &ClassDecl {
    match t {
        TypeDecl::Class(c) => c,
        other => panic!("{other:?}"),
    }
}

fn kind_and_name(m: &MemberDecl) -> (&'static str, String) {
    let (kind, name) = match m {
        MemberDecl::Method(m) => ("method", &m.name),
        MemberDecl::Property(m) => ("property", &m.name),
        MemberDecl::Field(m) => ("field", &m.name),
        MemberDecl::Constructor(m) => ("constructor", &m.class_name),
        MemberDecl::Event(m) => ("event", &m.name),
    };
    (kind, name.to_string_lossy())
}

/// The members of the class that holds `member`, checking that nothing escaped it.
fn shelf(member: &str) -> Vec<MemberDecl> {
    let ast = parse(&format!(
        "
namespace Orchard.Cellar
{{
    public class Shelf
    {{
        {member}

        public void After() {{ }}
    }}

    public class Second {{ }}
}}"
    ));
    assert_eq!(
        type_names(&ast.namespaces[0].members),
        ["Shelf", "Second"],
        "{member}"
    );
    assert!(ast.types.is_empty(), "{member}");
    class(&ast.namespaces[0].members[0]).members.clone()
}

#[test]
fn reads_each_member_form_and_everything_after_it() {
    for (member, kind, name) in [
        (
            "public T Pick<T>(int at) where T : Jar, new() { return default; }",
            "method",
            "Pick",
        ),
        (
            "public Dictionary<TKey, List<TValue>> Group<TKey, TValue>() { return null; }",
            "method",
            "Group",
        ),
        (
            "public T First<T>() where T : class => null;",
            "method",
            "First",
        ),
        (
            "void ICellar.Restock() { count++; }",
            "method",
            "ICellar.Restock",
        ),
        (
            "bool IEquatable<Shelf>.Equals(Shelf other) { return true; }",
            "method",
            "IEquatable<Shelf>.Equals",
        ),
        ("int ICellar.Count => 3;", "property", "ICellar.Count"),
        (
            "public static Shelf operator +(Shelf a, Shelf b) { return a; }",
            "method",
            "operator +",
        ),
        (
            "public static bool operator ==(Shelf a, Shelf b) => true;",
            "method",
            "operator ==",
        ),
        (
            "public static implicit operator int(Shelf s) { return 0; }",
            "method",
            "operator int",
        ),
        (
            "public (int Jars, string Label) Count() { return (1, \"a\"); }",
            "method",
            "Count",
        ),
        (
            "public Jar this[int at] { get { return jars[at]; } set { jars[at] = value; } }",
            "property",
            "this",
        ),
        ("public Jar this[string label] => null;", "property", "this"),
        (
            "public ref readonly Jar Peek() { return ref jar; }",
            "method",
            "Peek",
        ),
        (
            "public event System.Action Changed { add { x++; } remove { x--; } }",
            "event",
            "Changed",
        ),
    ] {
        let members = shelf(member);
        let got: Vec<_> = members.iter().map(kind_and_name).collect();
        let names: Vec<&str> = got.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, [name, "After"], "{member}");
        assert_eq!(got[0].0, kind, "{member}");
    }
}

#[test]
fn measures_the_body_of_a_generic_method() {
    let members =
        shelf("public T Pick<T>(int at)\n{\n    at++;\n    at++;\n    return default;\n}");
    let MemberDecl::Method(method) = &members[0] else {
        panic!("{members:?}");
    };
    assert_eq!(method.return_type.to_string_lossy(), "T");
    assert_eq!(method.body_line_count, 4);
    assert_eq!(method.parameters.len(), 1);
    assert_eq!(method.parameters[0].name.to_string_lossy(), "at");
    assert_eq!(method.parameters[0].type_name.to_string_lossy(), "int");
}

#[test]
fn keeps_the_class_open_over_a_form_it_does_not_know() {
    for member in [
        "public gadget Jar.! Weird { if (a) { b(); } }",
        "private Map<int, int> map = new Map<int, int> { { 1, 2 } };",
    ] {
        let members = shelf(member);
        assert_eq!(
            kind_and_name(members.last().unwrap()).1,
            "After",
            "{member}"
        );
    }
}

#[test]
fn reads_a_primary_constructor_and_a_record_with_a_body() {
    for declaration in [
        "public class Shelf(Jar jar) : Store(jar) { public void After() { } }",
        "public record Shelf(int Jars) { public void After() { } }",
    ] {
        let ast = parse(&format!(
            "namespace Orchard.Cellar {{ {declaration} public class Second {{ }} }}"
        ));
        let types = &ast.namespaces[0].members;
        assert_eq!(type_names(types), ["Shelf", "Second"], "{declaration}");
        let members: Vec<_> = class(&types[0]).members.iter().map(kind_and_name).collect();
        assert_eq!(members, [("method", "After".to_owned())], "{declaration}");
    }
}

#[test]
fn reads_variant_and_attributed_generic_parameters() {
    for (declaration, params) in [
        (
            "public interface ICellar<in T> { void Put(T jar); }",
            vec!["T"],
        ),
        (
            "public interface ICellar<out T> where T : Jar { T Take(); }",
            vec!["T"],
        ),
        (
            "public interface ICellar<in TKey, out TValue> { TValue Take(TKey key); }",
            vec!["TKey", "TValue"],
        ),
        (
            "public class Cellar<[Marker(1, 2)] T> { public void Put(T jar) { } }",
            vec!["T"],
        ),
    ] {
        let ast = parse(&format!(
            "namespace Orchard.Cellar {{ {declaration} public class Second {{ }} }}"
        ));
        let types = &ast.namespaces[0].members;
        assert!(ast.types.is_empty());
        let names = type_names(types);
        assert_eq!(names.len(), 2, "{declaration}");
        assert!(names[0].ends_with("Cellar"));
        assert_eq!(names[1], "Second");
        let (generic, members) = match &types[0] {
            TypeDecl::Class(t) => (&t.generic_params, &t.members),
            TypeDecl::Interface(t) => (&t.generic_params, &t.members),
            other => panic!("{other:?}"),
        };
        assert_eq!(texts(generic), params, "{declaration}");
        assert_eq!(members.len(), 1, "{declaration}");
        assert_eq!(kind_and_name(&members[0]).0, "method");
    }
}

#[test]
fn reads_an_interfaces_generic_methods() {
    let ast = parse(
        "public interface ICellar { T Take<T>(); void Put<T>(T jar) where T : Jar; void Plain(); }",
    );
    let TypeDecl::Interface(interface) = flatten_types(&ast)[0] else {
        panic!("{ast:?}");
    };
    let names: Vec<_> = interface.members.iter().map(kind_and_name).collect();
    let method = |n: &str| ("method", n.to_owned());
    assert_eq!(names, [method("Take"), method("Put"), method("Plain")]);
}
