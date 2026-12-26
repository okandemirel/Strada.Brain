//! What the tools of these files do to their input and their target path alike.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{Object, Value};
use sb_js::{ErrorKind, JsError, JsString};
use sb_rt::common::rename::FsError;
use sb_rt::start;
use sb_security::security::path_guard::{PathValidationResult, ValidatePathOptions, validate_path};

use super::generated_asset_guard::outside_assets_error;
pub(crate) use super::sprite_generate::tool::{
    failed, given, is_true, is_under_assets, joined, js, said, text_of, text_or,
};

/// `Number(input[key])`: `NaN` for an absent one.
pub(crate) fn number_of(value: Option<&Value>) -> Result<f64, AppError> {
    Ok(match value {
        None | Some(Value::Undefined) => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => *n,
        // `Object.prototype.toString`: no number, unless the input's own key hides it.
        Some(Value::Object(o)) if !o.contains_key("toString") => f64::NAN,
        Some(other) => sb_js::number::to_number(&text_of(other)?.to_string_lossy()),
    })
}

/// `input[key]` unless it is `null` or `undefined`, for `??`.
pub(crate) fn nullish<'a>(input: &'a Object, key: &str) -> Option<&'a Value> {
    given(input, key).filter(|v| !matches!(v, Value::Null))
}

/// `Number(input[key] ?? fallback)`.
pub(crate) fn number_or(input: &Object, key: &str, fallback: f64) -> Result<f64, AppError> {
    nullish(input, key).map_or(Ok(fallback), |v| number_of(Some(v)))
}

/// A thrown JavaScript error.
pub(crate) fn thrown(error: JsError) -> AppError {
    AppError {
        name: match error.kind {
            ErrorKind::TypeError => "TypeError".to_owned(),
            other => format!("{other:?}"),
        },
        ..AppError::new(error.message)
    }
}

pub(crate) fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message.into())
    }
}

/// A thrown `node:fs` error.
pub(crate) fn fs_thrown(error: FsError) -> AppError {
    AppError {
        code: Some(error.code.to_string()),
        ..AppError::new(error.message)
    }
}

/// `await validatePath(context.projectPath, rel, options)`.
pub(crate) async fn validate(
    context: &ToolContext,
    rel: &JsString,
    options: ValidatePathOptions,
) -> Result<PathValidationResult, AppError> {
    let (project, asked) = (context.project_path.clone(), rel.to_string_lossy());
    start(async move { validate_path(&project, &asked, options).await })
        .await
        .map_err(thrown)
}

/// `{ allowMissingParents: true }`.
pub(crate) const MISSING_PARENTS: ValidatePathOptions = ValidatePathOptions {
    allow_missing_parents: true,
    write: false,
};

/// `Error: ${check.error ?? otherwise}`.
pub(crate) fn path_refusal(check: &PathValidationResult, otherwise: &str) -> ToolExecutionResult {
    let error = check.error.as_deref().unwrap_or(otherwise);
    failed(format!("Error: {error}").as_str())
}

/// The check of a generated file's place: the full path to write, or what to answer. The
/// inner `Err` is the refusal.
pub(crate) async fn target_path(
    context: &ToolContext,
    rel: &JsString,
    dir_rel: &JsString,
) -> Result<Result<String, ToolExecutionResult>, AppError> {
    let check = validate(context, rel, MISSING_PARENTS).await?;
    if !check.valid {
        return Ok(Err(path_refusal(&check, "path validation failed")));
    }
    Ok(
        match outside_assets_error(&context.project_path, &check.full_path, dir_rel) {
            Some(outside) => Err(failed(outside)),
            None => Ok(check.full_path),
        },
    )
}
