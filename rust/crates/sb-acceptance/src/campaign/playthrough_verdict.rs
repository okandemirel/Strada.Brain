//! `campaign/playthrough-verdict.ts`: the play-through verdict, read back from the project. It
//! refuses a verdict older than the sprint and turns it into the sentences the delivery gate and
//! the delivery report use. The clock is passed in.

use std::fs;
use std::path::Path;

use sha2::{Digest, Sha256};

use sb_js::json::{Value, parse};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsString, path};

use super::file_freshness::written_before;
use super::playthrough_scenarios::encode_scenarios;
use super::scope::{cat, join, trimmed};
use super::types::{
    PlaythroughEvidence, PlaythroughFrames, PlaythroughPerf, PlaythroughSession, RuntimeSceneDump,
};

pub use super::playthrough_scenarios::{
    ScenarioEvidenceOnDisk, ScenarioPlaythroughEvidence, describe_playthrough_scenarios,
    is_requirement_shown_by_playthrough, parse_playthrough_scenarios, scenarios_for_requirement,
};

/// `join("Recordings", "playthrough", "playthrough-verdict.json")`.
pub const PLAYTHROUGH_VERDICT_REL: &str = if cfg!(windows) {
    r"Recordings\playthrough\playthrough-verdict.json"
} else {
    "Recordings/playthrough/playthrough-verdict.json"
};
/// The same verdict shape, written after playing inside the built player.
pub const PLAYER_PLAYTHROUGH_VERDICT_REL: &str = if cfg!(windows) {
    r"Recordings\player-playthrough\playthrough-verdict.json"
} else {
    "Recordings/player-playthrough/playthrough-verdict.json"
};

/// The runner may be another machine whose clock is minutes off the coordinator's.
pub const VERDICT_CLOCK_SKEW_MS: f64 = 5.0 * 60_000.0;

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(unix)]
fn mtime_ms(meta: &fs::Metadata) -> f64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime() as f64 * 1000.0 + meta.mtime_nsec() as f64 / 1e6
}

#[cfg(not(unix))]
fn mtime_ms(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| {
            d.as_secs() as f64 * 1e3 + f64::from(d.subsec_nanos()) / 1e6
        })
}

fn not_found(stale: bool, unreadable: bool) -> ScenarioPlaythroughEvidence {
    ScenarioPlaythroughEvidence {
        evidence: PlaythroughEvidence {
            stale: stale.then_some(true),
            unreadable: unreadable.then_some(true),
            ..PlaythroughEvidence::default()
        },
        scenarios: None,
    }
}

fn get<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    value.and_then(|v| v.get(key))
}

fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_number).filter(|n| n.is_finite())
}

