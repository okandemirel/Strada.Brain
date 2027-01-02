//! What Node's `readline/promises` interface does with keys when its output is a terminal:
//! it decodes them (`emitKeypressEvents`), edits the line, keeps the history and draws it all
//! with escape codes. Nothing here touches the process; [`Screen`] is the outside.
//!
//! Only what the wizard's and the launcher's interfaces can reach is here: they have no
//! completer, no `SIGINT` or `SIGTSTP` listener and no multiline input.

use std::collections::VecDeque;

use icu_properties::props::{EastAsianWidth, EmojiModifier, EmojiPresentation, GeneralCategory};
use icu_properties::{CodePointMapData, CodePointSetData};

/// The terminal and the listeners of one interface.
pub trait Screen {
    /// `output.write`.
    fn write(&mut self, text: &str);
    /// `output.columns`; none when it is not known.
    fn columns(&self) -> Option<usize>;
    /// A line is done. `answers` says a question waited for it; otherwise it is `'line'`.
    fn line(&mut self, line: String, answers: bool);
    /// `rl.close()` by a key or by the end of the input.
    fn close(&mut self);
    /// Ctrl+Z: give the terminal back and stop the process. Going on is the terminal's part.
    fn suspend(&mut self);
}

/// `historySize`.
const HISTORY_SIZE: usize = 30;
/// `kMaxUndoRedoStackSize`.
const UNDO_SIZE: usize = 2048;
/// `kMaxLengthOfKillRing`.
const KILL_RING_SIZE: usize = 32;
/// `crlfDelay`, in milliseconds.
const CRLF_DELAY: f64 = 100.0;
/// `escapeCodeTimeout`, in milliseconds.
const ESCAPE_CODE_TIMEOUT: f64 = 500.0;

const ESC: char = '\x1b';

/// A `key` of a `keypress`.
#[derive(Default)]
struct Key {
    name: &'static str,
    /// The name of a letter or digit, or of a Ctrl chord.
    letter: Option<char>,
    ctrl: bool,
    meta: bool,
    shift: bool,
}

/// One `keypress`: `s`, which an escape sequence has none of, and the key.
struct Keypress {
    text: Option<String>,
    first: Option<char>,
    key: Key,
}

#[derive(Clone)]
struct State {
    line: Vec<char>,
    cursor: usize,
}

/// `\w`.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `\s`.
fn is_space(c: char) -> bool {
    sb_js::trim(c.encode_utf8(&mut [0; 4])).is_empty()
}

fn run_of(chars: impl Iterator<Item = char>, class: impl Fn(char) -> bool) -> usize {
    chars.take_while(|&c| class(c)).count()
}

/// `^\s*(?:[^\w\s]+|\w+)?` on the reversed text left of the cursor.
fn word_left(before: &[char]) -> usize {
    let mut rest = before.iter().rev().copied().peekable();
    let mut taken = 0;
    while rest.next_if(|&c| is_space(c)).is_some() {
        taken += 1;
    }
    if let Some(&next) = rest.peek() {
        let word = is_word(next);
        taken += run_of(rest, |c| !is_space(c) && is_word(c) == word);
    }
    taken
}

/// `^(?:\s+|[^\w\s]+|\w+)\s*`, or with `\W+` for `[^\w\s]+` when a word is deleted.
fn word_right(after: &[char], deleting: bool) -> usize {
    let Some(&first) = after.first() else {
        return 0;
    };
    let text = after.iter().copied();
    let mut taken = if is_space(first) {
        run_of(text, is_space)
    } else if is_word(first) {
        run_of(text, is_word)
    } else if deleting {
        run_of(text, |c| !is_word(c))
    } else {
        run_of(text, |c| !is_word(c) && !is_space(c))
    };
    taken += run_of(after.iter().skip(taken).copied(), is_space);
    taken
}

