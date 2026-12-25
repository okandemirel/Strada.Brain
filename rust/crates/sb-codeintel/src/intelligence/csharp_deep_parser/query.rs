//! The query utilities over an AST.

use sb_js::JsString;

use super::ast::{
    CSharpAst, ClassDecl, ConstructorDecl, EnumDecl, FieldDecl, InterfaceDecl, MemberDecl,
    MethodDecl, PropertyDecl, StructDecl, TypeDecl, TypeShape,
};
use crate::intelligence::text::{is_own_upper, replace_first, strip_angles};

/// All types of an AST, nested and namespaced ones included.
pub fn flatten_types(ast: &CSharpAst) -> Vec<&TypeDecl> {
    fn collect<'a>(types: &'a [TypeDecl], out: &mut Vec<&'a TypeDecl>) {
        for t in types {
            out.push(t);
            match t {
                TypeDecl::Class(c) => collect(&c.nested_types, out),
                TypeDecl::Struct(s) => collect(&s.nested_types, out),
                TypeDecl::Interface(_) | TypeDecl::Enum(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    collect(&ast.types, &mut out);
    for ns in &ast.namespaces {
        collect(&ns.members, &mut out);
    }
    out
}

macro_rules! types_of {
    ($name:ident, $variant:ident, $t:ty) => {
        pub fn $name(ast: &CSharpAst) -> Vec<&$t> {
            flatten_types(ast)
                .into_iter()
                .filter_map(|t| match t {
                    TypeDecl::$variant(found) => Some(found),
                    _ => None,
                })
                .collect()
        }
    };
}

types_of!(get_classes, Class, ClassDecl);
types_of!(get_structs, Struct, StructDecl);
types_of!(get_interfaces, Interface, InterfaceDecl);
types_of!(get_enums, Enum, EnumDecl);

macro_rules! members_of {
    ($name:ident, $variant:ident, $t:ty) => {
        pub fn $name(of: &impl TypeShape) -> Vec<&$t> {
            of.members()
                .iter()
                .filter_map(|m| match m {
                    MemberDecl::$variant(found) => Some(found),
                    _ => None,
                })
                .collect()
        }
    };
}

members_of!(get_methods, Method, MethodDecl);
members_of!(get_constructors, Constructor, ConstructorDecl);
members_of!(get_fields, Field, FieldDecl);
members_of!(get_properties, Property, PropertyDecl);

/// DI dependencies: the constructor parameters typed as interfaces.
pub fn get_dependencies(of: &impl TypeShape) -> Vec<JsString> {
    let mut deps = Vec::new();
    for ctor in get_constructors(of) {
        for param in &ctor.parameters {
            let base = replace_first(&strip_angles(&param.type_name), u16::from(b'?'));
            let base = base.units();
            if base.first() == Some(&u16::from(b'I'))
                && base.get(1).is_some_and(|&u| is_own_upper(u))
            {
                deps.push(param.type_name.clone());
            }
        }
    }
    deps
}

fn has_base(of: &impl TypeShape, name: &str) -> bool {
    of.base_types().iter().any(|base| {
        strip_angles(base)
            .units()
            .iter()
            .copied()
            .eq(name.encode_utf16())
    })
}

pub fn deep_inherits_from(of: &impl TypeShape, base_name: &str) -> bool {
    has_base(of, base_name)
}

pub fn deep_implements(of: &impl TypeShape, interface_name: &str) -> bool {
    has_base(of, interface_name)
}

/// The types of the fields marked `[Inject]`.
pub fn get_injected_dependencies(of: &impl TypeShape) -> Vec<JsString> {
    get_fields(of)
        .into_iter()
        .filter(|f| f.attributes.iter().any(|a| a.name == "Inject"))
        .map(|f| replace_first(&strip_angles(&f.type_name), u16::from(b'?')))
        .collect()
}

pub fn strip_generic_args(type_name: &JsString) -> JsString {
    strip_angles(type_name)
}
