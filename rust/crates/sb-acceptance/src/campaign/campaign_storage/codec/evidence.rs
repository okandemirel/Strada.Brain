//! What a milestone's attempts measured: play-throughs, the player build, device runs and the
//! look check.

use sb_js::JsString;
use sb_js::json::Value;

use super::{Obj, array, flag, js, js_strings, list, number, object, string, word};
use crate::campaign::device_run::{DeviceRunEvidence, DeviceRunStatus};
use crate::campaign::model::PlayerRun;
use crate::campaign::types::{
    BuildArtifact, PhoneBuildOutcome, PhoneBuildRecord, PhonePlatform, PlayerBuildEvidence,
    PlaythroughEvidence, PlaythroughFrames, PlaythroughPerf, PlaythroughSession, RuntimeSceneDump,
};
use crate::campaign::visual_conformance::{
    VisualAcceptance, VisualAcceptanceStatus, VisualNotMeasuredReason,
};

pub(super) fn decode_playthrough(value: &Value) -> PlaythroughEvidence {
    PlaythroughEvidence {
        found: flag(value, "found") == Some(true),
        stale: flag(value, "stale"),
        unreadable: flag(value, "unreadable"),
        bytes_sha256: string(value, "bytesSha256"),
        allowance_note: string(value, "allowanceNote"),
        ok: flag(value, "ok"),
        reasons: js_strings(value, "reasons"),
        scenarios: value.get("scenarios").cloned(),
        scene: js(value, "scene"),
        session: number(value, "session"),
        outcome: js(value, "outcome"),
        auto_started: flag(value, "autoStarted"),
        actions: number(value, "actions"),
        missing: js(value, "missing"),
        frames: object(value, "frames").map(|f| PlaythroughFrames {
            count: number(f, "count").unwrap_or_default(),
            flat: number(f, "flat").unwrap_or_default(),
            max_motion_share: number(f, "maxMotionShare").unwrap_or_default(),
        }),
        session_count: number(value, "sessionCount"),
        sessions: list(value, "sessions", |s| PlaythroughSession {
            index: number(s, "index"),
            outcome: js(s, "outcome"),
            actions: number(s, "actions"),
            seconds: number(s, "seconds"),
            reached_outcome: flag(s, "reachedOutcome"),
            identity_verified: flag(s, "identityVerified"),
            requested_index: number(s, "requestedIndex"),
            identity_source: js(s, "identitySource"),
            observed_index: number(s, "observedIndex"),
            content_fingerprint: js(s, "contentFingerprint"),
        }),
        runtime: object(value, "runtime").map(decode_runtime),
        perf: object(value, "perf").map(|p| PlaythroughPerf {
            medium: js(p, "medium").unwrap_or_default(),
            boot_seconds: number(p, "bootSeconds"),
            play_seconds: number(p, "playSeconds").unwrap_or_default(),
            play_frames: number(p, "playFrames").unwrap_or_default(),
            avg_fps: number(p, "avgFps"),
            worst_frame_ms: number(p, "worstFrameMs"),
        }),
        measured_at: js(value, "measuredAt"),
        unrunnable_here: js(value, "unrunnableHere"),
        missing_runner: js(value, "missingRunner"),
    }
}

fn decode_runtime(r: &Value) -> RuntimeSceneDump {
    let n = |key: &str| number(r, key).unwrap_or_default();
    RuntimeSceneDump {
        renderers: n("renderers"),
        world_renderers: n("worldRenderers"),
        sprite_renderers: n("spriteRenderers"),
        mesh_renderers: n("meshRenderers"),
        canvases: n("canvases"),
        particle_systems: n("particleSystems"),
        audio_sources: n("audioSources"),
        audio_playing: n("audioPlaying"),
        sprites: js_strings(r, "sprites").unwrap_or_default(),
        meshes: js_strings(r, "meshes").unwrap_or_default(),
        primitive_meshes: n("primitiveMeshes"),
    }
}

fn encode_runtime(r: &RuntimeSceneDump) -> Value {
    Obj::new()
        .put("renderers", r.renderers)
        .put("worldRenderers", r.world_renderers)
        .put("spriteRenderers", r.sprite_renderers)
        .put("meshRenderers", r.mesh_renderers)
        .put("canvases", r.canvases)
        .put("particleSystems", r.particle_systems)
        .put("audioSources", r.audio_sources)
        .put("audioPlaying", r.audio_playing)
        .put("sprites", r.sprites.clone())
        .put("meshes", r.meshes.clone())
        .put("primitiveMeshes", r.primitive_meshes)
        .done()
}

