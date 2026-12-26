//! One module per way the install got here: a git checkout, or a package from npm.

pub(crate) mod git;
pub(crate) mod npm_global;
pub(crate) mod npm_local;
