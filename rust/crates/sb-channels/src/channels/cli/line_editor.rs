//! What Node 26.15's `readline` does when it writes to a terminal: it reads the terminal key by
//! key (`emitKeys`), edits the line itself and redraws it (`kTtyWrite`, `kRefreshLine`).
//! The functions here only keep state and collect what is to be written; the caller writes it.

use unicode_width::UnicodeWidthChar;

/// What a key asks of the interface, besides what is written.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Line(String),
    /// Ctrl+C, or Ctrl+D on an empty line.
    Close,
    /// Ctrl+Z.
    Suspend,
}

/// `crlfDelay` and `ESCAPE_CODE_TIMEOUT`, in milliseconds.
const CRLF_DELAY: f64 = 100.0;
const ESCAPE_TIMEOUT: f64 = 500.0;
const HISTORY_SIZE: usize = 30;
const UNDO_SIZE: usize = 2048;
const KILL_RING_SIZE: usize = 32;
const TAB_SIZE: usize = 8;

#[derive(Default)]
struct Key {
    /// What the key typed; `None` for a named escape sequence.
    text: Option<char>,
    name: &'static str,
    ctrl: bool,
    meta: bool,
    shift: bool,
    /// The first character of the sequence.
    first: char,
}

#[derive(Default)]
pub(super) struct Editor {
    line: Vec<char>,
    cursor: usize,
    prompt: String,
    /// The prompt to go back to once the question that is asked is answered.
    old_prompt: Option<String>,
    prev_rows: usize,
    history: Vec<String>,
    /// How far back in the history the line is; `None` is `-1`.
    index: Option<usize>,
    search: Option<String>,
    undo: Vec<(Vec<char>, usize)>,
    redo: Vec<(Vec<char>, usize)>,
    kill_ring: Vec<String>,
    kill_at: usize,
    yanking: bool,
    returned_at: Option<f64>,
    /// An escape sequence that has not ended, and when it began.
    sequence: String,
    sequence_at: f64,
    /// `process.stdout.columns`; 0 when the terminal tells none.
    pub(super) columns: usize,
    /// More of the chunk that was read follows the character that is fed: `isCompletionEnabled`
    /// is off, and what is typed inside a line is written without drawing the line again.
    pub(super) more: bool,
    /// `TERM=dumb`.
    pub(super) dumb: bool,
    /// What is to be written.
    pub(super) out: String,
}

/// `\w` of a JavaScript pattern without flags.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn count(chars: &[char], at: usize, keep: impl Fn(char) -> bool) -> usize {
    chars.iter().skip(at).take_while(|c| keep(**c)).count()
}

impl Editor {
    pub(super) fn new(prompt: &str) -> Self {
        Self {
            prompt: prompt.to_owned(),
            ..Self::default()
        }
    }

    pub(super) fn set_prompt(&mut self, prompt: &str) {
        prompt.clone_into(&mut self.prompt);
    }

    /// `rl.prompt()`.
    pub(super) fn show_prompt(&mut self) {
        if self.dumb {
            self.out.push_str(&self.prompt);
        } else {
            self.cursor = 0;
            self.refresh();
        }
    }

    /// `rl.question(query)`.
    pub(super) fn question(&mut self, query: &str) {
        if self.old_prompt.is_none() {
            self.old_prompt = Some(std::mem::replace(&mut self.prompt, query.to_owned()));
        }
        self.show_prompt();
    }

    /// The input ended: `ontermend`.
    pub(super) fn end(&self) -> Option<String> {
        (!self.line.is_empty()).then(|| self.line.iter().collect())
    }

    /// `kGetDisplayPos`: the column and the row after the prompt and `line` up to `upto`.
    fn position(&self, upto: usize) -> (usize, usize) {
        let columns = if self.columns == 0 {
            usize::MAX
        } else {
            self.columns
        };
        let (mut offset, mut rows) = (0_usize, 0_usize);
        let mut escaped = false;
        for c in self
            .prompt
            .chars()
            .chain(self.line.iter().take(upto).copied())
        {
            // `stripVTControlCharacters`, for the colour sequences a prompt can hold.
            if escaped {
                escaped = !c.is_ascii_alphabetic();
            } else if c == '\x1b' {
                escaped = true;
            } else if c == '\n' {
                rows += offset.div_ceil(columns).max(1);
                offset = 0;
            } else if c == '\t' {
                offset += TAB_SIZE - (offset % TAB_SIZE);
            } else {
                let width = c.width().unwrap_or(0);
                if width == 2 {
                    if (offset + 1) % columns == 0 {
                        offset += 1;
                    }
                    offset += 2;
                } else {
                    offset += width;
                }
            }
        }
        let column = offset % columns;
        (column, rows + (offset - column) / columns)
    }

