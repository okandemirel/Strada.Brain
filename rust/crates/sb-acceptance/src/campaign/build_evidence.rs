//! `campaign/types.ts`: the player build's evidence. What the producer wrote stays `JsString`.

use sb_js::JsString;

/// The phone platform chosen for a design that names none, and what became of its build.
#[derive(Clone, Debug, PartialEq)]
pub struct PhoneBuildRecord {
    /// `android` or `ios`.
    pub platform: PhonePlatform,
    pub outcome: PhoneBuildOutcome,
    /// The platforms this Editor has no build support for, in the builder's words.
    pub missing: Option<Vec<JsString>>,
    /// Why this platform's build was not made or did not pass.
    pub why: Option<JsString>,
    /// It is, or was to be, a simulator export.
    pub simulator_sdk: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhonePlatform {
    Android,
    Ios,
}

impl PhonePlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            PhonePlatform::Android => "android",
            PhonePlatform::Ios => "ios",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "android" => Some(PhonePlatform::Android),
            "ios" => Some(PhonePlatform::Ios),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneBuildOutcome {
    /// The project's own build is already for it.
    Project,
    Built,
    Failed,
    /// This machine could not.
    NotBuilt,
}

impl PhoneBuildOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            PhoneBuildOutcome::Project => "project",
            PhoneBuildOutcome::Built => "built",
            PhoneBuildOutcome::Failed => "failed",
            PhoneBuildOutcome::NotBuilt => "not-built",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            PhoneBuildOutcome::Project,
            PhoneBuildOutcome::Built,
            PhoneBuildOutcome::Failed,
            PhoneBuildOutcome::NotBuilt,
        ]
        .into_iter()
        .find(|v| v.as_str() == text)
    }
}

/// One produced artifact of a player build.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildArtifact {
    pub target: Option<JsString>,
    pub artifact_path: JsString,
    pub ios_sdk: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerBuildEvidence {
    /// The producer's receipt for this dispatch, verbatim.
    pub receipt: Option<JsString>,
    /// The target the campaign asked for.
    pub requested_target: Option<JsString>,
    /// Platforms the document asked for and this build is not.
    pub unbuilt_targets: Option<Vec<JsString>>,
    /// Every target this build produced an artifact for, in request order.
    pub artifacts: Option<Vec<BuildArtifact>>,
    /// The SDK the builder says an iOS export was made for.
    pub ios_sdk: Option<JsString>,
    pub builder_exit_code: Option<f64>,
    pub phone_build: Option<PhoneBuildRecord>,
    /// The build tool ran to a verdict. false = could not run / not attempted.
    pub ran: bool,
    pub ok: Option<bool>,
    pub reasons: Option<Vec<JsString>>,
    pub target: Option<JsString>,
    /// Absolute path of the artifact on disk, when built.
    pub artifact_path: Option<JsString>,
    pub size_bytes: Option<f64>,
    pub duration_ms: Option<f64>,
    pub scenes: Option<f64>,
    /// Why it did not run, or the tool's first line.
    pub detail: Option<JsString>,
    pub measured_at: Option<JsString>,
}
