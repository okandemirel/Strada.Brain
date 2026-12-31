//! `campaign/project-identity.ts`: who the delivered game says it is, and whether that answers
//! the document.

use std::fs;

use sb_js::json::{Object, Value};
use sb_js::{JsError, path, trim};

/// Where Unity keeps the fields below, relative to the project.
pub const PROJECT_SETTINGS_PATH: &str = "ProjectSettings/ProjectSettings.asset";

/// How Unity writes "nobody set this".
const UNITY_DEFAULT_COMPANY: &str = "DefaultCompany";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenOrientation {
    Portrait,
    Landscape,
    Auto,
}

impl ScreenOrientation {
    pub fn as_str(self) -> &'static str {
        match self {
            ScreenOrientation::Portrait => "portrait",
            ScreenOrientation::Landscape => "landscape",
            ScreenOrientation::Auto => "auto",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectIdentity {
    /// False when ProjectSettings.asset could not be read; `why` says so.
    pub read: bool,
    pub why: Option<String>,
    /// Absent when the field is missing, empty or still Unity's default.
    pub company_name: Option<String>,
    pub product_name: Option<String>,
    /// Application identifier per platform key, as the file spells both.
    pub bundle_ids: Object,
    pub orientation: Option<ScreenOrientation>,
}

/// `defaultScreenOrientation`'s codes, as Unity's UIOrientation enum defines them.
fn orientation_of(code: f64) -> Option<ScreenOrientation> {
    if code == 0.0 || code == 1.0 {
        Some(ScreenOrientation::Portrait)
    } else if code == 2.0 || code == 3.0 {
        Some(ScreenOrientation::Landscape)
    } else if code == 4.0 {
        Some(ScreenOrientation::Auto)
    } else {
        None
    }
}

/// `readFileSync(path, "utf8")`, with Node's words for a failure.
pub fn read_settings_text(file: &str) -> Result<String, String> {
    match fs::read(file) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) => {
            if let Some(words) = crate::campaign::how_to_run::folder_read_refusal(file) {
                return Err(words);
            }
            let reason = sb_log::node_fs::reason(&e);
            Err(if e.kind() == std::io::ErrorKind::IsADirectory {
                format!("{reason}, read")
            } else {
                format!("{reason}, open '{file}'")
            })
        }
    }
}

