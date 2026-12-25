//! `intelligence/csharp-tokenizer.ts`: the token stream the deep C# parser reads. Comments,
//! preprocessor lines and the insides of string literals are out of the way by the time it sees
//! it. Text is UTF-16 code units, as the original reads it.

use sb_js::JsString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    Identifier,
    Lbrace,
    Rbrace,
    Lparen,
    Rparen,
    Lbracket,
    Rbracket,
    Lt,
    Gt,
    Semicolon,
    Colon,
    Comma,
    Dot,
    Equals,
    /// `=>`
    Arrow,
    Question,
    String,
    Number,
    Operator,
    Eof,
}

impl TokenKind {
    /// The name the original writes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::Identifier => "identifier",
            Self::Lbrace => "lbrace",
            Self::Rbrace => "rbrace",
            Self::Lparen => "lparen",
            Self::Rparen => "rparen",
            Self::Lbracket => "lbracket",
            Self::Rbracket => "rbracket",
            Self::Lt => "lt",
            Self::Gt => "gt",
            Self::Semicolon => "semicolon",
            Self::Colon => "colon",
            Self::Comma => "comma",
            Self::Dot => "dot",
            Self::Equals => "equals",
            Self::Arrow => "arrow",
            Self::Question => "question",
            Self::String => "string",
            Self::Number => "number",
            Self::Operator => "operator",
            Self::Eof => "eof",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub value: JsString,
    pub line: usize,
    pub col: usize,
}

const KEYWORDS: &[&str] = &[
    "abstract",
    "as",
    "base",
    "bool",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "checked",
    "class",
    "const",
    "continue",
    "decimal",
    "default",
    "delegate",
    "do",
    "double",
    "else",
    "enum",
    "event",
    "explicit",
    "extern",
    "false",
    "finally",
    "fixed",
    "float",
    "for",
    "foreach",
    "goto",
    "if",
    "implicit",
    "in",
    "int",
    "interface",
    "internal",
    "is",
    "lock",
    "long",
    "namespace",
    "new",
    "null",
    "object",
    "operator",
    "out",
    "override",
    "params",
    "partial",
    "private",
    "protected",
    "public",
    "readonly",
    "ref",
    "return",
    "sbyte",
    "sealed",
    "short",
    "sizeof",
    "stackalloc",
    "static",
    "string",
    "struct",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "uint",
    "ulong",
    "unchecked",
    "unsafe",
    "ushort",
    "using",
    "var",
    "virtual",
    "void",
    "volatile",
    "where",
    "while",
    "yield",
    "async",
    "await",
    "record",
];

fn is(unit: u16, c: u8) -> bool {
    unit == u16::from(c)
}

fn ascii(unit: u16) -> u8 {
    u8::try_from(unit).ok().filter(u8::is_ascii).unwrap_or(0)
}

fn is_ident_start(unit: u16) -> bool {
    let c = ascii(unit);
    c.is_ascii_alphabetic() || c == b'_' || c == b'@'
}

fn is_digit(unit: u16) -> bool {
    ascii(unit).is_ascii_digit()
}

fn is_ident_part(unit: u16) -> bool {
    is_ident_start(unit) || is_digit(unit)
}

struct Lexer<'a> {
    source: &'a [u16],
    tokens: Vec<Token>,
    i: usize,
    line: usize,
    col: usize,
}

