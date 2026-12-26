//! `CronDate`: a wall-clock time in the expression's zone, and the search for the next one.

use std::rc::Rc;

use sb_js::date::{self, Zone};

use super::CronError;
use super::pattern::{ANY_WEEK, NTH, Pattern};

const DAYS_IN_MONTH: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
/// Where the recursion of the original overflows Node's stack. A search that ends takes a few
/// hundred steps; one that does not ("30 February" in thousands of named years) reaches this.
const MAX_DEPTH: u32 = 8_000;

/// The `timezone` option.
#[derive(Clone)]
pub struct Zoned {
    /// The name as it was given, and the zone when the system knows the name.
    named: Option<(Rc<str>, Option<Rc<Zone>>)>,
}

impl Zoned {
    pub(super) fn new(name: Option<&str>) -> Self {
        Zoned {
            named: name.map(|name| (name.into(), date::time_zone(name).map(Rc::new))),
        }
    }

    /// The zone to convert in; the message is `toTZ`'s.
    fn zone(&self) -> Result<&Zone, CronError> {
        match &self.named {
            None => Ok(date::system_zone().1),
            Some((_, Some(zone))) => Ok(zone),
            Some((name, None)) => Err(CronError::new(
                "RangeError",
                format!(
                    "toTZ: Invalid timezone '{name}' or date. Please provide a valid IANA timezone (e.g., 'America/New_York', 'Europe/Stockholm'). Original error: Invalid time zone specified: {name}"
                ),
            )),
        }
    }
}

/// The fields; `month` counts from 0.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CronDate {
    pub(super) ms: i64,
    second: i64,
    minute: i64,
    hour: i64,
    day: i64,
    month: i64,
    year: i64,
}

fn utc(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64, ms: i64) -> f64 {
    date::utc_ms(
        year as f64,
        month as f64,
        day as f64,
        hour as f64,
        minute as f64,
        second as f64,
        ms as f64,
    )
}

/// `new Date(Date.UTC(year, month, day)).getUTCDay()`.
fn weekday(year: i64, month: i64, day: i64) -> i64 {
    let days = (utc(year, month, day, 0, 0, 0, 0) / 86_400_000.0).floor() as i64;
    // 1 January 1970 was a Thursday.
    (days + 4).rem_euclid(7)
}

fn last_day_of_month(year: i64, month: i64) -> i64 {
    match usize::try_from(month) {
        Ok(1) | Err(_) => date::utc_fields(utc(year, month + 1, 0, 0, 0, 0, 0)).date as i64,
        Ok(month) => DAYS_IN_MONTH.get(month).copied().unwrap_or_default(),
    }
}

fn last_weekday(year: i64, month: i64) -> i64 {
    let last = last_day_of_month(year, month);
    match weekday(year, month, last) {
        0 => last - 2,
        6 => last - 1,
        _ => last,
    }
}

fn nearest_weekday(year: i64, month: i64, day: i64) -> Option<i64> {
    let last = last_day_of_month(year, month);
    if day > last {
        return None;
    }
    Some(match weekday(year, month, day) {
        0 if day == last => day - 2,
        0 => day + 1,
        6 if day == 1 => day + 2,
        6 => day - 1,
        _ => day,
    })
}

fn is_nth_weekday(year: i64, month: i64, day: i64, weeks: u8) -> bool {
    let name = weekday(year, month, day);
    let count = (1..=day)
        .filter(|d| weekday(year, month, *d) == name)
        .count();
    if weeks & ANY_WEEK != 0
        && count
            .checked_sub(1)
            .and_then(|at| NTH.get(at))
            .is_some_and(|bit| bit & weeks != 0)
    {
        return true;
    }
    if weeks & 32 != 0 {
        return !(day + 1..=last_day_of_month(year, month))
            .any(|d| weekday(year, month, d) == name);
    }
    false
}

/// The fields of the instant in the zone, to the second.
fn wall(zone: &Zone, at: f64) -> CronDate {
    let f = date::local_fields(zone, at);
    CronDate {
        ms: 0,
        second: f.seconds as i64,
        minute: f.minutes as i64,
        hour: f.hours as i64,
        day: f.date as i64,
        month: f.month as i64,
        year: f.year as i64,
    }
}

/// `new CronDate(date).getTime()` with no zone: the instant `Date` reads the wall clock of the
/// process as.
pub(super) fn read_locally(at: f64) -> f64 {
    let zone = date::system_zone().1;
    date::from_local(zone, date::to_local(zone, at))
}

impl CronDate {
    /// `T`: `Date.UTC` of the fields.
    fn as_utc(&self) -> f64 {
        utc(
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            0,
        )
    }

    fn same_wall(&self, other: &CronDate) -> bool {
        (self.year, self.month, self.day) == (other.year, other.month, other.day)
            && (self.hour, self.minute, self.second) == (other.hour, other.minute, other.second)
    }

