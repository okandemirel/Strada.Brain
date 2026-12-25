//! `learning/error-signature.ts`: the only form of a tool failure that error-pattern learning
//! keeps: a category of the closed enum, a compiler-diagnostic code, a project-relative path and
//! a line, with a message made of the first two.

use sb_js::json::{Object, Value};
use sb_js::{JsString, len16, trim};

use crate::learning::types::{ErrorCategory, ErrorDetails};

/// The closed category vocabulary (`ErrorDetails.category`).
pub const ERROR_SIGNATURE_CATEGORIES: [ErrorCategory; 9] = [
    ErrorCategory::Syntax,
    ErrorCategory::Runtime,
    ErrorCategory::Logic,
    ErrorCategory::Permission,
    ErrorCategory::Network,
    ErrorCategory::Timeout,
    ErrorCategory::Validation,
    ErrorCategory::Resource,
    ErrorCategory::Unknown,
];

/// Longest path kept, after normalization.
pub const MAX_SIGNATURE_FILE_CHARS: usize = 200;
const MAX_FILE_SEGMENTS: usize = 32;
const MAX_LINE: f64 = 10_000_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ErrorSignature {
    pub category: ErrorCategory,
    pub code: Option<String>,
    /// Project-relative, forward slashes, no `..` segment.
    pub file: Option<String>,
    pub line: Option<f64>,
}

fn signature_category(value: Option<&Value>) -> Option<ErrorCategory> {
    let text = value?.as_str()?.to_utf8()?;
    ERROR_SIGNATURE_CATEGORIES
        .iter()
        .find(|c| c.as_str() == text)
        .cloned()
}

/// `/^[A-Z]{2,5}\d{3,5}$/`: C#, Unity, MSBuild and NuGet diagnostic codes.
fn signature_code(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.to_utf8()?;
    let letters = text.bytes().take_while(u8::is_ascii_uppercase).count();
    let digits = text.get(letters..)?;
    ((2..=5).contains(&letters)
        && (3..=5).contains(&len16(digits))
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then_some(text)
}

fn signature_line(value: Option<&Value>) -> Option<f64> {
    let n = value?.as_number()?;
    (n.fract() == 0.0 && (1.0..=MAX_LINE).contains(&n)).then_some(n)
}

/// Absolute on any platform: POSIX root, UNC, drive-absolute or drive-relative.
fn is_absolute_anywhere(p: &str) -> bool {
    let b = p.as_bytes();
    sb_js::path::is_absolute(p)
        || sb_js::path::win32::is_absolute(p)
        || matches!(b, [drive, b':', ..] if drive.is_ascii_alphabetic())
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A project-relative path with forward slashes, or `None`. With `project_root`, an absolute
/// path inside the project is made relative first; every other absolute path is dropped.
pub fn signature_file(value: &Value, project_root: Option<&str>) -> Option<String> {
    // A lone surrogate is no character a kept path may hold, so it can be replaced here.
    let value = value.as_str()?.to_string_lossy();
    let mut file = trim(&value).to_owned();
    // Bounded before any path work.
    if file.is_empty() || len16(&file) > MAX_SIGNATURE_FILE_CHARS * 4 {
        return None;
    }
    if let Some(root) = project_root.filter(|r| !r.is_empty())
        && sb_js::path::is_absolute(&file)
    {
        let relative = sb_js::path::relative(root, &file, cwd);
        if relative.is_empty()
            || sb_js::path::is_absolute(&relative)
            || relative.split(['\\', '/']).any(|s| s == "..")
        {
            return None;
        }
        file = relative;
    }
    let file = file.replace('\\', "/");
    if is_absolute_anywhere(&file) {
        return None;
    }
    let segments: Vec<&str> = file
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if segments.is_empty() || segments.len() > MAX_FILE_SEGMENTS || segments.contains(&"..") {
        return None;
    }
    let normalized = segments.join("/");
    // No whitespace and no regex metacharacter that would make a stored pattern invalid.
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._@/-".contains(&b);
    (len16(&normalized) <= MAX_SIGNATURE_FILE_CHARS && normalized.bytes().all(plain))
        .then_some(normalized)
}

/// The structured signature of `input`: an unknown category reads as "unknown", every other
/// invalid field is dropped. `None` when `input` is no object.
pub fn to_error_signature(input: &Value, project_root: Option<&str>) -> Option<ErrorSignature> {
    // An array is an object with none of these members.
    let raw = match input {
        Value::Object(o) => Some(o),
        Value::Array(_) => None,
        _ => return None,
    };
    let member = |name: &str| raw.and_then(|o| o.get(name));
    let code = signature_code(member("code"));
    let file = member("file").and_then(|f| signature_file(f, project_root));
    let line = signature_line(member("line"));
    Some(ErrorSignature {
        category: signature_category(member("category")).unwrap_or(ErrorCategory::Unknown),
        code,
        file,
        line,
    })
}

/// The fixed-template message for a signature: "CS0246 validation error".
pub fn error_signature_message(signature: &ErrorSignature) -> String {
    match signature.code.as_deref() {
        Some(code) if !code.is_empty() => format!("{code} {} error", signature.category),
        _ => format!("{} error", signature.category),
    }
}

/// `ErrorDetails` carrying only a structured signature, its message the template. `read_from`
/// is the object the original makes, in its member order.
pub fn to_signature_error_details(
    input: &Value,
    project_root: Option<&str>,
) -> Option<ErrorDetails> {
    let signature = to_error_signature(input, project_root)?;
    let message = JsString::from(error_signature_message(&signature));
    let mut object = Object::new();
    let mut set = |name: &str, value: Value| {
        object.insert(JsString::from(name), value);
    };
    set("category", Value::from(signature.category.as_str()));
    if let Some(code) = &signature.code {
        set("code", Value::from(code.as_str()));
    }
    if let Some(file) = &signature.file {
        set("file", Value::from(file.as_str()));
    }
    if let Some(line) = signature.line {
        set("line", Value::Number(line));
    }
    set("message", Value::String(message.clone()));
    Some(ErrorDetails {
        code: signature.code,
        category: signature.category,
        message,
        file: signature.file,
        line: signature.line,
        stack_trace: None,
        suggested_fixes: None,
        read_from: object,
    })
}
