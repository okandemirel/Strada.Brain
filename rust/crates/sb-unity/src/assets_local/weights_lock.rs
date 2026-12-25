//! `weights-lock.ts`: trust-on-first-use pinning of the Hugging Face commit each local model's
//! weights were first downloaded at.
//!
//! The first successful download records the commit the hub served in
//! `<install root>/models.lock.json`, and every later fetch, draw and readiness check of that
//! model uses exactly that commit. A pin is bound to the weights repo it was recorded for.

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_rt::common::atomic_file::{AtomicWriteOptions, write_file_atomic_sync};

use crate::fsx;

pub const WEIGHTS_LOCK_FILE: &str = "models.lock.json";

/// What a hub snapshot folder is named after: a full commit sha (`/^[0-9a-f]{40}$/`).
#[must_use]
pub fn is_commit_sha(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Where the commit came from: served to a fetch, or adopted from a snapshot already cached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightsPinOrigin {
    Download,
    Disk,
}

impl WeightsPinOrigin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Download => "download",
            Self::Disk => "disk",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeightsPin {
    /// The HF repo the commit belongs to.
    pub weights_ref: JsString,
    /// The commit the hub served on the first successful download.
    pub revision: String,
    /// ISO time the pin was recorded (informational).
    pub recorded_at: JsString,
    /// Absent in files written before the field (all of them downloads).
    pub origin: Option<WeightsPinOrigin>,
}

/// The recorded pins by model id, in the order the object lists them.
pub type Pins = Vec<(JsString, WeightsPin)>;

/// The pins, or why the file cannot be trusted.
pub type WeightsLockRead = Result<Pins, String>;

#[derive(Debug, thiserror::Error)]
pub enum WeightsLockError {
    #[error("refusing to pin {model} to \"{revision}\": not a commit sha")]
    NotACommit { model: String, revision: String },
    #[error("{0}")]
    Unreadable(String),
    #[error("{0}")]
    Write(String),
}

fn pin_of(value: &Value) -> Option<WeightsPin> {
    let pin = value.as_object()?;
    let weights_ref = pin.get("weightsRef")?.as_str()?;
    let revision = pin.get("revision")?.as_str()?.to_utf8()?;
    let recorded_at = pin.get("recordedAt")?.as_str()?;
    if weights_ref.is_empty() || !is_commit_sha(&revision) {
        return None;
    }
    let origin = match pin.get("origin") {
        None | Some(Value::Undefined) => None,
        Some(Value::String(s)) if s.to_string_lossy() == "download" => {
            Some(WeightsPinOrigin::Download)
        }
        Some(Value::String(s)) if s.to_string_lossy() == "disk" => Some(WeightsPinOrigin::Disk),
        Some(_) => return None,
    };
    Some(WeightsPin {
        weights_ref: weights_ref.clone(),
        revision,
        recorded_at: recorded_at.clone(),
        origin,
    })
}

fn pins_of(text: &str) -> Result<Pins, String> {
    let parsed = json::parse(text).map_err(|e| e.message)?;
    let version = match &parsed {
        Value::Object(file) => file.get("version"),
        // An array is an object to `typeof`, and has no such property.
        Value::Array(_) => None,
        _ => return Err("not a JSON object".to_owned()),
    };
    if !matches!(version, Some(Value::Number(n)) if *n == 1.0) {
        let shown = match version {
            None => "undefined".to_owned(),
            Some(v) => json::stringify(v).map_err(|e| e.message)?,
        };
        return Err(format!("unknown version {shown}"));
    }
    let Some(Value::Object(models)) = parsed.get("models") else {
        return Err("no models map".to_owned());
    };
    let mut pins = Pins::new();
    for (id, value) in models.iter() {
        let Some(pin) = pin_of(value) else {
            return Err(format!(
                "the entry for \"{}\" is not a weights pin",
                id.to_string_lossy()
            ));
        };
        // Assigned to a plain object, `__proto__` becomes no property of it.
        if id.to_string_lossy() != "__proto__" {
            pins.push((id.clone(), pin));
        }
    }
    Ok(pins)
}

/// The recorded pins. A missing file is "nothing pinned yet"; a file that exists but cannot be
/// read or does not hold valid pins is an error, never "nothing pinned".
///
/// # Errors
///
/// Why the file is unreadable.
pub fn read_weights_lock(path: &str) -> WeightsLockRead {
    if !fsx::exists(path) {
        return Ok(Pins::new());
    }
    fsx::read_text(path)
        .map_err(|e| e.message)
        .and_then(|text| pins_of(&text))
        .map_err(|why| {
            format!(
                "{path} is unreadable ({why}); fix it, or delete it to pin every model again on \
                 its next install"
            )
        })
}

fn has(pins: &Pins, model_id: &str) -> Option<usize> {
    let id = JsString::from(model_id);
    pins.iter().position(|(own, _)| *own == id)
}

/// Whether the lock holds any entry for this model.
pub(crate) fn has_entry(pins: &Pins, model_id: &str) -> bool {
    has(pins, model_id).is_some()
}

/// The pin recorded for this model's current weights repo, if any.
#[must_use]
pub fn pin_for<'a>(pins: &'a Pins, model_id: &str, weights_ref: &str) -> Option<&'a WeightsPin> {
    let pin = &pins.get(has(pins, model_id)?)?.1;
    (pin.weights_ref == *weights_ref).then_some(pin)
}

fn value_of(pin: &WeightsPin) -> Value {
    let mut out = Object::new();
    out.insert("weightsRef", Value::String(pin.weights_ref.clone()));
    out.insert("revision", Value::from(pin.revision.as_str()));
    out.insert("recordedAt", Value::String(pin.recorded_at.clone()));
    if let Some(origin) = pin.origin {
        out.insert("origin", Value::from(origin.as_str()));
    }
    Value::Object(out)
}

/// Records (or replaces) one model's pin, keeping every other entry, atomically.
///
/// `keep_existing` records only when the model has no entry at all, checked against the file
/// as read for this write, and returns false without writing otherwise.
///
/// # Errors
///
/// A revision that is no commit, an unreadable lock, or what the write threw.
pub fn record_weights_pin(
    path: &str,
    model_id: &str,
    pin: &WeightsPin,
    keep_existing: bool,
) -> Result<bool, WeightsLockError> {
    if !is_commit_sha(&pin.revision) {
        return Err(WeightsLockError::NotACommit {
            model: model_id.to_owned(),
            revision: pin.revision.clone(),
        });
    }
    let current = read_weights_lock(path).map_err(WeightsLockError::Unreadable)?;
    if keep_existing && has_entry(&current, model_id) {
        return Ok(false);
    }
    let mut models = Object::new();
    for (id, own) in &current {
        models.insert(id.clone(), value_of(own));
    }
    models.insert(model_id, value_of(pin));
    let mut file = Object::new();
    file.insert("version", Value::Number(1.0));
    file.insert("models", Value::Object(models));
    let mut text = json::stringify_pretty(&Value::Object(file), "  ")
        .map_err(|e| WeightsLockError::Write(e.message))?;
    text.push('\n');
    write_file_atomic_sync(path, text.as_bytes(), AtomicWriteOptions::default())
        .map_err(|e| WeightsLockError::Write(e.to_string()))?;
    Ok(true)
}
