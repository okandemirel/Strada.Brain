//! `Date.parse`, after V8's `DateParser`: the ES5 date-time form first, and whatever that does
//! not take goes to V8's lenient legacy parser.

use super::tz::Zone;
use super::{from_local, make_date, make_day, make_time, system_zone, time_clip};

/// `Date.parse(text)`, local forms read in the process's zone.
pub fn parse(text: &str) -> f64 {
    parse_in(text, system_zone().1)
}

/// [`parse`] with the local zone given.
pub fn parse_in(text: &str, zone: &Zone) -> f64 {
    let units: Vec<u16> = text.encode_utf16().collect();
    let Some(date) = parse_fields(&units) else {
        return f64::NAN;
    };
    let day = make_day(date.year as f64, date.month as f64, date.day as f64);
    let [h, m, s, ms] = date.time.map(f64::from);
    let local = make_date(day, make_time(h, m, s, ms));
    match date.utc_offset_seconds {
        None => from_local(zone, local),
        Some(offset) => time_clip(local - offset as f64 * 1000.0),
    }
}

struct Parsed {
    year: i64,
    month: i64,
    day: i64,
    time: [i32; 4],
    utc_offset_seconds: Option<i64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Keyword {
    Month(i64),
    AmPm(i32),
    Zone(i64),
    TimeSeparator,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
enum Token {
    End,
    Number { value: i32, length: usize },
    Symbol(u8),
    Word { keyword: Keyword, length: usize },
    Space,
    Unknown,
    Invalid,
}

impl Token {
    /// A number written with exactly `n` digits.
    fn fixed(self, n: usize) -> Option<i32> {
        match self {
            Token::Number { value, length } if length == n => Some(value),
            _ => None,
        }
    }

    fn sign(self) -> Option<i64> {
        match self {
            Token::Symbol(b'+') => Some(1),
            Token::Symbol(b'-') => Some(-1),
            _ => None,
        }
    }

    fn is_z(self) -> bool {
        matches!(
            self,
            Token::Word {
                keyword: Keyword::Zone(0),
                length: 1
            }
        )
    }
}

/// The digits V8 reads into a number; further ones are ignored.
const MAX_SIGNIFICANT_DIGITS: usize = 9;

struct Scanner<'a> {
    units: &'a [u16],
    at: usize,
    next: Token,
}

fn is_digit(c: u16) -> bool {
    (u16::from(b'0')..=u16::from(b'9')).contains(&c)
}

fn is_space(c: u16) -> bool {
    char::from_u32(u32::from(c)).is_some_and(crate::is_js_space)
}

impl<'a> Scanner<'a> {
    fn new(units: &'a [u16]) -> Self {
        let mut scanner = Self {
            units,
            at: 0,
            next: Token::End,
        };
        scanner.next = scanner.scan();
        scanner
    }

    fn peek(&self) -> Token {
        self.next
    }

    fn take(&mut self) -> Token {
        let token = self.next;
        self.next = self.scan();
        token
    }

    fn skip(&mut self, symbol: u8) -> bool {
        let found = self.next == Token::Symbol(symbol);
        if found {
            self.take();
        }
        found
    }

    fn current(&self) -> Option<u16> {
        self.units.get(self.at).copied()
    }

    fn eat_while(&mut self, keep: impl Fn(u16) -> bool) -> &'a [u16] {
        let start = self.at;
        while self.current().is_some_and(&keep) {
            self.at += 1;
        }
        self.units.get(start..self.at).unwrap_or_default()
    }

    fn scan(&mut self) -> Token {
        let Some(c) = self.current() else {
            return Token::End;
        };
        if is_digit(c) {
            let digits = self.eat_while(is_digit);
            let value = digits
                .iter()
                .skip_while(|&&d| d == u16::from(b'0'))
                .take(MAX_SIGNIFICANT_DIGITS)
                .fold(0, |n, &d| n * 10 + i32::from(d - u16::from(b'0')));
            return Token::Number {
                value,
                length: digits.len(),
            };
        }
        if let Ok(symbol @ (b':' | b'-' | b'+' | b'.' | b')')) = u8::try_from(c) {
            self.at += 1;
            return Token::Symbol(symbol);
        }
        // V8 ends a word at white space but not at U+2028 or U+2029.
        let in_word =
            |c: u16| c >= u16::from(b'A') && (!is_space(c) || matches!(c, 0x2028 | 0x2029));
        if in_word(c) {
            let word = self.eat_while(in_word);
            return Token::Word {
                keyword: keyword(word),
                length: word.len(),
            };
        }
        if is_space(c) {
            // One token a character: U+2028 after a space is then read as a word.
            self.at += 1;
            return Token::Space;
        }
        if c == u16::from(b'(') {
            let mut balance = 0_i64;
            while let Some(c) = self.current() {
                if c == u16::from(b')') {
                    balance -= 1;
                } else if c == u16::from(b'(') {
                    balance += 1;
                }
                self.at += 1;
                if balance <= 0 {
                    break;
                }
            }
            return Token::Unknown;
        }
        self.at += 1;
        Token::Unknown
    }
}

