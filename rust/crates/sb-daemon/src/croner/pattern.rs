//! `CronPattern`: the expression as one table for each field.

use sb_js::number::parse_int;
use sb_js::{is_js_space, len16, to_lower_case, to_upper_case, trim};

use super::CronError;

/// The weekday bits of `#1` to `#5`.
pub(super) const NTH: [u8; 5] = [1, 2, 4, 8, 16];
const LAST: u8 = 32;
/// Every week of the month.
pub(super) const ANY_WEEK: u8 = 63;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    Second,
    Minute,
    Hour,
    Day,
    Month,
    DayOfWeek,
    Year,
    NearestWeekdays,
}

impl Field {
    fn name(self) -> &'static str {
        match self {
            Field::Second => "second",
            Field::Minute => "minute",
            Field::Hour => "hour",
            Field::Day => "day",
            Field::Month => "month",
            Field::DayOfWeek => "dayOfWeek",
            Field::Year => "year",
            Field::NearestWeekdays => "nearestWeekdays",
        }
    }
}

/// What a value is set to: the field's own mark, or what stands after `#` or `L`.
#[derive(Clone, Copy)]
enum Mark<'a> {
    Plain(u8),
    Nth(&'a str),
}

pub(super) struct Pattern {
    pub(super) second: Vec<u8>,
    pub(super) minute: Vec<u8>,
    pub(super) hour: Vec<u8>,
    pub(super) day: Vec<u8>,
    pub(super) month: Vec<u8>,
    pub(super) day_of_week: Vec<u8>,
    pub(super) year: Vec<u8>,
    pub(super) nearest_weekdays: Vec<u8>,
    pub(super) last_day_of_month: bool,
    pub(super) last_weekday: bool,
    pub(super) star_dom: bool,
    pub(super) star_dow: bool,
    pub(super) star_year: bool,
    pub(super) use_and_logic: bool,
}

/// `replace(/word/gi, with)` for an ASCII word: no other letter folds to one of ASCII's.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::new();
    let mut from = 0;
    for (at, _) in lower.match_indices(word) {
        out.push_str(text.get(from..at).unwrap_or_default());
        out.push_str(with);
        // A byte offset into the text, to cut it at.
        #[allow(clippy::disallowed_methods)]
        {
            from = at + word.len();
        }
    }
    out.push_str(text.get(from..).unwrap_or_default());
    out
}

fn replace_words(text: String, words: &[(&str, &str)]) -> String {
    words
        .iter()
        .fold(text, |text, (word, with)| replace_word(&text, word, with))
}

const MONTHS: [(&str, &str); 12] = [
    ("jan", "1"),
    ("feb", "2"),
    ("mar", "3"),
    ("apr", "4"),
    ("may", "5"),
    ("jun", "6"),
    ("jul", "7"),
    ("aug", "8"),
    ("sep", "9"),
    ("oct", "10"),
    ("nov", "11"),
    ("dec", "12"),
];
const DAYS: [(&str, &str); 8] = [
    ("-sun", "-7"),
    ("sun", "0"),
    ("mon", "1"),
    ("tue", "2"),
    ("wed", "3"),
    ("thu", "4"),
    ("fri", "5"),
    ("sat", "6"),
];

fn nickname(pattern: &str) -> Result<String, CronError> {
    Ok(match to_lower_case(trim(pattern)).as_str() {
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        "@reboot" => {
            return Err(CronError::type_error(
                "CronPattern: @reboot is not supported in this environment. This is an event-based trigger that requires system startup detection.",
            ));
        }
        _ => pattern,
    }
    .to_owned())
}

fn allowed(index: usize, text: &str) -> bool {
    text.chars().all(|c| {
        matches!(c, '/' | '*' | '0'..='9' | ',' | '-')
            || (index == 3 && matches!(c, 'W' | 'w' | 'L' | 'l'))
            || (index == 5 && matches!(c, '#' | 'L' | 'l'))
    })
}

