//! `Date` as the app uses it: a time value in milliseconds since the epoch (`f64`, NaN when
//! invalid), ISO text, `Date.parse`, `Date.UTC`, the fields in UTC or in a zone, and the one
//! locale format it prints.

mod core;
mod parse;
mod system;
mod tz;
#[rustfmt::skip]
mod tzdata;
#[rustfmt::skip]
mod zone_ids;

pub use self::core::{
    Fields, from_local, from_number as time_value, local_in as local_fields, make_date, make_day,
    make_time, time_clip, to_iso_string, to_local, utc as utc_fields,
};
pub use parse::{parse, parse_in};
pub use system::{SystemZone, detect_zone, host_zone, set_process_tz, system_zone};
pub use tz::Zone;

/// `Date.UTC(year, month, date, hours, minutes, seconds, ms)`; `month` is 0-11, years 0 to 99
/// mean 1900 to 1999.
pub fn utc_ms(
    year: f64,
    month: f64,
    date: f64,
    hours: f64,
    minutes: f64,
    seconds: f64,
    ms: f64,
) -> f64 {
    let whole = year.trunc();
    let year = if (0.0..=99.0).contains(&whole) {
        1900.0 + whole
    } else {
        year
    };
    time_clip(make_date(
        make_day(year, month, date),
        make_time(hours, minutes, seconds, ms),
    ))
}

/// The zone of a `timeZone` option: a zone name in any case, or an offset such as `+03:00`.
/// `None` where `new Intl.DateTimeFormat("en-US", { timeZone })` throws.
pub fn time_zone(name: &str) -> Option<Zone> {
    if let Some(minutes) = offset_minutes(name) {
        return Some(Zone::fixed(minutes * 60_000));
    }
    let (known, _) = tzdata::NAMES
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))?;
    if matches!(*known, "Etc/Unknown" | "Factory") {
        return None;
    }
    Zone::named(known.as_bytes())
}

/// `±HH`, `±HHMM` or `±HH:MM`, the sign also U+2212.
fn offset_minutes(name: &str) -> Option<i32> {
    let (sign, rest) = match name.chars().next()? {
        '+' => (1, name.strip_prefix('+')?),
        '-' => (-1, name.strip_prefix('-')?),
        '\u{2212}' => (-1, name.strip_prefix('\u{2212}')?),
        _ => return None,
    };
    let two = |text: &str, max: i32| {
        (text.chars().count() == 2 && text.chars().all(|c| c.is_ascii_digit()))
            .then(|| text.parse::<i32>().ok())
            .flatten()
            .filter(|n| *n <= max)
    };
    let (hours, minutes) = match rest.split_once(':') {
        Some((h, m)) => (two(h, 23)?, two(m, 59)?),
        None if rest.chars().count() == 4 => (two(rest.get(..2)?, 23)?, two(rest.get(2..)?, 59)?),
        None => (two(rest, 23)?, 0),
    };
    Some(sign * (hours * 60 + minutes))
}

/// `new Date(t).toLocaleTimeString()` in `en-US`: `3:05:09 PM`. Node 26 puts a plain space before
/// the half of day (Node 22 puts U+202F).
pub fn to_locale_time_string(t: f64, zone: &Zone) -> String {
    if time_clip(t).is_nan() {
        return "Invalid Date".to_owned();
    }
    let f = local_fields(zone, t);
    let (hours, half) = (f.hours as u32, if f.hours < 12.0 { "AM" } else { "PM" });
    let hours = match hours % 12 {
        0 => 12,
        h => h,
    };
    format!(
        "{hours}:{:02}:{:02} {half}",
        f.minutes as u32, f.seconds as u32
    )
}
