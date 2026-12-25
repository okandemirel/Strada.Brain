//! `vault/symbol-extractor/csharp-extractor.ts`.

use sb_contracts::AppError;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang, ExtractOutput, ISymbolExtractor,
};
use sb_contracts::vault::vault_interface::{EdgeKind, SymbolKind, VaultEdge, VaultSymbol};
use sb_js::{DepthGuard, JsError, JsString, is_js_space, trim_units};
use tree_sitter::Node;

use super::loader::{
    Language, Source, first_line, last_line, line_count, named_children, with_parsed_tree,
};
use crate::depth::deeper;

/// The nesting of nodes outside a type's body that Node's stack holds.
const VISIT_DEPTH: usize = 3125;

const PARAMETER_MODIFIERS: [&str; 7] = ["params", "ref", "out", "in", "this", "scoped", "readonly"];

fn symbol_id(path: &str, qualified: &str) -> String {
    format!("csharp::{path}::{qualified}")
}

fn unresolved(qualified: &str) -> String {
    format!("csharp::unresolved::{qualified}")
}

fn edge(from: &str, to: String, kind: &str, at: Node<'_>) -> VaultEdge {
    VaultEdge {
        from_symbol: from.to_owned(),
        to_symbol: to,
        kind: EdgeKind::from(kind),
        at_line: first_line(at),
        resolved: None,
    }
}

/// A callable's signature, part of its identity: `(int)`, `(string,int)`, `` `1(T) `` or `()`.
/// The types come from the syntax, never from the text of the parameter list.
fn callable_signature(source: Source<'_>, node: Node<'_>) -> String {
    let generic = node
        .child_by_field_name("type_parameters")
        .map_or_else(String::new, |p| {
            format!("`{}", p.named_child_count().max(1))
        });
    let Some(parameters) = node.child_by_field_name("parameters") else {
        return format!("{generic}()");
    };
    let is_modifier = |n: Node<'_>| {
        (n.kind() == "modifier" || !n.is_named())
            && PARAMETER_MODIFIERS
                .iter()
                .any(|m| m.encode_utf16().eq(source.units(n).iter().copied()))
    };
    // The grammar flattens a variadic parameter (`params`, the type, the name) into the list, so
    // both shapes are read here, in order.
    let mut types: Vec<String> = Vec::new();
    let mut modifiers: Vec<String> = Vec::new();
    let mut loose: Option<String> = None;
    let flush =
        |types: &mut Vec<String>, modifiers: &mut Vec<String>, loose: &mut Option<String>| {
            if let Some(name) = loose.take() {
                modifiers.push(name);
                types.push(modifiers.join(" "));
            }
            modifiers.clear();
        };
    let mut cursor = parameters.walk();
    for child in parameters.children(&mut cursor) {
        match child.kind() {
            "," => flush(&mut types, &mut modifiers, &mut loose),
            "(" | ")" => {}
            "parameter" => {
                let declared = child.child_by_field_name("type");
                let mut own = std::mem::take(&mut modifiers);
                let mut inner = child.walk();
                own.extend(
                    child
                        .children(&mut inner)
                        .filter(|&sub| is_modifier(sub))
                        .map(|sub| source.text(sub)),
                );
                own.push(
                    declared.map_or_else(|| "?".to_owned(), |t| collapse_type(source.units(t))),
                );
                types.push(own.join(" "));
                loose = None;
            }
            _ if is_modifier(child) => modifiers.push(source.text(child)),
            kind if child.is_named() && kind != "identifier" => {
                loose = Some(collapse_type(source.units(child)));
            }
            _ => {}
        }
    }
    flush(&mut types, &mut modifiers, &mut loose);
    format!("{generic}({})", types.join(","))
}

/// A type as it identifies a callable: no incidental whitespace.
fn collapse_type(text: &[u16]) -> String {
    let space = |u: u16| char::from_u32(u32::from(u)).is_some_and(is_js_space);
    let comma = u16::from(b',');
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut gap = false;
    for &unit in text {
        if space(unit) {
            gap = true;
            continue;
        }
        if gap && unit != comma && out.last() != Some(&comma) {
            out.push(u16::from(b' '));
        }
        gap = false;
        out.push(unit);
    }
    String::from_utf16_lossy(trim_units(&out))
}

/// The `///` comments in front of a node.
fn leading_xml_doc(source: Source<'_>, node: Node<'_>) -> Option<JsString> {
    let mut lines: Vec<&[u16]> = Vec::new();
    let mut previous = node.prev_sibling();
    while let Some(p) = previous.filter(|p| matches!(p.kind(), "comment" | "line_comment")) {
        let text = source.units(p);
        if text.starts_with(&[47, 47, 47]) {
            lines.push(text);
        }
        previous = p.prev_sibling();
    }
    lines.reverse();
    (!lines.is_empty()).then(|| JsString::from_units(lines.join(&u16::from(b'\n'))))
}

/// Every named node under `root`, itself first, in the order a stack gives them.
fn walk<'t>(root: Node<'t>, mut found: impl FnMut(Node<'t>)) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        found(node);
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
}

struct Visit<'a> {
    source: Source<'a>,
    path: &'a str,
    namespaces: Vec<String>,
    symbols: Vec<VaultSymbol>,
    edges: Vec<VaultEdge>,
    depth: DepthGuard,
}