/// A string that is not empty.
fn text(value: Option<&Value>) -> Option<JsString> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .cloned()
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// The verdict for THIS sprint: found only when the file exists, parses, and was written at or
/// after `since_ms`. An older file is reported as stale.
pub fn read_playthrough_verdict(
    project_root: &str,
    since_ms: f64,
    rel: &str,
    expect_run_id: Option<&str>,
    now_ms: f64,
) -> ScenarioPlaythroughEvidence {
    let file = path::join(&[project_root, rel]);
    let Ok(meta) = fs::metadata(&file) else {
        return not_found(false, false);
    };
    if written_before(mtime_ms(&meta), since_ms) {
        return not_found(true, false);
    }
    // ONE READ: the bytes parsed here are the bytes the receipt is held against.
    let Ok(bytes) = fs::read(&file) else {
        return not_found(false, true);
    };
    let bytes = String::from_utf8_lossy(&bytes).into_owned();
    let bytes_sha256 = sha256_hex(bytes.as_bytes());
    let parsed = match parse(&bytes) {
        Ok(v @ Value::Object(_)) => v,
        _ => return not_found(false, true),
    };
    // THE WRITER'S OWN STAMP, not only the file's mtime.
    let stamped_at = parsed
        .get("measuredAt")
        .and_then(Value::as_str)
        .filter(|s| !trimmed(s).is_empty())
        .map(|s| sb_js::date::parse(&s.to_string_lossy()))
        .filter(|ms| ms.is_finite());
    if stamped_at.is_some_and(|at| {
        at + VERDICT_CLOCK_SKEW_MS < since_ms || at > now_ms + VERDICT_CLOCK_SKEW_MS
    }) {
        return not_found(true, false);
    }
    // A verdict from another attempt is compared only when both sides carry an id.
    let stamped_run_id = parsed
        .get("runId")
        .and_then(Value::as_str)
        .map(trimmed)
        .unwrap_or_default();
    if let Some(expected) = expect_run_id.filter(|e| !e.is_empty())
        && !stamped_run_id.is_empty()
        && stamped_run_id != expected
    {
        return not_found(true, false);
    }
    let part = |key: &str| {
        parsed
            .get(key)
            .filter(|v| !matches!(v, Value::Null | Value::Undefined))
    };
    let record = part("record");
    let frames = part("frames");
    let perf = part("perf");
    let whole = |v: Option<&Value>| {
        v.and_then(Value::as_number)
            .is_some_and(|n| n.is_finite() && n.fract() == 0.0 && n > 0.0)
    };
    let word = |key: &str, word: &str| text(get(record, key)).is_some_and(|s| s == word);
    let actions_taken = whole(get(record, "actions"));
    let frames_captured = whole(get(frames, "count"));
    let refused = record.is_some()
        && (get(record, "startAccepted") == Some(&Value::Bool(false))
            || word("outcome", "Refused")
            || text(get(record, "missing")).is_some());
    let evidenced = actions_taken && frames_captured && !refused;
    let mut reasons: Vec<JsString> = parsed
        .get("reasons")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .take(8)
        .cloned()
        .collect();
    let claims_ok = parsed.get("ok") == Some(&Value::Bool(true));
    if claims_ok && !evidenced {
        reasons.push(
            if refused {
                "the verdict claims ok but the game refused to start the session"
            } else if !actions_taken {
                "the verdict claims ok but the driver took no action"
            } else {
                "the verdict claims ok but records no captured frame"
            }
            .into(),
        );
    }
    let verdict_path: &str = &file;
    let artifact_exists = |relative: &JsString, expected: Option<&JsString>| {
        artifact_is_present(project_root, relative, expected, verdict_path)
    };
    let disk = ScenarioEvidenceOnDisk {
        frames_on_disk: count_captured_frames(&path::dirname(&file)),
        artifact_exists: Some(&artifact_exists),
    };
    let scenarios =
        parse_playthrough_scenarios(get(record, "scenarios"), get(frames, "count"), &disk);
    let mut out = PlaythroughEvidence {
        found: true,
        bytes_sha256: Some(bytes_sha256),
        ok: Some(claims_ok && evidenced),
        reasons: Some(reasons),
        scenarios: Some(encode_scenarios(&scenarios)),
        measured_at: text(parsed.get("measuredAt")),
        ..PlaythroughEvidence::default()
    };
    if truthy(record) {
        out.outcome = text(get(record, "outcome"));
        out.auto_started = Some(get(record, "autoStarted") == Some(&Value::Bool(true)));
        out.actions = num(get(record, "actions"));
        out.session = num(get(record, "session"));
        out.scene = text(get(record, "scene"));
        out.missing = text(get(record, "missing"));
        out.session_count = get(record, "sessionCount")
            .and_then(Value::as_number)
            .filter(|&n| n >= 0.0);
        out.runtime = get(record, "runtime")
            .filter(|r| matches!(r, Value::Object(_) | Value::Array(_)))
            .map(parse_runtime);
        out.sessions = get(record, "sessions")
            .and_then(Value::as_array)
            .filter(|s| !s.is_empty())
            .map(|sessions| sessions.iter().take(24).map(parse_session).collect());
    }
    if truthy(frames) {
        out.frames = Some(PlaythroughFrames {
            count: num(get(frames, "count")).unwrap_or(0.0),
            flat: num(get(frames, "flat")).unwrap_or(0.0),
            max_motion_share: num(get(frames, "maxMotionShare")).unwrap_or(0.0),
        });
    }
    if truthy(perf) {
        out.perf = Some(PlaythroughPerf {
            medium: text(get(perf, "medium")).unwrap_or_else(|| "unknown".into()),
            boot_seconds: num(get(perf, "bootSeconds")),
            play_seconds: num(get(perf, "playSeconds")).unwrap_or(0.0),
            play_frames: num(get(perf, "playFrames")).unwrap_or(0.0),
            avg_fps: num(get(perf, "avgFps")),
            worst_frame_ms: num(get(perf, "worstFrameMs")),
        });
    }
    ScenarioPlaythroughEvidence {
        evidence: out,
        scenarios: Some(scenarios),
    }
}

