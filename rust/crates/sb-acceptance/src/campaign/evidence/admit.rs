//! Admitting a record against the ticket that was issued (`campaign/producer-evidence.ts`).

use sb_js::JsString;
use sb_js::number::number_to_string;
use sha2::{Digest, Sha256};

use super::parse::{is_safe_count, is_sha256, parse_producer_evidence};
use super::types::{
    AskedMedium, EvidenceDecision, EvidenceMedium, EvidenceRefusal, EvidenceTicket,
    ExecutionObservation, IdentitySource, MAX_SESSIONS_PER_RUN, ProducerEvidence, ReceiveOptions,
    RequestedSessions, SessionObservation,
};

/// A run id nothing but the coordinator can guess; `random_uuid` is `crypto.randomUUID`.
pub fn issue_run_id(random_uuid: impl FnOnce() -> String) -> String {
    random_uuid()
}

/// The bytes' own identity, so a second delivery of the same record is idempotent.
pub fn record_sha256(bytes: &str) -> String {
    Sha256::digest(bytes.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Receive a producer's bytes against the ticket that was issued: parse, validate and hash the
/// same bytes in one operation.
pub fn receive_evidence(
    ticket: Option<&EvidenceTicket>,
    bytes: Option<&str>,
    transport: &ExecutionObservation,
    opts: &ReceiveOptions,
) -> EvidenceDecision {
    let parsed = match parse_producer_evidence(bytes) {
        Ok(parsed) => parsed,
        Err(refusal) => {
            return EvidenceDecision::Refused {
                refusal,
                detail: "the producer's record was not usable".into(),
            };
        }
    };
    match admit_evidence(ticket, &parsed, transport, opts) {
        Ok(()) => EvidenceDecision::Admitted {
            record_sha256: record_sha256(bytes.unwrap_or_default()),
            record: Box::new(parsed),
        },
        Err((refusal, detail)) => EvidenceDecision::Refused { refusal, detail },
    }
}

type Refused = (EvidenceRefusal, JsString);

fn refuse(refusal: EvidenceRefusal, detail: impl Into<JsString>) -> Result<(), Refused> {
    Err((refusal, detail.into()))
}

/// The pieces of a template literal whose values may hold lone surrogates.
fn join(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn is_digest(value: Option<&JsString>) -> bool {
    value
        .and_then(JsString::to_utf8)
        .is_some_and(|v| is_sha256(&v))
}

fn reported(observed: f64) -> String {
    if observed == 0.0 {
        "no session running".to_owned()
    } else {
        number_to_string(observed)
    }
}

fn admit_evidence(
    ticket: Option<&EvidenceTicket>,
    record: &ProducerEvidence,
    transport: &ExecutionObservation,
    opts: &ReceiveOptions,
) -> Result<(), Refused> {
    use EvidenceRefusal as R;
    let Some(ticket) = ticket else {
        return Err((
            R::RunUnknown,
            join(&[
                &units("no ticket was issued for run "),
                record.run_id.units(),
            ]),
        ));
    };
    let b = &ticket.binding;
    if record.run_id != JsString::from(b.run_id.as_str()) {
        return Err((
            R::RunUnknown,
            join(&[
                &units("the record names run "),
                record.run_id.units(),
                &units(&format!(", not {}", b.run_id)),
            ]),
        ));
    }
    if record.kind != b.kind {
        return refuse(
            R::KindMismatch,
            format!(
                "asked for {}, got {}",
                b.kind.as_str(),
                record.kind.as_str()
            )
            .as_str(),
        );
    }
    let asked: &[EvidenceMedium] = match &b.medium {
        AskedMedium::One(medium) => std::slice::from_ref(medium),
        AskedMedium::AnyOf(media) => media,
    };
    if !asked.contains(&record.medium) {
        let names: Vec<&str> = asked.iter().map(|m| m.as_str()).collect();
        return refuse(
            R::MediumMismatch,
            format!(
                "asked for {}, got {}",
                names.join(" or "),
                record.medium.as_str()
            )
            .as_str(),
        );
    }
    // A binding the record does not answer is not a binding it met.
    if let Some(target) = &b.target {
        if record.target.as_ref() != Some(&JsString::from(target.as_str())) {
            let got = record.target.clone().unwrap_or_else(|| "no target".into());
            return Err((
                R::TargetMismatch,
                join(&[&units(&format!("asked for {target}, got ")), got.units()]),
            ));
        }
    }
    if b.dirty || opts.dirty_now == Some(true) {
        return refuse(R::SourceDirty, "the project had uncommitted build inputs");
    }
    if opts.source_unknown == Some(true) {
        return refuse(
            R::RevisionMismatch,
            "the project's repository state could not be read, so nothing binds this run to a tree",
        );
    }
    if record.revision.as_ref() != Some(&JsString::from(b.revision.as_str())) {
        let named = record
            .revision
            .as_ref()
            .map_or_else(|| "no revision".into(), |r| r.slice(0, Some(8)));
        let of_ticket = JsString::from(b.revision.as_str()).slice(0, Some(8));
        return Err((
            R::RevisionMismatch,
            join(&[
                &units("the record names "),
                named.units(),
                &units(", the ticket "),
                of_ticket.units(),
            ]),
        ));
    }
    let (Some(revision_now), Some(_)) = (&opts.revision_now, opts.dirty_now) else {
        return refuse(
            R::RevisionMismatch,
            "the tree was not observed when the run ended",
        );
    };
    if *revision_now != b.revision {
        let moved = JsString::from(revision_now.as_str()).slice(0, Some(8));
        return Err((
            R::RevisionMismatch,
            join(&[
                &units("the project moved to "),
                moved.units(),
                &units(" during the run"),
            ]),
        ));
    }
    // A player run is about one artifact: the bytes that ran must be the bytes the build made.
    if matches!(
        record.medium,
        EvidenceMedium::Player
            | EvidenceMedium::Emulator
            | EvidenceMedium::Simulator
            | EvidenceMedium::Device
    ) {
        let Some(built) = b.artifact_sha256.as_deref().filter(|v| is_sha256(v)) else {
            return refuse(R::ArtifactMissing, "the ticket names no artifact digest");
        };
        if !is_digest(record.artifact_sha256.as_ref()) {
            return refuse(R::ArtifactMissing, "the record names no artifact digest");
        }
        let Some(measured) = opts.artifact_sha256.as_deref().filter(|v| is_sha256(v)) else {
            return refuse(R::ArtifactMissing, "nobody measured the artifact that ran");
        };
        if record.artifact_sha256 != Some(built.into()) || measured != built {
            return refuse(
                R::ArtifactMismatch,
                "the artifact that ran is not the artifact built",
            );
        }
    }
    if !transport.completed
        || transport.timed_out
        || !record.execution.completed
        || record.execution.timed_out
    {
        return refuse(
            R::ProcessIncomplete,
            "the producer's process did not run to a normal end",
        );
    }
    // The transport reports a code only when it read one; a code it did read must be zero.
    if let Some(code) = transport.exit_code.filter(|&c| c != 0.0) {
        return refuse(
            R::ProcessFailed,
            format!("the transport reported {}", number_to_string(code)).as_str(),
        );
    }
    let owns_process = match &b.owns_process {
        Some(media) => media.contains(&record.medium),
        None => b.process_owned != Some(false),
    };
    match record.execution.exit_code {
        None if owns_process => {
            return refuse(
                R::ProcessUnmeasured,
                "the producer owns a process and reported no exit code for it",
            );
        }
        Some(code) if code != 0.0 => {
            return refuse(
                R::ProcessFailed,
                format!("the producer reported {}", number_to_string(code)).as_str(),
            );
        }
        _ => {}
    }
    admit_sessions(ticket, record)
}

/// The sessions that were asked for, each identified, and every session the record carries.
fn admit_sessions(ticket: &EvidenceTicket, record: &ProducerEvidence) -> Result<(), Refused> {
    use EvidenceRefusal as R;
    let sessions: &[SessionObservation] = record.sessions.as_deref().unwrap_or_default();
    // Every session once, and inside the game.
    let mut seen: Vec<f64> = Vec::new();
    for s in sessions {
        let index = number_to_string(s.index);
        if seen.contains(&s.index) {
            return refuse(
                R::SessionMismatch,
                format!("the record carries session {index} more than once").as_str(),
            );
        }
        seen.push(s.index);
        if let Some(count) = record
            .session_count
            .filter(|&n| is_safe_count(n) && n > 0.0)
        {
            if s.index < 1.0 || s.index > count {
                return refuse(
                    R::SessionMismatch,
                    format!(
                        "the record carries session {index} of a game it says holds {}",
                        number_to_string(count)
                    )
                    .as_str(),
                );
            }
        }
    }
    for s in sessions {
        let index = number_to_string(s.index);
        if !s.identity_verified {
            return refuse(
                R::SessionUnverified,
                format!("the record carries session {index} with no identity the game confirmed")
                    .as_str(),
            );
        }
        if let Some(observed) = s.observed_index.filter(|&o| o != s.index) {
            return refuse(
                R::SessionMismatch,
                format!(
                    "the record says session {index} while the game reported {}",
                    reported(observed)
                )
                .as_str(),
            );
        }
        if s.requested_index != s.index {
            return refuse(
                R::SessionMismatch,
                format!(
                    "the record asked for session {} and played {index}",
                    number_to_string(s.requested_index)
                )
                .as_str(),
            );
        }
        if s.identity_source == Some(IdentitySource::Unverified) {
            return refuse(
                R::SessionUnverified,
                format!("session {index} says its identity is verified and unverified at once")
                    .as_str(),
            );
        }
        if s.identity_source == Some(IdentitySource::ActiveSession) && s.observed_index.is_none() {
            return refuse(
                R::SessionUnverified,
                format!("session {index} says the game named it and carries no observation")
                    .as_str(),
            );
        }
    }
    // "All" is resolved against the catalogue the producer itself reports.
    let wanted_sessions: Vec<f64> = match &ticket.requested_sessions {
        Some(RequestedSessions::All) => {
            let catalogue = record.session_count.filter(|&n| is_safe_count(n));
            if let Some(n) = catalogue.filter(|&n| n > MAX_SESSIONS_PER_RUN) {
                return refuse(
                    R::SessionMissing,
                    format!(
                        "the game holds {} sessions and one run plays at most {}: ask for them in \
                         batches and accumulate the receipts",
                        number_to_string(n),
                        number_to_string(MAX_SESSIONS_PER_RUN)
                    )
                    .as_str(),
                );
            }
            let Some(catalogue) = catalogue.filter(|&n| n >= 1.0) else {
                return refuse(
                    R::SessionMissing,
                    "every session was asked for and the record does not say how many the game \
                     holds",
                );
            };
            (1..=catalogue as u32).map(f64::from).collect()
        }
        Some(RequestedSessions::List(list)) => list.clone(),
        None => Vec::new(),
    };
    for wanted in wanted_sessions {
        let name = number_to_string(wanted);
        // One observation per requested session.
        let played: Vec<&SessionObservation> = sessions
            .iter()
            .filter(|s| s.requested_index == wanted)
            .collect();
        let one = match played.as_slice() {
            [] => {
                return refuse(
                    R::SessionMissing,
                    format!("session {name} was asked for and is not in the record").as_str(),
                );
            }
            [one] => *one,
            many => {
                return refuse(
                    R::SessionMismatch,
                    format!(
                        "session {name} has {} observations in one record",
                        many.len()
                    )
                    .as_str(),
                );
            }
        };
        if !one.identity_verified {
            return refuse(
                R::SessionUnverified,
                format!("session {name} could not be identified by the game").as_str(),
            );
        }
        if one.index != wanted {
            return refuse(
                R::SessionMismatch,
                format!(
                    "session {name} was asked for and the record played {}",
                    number_to_string(one.index)
                )
                .as_str(),
            );
        }
        if let Some(observed) = one.observed_index.filter(|&o| o != wanted) {
            return refuse(
                R::SessionMismatch,
                format!(
                    "session {name} was asked for and the game reported {}",
                    reported(observed)
                )
                .as_str(),
            );
        }
    }
    Ok(())
}