/// The word's first three letters; only a month name may be longer than its keyword.
fn keyword(word: &[u16]) -> Keyword {
    let mut prefix = [0_u16; 3];
    for (slot, &unit) in prefix.iter_mut().zip(word) {
        *slot = unit | 0x20;
    }
    let text = String::from_utf16_lossy(&prefix);
    let text = text.trim_end_matches('\0');
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    if let Some((_, month)) = MONTHS.iter().zip(1..).find(|(name, _)| **name == text) {
        return Keyword::Month(month);
    }
    if word.len() > 3 {
        return Keyword::Other;
    }
    match text {
        "am" => Keyword::AmPm(0),
        "pm" => Keyword::AmPm(12),
        "ut" | "utc" | "gmt" | "z" => Keyword::Zone(0),
        "edt" => Keyword::Zone(-4),
        "cdt" | "est" => Keyword::Zone(-5),
        "cst" | "mdt" => Keyword::Zone(-6),
        "mst" | "pdt" => Keyword::Zone(-7),
        "pst" => Keyword::Zone(-8),
        "t" => Keyword::TimeSeparator,
        _ => Keyword::Other,
    }
}

#[derive(Default)]
struct Day {
    parts: Vec<i64>,
    named_month: Option<i64>,
    iso: bool,
}

impl Day {
    fn add(&mut self, n: i64) -> bool {
        let room = self.parts.len() < 3;
        if room {
            self.parts.push(n);
        }
        room
    }

    fn finish(&self) -> Option<(i64, i64, i64)> {
        let count = self.parts.len();
        if count == 0 {
            return None;
        }
        // Day and month default to 1.
        let part = |i: usize| self.parts.get(i).copied().unwrap_or(1);
        let is_day = |n: i64| (1..=31).contains(&n);
        let (mut year, month, day) = match self.named_month {
            None if self.iso || !is_day(part(0)) => (part(0), part(1), part(2)),
            None => (part(2), part(0), part(1)),
            Some(month) if !is_day(part(0)) => (part(0), month, part(1)),
            Some(month) => (part(1), month, part(0)),
        };
        if !self.iso {
            if (0..=49).contains(&year) {
                year += 2000;
            } else if (50..=99).contains(&year) {
                year += 1900;
            }
        }
        ((1..=12).contains(&month) && is_day(day)).then_some((year, month - 1, day))
    }
}

#[derive(Default)]
struct Time {
    parts: Vec<i32>,
    half: Option<i32>,
}

impl Time {
    fn add(&mut self, n: i32) -> bool {
        let room = self.parts.len() < 4;
        if room {
            self.parts.push(n);
        }
        room
    }

    fn add_final(&mut self, n: i32) -> bool {
        let added = self.add(n);
        if added {
            self.parts.resize(4, 0);
        }
        added
    }

    fn expects(&self, n: i32) -> bool {
        match self.parts.len() {
            1 | 2 => is_minute(n),
            3 => (0..=999).contains(&n),
            _ => false,
        }
    }

    fn finish(&self) -> Option<[i32; 4]> {
        let mut t = [0; 4];
        for (slot, part) in t.iter_mut().zip(&self.parts) {
            *slot = *part;
        }
        let [mut hour, minute, second, ms] = t;
        if let Some(offset) = self.half {
            if !(0..=12).contains(&hour) {
                return None;
            }
            hour = hour % 12 + offset;
        }
        let in_range = (0..=23).contains(&hour)
            && is_minute(minute)
            && is_minute(second)
            && (0..=999).contains(&ms);
        let midnight_24 = hour == 24 && minute == 0 && second == 0 && ms == 0;
        (in_range || midnight_24).then_some([hour, minute, second, ms])
    }
}