    fn move_by(&mut self, dx: isize, dy: isize) {
        for (n, back, forth) in [(dx, 'D', 'C'), (dy, 'A', 'B')] {
            if n != 0 {
                let letter = if n < 0 { back } else { forth };
                self.out
                    .push_str(&format!("\x1b[{}{letter}", n.unsigned_abs()));
            }
        }
    }

    fn column(&mut self, column: usize) {
        self.out.push_str(&format!("\x1b[{}G", column + 1));
    }

    /// `kRefreshLine`.
    pub(super) fn refresh(&mut self) {
        let end = self.position(self.line.len());
        let cursor = self.position(self.cursor);
        if self.prev_rows > 0 {
            self.move_by(0, -self.prev_rows.cast_signed());
        }
        self.column(0);
        self.out.push_str("\x1b[0J");
        self.out.push_str(&self.prompt);
        self.out.extend(&self.line);
        if end.0 == 0 {
            self.out.push(' ');
        }
        self.column(cursor.0);
        if end.1 > cursor.1 {
            self.move_by(0, -(end.1 - cursor.1).cast_signed());
        }
        self.prev_rows = cursor.1;
    }

    fn move_to(&mut self, cursor: usize) {
        let before = self.position(self.cursor);
        self.cursor = cursor.min(self.line.len());
        let after = self.position(self.cursor);
        if before.1 == after.1 {
            self.move_by(after.0.cast_signed() - before.0.cast_signed(), 0);
        } else {
            self.refresh();
        }
    }

    fn remember(&mut self) {
        self.undo.push((self.line.clone(), self.cursor));
        if self.undo.len() > UNDO_SIZE {
            self.undo.remove(0);
        }
    }

    fn insert(&mut self, text: &str) {
        self.remember();
        let added = text.chars().count();
        if self.more {
            self.line.splice(self.cursor..self.cursor, text.chars());
            self.cursor += added;
            self.out.push_str(text);
        } else if self.cursor < self.line.len() {
            self.line.splice(self.cursor..self.cursor, text.chars());
            self.cursor += added;
            self.refresh();
        } else {
            let before = self.position(self.cursor);
            self.line.extend(text.chars());
            self.cursor += added;
            if before.1 < self.position(self.cursor).1 {
                self.refresh();
            } else {
                self.out.push_str(text);
            }
        }
    }

    /// Removes `from..to` and leaves the cursor at `from`.
    fn delete(&mut self, from: usize, to: usize) {
        self.remember();
        self.line.drain(from..to);
        self.cursor = from;
        self.refresh();
    }

    fn word_left(&self) -> usize {
        let before: Vec<char> = self.line.iter().take(self.cursor).rev().copied().collect();
        let spaces = count(&before, 0, is_space);
        let word = match before.get(spaces) {
            Some(&c) if is_word(c) => count(&before, spaces, is_word),
            _ => count(&before, spaces, |c| !is_word(c) && !is_space(c)),
        };
        spaces + word
    }

    /// How much the word at the cursor takes: `forward` moves over it, deleting takes
    /// `\W+` where moving takes `[^\w\s]+`.
    fn word_right(&self, deleting: bool) -> usize {
        let at = self.cursor;
        let run = match self.line.get(at) {
            Some(&c) if is_space(c) => count(&self.line, at, is_space),
            Some(&c) if !is_word(c) => count(&self.line, at, |c| {
                !is_word(c) && (deleting || !is_space(c))
            }),
            _ => count(&self.line, at, is_word),
        };
        run + count(&self.line, at + run, is_space)
    }