/// `getStringWidth` of one code point.
fn width(c: char) -> usize {
    if c.is_ascii() {
        return usize::from(c >= ' ');
    }
    // Notes that NFC takes apart into a head, a stem and flags.
    if matches!(c, '\u{1d15e}'..='\u{1d164}' | '\u{1d1bb}'..='\u{1d1c0}') {
        return 2;
    }
    let east = CodePointMapData::<EastAsianWidth>::new().get(c);
    if east == EastAsianWidth::Fullwidth || east == EastAsianWidth::Wide {
        return 2;
    }
    if (east == EastAsianWidth::Ambiguous || east == EastAsianWidth::Neutral)
        && CodePointSetData::new::<EmojiPresentation>().contains(c)
    {
        return 2;
    }
    let zero = matches!(
        CodePointMapData::<GeneralCategory>::new().get(c),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::EnclosingMark
            | GeneralCategory::NonspacingMark
    );
    usize::from(c == '\u{ad}' || !(zero || CodePointSetData::new::<EmojiModifier>().contains(c)))
}

/// The length of the control sequence that `text` starts with: the regular expression `ansi` of
/// `internal/util/inspect`, tried in its order.
fn control_length(text: &[char]) -> Option<usize> {
    let at = |i: usize| text.get(i).copied();
    let digits = |from: usize| {
        let rest = text.iter().skip(from).take(4);
        rest.take_while(|c| c.is_ascii_digit()).count()
    };
    let last = |i: usize| {
        at(i)
            .is_some_and(|c| {
                matches!(c, '0'..='9' | 'A'..='P' | 'R'..='T' | 'Z' | 'c' | 'f'..='n')
                    || matches!(c, 'q'..='u' | 'y' | '=' | '>' | '<' | '~')
            })
            .then_some(i + 1)
    };
    if !matches!(at(0), Some(ESC | '\u{9b}')) {
        return None;
    }
    if at(0) == Some(ESC) && at(1) == Some(']') {
        for i in 2..text.len() {
            match at(i) {
                Some('\x07' | '\u{9c}') => return Some(i + 1),
                Some(ESC) if at(i + 1) == Some('\\') => return Some(i + 2),
                _ => {}
            }
        }
    }
    let marks = run_of(text.iter().skip(1).copied(), |c| "[]()#;?".contains(c));
    for start in (1..=marks + 1).rev() {
        for first in (1..=digits(start)).rev() {
            // Where each further `[;:]\d{0,4}` may begin; the last of them gives way first.
            let mut groups = vec![start + first];
            while let Some(&group) = groups.last()
                && matches!(at(group), Some(';' | ':'))
            {
                groups.push(group + 1 + digits(group + 1));
            }
            while let Some(end) = groups.pop() {
                let from = groups.last().map_or(end, |group| group + 1);
                if let Some(found) = (from..=end).rev().find_map(last) {
                    return Some(found);
                }
            }
        }
        if let Some(found) = last(start) {
            return Some(found);
        }
    }
    None
}

/// `stripVTControlCharacters`.
fn strip_controls(text: impl Iterator<Item = char>) -> Vec<char> {
    let text: Vec<char> = text.collect();
    let mut rest = text.as_slice();
    let mut kept = Vec::with_capacity(rest.len());
    while let Some((&c, after)) = rest.split_first() {
        if let Some(length) = control_length(rest) {
            rest = rest.get(length..).unwrap_or_default();
        } else {
            kept.push(c);
            rest = after;
        }
    }
    kept
}

/// A position on the screen, relative to where the prompt starts.
#[derive(Clone, Copy)]
struct Position {
    rows: usize,
    cols: usize,
}

/// `moveCursor(stream, dx, dy)`.
fn move_cursor(screen: &mut dyn Screen, dx: isize, dy: isize) {
    let mut data = String::new();
    if dx < 0 {
        data = format!("\x1b[{}D", -dx);
    } else if dx > 0 {
        data = format!("\x1b[{dx}C");
    }
    if dy < 0 {
        data.push_str(&format!("\x1b[{}A", -dy));
    } else if dy > 0 {
        data.push_str(&format!("\x1b[{dy}B"));
    }
    if !data.is_empty() {
        screen.write(&data);
    }
}

