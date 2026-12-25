//! What is kept of each parsed file: its types and the namespace of each.

use std::collections::HashMap;

use sb_js::JsString;

use crate::intelligence::csharp_deep_parser::{CSharpAst, ClassDecl, StructDecl, TypeDecl};

/// A type's place in memory: the identity the original's `Map` keys by.
fn place<T>(of: &T) -> usize {
    std::ptr::from_ref(of) as usize
}

pub(super) struct ParsedFile {
    pub(super) ast: CSharpAst,
    namespaces: HashMap<usize, JsString>,
}

impl ParsedFile {
    /// Indexes the namespace of each member of a namespace, and of the types nested in it.
    pub(super) fn new(ast: CSharpAst) -> Self {
        let mut namespaces = HashMap::new();
        let mut set = |of: &TypeDecl, name: &JsString| {
            let at = match of {
                TypeDecl::Class(t) => place(t),
                TypeDecl::Struct(t) => place(t),
                _ => return,
            };
            namespaces.insert(at, name.clone());
        };
        for namespace in &ast.namespaces {
            for member in &namespace.members {
                set(member, &namespace.name);
                let nested = match member {
                    TypeDecl::Class(t) => &t.nested_types,
                    TypeDecl::Struct(t) => &t.nested_types,
                    _ => continue,
                };
                for inner in nested {
                    set(inner, &namespace.name);
                }
            }
        }
        Self { ast, namespaces }
    }

    fn namespace_at(&self, at: usize) -> String {
        self.namespaces
            .get(&at)
            .map_or_else(String::new, |n| n.to_string_lossy())
    }

    pub(super) fn class_namespace(&self, class: &ClassDecl) -> String {
        self.namespace_at(place(class))
    }

    pub(super) fn struct_namespace(&self, of: &StructDecl) -> String {
        self.namespace_at(place(of))
    }
}
