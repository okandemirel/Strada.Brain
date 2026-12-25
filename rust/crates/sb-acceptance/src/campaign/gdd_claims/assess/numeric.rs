//! Each claim held against the play-through evidence.

use sb_js::number::{number_to_string, to_fixed, to_number};
use sb_js::{JsError, JsString};

use super::super::clause::platform_of_claim;
use super::super::run_hints::boot_clause_asks_beyond_services;
use super::super::sessions::integer;
use super::super::{
    ClaimAssessment, ClaimKind, ClaimStatus, Comparator, NumericClaim, OutcomeRule, cut,
    finished_session_indices, sessions_shared_content, text, units,
};
use crate::campaign::gdd_platform::{GddPlatform, frame_rate_answers_platform};
use crate::campaign::types::{PlaythroughEvidence, PlaythroughPerf};

/// How far a measured duration may sit from an EXACT one and still be met.
pub const EXACT_DURATION_TOLERANCE: f64 = 0.1;

/// unity_playthrough's per-run session cap (MAX_SESSIONS_PER_RUN in Strada.MCP).
pub const PLAYED_SESSIONS_PER_RUN: f64 = 12.0;

/// The GDD's platform, the target the player was built for, and what the run could reach.
#[derive(Clone, Debug, Default)]
pub struct AssessOptions {
    pub platform: Option<GddPlatform>,
    pub built_target: Option<JsString>,
    /// Whether the DOCUMENT requires a session to end in a win or a lose state.
    pub outcome_required: Option<bool>,
    /// How many sessions ONE RUN was able to ask for.
    pub sessions_per_run: Option<f64>,
    /// Sessions already played to an outcome IN EARLIER RUNS on this same artifact.
    pub verified_sessions: Option<Vec<f64>>,
}

/// Wording that makes a minimum duration a rule of the game, not a pace.
pub fn is_mandatory_floor(text: &[u16]) -> Result<bool, JsError> {
    // …unless the sentence denies it: "with no mandatory timer".
    if re!(
        r"\b(?:no|not|never|without|skippable)\b[^.\n]{0,24}\b(?:unskippable|mandatory|minimum|timer|must last)\b",
        "i"
    )
    .test_u(text)?
    {
        return Ok(false);
    }
    re!(
        r"\b(?:unskippable|mandatory|must last|at least|no shorter than|minimum(?:\s+(?:of|duration|length))?|timer)\b",
        "i"
    )
    .test_u(text)
}

fn name_of_medium(medium: Option<&JsString>) -> JsString {
    match medium {
        Some(m) if *m == "editor-playmode-batch" => "editor play mode, batch".into(),
        Some(other) => other.clone(),
        None => JsString::new(),
    }
}

const NO_RUN: &str =
    "no play-through of this build was observed (unity_playthrough leaves the timing)";

/// `Number(n.toFixed(digits))`.
fn rounded(n: f64, digits: u32) -> Result<f64, JsError> {
    Ok(to_number(&to_fixed(n, digits)?))
}

/// `Math.max` and `Math.min`, which give NaN for a NaN.
fn extreme(values: impl Iterator<Item = f64>, start: f64, pick: fn(f64, f64) -> f64) -> f64 {
    values.fold(start, |a, b| {
        if a.is_nan() || b.is_nan() {
            f64::NAN
        } else {
            pick(a, b)
        }
    })
}

struct Judge<'a> {
    opts: Option<&'a AssessOptions>,
    outcome_required: bool,
    sessions_per_run: f64,
    player: Option<&'a PlaythroughEvidence>,
    perf: Option<&'a PlaythroughPerf>,
    player_perf: Option<&'a PlaythroughPerf>,
    boot_from: Option<&'a PlaythroughPerf>,
    boot_medium: JsString,
    timed_run: Option<&'a PlaythroughEvidence>,
    timed_medium: JsString,
    counted_run: Option<&'a PlaythroughEvidence>,
}

