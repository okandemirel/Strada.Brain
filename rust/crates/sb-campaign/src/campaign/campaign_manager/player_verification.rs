//! What a player run and its tooling say, and the limits of the delivery gate's walks.

use sb_js::JsError;

use crate::re::{Rx, js_regex};

js_regex!(
    NOT_A_PLAYER_HERE,
    r"\bnot a player this machine can run\b|\bnothing was played\b",
    "i"
);
js_regex!(
    UNRUNNABLE_HERE,
    r"\b(?:exec format error|not supported on this (?:platform|host)|unsupported (?:artifact|platform|target|host)|requires (?:a|an) (?:device|emulator|simulator)|cannot be executed on this (?:platform|host|machine))\b",
    "i"
);
js_regex!(
    UNMEASURABLE_PROOF,
    r"(?:the built player was never run on a machine that can run it|the GDD coverage audit did not run|no tool for it in this run|the compile check did not run|the player build did not run|no compile verifier is configured|no player builder is configured|no player runner is configured|unity_build_player is not registered|no test verifier is configured|unity_playmode_verify is not registered|the built player was never played to a verdict|system-written acceptance checks could not be made to work|the acceptance run was not admitted)",
    "i"
);

/// The PRODUCER's own refusal to run an artifact on this host.
pub fn not_a_player_here(text: &[u16]) -> Result<bool, JsError> {
    NOT_A_PLAYER_HERE.test(text)
}

/// A player run that says THIS MACHINE cannot execute the artifact.
pub fn unrunnable_here(text: &[u16]) -> Result<bool, JsError> {
    UNRUNNABLE_HERE.test(text)
}

/// Missing proofs whose reason is absent TOOLING.
pub fn unmeasurable_proof(text: &[u16]) -> Result<bool, JsError> {
    UNMEASURABLE_PROOF.test(text)
}

/// How many player runs one delivery gate may dispatch for one artifact.
pub const MAX_PLAYER_ROUNDS_PER_GATE: usize = 8;

/// Folders a build, a run or this system writes at the project ROOT.
pub const FINGERPRINT_SKIP_AT_ROOT: [&str; 10] = [
    "Library",
    "Temp",
    "Logs",
    "obj",
    "Builds",
    "Recordings",
    ".strada",
    "UserSettings",
    ".vs",
    ".idea",
];
/// …and the two that are never content wherever they sit.
pub const FINGERPRINT_SKIP_ANYWHERE: [&str; 2] = [".git", "node_modules"];
pub const FINGERPRINT_MAX_FILES: usize = 200_000;
pub const FINGERPRINT_MAX_DIRS: usize = 50_000;