    /// `k(fields)`: the instant of a wall-clock time. A time the clocks skip moves forward; of
    /// a time they show twice the earlier one is taken.
    fn instant(&self, zone: &Zone) -> f64 {
        let guess = self.as_utc();
        let seen = wall(zone, guess);
        let first = guess + (guess - seen.as_utc());
        let shown = wall(zone, first);
        if shown.same_wall(self) {
            let earlier = first - 3_600_000.0;
            return if wall(zone, earlier).same_wall(self) {
                earlier
            } else {
                first
            };
        }
        let second = first + self.as_utc() - shown.as_utc();
        if wall(zone, second).same_wall(self) {
            return second;
        }
        if first > second { first } else { second }
    }

    /// `new CronDate(date, timezone)`.
    pub(super) fn from_time(at: f64, zoned: &Zoned) -> Result<Self, CronError> {
        if at.is_nan() {
            return Err(CronError::type_error(
                "CronDate: Invalid date passed to CronDate constructor",
            ));
        }
        let zone = zoned.zone().map_err(|error| {
            let name = zoned.named.as_ref().map_or("", |(name, _)| name);
            CronError::type_error(format!(
                "CronDate: Failed to convert date to timezone '{name}'. This may happen with invalid timezone names or dates. Original error: {}",
                error.message
            ))
        })?;
        let mut out = wall(zone, at);
        // `getMilliseconds()`: every offset is a whole number of seconds.
        out.ms = at.rem_euclid(1000.0) as i64;
        Ok(out)
    }

    /// `new CronDate("2026-01-01T09:00:00", timezone)`.
    pub(super) fn from_text(text: &str, zoned: &Zoned) -> Result<Self, CronError> {
        let at = date::parse(text);
        if at.is_nan() {
            return Err(CronError::new(
                "Error",
                "Invalid ISO8601 passed to timezone parser.",
            ));
        }
        let after: String =
            String::from_utf16_lossy(&text.encode_utf16().skip(9).collect::<Vec<u16>>());
        // With a `Z` or a sign past the date the time is absolute, else its fields are read
        // here and taken as fields of the zone.
        let instant = if after.contains(['Z', '+', '-']) {
            let f = date::utc_fields(at);
            CronDate {
                ms: 0,
                second: f.seconds as i64,
                minute: f.minutes as i64,
                hour: f.hours as i64,
                day: f.date as i64,
                month: f.month as i64,
                year: f.year as i64,
            }
            .instant(&Zone::utc())
        } else {
            wall(date::system_zone().1, at).instant(zoned.zone()?)
        };
        Self::from_time(instant, zoned)
    }

    /// `getDate(false).getTime()`.
    pub(super) fn time(&self, zoned: &Zoned) -> Result<f64, CronError> {
        // With no zone `Date` itself reads the fields.
        if zoned.named.is_none() {
            return Ok(date::from_local(date::system_zone().1, self.as_utc()));
        }
        Ok(self.instant(zoned.zone()?))
    }

    /// Normalizes fields that ran over; says whether any did. February counts 28 days here.
    fn apply(&mut self) -> bool {
        let month_length = usize::try_from(self.month)
            .ok()
            .and_then(|month| DAYS_IN_MONTH.get(month));
        let over = !(0..=11).contains(&self.month)
            || month_length.is_some_and(|length| self.day > *length)
            || self.day < 1
            || self.hour > 59
            || self.minute > 59
            || self.second > 59
            || self.hour < 0
            || self.minute < 0
            || self.second < 0;
        if over {
            let at = utc(
                self.year,
                self.month,
                self.day,
                self.hour,
                self.minute,
                self.second,
                self.ms,
            );
            let f = date::utc_fields(at);
            self.ms = f.milliseconds as i64;
            self.second = f.seconds as i64;
            self.minute = f.minutes as i64;
            self.hour = f.hours as i64;
            self.day = f.date as i64;
            self.month = f.month as i64;
            self.year = f.year as i64;
        }
        over
    }

    fn field(&mut self, level: usize) -> &mut i64 {
        match level {
            0 => &mut self.month,
            1 => &mut self.day,
            2 => &mut self.hour,
            3 => &mut self.minute,
            _ => &mut self.second,
        }
    }

    /// `_findMatch` going forward: moves the field of `level` to the next value the pattern
    /// allows. 1 it stood there already, 2 it moved, 3 there is none.
    fn find_next(&mut self, level: usize, pattern: &Pattern) -> u8 {
        let is_day = level == 1;
        let offset = if is_day { -1 } else { 0 };
        let table = match level {
            0 => &pattern.month,
            1 => &pattern.day,
            2 => &pattern.hour,
            3 => &pattern.minute,
            _ => &pattern.second,
        };
        let before = *self.field(level);
        let first_weekday =
            (!pattern.star_dow && is_day).then(|| weekday(self.year, self.month, 1));
        let mut at = before + offset;
        while at < table.len() as i64 {
            let mut hit = usize::try_from(at)
                .ok()
                .and_then(|at| table.get(at))
                .copied()
                .unwrap_or(0)
                != 0;
            if is_day {
                let day = at - offset;
                if !hit {
                    hit = pattern.nearest_weekdays.iter().enumerate().any(|(c, set)| {
                        *set != 0
                            && nearest_weekday(self.year, self.month, c as i64 - offset)
                                == Some(day)
                    });
                }
                if pattern.last_weekday && day == last_weekday(self.year, self.month) {
                    hit = true;
                }
                if pattern.last_day_of_month && day == last_day_of_month(self.year, self.month) {
                    hit = true;
                }
                if let Some(first) = first_weekday {
                    let name = (first + (day - 1)).rem_euclid(7) as usize;
                    let weeks = pattern.day_of_week.get(name).copied().unwrap_or(0);
                    let named = weeks != 0 && is_nth_weekday(self.year, self.month, day, weeks);
                    hit = combine(pattern, hit, named);
                }
            }
            if hit {
                *self.field(level) = at - offset;
                return if before != at - offset { 2 } else { 1 };
            }
            at += 1;
        }
        3
    }

