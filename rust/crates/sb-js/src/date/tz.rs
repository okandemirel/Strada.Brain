//! The offsets of a time zone as V8 sees them, through ICU.
//!
//! Vendored from `crates/js-compat/src/tz.rs` of rust-anything (MIT, `../jsre/LICENSE-MIT`),
//! with its data in `tzdata.rs`. What V8 asks ICU for is here: `getOffset(t, false)` for the
//! local time of an instant, and `getOffsetFromLocal(t, FORMER, FORMER)` for the instant of a
//! local time (in a gap, the offset before it; in a repeated hour, the earlier instant). The
//! process's own zone is found in `system.rs`; the original's C library calls are not taken.

use super::tzdata;

/// One zone of `tzdata::ZONES`: ICU's `OlsonTimeZone` data.
pub(super) struct ZoneData {
    /// Transition times, in seconds.
    pub trans: &'static [i64],
    /// The type each transition starts.
    pub types: &'static [u8],
    /// Raw and saving offset of each type, in seconds.
    pub offsets: &'static [i32],
    /// The rule that follows the transitions from January 1 of `year`, UTC.
    pub fin: Option<Final>,
}

#[derive(Clone, Copy)]
pub(super) struct Final {
    pub rule: u8,
    pub raw: i32,
    pub year: i32,
}

/// A zone ICU can be in: one of its data, or a `SimpleTimeZone` it makes itself.
pub struct Zone {
    kind: Kind,
}

enum Kind {
    Olson {
        data: &'static ZoneData,
        /// The final rule, and the time (`finalStartMillis`) it takes over from.
        fin: Option<(Simple, f64)>,
    },
    Simple(Simple),
}

impl Zone {
    /// UTC, ICU's zone when nothing else is found (`Etc/Unknown`).
    pub fn utc() -> Self {
        Zone {
            kind: Kind::Simple(Simple::fixed(0)),
        }
    }

    /// The zone ICU's `createSystemTimeZone` makes for an ID it has data for.
    pub fn named(id: &[u8]) -> Option<Self> {
        let at = tzdata::NAMES
            .binary_search_by(|(name, _)| name.as_bytes().cmp(id))
            .ok()?;
        let data = &tzdata::ZONES[usize::from(tzdata::NAMES[at].1)];
        let fin = data.fin.map(|f| {
            let r = tzdata::RULES[usize::from(f.rule)];
            let start = Rule::decode(r[0], r[1], r[2], r[3] * 1000, r[4]);
            let end = Rule::decode(r[5], r[6], r[7], r[8] * 1000, r[9]);
            let zone = Simple {
                raw: f.raw * 1000,
                rules: Some((start, end)),
                savings: r[10] * 1000,
            };
            (
                zone,
                days_from_civil(i64::from(f.year), 0, 1) as f64 * MS_PER_DAY,
            )
        });
        Some(Zone {
            kind: Kind::Olson { data, fin },
        })
    }

    /// A zone of one offset and no daylight saving time, in milliseconds east of UTC.
    pub(super) fn fixed(raw_ms: i32) -> Self {
        Zone {
            kind: Kind::Simple(Simple::fixed(raw_ms)),
        }
    }

    /// The offset of local time from UTC at the instant `t`, in milliseconds: ICU's
    /// `getOffset(t, false, raw, dst)` as `raw + dst`.
    pub fn offset(&self, t: f64) -> f64 {
        let (raw, dst) = self.offsets(t);
        f64::from(raw + dst)
    }

    /// The offset for the local time `local`: ICU's
    /// `getOffsetFromLocal(local, UCAL_TZ_LOCAL_FORMER, UCAL_TZ_LOCAL_FORMER, raw, dst)`.
    pub fn offset_from_local(&self, local: f64) -> f64 {
        let (raw, dst) = match &self.kind {
            Kind::Olson {
                fin: Some((zone, start)),
                ..
            } if local >= *start => zone.offsets_from_local(local),
            Kind::Olson { data, .. } => historical(data, local, true),
            Kind::Simple(zone) => zone.offsets_from_local(local),
        };
        f64::from(raw + dst)
    }

    fn offsets(&self, t: f64) -> (i32, i32) {
        match &self.kind {
            Kind::Olson {
                fin: Some((zone, start)),
                ..
            } if t >= *start => zone.offsets(t),
            Kind::Olson { data, .. } => historical(data, t, false),
            Kind::Simple(zone) => zone.offsets(t),
        }
    }
}

const MS_PER_DAY: f64 = 86_400_000.0;