pub(super) fn encode_playthrough(e: &PlaythroughEvidence) -> Value {
    Obj::new()
        .put("found", e.found)
        .opt("stale", e.stale)
        .opt("unreadable", e.unreadable)
        .opt("bytesSha256", e.bytes_sha256.as_deref())
        .opt("ok", e.ok)
        .opt("reasons", e.reasons.clone())
        .opt("scenarios", e.scenarios.clone())
        .opt("outcome", e.outcome.clone())
        .opt("autoStarted", e.auto_started)
        .opt("actions", e.actions)
        .opt("session", e.session)
        .opt("scene", e.scene.clone())
        .opt("missing", e.missing.clone())
        .opt("sessionCount", e.session_count)
        .opt("runtime", e.runtime.as_ref().map(encode_runtime))
        .opt(
            "sessions",
            e.sessions.as_deref().map(|sessions| {
                array(sessions, |s| {
                    Obj::new()
                        .opt("index", s.index)
                        .opt("outcome", s.outcome.clone())
                        .opt("actions", s.actions)
                        .opt("reachedOutcome", s.reached_outcome)
                        .opt("identityVerified", s.identity_verified)
                        .opt("requestedIndex", s.requested_index)
                        .opt("identitySource", s.identity_source.clone())
                        .opt("observedIndex", s.observed_index)
                        .opt("contentFingerprint", s.content_fingerprint.clone())
                        .opt("seconds", s.seconds)
                        .done()
                })
            }),
        )
        .opt(
            "frames",
            e.frames.as_ref().map(|f| {
                Obj::new()
                    .put("count", f.count)
                    .put("flat", f.flat)
                    .put("maxMotionShare", f.max_motion_share)
                    .done()
            }),
        )
        .opt(
            "perf",
            e.perf.as_ref().map(|p| {
                Obj::new()
                    .put("medium", p.medium.clone())
                    .opt("bootSeconds", p.boot_seconds)
                    .put("playSeconds", p.play_seconds)
                    .put("playFrames", p.play_frames)
                    .opt("avgFps", p.avg_fps)
                    .opt("worstFrameMs", p.worst_frame_ms)
                    .done()
            }),
        )
        .opt("measuredAt", e.measured_at.clone())
        .opt("unrunnableHere", e.unrunnable_here.clone())
        .opt("missingRunner", e.missing_runner.clone())
        .opt("allowanceNote", e.allowance_note.as_deref())
        .done()
}

pub(super) fn decode_player_run(value: &Value) -> PlayerRun {
    PlayerRun {
        target: js(value, "target"),
        artifact_path: js(value, "artifactPath"),
        ok: flag(value, "ok") == Some(true),
        detail: js(value, "detail").unwrap_or_default(),
        evidence: object(value, "evidence").map(decode_playthrough),
    }
}

pub(super) fn encode_player_run(run: &PlayerRun) -> Value {
    Obj::new()
        .opt("target", run.target.clone())
        .opt("artifactPath", run.artifact_path.clone())
        .opt("evidence", run.evidence.as_ref().map(encode_playthrough))
        .put("ok", run.ok)
        .put("detail", run.detail.clone())
        .done()
}

fn decode_artifact(value: &Value) -> BuildArtifact {
    BuildArtifact {
        target: js(value, "target"),
        artifact_path: js(value, "artifactPath").unwrap_or_default(),
        ios_sdk: js(value, "iosSdk"),
    }
}

fn encode_artifact(a: &BuildArtifact) -> Value {
    Obj::new()
        .opt("target", a.target.clone())
        .put("artifactPath", a.artifact_path.clone())
        .opt("iosSdk", a.ios_sdk.clone())
        .done()
}

/// A record naming no platform or outcome this code knows is no record.
fn decode_phone_build(value: &Value) -> Option<PhoneBuildRecord> {
    Some(PhoneBuildRecord {
        platform: word(value, "platform", PhonePlatform::parse)?,
        outcome: word(value, "outcome", PhoneBuildOutcome::parse)?,
        missing: js_strings(value, "missing"),
        why: js(value, "why"),
        simulator_sdk: flag(value, "simulatorSdk"),
    })
}

fn encode_phone_build(p: &PhoneBuildRecord) -> Value {
    Obj::new()
        .put("platform", p.platform.as_str())
        .put("outcome", p.outcome.as_str())
        .opt("why", p.why.clone())
        .opt("simulatorSdk", p.simulator_sdk)
        .opt("missing", p.missing.clone())
        .done()
}

pub(super) fn decode_build(value: &Value) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        receipt: js(value, "receipt"),
        requested_target: js(value, "requestedTarget"),
        unbuilt_targets: js_strings(value, "unbuiltTargets"),
        artifacts: list(value, "artifacts", decode_artifact),
        ios_sdk: js(value, "iosSdk"),
        builder_exit_code: number(value, "builderExitCode"),
        phone_build: object(value, "phoneBuild").and_then(decode_phone_build),
        ran: flag(value, "ran") == Some(true),
        ok: flag(value, "ok"),
        reasons: js_strings(value, "reasons"),
        target: js(value, "target"),
        artifact_path: js(value, "artifactPath"),
        size_bytes: number(value, "sizeBytes"),
        duration_ms: number(value, "durationMs"),
        scenes: number(value, "scenes"),
        detail: js(value, "detail"),
        measured_at: js(value, "measuredAt"),
    }
}

