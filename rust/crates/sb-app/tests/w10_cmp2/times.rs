//! The times themselves. The normalisation writes every time as one mark; here each time on the
//! moved clock is kept as seconds after the start of the script, and the two sides' are
//! compared to what really passes between two runs.

use std::collections::BTreeMap;

use super::stage::{Steps, T0};

/// The section of a step that holds its times.
pub const SECTION: &str = "times";

/// How far the same time may be apart on two sides, in seconds: a side's clock runs on while it
/// starts and works.
const APART: i64 = 120;

/// The seconds after `T0` of every time in `text` that is on the moved clock. Files keep the
/// times of the system's clock, which are years earlier.
fn instants(text: &str) -> Vec<i64> {
    const TIME: &str =
        r"(?<![0-9A-Fa-f.])(1[89]\d{11})(?![0-9A-Fa-f])|(\d{4}-\d\d-\d\d)[T ](\d\d:\d\d:\d\d)";
    const DAY: i64 = 86_400;
    let mut out = Vec::new();
    let mut found = sb_js::Regex::new(TIME, "g").expect("a pattern");
    found
        .replace_with(text, |at| {
            let group = |i: usize| at.groups.get(i).cloned().flatten();
            let ms = match (group(1), group(2), group(3)) {
                (Some(ms), ..) => ms.parse::<f64>().ok(),
                (_, Some(day), Some(time)) => Some(sb_js::date::parse(&format!("{day}T{time}Z"))),
                _ => None,
            };
            if let Some(ms) = ms.filter(|ms| ms.is_finite()) {
                let after = (ms as i64).div_euclid(1000) - (T0 / 1000) as i64;
                if (-40 * DAY..400 * DAY).contains(&after) {
                    out.push(after);
                }
            }
            group(0).unwrap_or_default()
        })
        .expect("times");
    out
}

/// `key | seconds` for every key, its times in their order.
fn lines(by_key: BTreeMap<String, Vec<i64>>) -> Vec<String> {
    by_key
        .into_iter()
        .filter(|(_, times)| !times.is_empty())
        .map(|(key, mut times)| {
            times.sort_unstable();
            let times: Vec<String> = times.iter().map(i64::to_string).collect();
            format!("{key} | {}", times.join(" "))
        })
        .collect()
}

/// When the log of a step begins and ends, and the times its lines tell of.
pub fn of_log(said: &str) -> Vec<String> {
    let mut own = Vec::new();
    let mut told = Vec::new();
    for line in said.lines() {
        let mut times = instants(line).into_iter();
        own.extend(times.next());
        told.extend(times);
    }
    let ends = own
        .iter()
        .min()
        .into_iter()
        .chain(own.iter().max())
        .copied();
    lines(BTreeMap::from([
        ("log from and to".to_owned(), ends.collect()),
        ("log tells".to_owned(), told),
    ]))
}

pub fn of_texts<'a>(
    what: &str,
    texts: impl Iterator<Item = std::borrow::Cow<'a, str>>,
) -> Vec<String> {
    let times = texts.flat_map(|text| instants(&text)).collect();
    lines(BTreeMap::from([(what.to_owned(), times)]))
}

/// By database, table and column of the new rows.
pub fn of_rows(rows: &[String]) -> Vec<String> {
    let mut by_key: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for row in rows {
        let mut values = row.split(" | ");
        let table = values.next().unwrap_or_default();
        for (column, value) in values.enumerate() {
            by_key
                .entry(format!("{table} {column}"))
                .or_default()
                .extend(instants(value));
        }
    }
    lines(by_key)
}

/// Takes the times out of `sections`.
pub fn take(sections: &mut Steps) -> Steps {
    let ends = format!(": {SECTION}");
    let (times, rest) = std::mem::take(sections)
        .into_iter()
        .partition(|(name, _)| name.ends_with(&ends));
    *sections = rest;
    times
}

/// The times that are not the same on both sides.
pub fn report(original: &Steps, port: &Steps) -> Vec<String> {
    let all = |side: &Steps| -> BTreeMap<(String, String), Vec<i64>> {
        side.iter()
            .flat_map(|(name, lines)| lines.iter().map(move |line| (name, line)))
            .filter_map(|(name, line)| {
                let (key, times) = line.rsplit_once(" | ")?;
                let times = times.split(' ').filter_map(|t| t.parse().ok()).collect();
                Some(((name.clone(), key.to_owned()), times))
            })
            .collect()
    };
    let (original, port) = (all(original), all(port));
    let mut keys: Vec<_> = original.keys().chain(port.keys()).collect();
    keys.sort();
    keys.dedup();
    let none = Vec::new();
    keys.into_iter()
        .filter_map(|key| {
            let (a, b) = (
                original.get(key).unwrap_or(&none),
                port.get(key).unwrap_or(&none),
            );
            let same = a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() <= APART);
            (!same).then(|| format!("[{}] {}: original {a:?}, port {b:?}", key.0, key.1))
        })
        .collect()
}
