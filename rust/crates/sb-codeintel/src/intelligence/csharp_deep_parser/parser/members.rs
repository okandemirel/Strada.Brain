//! The members of a type, and what a member is made of.

use sb_js::{JsError, JsString};

use super::Parser;
use crate::intelligence::csharp_deep_parser::ast::{
    AttributeDecl, ConstructorDecl, EventDecl, FieldDecl, MemberDecl, MethodDecl, ParameterInfo,
    PropertyDecl,
};
use crate::intelligence::csharp_tokenizer::TokenKind;

impl Parser {
    pub(super) fn event(&mut self, modifiers: Vec<JsString>) -> Result<MemberDecl, JsError> {
        self.tokens.skip(); // event
        let type_name = self.type_reference()?;
        let name = self
            .member_name()
            .unwrap_or_else(|| JsString::from("unknown"));
        if self.tokens.check(TokenKind::Lbrace) {
            self.skip_brace_group(); // add/remove accessors
        } else {
            self.skip_to_semicolon_or_brace();
        }
        Ok(MemberDecl::Event(EventDecl {
            name,
            type_name,
            modifiers,
            line: self.tokens.peek().line,
        }))
    }

    /// A member's name, with the interface it implements explicitly in front of it. The type
    /// parameters behind a generic method's name are consumed. Also `this` (an indexer) and
    /// `operator <symbol>`.
    fn member_name(&mut self) -> Option<JsString> {
        let mut name = JsString::new();
        loop {
            if self.tokens.eat_keyword("this") {
                name.push_str("this");
                return Some(name);
            }
            if self.tokens.eat_keyword("operator") {
                name.push_str("operator ");
                while !matches!(
                    self.tokens.kind(),
                    TokenKind::Lparen | TokenKind::Lbrace | TokenKind::Semicolon | TokenKind::Eof
                ) {
                    name.push(&self.tokens.advance());
                }
                return Some(name);
            }
            if !self.tokens.check(TokenKind::Identifier) {
                return None;
            }
            name.push(&self.tokens.advance());
            let generics = self.generic_args();
            if !self.tokens.eat(TokenKind::Dot) {
                return Some(name);
            }
            if let Some(generics) = generics {
                name.push(&generics);
            }
            name.push_str(".");
        }
    }

    pub(super) fn constructor(
        &mut self,
        type_name: &JsString,
        modifiers: Vec<JsString>,
        attributes: Vec<AttributeDecl>,
    ) -> Result<MemberDecl, JsError> {
        let line = self.tokens.peek().line;
        self.tokens.skip(); // the type's name
        let parameters = self.parameter_list()?;
        // `: base(...)` or `: this(...)`
        if self.tokens.eat(TokenKind::Colon)
            && (self.tokens.keyword("base") || self.tokens.keyword("this"))
        {
            self.tokens.skip();
            self.skip_paren_group();
        }
        let body_line_count = self.skip_body();
        Ok(MemberDecl::Constructor(ConstructorDecl {
            class_name: type_name.clone(),
            modifiers,
            parameters,
            body_line_count,
            attributes,
            line,
        }))
    }

