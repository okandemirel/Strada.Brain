//! Time values and the time zone arithmetic of `Date`.
//!
//! Vendored from `crates/js-compat/src/date.rs` of rust-anything (MIT, `../jsre/LICENSE-MIT`):
//! only the arithmetic the app uses is kept.

use super::tz::Zone;

pub const MS_PER_DAY: f64 = 86_400_000.0;
const MAX_TIME: f64 = 8.64e15;
/// V8's `kMaxTimeBeforeUTCInMs`: a local time further out is NaN before it is made UTC.
const MAX_TIME_BEFORE_UTC: f64 = MAX_TIME + 30.0 * MS_PER_DAY;

/// `ToIntegerOrInfinity` for a finite or infinite number (NaN gives 0).
fn to_int(x: f64) -> f64 {
    if x.is_nan() { 0.0 } else { x.trunc() + 0.0 }
}

/// Days from 1970-01-01 to the first day of `month` (1-12) of `year`, proleptic Gregorian.
pub(super) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// (year, month 1-12, day 1-31) of a day number.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `MakeDay`, with V8's limits on the year and month.
pub fn make_day(year: f64, month: f64, date: f64) -> f64 {
    if !year.is_finite() || !month.is_finite() || !date.is_finite() {
        return f64::NAN;
    }
    let (y, m, dt) = (to_int(year), to_int(month), to_int(date));
    if !(-1_000_000.0..=1_000_000.0).contains(&y) || !(-10_000_000.0..=10_000_000.0).contains(&m) {
        return f64::NAN;
    }
    let (y, m) = (y as i64, m as i64);
    let ym = y + m.div_euclid(12);
    let mn = m.rem_euclid(12);
    (days_from_civil(ym, mn + 1, 1) - 1) as f64 + dt
}

/// `MakeTime`.
pub fn make_time(hour: f64, min: f64, sec: f64, ms: f64) -> f64 {
    if !hour.is_finite() || !min.is_finite() || !sec.is_finite() || !ms.is_finite() {
        return f64::NAN;
    }
    to_int(hour) * 3_600_000.0 + to_int(min) * 60_000.0 + to_int(sec) * 1000.0 + to_int(ms)
}

/// `MakeDate`.
pub fn make_date(day: f64, time: f64) -> f64 {
    if !day.is_finite() || !time.is_finite() {
        return f64::NAN;
    }
    let tv = day * MS_PER_DAY + time;
    if tv.is_finite() { tv } else { f64::NAN }
}

/// `TimeClip`.
pub fn time_clip(t: f64) -> f64 {
    if !t.is_finite() || t.abs() > MAX_TIME {
        return f64::NAN;
    }
    to_int(t)
}

/// V8's `DateCache::ToLocal`: the local time of a time value.
pub fn to_local(zone: &Zone, t: f64) -> f64 {
    t + zone.offset(t)
}

/// The end of V8's `Date` constructor and of `SetLocalDateValue`: a local time value, range
/// checked, made UTC (`DateCache::ToUTC`) and clipped.
pub fn from_local(zone: &Zone, local: f64) -> f64 {
    if (-MAX_TIME_BEFORE_UTC..=MAX_TIME_BEFORE_UTC).contains(&local) {
        time_clip(local - zone.offset_from_local(local))
    } else {
        f64::NAN
    }
}

/// `new Date(value)` for a number.
pub fn from_number(value: f64) -> f64 {
    time_clip(value)
}

fn day_of(t: f64) -> f64 {
    (t / MS_PER_DAY).floor()
}

/// `TimeWithinDay(t)`: `+0`, never `-0`, at a midnight before 1970 (`rem_euclid` keeps the sign
/// of a zero remainder).
fn time_within_day(t: f64) -> f64 {
    t.rem_euclid(MS_PER_DAY) + 0.0
}

/// The fields of a time value: of its local time from `local`, of UTC from `fields`.
pub struct Fields {
    pub year: f64,
    /// 0-11.
    pub month: f64,
    pub date: f64,
    pub hours: f64,
    pub minutes: f64,
    pub seconds: f64,
    pub milliseconds: f64,
}

fn fields(t: f64) -> Fields {
    if t.is_nan() {
        return Fields {
            year: f64::NAN,
            month: f64::NAN,
            date: f64::NAN,
            hours: f64::NAN,
            minutes: f64::NAN,
            seconds: f64::NAN,
            milliseconds: f64::NAN,
        };
    }
    let (y, m, d) = civil_from_days(day_of(t) as i64);
    let within = time_within_day(t);
    Fields {
        year: y as f64,
        month: (m - 1) as f64,
        date: d as f64,
        hours: (within / 3_600_000.0).floor(),
        minutes: (within / 60_000.0).floor().rem_euclid(60.0),
        seconds: (within / 1000.0).floor().rem_euclid(60.0),
        milliseconds: within.rem_euclid(1000.0),
    }
}

/// `getUTCFullYear()`, `getUTCMonth()` and the rest, NaN for an invalid date.
pub fn utc(t: f64) -> Fields {
    fields(time_clip(t))
}

/// `getFullYear()`, `getMonth()`, `getDate()`, `getHours()` and the rest in `zone`, NaN for an
/// invalid date.
pub fn local_in(zone: &Zone, t: f64) -> Fields {
    let t = time_clip(t);
    if t.is_nan() {
        return fields(t);
    }
    fields(to_local(zone, t))
}

/// `date.toISOString()`, or `None` for an invalid date.
pub fn to_iso_string(t: f64) -> Option<String> {
    // What `new Date(t)` holds.
    let t = time_clip(t);
    if t.is_nan() {
        return None;
    }
    let f = fields(t);
    let y = f.year as i64;
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    Some(format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        f.month + 1.0,
        f.date,
        f.hours,
        f.minutes,
        f.seconds,
        f.milliseconds
    ))
}
