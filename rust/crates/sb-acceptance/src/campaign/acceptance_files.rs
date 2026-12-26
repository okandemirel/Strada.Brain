//! `campaign/acceptance-files.ts`: the system's acceptance files, the C# a Unity project carries
//! so a milestone's own GDD rows are judged by checks the system owns.
//!
//! Everything that decides a check's verdict is the system's:
//! - the wrapping (namespace, fixture, names, attributes, timeout, `Boot()`):
//!   `render_acceptance_file`; the writer returns statements, never a method;
//! - every GDD number's assertion, from bounds code parsed out of the GDD;
//! - which bodies may run at all: `lint_acceptance_body`;
//! - the harness the bodies call, which knows no game: `acceptance_fixture_source`;
//! - what every name in a check means: the system's code and the writer's spell each type from
//!   the root (`global::`): `unrooted_names`;
//! - the bytes on disk: restored from the stored copy before every commit and measurement.
//!
//! No model call and no clock live here. Nothing in it waits.

use sb_js::JsError;
use sb_rt::common::rename::FsError;

mod csharp;
mod foreign_scan;
mod harness;
mod lint;
mod render;
mod store_sync;
mod surface;
mod unity_project;

pub(crate) use store_sync::not_removed;
pub(crate) use unity_project::resolve_root;

pub use crate::campaign::scope_types::ACCEPTANCE_DIR;
pub use csharp::{UnrootedNamesOptions, check_body_sha, system_asserts_row, unrooted_names};
pub use foreign_scan::scan_foreign_acceptance_namespace;
pub use harness::{
    HARNESS_FAULT_CODES, HarnessFaultCode, acceptance_fixture_source, harness_fault_of,
};
pub use lint::{AcceptanceLintResult, lint_acceptance_body};
pub use render::{
    ACCEPTANCE_HARNESS_MEMBERS, AcceptanceAssemblyPlan, AcceptanceHarness, AcceptanceTestInput,
    RenderedAcceptanceFile, acceptance_file_path, acceptance_file_set, acceptance_guid,
    acceptance_ident, plan_acceptance_assembly, render_acceptance_asmdef, render_acceptance_file,
};
pub use store_sync::{
    AcceptanceMaterializeMode, AcceptanceSyncResult, RemovedEphemeral, materialize,
    remove_ephemeral, restore_acceptance,
};
pub use surface::{harness_api_doc, public_surface_digest};
pub use unity_project::{
    ActiveInputHandler, AssemblyRef, ExcludedAssembly, InputInjection, InputRoute,
    detect_input_injection,
};

/// The acceptance test assembly.
pub const ACCEPTANCE_ASSEMBLY_NAME: &str = "Strada.Acceptance";
pub const ACCEPTANCE_ASMDEF_PATH: &str = "Assets/StradaAcceptance/Strada.Acceptance.asmdef";
pub const ACCEPTANCE_FIXTURE_PATH: &str = "Assets/StradaAcceptance/AcceptanceFixture.cs";
/// Per test; `Boot()` alone may spend 30 s on a slow editor.
pub const ACCEPTANCE_TEST_TIMEOUT_MS: u32 = 120_000;
/// A body longer than this is not one requirement's check.
pub const MAX_ACCEPTANCE_BODY_LINES: usize = 80;

/// What these functions throw.
#[derive(Debug, thiserror::Error)]
pub enum AcceptanceFilesError {
    /// An `Error` or `TypeError` of the original's own wording.
    #[error("{0}")]
    Refused(String),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    #[error(transparent)]
    Fs(#[from] FsError),
}