    /// `recurse(pattern, options, 0)`: every call of it to itself is its last step.
    fn search(mut self, pattern: &Pattern) -> Result<Option<CronDate>, CronError> {
        let mut level = 0;
        for _ in 0..MAX_DEPTH {
            if level == 0 && !pattern.star_year {
                let year_at = |year: i64| {
                    usize::try_from(year)
                        .ok()
                        .and_then(|year| pattern.year.get(year))
                        .copied()
                };
                if year_at(self.year) == Some(0) {
                    let next = (self.year + 1..10_000).find(|year| year_at(*year) == Some(1));
                    let Some(next) = next else { return Ok(None) };
                    self = CronDate {
                        ms: 0,
                        second: 0,
                        minute: 0,
                        hour: 0,
                        day: 1,
                        month: 0,
                        year: next,
                    };
                }
                if self.year >= 10_000 {
                    return Ok(None);
                }
            }
            let found = self.find_next(level, pattern);
            if found > 1 {
                for later in level + 1..5 {
                    *self.field(later) = i64::from(later == 1);
                }
                if found == 3 {
                    match level {
                        0 => self.year += 1,
                        _ => *self.field(level - 1) += 1,
                    }
                    *self.field(level) = i64::from(level == 1);
                    self.apply();
                    if level == 0 && !pattern.star_year {
                        while usize::try_from(self.year)
                            .ok()
                            .and_then(|year| pattern.year.get(year))
                            == Some(&0)
                        {
                            self.year += 1;
                        }
                        if self.year >= 10_000 {
                            return Ok(None);
                        }
                    }
                    level = 0;
                    continue;
                } else if self.apply() {
                    // At the month nothing runs over: it is one the table names.
                    level = level.saturating_sub(1);
                    continue;
                }
            }
            level += 1;
            if level >= 5 {
                return Ok(Some(self));
            }
            if self.year >= if pattern.star_year { 3000 } else { 10_000 } {
                return Ok(None);
            }
        }
        Err(CronError::new(
            "RangeError",
            "Maximum call stack size exceeded",
        ))
    }

    /// `increment`.
    pub(super) fn increment(mut self, pattern: &Pattern) -> Result<Option<CronDate>, CronError> {
        self.second += 1;
        self.ms = 0;
        self.apply();
        self.search(pattern)
    }

    /// `match(pattern, options)`.
    pub(super) fn matches(&self, pattern: &Pattern) -> Result<bool, CronError> {
        let in_table = |table: &[u8], at: i64| {
            usize::try_from(at)
                .ok()
                .and_then(|at| table.get(at))
                .copied()
        };
        if !pattern.star_year && in_table(&pattern.year, self.year).unwrap_or(0) == 0 {
            return Ok(false);
        }
        let Some(month) = in_table(&pattern.month, self.month) else {
            return Ok(false);
        };
        if month == 0 {
            return Ok(false);
        }
        let Some(mut day) = in_table(&pattern.day, self.day - 1).map(|d| d != 0) else {
            return Ok(false);
        };
        if !day {
            day = pattern.nearest_weekdays.iter().enumerate().any(|(c, set)| {
                *set != 0 && nearest_weekday(self.year, self.month, c as i64 + 1) == Some(self.day)
            });
        }
        if pattern.last_weekday && self.day == last_weekday(self.year, self.month) {
            day = true;
        }
        if pattern.last_day_of_month && self.day == last_day_of_month(self.year, self.month) {
            day = true;
        }
        if !pattern.star_dow {
            let first = weekday(self.year, self.month, 1);
            let name = (first + (self.day - 1)).rem_euclid(7) as usize;
            let weeks = pattern.day_of_week.get(name).copied().unwrap_or(0);
            let named = weeks != 0 && is_nth_weekday(self.year, self.month, self.day, weeks);
            day = combine(pattern, day, named);
        }
        let set = |table: &[u8], at: i64| in_table(table, at).is_some_and(|v| v != 0);
        Ok(day
            && set(&pattern.hour, self.hour)
            && set(&pattern.minute, self.minute)
            && set(&pattern.second, self.second))
    }
}

/// The day of the month and the weekday: either one, unless the month's day is `*` or a `+`
/// asks for both.
fn combine(pattern: &Pattern, day: bool, named: bool) -> bool {
    if pattern.use_and_logic {
        day && named
    } else if !pattern.star_dom {
        day || named
    } else {
        day && named
    }
}
