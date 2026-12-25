//! Branded identifiers and the `Result`, `Option` and validation shapes. A brand has no run-time
//! value, so each id is its underlying type.

pub type ChatId = String;
pub type FilePath = String;
pub type ToolName = String;
pub type SessionId = String;
pub type MemoryId = String;

/// `createBrand`: the value itself.
pub fn create_brand<T, B>(value: T, _brand: B) -> T {
    value
}

/// The source's `Result` (`{ kind: "ok" | "err" }`) is Rust's own.
/// `ok` and `err` fit whatever other half the caller's result has.
pub fn ok<T, E>(value: T) -> Result<T, E> {
    Ok(value)
}

pub fn err<T, E>(error: E) -> Result<T, E> {
    Err(error)
}

pub fn is_ok<T, E>(result: &Result<T, E>) -> bool {
    result.is_ok()
}

/// The source's `Option` (`{ kind: "some" | "none" }`) is Rust's own.
pub fn some<T>(value: T) -> Option<T> {
    Some(value)
}

pub fn none<T>() -> Option<T> {
    None
}

pub fn is_some<T>(option: &Option<T>) -> bool {
    option.is_some()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError {
    pub path: String,
    pub message: String,
    pub code: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationResult<T> {
    Valid { value: T },
    Invalid { errors: Vec<ValidationError> },
}
