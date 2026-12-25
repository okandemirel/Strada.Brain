//! `campaign/device-run.ts`: the device stage.

use sb_js::JsString;

use crate::campaign::build_evidence::PhonePlatform;
use crate::campaign::model::text_enum;

pub type MobilePlatform = PhonePlatform;

text_enum!(
    /// `unverified`: launched, and whether it stayed up and clean is not known.
    DeviceRunStatus {
        Ran => "ran",
        Defect => "defect",
        Unverified => "unverified",
        NotTried => "not-tried",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRunEvidence {
    pub platform: MobilePlatform,
    pub artifact_path: JsString,
    pub status: DeviceRunStatus,
    pub detail: JsString,
    /// Emulator, simulator or device, with its name and id.
    pub target: Option<JsString>,
    /// The producer's word for what the target is.
    pub target_kind: Option<JsString>,
    /// What ran is a simulator export built for this trial.
    pub on_simulator_export: Option<bool>,
    /// The campaign chose this platform.
    pub chosen_platform: Option<bool>,
    /// The build installed was made as a simulator export.
    pub simulator_sdk: Option<bool>,
    pub watched_seconds: Option<f64>,
    /// Relative to the project root.
    pub screenshot: Option<JsString>,
    /// The crash and exception lines.
    pub lines: Option<Vec<JsString>>,
    pub note: Option<JsString>,
}