pub(super) fn encode_build(b: &PlayerBuildEvidence) -> Value {
    Obj::new()
        .put("ran", b.ran)
        .opt("ok", b.ok)
        .opt("reasons", b.reasons.clone())
        .opt("target", b.target.clone())
        .opt("iosSdk", b.ios_sdk.clone())
        .opt("builderExitCode", b.builder_exit_code)
        .opt("durationMs", b.duration_ms)
        .opt("scenes", b.scenes)
        .opt("artifactPath", b.artifact_path.clone())
        .opt("sizeBytes", b.size_bytes)
        .opt("detail", b.detail.clone())
        .opt("measuredAt", b.measured_at.clone())
        .opt("receipt", b.receipt.clone())
        // What the campaign adds to the builder's answer follows it.
        .opt("requestedTarget", b.requested_target.clone())
        .opt("unbuiltTargets", b.unbuilt_targets.clone())
        .opt(
            "artifacts",
            b.artifacts.as_deref().map(|a| array(a, encode_artifact)),
        )
        .opt("phoneBuild", b.phone_build.as_ref().map(encode_phone_build))
        .done()
}

pub(super) fn decode_device_run(value: &Value) -> DeviceRunEvidence {
    DeviceRunEvidence {
        platform: word(value, "platform", PhonePlatform::parse).unwrap_or(PhonePlatform::Android),
        artifact_path: js(value, "artifactPath").unwrap_or_default(),
        status: word(value, "status", DeviceRunStatus::parse).unwrap_or(DeviceRunStatus::NotTried),
        detail: js(value, "detail").unwrap_or_default(),
        target: js(value, "target"),
        target_kind: js(value, "targetKind"),
        on_simulator_export: flag(value, "onSimulatorExport"),
        chosen_platform: flag(value, "chosenPlatform"),
        simulator_sdk: flag(value, "simulatorSdk"),
        watched_seconds: number(value, "watchedSeconds"),
        screenshot: js(value, "screenshot"),
        lines: js_strings(value, "lines"),
        note: js(value, "note"),
    }
}

/// A note stands behind the artifact, or last where its first words are about a simulator
/// export: such a note is added to a run already read.
pub(super) fn encode_device_run(r: &DeviceRunEvidence) -> Value {
    let late = r.note.as_ref().is_some_and(|note| {
        [
            "this was a simulator export built for this trial (",
            "a simulator export was asked of unity_build_player and not made: ",
            "a simulator export could not be made: ",
            "no simulator export could be asked for: ",
        ]
        .iter()
        .any(|said| note.units().starts_with(JsString::from(*said).units()))
    });
    let note = |now: bool| r.note.clone().filter(|_| now);
    Obj::new()
        .put("platform", r.platform.as_str())
        .put("artifactPath", r.artifact_path.clone())
        .opt("note", note(!late))
        .opt("target", r.target.clone())
        .opt("targetKind", r.target_kind.clone())
        .opt("screenshot", r.screenshot.clone())
        .opt("watchedSeconds", r.watched_seconds)
        .put("status", r.status.as_str())
        .put("detail", r.detail.clone())
        .opt("lines", r.lines.clone())
        .opt("simulatorSdk", r.simulator_sdk)
        .opt("chosenPlatform", r.chosen_platform)
        .opt("onSimulatorExport", r.on_simulator_export)
        .opt("note", note(late))
        .done()
}

pub(super) fn decode_visual(value: &Value) -> VisualAcceptance {
    VisualAcceptance {
        status: word(value, "status", VisualAcceptanceStatus::parse)
            .unwrap_or(VisualAcceptanceStatus::NotMeasured),
        detail: js(value, "detail").unwrap_or_default(),
        reason: word(value, "reason", VisualNotMeasuredReason::parse),
        frame_path: string(value, "framePath"),
        provider: string(value, "provider"),
        unresolved: flag(value, "unresolved"),
        bounces: number(value, "bounces"),
        frame_scan_truncated: flag(value, "frameScanTruncated"),
    }
}

pub(super) fn encode_visual(v: &VisualAcceptance) -> Value {
    Obj::new()
        .put("status", v.status.as_str())
        .opt("reason", v.reason.map(VisualNotMeasuredReason::as_str))
        .put("detail", v.detail.clone())
        .opt("unresolved", v.unresolved)
        .opt("framePath", v.frame_path.as_deref())
        .opt("provider", v.provider.as_deref())
        .opt("frameScanTruncated", v.frame_scan_truncated)
        .opt("bounces", v.bounces)
        .done()
}