fn signed(value: usize) -> isize {
    isize::try_from(value).unwrap_or(isize::MAX)
}

/// The state of one interface.
pub struct Editor {
    /// `TERM=dumb`, where a question is written as it is.
    dumb: bool,
    prompt: String,
    asking: bool,
    closed: bool,
    line: Vec<char>,
    cursor: usize,
    prev_rows: usize,
    /// Newest first.
    history: VecDeque<String>,
    /// -1 is the line being typed.
    history_index: isize,
    /// What history lines must start with while Up and Down are pressed.
    search: Option<String>,
    undo: VecDeque<State>,
    redo: Vec<State>,
    kill_ring: VecDeque<String>,
    kill_index: usize,
    yanking: bool,
    returned_at: Option<f64>,
    /// The characters of an escape sequence that is not complete.
    sequence: Vec<char>,
    /// When a chunk last ended with an `ESC`.
    escaped_at: Option<f64>,
}

impl Editor {
    pub fn new(dumb: bool) -> Self {
        Self {
            dumb,
            prompt: "> ".to_owned(),
            asking: false,
            closed: false,
            line: Vec::new(),
            cursor: 0,
            prev_rows: 0,
            history: VecDeque::new(),
            history_index: -1,
            search: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
            kill_ring: VecDeque::new(),
            kill_index: 0,
            yanking: false,
            returned_at: None,
            sequence: Vec::new(),
            escaped_at: None,
        }
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Whether a question waits for its line.
    pub fn asking(&self) -> bool {
        self.asking
    }

    /// The interface was closed by the program.
    pub fn shut(&mut self) {
        self.closed = true;
    }

    /// `rl.question(prompt)`.
    pub fn question(&mut self, prompt: &str, screen: &mut dyn Screen) {
        prompt.clone_into(&mut self.prompt);
        self.asking = true;
        if self.dumb {
            screen.write(&self.prompt);
        } else {
            self.cursor = 0;
            self.refresh(screen);
        }
    }

    /// `output.on('resize')`, and what is drawn when a stopped process goes on.
    pub fn resize(&mut self, screen: &mut dyn Screen) {
        if !self.closed {
            self.refresh(screen);
        }
    }

    /// The input ended.
    pub fn end(&mut self, screen: &mut dyn Screen) {
        if self.closed {
            return;
        }
        // `'line'`, not the answer to a question.
        if !self.line.is_empty() {
            screen.line(self.line.iter().collect(), false);
        }
        self.close(screen);
    }

    /// One chunk of decoded input, read at `now`.
    pub fn feed(&mut self, chunk: &str, now: f64, screen: &mut dyn Screen) {
        if chunk.is_empty() || self.closed {
            return;
        }
        // The timer of a lone `ESC` is looked at when the next chunk shows that it has run.
        if self
            .escaped_at
            .take()
            .is_some_and(|at| now - at >= ESCAPE_CODE_TIMEOUT)
        {
            self.decode(None, true, now, screen);
        }
        let mut chars = chunk.chars().peekable();
        while let Some(c) = chars.next() {
            if self.closed {
                return;
            }
            let last = chars.peek().is_none();
            self.decode(Some(c), last, now, screen);
            if last && c == ESC {
                self.escaped_at = Some(now);
            }
        }
    }

    /// `emitKeys`, fed one character; none is the empty string of its timeout.
    fn decode(&mut self, c: Option<char>, last: bool, now: f64, screen: &mut dyn Screen) {
        if let Some(c) = c {
            self.sequence.push(c);
        }
        match parse(&self.sequence, c.is_none()) {
            Parsed::More => {}
            Parsed::Nothing => self.sequence.clear(),
            Parsed::Key(press) => {
                self.sequence.clear();
                self.key(press, last, now, screen);
            }
        }
    }

    /// `kTtyWrite`.
    fn key(&mut self, press: Keypress, last: bool, now: f64, screen: &mut dyn Screen) {
        let Keypress { text, first, key } = press;
        if !key.meta || key.letter != Some('y') {
            self.yanking = false;
        }
        if (key.name == "up" || key.name == "down") && !key.ctrl && !key.meta && !key.shift {
            if self.search.is_none() {
                self.search = Some(self.line.iter().take(self.cursor).collect());
            }
        } else if self.search.take().is_some() && signed(self.history.len()) == self.history_index {
            self.history_index = -1;
        }
        match first {
            Some('\x1f') => return self.undo(screen),
            Some('\x1e') => return self.redo(screen),
            _ => {}
        }
        if key.name == "escape" {
            return;
        }
        if key.ctrl && key.shift {
            match key.name {
                "backspace" => self.delete_line_left(screen),
                "delete" => self.delete_line_right(screen),
                _ => {}
            }
        } else if key.ctrl {
            self.control_key(&key, last, screen);
        } else if key.meta {
            match (key.name, key.letter) {
                (_, Some('b')) => self.word_left(screen),
                (_, Some('f')) => self.word_right(screen),
                (_, Some('d')) | ("delete", _) => self.delete_word_right(screen),
                ("backspace", _) => self.delete_word_left(screen),
                (_, Some('y')) => self.yank_pop(screen),
                _ => {}
            }
        } else {
            if self.returned_at.is_some() && key.name != "enter" {
                self.returned_at = None;
            }
            match key.name {
                "return" => {
                    self.returned_at = Some(now);
                    self.enter(screen);
                }
                "enter" => {
                    if self.returned_at.is_none_or(|at| now - at > CRLF_DELAY) {
                        self.enter(screen);
                    }
                    self.returned_at = None;
                }
                "backspace" => self.delete_left(screen),
                "delete" => self.delete_right(screen),
                "left" => self.move_by(-1, screen),
                "right" => self.move_by(1, screen),
                "home" => self.move_by(isize::MIN, screen),
                "end" => self.move_by(isize::MAX, screen),
                "up" => self.history_previous(screen),
                "down" => self.history_next(screen),
                _ => {
                    if let Some(text) = text.filter(|text| !text.is_empty()) {
                        self.type_text(&text, last, screen);
                    }
                }
            }
        }
    }

    fn control_key(&mut self, key: &Key, last: bool, screen: &mut dyn Screen) {
        match (key.name, key.letter) {
            (_, Some('c')) => self.close(screen),
            (_, Some('h')) => self.delete_left(screen),
            (_, Some('d')) => {
                if self.cursor == 0 && self.line.is_empty() {
                    self.close(screen);
                } else if self.cursor < self.line.len() {
                    self.delete_right(screen);
                }
            }
            (_, Some('u')) => self.delete_line_left(screen),
            (_, Some('k')) => self.delete_line_right(screen),
            (_, Some('a')) => self.move_by(isize::MIN, screen),
            (_, Some('e')) => self.move_by(isize::MAX, screen),
            (_, Some('b')) => self.move_by(-1, screen),
            (_, Some('f')) => self.move_by(1, screen),
            (_, Some('l')) => {
                screen.write("\x1b[1;1H");
                screen.write("\x1b[0J");
                self.refresh(screen);
            }
            (_, Some('n')) => self.history_next(screen),
            (_, Some('p')) => self.history_previous(screen),
            (_, Some('y')) => {
                if let Some(text) = self.kill_ring.get(self.kill_index).cloned() {
                    self.yanking = true;
                    self.insert(&text, last, screen);
                }
            }
            (_, Some('z')) => {
                if !cfg!(windows) {
                    screen.suspend();
                }
            }
            (_, Some('w')) | ("backspace", _) => self.delete_word_left(screen),
            ("delete", _) => self.delete_word_right(screen),
            ("left", _) => self.word_left(screen),
            ("right", _) => self.word_right(screen),
            _ => {}
        }
    }

    /// Text that was typed or pasted, where a line separator ends a line too.
    fn type_text(&mut self, text: &str, last: bool, screen: &mut dyn Screen) {
        let mut parts = text.split(['\n', '\r', '\u{2028}', '\u{2029}']).peekable();
        while let Some(part) = parts.next() {
            self.insert(part, last, screen);
            if parts.peek().is_some() {
                self.enter(screen);
            }
        }
    }

    fn close(&mut self, screen: &mut dyn Screen) {
        self.closed = true;
        screen.close();
    }

    /// `kGetDisplayPos`.
    fn position(&self, chars: impl Iterator<Item = char>, screen: &dyn Screen) -> Position {
        let columns = screen.columns().filter(|&columns| columns > 0);
        let (mut rows, mut offset) = (0_usize, 0_usize);
        for c in strip_controls(chars) {
            if c == '\n' {
                rows += columns.map_or(1, |columns| offset.div_ceil(columns).max(1));
                offset = 0;
                continue;
            }
            if c == '\t' {
                offset += 8 - offset % 8;
                continue;
            }
            let width = width(c);
            if width == 2 && columns.is_some_and(|columns| (offset + 1).is_multiple_of(columns)) {
                offset += 1;
            }
            offset += width;
        }
        let (wrapped, cols) =
            columns.map_or((0, offset), |columns| (offset / columns, offset % columns));
        Position {
            rows: rows + wrapped,
            cols,
        }
    }

    /// `getCursorPos`.
    fn cursor_position(&self, screen: &dyn Screen) -> Position {
        let before = self.line.iter().take(self.cursor).copied();
        self.position(self.prompt.chars().chain(before), screen)
    }

    /// `kRefreshLine`.
    fn refresh(&mut self, screen: &mut dyn Screen) {
        let whole = self.prompt.chars().chain(self.line.iter().copied());
        let end = self.position(whole, screen);
        let cursor = self.cursor_position(screen);
        if self.prev_rows > 0 {
            move_cursor(screen, 0, -signed(self.prev_rows));
        }
        screen.write("\x1b[1G");
        screen.write("\x1b[0J");
        let mut text = self.prompt.clone();
        text.extend(&self.line);
        screen.write(&text);
        if end.cols == 0 {
            screen.write(" ");
        }
        screen.write(&format!("\x1b[{}G", cursor.cols + 1));
        if end.rows > cursor.rows {
            move_cursor(screen, 0, -signed(end.rows - cursor.rows));
        }
        self.prev_rows = cursor.rows;
    }

    /// `kMoveCursor`.
    fn move_by(&mut self, by: isize, screen: &mut dyn Screen) {
        let old = self.cursor_position(screen);
        self.cursor = self.cursor.saturating_add_signed(by).min(self.line.len());
        let new = self.cursor_position(screen);
        if old.rows == new.rows {
            move_cursor(screen, signed(new.cols) - signed(old.cols), 0);
        } else {
            self.refresh(screen);
        }
    }

    fn word_left(&mut self, screen: &mut dyn Screen) {
        if self.cursor > 0 {
            let taken = word_left(self.line.get(..self.cursor).unwrap_or_default());
            self.move_by(-signed(taken), screen);
        }
    }

    fn word_right(&mut self, screen: &mut dyn Screen) {
        if self.cursor < self.line.len() {
            let taken = word_right(self.line.get(self.cursor..).unwrap_or_default(), false);
            self.move_by(signed(taken), screen);
        }
    }

    /// `kBeforeEdit`.
    fn keep_for_undo(&mut self) {
        self.undo.push_back(State {
            line: self.line.clone(),
            cursor: self.cursor,
        });
        if self.undo.len() > UNDO_SIZE {
            self.undo.pop_front();
        }
    }

    fn undo(&mut self, screen: &mut dyn Screen) {
        let Some(state) = self.undo.pop_back() else {
            return;
        };
        self.redo.push(State {
            line: std::mem::replace(&mut self.line, state.line),
            cursor: self.cursor,
        });
        self.cursor = state.cursor;
        self.refresh(screen);
    }

    fn redo(&mut self, screen: &mut dyn Screen) {
        let Some(state) = self.redo.pop() else {
            return;
        };
        self.undo.push_back(State {
            line: std::mem::replace(&mut self.line, state.line),
            cursor: self.cursor,
        });
        self.cursor = state.cursor;
        self.refresh(screen);
    }

    /// Takes `from..to` out of the line and leaves the cursor at `from`.
    fn cut(&mut self, from: usize, to: usize) -> String {
        let to = to.min(self.line.len());
        let from = from.min(to);
        self.cursor = from;
        self.line.drain(from..to).collect()
    }

    fn delete_left(&mut self, screen: &mut dyn Screen) {
        if self.cursor > 0 && !self.line.is_empty() {
            self.keep_for_undo();
            self.cut(self.cursor - 1, self.cursor);
            self.refresh(screen);
        }
    }

    fn delete_right(&mut self, screen: &mut dyn Screen) {
        if self.cursor < self.line.len() {
            self.keep_for_undo();
            self.cut(self.cursor, self.cursor + 1);
            self.refresh(screen);
        }
    }

    fn delete_word_left(&mut self, screen: &mut dyn Screen) {
        if self.cursor > 0 {
            self.keep_for_undo();
            let taken = word_left(self.line.get(..self.cursor).unwrap_or_default());
            self.cut(self.cursor - taken, self.cursor);
            self.refresh(screen);
        }
    }

    fn delete_word_right(&mut self, screen: &mut dyn Screen) {
        if self.cursor < self.line.len() {
            self.keep_for_undo();
            let taken = word_right(self.line.get(self.cursor..).unwrap_or_default(), true);
            self.cut(self.cursor, self.cursor + taken);
            self.refresh(screen);
        }
    }

    fn delete_line_left(&mut self, screen: &mut dyn Screen) {
        self.keep_for_undo();
        let gone = self.cut(0, self.cursor);
        self.kill(gone);
        self.refresh(screen);
    }

    fn delete_line_right(&mut self, screen: &mut dyn Screen) {
        self.keep_for_undo();
        let gone = self.cut(self.cursor, self.line.len());
        self.kill(gone);
        self.refresh(screen);
    }

    /// `kPushToKillRing`.
    fn kill(&mut self, text: String) {
        if text.is_empty() || self.kill_ring.front() == Some(&text) {
            return;
        }
        self.kill_ring.push_front(text);
        self.kill_index = 0;
        self.kill_ring.truncate(KILL_RING_SIZE);
    }

    fn yank_pop(&mut self, screen: &mut dyn Screen) {
        if !self.yanking || self.kill_ring.len() <= 1 {
            return;
        }
        let last = self
            .kill_ring
            .get(self.kill_index)
            .map(|t| t.chars().count());
        self.kill_index = (self.kill_index + 1) % self.kill_ring.len();
        let (Some(last), Some(text)) = (last, self.kill_ring.get(self.kill_index).cloned()) else {
            return;
        };
        let start = self.cursor.saturating_sub(last);
        self.cut(start, self.cursor);
        self.line.splice(start..start, text.chars());
        self.cursor = start + text.chars().count();
        self.refresh(screen);
    }

    /// `kInsertString`. While more of the chunk is to come, the text is only written.
    fn insert(&mut self, text: &str, last: bool, screen: &mut dyn Screen) {
        self.keep_for_undo();
        let at_end = self.cursor >= self.line.len();
        let old = (last && at_end).then(|| self.cursor_position(screen));
        let at = self.cursor.min(self.line.len());
        self.line.splice(at..at, text.chars());
        self.cursor = at + text.chars().count();
        if !last {
            screen.write(text);
        } else if old.is_none_or(|old| old.rows < self.cursor_position(screen).rows) {
            self.refresh(screen);
        } else {
            screen.write(text);
        }
    }

    /// `kLine`.
    fn enter(&mut self, screen: &mut dyn Screen) {
        let line = self.add_to_history();
        self.undo.clear();
        self.redo.clear();
        self.move_by(isize::MAX, screen);
        screen.write("\r\n");
        self.line.clear();
        self.cursor = 0;
        self.prev_rows = 0;
        let answers = std::mem::take(&mut self.asking);
        if answers {
            "> ".clone_into(&mut self.prompt);
        }
        screen.line(line, answers);
    }

    /// `addHistory`.
    fn add_to_history(&mut self) -> String {
        let line: String = self.line.iter().collect();
        if sb_js::trim(&line).is_empty() {
            return line;
        }
        if self.history.front() != Some(&line) {
            self.history.push_front(line.clone());
            self.history.truncate(HISTORY_SIZE);
        }
        self.history_index = -1;
        line
    }

    /// `navigateToPrevious` or, with `step` -1, `navigateToNext`.
    fn navigate(&mut self, step: isize, screen: &mut dyn Screen) {
        self.keep_for_undo();
        let search = self.search.clone().unwrap_or_default();
        let current: String = self.line.iter().collect();
        let mut index = self.history_index + step;
        let found = loop {
            let entry = usize::try_from(index)
                .ok()
                .and_then(|index| self.history.get(index));
            match entry {
                None => break None,
                Some(entry) if entry.starts_with(&search) && *entry != current => {
                    break Some(entry.clone());
                }
                Some(_) => index += step,
            }
        };
        self.history_index = index;
        self.line = found.unwrap_or(search).chars().collect();
        self.cursor = self.line.len();
        self.refresh(screen);
    }

    fn history_previous(&mut self, screen: &mut dyn Screen) {
        if !self.history.is_empty() && signed(self.history.len()) != self.history_index {
            self.navigate(1, screen);
        }
    }

    fn history_next(&mut self, screen: &mut dyn Screen) {
        if !self.history.is_empty() && self.history_index > -1 {
            self.navigate(-1, screen);
        }
    }
}

/// What the characters read so far of one `emitKeys` round are.
enum Parsed {
    More,
    /// A sequence nothing is emitted for.
    Nothing,
    Key(Keypress),
}

/// One round of `emitKeys` over `read`; `timed_out` says its last read gave the empty string.
fn parse(read: &[char], timed_out: bool) -> Parsed {
    let mut rest = read.iter().copied();
    // The next character, or the empty string of the timeout.
    let mut next = || match rest.next() {
        Some(c) => Some(Some(c)),
        None if timed_out => Some(None),
        None => None,
    };
    macro_rules! take {
        () => {
            match next() {
                Some(c) => c,
                None => return Parsed::More,
            }
        };
    }
    let mut ch = take!();
    let mut escaped = false;
    let mut key = Key::default();
    if ch == Some(ESC) {
        escaped = true;
        ch = take!();
        if ch == Some(ESC) {
            ch = take!();
        }
    }
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());