impl Pattern {
    pub(super) fn parse(expression: &str) -> Result<Self, CronError> {
        let pattern = if expression.contains('@') {
            trim(&nickname(expression)?).to_owned()
        } else {
            expression.to_owned()
        };
        let mut parts: Vec<String> = pattern
            .split(is_js_space)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect();
        if !(5..=7).contains(&parts.len()) {
            return Err(CronError::type_error(format!(
                "CronPattern: invalid configuration format ('{pattern}'), exactly five, six, or seven space separated parts are required."
            )));
        }
        if parts.len() == 5 {
            parts.insert(0, "0".to_owned());
        }
        if parts.len() == 6 {
            parts.push("*".to_owned());
        }
        let Ok(mut e) = <[String; 7]>::try_from(parts) else {
            unreachable!("the parts were counted and padded");
        };
        let mut this = Pattern {
            second: vec![0; 60],
            minute: vec![0; 60],
            hour: vec![0; 24],
            day: vec![0; 31],
            month: vec![0; 12],
            day_of_week: vec![0; 7],
            year: vec![0; 10_000],
            nearest_weekdays: vec![0; 31],
            last_day_of_month: false,
            last_weekday: false,
            star_dom: false,
            star_dow: false,
            star_year: false,
            use_and_logic: false,
        };
        if to_upper_case(&e[3]) == "LW" {
            this.last_weekday = true;
            e[3] = String::new();
        } else if to_upper_case(&e[3]).contains('L') {
            e[3] = replace_word(&e[3], "l", "");
            this.last_day_of_month = true;
        }
        this.star_dom = e[3] == "*";
        this.star_year = e[6] == "*";
        if len16(&e[4]) >= 3 {
            e[4] = replace_words(std::mem::take(&mut e[4]), &MONTHS);
        }
        if len16(&e[5]) >= 3 {
            e[5] = replace_words(std::mem::take(&mut e[5]), &DAYS);
        }
        if let Some(rest) = e[5].strip_prefix('+') {
            this.use_and_logic = true;
            e[5] = rest.to_owned();
            if e[5].is_empty() {
                return Err(CronError::type_error(
                    "CronPattern: Day-of-week field cannot be empty after '+' modifier.",
                ));
            }
        }
        this.star_dow = e[5] == "*";
        if pattern.contains('?') {
            for part in &mut e {
                *part = part.replace('?', "*");
            }
        }
        for (index, part) in e.iter().enumerate() {
            if !allowed(index, part) {
                return Err(CronError::type_error(format!(
                    "CronPattern: configuration entry {index} ({part}) contains illegal characters."
                )));
            }
        }
        this.part(Field::Second, &e[0], 0.0, 1)?;
        this.part(Field::Minute, &e[1], 0.0, 1)?;
        this.part(Field::Hour, &e[2], 0.0, 1)?;
        this.part(Field::Day, &e[3], -1.0, 1)?;
        this.part(Field::Month, &e[4], -1.0, 1)?;
        this.part(Field::DayOfWeek, &e[5], 0.0, ANY_WEEK)?;
        this.part(Field::Year, &e[6], 0.0, 1)?;
        Ok(this)
    }

    fn table(&mut self, field: Field) -> &mut Vec<u8> {
        match field {
            Field::Second => &mut self.second,
            Field::Minute => &mut self.minute,
            Field::Hour => &mut self.hour,
            Field::Day => &mut self.day,
            Field::Month => &mut self.month,
            Field::DayOfWeek => &mut self.day_of_week,
            Field::Year => &mut self.year,
            Field::NearestWeekdays => &mut self.nearest_weekdays,
        }
    }

    /// `partToArray`.
    fn part(&mut self, field: Field, text: &str, offset: f64, mark: u8) -> Result<(), CronError> {
        let last_day = field == Field::Day && self.last_day_of_month;
        let last_weekday = field == Field::Day && self.last_weekday;
        if text.is_empty() && !last_day && !last_weekday {
            return Err(CronError::type_error(format!(
                "CronPattern: configuration entry {} ({text}) is empty, check for trailing spaces.",
                field.name()
            )));
        }
        if text == "*" {
            self.table(field).fill(mark);
            return Ok(());
        }
        if text.contains(',') {
            for one in text.split(',') {
                self.part(field, one, offset, mark)?;
            }
            Ok(())
        } else if text.contains('-') && text.contains('/') {
            self.range_with_stepping(text, field, offset, mark)
        } else if text.contains('-') {
            self.range(text, field, offset, mark)
        } else if text.contains('/') {
            self.stepping(text, field, mark)
        } else if !text.is_empty() {
            self.number(text, field, offset, mark)
        } else {
            Ok(())
        }
    }

    fn number(&mut self, text: &str, field: Field, offset: f64, mark: u8) -> Result<(), CronError> {
        let (value, nth) = extract_nth(text, field)?;
        let weekday = to_upper_case(text).contains('W');
        if field != Field::Day && weekday {
            return Err(CronError::type_error(
                "CronPattern: Nearest weekday modifier (W) only allowed in day-of-month.",
            ));
        }
        let field = if weekday {
            Field::NearestWeekdays
        } else {
            field
        };
        let at = parse_int(value, 10) + offset;
        if at.is_nan() {
            return Err(CronError::type_error(format!(
                "CronPattern: {} is not a number: '{text}'",
                field.name()
            )));
        }
        self.set(field, at, mark_of(nth, mark))
    }

