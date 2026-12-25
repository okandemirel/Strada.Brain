//! `src/security/shell-lexer.ts`: a line read the way bash reads it, with every construct this
//! reader does not model reported as a hazard.
//!
//! Every character the reader acts on is ASCII, so it walks bytes and copies a whole character
//! wherever the original copies one code unit of it.

// Positions here are byte positions; no length here reaches data.
#![allow(clippy::disallowed_methods)]

use sb_js::{JsError, is_js_space};

use crate::re::{fixed, test};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellWord {
    /// The word after bash quote removal; `$NAME` and substitutions stay as written.
    pub value: String,
    /// The word exactly as written.
    pub raw: String,
    /// Parameters the word expands; a complex `${…}` is listed whole.
    pub expands: Vec<String>,
    /// The word holds an unquoted `*`, `?` or `[`.
    pub glob: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellOperator {
    Pipe,
    PipeBoth,
    And,
    Or,
    Semicolon,
    Background,
    Newline,
}

impl ShellOperator {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pipe => "|",
            Self::PipeBoth => "|&",
            Self::And => "&&",
            Self::Or => "||",
            Self::Semicolon => ";",
            Self::Background => "&",
            Self::Newline => "newline",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellHazard {
    Newline,
    Background,
    Substitution,
    Redirection,
    Grouping,
    Comment,
    Tilde,
    AnsiQuote,
    Unterminated,
    CmdQuoting,
    CmdExpansion,
}

impl ShellHazard {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Newline => "newline",
            Self::Background => "background",
            Self::Substitution => "substitution",
            Self::Redirection => "redirection",
            Self::Grouping => "grouping",
            Self::Comment => "comment",
            Self::Tilde => "tilde",
            Self::AnsiQuote => "ansi-quote",
            Self::Unterminated => "unterminated",
            Self::CmdQuoting => "cmd-quoting",
            Self::CmdExpansion => "cmd-expansion",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellLex {
    /// Simple commands in order; `operators[i]` joins `commands[i]` and `commands[i + 1]`.
    pub commands: Vec<Vec<ShellWord>>,
    pub operators: Vec<ShellOperator>,
    /// Targets of output redirections, as values.
    pub redirect_targets: Vec<String>,
    /// The commands inside `$(…)`, backticks and `<(…)`, each read on its own.
    pub nested: Vec<ShellLex>,
    /// A set, in the order its members were first added.
    pub hazards: Vec<ShellHazard>,
}

impl ShellLex {
    pub fn has(&self, hazard: ShellHazard) -> bool {
        self.hazards.contains(&hazard)
    }
}

const MAX_DEPTH: usize = 8;

fixed!(CMD_EXPANSION, r"%[^%\s]+%", "");

/// `/%[^%\s]+%/.test(text)`.
pub(crate) fn holds_cmd_expansion(text: &str) -> Result<bool, JsError> {
    test(&CMD_EXPANSION, text)
}

fn at(bytes: &[u8], i: usize) -> u8 {
    bytes.get(i).copied().unwrap_or(0)
}

/// The position of `byte` at or after `from`.
fn find(bytes: &[u8], byte: u8, from: usize) -> Option<usize> {
    let rest = bytes.get(from..)?;
    rest.iter().position(|&b| b == byte).map(|p| p + from)
}

fn part(text: &str, from: usize, to: usize) -> &str {
    text.get(from..to).unwrap_or_default()
}

/// The character at `i`, empty at the end.
fn char_at(text: &str, i: usize) -> &str {
    let len = text
        .get(i..)
        .and_then(|r| r.chars().next())
        .map_or(0, char::len_utf8);
    part(text, i, i + len)
}

/// Index of the `)` closing a `(` opened just before `from`.
fn closing_paren(text: &str, from: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut depth = 1usize;
    let mut j = from;
    while j < b.len() {
        match at(b, j) {
            b'\\' => j += 1,
            b'\'' => j = find(b, b'\'', j + 1)?,
            b'"' => {
                j += 1;
                while j < b.len() && at(b, j) != b'"' {
                    j += if at(b, j) == b'\\' { 2 } else { 1 };
                }
                if j >= b.len() {
                    return None;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn closing_backtick(text: &str, from: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut j = from;
    while j < b.len() {
        match at(b, j) {
            b'\\' => j += 1,
            b'`' => return Some(j),
            _ => {}
        }
        j += 1;
    }
    None
}

/// `lexShell(command, { cmd })`; `None` reads as cmd.exe would on Windows alone.
pub fn lex_shell(command: &str, cmd: Option<bool>) -> Result<ShellLex, JsError> {
    lex(command, cmd.unwrap_or(cfg!(windows)), 0)
}

struct Draft {
    value: String,
    start: usize,
    expands: Vec<String>,
    glob: bool,
}

struct Lexer<'a> {
    command: &'a str,
    cmd: bool,
    depth: usize,
    out: ShellLex,
    words: Vec<ShellWord>,
    current: Option<Draft>,
    /// The next word is a redirection target: empty when none is pending.
    pending_redirect: String,
    i: usize,
}

impl Lexer<'_> {
    fn hazard(&mut self, hazard: ShellHazard) {
        if !self.out.has(hazard) {
            self.out.hazards.push(hazard);
        }
    }

    fn word(&mut self) -> &mut Draft {
        let start = self.i;
        self.current.get_or_insert_with(|| Draft {
            value: String::new(),
            start,
            expands: Vec::new(),
            glob: false,
        })
    }

    fn put(&mut self, text: &str) {
        self.word().value.push_str(text);
    }

    fn end_word(&mut self) {
        let Some(draft) = self.current.take() else {
            return;
        };
        let done = ShellWord {
            raw: part(self.command, draft.start, self.i).to_owned(),
            value: draft.value,
            expands: draft.expands,
            glob: draft.glob,
        };
        if self.pending_redirect.is_empty() {
            self.words.push(done);
        } else {
            if self.pending_redirect.contains('>') {
                self.out.redirect_targets.push(done.value);
            }
            self.pending_redirect.clear();
        }
    }

    fn end_command(&mut self, op: Option<ShellOperator>) {
        self.end_word();
        self.pending_redirect.clear();
        self.out.commands.push(std::mem::take(&mut self.words));
        self.out.operators.extend(op);
    }

    fn substitute(&mut self, inner: &str) -> Result<(), JsError> {
        self.hazard(ShellHazard::Substitution);
        if self.depth >= MAX_DEPTH {
            self.hazard(ShellHazard::Unterminated);
            return Ok(());
        }
        let sub = lex(inner, self.cmd, self.depth + 1)?;
        for &h in &sub.hazards {
            self.hazard(h);
        }
        self.out.nested.push(sub);
        Ok(())
    }

    /// The substitution starting here, whose body starts at `from` and ends before `end`.
    fn take_substitution(&mut self, from: usize, end: Option<usize>) -> Result<(), JsError> {
        let command = self.command;
        if end.is_none() {
            self.hazard(ShellHazard::Unterminated);
        }
        let stop = end.map_or(command.len(), |e| e + 1);
        self.substitute(part(command, from, end.unwrap_or(command.len())))?;
        let written = part(command, self.i, stop);
        self.put(written);
        self.i = stop;
        Ok(())
    }

    /// `$(…)`, `<(…)`, `>(…)` starting at i, whose `(` is at `open`.
    fn paren_substitution(&mut self, open: usize) -> Result<(), JsError> {
        self.word();
        let end = closing_paren(self.command, open + 1);
        self.take_substitution(open + 1, end)
    }

    fn backtick(&mut self) -> Result<(), JsError> {
        self.word();
        let end = closing_backtick(self.command, self.i + 1);
        self.take_substitution(self.i + 1, end)
    }

    fn dollar(&mut self, quoted: bool) -> Result<(), JsError> {
        let command = self.command;
        let b = command.as_bytes();
        let i = self.i;
        let next = at(b, i + 1);
        if next == b'(' {
            return self.paren_substitution(i + 1);
        }
        self.word();
        if next == b'{' {
            let Some(end) = find(b, b'}', i + 2) else {
                self.hazard(ShellHazard::Unterminated);
                self.put(part(command, i, command.len()));
                self.i = command.len();
                return Ok(());
            };
            let inner = part(command, i + 2, end);
            let simple = !inner.is_empty()
                && (name_len(inner) == inner.len()
                    || inner.bytes().all(|c| c.is_ascii_digit())
                    || matches!(inner, "@" | "*" | "#" | "?" | "$" | "!" | "-"));
            self.word().expands.push(if simple {
                inner.to_owned()
            } else {
                format!("${{{inner}}}")
            });
            if inner.contains("$(") || inner.contains('`') {
                self.substitute(inner)?;
            }
            self.put(part(command, i, end + 1));
            self.i = end + 1;
            return Ok(());
        }
        if !quoted && (next == b'\'' || next == b'"') {
            self.hazard(ShellHazard::AnsiQuote);
            self.i += 1;
            return Ok(());
        }
        let rest = part(command, i + 1, command.len());
        let len = match next {
            b'0'..=b'9' | b'@' | b'*' | b'#' | b'?' | b'$' | b'!' | b'-' => 1,
            _ => name_len(rest),
        };
        if len > 0 {
            let name = part(rest, 0, len);
            self.word().expands.push(name.to_owned());
            self.put("$");
            self.put(name);
            self.i += 1 + len;
            return Ok(());
        }
        self.put("$");
        self.i += 1;
        Ok(())
    }

    fn double_quoted(&mut self) -> Result<(), JsError> {
        let command = self.command;
        let b = command.as_bytes();
        self.word();
        self.i += 1;
        while self.i < b.len() && at(b, self.i) != b'"' {
            let c = at(b, self.i);
            let next = at(b, self.i + 1);
            if c == b'\\' && matches!(next, b'$' | b'`' | b'"' | b'\\' | b'\n') {
                if next != b'\n' {
                    self.put(char_at(command, self.i + 1));
                }
                self.i += 2;
            } else if c == b'$' {
                self.dollar(true)?;
            } else if c == b'`' {
                self.backtick()?;
            } else {
                let one = char_at(command, self.i);
                self.put(one);
                self.i += one.len();
            }
        }
        if self.i >= b.len() {
            self.hazard(ShellHazard::Unterminated);
        } else {
            self.i += 1;
        }
        Ok(())
    }

    fn redirection(&mut self) {
        self.hazard(ShellHazard::Redirection);
        let command = self.command;
        let b = command.as_bytes();
        // A bare descriptor number (`2>`) belongs to the operator, not the words.
        let descriptor = self.current.as_ref().is_some_and(|draft| {
            let written = part(command, draft.start, self.i);
            !written.is_empty() && written.bytes().all(|c| c.is_ascii_digit())
        });
        if descriptor {
            self.current = None;
        } else {
            self.end_word();
        }
        let mut len = 0;
        while matches!(at(b, self.i + len), b'<' | b'>' | b'&' | b'|' | b'-') {
            len += 1;
        }
        let op = part(command, self.i, self.i + len.max(1));
        self.i += op.len();
        if op.ends_with('&') {
            // `2>&1`, `>&-`: a descriptor, not a file.
            let digits = part(command, self.i, command.len())
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            let fd = if digits > 0 {
                digits
            } else {
                usize::from(at(b, self.i) == b'-')
            };
            let after = part(command, self.i + fd, command.len()).chars().next();
            let ends = after.is_none_or(|c| is_js_space(c) || ";&|<>()".contains(c));
            if fd > 0 && ends {
                self.i += fd;
                return;
            }
        }
        op.clone_into(&mut self.pending_redirect);
    }

    fn run(&mut self) -> Result<(), JsError> {
        let command = self.command;
        let b = command.as_bytes();
        while self.i < b.len() {
            let c = at(b, self.i);
            let next = at(b, self.i + 1);
            match c {
                b' ' | b'\t' => {
                    self.end_word();
                    self.i += 1;
                }
                b'\r' | b'\n' => {
                    self.end_command(Some(ShellOperator::Newline));
                    self.i += if c == b'\r' && next == b'\n' { 2 } else { 1 };
                }
                b';' => {
                    self.end_command(Some(ShellOperator::Semicolon));
                    self.i += 1;
                }
                b'&' if next == b'&' => {
                    self.end_command(Some(ShellOperator::And));
                    self.i += 2;
                }
                b'&' if next == b'>' => self.redirection(),
                b'&' => {
                    self.hazard(ShellHazard::Background);
                    self.end_command(Some(ShellOperator::Background));
                    self.i += 1;
                }
                b'|' => {
                    let (op, len) = match next {
                        b'|' => (ShellOperator::Or, 2),
                        b'&' => (ShellOperator::PipeBoth, 2),
                        _ => (ShellOperator::Pipe, 1),
                    };
                    self.end_command(Some(op));
                    self.i += len;
                }
                b'<' | b'>' if next == b'(' => self.paren_substitution(self.i + 1)?,
                b'<' | b'>' => self.redirection(),
                b'(' | b')' | b'{' | b'}' => {
                    // A group or a brace expansion: what follows is read as a new command.
                    self.hazard(ShellHazard::Grouping);
                    self.end_command(Some(ShellOperator::Semicolon));
                    self.i += 1;
                }
                b'#' if self.current.is_none() => {
                    self.hazard(ShellHazard::Comment);
                    let rest = part(command, self.i, command.len());
                    self.i = rest
                        .find(['\r', '\n'])
                        .map_or(command.len(), |eol| self.i + eol);
                }
                b'\\' => {
                    let escaped = char_at(command, self.i + 1);
                    if escaped.is_empty() {
                        self.put("\\");
                        self.i += 1;
                    } else {
                        if self.cmd
                            && matches!(
                                next,
                                b'&' | b'|' | b'<' | b'>' | b'(' | b')' | b'^' | b'%' | b'"'
                            )
                        {
                            self.hazard(ShellHazard::CmdQuoting);
                        }
                        // `\<newline>` is a line continuation.
                        if next != b'\n' {
                            self.put(escaped);
                        }
                        self.i += 1 + escaped.len();
                    }
                }
                b'\'' => {
                    let end = find(b, b'\'', self.i + 1);
                    let body = part(command, self.i + 1, end.unwrap_or(command.len()));
                    if end.is_none() {
                        self.hazard(ShellHazard::Unterminated);
                    }
                    // cmd.exe reads single-quoted text as unquoted.
                    if self.cmd && body.contains(['"', '&', '|', '<', '>']) {
                        self.hazard(ShellHazard::CmdQuoting);
                    }
                    self.put(body);
                    self.i = end.map_or(command.len(), |e| e + 1);
                }
                b'"' => self.double_quoted()?,
                b'`' => self.backtick()?,
                b'$' => self.dollar(false)?,
                _ => {
                    if c == b'~'
                        && self
                            .current
                            .as_ref()
                            .is_none_or(|open| open.value.ends_with(['=', ':']))
                    {
                        self.hazard(ShellHazard::Tilde);
                    }
                    if matches!(c, b'*' | b'?' | b'[') {
                        self.word().glob = true;
                    }
                    let one = char_at(command, self.i);
                    self.put(one);
                    self.i += one.len();
                }
            }
        }
        self.end_command(None);
        Ok(())
    }
}

/// The length of the `[A-Za-z_]\w*` at the start of `text`.
fn name_len(text: &str) -> usize {
    if !text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return 0;
    }
    text.bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
        .count()
}

fn lex(command: &str, cmd: bool, depth: usize) -> Result<ShellLex, JsError> {
    let mut lexer = Lexer {
        command,
        cmd,
        depth,
        out: ShellLex::default(),
        words: Vec::new(),
        current: None,
        pending_redirect: String::new(),
        i: 0,
    };
    if command.contains(['\r', '\n']) {
        lexer.hazard(ShellHazard::Newline);
    }
    if cmd {
        if holds_cmd_expansion(command)? {
            lexer.hazard(ShellHazard::CmdExpansion);
        }
        // cmd.exe does not honour `\"`, and `^"` is a literal quote to it.
        if command.contains("\\\"") || command.contains("^\"") {
            lexer.hazard(ShellHazard::CmdQuoting);
        }
    }
    lexer.run()?;
    Ok(lexer.out)
}

/// The simple commands of a line that is nothing more: no hazard, and only the given operators
/// between non-empty commands.
pub fn plain_commands(
    command: &str,
    joiners: &[ShellOperator],
    cmd: Option<bool>,
) -> Result<Option<Vec<Vec<ShellWord>>>, JsError> {
    let read = lex_shell(command, cmd)?;
    let plain = read.hazards.is_empty()
        && read.operators.iter().all(|op| joiners.contains(op))
        && read.commands.iter().all(|words| !words.is_empty());
    Ok(plain.then_some(read.commands))
}
