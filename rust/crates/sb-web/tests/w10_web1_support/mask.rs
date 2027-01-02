// `mask` of record.ts, without its patterns' engine: the same replacements by hand.

use std::collections::HashMap;

use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;

#[derive(Default)]
struct Table {
    seen: HashMap<String, String>,
}

impl Table {
    fn name(&mut self, kind: &str, value: &str) -> String {
        let next = self.seen.len() + 1;
        self.seen
            .entry(value.to_owned())
            .or_insert_with(|| format!("<{kind}{next}>"))
            .clone()
    }
}

struct Mask {
    root: String,
    port: String,
    dashboard_port: String,
    uuid: Table,
    secret: Table,
    file: Table,
}

impl Mask {
    fn text(&mut self, value: &str) -> String {
        let value = value.replace(&self.root, "<ROOT>");
        let uuid = &mut self.uuid;
        let value = replace(
            &value,
            "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            |m| uuid.name("uuid", m),
        );
        let secret = &mut self.secret;
        let value = replace(
            &value,
            "(?<![A-Za-z0-9_-])[A-Za-z0-9_-]{43}(?=x?(?![A-Za-z0-9_-]))",
            |m| secret.name("secret", m),
        );
        let file = &mut self.file;
        let value = replace(
            &value,
            "(?<=\\/attachments\\/|attachment \\\\?\")[A-Za-z0-9_-]{24}",
            |m| file.name("file", m),
        );
        let value = replace(
            &value,
            &format!("(?<=:|port=|Port\":){}(?![0-9])", self.port),
            |_| "<PORT>".to_owned(),
        );
        let value = replace(
            &value,
            &format!("(?<=:|Port\":){}(?![0-9])", self.dashboard_port),
            |_| "<DASHBOARD>".to_owned(),
        );
        let value = replace(&value, "Date: [^\\r\\n]*GMT", |_| "Date: <DATE>".to_owned());
        let value = replace(
            &value,
            "\\d{4}-\\d\\d-\\d\\dT\\d\\d:\\d\\d:\\d\\d\\.\\d{3}Z",
            |_| "<ISO>".to_owned(),
        );
        let value = replace(&value, "(?<=timestamp\":)\\d{13}", |_| "<NOW>".to_owned());
        // The size line of a health chunk follows the length of its uptime.
        let value = replace(
            &value,
            "[0-9a-f]+\\r\\n(?=\\{\"status\":\"[a-z]+\",\"timestamp\")",
            |_| String::new(),
        );
        replace(&value, "(?<=uptime\":)[0-9.]+", |_| "<UPTIME>".to_owned())
    }

    fn walk(&mut self, value: &Value, key: Option<&str>) -> Value {
        match value {
            // A lone surrogate stands in the private use area while the text is masked.
            Value::String(s) => {
                let held: String = char::decode_utf16(s.units().iter().copied())
                    .map(|c| {
                        c.unwrap_or_else(|lone| {
                            let at = 0xE000 + u32::from(lone.unpaired_surrogate() - 0xD800);
                            char::from_u32(at).unwrap()
                        })
                    })
                    .collect();
                let masked = self.text(&held);
                let units = masked.encode_utf16().map(|unit| match unit {
                    0xE000..=0xE7FF => unit - 0xE000 + 0xD800,
                    other => other,
                });
                Value::from(sb_js::JsString::from_units(units.collect()))
            }
            Value::Number(n)
                if key == Some("dashboardPort")
                    && sb_js::number::number_to_string(*n) == self.dashboard_port =>
            {
                Value::from("<DASHBOARD>")
            }
            Value::Number(_) if key == Some("timestamp") => Value::from("<NOW>"),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.walk(v, None)).collect())
            }
            Value::Object(map) => {
                let mut out = Object::new();
                for (key, item) in map.iter() {
                    let name = key.to_string_lossy().to_string();
                    out.insert(key.clone(), self.walk(item, Some(&name)));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

fn replace(value: &str, pattern: &str, mut with: impl FnMut(&str) -> String) -> String {
    let units: Vec<u16> = value.encode_utf16().collect();
    let mut found = RegExp::from_str(pattern, "g").unwrap();
    let mut out = String::new();
    let mut at = 0;
    while let Some(m) = found.exec(&units) {
        out.push_str(&String::from_utf16_lossy(&units[at..m.index]));
        out.push_str(&with(&String::from_utf16_lossy(&units[m.index..m.end])));
        at = m.end;
    }
    out.push_str(&String::from_utf16_lossy(&units[at..]));
    out
}

pub fn mask(transcript: &Value, root: &str, port: &str, dashboard_port: &str) -> Value {
    let mut mask = Mask {
        root: root.to_owned(),
        port: port.to_owned(),
        dashboard_port: dashboard_port.to_owned(),
        uuid: Table::default(),
        secret: Table::default(),
        file: Table::default(),
    };
    // As `JSON.parse(JSON.stringify(…))` reads it.
    let plain = json::parse(&json::stringify(transcript).unwrap()).unwrap();
    mask.walk(&plain, None)
}

/// The recording without what the port's seams do not carry: the options `spawn` takes for
/// its own kill timer, which the port runs itself.
pub fn comparable(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(comparable).collect()),
        Value::Object(map) => {
            let spawn = value.get("spawn").is_some();
            let mut out = Object::new();
            for (key, item) in map.iter() {
                let name = key.to_string_lossy();
                if spawn && (name == "timeout" || name == "killSignal") {
                    continue;
                }
                out.insert(key.clone(), comparable(item));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// The steps where two transcripts differ. The order of an object's members counts.
pub fn difference(expected: &Value, actual: &Value) -> Option<String> {
    let (expected_steps, actual_steps) = (expected.as_array()?, actual.as_array()?);
    let mut found = Vec::new();
    for (index, step) in expected_steps.iter().enumerate() {
        let want = json::stringify(step).unwrap();
        let got = actual_steps
            .get(index)
            .map_or_else(String::new, |s| json::stringify(s).unwrap());
        if want != got {
            let at = want
                .chars()
                .zip(got.chars())
                .take_while(|(a, b)| a == b)
                .count();
            let around = |s: &str| {
                s.chars()
                    .skip(at.saturating_sub(120))
                    .take(360)
                    .collect::<String>()
            };
            found.push(format!(
                "step {index}\n  original: {}\n  port:     {}",
                around(&want),
                around(&got)
            ));
        }
    }
    if expected_steps.len() != actual_steps.len() {
        found.push("another number of steps".to_owned());
    }
    (!found.is_empty()).then(|| found.join("\n"))
}