impl Lexer<'_> {
    fn at(&self, i: usize) -> Option<u16> {
        self.source.get(i).copied()
    }

    fn at_is(&self, i: usize, c: u8) -> bool {
        self.at(i).is_some_and(|u| is(u, c))
    }

    fn newline_or_column(&mut self, unit: u16) {
        if is(unit, b'\n') {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
    }

    fn push(&mut self, kind: TokenKind, value: Vec<u16>, line: usize, col: usize) {
        self.tokens.push(Token {
            kind,
            value: JsString::from_units(value),
            line,
            col,
        });
    }

    fn skip_line(&mut self) {
        while self.at(self.i).is_some_and(|u| !is(u, b'\n')) {
            self.i += 1;
        }
    }

    fn block_comment(&mut self) {
        self.i += 2;
        self.col += 2;
        while let Some(unit) = self.at(self.i) {
            if is(unit, b'*') && self.at_is(self.i + 1, b'/') {
                self.i += 2;
                self.col += 2;
                break;
            }
            self.newline_or_column(unit);
            self.i += 1;
        }
    }

    /// An escape and the unit after it, whatever that is.
    fn escape(&mut self, unit: u16, into: &mut Vec<u16>) {
        into.push(unit);
        into.extend(self.at(self.i + 1));
        self.i += 2;
        self.col += 2;
    }

    fn string(&mut self) {
        let (start_line, start_col) = (self.line, self.col);
        self.i += 1;
        self.col += 1;
        let verbatim = self.i >= 2 && self.at_is(self.i - 2, b'@');
        let mut text = vec![u16::from(b'"')];
        while let Some(unit) = self.at(self.i) {
            if is(unit, b'\\') && !verbatim {
                self.escape(unit, &mut text);
                continue;
            }
            if is(unit, b'"') {
                if verbatim && self.at_is(self.i + 1, b'"') {
                    text.extend([u16::from(b'"'); 2]);
                    self.i += 2;
                    self.col += 2;
                    continue;
                }
                text.push(u16::from(b'"'));
                self.i += 1;
                self.col += 1;
                break;
            }
            self.newline_or_column(unit);
            text.push(unit);
            self.i += 1;
        }
        self.push(TokenKind::String, text, start_line, start_col);
    }

    fn character(&mut self) {
        let (start_line, start_col) = (self.line, self.col);
        self.i += 1;
        self.col += 1;
        let mut text = vec![u16::from(b'\'')];
        while let Some(unit) = self.at(self.i).filter(|&u| !is(u, b'\'')) {
            if is(unit, b'\\') {
                self.escape(unit, &mut text);
                continue;
            }
            text.push(unit);
            self.i += 1;
            self.col += 1;
        }
        if self.i < self.source.len() {
            text.push(u16::from(b'\''));
            self.i += 1;
            self.col += 1;
        }
        self.push(TokenKind::String, text, start_line, start_col);
    }

    fn run_of(&mut self, part: impl Fn(u16) -> bool) -> Vec<u16> {
        let mut word = Vec::new();
        while let Some(unit) = self.at(self.i).filter(|&u| part(u)) {
            word.push(unit);
            self.i += 1;
            self.col += 1;
        }
        word
    }

    fn step(&mut self, ch: u16) {
        if is(ch, b' ') || is(ch, b'\t') || is(ch, b'\r') {
            self.i += 1;
            self.col += 1;
            return;
        }
        if is(ch, b'\n') {
            self.i += 1;
            self.line += 1;
            self.col = 1;
            return;
        }
        if is(ch, b'/') && self.at_is(self.i + 1, b'/') {
            return self.skip_line();
        }
        if is(ch, b'/') && self.at_is(self.i + 1, b'*') {
            return self.block_comment();
        }
        if is(ch, b'"') {
            return self.string();
        }
        if is(ch, b'\'') {
            return self.character();
        }
        if is(ch, b'#') {
            return self.skip_line();
        }
        let start_col = self.col;
        if is_ident_start(ch) {
            let word = self.run_of(is_ident_part);
            let keyword = KEYWORDS
                .iter()
                .any(|k| k.encode_utf16().eq(word.iter().copied()));
            let kind = if keyword {
                TokenKind::Keyword
            } else {
                TokenKind::Identifier
            };
            return self.push(kind, word, self.line, start_col);
        }
        if is_digit(ch) || (is(ch, b'.') && self.at(self.i + 1).is_some_and(is_digit)) {
            let number = self.run_of(|u| {
                is_digit(u)
                    || matches!(ascii(u), b'.' | b'_')
                    || b"xXbBoOuUlLfFdDmM".contains(&ascii(u))
            });
            return self.push(TokenKind::Number, number, self.line, start_col);
        }
        let mut kind = match ascii(ch) {
            b'{' => TokenKind::Lbrace,
            b'}' => TokenKind::Rbrace,
            b'(' => TokenKind::Lparen,
            b')' => TokenKind::Rparen,
            b'[' => TokenKind::Lbracket,
            b']' => TokenKind::Rbracket,
            b'<' => TokenKind::Lt,
            b'>' => TokenKind::Gt,
            b';' => TokenKind::Semicolon,
            b':' => TokenKind::Colon,
            b',' => TokenKind::Comma,
            b'.' => TokenKind::Dot,
            b'?' => TokenKind::Question,
            b'=' => TokenKind::Equals,
            _ => TokenKind::Operator,
        };
        let mut value = vec![ch];
        if kind == TokenKind::Equals && self.at_is(self.i + 1, b'>') {
            kind = TokenKind::Arrow;
            value.push(u16::from(b'>'));
        }
        self.i += value.len();
        self.col += value.len();
        self.push(kind, value, self.line, start_col);
    }
}

pub fn tokenize(source: &[u16]) -> Vec<Token> {
    let mut lexer = Lexer {
        source,
        tokens: Vec::new(),
        i: 0,
        line: 1,
        col: 1,
    };
    while let Some(ch) = lexer.at(lexer.i) {
        lexer.step(ch);
    }
    let (line, col) = (lexer.line, lexer.col);
    lexer.push(TokenKind::Eof, Vec::new(), line, col);
    lexer.tokens
}
