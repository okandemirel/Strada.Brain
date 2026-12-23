//! The globbing the app does, after the three libraries it does it with: `glob` 11 (the walk),
//! `minimatch` 10 (what the walk and its ignore lists match by, and `braceExpand`) and
//! `picomatch` 4 (the file watch trigger). Only the options the app passes are here.

mod brace;
mod minimatch;
mod pico;
mod walk;

pub use brace::{EXPANSION_MAX, brace_expand, expand};
pub use minimatch::{Minimatch, Options, Part};
pub use pico::Picomatch;
pub use walk::{Glob, Ignore, glob};

/// `process.platform`, as far as matching cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Darwin,
    Win32,
}

impl Platform {
    /// The platform this build runs on.
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Darwin
        } else if cfg!(windows) {
            Platform::Win32
        } else {
            Platform::Linux
        }
    }

    /// Whether `glob` compares names without case by default there.
    pub const fn nocase(self) -> bool {
        !matches!(self, Platform::Linux)
    }
}
