//! Reading a producer's bytes (`campaign/producer-evidence.ts`).

use sb_js::json::{self, Value};
use sb_js::{JsString, trim_units};

use super::types::{
    EvidenceKind, EvidenceMedium, EvidenceRefusal, ExecutionObservation, IdentitySource,
    MAX_EVIDENCE_BYTES, MAX_SESSION_OBSERVATIONS, ProducerEvidence, SessionObservation,
};

/// A sha256 is 64 hexadecimal characters; an empty string is not a measurement.
pub fn is_sha256(v: &str) -> bool {
    let digit = |c: &u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
    <[u8; 64]>::try_from(v.as_bytes()).is_ok_and(|b| b.iter().all(digit))
}

fn integer(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0
}

pub(crate) fn is_safe_count(n: f64) -> bool {
    integer(n) && (0.0..1e9).contains(&n)
}

fn safe_count(v: Option<&Value>) -> Option<f64> {
    v?.as_number().filter(|&n| is_safe_count(n))
}

/// `typeof value === "string"` and equal to a member of the union.
fn member<T>(v: Option<&Value>, parse: fn(&str) -> Option<T>) -> Option<T> {
    parse(&v?.as_str()?.to_utf8()?)
}

fn session(raw: &Value) -> Option<SessionObservation> {
    let x = raw.as_object()?;
    let observed_index = match x.get("observedIndex") {
        None | Some(Value::Undefined) => None,
        given => Some(safe_count(given)?),
    };
    let requested_index = safe_count(x.get("requestedIndex"))?;
    let index = safe_count(x.get("index"))?;
    let identity_verified = x.get("identityVerified")?.as_bool()?;
    let actions = safe_count(x.get("actions"))?;
    let outcome = x.get("outcome")?.as_str()?.clone();
    let reached_outcome = x.get("reachedOutcome")?.as_bool()?;
    let seconds = x.get("seconds")?.as_number()?;
    if !(seconds.is_finite() && seconds >= 0.0) {
        return None;
    }
    let identity_source = match x.get("identitySource") {
        None | Some(Value::Undefined) => None,
        given => Some(member(given, IdentitySource::parse)?),
    };
    Some(SessionObservation {
        identity_source,
        requested_index,
        index,
        observed_index,
        identity_verified,
        actions,
        outcome,
        reached_outcome,
        seconds,
    })
}

/// Read a producer's bytes into a record, or say why they are not one.
pub fn parse_producer_evidence(
    bytes: Option<&JsString>,
) -> Result<ProducerEvidence, EvidenceRefusal> {
    use EvidenceRefusal::{
        EvidenceMissing, EvidenceSchemaInvalid as Invalid, EvidenceTooLarge,
        EvidenceVersionUnsupported,
    };
    let bytes = bytes
        .filter(|b| !trim_units(b.units()).is_empty())
        .ok_or(EvidenceMissing)?;
    // `Buffer.byteLength`: this limit is in UTF-8 bytes.
    #[allow(clippy::disallowed_methods)]
    let size = bytes.to_string_lossy().len();
    if size > MAX_EVIDENCE_BYTES {
        return Err(EvidenceTooLarge);
    }
    let parsed = json::parse_js(bytes).map_err(|_| Invalid)?;
    let r = parsed.as_object().ok_or(Invalid)?;
    if r.get("schemaVersion").and_then(Value::as_number) != Some(1.0) {
        return Err(EvidenceVersionUnsupported);
    }
    let run_id = r.get("runId").and_then(Value::as_str).ok_or(Invalid)?;
    if trim_units(run_id.units()).is_empty() || run_id.len() > 200 {
        return Err(Invalid);
    }
    let kind = member(r.get("kind"), EvidenceKind::parse).ok_or(Invalid)?;
    let medium = member(r.get("medium"), EvidenceMedium::parse).ok_or(Invalid)?;
    let exec = r
        .get("execution")
        .and_then(Value::as_object)
        .ok_or(Invalid)?;
    let completed = exec
        .get("completed")
        .and_then(Value::as_bool)
        .ok_or(Invalid)?;
    let timed_out = exec
        .get("timedOut")
        .and_then(Value::as_bool)
        .ok_or(Invalid)?;
    let exit_code = match exec.get("exitCode") {
        Some(Value::Null) => None,
        Some(Value::Number(n)) if integer(*n) => Some(*n),
        _ => return Err(Invalid),
    };
    let sessions = match r.get("sessions") {
        None | Some(Value::Undefined) => None,
        Some(Value::Array(raw)) if raw.len() <= MAX_SESSION_OBSERVATIONS => Some(
            raw.iter()
                .map(|x| session(x).ok_or(Invalid))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Some(_) => return Err(Invalid),
    };
    let text = |key: &str| -> Option<JsString> { r.get(key).and_then(Value::as_str).cloned() };
    Ok(ProducerEvidence {
        run_id: run_id.clone(),
        kind,
        medium,
        revision: text("revision"),
        target: text("target"),
        artifact_sha256: text("artifactSha256"),
        execution: ExecutionObservation {
            completed,
            exit_code,
            timed_out,
        },
        sessions,
        session_count: safe_count(r.get("sessionCount")),
        payload: r.get("payload").and_then(Value::as_object).cloned(),
    })
}
