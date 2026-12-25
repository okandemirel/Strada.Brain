//! The parser's cursor over the tokens.

use sb_js::JsString;

use crate::intelligence::csharp_tokenizer::{Token, TokenKind};

pub(super) struct Cursor {
    tokens: Vec<Token>,
    pub(super) pos: usize,
    /// What `peek` gives past the end.
    end: Token,
}

impl Cursor {
    pub(super) fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            end: Token {
                kind: TokenKind::Eof,
                value: JsString::new(),
                line: 0,
                col: 0,
            },
        }
    }

    pub(super) fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&self.end)
    }

    pub(super) fn kind(&self) -> TokenKind {
        self.peek().kind
    }

    /// Steps over one token, the last one excepted.
    pub(super) fn skip(&mut self) {
        if self.kind() != TokenKind::Eof {
            self.pos += 1;
        }
    }

    pub(super) fn advance(&mut self) -> JsString {
        let value = self.peek().value.clone();
        self.skip();
        value
    }

    pub(super) fn check(&self, kind: TokenKind) -> bool {
        self.kind() == kind
    }

    pub(super) fn check_value(&self, kind: TokenKind, value: &str) -> bool {
        let tok = self.peek();
        tok.kind == kind && tok.value == value
    }

    pub(super) fn keyword(&self, word: &str) -> bool {
        self.check_value(TokenKind::Keyword, word)
    }

    pub(super) fn eat(&mut self, kind: TokenKind) -> bool {
        let found = self.check(kind);
        if found {
            self.skip();
        }
        found
    }

    pub(super) fn eat_keyword(&mut self, word: &str) -> bool {
        let found = self.keyword(word);
        if found {
            self.skip();
        }
        found
    }

    /// The kind of the token `offset` ahead, if there is one.
    pub(super) fn ahead(&self, offset: usize) -> Option<TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| t.kind)
    }

    /// The line of the token just read.
    pub(super) fn last_line(&self) -> Option<usize> {
        self.pos
            .checked_sub(1)
            .and_then(|i| self.tokens.get(i))
            .map(|t| t.line)
    }
}
