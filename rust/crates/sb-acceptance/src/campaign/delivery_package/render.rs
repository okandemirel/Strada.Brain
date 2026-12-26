//! The package as a person reads it, rendered from the same document the portal gets.

use std::borrow::Cow;

use sb_js::json::Value;
use sb_js::number::{number_to_string, to_number};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString, template_string};

use super::model::DeliveryPackage;
use crate::campaign::scope::{cat, join};

/// `of.key`, which throws where there is no `of` (a stored document can lack a part).
fn read<'a>(of: Option<&'a Value>, key: &str) -> Result<Option<&'a Value>, JsError> {
    let none = match of {
        None | Some(Value::Undefined) => "undefined",
        Some(Value::Null) => "null",
        Some(value) => return Ok(value.get(key)),
    };
    Err(type_error(format!(
        "Cannot read properties of {none} (reading '{key}')"
    )))
}

/// What a template literal shows of a property.
fn show(value: Option<&Value>) -> Result<JsString, JsError> {
    match value {
        None => Ok("undefined".into()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(value) => Ok(template_string(value, &mut DepthGuard::new(3000))?.into()),
    }
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

fn type_error(message: String) -> JsError {
    JsError {
        kind: ErrorKind::TypeError,
        message,
    }
}

/// What `for (const x of value)` walks: a list's items or a text's characters.
fn iterated(value: &Value) -> Option<Cow<'_, [Value]>> {
    match value {
        Value::Array(items) => Some(Cow::Borrowed(items)),
        Value::String(text) => Some(
            char::decode_utf16(text.units().iter().copied())
                .map(|c| {
                    let units = match c {
                        Ok(c) => c.encode_utf16(&mut [0; 2]).to_vec(),
                        Err(lone) => vec![lone.unpaired_surrogate()],
                    };
                    Value::String(JsString::from_units(units))
                })
                .collect(),
        ),
        _ => None,
    }
}

/// `for (const x of value ?? [])`.
fn each(value: Option<&Value>) -> Result<Cow<'_, [Value]>, JsError> {
    let Some(value) = value.filter(|v| !matches!(v, Value::Undefined | Value::Null)) else {
        return Ok(Cow::Borrowed(&[]));
    };
    iterated(value).ok_or_else(|| {
        let what = match value {
            Value::Number(n) => format!("number {}", number_to_string(*n)),
            Value::Bool(b) => format!("boolean {b}"),
            _ => "object".to_owned(),
        };
        type_error(format!(
            "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
        ))
    })
}

/// `pkg[key].length > 0`, which throws where there is no `pkg[key]`.
fn has_length(list: Option<&Value>) -> Result<bool, JsError> {
    let length = match list {
        Some(Value::Array(items)) => return Ok(!items.is_empty()),
        Some(Value::String(text)) => return Ok(!text.is_empty()),
        other => read(other, "length")?,
    };
    Ok(match length {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n > 0.0,
        text => to_number(&show(text)?.to_string_lossy()) > 0.0,
    })
}

/// `mark[state]`, whose key is the text of whatever is there.
fn mark(state: Option<&Value>) -> Result<&'static str, JsError> {
    Ok(match show(state)?.to_string_lossy().as_str() {
        "present" => "✅",
        "failed" => "❌",
        "missing" => "⚠️",
        "not-measured" => "❔",
        _ => "undefined",
    })
}

pub fn render_delivery_package(pkg: &DeliveryPackage) -> Result<JsString, JsError> {
    let document = pkg.to_value();
    let field = |key: &str| show(document.get(key));
    let completeness = document.get("completeness");
    let counted = |key: &str| show(read(completeness, key)?);
    let mut lines: Vec<JsString> = vec![
        cat!(
            "**Delivery package** — ",
            field("title")?,
            " (campaign ",
            field("campaignId")?,
            ")"
        ),
        cat!(
            counted("present")?,
            " of ",
            counted("of")?,
            " pieces present; ",
            counted("failed")?,
            " failed, ",
            counted("missing")?,
            " missing, ",
            counted("notMeasured")?,
            " never measured."
        ),
        JsString::new(),
    ];
    for p in each(document.get("pieces"))?.iter() {
        let p = Some(p);
        let state = read(p, "state")?;
        lines.push(cat!(
            mark(state)?,
            " **",
            show(read(p, "title")?)?,
            "** — ",
            show(read(p, "summary")?)?,
            "  _(",
            show(read(p, "source")?)?,
            ")_"
        ));
        for loc in each(read(p, "locators")?)?.iter() {
            let loc = Some(loc);
            lines.push(cat!(
                "    - ",
                show(read(loc, "label")?)?,
                ": `",
                show(read(loc, "value")?)?,
                "`"
            ));
        }
        for gap in each(read(p, "missing")?)?.iter() {
            lines.push(cat!("    - NOT MEASURED: ", show(Some(gap))?));
        }
        let omitted = read(p, "itemsOmitted")?;
        if truthy(omitted) {
            lines.push(cat!(
                "    - +",
                show(omitted)?,
                " more item(s) not listed here"
            ));
        }
    }
    let false_greens = document.get("falseGreens");
    if has_length(false_greens)? {
        lines.push(JsString::new());
        lines.push("**Greens with no proof under them** (claim → root cause):".into());
        let false_greens = false_greens
            .and_then(iterated)
            .ok_or_else(|| type_error("pkg.falseGreens is not iterable".to_owned()))?;
        for fg in false_greens.iter() {
            let fg = Some(fg);
            lines.push(cat!(
                "- ",
                show(read(fg, "claim")?)?,
                " → ",
                show(read(fg, "rootCause")?)?,
                " _(",
                show(read(fg, "source")?)?,
                ")_"
            ));
        }
        let omitted = document.get("falseGreensOmitted");
        if truthy(omitted) {
            lines.push(cat!("- +", show(omitted)?, " more not listed here"));
        }
    }
    let receipts = document.get("receipts");
    let note = document.get("receiptsNote");
    if has_length(receipts)? {
        let receipts = receipts
            .and_then(Value::as_array)
            .ok_or_else(|| type_error("pkg.receipts.map is not a function".to_owned()))?;
        lines.push(JsString::new());
        lines.push("**Producer receipts:**".into());
        for r in receipts {
            lines.push(cat!("- ", show(Some(r))?));
        }
    } else if truthy(note) {
        lines.push(JsString::new());
        lines.push(cat!("⚠️ ", show(note)?));
    }
    Ok(join(&lines, "\n"))
}