    /// A method, property or field, or nothing.
    pub(super) fn member(
        &mut self,
        modifiers: Vec<JsString>,
        attributes: Vec<AttributeDecl>,
    ) -> Result<Option<MemberDecl>, JsError> {
        let start = self.tokens.pos;
        let line = self.tokens.peek().line;

        // A destructor: `~Name()`.
        if self.tokens.check_value(TokenKind::Operator, "~") {
            self.tokens.skip();
            if self.tokens.check(TokenKind::Identifier) {
                self.tokens.skip();
                self.parameter_list()?;
                self.skip_body();
                return Ok(Some(MemberDecl::Method(MethodDecl {
                    name: JsString::from("Finalize"),
                    return_type: JsString::from("void"),
                    modifiers,
                    parameters: Vec::new(),
                    body_line_count: 0,
                    attributes,
                    line,
                })));
            }
            self.tokens.pos = start;
            return Ok(None);
        }

        // A conversion operator, named for the type it gives.
        if self.tokens.eat_keyword("implicit") || self.tokens.eat_keyword("explicit") {
            self.tokens.eat_keyword("operator");
            let target = self.type_reference()?;
            let parameters = self.parameter_list()?;
            let body_line_count = self.skip_body();
            let mut name = JsString::from("operator ");
            name.push(&target);
            return Ok(Some(MemberDecl::Method(MethodDecl {
                name,
                return_type: target,
                modifiers,
                parameters,
                body_line_count,
                attributes,
                line,
            })));
        }

        let Some(type_name) = self.try_type_reference()? else {
            return Ok(None);
        };
        let Some(name) = self.member_name() else {
            self.tokens.pos = start;
            return Ok(None);
        };
        if name.units().ends_with(&[116, 104, 105, 115]) {
            self.skip_bracket_group(); // `this`: an indexer reads as a property
        }

        if self.tokens.check(TokenKind::Lparen) {
            let parameters = self.parameter_list()?;
            self.skip_where_constraints();
            let body_line_count = self.skip_body();
            return Ok(Some(MemberDecl::Method(MethodDecl {
                name,
                return_type: type_name,
                modifiers,
                parameters,
                body_line_count,
                attributes,
                line,
            })));
        }

        let accessors = if self.tokens.check(TokenKind::Lbrace) {
            Some(self.property_accessors())
        } else if self.tokens.eat(TokenKind::Arrow) {
            // An expression-bodied property.
            self.skip_to_semicolon_or_brace();
            Some((true, false))
        } else {
            None
        };
        if let Some((has_getter, has_setter)) = accessors {
            return Ok(Some(MemberDecl::Property(PropertyDecl {
                name,
                type_name,
                modifiers,
                has_getter,
                has_setter,
                attributes,
                line,
            })));
        }

        if self.tokens.eat(TokenKind::Equals) {
            self.skip_expression();
        }
        self.tokens.eat(TokenKind::Semicolon);
        Ok(Some(MemberDecl::Field(FieldDecl {
            name,
            type_name,
            modifiers,
            attributes,
            line,
        })))
    }

    fn parameter_list(&mut self) -> Result<Vec<ParameterInfo>, JsError> {
        let mut found = Vec::new();
        if !self.tokens.eat(TokenKind::Lparen) {
            return Ok(found);
        }
        while !self.tokens.check(TokenKind::Rparen) && !self.tokens.check(TokenKind::Eof) {
            self.attributes();
            if ["params", "out", "ref", "in", "this"]
                .iter()
                .any(|k| self.tokens.keyword(k))
            {
                self.tokens.skip();
            }
            let Some(type_name) = self.try_type_reference()? else {
                break;
            };
            let name = if self.tokens.check(TokenKind::Identifier) {
                self.tokens.advance()
            } else {
                JsString::from("arg")
            };
            let has_default = self.tokens.eat(TokenKind::Equals);
            if has_default {
                self.skip_expression();
            }
            found.push(ParameterInfo {
                name,
                type_name,
                has_default,
            });
            if !self.tokens.eat(TokenKind::Comma) {
                break;
            }
        }
        self.tokens.eat(TokenKind::Rparen);
        Ok(found)
    }

    /// Whether the property has a getter and a setter.
    fn property_accessors(&mut self) -> (bool, bool) {
        let (mut has_getter, mut has_setter) = (false, false);
        self.tokens.skip(); // {
        while !self.tokens.check(TokenKind::Rbrace) && !self.tokens.check(TokenKind::Eof) {
            self.modifiers(); // `private set`
            let named = |word: &str| {
                self.tokens.keyword(word) || self.tokens.check_value(TokenKind::Identifier, word)
            };
            let getter = named("get");
            let setter = named("set") || self.tokens.check_value(TokenKind::Identifier, "init");
            if !getter && !setter {
                self.skip_unread();
                continue;
            }
            has_getter |= getter;
            has_setter |= !getter;
            self.tokens.skip();
            if self.tokens.check(TokenKind::Lbrace) {
                self.skip_brace_group();
            } else if self.tokens.eat(TokenKind::Arrow) {
                self.skip_to_semicolon_or_brace();
            } else {
                self.tokens.eat(TokenKind::Semicolon);
            }
        }
        self.tokens.eat(TokenKind::Rbrace);
        // An auto-property with an initializer: `} = value;`
        if self.tokens.eat(TokenKind::Equals) {
            self.skip_expression();
        }
        self.tokens.eat(TokenKind::Semicolon);
        (has_getter, has_setter)
    }
}