    fn kill(&mut self, from: usize, to: usize) {
        self.remember();
        let gone: String = self.line.drain(from..to).collect();
        self.cursor = from;
        if !gone.is_empty() && self.kill_ring.first() != Some(&gone) {
            self.kill_ring.insert(0, gone);
            self.kill_at = 0;
            self.kill_ring.truncate(KILL_RING_SIZE);
        }
        self.refresh();
    }

    fn yank(&mut self) {
        if let Some(text) = self.kill_ring.get(self.kill_at).cloned() {
            self.yanking = true;
            self.insert(&text);
        }
    }

    fn yank_pop(&mut self) {
        if !self.yanking || self.kill_ring.len() <= 1 {
            return;
        }
        let last = self
            .kill_ring
            .get(self.kill_at)
            .map_or(0, |t| t.chars().count());
        self.kill_at = (self.kill_at + 1) % self.kill_ring.len();
        let Some(text) = self.kill_ring.get(self.kill_at).cloned() else {
            return;
        };
        let head = self.cursor.saturating_sub(last);
        self.line.splice(head..self.cursor, text.chars());
        self.cursor = head + text.chars().count();
        self.refresh();
    }

    fn restore(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some((line, cursor)) = from.pop() {
            to.push((std::mem::replace(&mut self.line, line), self.cursor));
            self.cursor = cursor;
            self.refresh();
        }
    }

    /// `navigateToPrevious` (`back`) and `navigateToNext`.
    fn history(&mut self, back: bool) {
        let able = !self.history.is_empty()
            && if back {
                self.index != Some(self.history.len())
            } else {
                self.index.is_some()
            };
        if !able {
            return;
        }
        let search = self.search.clone().unwrap_or_default();
        let line: String = self.line.iter().collect();
        let fits = |i: &usize| {
            let entry = self.history.get(*i);
            entry.is_some_and(|e| e.starts_with(&search) && *e != line)
        };
        let found = if back {
            let from = self.index.map_or(0, |i| i + 1);
            let found = (from..self.history.len()).find(fits);
            self.index = Some(found.unwrap_or(self.history.len()));
            found
        } else {
            let found = (0..self.index.unwrap_or(0)).rev().find(fits);
            self.index = found;
            found
        };
        let next = found.and_then(|i| self.history.get(i).cloned());
        self.replace(&next.unwrap_or(search));
    }

    fn replace(&mut self, line: &str) {
        self.remember();
        self.line = line.chars().collect();
        self.cursor = self.line.len();
        self.refresh();
    }

    /// `kLine`.
    fn enter(&mut self) -> Action {
        let mut line: String = self.line.iter().collect();
        if !line.trim_matches(is_space).is_empty() {
            if self.history.first() != Some(&line) {
                self.history.insert(0, line.clone());
                self.history.truncate(HISTORY_SIZE);
            }
            self.index = None;
            line = self.history.first().cloned().unwrap_or_default();
        }
        self.undo.clear();
        self.redo.clear();
        self.move_to(self.line.len());
        self.out.push_str("\r\n");
        self.line.clear();
        self.cursor = 0;
        self.prev_rows = 0;
        if let Some(prompt) = self.old_prompt.take() {
            self.prompt = prompt;
        }
        Action::Line(line)
    }

    /// One character read at `now`: `emitKeys`, then `kTtyWrite` when it completes a key.
    pub(super) fn feed(&mut self, c: char, now: f64) -> Option<Action> {
        if !self.sequence.is_empty() && now - self.sequence_at > ESCAPE_TIMEOUT {
            self.sequence.clear();
        }
        if self.sequence.is_empty() && c != '\x1b' {
            return self.press(&plain_key(c, false), now);
        }
        if self.sequence.is_empty() {
            self.sequence_at = now;
        }
        self.sequence.push(c);
        let key = escape_key(&self.sequence)?;
        self.sequence.clear();
        key.and_then(|key| self.press(&key, now))
    }

