//! The generic harness every acceptance fixture derives from, and the tag on its own failures.

use std::fmt::Write as _;
use std::sync::LazyLock;

use sb_js::JsString;
use sha2::{Digest as _, Sha256};

/// The harness's own failures carry `[strada-acceptance:<code>]`, so a judge can tell "the
/// harness could not run this check" from "the game failed it". Bodies may not write the tag.
pub const HARNESS_FAULT_CODES: [HarnessFaultCode; 5] = [
    HarnessFaultCode::NoScene,
    HarnessFaultCode::NoBoot,
    HarnessFaultCode::NoDriver,
    HarnessFaultCode::NoService,
    HarnessFaultCode::NoInputRoute,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarnessFaultCode {
    NoScene,
    NoBoot,
    NoDriver,
    NoService,
    NoInputRoute,
}

impl HarnessFaultCode {
    pub fn as_str(self) -> &'static str {
        match self {
            HarnessFaultCode::NoScene => "no-scene",
            HarnessFaultCode::NoBoot => "no-boot",
            HarnessFaultCode::NoDriver => "no-driver",
            HarnessFaultCode::NoService => "no-service",
            HarnessFaultCode::NoInputRoute => "no-input-route",
        }
    }
}

pub(super) const HARNESS_FAULT_TAG: &str = "strada-acceptance";

/// The harness fault a failure message carries, if any.
pub fn harness_fault_of(message: &JsString) -> Option<HarnessFaultCode> {
    let found = re!(r"\[strada-acceptance:([a-z-]+)\]", "")
        .exec_u(message.units())
        .ok()??;
    let code = String::from_utf16_lossy(found.group(message.units(), 1)?);
    HARNESS_FAULT_CODES.into_iter().find(|c| c.as_str() == code)
}

/// sha256 of the text's UTF-8 bytes, half a surrogate pair hashed as U+FFFD.
pub(super) fn sha256(text: &[u16]) -> String {
    let digest = Sha256::digest(String::from_utf16_lossy(text).as_bytes());
    digest.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// `sha256(text).slice(0, len)`.
pub(super) fn sha256_prefix(text: &[u16], len: usize) -> String {
    let mut hex = sha256(text);
    hex.truncate(len);
    hex
}

/// The first line of every C# file the system writes carries a hash of the rest, so a file that
/// differs from the stored bytes but still matches its own stamp is known as the system's.
pub(super) fn stamp_csharp(body: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = format!("// strada-acceptance {}\n", sha256_prefix(body, 16))
        .encode_utf16()
        .collect();
    out.extend_from_slice(body);
    out
}

pub(super) fn carries_own_stamp(text: &str) -> bool {
    let Ok(Some(stamp)) = re!(r"^\/\/ strada-acceptance ([0-9a-f]{16})\n", "").exec(text) else {
        return false;
    };
    let whole = stamp.groups.first().cloned().flatten().unwrap_or_default();
    let rest: Vec<u16> = text
        .strip_prefix(whole.as_str())
        .unwrap_or(text)
        .encode_utf16()
        .collect();
    crate::re::group(&stamp, 1).is_some_and(|hash| sha256_prefix(&rest, 16) == hash)
}

/// The harness file as the system writes it, stamped. It knows no game: it boots build scene 0,
/// reads the game through Strada.Core's contracts, and injects input as a player's device would.
pub fn acceptance_fixture_source() -> &'static str {
    static SOURCE: LazyLock<String> = LazyLock::new(|| {
        let body: Vec<u16> = include_str!("AcceptanceFixture.cs")
            .encode_utf16()
            .collect();
        String::from_utf16_lossy(&stamp_csharp(&body))
    });
    &SOURCE
}