fn is_minute(n: i32) -> bool {
    (0..=59).contains(&n)
}

#[derive(Default)]
struct Offset {
    sign: Option<i64>,
    hour: Option<i64>,
    minute: Option<i64>,
}

impl Offset {
    fn set(&mut self, hours: i64) {
        self.sign = Some(if hours < 0 { -1 } else { 1 });
        self.hour = Some(hours.abs());
        self.minute = Some(0);
    }

    fn expects(&self, n: i32) -> bool {
        self.hour.is_some() && self.minute.is_none() && is_minute(n)
    }

    fn is_utc(&self) -> bool {
        self.hour == Some(0) && self.minute == Some(0)
    }

    fn finish(&self) -> Option<Option<i64>> {
        let Some(sign) = self.sign else {
            return Some(None);
        };
        // V8 adds in 32 bits, where an absurd hour wraps around.
        let low = |n: Option<i64>| n.unwrap_or(0) as u32;
        let total = low(self.hour)
            .wrapping_mul(3600)
            .wrapping_add(low(self.minute).wrapping_mul(60));
        // Past a small integer V8 gives up.
        let total = i32::try_from(total).ok()?;
        Some(Some(sign * i64::from(total)))
    }
}

/// The first three significant digits of a fraction of a second.
fn milliseconds(value: i32, length: usize) -> i32 {
    match length {
        1 => value * 100,
        2 => value * 10,
        3 => value,
        _ => {
            let drop = u32::try_from(length.min(MAX_SIGNIFICANT_DIGITS) - 3).unwrap_or_default();
            value / 10_i32.pow(drop)
        }
    }
}

fn parse_fields(units: &[u16]) -> Option<Parsed> {
    // V8's reader takes a NUL for the end of the text.
    let units = units.split(|&u| u == 0).next().unwrap_or_default();
    let mut scan = Scanner::new(units);
    let (mut day, mut time, mut offset) = (Day::default(), Time::default(), Offset::default());
    let mut token = es5(&mut scan, &mut day, &mut time, &mut offset);
    if token == Token::Invalid {
        return None;
    }
    let mut read_number = !day.parts.is_empty();
    while token != Token::End {
        match token {
            Token::Number { value: n, .. } => {
                read_number = true;
                if scan.skip(b':') {
                    if scan.skip(b':') {
                        if !time.parts.is_empty() {
                            return None;
                        }
                        time.add(n);
                        time.add(0);
                    } else {
                        if !time.add(n) {
                            return None;
                        }
                        if scan.peek() == Token::Symbol(b'.') {
                            scan.take();
                        }
                    }
                } else if scan.skip(b'.') && time.expects(n) {
                    time.add(n);
                    let Token::Number { value, length } = scan.take() else {
                        return None;
                    };
                    time.add_final(milliseconds(value, length));
                } else if offset.expects(n) {
                    offset.minute = Some(i64::from(n));
                } else if time.expects(n) {
                    time.add_final(n);
                    let next = scan.peek();
                    if !(next == Token::End
                        || next == Token::Space
                        || next.is_z()
                        || next.sign().is_some())
                    {
                        return None;
                    }
                } else {
                    if !day.add(i64::from(n)) {
                        return None;
                    }
                    scan.skip(b'-');
                }
            }
            Token::Word { keyword, .. } => match keyword {
                Keyword::AmPm(half) if !time.parts.is_empty() => time.half = Some(half),
                Keyword::Month(month) => {
                    day.named_month = Some(month);
                    scan.skip(b'-');
                }
                Keyword::Zone(hours) if read_number => offset.set(hours),
                _ if read_number => return None,
                // Before the first number, an unknown word must be set off from it.
                _ if matches!(scan.peek(), Token::Number { .. }) => return None,
                _ => {}
            },
            _ if token.sign().is_some() && (offset.is_utc() || !time.parts.is_empty()) => {
                offset.sign = token.sign();
                let (mut n, mut length) = (0, 0);
                if let Token::Number { value, length: l } = scan.peek() {
                    scan.take();
                    (n, length) = (i64::from(value), l);
                }
                read_number = true;
                if scan.peek() == Token::Symbol(b':') {
                    offset.hour = Some(n);
                    offset.minute = None;
                } else if length == 1 || length == 2 {
                    offset.hour = Some(n);
                    offset.minute = Some(0);
                } else if length == 3 || length == 4 {
                    offset.hour = Some(n / 100);
                    offset.minute = Some(n % 100);
                } else {
                    return None;
                }
            }
            _ if (token.sign().is_some() || token == Token::Symbol(b')')) && read_number => {
                return None;
            }
            _ => {}
        }
        token = scan.take();
    }
    let (year, month, date) = day.finish()?;
    Some(Parsed {
        year,
        month,
        day: date,
        time: time.finish()?,
        utc_offset_seconds: offset.finish()?,
    })
}

