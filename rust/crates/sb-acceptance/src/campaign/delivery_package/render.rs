//! The package as a person reads it, rendered from the same document the portal gets.

use sb_js::json::Value;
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
    Err(JsError {
        kind: ErrorKind::TypeError,
        message: format!("Cannot read properties of {none} (reading '{key}')"),
    })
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

fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).unwrap_or_default()
}

/// A list the original asks for its `length`, which throws where there is none.
fn listed<'a>(of: &'a Value, key: &str) -> Result<&'a [Value], JsError> {
    let list = of.get(key);
    if matches!(list, None | Some(Value::Undefined | Value::Null)) {
        read(list, "length")?;
    }
    Ok(items(list))
}

fn mark(state: Option<&Value>) -> &'static str {
    match state
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .as_deref()
    {
        Some("present") => "✅",
        Some("failed") => "❌",
        Some("missing") => "⚠️",
        Some("not-measured") => "❔",
        _ => "undefined",
    }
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
    for p in items(document.get("pieces")) {
        let p = Some(p);
        let state = read(p, "state")?;
        lines.push(cat!(
            mark(state),
            " **",
            show(read(p, "title")?)?,
            "** — ",
            show(read(p, "summary")?)?,
            "  _(",
            show(read(p, "source")?)?,
            ")_"
        ));
        for loc in items(read(p, "locators")?) {
            let loc = Some(loc);
            lines.push(cat!(
                "    - ",
                show(read(loc, "label")?)?,
                ": `",
                show(read(loc, "value")?)?,
                "`"
            ));
        }
        for gap in items(read(p, "missing")?) {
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
    let false_greens = listed(&document, "falseGreens")?;
    if !false_greens.is_empty() {
        lines.push(JsString::new());
        lines.push("**Greens with no proof under them** (claim → root cause):".into());
        for fg in false_greens {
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
    let receipts = listed(&document, "receipts")?;
    let note = document.get("receiptsNote");
    if !receipts.is_empty() {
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