    fn set(&mut self, field: Field, mut at: f64, mark: Mark<'_>) -> Result<(), CronError> {
        let range = |at: f64, name: &str| {
            CronError::new(
                "RangeError",
                format!(
                    "CronPattern: Invalid value for {name}: {}",
                    sb_js::number::number_to_string(at)
                ),
            )
        };
        if field == Field::DayOfWeek {
            if at == 7.0 {
                at = 0.0;
            }
            if !(0.0..=6.0).contains(&at) {
                return Err(range(at, field.name()));
            }
            return self.set_nth(at as usize, mark);
        }
        let allowed = match field {
            Field::Second | Field::Minute => (0.0..60.0).contains(&at),
            Field::Hour => (0.0..24.0).contains(&at),
            Field::Day | Field::NearestWeekdays => (0.0..31.0).contains(&at),
            Field::Month => (0.0..12.0).contains(&at),
            Field::Year => (1.0..10_000.0).contains(&at),
            Field::DayOfWeek => true,
        };
        if !allowed {
            let mut error = range(at, field.name());
            if field == Field::Year {
                error.message.push_str(" (supported range: 1-9999)");
            }
            return Err(error);
        }
        // `#` and `L` are refused outside the weekday, so the mark is a number here.
        let mark = match mark {
            Mark::Plain(mark) => mark,
            Mark::Nth(_) => 1,
        };
        if let Some(slot) = self.table(field).get_mut(at as usize) {
            *slot = mark;
        }
        Ok(())
    }

    fn set_nth(&mut self, day: usize, mark: Mark<'_>) -> Result<(), CronError> {
        let out_of_range = |value: &str, kind: &str| {
            CronError::type_error(format!(
                "CronPattern: nth weekday out of range, should be 1-5 or L. Value: {value}, Type: {kind}"
            ))
        };
        let Some(slot) = self.day_of_week.get_mut(day) else {
            return Ok(());
        };
        match mark {
            Mark::Plain(ANY_WEEK) => *slot = ANY_WEEK,
            Mark::Plain(n) => return Err(out_of_range(&n.to_string(), "number")),
            Mark::Nth(text) if to_upper_case(text) == "L" => *slot |= LAST,
            Mark::Nth(text) => {
                let n = sb_js::number::to_number(text);
                let bit = (n < 6.0 && n > 0.0)
                    .then(|| NTH.get((n - 1.0) as usize))
                    .flatten();
                match bit {
                    Some(bit) => *slot |= bit,
                    None => return Err(out_of_range(text, "string")),
                }
            }
        }
        Ok(())
    }

    fn not_nan(value: f64, message: &str) -> Result<(), CronError> {
        if value.is_nan() {
            Err(CronError::type_error(message))
        } else {
            Ok(())
        }
    }

    fn check_range(
        &mut self,
        low: f64,
        high: f64,
        step: Option<f64>,
        field: Field,
        text: &str,
    ) -> Result<(), CronError> {
        if low > high {
            return Err(CronError::type_error(format!(
                "CronPattern: From value is larger than to value: '{text}'"
            )));
        }
        if let Some(step) = step {
            if step == 0.0 {
                return Err(CronError::type_error(
                    "CronPattern: Syntax error, illegal stepping: 0",
                ));
            }
            let len = self.table(field).len();
            if step > len as f64 {
                return Err(CronError::type_error(format!(
                    "CronPattern: Syntax error, steps cannot be greater than maximum value of part ({len})"
                )));
            }
        }
        Ok(())
    }

    /// Sets `low`, `low + step`, … up to `high`; the first value out of the field ends it.
    fn set_each(
        &mut self,
        field: Field,
        low: f64,
        high: f64,
        step: f64,
        mark: Mark<'_>,
    ) -> Result<(), CronError> {
        let mut at = low;
        while at <= high {
            self.set(field, at, mark)?;
            at += step;
        }
        Ok(())
    }