    if escaped && matches!(ch, Some('O' | '[')) {
        let mut code: String = ch.into_iter().collect();
        let mut modifier = 0_u32;
        if ch == Some('O') {
            ch = take!();
            if digit(ch) {
                modifier = ch.and_then(|c| c.to_digit(10)).unwrap_or(1).wrapping_sub(1);
                ch = take!();
            }
            code.extend(ch);
        } else {
            ch = take!();
            if ch == Some('[') {
                code.push('[');
                ch = take!();
            }
            let mut command: String = ch.into_iter().collect();
            macro_rules! more {
                () => {{
                    ch = take!();
                    command.extend(ch);
                }};
            }
            if digit(ch) {
                more!();
                if digit(ch) {
                    more!();
                    if digit(ch) {
                        more!();
                    }
                }
            }
            if ch == Some(';') {
                more!();
                if digit(ch) {
                    command.extend(take!());
                }
            }
            match sequence_code(&command) {
                Some((name, held)) => {
                    code.push_str(&name);
                    modifier = held;
                }
                None => code.push_str(&command),
            }
        }
        key.ctrl = modifier & 4 != 0;
        key.meta = modifier & 10 != 0;
        key.shift = modifier & 1 != 0;
        name_code(&code, &mut key);
    } else {
        match ch {
            Some('\r') => key.name = "return",
            Some('\n') => key.name = "enter",
            Some('\t') => key.name = "tab",
            Some('\x08' | '\x7f') => key.name = "backspace",
            Some(ESC) => key.name = "escape",
            Some(' ') => key.name = "space",
            Some(c) if !escaped && c <= '\x1a' => {
                key.letter = char::from_u32(u32::from(c) + u32::from('a') - 1);
                key.ctrl = true;
            }
            Some(c) if c.is_ascii_alphanumeric() => {
                key.letter = Some(c.to_ascii_lowercase());
                key.shift = c.is_ascii_uppercase();
            }
            None => key.name = "escape",
            Some(_) => {}
        }
        if escaped {
            key.meta = true;
        }
    }

