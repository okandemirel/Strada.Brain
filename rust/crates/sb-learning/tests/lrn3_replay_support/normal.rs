//! Both sides are read the same way: members sorted, times as offsets from the start of the
//! case, drawn ids by the order in which they are first seen.

use std::collections::HashMap;

use sb_js::json::{Object, Value};
use sb_js::{Captures, Regex};

struct Normal {
    t0: f64,
    ids: HashMap<String, usize>,
    id: Regex,
    time: Regex,
    date: Regex,
}

const WINDOW: f64 = 1e11;

impl Normal {
    fn text(&mut self, text: &str) -> String {
        let whole = |found: &Captures| found.groups[0].clone().unwrap_or_default();
        let dated = self
            .date
            .replace_with(text, |_| "<date>".to_owned())
            .unwrap();
        let t0 = self.t0;
        let timed = self
            .time
            .replace_with(&dated, |found| match whole(found).parse::<f64>() {
                Ok(n) if (n - t0).abs() < WINDOW => format!("t{}", n - t0),
                _ => whole(found),
            })
            .unwrap();
        let ids = &mut self.ids;
        self.id
            .replace_with(&timed, |found| {
                let next = ids.len();
                format!("#{}", ids.entry(whole(found)).or_insert(next))
            })
            .unwrap()
    }

    fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::Number(n) if (n - self.t0).abs() < WINDOW => {
                Value::String(format!("t{}", n - self.t0).into())
            }
            Value::String(s) => Value::String(self.text(&s.to_string_lossy()).into()),
            Value::Array(items) => Value::Array(items.iter().map(|v| self.value(v)).collect()),
            Value::Object(object) => {
                let mut members: Vec<_> = object
                    .iter()
                    // The port neither reads nor moves the factor columns (RECORD-W5-LRN1, W5-25).
                    .filter(|(k, v)| {
                        !matches!(v, Value::Undefined) && !k.to_string_lossy().starts_with("factor")
                    })
                    .collect();
                members.sort_by(|a, b| a.0.cmp(b.0));
                Value::Object(
                    members
                        .into_iter()
                        .map(|(k, v)| {
                            // A week begins where the calendar says, not where a case does.
                            let value = match k.to_string_lossy() == "week_start" {
                                true => Value::from("<week>"),
                                false => self.value(v),
                            };
                            (k.clone(), value)
                        })
                        .collect::<Object>(),
                )
            }
            other => other.clone(),
        }
    }
}

pub fn normal(t0: f64, steps: &[Value]) -> Vec<Value> {
    let mut normal = Normal {
        t0,
        ids: HashMap::new(),
        id: Regex::new(
            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|(?<![0-9a-f.])(?=\d*[a-f])[0-9a-f]{16,}|(?<=_t-?\d{1,12}_)[0-9a-f]{8}",
            "g",
        )
        .unwrap(),
        time: Regex::new(r"(?<![\d.])\d{13}(?![\d])", "g").unwrap(),
        date: Regex::new(r"\d{4}-\d\d-\d\d(T\d\d:\d\d:\d\d\.\d{3}Z)?", "g").unwrap(),
    };
    steps.iter().map(|step| normal.value(step)).collect()
}

pub fn short(value: &Value) -> String {
    let text = sb_js::json::stringify(value);
    text.unwrap_or_default().chars().take(300).collect()
}

/// The first place two values part.
pub fn difference(want: &Value, got: &Value, at: &str) -> Option<String> {
    match (want, got) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a.iter() {
                let path = format!("{at}.{}", key.to_string_lossy());
                match b.get(key.clone()) {
                    Some(other) => {
                        if let Some(found) = difference(value, other, &path) {
                            return Some(found);
                        }
                    }
                    None => return Some(format!("{path} missing, wanted {}", short(value))),
                }
            }
            b.iter()
                .find(|(k, _)| a.get((*k).clone()).is_none())
                .map(|(k, v)| format!("{at}.{} extra: {}", k.to_string_lossy(), short(v)))
        }
        (Value::Array(a), Value::Array(b)) => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                if let Some(found) = difference(x, y, &format!("{at}[{i}]")) {
                    return Some(found);
                }
            }
            (a.len() != b.len()).then(|| {
                let extra = a.get(b.len()).or_else(|| b.get(a.len()));
                format!(
                    "{at} has {} items, wanted {}: {}",
                    b.len(),
                    a.len(),
                    extra.map(short).unwrap_or_default()
                )
            })
        }
        _ => (want != got).then(|| format!("{at}: wanted {}, got {}", short(want), short(got))),
    }
}
