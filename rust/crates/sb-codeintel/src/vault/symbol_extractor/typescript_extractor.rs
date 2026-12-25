//! `vault/symbol-extractor/typescript-extractor.ts`.

use sb_contracts::AppError;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang, ExtractOutput, ISymbolExtractor,
};
use sb_contracts::vault::vault_interface::{EdgeKind, SymbolKind, VaultEdge, VaultSymbol};
use sb_js::JsString;
use tree_sitter::Node;

use super::loader::{
    Language, Source, first_line, last_line, line_count, named_children, with_parsed_tree,
};

struct Found<'a> {
    source: Source<'a>,
    path: &'a str,
    symbols: Vec<VaultSymbol>,
    edges: Vec<VaultEdge>,
}

fn symbol_id(path: &str, qualified: &str) -> String {
    format!("typescript::{path}::{qualified}")
}

fn unresolved(qualified: &str) -> String {
    format!("typescript::unresolved::{qualified}")
}

fn edge(from: &str, to: &str, kind: &str, at: Node<'_>) -> VaultEdge {
    VaultEdge {
        from_symbol: from.to_owned(),
        to_symbol: unresolved(to),
        kind: EdgeKind::from(kind),
        at_line: first_line(at),
        resolved: None,
    }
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

impl Found<'_> {
    /// The `/**` comment in front of a node.
    fn leading_doc(&self, node: Node<'_>) -> Option<JsString> {
        let previous = node.prev_sibling().filter(|p| p.kind() == "comment")?;
        let text = self.source.units(previous);
        text.starts_with(&[47, 42, 42])
            .then(|| JsString::from_units(text.to_vec()))
    }

    fn symbol(&mut self, node: Node<'_>, kind: &str, qualified: &str, name: &str, doc: Node<'_>) {
        let doc = self.leading_doc(doc);
        self.symbols.push(VaultSymbol {
            symbol_id: symbol_id(self.path, qualified),
            path: self.path.to_owned(),
            kind: SymbolKind::from(kind),
            name: name.to_owned(),
            display: name.to_owned(),
            start_line: first_line(node),
            end_line: last_line(node),
            doc,
        });
    }

    fn calls(&mut self, node: Node<'_>, from: &str) {
        let (source, edges) = (self.source, &mut self.edges);
        walk(node, |call| {
            if call.kind() != "call_expression" {
                return;
            }
            if let Some(function) = call.child_by_field_name("function") {
                let property = (function.kind() == "member_expression")
                    .then(|| function.child_by_field_name("property"))
                    .flatten();
                let name = source.text(property.unwrap_or(function));
                edges.push(edge(from, &name, "calls", call));
            }
        });
    }

    fn class_body(&mut self, class: Node<'_>, class_name: &str) {
        let Some(body) = class.child_by_field_name("body") else {
            return;
        };
        for child in named_children(body) {
            if !matches!(child.kind(), "method_definition" | "method_signature") {
                continue;
            }
            let Some(name) = child.child_by_field_name("name") else {
                continue;
            };
            let name = self.source.text(name);
            let qualified = format!("{class_name}.{name}");
            self.symbol(child, "method", &qualified, &name, child);
            self.calls(child, &symbol_id(self.path, &qualified));
        }
    }

    /// The name of a declaration's `name` field.
    fn name_of(&self, node: Node<'_>) -> Option<String> {
        node.child_by_field_name("name")
            .map(|n| self.source.text(n))
    }

    fn declaration(&mut self, node: Node<'_>, kind: &str, doc: Node<'_>) {
        let Some(name) = self.name_of(node) else {
            return;
        };
        self.symbol(node, kind, &name, &name, doc);
        if kind == "function" {
            self.calls(node, &symbol_id(self.path, &name));
        } else {
            self.class_body(node, &name);
        }
    }

    fn top_level(&mut self, node: Node<'_>) {
        let kind = |of: &str| match of {
            "class_declaration" | "abstract_class_declaration" => Some("class"),
            "interface_declaration" => Some("interface"),
            "function_declaration" => Some("function"),
            _ => None,
        };
        if let Some(found) = kind(node.kind()) {
            self.declaration(node, found, node);
        } else if node.kind() == "export_statement" {
            // The comment is the export's.
            for child in named_children(node) {
                if let Some(found) = kind(child.kind()) {
                    self.declaration(child, found, node);
                }
            }
        }
    }

    fn imports(&mut self, root: Node<'_>) {
        let (source, path) = (self.source, self.path);
        let edges = &mut self.edges;
        let module = symbol_id(path, "<module>");
        walk(root, |statement| {
            if statement.kind() != "import_statement" {
                return;
            }
            let from: String = statement
                .child_by_field_name("source")
                .map_or_else(String::new, |s| source.text(s))
                .replace(['\'', '"', '`'], "");
            let mut names = Vec::new();
            for clause in named_children(statement) {
                if clause.kind() == "import_clause" {
                    walk(clause, |x| {
                        if x.kind() == "identifier" {
                            names.push(source.text(x));
                        }
                    });
                }
            }
            if names.is_empty() {
                edges.push(edge(&module, &from, "imports", statement));
            }
            for name in names {
                edges.push(edge(
                    &module,
                    &format!("{from}#{name}"),
                    "imports",
                    statement,
                ));
            }
        });
    }
}

fn from_root(input: &ExtractInput, source: Source<'_>, root: Node<'_>) -> ExtractOutput {
    let mut found = Found {
        source,
        path: &input.path,
        // A symbol for the file, so that its imports have somewhere to come from.
        symbols: vec![VaultSymbol {
            symbol_id: symbol_id(&input.path, "<module>"),
            path: input.path.clone(),
            kind: SymbolKind::from("namespace"),
            name: "<module>".to_owned(),
            display: input.path.clone(),
            start_line: 1.0,
            end_line: line_count(input.content.units()),
            doc: None,
        }],
        edges: Vec::new(),
    };
    for node in named_children(root) {
        found.top_level(node);
    }
    found.imports(root);
    ExtractOutput {
        symbols: found.symbols,
        edges: found.edges,
        ..ExtractOutput::default()
    }
}

pub struct TypeScriptSymbolExtractor;

#[async_trait::async_trait(?Send)]
impl ISymbolExtractor for TypeScriptSymbolExtractor {
    fn lang(&self) -> ExtractLang {
        ExtractLang::Typescript
    }

    async fn extract(&self, input: ExtractInput) -> Result<ExtractOutput, AppError> {
        with_parsed_tree(Language::Typescript, &input.content, |source, root| {
            Ok(from_root(&input, source, root))
        })
        .await
    }
}