impl Visit<'_> {
    fn node(&mut self, node: Node<'_>) -> Result<(), JsError> {
        deeper(self, |v| &mut v.depth, 1, |v| v.level(node))
    }

    fn children(&mut self, node: Node<'_>) -> Result<(), JsError> {
        for child in named_children(node) {
            self.node(child)?;
        }
        Ok(())
    }

    fn level(&mut self, node: Node<'_>) -> Result<(), JsError> {
        match node.kind() {
            "namespace_declaration" | "file_scoped_namespace_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map_or_else(|| "<anon>".to_owned(), |n| self.source.text(n));
                self.namespaces.push(name.clone());
                self.symbols.push(VaultSymbol {
                    symbol_id: symbol_id(self.path, &self.namespaces.join(".")),
                    path: self.path.to_owned(),
                    kind: SymbolKind::from("namespace"),
                    name: name.clone(),
                    display: name,
                    start_line: first_line(node),
                    end_line: last_line(node),
                    doc: None,
                });
                self.children(node)?;
                self.namespaces.pop();
                Ok(())
            }
            "class_declaration" | "struct_declaration" | "interface_declaration" => {
                self.type_declaration(node);
                Ok(())
            }
            _ => self.children(node),
        }
    }

    fn symbol(&mut self, node: Node<'_>, id: &str, kind: &str, name: &str, display: String) {
        self.symbols.push(VaultSymbol {
            symbol_id: id.to_owned(),
            path: self.path.to_owned(),
            kind: SymbolKind::from(kind),
            name: name.to_owned(),
            display,
            start_line: first_line(node),
            end_line: last_line(node),
            doc: leading_xml_doc(self.source, node),
        });
    }

    fn type_declaration(&mut self, node: Node<'_>) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let name = self.source.text(name);
        let qualified = self
            .namespaces
            .iter()
            .chain([&name])
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(".");
        let id = symbol_id(self.path, &qualified);
        let kind = if node.kind() == "interface_declaration" {
            "interface"
        } else {
            "class"
        };
        self.symbol(node, &id, kind, &name, name.clone());
        // The base list has no field name: it is a direct child.
        for list in named_children(node) {
            if list.kind() != "base_list" {
                continue;
            }
            for base in named_children(list) {
                let target = unresolved(&self.source.text(base));
                self.edges.push(edge(&id, target, "inherits", base));
            }
        }
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        for member in named_children(body) {
            if matches!(
                member.kind(),
                "method_declaration" | "constructor_declaration"
            ) {
                self.method(&qualified, member);
            }
        }
    }

    fn method(&mut self, qualified: &str, member: Node<'_>) {
        let Some(name) = member.child_by_field_name("name") else {
            return;
        };
        let name = self.source.text(name);
        // Overloads are different symbols: the signature is part of the id.
        let signature = callable_signature(self.source, member);
        let id = symbol_id(self.path, &format!("{qualified}.{name}{signature}"));
        self.symbol(member, &id, "method", &name, format!("{name}{signature}"));
        let (source, edges) = (self.source, &mut self.edges);
        walk(member, |call| {
            if call.kind() != "invocation_expression" {
                return;
            }
            let function = call
                .child_by_field_name("function")
                .or_else(|| call.named_child(0));
            let label = function.map_or_else(
                || "<anon>".to_owned(),
                |f| {
                    let named = (f.kind() == "member_access_expression")
                        .then(|| f.child_by_field_name("name"))
                        .flatten();
                    source.text(named.unwrap_or(f))
                },
            );
            edges.push(edge(&id, unresolved(&label), "calls", call));
        });
    }
}

fn from_root(
    input: &ExtractInput,
    source: Source<'_>,
    root: Node<'_>,
) -> Result<ExtractOutput, JsError> {
    let module = symbol_id(&input.path, "<module>");
    let mut visit = Visit {
        source,
        path: &input.path,
        namespaces: Vec::new(),
        symbols: vec![VaultSymbol {
            symbol_id: module.clone(),
            path: input.path.clone(),
            kind: SymbolKind::from("namespace"),
            name: "<module>".to_owned(),
            display: input.path.clone(),
            start_line: 1.0,
            end_line: line_count(input.content.units()),
            doc: None,
        }],
        edges: Vec::new(),
        depth: DepthGuard::new(VISIT_DEPTH),
    };
    // `using X.Y;` gives an import.
    walk(root, |node| {
        if node.kind() == "using_directive" {
            let parts: Vec<String> = named_children(node)
                .into_iter()
                .map(|c| source.text(c))
                .collect();
            let target = unresolved(&parts.join("."));
            visit.edges.push(edge(&module, target, "imports", node));
        }
    });
    visit.node(root)?;
    Ok(ExtractOutput {
        symbols: visit.symbols,
        edges: visit.edges,
        ..ExtractOutput::default()
    })
}

pub struct CSharpSymbolExtractor;

#[async_trait::async_trait(?Send)]
impl ISymbolExtractor for CSharpSymbolExtractor {
    fn lang(&self) -> ExtractLang {
        ExtractLang::Csharp
    }

    async fn extract(&self, input: ExtractInput) -> Result<ExtractOutput, AppError> {
        with_parsed_tree(Language::Csharp, &input.content, |source, root| {
            from_root(&input, source, root)
        })
        .await
    }
}