    fn press(&mut self, key: &Key, now: f64) -> Option<Action> {
        if !(key.meta && key.name == "y") {
            self.yanking = false;
        }
        let arrow = matches!(key.name, "up" | "down") && !key.ctrl && !key.meta && !key.shift;
        if arrow {
            if self.search.is_none() {
                self.search = Some(self.line.iter().take(self.cursor).collect());
            }
        } else if self.search.take().is_some() && self.index == Some(self.history.len()) {
            self.index = None;
        }
        match key.first {
            '\x1f' => return self.nothing(|e| e.restore(false)),
            '\x1e' => return self.nothing(|e| e.restore(true)),
            _ => {}
        }
        if key.name == "escape" {
            return None;
        }
        let (cursor, end) = (self.cursor, self.line.len());
        if key.ctrl && key.shift {
            match key.name {
                "backspace" => self.kill(0, cursor),
                "delete" => self.kill(cursor, end),
                _ => {}
            }
        } else if key.ctrl {
            match key.name {
                "c" => return Some(Action::Close),
                "d" if cursor == 0 && end == 0 => return Some(Action::Close),
                "d" if cursor < end => self.delete(cursor, cursor + 1),
                "h" if cursor > 0 => self.delete(cursor - 1, cursor),
                "u" => self.kill(0, cursor),
                "k" => self.kill(cursor, end),
                "a" => self.move_to(0),
                "e" => self.move_to(end),
                "b" if cursor > 0 => self.move_to(cursor - 1),
                "f" => self.move_to(cursor + 1),
                "l" => {
                    self.out.push_str("\x1b[1;1H\x1b[0J");
                    self.refresh();
                }
                "n" => self.history(false),
                "p" => self.history(true),
                "y" => self.yank(),
                "z" => return Some(Action::Suspend),
                "w" | "backspace" if cursor > 0 => self.delete(cursor - self.word_left(), cursor),
                "delete" if cursor < end => self.delete(cursor, cursor + self.word_right(true)),
                "left" if cursor > 0 => self.move_to(cursor - self.word_left()),
                "right" if cursor < end => self.move_to(cursor + self.word_right(false)),
                _ => {}
            }
        } else if key.meta {
            match key.name {
                "b" if cursor > 0 => self.move_to(cursor - self.word_left()),
                "f" if cursor < end => self.move_to(cursor + self.word_right(false)),
                "d" | "delete" if cursor < end => {
                    self.delete(cursor, cursor + self.word_right(true));
                }
                "backspace" if cursor > 0 => self.delete(cursor - self.word_left(), cursor),
                "y" => self.yank_pop(),
                _ => {}
            }
        } else {
            if self.returned_at.is_some() && key.name != "enter" {
                self.returned_at = None;
            }
            match key.name {
                "return" => {
                    let line = self.enter();
                    self.returned_at = Some(now);
                    return Some(line);
                }
                "enter" => {
                    let soon = self
                        .returned_at
                        .take()
                        .is_some_and(|at| now - at <= CRLF_DELAY);
                    return (!soon).then(|| self.enter());
                }
                "backspace" if cursor > 0 => self.delete(cursor - 1, cursor),
                "delete" if cursor < end => self.delete(cursor, cursor + 1),
                "left" if cursor > 0 => self.move_to(cursor - 1),
                "right" => self.move_to(cursor + 1),
                "home" => self.move_to(0),
                "end" => self.move_to(end),
                "up" => self.history(true),
                "down" => self.history(false),
                "backspace" | "delete" | "left" => {}
                _ => match key.text {
                    Some('\u{2028}' | '\u{2029}') => return Some(self.enter()),
                    Some(c) => self.insert(c.encode_utf8(&mut [0; 4])),
                    None => {}
                },
            }
        }
        None
    }

    fn nothing(&mut self, act: impl FnOnce(&mut Self)) -> Option<Action> {
        act(self);
        None
    }
}

/// A key that is one character, after an escape (`meta`) or alone.
fn plain_key(c: char, escaped: bool) -> Key {
    let mut key = Key {
        text: (!escaped).then_some(c),
        meta: escaped,
        first: if escaped { '\x1b' } else { c },
        ..Key::default()
    };
    match c {
        '\r' => key.name = "return",
        '\n' => key.name = "enter",
        '\t' => key.name = "tab",
        '\x08' | '\x7f' => key.name = "backspace",
        '\x1b' => key.name = "escape",
        '\0'..='\x1a' if !escaped => {
            key.ctrl = true;
            key.name = letter((u32::from(c) + u32::from('a')).saturating_sub(1));
        }
        c if c.is_ascii_alphanumeric() => {
            key.name = letter(u32::from(c.to_ascii_lowercase()));
            key.shift = c.is_ascii_uppercase();
        }
        _ => {}
    }
    key
}

