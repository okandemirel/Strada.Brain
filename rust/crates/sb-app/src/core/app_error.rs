//! `new AppError(message, code)` of `common/errors.ts`, as a boot step throws it.

use sb_contracts::AppError;

pub(crate) fn app_error(message: impl Into<String>, code: &str) -> AppError {
    let mut error = AppError::new(message);
    error.name = "AppError".to_owned();
    error.code = Some(code.to_owned());
    error
}
