//! `campaign/types.ts`. The aggregate is in `model`, the planner's output in `plan_schema`, the
//! build's evidence in `build_evidence` and the campaign id in `ids`; this module names all of
//! them and declares the play-through's records. What the producer wrote stays `JsString`.

use sb_js::JsString;

pub use super::build_evidence::{
    BuildArtifact, PhoneBuildOutcome, PhoneBuildRecord, PhonePlatform, PlayerBuildEvidence,
};
pub use super::ids::{generate_campaign_id, random_suffix};
pub use super::model::*;
pub use super::plan_schema::{
    MilestoneLadder, MilestonePlan, PlannedLadder, milestone_ladder_schema, milestone_plan_schema,
    parse_milestone_ladder,
};

/// The campaign's view of a unity_playthrough verdict (see playthrough-verdict.ts).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaythroughEvidence {
    /// A verdict for THIS sprint exists and was readable.
    pub found: bool,
    /// The file exists but predates the sprint.
    pub stale: Option<bool>,
    pub unreadable: Option<bool>,
    /// sha256 of the exact bytes this reading parsed.
    pub bytes_sha256: Option<String>,
    /// What the batch plan changed about the allowance this run was given.
    pub allowance_note: Option<String>,
    pub ok: Option<bool>,
    pub reasons: Option<Vec<JsString>>,
    /// The named scenario rows as they are stored, names and keys this version does not know
    /// included.
    pub scenarios: Option<sb_js::json::Value>,
    pub scene: Option<JsString>,
    pub session: Option<f64>,
    /// PlaythroughOutcome name the driver reported: Won, Lost, Ended (None while unfinished).
    pub outcome: Option<JsString>,
    /// IsSessionActive read after boot, before StartSession.
    pub auto_started: Option<bool>,
    pub actions: Option<f64>,
    /// Why the test could not drive at all.
    pub missing: Option<JsString>,
    pub frames: Option<PlaythroughFrames>,
    /// ISessionCatalog.SessionCount when the game registers one.
    pub session_count: Option<f64>,
    /// Every session the run played.
    pub sessions: Option<Vec<PlaythroughSession>>,
    /// What was on screen at the end of play.
    pub runtime: Option<RuntimeSceneDump>,
    /// Boot time and frame timing of the play-through.
    pub perf: Option<PlaythroughPerf>,
    pub measured_at: Option<JsString>,
    /// The player could not be run on this machine, in the runner's words. A run of the built
    /// player states it beside its verdict, and a stored milestone keeps it.
    pub unrunnable_here: Option<JsString>,
    /// Why the built player was never played.
    pub missing_runner: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaythroughFrames {
    pub count: f64,
    pub flat: f64,
    pub max_motion_share: f64,
}

/// One played session. Absent stays absent: a record that omits a field is not a zero.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaythroughSession {
    pub index: Option<f64>,
    /// Required by the type; the readers of a record also accept one without it.
    pub outcome: Option<JsString>,
    pub actions: Option<f64>,
    pub seconds: Option<f64>,
    pub reached_outcome: Option<bool>,
    /// Whether this session IS the content the run asked for.
    pub identity_verified: Option<bool>,
    pub requested_index: Option<f64>,
    /// WHERE the identity came from.
    pub identity_source: Option<JsString>,
    /// The index the game itself reported as active.
    pub observed_index: Option<f64>,
    /// What the RUNNER saw of the loaded content.
    pub content_fingerprint: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeSceneDump {
    pub renderers: f64,
    pub world_renderers: f64,
    pub sprite_renderers: f64,
    pub mesh_renderers: f64,
    pub canvases: f64,
    pub particle_systems: f64,
    pub audio_sources: f64,
    pub audio_playing: f64,
    pub sprites: Vec<JsString>,
    pub meshes: Vec<JsString>,
    pub primitive_meshes: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaythroughPerf {
    pub medium: JsString,
    pub boot_seconds: Option<f64>,
    pub play_seconds: f64,
    pub play_frames: f64,
    pub avg_fps: Option<f64>,
    pub worst_frame_ms: Option<f64>,
}