fn same(a: Option<&PlaythroughEvidence>, b: Option<&PlaythroughEvidence>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => std::ptr::eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn verdict(
    claim: &NumericClaim,
    status: ClaimStatus,
    measured: Option<f64>,
    note: JsString,
    blocking: bool,
) -> ClaimAssessment {
    ClaimAssessment {
        claim: claim.clone(),
        status,
        measured,
        note,
        blocking,
    }
}

fn unmeasured(claim: &NumericClaim, note: &str) -> ClaimAssessment {
    verdict(claim, ClaimStatus::Unmeasured, None, note.into(), false)
}

fn met_or_not(met: bool) -> ClaimStatus {
    if met {
        ClaimStatus::Met
    } else {
        ClaimStatus::NotMet
    }
}

/// `"a handheld"` or the targets, then the document's sentence.
fn scope_words(scope: &GddPlatform) -> Vec<u16> {
    let mut out = if scope.targets.is_empty() {
        units("a handheld")
    } else {
        units(
            &scope
                .targets
                .iter()
                .map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join("/"),
        )
    };
    if let Some(evidence) = scope.evidence.as_ref().filter(|e| !e.is_empty()) {
        out.extend(units(r#" (""#));
        out.extend_from_slice(cut(evidence.units(), 0, 80));
        out.extend(units(r#"")"#));
    }
    out
}

impl Judge<'_> {
    fn built_target(&self) -> Option<String> {
        let target = self.opts.and_then(|o| o.built_target.as_ref());
        target.map(JsString::to_string_lossy)
    }

    /// A CLAUSE THAT NAMES ITS OWN PLATFORM is about that platform, whatever it measures.
    fn wrong_platform(
        &self,
        claim_text: &[u16],
        from_player: bool,
    ) -> Result<Option<GddPlatform>, JsError> {
        let Some(opts) = self.opts else {
            return Ok(None);
        };
        let named = platform_of_claim(claim_text)?;
        let Some(scope) = named.clone().or_else(|| opts.platform.clone()) else {
            return Ok(None);
        };
        // THE EDITOR IS NOT A PLATFORM.
        if !from_player {
            return Ok(named);
        }
        Ok(
            (!frame_rate_answers_platform(&scope, self.built_target().as_deref())?)
                .then_some(scope),
        )
    }

    fn built_for(&self) -> Vec<u16> {
        let target = self.opts.and_then(|o| o.built_target.as_ref());
        [
            units("a player built for "),
            target.map_or_else(|| units("the project's own target"), |t| t.units().to_vec()),
        ]
        .concat()
    }

    fn answer_it_there(&self, scope: &GddPlatform) -> Vec<u16> {
        [
            units("this requirement is for "),
            scope_words(scope),
            units(" — build for that target and play it there to answer this"),
        ]
        .concat()
    }

    fn fps(&self, claim: &NumericClaim) -> Result<ClaimAssessment, JsError> {
        // The built player answers the claim: real rendering, the frame rate a person sees.
        if let Some(pp) = self.player_perf.filter(|p| p.medium == "player")
            && let Some(avg) = pp.avg_fps
        {
            // A frame rate measured on the wrong device answers nothing.
            let scope = match self.opts {
                Some(o) => platform_of_claim(claim.text.units())?.or_else(|| o.platform.clone()),
                None => None,
            };
            if let Some(scope) = scope
                && !frame_rate_answers_platform(&scope, self.built_target().as_deref())?
            {
                let note = text(&[
                    &units(&format!("{} fps in ", to_fixed(avg, 1)?)),
                    &self.built_for(),
                    &units(", but this requirement is for "),
                    &scope_words(&scope),
                    &units(" — build for that target and play it there to answer this"),
                ]);
                return Ok(verdict(
                    claim,
                    ClaimStatus::Unmeasured,
                    Some(rounded(avg, 1)?),
                    note,
                    false,
                ));
            }
            // The comparator the document stated: a cap is met by staying under it.
            let met = if claim.comparator == Comparator::Max {
                avg <= claim.value
            } else {
                avg >= claim.value
            };
            let worst = match pp.worst_frame_ms {
                Some(ms) => format!(", worst frame {} ms", to_fixed(ms, 0)?),
                None => String::new(),
            };
            let note = format!(
                "{} fps average over {} frames in the built player (real rendering){worst}",
                to_fixed(avg, 1)?,
                number_to_string(pp.play_frames),
            );
            return Ok(verdict(
                claim,
                met_or_not(met),
                Some(rounded(avg, 1)?),
                note.into(),
                true,
            ));
        }
        let Some((perf, avg)) = self.perf.and_then(|p| Some((p, p.avg_fps?))) else {
            return Ok(unmeasured(
                claim,
                if self.perf.is_some() {
                    "the play-through recorded no frame timing"
                } else {
                    NO_RUN
                },
            ));
        };
        // The batch editor renders only at capture points, so its loop rate says nothing about
        // the player's frame rate in either direction.
        let worst = match perf.worst_frame_ms {
            Some(ms) => format!(" (worst frame {} ms)", to_fixed(ms, 0)?),
            None => String::new(),
        };
        let note = text(&[
            &units(&format!(
                "{} fps loop rate over {} frames in ",
                to_fixed(avg, 1)?,
                number_to_string(perf.play_frames)
            )),
            name_of_medium(Some(&perf.medium)).units(),
            &units(&format!(
                ", which renders only at capture points{worst} — no evidence about the player's frame rate; a measurement inside the built player is the next rung"
            )),
        ]);
        Ok(verdict(
            claim,
            ClaimStatus::Unmeasured,
            Some(rounded(avg, 1)?),
            note,
            false,
        ))
    }

    fn boot(&self, claim: &NumericClaim) -> Result<ClaimAssessment, JsError> {
        let Some((_, boot)) = self.boot_from.and_then(|p| Some((p, p.boot_seconds?))) else {
            return Ok(unmeasured(
                claim,
                if self.boot_from.is_some() {
                    "the bootstrapper never published its services, so boot time has no end"
                } else {
                    NO_RUN
                },
            ));
        };
        let from_player = self.player_perf.is_some_and(|p| p.boot_seconds.is_some());
        if let Some(elsewhere) = self.wrong_platform(claim.text.units(), from_player)? {
            let note = text(&[
                &units(&format!("{} s to boot ", to_fixed(boot, 1)?)),
                &self.built_for(),
                &units(", but "),
                &self.answer_it_there(&elsewhere),
            ]);
            return Ok(verdict(
                claim,
                ClaimStatus::Unmeasured,
                Some(rounded(boot, 2)?),
                note,
                false,
            ));
        }
        let measured = Some(rounded(boot, 2)?);
        let medium = self.boot_medium.units();
        let loaded = text(&[
            &units(&format!(
                "scene load → services in {} s (",
                to_fixed(boot, 1)?
            )),
            medium,
            &units(")"),
        ]);
        // OVER THE BUDGET IS OVER THE BUDGET.
        if boot > claim.value {
            return Ok(verdict(claim, ClaimStatus::NotMet, measured, loaded, true));
        }
        // …AND WITHIN IT IS ONLY WITHIN IT FOR WHAT WAS MEASURED.
        let claim_text = String::from_utf16_lossy(claim.text.units());
        if let Some(parts) =
            boot_clause_asks_beyond_services(&claim_text, &self.boot_medium.to_string_lossy())?
        {
            let note = text(&[
                &units(&format!(
                    "{} s from {} to the bootstrapper's services (",
                    to_fixed(boot, 1)?,
                    if self.boot_medium == "player" {
                        "launch"
                    } else {
                        "scene load"
                    },
                )),
                medium,
                &units(&format!(
                    "), within {} s — but the document asks about {parts}, which nothing here measures",
                    number_to_string(claim.value)
                )),
            ]);
            return Ok(verdict(
                claim,
                ClaimStatus::Unmeasured,
                measured,
                note,
                false,
            ));
        }
        Ok(verdict(claim, ClaimStatus::Met, measured, loaded, true))
    }

    fn session(&self, claim: &NumericClaim) -> Result<ClaimAssessment, JsError> {
        // THE SHIPPED ARTIFACT'S SESSIONS when it ran them.
        let Some(timed) = self.timed_run.filter(|t| t.found) else {
            return Ok(unmeasured(claim, NO_RUN));
        };
        let is_player = same(Some(timed), self.player);
        let timed_perf = if is_player {
            self.player_perf
        } else {
            self.perf
        };
        let outcome = timed
            .outcome
            .as_ref()
            .filter(|o| !o.is_empty() && **o != "None");
        let (Some(timed_perf), Some(true), Some(outcome)) = (timed_perf, timed.ok, outcome) else {
            return Ok(unmeasured(
                claim,
                "the session never reached an outcome, so its length is unknown",
            ));
        };
        if let Some(elsewhere) = self.wrong_platform(claim.text.units(), is_player)? {
            let note = text(&[
                &units("driven play measured in "),
                &self.built_for(),
                &units(", but "),
                &self.answer_it_there(&elsewhere),
            ]);
            return Ok(verdict(
                claim,
                ClaimStatus::Unmeasured,
                Some(rounded(timed_perf.play_seconds, 1)?),
                note,
                false,
            ));
        }
        // PER SESSION, when the run played more than one. A ZERO-SECOND SESSION IS A MEASUREMENT;
        // a session NOBODY TIMED stays unknown.
        let counted: Vec<_> = timed
            .sessions
            .iter()
            .flatten()
            .filter(|x| {
                let outcome = x.outcome.as_ref();
                !outcome.is_some_and(|o| *o == "None" || *o == "Refused")
            })
            .collect();
        let per_session: Vec<f64> = counted
            .iter()
            .filter_map(|x| x.seconds)
            .filter(|s| s.is_finite() && *s >= 0.0)
            .collect();
        let untimed = counted.len() - per_session.len();
        // AN EXACT DURATION is met within a stated tolerance.
        let holds = |seconds: f64| match claim.comparator {
            Comparator::Min => seconds >= claim.value,
            Comparator::Eq => {
                (seconds - claim.value).abs()
                    <= extreme(
                        [claim.value * EXACT_DURATION_TOLERANCE].into_iter(),
                        1.0,
                        f64::max,
                    )
            }
            Comparator::Max => seconds <= claim.value,
        };
        // A SESSION'S OWN CLOCK, whenever there is one.
        let met = if per_session.is_empty() {
            holds(timed_perf.play_seconds)
        } else {
            per_session.iter().all(|&s| holds(s))
        };
        let longest = extreme(per_session.iter().copied(), f64::NEG_INFINITY, f64::max);
        let measured = rounded(
            if per_session.is_empty() {
                timed_perf.play_seconds
            } else {
                longest
            },
            1,
        )?;
        let partly = if untimed > 0 {
            format!(
                " — {untimed} further session(s) carry no clock, so this covers only what was timed"
            )
        } else {
            String::new()
        };
        // A REQUIREMENT ABOUT EVERY SESSION IS NOT MET BY THE TIMED ONES.
        if untimed > 0 && met {
            let note = format!(
                "{} session(s) held the requirement{partly} — the untimed ones cannot be judged, so the game is not measured against this requirement yet",
                per_session.len()
            );
            return Ok(verdict(
                claim,
                ClaimStatus::Unmeasured,
                Some(measured),
                note.into(),
                false,
            ));
        }
        let note = if per_session.is_empty() {
            let session = timed
                .session
                .map_or_else(|| "?".to_owned(), number_to_string);
            text(&[
                &units(&format!("session {session} reached ")),
                outcome.units(),
                &units(&format!(
                    " after {} s of driven play (",
                    to_fixed(timed_perf.play_seconds, 1)?
                )),
                self.timed_medium.units(),
                &units(&format!("){partly}")),
            ])
        } else {
            let shortest = extreme(per_session.iter().copied(), f64::INFINITY, f64::min);
            text(&[
                &units(&format!(
                    "{} session(s) reached an outcome, each {}–{} s of driven play (",
                    per_session.len(),
                    to_fixed(shortest, 1)?,
                    to_fixed(longest, 1)?,
                )),
                self.timed_medium.units(),
                &units(&format!("){partly}")),
            ])
        };
        // A driven play-through is faster than a person's, so a range's floor is disclosed,
        // UNLESS the document makes it mandatory.
        let blocking =
            claim.comparator != Comparator::Min || is_mandatory_floor(claim.text.units())?;
        Ok(verdict(
            claim,
            met_or_not(met),
            Some(measured),
            note,
            blocking,
        ))
    }

    fn level_count(&self, claim: &NumericClaim) -> Result<ClaimAssessment, JsError> {
        // THE CATALOGUE THE SHIPPED ARTIFACT REPORTS when it ran.
        let Some(counted) = self.counted_run.filter(|c| c.found) else {
            return Ok(unmeasured(claim, NO_RUN));
        };
        let Some(session_count) = counted.session_count else {
            return Ok(unmeasured(
                claim,
                "the game registers no Strada.Core.Play.ISessionCatalog, so its sessions cannot be counted",
            ));
        };
        // THE COMPARATOR THE DOCUMENT STATED.
        let catalog_matches = match claim.comparator {
            Comparator::Min => session_count >= claim.value,
            Comparator::Max => session_count <= claim.value,
            Comparator::Eq => session_count == claim.value,
        };
        let played = counted.sessions.as_ref().map_or(0, Vec::len);
        // DISTINCT sessions that are catalog entries and DID something.
        let played_indices = finished_session_indices(
            Some(counted),
            OutcomeRule {
                outcome_required: Some(self.outcome_required),
            },
        );
        // THIS RUN, and every run before it on the same artifact.
        let mut across_runs: Vec<f64> = Vec::new();
        for &index in self
            .opts
            .and_then(|o| o.verified_sessions.as_ref())
            .into_iter()
            .flatten()
            .chain(&played_indices)
        {
            if integer(Some(index)).is_some() && index >= 1.0 && !across_runs.contains(&index) {
                across_runs.push(index);
            }
        }
        let finished = across_runs.len();
        let finished_this_run = played_indices.len();
        let played_verb = if self.outcome_required {
            "reached an outcome"
        } else {
            "were identified and played (the document states no win or lose condition)"
        };
        // THE CATALOGUE THE GAME SHIPS, not the number the document permits.
        let must_play = if catalog_matches {
            session_count
        } else {
            claim.value
        };
        let finished_n = finished as f64;
        let every_level_played = catalog_matches && finished_n >= must_play;
        // The waiver is for what ONE RUN cannot reach, and only when the run finished its share.
        let beyond_one_run = !every_level_played
            && must_play > self.sessions_per_run
            && finished_n >= self.sessions_per_run;
        // THE SAME CONTENT, PLAYED TWICE, IS NOT TWO LEVELS, but the fingerprint is not proof.
        if let Some(shared) = sessions_shared_content(counted.sessions.as_deref(), &played_indices)
            && every_level_played
        {
            let note = format!(
                "the game's session catalog reports {} and {finished} session(s) {}, but the runner saw the SAME content for session(s) {} — nothing here shows they are different levels",
                number_to_string(session_count),
                if self.outcome_required {
                    "reached an outcome"
                } else {
                    "were played"
                },
                shared
                    .indices
                    .iter()
                    .map(|&i| number_to_string(i))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            return Ok(verdict(
                claim,
                ClaimStatus::Unmeasured,
                Some(session_count),
                note.into(),
                false,
            ));
        }
        let across = if finished == finished_this_run {
            format!("{finished} of {played} played session(s) {played_verb}")
        } else {
            format!(
                "{finished} session(s) {played_verb} across runs ({finished_this_run} of {played} in this one)"
            )
        };
        let beyond = if beyond_one_run {
            format!(
                " (one run plays at most {}; {} of {} levels are NOT yet played to an outcome)",
                number_to_string(self.sessions_per_run),
                number_to_string(claim.value - finished_n.min(claim.value)),
                number_to_string(claim.value),
            )
        } else {
            String::new()
        };
        let note = format!(
            "the game's session catalog reports {}; {across}{beyond}",
            number_to_string(session_count)
        );
        // COVERAGE BEYOND ONE RUN IS A MISSING PROOF: what is still unplayed blocks.
        Ok(verdict(
            claim,
            met_or_not(every_level_played),
            Some(session_count),
            note.into(),
            true,
        ))
    }
}

/// Hold each claim against the play-through evidence. `player` is the play-through inside the built
/// player, when the campaign ran one.
pub fn assess_numeric_claims(
    claims: &[NumericClaim],
    playthrough: Option<&PlaythroughEvidence>,
    player: Option<&PlaythroughEvidence>,
    opts: Option<&AssessOptions>,
) -> Result<Vec<ClaimAssessment>, JsError> {
    // Default TRUE: a caller that does not read the document gets the stricter reading.
    let outcome_required = opts.and_then(|o| o.outcome_required) != Some(false);
    let cap = opts
        .and_then(|o| o.sessions_per_run)
        .unwrap_or(PLAYED_SESSIONS_PER_RUN);
    let sessions_per_run = extreme(
        [extreme(
            [cap].into_iter(),
            PLAYED_SESSIONS_PER_RUN,
            f64::min,
        )]
        .into_iter(),
        1.0,
        f64::max,
    );
    let perf = playthrough
        .filter(|p| p.found)
        .and_then(|p| p.perf.as_ref());
    let player_perf = player.filter(|p| p.found).and_then(|p| p.perf.as_ref());
    // THE SHIPPED ARTIFACT ANSWERS FIRST.
    let player_booted = player_perf.filter(|p| p.boot_seconds.is_some());
    let boot_from = player_booted.or(perf);
    let timed_run = match player {
        Some(p)
            if p.found
                && (p.perf.is_some() || p.sessions.as_ref().is_some_and(|s| !s.is_empty())) =>
        {
            player
        }
        _ => playthrough,
    };
    let timed_medium = if same(timed_run, player) {
        player_perf.map_or_else(|| "player".into(), |p| name_of_medium(Some(&p.medium)))
    } else {
        name_of_medium(perf.map(|p| &p.medium))
    };
    let counted_run = match player {
        Some(p) if p.found && p.session_count.is_some() => player,
        _ => playthrough,
    };
    let judge = Judge {
        opts,
        outcome_required,
        sessions_per_run,
        player,
        perf,
        player_perf,
        boot_from,
        boot_medium: name_of_medium(boot_from.map(|p| &p.medium)),
        timed_run,
        timed_medium,
        counted_run,
    };
    claims
        .iter()
        .map(|claim| match claim.kind {
            ClaimKind::Fps => judge.fps(claim),
            ClaimKind::BootSeconds => judge.boot(claim),
            ClaimKind::SessionSeconds => judge.session(claim),
            // NOBODY RECORDS IT YET. Named, never waived by silence, and not blocking.
            ClaimKind::LevelLoadSeconds => Ok(unmeasured(
                claim,
                "no producer records when a level becomes interactive — Strada.Core must emit a level-ready checkpoint (level-request → level-interactive) for unity_playthrough to report it",
            )),
            ClaimKind::LevelCount => judge.level_count(claim),
        })
        .collect()
}