/// The ES5 form. Gives `End` when it took everything, else the first token the legacy parser is
/// to start with.
fn es5(scan: &mut Scanner<'_>, day: &mut Day, time: &mut Time, offset: &mut Offset) -> Token {
    if scan.peek().sign().is_some() {
        let sign_token = scan.take();
        let (Some(sign), Some(year)) = (sign_token.sign(), scan.peek().fixed(6)) else {
            return sign_token;
        };
        scan.take();
        if sign < 0 && year == 0 {
            return sign_token;
        }
        day.add(sign * i64::from(year));
    } else if let Some(year) = scan.peek().fixed(4) {
        scan.take();
        day.add(i64::from(year));
    } else {
        return scan.take();
    }
    if scan.skip(b'-') {
        let Some(month) = scan.peek().fixed(2).filter(|m| (1..=12).contains(m)) else {
            return scan.take();
        };
        scan.take();
        day.add(i64::from(month));
        if scan.skip(b'-') {
            let Some(date) = scan.peek().fixed(2).filter(|d| (1..=31).contains(d)) else {
                return scan.take();
            };
            scan.take();
            day.add(i64::from(date));
        }
    }
    let separator = matches!(
        scan.peek(),
        Token::Word {
            keyword: Keyword::TimeSeparator,
            ..
        }
    );
    if !separator {
        if scan.peek() != Token::End {
            return scan.take();
        }
    } else {
        scan.take();
        if es5_time(scan, time, offset).is_none() || scan.peek() != Token::End {
            return Token::Invalid;
        }
    }
    // A date alone is UTC, a date and time without an offset is local.
    if offset.hour.is_none() && time.parts.is_empty() {
        offset.set(0);
    }
    day.iso = true;
    Token::End
}

/// `HH:mm[:ss[.sss]][Z|±hh:mm|±hhmm]` after the `T`.
fn es5_time(scan: &mut Scanner<'_>, time: &mut Time, offset: &mut Offset) -> Option<()> {
    let hour = scan.peek().fixed(2).filter(|h| (0..=24).contains(h))?;
    scan.take();
    let hour_24 = hour == 24;
    time.add(hour);
    if !scan.skip(b':') {
        return None;
    }
    let part = |scan: &mut Scanner<'_>| {
        let n = scan
            .peek()
            .fixed(2)
            .filter(|&n| is_minute(n) && !(hour_24 && n > 0))?;
        scan.take();
        Some(n)
    };
    time.add(part(scan)?);
    if scan.skip(b':') {
        time.add(part(scan)?);
        if scan.skip(b'.') {
            let Token::Number { value, length } = scan.peek() else {
                return None;
            };
            if hour_24 && value > 0 {
                return None;
            }
            scan.take();
            time.add(milliseconds(value, length));
        }
    }
    if scan.peek().is_z() {
        scan.take();
        offset.set(0);
    } else if let Some(sign) = scan.peek().sign() {
        scan.take();
        offset.sign = Some(sign);
        if let Some(hhmm) = scan.peek().fixed(4) {
            scan.take();
            if !(0..=23).contains(&(hhmm / 100)) || !is_minute(hhmm % 100) {
                return None;
            }
            offset.hour = Some(i64::from(hhmm / 100));
            offset.minute = Some(i64::from(hhmm % 100));
        } else {
            let h = scan.peek().fixed(2).filter(|h| (0..=23).contains(h))?;
            scan.take();
            offset.hour = Some(i64::from(h));
            if !scan.skip(b':') {
                return None;
            }
            let m = scan.peek().fixed(2).filter(|&m| is_minute(m))?;
            scan.take();
            offset.minute = Some(i64::from(m));
        }
    }
    Some(())
}