fn parse_session(session: &Value) -> PlaythroughSession {
    let at = |key: &str| session.get(key);
    let flag = |key: &str| at(key).and_then(Value::as_bool);
    PlaythroughSession {
        index: num(at("index")),
        outcome: Some(if at("startAccepted") == Some(&Value::Bool(false)) {
            "Refused".into()
        } else {
            text(at("outcome")).unwrap_or_else(|| "None".into())
        }),
        actions: num(at("actions")),
        reached_outcome: flag("reachedOutcome"),
        identity_verified: flag("identityVerified"),
        requested_index: num(at("requestedIndex")),
        identity_source: text(at("identitySource")),
        // A negative index is "nothing observed it", zero is "no session is running".
        observed_index: num(at("observedIndex")).filter(|&n| n >= 0.0),
        content_fingerprint: text(at("contentFingerprint")),
        seconds: num(at("seconds")),
    }
}

fn parse_runtime(runtime: &Value) -> RuntimeSceneDump {
    let n = |key: &str| num(runtime.get(key)).unwrap_or(0.0);
    let names = |key: &str| -> Vec<JsString> {
        runtime
            .get(key)
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_str)
            .take(40)
            .cloned()
            .collect()
    };
    RuntimeSceneDump {
        renderers: n("renderers"),
        world_renderers: n("worldRenderers"),
        sprite_renderers: n("spriteRenderers"),
        mesh_renderers: n("meshRenderers"),
        canvases: n("canvases"),
        particle_systems: n("particleSystems"),
        audio_sources: n("audioSources"),
        audio_playing: n("audioPlaying"),
        sprites: names("sprites"),
        meshes: names("meshes"),
        primitive_meshes: n("primitiveMeshes"),
    }
}

fn is_capture_name(name: &str) -> bool {
    re!(r"^frame_.*\.(png|jpg|jpeg)$", "i")
        .test(name)
        .unwrap_or(false)
}

/// Regular files named as captures beside a verdict; an unreadable folder is "not inspected".
fn count_captured_frames(dir: &str) -> Option<f64> {
    let mut count = 0usize;
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_file()
            && is_capture_name(&entry.file_name().to_string_lossy())
        {
            count += 1;
        }
    }
    Some(count as f64)
}

