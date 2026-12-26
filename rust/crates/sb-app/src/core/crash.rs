//! Where a test may kill the process: before each write that outlives it. Nothing in a product
//! build.

/// `verb` and the file name of `target`, announced to `sb_replay::crash` under `test-hooks`.
#[cfg_attr(not(feature = "test-hooks"), allow(unused_variables))]
pub(crate) fn point(verb: &str, target: &str) {
    #[cfg(feature = "test-hooks")]
    sb_replay::crash::point(&format!(
        "{verb} {}",
        target.rsplit('/').next().unwrap_or(target)
    ));
}
