//! The type declarations, and the attributes and modifiers in front of a declaration.

use sb_js::{JsError, JsString};

use super::{Parser, stack};
use crate::depth::deeper;
use crate::intelligence::csharp_deep_parser::ast::{
    AttributeDecl, ClassDecl, EnumDecl, InterfaceDecl, MemberDecl, StructDecl, TypeDecl,
};
use crate::intelligence::csharp_tokenizer::TokenKind;

const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "internal",
    "static",
    "abstract",
    "sealed",
    "virtual",
    "override",
    "readonly",
    "const",
    "volatile",
    "extern",
    "async",
    "partial",
    "new",
    "unsafe",
];

/// What a class and a struct are made of.
struct Body {
    name: JsString,
    generic_params: Vec<JsString>,
    base_types: Vec<JsString>,
    members: Vec<MemberDecl>,
    nested_types: Vec<TypeDecl>,
}

impl Parser {
    /// Reads a type declaration if one starts here. A keyword with no name behind it is read
    /// and declares nothing.
    pub(super) fn type_declaration(
        &mut self,
        modifiers: Vec<JsString>,
        attributes: Vec<AttributeDecl>,
        into: &mut Vec<TypeDecl>,
    ) -> Result<bool, JsError> {
        let declared = if self.tokens.keyword("class") || self.tokens.keyword("record") {
            deeper(
                self,
                |p| &mut p.stack,
                stack::CLASS,
                |p| p.class_or_struct(),
            )?
            .map(|(body, line)| {
                TypeDecl::Class(ClassDecl {
                    name: body.name,
                    modifiers,
                    generic_params: body.generic_params,
                    base_types: body.base_types,
                    members: body.members,
                    nested_types: body.nested_types,
                    attributes,
                    line,
                })
            })
        } else if self.tokens.keyword("struct") {
            deeper(
                self,
                |p| &mut p.stack,
                stack::STRUCT,
                |p| p.class_or_struct(),
            )?
            .map(|(body, line)| {
                TypeDecl::Struct(StructDecl {
                    name: body.name,
                    modifiers,
                    generic_params: body.generic_params,
                    base_types: body.base_types,
                    members: body.members,
                    nested_types: body.nested_types,
                    attributes,
                    line,
                })
            })
        } else if self.tokens.keyword("interface") {
            self.interface(modifiers, attributes)?
                .map(TypeDecl::Interface)
        } else if self.tokens.keyword("enum") {
            self.enumeration(modifiers, attributes)?.map(TypeDecl::Enum)
        } else {
            return Ok(false);
        };
        into.extend(declared);
        Ok(true)
    }

    /// The keyword's line and the name behind it, or nothing.
    fn head(&mut self) -> Option<(JsString, usize)> {
        let line = self.tokens.peek().line;
        self.tokens.skip(); // the keyword
        if !self.tokens.check(TokenKind::Identifier) {
            return None;
        }
        Some((self.tokens.advance(), line))
    }

    fn class_or_struct(&mut self) -> Result<Option<(Body, usize)>, JsError> {
        let Some((name, line)) = self.head() else {
            return Ok(None);
        };
        let generic_params = self.generic_params();
        self.skip_paren_group(); // primary constructor
        let base_types = self.base_list()?;
        self.skip_where_constraints();
        let mut body = Body {
            name,
            generic_params,
            base_types,
            members: Vec::new(),
            nested_types: Vec::new(),
        };
        if self.tokens.eat(TokenKind::Lbrace) {
            self.type_body(&body.name, &mut body.members, &mut body.nested_types)?;
            self.tokens.eat(TokenKind::Rbrace);
        }
        self.tokens.eat(TokenKind::Semicolon);
        Ok(Some((body, line)))
    }

    fn interface(
        &mut self,
        modifiers: Vec<JsString>,
        attributes: Vec<AttributeDecl>,
    ) -> Result<Option<InterfaceDecl>, JsError> {
        let Some((name, line)) = self.head() else {
            return Ok(None);
        };
        let generic_params = self.generic_params();
        let base_types = self.base_list()?;
        self.skip_where_constraints();
        let mut members = Vec::new();
        if self.tokens.eat(TokenKind::Lbrace) {
            while !self.tokens.check(TokenKind::Rbrace) && !self.tokens.check(TokenKind::Eof) {
                let attributes = self.attributes();
                let modifiers = self.modifiers();
                if self.tokens.keyword("event") {
                    members.push(self.event(modifiers)?);
                    continue;
                }
                match self.member(modifiers, attributes)? {
                    Some(member) => members.push(member),
                    None => self.skip_unread(),
                }
            }
            self.tokens.eat(TokenKind::Rbrace);
        }
        Ok(Some(InterfaceDecl {
            name,
            modifiers,
            generic_params,
            base_types,
            members,
            attributes,
            line,
        }))
    }