/// The two path questions the save-artifact rule asks, with the platform's own rules.
#[derive(Clone, Copy)]
pub struct PathRules {
    pub is_absolute: fn(&str) -> bool,
    pub relative: fn(&str, &str) -> String,
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn posix_relative(from: &str, to: &str) -> String {
    path::posix::relative(from, to, cwd)
}

fn win32_relative(from: &str, to: &str) -> String {
    path::win32::relative(from, to, cwd)
}

pub const POSIX_RULES: PathRules = PathRules {
    is_absolute: path::posix::is_absolute,
    relative: posix_relative,
};

pub const WIN32_RULES: PathRules = PathRules {
    is_absolute: path::win32::is_absolute,
    relative: win32_relative,
};

/// `rules` of the machine the process runs on.
pub const HOST_RULES: PathRules = if cfg!(windows) {
    WIN32_RULES
} else {
    POSIX_RULES
};

/// Path segments, with either separator.
fn split_segments(value: &str) -> Vec<&str> {
    // `split(/[\\/]+/)`: a run of separators is one, an empty first or last part stays.
    let parts: Vec<&str> = value.split(['\\', '/']).collect();
    let last = parts.len().saturating_sub(1);
    parts
        .into_iter()
        .enumerate()
        .filter(|(i, p)| !p.is_empty() || *i == 0 || *i == last)
        .map(|(_, p)| p)
        .collect()
}

/// Is this a path the producer may name: relative, non-empty, and climbing nowhere?
pub fn is_project_scoped_relative_path(relative: &str, rules: &PathRules) -> bool {
    if sb_js::trim(relative).is_empty() || (rules.is_absolute)(relative) {
        return false;
    }
    !split_segments(relative).contains(&"..")
}

/// Does an already-resolved `candidate` sit strictly under `root`?
pub fn is_inside_root(root: &str, candidate: &str, rules: &PathRules) -> bool {
    let step = (rules.relative)(root, candidate);
    if step.is_empty() || (rules.is_absolute)(&step) {
        return false;
    }
    split_segments(&step).first() != Some(&"..")
}

fn real(path: impl AsRef<Path>) -> Option<String> {
    sb_log::node_fs::realpath_js(&path.as_ref().to_string_lossy()).ok()
}

/// A regular file, not a link, canonically inside the project, never the verdict or another
/// capture, whose bytes hash to the `savedStateHash` the row claims.
fn artifact_is_present(
    project_root: &str,
    relative: &JsString,
    expected_sha256: Option<&JsString>,
    verdict_path: &str,
) -> bool {
    let relative = relative.to_string_lossy();
    if !is_project_scoped_relative_path(&relative, &HOST_RULES) {
        return false;
    }
    let Some(expected) = expected_sha256.and_then(JsString::to_utf8) else {
        return false;
    };
    if sb_js::len16(&expected) != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let present = || -> Option<bool> {
        let target = path::join(&[project_root, &relative]);
        if !fs::symlink_metadata(&target).ok()?.is_file() {
            return Some(false);
        }
        // The verdict cannot be its own evidence, and neither can a capture.
        let real_target = real(&target)?;
        if real_target == real(verdict_path)? || is_capture_name(path::basename(&target)) {
            return Some(false);
        }
        if !is_inside_root(&real(project_root)?, &real_target, &HOST_RULES) {
            return Some(false);
        }
        Some(sha256_hex(&fs::read(&target).ok()?) == expected.to_ascii_lowercase())
    };
    present().unwrap_or(false)
}

/// Existing play result, followed by the named scenario measurements.
pub fn describe_playthrough(e: Option<&ScenarioPlaythroughEvidence>) -> JsString {
    cat!(
        describe_playthrough_session(e.map(|e| &e.evidence)),
        "\n",
        describe_playthrough_scenarios(e)
    )
}

fn describe_playthrough_session(e: Option<&PlaythroughEvidence>) -> JsString {
    let Some(e) = e.filter(|e| e.found) else {
        return if e.and_then(|e| e.stale) == Some(true) {
            "play-through: the only verdict on disk predates this sprint — the game as delivered \
             was never played"
        } else if e.and_then(|e| e.unreadable) == Some(true) {
            "play-through: the verdict file is unreadable — the game as delivered was never judged"
        } else {
            "play-through: NOT observed — nobody played the game as delivered (unity_playthrough \
             never ran)"
        }
        .into();
    };
    let truthy = |v: &Option<JsString>| v.as_ref().filter(|s| !s.is_empty()).cloned();
    let shown = |v: Option<f64>, or: &str| v.map_or_else(|| or.to_owned(), number_to_string);
    let location = truthy(&e.scene).map_or_else(JsString::new, |s| cat!(" in ", s));
    let frames = e.frames.as_ref().map_or_else(String::new, |f| {
        format!(
            "; {} frames, {} flat, max motion {}%",
            number_to_string(f.count),
            number_to_string(f.flat),
            to_fixed(f.max_motion_share * 100.0, 1).unwrap_or_default()
        )
    });
    let start = if e.auto_started == Some(false) && truthy(&e.missing).is_none() {
        "; the game does NOT start play by itself after boot (the driver's StartSession was \
         called)"
    } else {
        ""
    };
    let perf = e
        .perf
        .as_ref()
        .map_or_else(JsString::new, |p| cat!("; ", describe_perf(p)));
    let catalog = match e.session_count {
        Some(n) => format!("; catalog {} session(s)", number_to_string(n)),
        None => "; no session catalog (level count not measurable)".to_owned(),
    };
    let sessions = e.sessions.as_deref().unwrap_or_default();
    let played = if sessions.len() > 1 {
        let each: Vec<JsString> = sessions
            .iter()
            .map(|s| {
                cat!(
                    "#",
                    shown(s.index, "undefined"),
                    " ",
                    s.outcome.clone().unwrap_or_else(|| "undefined".into()),
                    " in ",
                    shown(s.actions, "undefined")
                )
            })
            .collect();
        cat!(
            "; played ",
            sessions.len().to_string(),
            ": ",
            join(&each, ", ")
        )
    } else {
        JsString::new()
    };
    let by = |source: &str| {
        let source = JsString::from(source);
        sessions
            .iter()
            .filter(|s| s.identity_source.as_ref() == Some(&source))
            .count()
    };
    let (accepted, named) = (by("start-acceptance"), by("active-session"));
    let identity = if accepted > 0 {
        format!(
            "; identity: {named} session(s) named by the game, {accepted} on the driver's \
             acceptance alone (the game registers no Strada.Core.Play.IActiveSession)"
        )
    } else {
        String::new()
    };
    if e.ok == Some(true) {
        let outcome = e.outcome.clone().unwrap_or_else(|| "an outcome".into());
        let allowance = e
            .allowance_note
            .as_ref()
            .map_or_else(String::new, |n| format!(" ({n})"));
        return cat!(
            "play-through OK",
            location,
            ": session ",
            shown(e.session, "?"),
            " played to ",
            outcome,
            " in ",
            shown(e.actions, "?"),
            " actions",
            played,
            identity,
            frames,
            start,
            perf,
            catalog,
            allowance
        );
    }
    cat!(
        "play-through FAILED",
        location,
        ": ",
        why_failed(e),
        played,
        identity,
        frames,
        start,
        perf,
        catalog
    )
}

fn why_failed(e: &PlaythroughEvidence) -> JsString {
    match e.reasons.as_deref() {
        Some(reasons) if !reasons.is_empty() => join(reasons, "; "),
        _ => "no reason recorded".into(),
    }
}

/// The timing, with its medium: a frame rate from the batch editor is a floor, not the player's.
pub fn describe_perf(p: &PlaythroughPerf) -> JsString {
    let fixed = |n: f64, digits| to_fixed(n, digits).unwrap_or_default();
    let mut parts = Vec::new();
    if let Some(boot) = p.boot_seconds {
        parts.push(format!("boot {} s", fixed(boot, 1)));
    }
    if let Some(fps) = p.avg_fps {
        parts.push(format!(
            "{} fps average over {} frames",
            fixed(fps, 1),
            number_to_string(p.play_frames)
        ));
    }
    if let Some(worst) = p.worst_frame_ms {
        parts.push(format!("worst frame {} ms", fixed(worst, 0)));
    }
    let medium = if p.medium == "editor-playmode-batch" {
        "editor play mode, batch — not the shipped player".into()
    } else if p.medium == "player" {
        "built player, real rendering".into()
    } else {
        p.medium.clone()
    };
    let measured = if parts.is_empty() {
        "nothing recorded".to_owned()
    } else {
        parts.join(", ")
    };
    cat!("timing (", medium, "): ", measured)
}

/// What the final sprint is told when its play-through proof is missing or failed.
pub fn playthrough_directive(e: Option<&ScenarioPlaythroughEvidence>) -> JsString {
    let why = match e {
        Some(found) if found.found => cat!("the last play-through FAILED: ", why_failed(found)),
        _ if e.and_then(|e| e.stale) == Some(true) => {
            "the only play-through verdict on disk is from BEFORE this sprint began".into()
        }
        _ => "no play-through of the game as it now stands was observed".into(),
    };
    cat!(
        "PLAY-THROUGH REQUIRED: ",
        why,
        ". Run unity_playthrough (it boots the entry scene, resolves the game's \
         Strada.Core.Play.IPlaythroughDriver, starts a session, acts until it ends and judges the \
         frames; register a Strada.Core.Play.ISessionCatalog too and pass sessions: \"all\" so \
         every level is played and counted) and fix whatever it names until its verdict is ok — \
         no registered driver, a session that never ends, a screen that never changes, or a driver \
         that refuses to start is not a delivered game. Its verdict, not your description of the \
         game, is the proof.\n",
        describe_playthrough_scenarios(e)
    )
}