/// `OlsonTimeZone::getHistoricalOffset` with the options V8 gives: for a local time, the
/// transition counts from the local time it starts at, after the jump for a positive one (a gap
/// reads with the offset before it) and before the jump for a negative one (a repeated time reads
/// as the earlier instant).
fn historical(zone: &ZoneData, date: f64, local: bool) -> (i32, i32) {
    let at = |idx: isize| -> (i32, i32) {
        let ty = if idx >= 0 {
            usize::from(zone.types[idx as usize])
        } else {
            0
        };
        (zone.offsets[2 * ty], zone.offsets[2 * ty + 1])
    };
    let scaled = |(raw, dst): (i32, i32)| (raw * 1000, dst * 1000);
    if zone.trans.is_empty() {
        return scaled(at(-1));
    }
    let sec = (date / 1000.0).floor();
    // ICU walks the transitions from the last one down and stops at the first that `sec` is at
    // or after; one later than `sec` (a day later, for a local time, which is more than any
    // offset) is passed over without being looked at, so the walk starts below them.
    let limit = if local { sec + 86_400.0 } else { sec };
    let mut idx = zone.trans.partition_point(|&t| t as f64 <= limit) as isize - 1;
    while idx >= 0 {
        let mut transition = zone.trans[idx as usize];
        if local {
            let (raw_before, dst_before) = at(idx - 1);
            let (raw_after, dst_after) = at(idx);
            let (before, after) = (raw_before + dst_before, raw_after + dst_after);
            transition += i64::from(if after - before >= 0 { after } else { before });
        }
        if sec >= transition as f64 {
            break;
        }
        idx -= 1;
    }
    scaled(at(idx))
}

/// ICU's `SimpleTimeZone`: a raw offset, and maybe a rule for daylight saving time.
#[derive(Clone, Copy)]
struct Simple {
    raw: i32,
    rules: Option<(Rule, Rule)>,
    savings: i32,
}

/// How a rule names its day, as ICU's `SimpleTimeZone` modes do.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// A day of the month (`DOM_MODE`).
    Dom,
    /// The n-th weekday of the month, or from its end (`DOW_IN_MONTH_MODE`).
    DowInMonth,
    /// The first weekday on or after a day (`DOW_GE_DOM_MODE`).
    DowGeDom,
    /// The last weekday on or before a day (`DOW_LE_DOM_MODE`).
    DowLeDom,
}

const WALL_TIME: i32 = 0;
const UTC_TIME: i32 = 2;

#[derive(Clone, Copy)]
struct Rule {
    month: i32,
    day: i32,
    day_of_week: i32,
    time: i32,
    time_mode: i32,
    mode: Mode,
}

impl Rule {
    /// `decodeStartRule` / `decodeEndRule`: the sign of the day and day of week names the mode.
    fn decode(month: i32, day: i32, day_of_week: i32, time: i32, time_mode: i32) -> Rule {
        let (day, day_of_week, mode) = if day_of_week == 0 {
            (day, day_of_week, Mode::Dom)
        } else if day_of_week > 0 {
            (day, day_of_week, Mode::DowInMonth)
        } else if day > 0 {
            (day, -day_of_week, Mode::DowGeDom)
        } else {
            (-day, -day_of_week, Mode::DowLeDom)
        };
        Rule {
            month,
            day,
            day_of_week,
            time,
            time_mode,
            mode,
        }
    }
}

impl Simple {
    /// `SimpleTimeZone(rawOffset, id)`: no daylight saving time, an hour of saving all the same.
    fn fixed(raw: i32) -> Simple {
        Simple {
            raw,
            rules: None,
            savings: 3_600_000,
        }
    }

    /// `TimeZone::getOffset(date, false, raw, dst)`, which `SimpleTimeZone` keeps: the fields of
    /// the local standard time, compared with the rules.
    fn offsets(&self, date: f64) -> (i32, i32) {
        match fields(date + f64::from(self.raw)) {
            Some(f) => (self.raw, self.offset_at(f) - self.raw),
            None => (0, 0),
        }
    }

    /// `SimpleTimeZone::getOffsetFromLocal` with `FORMER` for both options: whether or not the
    /// local time reads as saving time, ICU looks again one saving earlier and keeps that answer.
    fn offsets_from_local(&self, date: f64) -> (i32, i32) {
        if fields(date).is_none() {
            return (0, 0);
        }
        match fields(date - f64::from(self.savings)) {
            Some(f) => (self.raw, self.offset_at(f) - self.raw),
            None => (0, 0),
        }
    }

    /// The nine-argument `getOffset` (era AD; `startYear` 0, so no saving before year 0).
    fn offset_at(&self, f: Fields) -> i32 {
        let Some((start, end)) = &self.rules else {
            return self.raw;
        };
        if f.year < 0 {
            return self.raw;
        }
        let southern = start.month > end.month;
        let start_delta = if start.time_mode == UTC_TIME {
            -self.raw
        } else {
            0
        };
        let start_compare = compare_to_rule(f, start_delta, start);
        let mut end_compare = 0;
        if southern != (start_compare >= 0) {
            let end_delta = match end.time_mode {
                WALL_TIME => self.savings,
                UTC_TIME => -self.raw,
                _ => 0,
            };
            end_compare = compare_to_rule(f, end_delta, end);
        }
        if (!southern && start_compare >= 0 && end_compare < 0)
            || (southern && (start_compare >= 0 || end_compare < 0))
        {
            self.raw + self.savings
        } else {
            self.raw
        }
    }
}