/// The names of the letters a key is acted on by.
fn letter(code: u32) -> &'static str {
    const NAMES: [&str; 26] = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
        "s", "t", "u", "v", "w", "x", "y", "z",
    ];
    code.checked_sub(u32::from('a'))
        .and_then(|i| NAMES.get(i as usize))
        .copied()
        .unwrap_or("")
}

/// What an escape sequence so far is: `None` while it goes on, `Some(None)` for one that is
/// not a key.
fn escape_key(sequence: &str) -> Option<Option<Key>> {
    let chars: Vec<char> = sequence.chars().collect();
    let mut at = 1;
    if chars.get(at) == Some(&'\x1b') {
        at += 1;
    }
    let first = *chars.get(at)?;
    at += 1;
    if first != 'O' && first != '[' {
        return Some(Some(plain_key(first, true)));
    }
    let digit = |c: Option<&char>| c.is_some_and(char::is_ascii_digit);
    let mut code = String::from(first);
    let mut modifier = 0;
    if first == 'O' {
        let mut c = *chars.get(at)?;
        if c.is_ascii_digit() {
            modifier = u32::from(c).saturating_sub(u32::from('1'));
            c = *chars.get(at + 1)?;
        }
        code.push(c);
    } else {
        if *chars.get(at)? == '[' {
            code.push('[');
            at += 1;
        }
        let start = at;
        chars.get(at)?;
        // Up to three digits, then `;` and a modifier; the character after them ends it.
        for _ in 0..3 {
            if !digit(chars.get(at)) {
                break;
            }
            at += 1;
            chars.get(at)?;
        }
        if chars.get(at) == Some(&';') {
            at += 1;
            if chars.get(at)?.is_ascii_digit() {
                at += 1;
                chars.get(at)?;
            }
        }
        let command = chars.get(start..)?;
        let (&last, body) = command.split_last()?;
        let semicolon = body.iter().position(|c| *c == ';');
        let (number, given) = match semicolon {
            Some(i) => (body.get(..i)?, body.get(i + 1..)?),
            None => (body, &[][..]),
        };
        let digits = |text: &[char]| !text.is_empty() && text.iter().all(char::is_ascii_digit);
        let one = |text: &[char]| text.first().and_then(|c| c.to_digit(10));
        let short = matches!(number, [_] | [_, _])
            && (semicolon.is_none() || matches!(given, [g] if g.is_ascii_digit()));
        if matches!(last, '~' | '^' | '$')
            && digits(number)
            && (short || (matches!(number, [_, _, _]) && semicolon.is_none() && last == '~'))
        {
            code.extend(number);
            code.push(last);
            modifier = one(given).unwrap_or(1).saturating_sub(1);
        } else if last.is_ascii_alphabetic()
            && matches!(body, [] | ['0'..='9'] | ['0'..='9', ';', '0'..='9'])
        {
            code.push(last);
            let given = body.last().and_then(|c| c.to_digit(10));
            modifier = given.filter(|n| *n > 0).unwrap_or(1) - 1;
        } else {
            code.extend(command);
        }
    }
    let mut key = Key {
        ctrl: modifier & 4 != 0,
        meta: modifier & 10 != 0,
        shift: modifier & 1 != 0,
        first: '\x1b',
        ..Key::default()
    };
    key.name = match code.as_str() {
        "[A" | "OA" => "up",
        "[B" | "OB" => "down",
        "[C" | "OC" => "right",
        "[D" | "OD" => "left",
        "[F" | "OF" | "[4~" | "[8~" => "end",
        "[H" | "OH" | "[1~" | "[7~" => "home",
        "[3~" => "delete",
        "[Z" => {
            key.shift = true;
            "tab"
        }
        "[3$" => {
            key.shift = true;
            "delete"
        }
        "[3^" => {
            key.ctrl = true;
            "delete"
        }
        "Oc" => {
            key.ctrl = true;
            "right"
        }
        "Od" => {
            key.ctrl = true;
            "left"
        }
        _ => "",
    };
    Some(Some(key))
}
