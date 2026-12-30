//! `tests/helpers/permission-faults.ts`: the `EACCES` a test raises itself where the kernel
//! does not enforce permission bits.

use sb_contracts::AppError;

/// False as root and on Windows, where `chmod 000` makes nothing unreadable.
pub fn kernel_enforces_permissions() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: getuid takes no argument, changes nothing and cannot fail.
        #[allow(unsafe_code)]
        let uid = unsafe { libc::getuid() };
        uid != 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// The error a permission-denied syscall raises, shaped as Node shapes it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("EACCES: permission denied, {syscall} '{path}'")]
pub struct PermissionDenied {
    pub syscall: String,
    pub path: String,
}

impl PermissionDenied {
    pub const CODE: &'static str = "EACCES";
    pub const ERRNO: i32 = -13;
}

impl From<PermissionDenied> for AppError {
    fn from(error: PermissionDenied) -> Self {
        let mut out = AppError::new(error.to_string());
        out.code = Some(PermissionDenied::CODE.to_owned());
        out
    }
}

pub fn permission_denied(syscall: &str, target: &str) -> PermissionDenied {
    PermissionDenied {
        syscall: syscall.to_owned(),
        path: target.to_owned(),
    }
}

/// True when `candidate` is `root` itself or a path below it.
pub fn is_at_or_under(candidate: &str, root: &str) -> bool {
    let separator = std::path::MAIN_SEPARATOR;
    candidate == root
        || if root.ends_with(separator) {
            candidate.starts_with(root)
        } else {
            candidate.starts_with(&format!("{root}{separator}"))
        }
}
