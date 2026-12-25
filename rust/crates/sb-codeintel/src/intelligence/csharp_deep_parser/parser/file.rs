//! The file: usings, namespaces and the types at the top.

use sb_js::{DepthGuard, JsError};

use super::{Parser, stack};
use crate::depth::deeper;
use crate::intelligence::csharp_deep_parser::ast::{
    CSharpAst, NamespaceDecl, NotParsed, TypeDecl, UsingDirective,
};
use crate::intelligence::csharp_deep_parser::lexer::Cursor;
use crate::intelligence::csharp_tokenizer::{TokenKind, tokenize};

/// The largest file the deep parser reads, in code units. Over it the AST says `not_parsed`.
pub const MAX_FILE_SIZE: usize = 1024 * 1024;

/// Parses a C# file.
///
/// # Errors
///
/// The `RangeError` of a source nested deeper than Node's stack.
pub fn parse_deep(content: &[u16], file_path: &str) -> Result<CSharpAst, JsError> {
    let mut ast = CSharpAst {
        file_path: file_path.to_owned(),
        usings: Vec::new(),
        namespaces: Vec::new(),
        types: Vec::new(),
        not_parsed: None,
    };
    if content.len() > MAX_FILE_SIZE {
        ast.not_parsed = Some(NotParsed {
            content_length: content.len(),
            limit: MAX_FILE_SIZE,
        });
        return Ok(ast);
    }
    let mut parser = Parser {
        tokens: Cursor::new(tokenize(content)),
        stack: DepthGuard::new(stack::BYTES),
    };
    parser.file(&mut ast)?;
    Ok(ast)
}

impl Parser {
    fn file(&mut self, ast: &mut CSharpAst) -> Result<(), JsError> {
        while !self.tokens.check(TokenKind::Eof) {
            let attributes = self.attributes();
            if self.tokens.keyword("using") {
                let using = self.using();
                ast.usings.push(using);
                continue;
            }
            if self.tokens.keyword("namespace") {
                let namespace = self.namespace()?;
                ast.namespaces.push(namespace);
                continue;
            }
            let modifiers = self.modifiers();
            if !self.type_declaration(modifiers, attributes, &mut ast.types)? {
                self.tokens.skip();
            }
        }
        Ok(())
    }

    fn using(&mut self) -> UsingDirective {
        let line = self.tokens.peek().line;
        self.tokens.skip(); // using
        let is_static = self.tokens.eat_keyword("static");
        let mut alias = None;
        if self.tokens.check(TokenKind::Identifier)
            && self.tokens.ahead(1) == Some(TokenKind::Equals)
        {
            alias = Some(self.tokens.advance());
            self.tokens.skip(); // =
        }
        let namespace = self.qualified_name();
        self.tokens.eat(TokenKind::Semicolon);
        UsingDirective {
            namespace,
            alias,
            is_static,
            line,
        }
    }

    fn namespace(&mut self) -> Result<NamespaceDecl, JsError> {
        deeper(
            self,
            |p| &mut p.stack,
            stack::NAMESPACE,
            |p| {
                let line = p.tokens.peek().line;
                p.tokens.skip(); // namespace
                let name = p.qualified_name();
                let mut members = Vec::new();
                let is_file_scoped = p.tokens.eat(TokenKind::Semicolon);
                if is_file_scoped {
                    p.namespace_to_end(&mut members)?;
                } else if p.tokens.eat(TokenKind::Lbrace) {
                    p.namespace_block(&mut members)?;
                    p.tokens.eat(TokenKind::Rbrace);
                }
                Ok(NamespaceDecl {
                    name,
                    is_file_scoped,
                    members,
                    line,
                })
            },
        )
    }

    fn namespace_block(&mut self, members: &mut Vec<TypeDecl>) -> Result<(), JsError> {
        while !self.tokens.check(TokenKind::Rbrace) && !self.tokens.check(TokenKind::Eof) {
            let attributes = self.attributes();
            let modifiers = self.modifiers();
            if self.type_declaration(modifiers, attributes, members)? {
                continue;
            }
            if self.tokens.keyword("namespace") {
                // A nested namespace gives its members to this one.
                let nested = self.namespace()?;
                self.stack
                    .enter_costing(stack::spread(nested.members.len()), |_| ())?;
                members.extend(nested.members);
            } else {
                self.tokens.skip();
            }
        }
        Ok(())
    }

    /// The body of a file-scoped namespace, which reads no namespace of its own.
    fn namespace_to_end(&mut self, members: &mut Vec<TypeDecl>) -> Result<(), JsError> {
        while !self.tokens.check(TokenKind::Eof) {
            let attributes = self.attributes();
            let modifiers = self.modifiers();
            if !self.type_declaration(modifiers, attributes, members)? {
                self.tokens.skip();
            }
        }
        Ok(())
    }
}