/// `SimpleTimeZone::compareToRule`: 1, 0 or -1 as the date is after, at or before the rule.
fn compare_to_rule(f: Fields, millis_delta: i32, rule: &Rule) -> i32 {
    let month_len = month_length(f.year, f.month);
    let prev_month_len = if f.month > 0 {
        month_length(f.year, f.month - 1)
    } else {
        31
    };
    let (mut month, mut day_of_month, mut day_of_week) = (f.month, f.day, f.day_of_week);
    let mut millis = f.millis + millis_delta;
    while millis >= 86_400_000 {
        millis -= 86_400_000;
        day_of_month += 1;
        day_of_week = 1 + (day_of_week % 7);
        if day_of_month > month_len {
            day_of_month = 1;
            month += 1;
        }
    }
    while millis < 0 {
        millis += 86_400_000;
        day_of_month -= 1;
        day_of_week = 1 + ((day_of_week + 5) % 7);
        if day_of_month < 1 {
            day_of_month = prev_month_len;
            month -= 1;
        }
    }
    if month != rule.month {
        return if month < rule.month { -1 } else { 1 };
    }
    let rule_day = rule.day.min(month_len);
    let rule_day_of_week = rule.day_of_week;
    let rule_day_of_month = match rule.mode {
        Mode::Dom => rule_day,
        Mode::DowInMonth if rule_day > 0 => {
            1 + (rule_day - 1) * 7 + (7 + rule_day_of_week - (day_of_week - day_of_month + 1)) % 7
        }
        Mode::DowInMonth => {
            month_len + (rule_day + 1) * 7
                - (7 + (day_of_week + month_len - day_of_month) - rule_day_of_week) % 7
        }
        Mode::DowGeDom => {
            rule_day + (49 + rule_day_of_week - rule_day - day_of_week + day_of_month) % 7
        }
        Mode::DowLeDom => {
            rule_day - (49 - rule_day_of_week + rule_day + day_of_week - day_of_month) % 7
        }
    };
    if day_of_month != rule_day_of_month {
        return if day_of_month < rule_day_of_month {
            -1
        } else {
            1
        };
    }
    match millis.cmp(&rule.time) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// What ICU's `Grego::timeToFields` gives: month 0-11, day of week 1 (Sunday) to 7.
#[derive(Clone, Copy)]
struct Fields {
    year: i32,
    month: i32,
    day: i32,
    day_of_week: i32,
    millis: i32,
}

const DAYS_BEFORE: [i32; 24] = [
    0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 0, 31, 60, 91, 121, 152, 182, 213, 244,
    274, 305, 335,
];
const MONTH_LENGTH: [i32; 24] = [
    31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31, 31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31,
];

fn is_leap(year: i32) -> bool {
    (year & 3) == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn month_length(year: i32, month: i32) -> i32 {
    MONTH_LENGTH[(month + if is_leap(year) { 12 } else { 0 }) as usize]
}

/// `Grego::timeToFields`, `None` where ICU fails (a day outside 32 bits).
fn fields(time: f64) -> Option<Fields> {
    let day = (time / MS_PER_DAY).floor();
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&day) {
        return None;
    }
    let millis = (time.floor() - day * MS_PER_DAY) as i32;
    // `Grego::dayToYear`, on days since 1 CE.
    let day = i64::from(day as i32) + 719_162;
    if i32::try_from(day).is_err() {
        return None;
    }
    let n400 = day.div_euclid(146_097);
    let rest = day.rem_euclid(146_097);
    let n100 = rest.div_euclid(36_524);
    let rest = rest.rem_euclid(36_524);
    let n4 = rest.div_euclid(1461);
    let rest = rest.rem_euclid(1461);
    let n1 = rest.div_euclid(365);
    let rest = rest.rem_euclid(365);
    let mut year = 400 * n400 + 100 * n100 + 4 * n4 + n1;
    let doy = if n100 == 4 || n1 == 4 {
        365
    } else {
        year += 1;
        rest
    } + 1;
    let year = year as i32;
    let doy = doy as i32;
    // `Grego::dayToFields`: day zero of 1 CE is a Monday.
    let mut day_of_week = ((day + 1) % 7) as i32;
    day_of_week += if day_of_week < 0 { 8 } else { 1 };
    let leap = is_leap(year);
    let march1 = if leap { 60 } else { 59 };
    let correction = if doy > march1 {
        if leap { 1 } else { 2 }
    } else {
        0
    };
    let month = (12 * (doy - 1 + correction) + 6) / 367;
    let day = doy - DAYS_BEFORE[(month + if leap { 12 } else { 0 }) as usize];
    Some(Fields {
        year,
        month,
        day,
        day_of_week,
        millis,
    })
}

/// Days from 1970-01-01 to the given day (month 0-11), proleptic Gregorian.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // Years start in March here, so that February's leap day ends one.
    let (y, from_march) = if month < 2 {
        (year - 1, month + 10)
    } else {
        (year, month - 2)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * from_march + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