    fn range_with_stepping(
        &mut self,
        text: &str,
        field: Field,
        offset: f64,
        mark: u8,
    ) -> Result<(), CronError> {
        if to_upper_case(text).contains('W') {
            return Err(CronError::type_error(
                "CronPattern: Syntax error, W is not allowed in ranges with stepping.",
            ));
        }
        let (value, nth) = extract_nth(text, field)?;
        // `^(\d+)-(\d+)\/(\d+)$`
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        let parts = value
            .split_once('-')
            .and_then(|(low, rest)| rest.split_once('/').map(|(high, step)| (low, high, step)))
            .filter(|(low, high, step)| digits(low) && digits(high) && digits(step));
        let Some((low, high, step)) = parts else {
            return Err(CronError::type_error(format!(
                "CronPattern: Syntax error, illegal range with stepping: '{text}'"
            )));
        };
        let low = parse_int(low, 10) + offset;
        let high = parse_int(high, 10) + offset;
        let step = parse_int(step, 10);
        Self::not_nan(low, "CronPattern: Syntax error, illegal lower range (NaN)")?;
        Self::not_nan(high, "CronPattern: Syntax error, illegal upper range (NaN)")?;
        Self::not_nan(step, "CronPattern: Syntax error, illegal stepping: (NaN)")?;
        self.check_range(low, high, Some(step), field, text)?;
        self.set_each(field, low, high, step, mark_of(nth, mark))
    }

    fn range(&mut self, text: &str, field: Field, offset: f64, mark: u8) -> Result<(), CronError> {
        if to_upper_case(text).contains('W') {
            return Err(CronError::type_error(
                "CronPattern: Syntax error, W is not allowed in a range.",
            ));
        }
        let (value, nth) = extract_nth(text, field)?;
        let parts: Vec<&str> = value.split('-').collect();
        let [low, high] = parts.as_slice() else {
            return Err(CronError::type_error(format!(
                "CronPattern: Syntax error, illegal range: '{text}'"
            )));
        };
        let low = parse_int(low, 10) + offset;
        let high = parse_int(high, 10) + offset;
        Self::not_nan(low, "CronPattern: Syntax error, illegal lower range (NaN)")?;
        Self::not_nan(high, "CronPattern: Syntax error, illegal upper range (NaN)")?;
        self.check_range(low, high, None, field, text)?;
        self.set_each(field, low, high, 1.0, mark_of(nth, mark))
    }

    fn stepping(&mut self, text: &str, field: Field, mark: u8) -> Result<(), CronError> {
        if to_upper_case(text).contains('W') {
            return Err(CronError::type_error(
                "CronPattern: Syntax error, W is not allowed in parts with stepping.",
            ));
        }
        let (value, nth) = extract_nth(text, field)?;
        let parts: Vec<&str> = value.split('/').collect();
        let [prefix, step] = parts.as_slice() else {
            return Err(CronError::type_error(format!(
                "CronPattern: Syntax error, illegal stepping: '{text}'"
            )));
        };
        if prefix.is_empty() {
            return Err(CronError::type_error(format!(
                "CronPattern: Syntax error, stepping with missing prefix ('{text}') is not allowed. Use wildcard (*/step) or range (min-max/step) instead."
            )));
        }
        if *prefix != "*" {
            return Err(CronError::type_error(format!(
                "CronPattern: Syntax error, stepping with numeric prefix ('{text}') is not allowed. Use wildcard (*/step) or range (min-max/step) instead."
            )));
        }
        let step = parse_int(step, 10);
        Self::not_nan(step, "CronPattern: Syntax error, illegal stepping: (NaN)")?;
        let last = self.table(field).len() as f64 - 1.0;
        self.check_range(0.0, last, Some(step), field, text)?;
        self.set_each(field, 0.0, last, step, mark_of(nth, mark))
    }
}

fn mark_of(nth: Option<&str>, mark: u8) -> Mark<'_> {
    match nth {
        Some(nth) if !nth.is_empty() => Mark::Nth(nth),
        _ => Mark::Plain(mark),
    }
}

/// `extractNth`: the value and what follows `#`, or the `L` it ends in.
fn extract_nth(text: &str, field: Field) -> Result<(&str, Option<&str>), CronError> {
    if text.contains('#') {
        if field != Field::DayOfWeek {
            return Err(CronError::new(
                "Error",
                "CronPattern: nth (#) only allowed in day-of-week field",
            ));
        }
        let mut pieces = text.split('#');
        let value = pieces.next().unwrap_or_default();
        Ok((value, pieces.next()))
    } else if to_upper_case(text).ends_with('L') {
        if field != Field::DayOfWeek {
            return Err(CronError::new(
                "Error",
                "CronPattern: L modifier only allowed in day-of-week field (use L alone for day-of-month)",
            ));
        }
        let mut chars = text.chars();
        chars.next_back();
        Ok((chars.as_str(), Some("L")))
    } else {
        Ok((text, None))
    }
}
