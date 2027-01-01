//! The stored form of the fixtures: a `.json` larger than [`PACK_OVER`] lies there as
//! `<name>.json.zst` (`node/pack.mjs`). A reader names the `.json` and gets either form.

use std::io;
use std::path::{Path, PathBuf};

/// A fixture larger than this many bytes is stored packed (`LIMIT` of `node/pack.mjs`).
pub const PACK_OVER: u64 = 100 * 1024;

/// `<path>.zst`.
fn packed(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".zst");
    PathBuf::from(name)
}

/// Whether the fixture `path` is there, in either form.
#[must_use]
pub fn exists(path: impl AsRef<Path>) -> bool {
    path.as_ref().exists() || packed(path.as_ref()).exists()
}

/// The bytes of the fixture `path`, unpacked if it lies there packed.
///
/// # Errors
/// As [`std::fs::read`]; for a fixture that is there in both forms; and for a packed one without
/// the `fixtures` feature.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    let packed = packed(path);
    if !packed.exists() {
        return std::fs::read(path);
    }
    if path.exists() {
        return Err(io::Error::other(format!(
            "{}: both forms are there",
            path.display()
        )));
    }
    unpack(&std::fs::read(packed)?)
}

#[cfg(feature = "fixtures")]
fn unpack(packed: &[u8]) -> io::Result<Vec<u8>> {
    zstd::stream::decode_all(packed)
}

#[cfg(not(feature = "fixtures"))]
fn unpack(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::Error::other(
        "sb-replay was built without its `fixtures` feature",
    ))
}

/// [`read`], as text.
///
/// # Errors
/// As [`read`], and for bytes that are not UTF-8.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(read(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// The files of a folder of fixtures, each by the name a reader gives (without `.zst`), sorted.
///
/// # Errors
/// As [`std::fs::read_dir`].
pub fn list(folder: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        found.push(match path.extension() {
            Some(end) if end == "zst" => path.with_extension(""),
            _ => path,
        });
    }
    found.sort();
    Ok(found)
}

/// What [`fixture_str!`](crate::fixture_str) stands for.
///
/// # Panics
/// For a fixture that cannot be read: it is test data that must be there.
#[must_use]
pub fn leaked(path: &str) -> &'static str {
    match read_to_string(path) {
        Ok(text) => String::leak(text),
        Err(e) => panic!("{path}: {e}"),
    }
}

/// `include_str!` of a fixture, in either form, read when the test runs: the path is the one below
/// `rust/fixtures`. For the crates under `rust/crates`. The text lasts as long as the program.
#[macro_export]
macro_rules! fixture_str {
    ($path:literal) => {
        $crate::leaked(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/",
            $path
        ))
    };
}