/// `value.trim().replace(/^['"]|['"]$/gu, "")`.
fn unquoted(value: &str) -> Result<String, JsError> {
    let quotes = re!(r#"^['"]|['"]$"#, "gu");
    quotes.replace(trim(value), "")
}

/// The identity fields of ProjectSettings.asset, read by line: the file's tags are ones no
/// general YAML reader accepts. `read_text` is `readFileSync`; its error is the message.
pub fn read_project_identity(
    project_root: &str,
    read_text: &dyn Fn(&str) -> Result<String, String>,
) -> Result<ProjectIdentity, JsError> {
    let text = match read_text(&path::join(&[project_root, PROJECT_SETTINGS_PATH])) {
        Ok(text) => text,
        Err(message) => {
            return Ok(ProjectIdentity {
                read: false,
                why: Some(format!(
                    "{PROJECT_SETTINGS_PATH} could not be read ({message})"
                )),
                ..ProjectIdentity::default()
            });
        }
    };
    let scalar = |pattern: crate::re::Pattern| -> Result<Option<String>, JsError> {
        let Some(found) = pattern.group(&text)? else {
            return Ok(None);
        };
        let value = unquoted(&found)?;
        Ok(Some(value).filter(|v| !v.is_empty() && v != "{}"))
    };
    let company = scalar(re!(r"^\s*companyName:[ \t]*(.*)$", "mu"))?;
    let code = scalar(re!(r"^\s*defaultScreenOrientation:[ \t]*(.*)$", "mu"))?;
    // `applicationIdentifier:` opens a per-platform map; an empty one is `{}` on the same line.
    let mut bundle_ids = Object::new();
    let block = re!(
        r"^[ \t]*applicationIdentifier:[ \t]*\n((?:[ \t]+\S.*\n?)*)",
        "mu"
    )
    .group(&text)?
    .unwrap_or_default();
    let entry = re!(r"^[ \t]+([A-Za-z0-9_.]+):[ \t]*(.*)$", "u");
    for line in block.split('\n') {
        let Some(found) = entry.exec(line)? else {
            continue;
        };
        let group = |n: usize| crate::re::group(&found, n).unwrap_or_default();
        let value = unquoted(&group(2))?;
        let key = group(1);
        // Assigning a string to `__proto__` makes no key.
        if !value.is_empty() && key != "__proto__" {
            bundle_ids.insert(key.as_str(), Value::from(value));
        }
    }
    let orientation = code.and_then(|c| orientation_of(sb_js::number::to_number(&c)));
    let product_name = scalar(re!(r"^\s*productName:[ \t]*(.*)$", "mu"))?;
    Ok(ProjectIdentity {
        read: true,
        why: None,
        company_name: company.filter(|c| c != UNITY_DEFAULT_COMPANY),
        product_name,
        bundle_ids,
        orientation,
    })
}

/// The orientation a document asks for, when it names exactly one.
pub fn spec_orientation(gdd_text: Option<&str>) -> Result<Option<ScreenOrientation>, JsError> {
    let Some(text) = gdd_text else {
        return Ok(None);
    };
    let portrait = re!(r"\bportrait\b", "iu").test(text)?;
    let landscape = re!(r"\blandscape\b", "iu").test(text)?;
    if portrait == landscape {
        return Ok(None);
    }
    Ok(Some(if portrait {
        ScreenOrientation::Portrait
    } else {
        ScreenOrientation::Landscape
    }))
}

/// A choice the document did not make, in the shape the store records.
#[derive(Clone, Debug, PartialEq)]
pub struct IdentityAssumption {
    pub kind: String,
    pub what: String,
    pub value: String,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdentityVerdict {
    /// False when ProjectSettings.asset was not read.
    pub measured: bool,
    pub lines: Vec<String>,
    pub assumptions: Vec<IdentityAssumption>,
    /// Set only when the delivery must not go out as it is.
    pub refusal: Option<String>,
}

fn assumption(what: &str, value: &str, why: String) -> IdentityAssumption {
    IdentityAssumption {
        kind: "platform".to_owned(),
        what: what.to_owned(),
        value: value.to_owned(),
        why,
    }
}

/// The identity against the document.
pub fn identity_answers_spec(
    identity: &ProjectIdentity,
    gdd_text: Option<&str>,
    handheld: bool,
) -> Result<IdentityVerdict, JsError> {
    if !identity.read {
        let why = identity
            .why
            .clone()
            .unwrap_or_else(|| format!("{PROJECT_SETTINGS_PATH} was not read"));
        return Ok(IdentityVerdict {
            lines: vec![format!("NOT measured: app identity — {why}")],
            ..IdentityVerdict::default()
        });
    }
    let mut verdict = IdentityVerdict {
        measured: true,
        ..IdentityVerdict::default()
    };
    let mut missing = Vec::new();
    if identity.company_name.is_none() {
        missing.push("companyName (empty or still DefaultCompany)");
    }
    if identity.bundle_ids.is_empty() {
        missing.push("applicationIdentifier (no platform has one)");
    }
    let ids = if identity.bundle_ids.is_empty() {
        "NOT set".to_owned()
    } else {
        identity
            .bundle_ids
            .iter()
            .map(|(k, v)| {
                let v = v.as_str().map(|s| s.to_string_lossy()).unwrap_or_default();
                format!("{}={v}", k.to_string_lossy())
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    verdict.lines.push(format!(
        "App identity: company {}, product {}, application identifier {ids} ({PROJECT_SETTINGS_PATH})",
        identity.company_name.as_deref().unwrap_or("NOT set"),
        identity.product_name.as_deref().unwrap_or("NOT set"),
    ));

    let set = identity.orientation.map(ScreenOrientation::as_str);
    match spec_orientation(gdd_text)? {
        None => {
            verdict.lines.push(format!(
                "Orientation: {}, and the document states none — this is an assumption, not a requirement",
                set.unwrap_or("not set in the project")
            ));
            verdict.assumptions.push(assumption(
                "screen orientation",
                set.unwrap_or("left at Unity's default"),
                format!(
                    "the document states no orientation; {PROJECT_SETTINGS_PATH} holds what the delivery ships with"
                ),
            ));
        }
        Some(asked) => match identity.orientation {
            None => verdict.lines.push(format!(
                "Orientation: the document asks for {} and the project sets no orientation Unity defines",
                asked.as_str()
            )),
            Some(has)
                if has != asked
                    && !(asked == ScreenOrientation::Portrait && has == ScreenOrientation::Auto) =>
            {
                verdict.refusal = Some(format!(
                    "The document asks for {} and the project is set to {} (defaultScreenOrientation in {PROJECT_SETTINGS_PATH}). Set it to what the document asks for, or say in the plan why the document is wrong — do not deliver the other orientation silently.",
                    asked.as_str(),
                    has.as_str()
                ));
                return Ok(verdict);
            }
            Some(has) => verdict.lines.push(format!(
                "Orientation: {}, as the document asks ({})",
                has.as_str(),
                asked.as_str()
            )),
        },
    }

    let unset = missing.join(" and ");
    if handheld && !missing.is_empty() {
        let are = if missing.len() == 1 { "is" } else { "are" };
        verdict.refusal = Some(format!(
            "This is a handheld game and {unset} {are} unset in {PROJECT_SETTINGS_PATH}. A build without them cannot be installed on a device or submitted to a store, so it is not a delivery. Set them in Project Settings → Player."
        ));
        return Ok(verdict);
    }
    if !missing.is_empty() {
        verdict.lines.push(format!(
            "App identity: {unset} — unset, and this document asks for no handheld platform"
        ));
        verdict.assumptions.push(assumption(
            "application identity",
            "shipped without one",
            format!(
                "{unset} unset in {PROJECT_SETTINGS_PATH}, and the document asks for no handheld platform"
            ),
        ));
    }
    Ok(verdict)
}