    if escaped {
        return Parsed::Key(Keypress {
            text: None,
            first: Some(ESC),
            key,
        });
    }
    match read.first() {
        Some(&c) => Parsed::Key(Keypress {
            text: Some(c.to_string()),
            first: Some(c),
            key,
        }),
        None => Parsed::Nothing,
    }
}

/// `^(?:(\d\d?)(?:;(\d))?([~^$])|(\d{3}~))$`, else `^((\d;)?(\d))?([A-Za-z])$`.
fn sequence_code(command: &str) -> Option<(String, u32)> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let held = |text: &str| text.parse::<u32>().ok().map_or(0, |n| n.wrapping_sub(1));
    let last = command.chars().next_back()?;
    let head = command.strip_suffix(last)?;
    if matches!(last, '~' | '^' | '$') {
        if last == '~' && head.chars().count() == 3 && digits(head) {
            return Some((command.to_owned(), 0));
        }
        let (number, modifier) = match head.split_once(';') {
            Some((number, modifier)) if modifier.chars().count() == 1 && digits(modifier) => {
                (number, Some(modifier))
            }
            Some(_) => return None,
            None => (head, None),
        };
        // A modifier of `0` stays -1, which has every bit set, as in JavaScript.
        return (number.chars().count() <= 2 && digits(number))
            .then(|| (format!("{number}{last}"), modifier.map_or(0, held)));
    }
    if !last.is_ascii_alphabetic() {
        return None;
    }
    let modifier = match head.split_once(';') {
        Some((one, two)) if one.chars().count() == 1 && two.chars().count() == 1 && digits(one) => {
            two
        }
        Some(_) => return None,
        None => head,
    };
    if !modifier.is_empty() && !(modifier.chars().count() == 1 && digits(modifier)) {
        return None;
    }
    // `match[3] || 1`: the character `0` is not an empty one.
    Some((last.to_string(), held(modifier)))
}

/// The name of an escape sequence's code.
fn name_code(code: &str, key: &mut Key) {
    let (name, shift, ctrl) = match code {
        "[A" | "OA" => ("up", false, false),
        "[B" | "OB" => ("down", false, false),
        "[C" | "OC" => ("right", false, false),
        "[D" | "OD" => ("left", false, false),
        "[F" | "OF" | "[4~" | "[8~" => ("end", false, false),
        "[H" | "OH" | "[1~" | "[7~" => ("home", false, false),
        "[3~" => ("delete", false, false),
        "[a" => ("up", true, false),
        "[b" => ("down", true, false),
        "[c" => ("right", true, false),
        "[d" => ("left", true, false),
        "[3$" => ("delete", true, false),
        "[7$" => ("home", true, false),
        "[8$" => ("end", true, false),
        "Oa" => ("up", false, true),
        "Ob" => ("down", false, true),
        "Oc" => ("right", false, true),
        "Od" => ("left", false, true),
        "[3^" => ("delete", false, true),
        "[7^" => ("home", false, true),
        "[8^" => ("end", false, true),
        // The other keys have names that nothing here acts on.
        _ => ("", false, false),
    };
    key.name = name;
    key.shift |= shift;
    key.ctrl |= ctrl;
}
