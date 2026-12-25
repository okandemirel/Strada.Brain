//! The AST. Names and texts are UTF-16, since a token can be half of a surrogate pair.

use sb_js::JsString;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsingDirective {
    pub namespace: JsString,
    pub alias: Option<JsString>,
    pub is_static: bool,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamespaceDecl {
    pub name: JsString,
    pub is_file_scoped: bool,
    pub members: Vec<TypeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeDecl {
    Class(ClassDecl),
    Struct(StructDecl),
    Interface(InterfaceDecl),
    Enum(EnumDecl),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassDecl {
    pub name: JsString,
    pub modifiers: Vec<JsString>,
    pub generic_params: Vec<JsString>,
    pub base_types: Vec<JsString>,
    pub members: Vec<MemberDecl>,
    pub nested_types: Vec<TypeDecl>,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructDecl {
    pub name: JsString,
    pub modifiers: Vec<JsString>,
    pub generic_params: Vec<JsString>,
    pub base_types: Vec<JsString>,
    pub members: Vec<MemberDecl>,
    pub nested_types: Vec<TypeDecl>,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterfaceDecl {
    pub name: JsString,
    pub modifiers: Vec<JsString>,
    pub generic_params: Vec<JsString>,
    pub base_types: Vec<JsString>,
    pub members: Vec<MemberDecl>,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumDecl {
    pub name: JsString,
    pub modifiers: Vec<JsString>,
    pub values: Vec<JsString>,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberDecl {
    Method(MethodDecl),
    Property(PropertyDecl),
    Field(FieldDecl),
    Constructor(ConstructorDecl),
    Event(EventDecl),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodDecl {
    pub name: JsString,
    pub return_type: JsString,
    pub modifiers: Vec<JsString>,
    pub parameters: Vec<ParameterInfo>,
    pub body_line_count: usize,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyDecl {
    pub name: JsString,
    pub type_name: JsString,
    pub modifiers: Vec<JsString>,
    pub has_getter: bool,
    pub has_setter: bool,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldDecl {
    pub name: JsString,
    pub type_name: JsString,
    pub modifiers: Vec<JsString>,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstructorDecl {
    pub class_name: JsString,
    pub modifiers: Vec<JsString>,
    pub parameters: Vec<ParameterInfo>,
    pub body_line_count: usize,
    pub attributes: Vec<AttributeDecl>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventDecl {
    pub name: JsString,
    pub type_name: JsString,
    pub modifiers: Vec<JsString>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterInfo {
    pub name: JsString,
    pub type_name: JsString,
    pub has_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeDecl {
    pub name: JsString,
    pub arguments: JsString,
    pub line: usize,
}

/// Why the content was not read: it is over [`super::MAX_FILE_SIZE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotParsed {
    pub content_length: usize,
    pub limit: usize,
}

impl NotParsed {
    pub const REASON: &str = "file-too-large";
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CSharpAst {
    pub file_path: String,
    pub usings: Vec<UsingDirective>,
    pub namespaces: Vec<NamespaceDecl>,
    /// Top-level types (outside any namespace).
    pub types: Vec<TypeDecl>,
    /// Set when the content was not read. Such an AST is "not measured", not "empty".
    pub not_parsed: Option<NotParsed>,
}

impl TypeDecl {
    pub fn name(&self) -> &JsString {
        match self {
            Self::Class(t) => &t.name,
            Self::Struct(t) => &t.name,
            Self::Interface(t) => &t.name,
            Self::Enum(t) => &t.name,
        }
    }

    pub fn line(&self) -> usize {
        match self {
            Self::Class(t) => t.line,
            Self::Struct(t) => t.line,
            Self::Interface(t) => t.line,
            Self::Enum(t) => t.line,
        }
    }
}

/// The types with members: classes, structs and interfaces.
pub trait TypeShape {
    fn members(&self) -> &[MemberDecl];
    fn base_types(&self) -> &[JsString];
}

macro_rules! type_shape {
    ($($t:ty),*) => {$(
        impl TypeShape for $t {
            fn members(&self) -> &[MemberDecl] {
                &self.members
            }

            fn base_types(&self) -> &[JsString] {
                &self.base_types
            }
        }
    )*};
}

type_shape!(ClassDecl, StructDecl, InterfaceDecl);
