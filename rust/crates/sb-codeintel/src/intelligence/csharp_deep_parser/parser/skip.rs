//! Stepping over what is not read.

use sb_js::JsString;

use super::Parser;
use crate::intelligence::csharp_tokenizer::TokenKind;

impl Parser {
    /// Steps over what no rule read. A brace there opens some member's body, taken whole: its
    /// closing brace would otherwise end the type around it.
    pub(super) fn skip_unread(&mut self) {
        if self.tokens.check(TokenKind::Lbrace) {
            self.skip_brace_group();
        } else {
            self.tokens.skip();
        }
    }

    pub(super) fn skip_where_constraints(&mut self) {
        while self.tokens.eat_keyword("where") {
            while !matches!(
                self.tokens.kind(),
                TokenKind::Lbrace | TokenKind::Semicolon | TokenKind::Eof | TokenKind::Arrow
            ) && !self.tokens.keyword("where")
            {
                self.tokens.skip();
            }
        }
    }

    /// Steps over a method's body and gives its length in lines.
    pub(super) fn skip_body(&mut self) -> usize {
        if self.tokens.eat(TokenKind::Arrow) {
            self.skip_to_semicolon_or_brace();
            return 1;
        }
        if self.tokens.check(TokenKind::Lbrace) {
            let start = self.tokens.peek().line;
            self.skip_brace_group();
            let end = self.tokens.last_line().unwrap_or(start);
            return end.saturating_sub(start).max(1);
        }
        self.tokens.eat(TokenKind::Semicolon);
        0
    }

    fn skip_group(&mut self, open: TokenKind, close: TokenKind) {
        if !self.tokens.eat(open) {
            return;
        }
        let mut depth = 1_usize;
        while depth > 0 && !self.tokens.check(TokenKind::Eof) {
            if self.tokens.check(open) {
                depth += 1;
            } else if self.tokens.check(close) {
                depth -= 1;
            }
            if depth > 0 {
                self.tokens.skip();
            }
        }
        self.tokens.eat(close);
    }

    pub(super) fn skip_brace_group(&mut self) {
        self.skip_group(TokenKind::Lbrace, TokenKind::Rbrace);
    }

    pub(super) fn skip_paren_group(&mut self) {
        self.skip_group(TokenKind::Lparen, TokenKind::Rparen);
    }

    pub(super) fn skip_bracket_group(&mut self) {
        // The closing bracket is taken in the loop, which leaves the same position.
        self.skip_group(TokenKind::Lbracket, TokenKind::Rbracket);
    }

    /// Up to the `,`, `;`, `)` or `}` that ends an expression.
    pub(super) fn skip_expression(&mut self) {
        let (mut parens, mut braces) = (0_usize, 0_usize);
        while !self.tokens.check(TokenKind::Eof) {
            match self.tokens.kind() {
                TokenKind::Lparen => parens += 1,
                TokenKind::Rparen if parens == 0 => return,
                TokenKind::Rparen => parens -= 1,
                TokenKind::Lbrace => braces += 1,
                TokenKind::Rbrace if braces == 0 => return,
                TokenKind::Rbrace => braces -= 1,
                TokenKind::Comma | TokenKind::Semicolon if parens == 0 && braces == 0 => return,
                _ => {}
            }
            self.tokens.skip();
        }
    }

    pub(super) fn skip_to_semicolon_or_brace(&mut self) {
        let mut depth = 0_usize;
        while !self.tokens.check(TokenKind::Eof) {
            if self.tokens.check(TokenKind::Lbrace) {
                depth += 1;
            }
            if self.tokens.check(TokenKind::Rbrace) {
                if depth == 0 {
                    return;
                }
                depth -= 1;
            }
            if self.tokens.check(TokenKind::Semicolon) && depth == 0 {
                self.tokens.skip();
                return;
            }
            self.tokens.skip();
        }
    }

    /// The tokens between parentheses, each followed by a space, trimmed.
    pub(super) fn capture_paren_content(&mut self) -> JsString {
        let mut content = Vec::new();
        if !self.tokens.eat(TokenKind::Lparen) {
            return JsString::new();
        }
        let mut depth = 1_usize;
        while depth > 0 && !self.tokens.check(TokenKind::Eof) {
            if self.tokens.check(TokenKind::Lparen) {
                depth += 1;
            }
            if self.tokens.check(TokenKind::Rparen) {
                depth -= 1;
                if depth == 0 {
                    self.tokens.skip();
                    break;
                }
            }
            content.extend_from_slice(self.tokens.advance().units());
            content.push(u16::from(b' '));
        }
        JsString::from_units(sb_js::trim_units(&content).to_vec())
    }

    pub(super) fn qualified_name(&mut self) -> JsString {
        let mut name = self.tokens.peek().value.clone();
        // At the end there is nothing to step over.
        self.tokens.skip();
        while self.tokens.eat(TokenKind::Dot) {
            name.push_str(".");
            name.push(&self.tokens.advance());
        }
        name
    }
}