    fn enumeration(
        &mut self,
        modifiers: Vec<JsString>,
        attributes: Vec<AttributeDecl>,
    ) -> Result<Option<EnumDecl>, JsError> {
        let Some((name, line)) = self.head() else {
            return Ok(None);
        };
        // An optional base type (`: byte`).
        if self.tokens.eat(TokenKind::Colon) {
            self.type_reference()?;
        }
        let mut values = Vec::new();
        if self.tokens.eat(TokenKind::Lbrace) {
            while !self.tokens.check(TokenKind::Rbrace) && !self.tokens.check(TokenKind::Eof) {
                self.attributes();
                if self.tokens.check(TokenKind::Identifier) {
                    values.push(self.tokens.advance());
                    if self.tokens.eat(TokenKind::Equals) {
                        self.skip_expression();
                    }
                    self.tokens.eat(TokenKind::Comma);
                } else {
                    self.tokens.skip();
                }
            }
            self.tokens.eat(TokenKind::Rbrace);
        }
        Ok(Some(EnumDecl {
            name,
            modifiers,
            values,
            attributes,
            line,
        }))
    }

    fn type_body(
        &mut self,
        type_name: &JsString,
        members: &mut Vec<MemberDecl>,
        nested_types: &mut Vec<TypeDecl>,
    ) -> Result<(), JsError> {
        while !self.tokens.check(TokenKind::Rbrace) && !self.tokens.check(TokenKind::Eof) {
            let attributes = self.attributes();
            let modifiers = self.modifiers();
            // `type_declaration` takes what it is given, so it is asked only where it reads.
            if ["class", "record", "struct", "interface", "enum"]
                .iter()
                .any(|k| self.tokens.keyword(k))
            {
                self.type_declaration(modifiers, attributes, nested_types)?;
                continue;
            }
            if self.tokens.keyword("event") {
                members.push(self.event(modifiers)?);
                continue;
            }
            // A constructor: the type's name, then `(`.
            if self.tokens.check(TokenKind::Identifier)
                && self.tokens.peek().value == *type_name
                && self.tokens.ahead(1) == Some(TokenKind::Lparen)
            {
                members.push(self.constructor(type_name, modifiers, attributes)?);
                continue;
            }
            match self.member(modifiers, attributes)? {
                Some(member) => members.push(member),
                None => self.skip_unread(),
            }
        }
        Ok(())
    }

    pub(super) fn attributes(&mut self) -> Vec<AttributeDecl> {
        let mut found = Vec::new();
        while self.tokens.check(TokenKind::Lbracket) {
            let line = self.tokens.peek().line;
            self.tokens.skip(); // [
            // Attribute targets (`assembly:`, `return:`).
            if self.tokens.check(TokenKind::Identifier)
                && self.tokens.ahead(1) == Some(TokenKind::Colon)
            {
                self.tokens.skip();
                self.tokens.skip();
            }
            while !self.tokens.check(TokenKind::Rbracket) && !self.tokens.check(TokenKind::Eof) {
                if self.tokens.check(TokenKind::Identifier) || self.tokens.check(TokenKind::Keyword)
                {
                    let name = self.tokens.advance();
                    let arguments = if self.tokens.check(TokenKind::Lparen) {
                        self.capture_paren_content()
                    } else {
                        JsString::new()
                    };
                    found.push(AttributeDecl {
                        name,
                        arguments,
                        line,
                    });
                }
                if !self.tokens.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.tokens.eat(TokenKind::Rbracket);
        }
        found
    }

    pub(super) fn modifiers(&mut self) -> Vec<JsString> {
        let mut found = Vec::new();
        while self.tokens.check(TokenKind::Keyword)
            && MODIFIERS.iter().any(|m| self.tokens.peek().value == *m)
        {
            found.push(self.tokens.advance());
        }
        found
    }
}
