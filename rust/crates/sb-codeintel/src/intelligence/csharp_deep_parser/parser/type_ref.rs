//! Type references, generic lists and base lists.

use sb_js::{JsError, JsString};

use super::{Parser, stack};
use crate::depth::deeper;
use crate::intelligence::csharp_tokenizer::TokenKind;

const BUILTIN_TYPES: &[&str] = &[
    "void", "int", "string", "bool", "float", "double", "byte", "char", "long", "short", "decimal",
    "object", "uint", "ulong", "ushort", "sbyte", "var",
];

impl Parser {
    pub(super) fn type_reference(&mut self) -> Result<JsString, JsError> {
        let found = self.try_type_reference()?;
        Ok(found.unwrap_or_else(|| JsString::from("unknown")))
    }

    pub(super) fn try_type_reference(&mut self) -> Result<Option<JsString>, JsError> {
        let start = self.tokens.pos;
        if ["ref", "out", "in"].iter().any(|k| self.tokens.keyword(k)) {
            let mut name = self.tokens.advance();
            self.tokens.eat_keyword("readonly");
            let inner = deeper(
                self,
                |p| &mut p.stack,
                stack::REF,
                |p| p.try_type_reference(),
            )?;
            let Some(inner) = inner else {
                self.tokens.pos = start;
                return Ok(None);
            };
            name.push_str(" ");
            name.push(&inner);
            return Ok(Some(name));
        }
        let head = if self.tokens.check(TokenKind::Lparen) {
            deeper(self, |p| &mut p.stack, stack::TUPLE, |p| p.tuple_type())?
        } else {
            self.named_type()
        };
        let Some(mut name) = head else {
            return Ok(None);
        };
        while self.tokens.check(TokenKind::Lbracket)
            && self.tokens.ahead(1) == Some(TokenKind::Rbracket)
        {
            self.tokens.skip();
            self.tokens.skip();
            name.push_str("[]");
        }
        if self.tokens.eat(TokenKind::Question) {
            name.push_str("?");
        }
        Ok(Some(name))
    }

    fn named_type(&mut self) -> Option<JsString> {
        let tok = self.tokens.peek();
        let builtin =
            tok.kind == TokenKind::Keyword && BUILTIN_TYPES.iter().any(|t| tok.value == *t);
        if tok.kind != TokenKind::Identifier && !builtin {
            return None;
        }
        let mut name = self.tokens.advance();
        // A qualified name: `A.B.C`.
        while self.tokens.check(TokenKind::Dot)
            && self.tokens.ahead(1) == Some(TokenKind::Identifier)
        {
            self.tokens.skip();
            name.push_str(".");
            name.push(&self.tokens.advance());
        }
        if let Some(generic) = self.generic_args() {
            name.push(&generic);
        }
        Some(name)
    }

    /// `(int Count, string Label)`: two elements at least, or it is not a tuple.
    fn tuple_type(&mut self) -> Result<Option<JsString>, JsError> {
        let start = self.tokens.pos;
        self.tokens.skip(); // (
        let mut text = JsString::from("(");
        let mut elements = 0_usize;
        while let Some(element) = self.try_type_reference()? {
            if elements > 0 {
                text.push_str(", ");
            }
            text.push(&element);
            elements += 1;
            if self.tokens.check(TokenKind::Identifier) {
                text.push_str(" ");
                text.push(&self.tokens.advance());
            }
            if !self.tokens.eat(TokenKind::Comma) {
                break;
            }
        }
        if elements < 2 || !self.tokens.eat(TokenKind::Rparen) {
            self.tokens.pos = start;
            return Ok(None);
        }
        text.push_str(")");
        Ok(Some(text))
    }

    /// `<...>` as written, or nothing where `;` or `{` shows it was a comparison.
    pub(super) fn generic_args(&mut self) -> Option<JsString> {
        if !self.tokens.check(TokenKind::Lt) {
            return None;
        }
        let start = self.tokens.pos;
        self.tokens.skip(); // <
        let mut depth = 1_usize;
        let mut result = JsString::from("<");
        while depth > 0 && !self.tokens.check(TokenKind::Eof) {
            match self.tokens.kind() {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt => depth -= 1,
                TokenKind::Semicolon | TokenKind::Lbrace => {
                    self.tokens.pos = start;
                    return None;
                }
                _ => {}
            }
            let comma = self.tokens.check(TokenKind::Comma) && depth == 1;
            let value = self.tokens.advance();
            if comma {
                result.push_str(", ");
            } else {
                result.push(&value);
            }
        }
        Some(result)
    }

    pub(super) fn generic_params(&mut self) -> Vec<JsString> {
        let mut found = Vec::new();
        if !self.tokens.eat(TokenKind::Lt) {
            return found;
        }
        while !self.tokens.check(TokenKind::Gt) && !self.tokens.check(TokenKind::Eof) {
            self.attributes();
            if self.tokens.keyword("in") || self.tokens.keyword("out") {
                self.tokens.skip(); // variance
            }
            if self.tokens.check(TokenKind::Identifier) {
                found.push(self.tokens.advance());
            }
            if !self.tokens.eat(TokenKind::Comma) {
                break;
            }
        }
        self.tokens.eat(TokenKind::Gt);
        found
    }

    pub(super) fn base_list(&mut self) -> Result<Vec<JsString>, JsError> {
        let mut found = Vec::new();
        if !self.tokens.eat(TokenKind::Colon) {
            return Ok(found);
        }
        while let Some(name) = self.try_type_reference()? {
            found.push(name);
            self.skip_paren_group(); // arguments to a base primary constructor
            if !self.tokens.eat(TokenKind::Comma) {
                break;
            }
        }
        Ok(found)
    }
}
