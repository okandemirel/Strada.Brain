//! `campaign/gdd-claims.test.ts`: the GDD's numbers, read back and answered, or named as
//! unanswerable.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::gdd_claims::*;
use sb_acceptance::campaign::gdd_platform::gdd_platform;
use sb_acceptance::campaign::producer_evidence::{PLAY_RUN_BUDGET_MS, sessions_that_fit_one_run};
use sb_acceptance::campaign::types::{PlaythroughEvidence, PlaythroughPerf, PlaythroughSession};

const GDD: &str = "# Orchard Seasons
Hold 63 fps while the trees sway. The game must load in under 3 seconds from a cold start.
There are 12 levels in the first world. Each level lasts 30-90 seconds.
Frame rate is 63 FPS (again). The menu appears within 500 ms of launch.";

type Row = (&'static str, &'static str, f64);

fn read(text: &str) -> NumericClaims {
    extract_numeric_claims(text).unwrap()
}
fn claims(text: &str) -> Vec<NumericClaim> {
    read(text).claims
}
fn of_kind(text: &str, kind: ClaimKind) -> Vec<NumericClaim> {
    claims(text)
        .into_iter()
        .filter(|c| c.kind == kind)
        .collect()
}
fn kinds(text: &str) -> Vec<Row> {
    claims(text)
        .iter()
        .map(|c| (c.kind.as_str(), c.comparator.as_str(), c.value))
        .collect()
}
fn bounds(claims: &[NumericClaim]) -> Vec<(&'static str, f64)> {
    claims
        .iter()
        .map(|c| (c.comparator.as_str(), c.value))
        .collect()
}
fn values(claims: &[NumericClaim]) -> Vec<f64> {
    claims.iter().map(|c| c.value).collect()
}
fn counts(text: &str) -> Vec<f64> {
    values(&of_kind(text, ClaimKind::LevelCount))
}

fn session(index: f64, outcome: &str, actions: f64, seconds: f64) -> PlaythroughSession {
    PlaythroughSession {
        index: Some(index),
        outcome: Some(outcome.to_owned()),
        actions: Some(actions),
        seconds: Some(seconds),
        ..Default::default()
    }
}
/// `Array.from({ length: n }, …)` of won sessions numbered from `first`.
fn run_of(first: usize, n: usize, actions: f64, seconds: f64) -> Vec<PlaythroughSession> {
    (first..first + n)
        .map(|i| session(i as f64, "Won", actions, seconds))
        .collect()
}
fn at(indices: &[f64], actions: f64, seconds: f64) -> Vec<PlaythroughSession> {
    indices
        .iter()
        .map(|&i| session(i, "Won", actions, seconds))
        .collect()
}
fn perf(medium: &str, boot: f64, play: f64, frames: f64, avg: f64, worst: f64) -> PlaythroughPerf {
    PlaythroughPerf {
        medium: medium.to_owned(),
        boot_seconds: Some(boot),
        play_seconds: play,
        play_frames: frames,
        avg_fps: Some(avg),
        worst_frame_ms: Some(worst),
    }
}
/// A perf record that states no worst frame.
fn unworst(medium: &str, boot: f64, play: f64, frames: f64, avg: f64) -> PlaythroughPerf {
    PlaythroughPerf {
        worst_frame_ms: None,
        ..perf(medium, boot, play, frames, avg, 0.0)
    }
}
fn editor(boot: f64, play: f64) -> PlaythroughPerf {
    perf("editor-playmode-batch", boot, play, 600.0, 30.0, 40.0)
}

fn won(actions: f64) -> PlaythroughEvidence {
    PlaythroughEvidence {
        found: true,
        ok: Some(true),
        outcome: Some("Won".to_owned()),
        session: Some(1.0),
        actions: Some(actions),
        ..Default::default()
    }
}
/// The base verdict, changed by `over`. As a current producer emits it: every session says whether
/// its content was identified unless the test says otherwise.
fn evidence_with(over: impl FnOnce(&mut PlaythroughEvidence)) -> PlaythroughEvidence {
    let mut e = won(20.0);
    e.perf = Some(perf(
        "editor-playmode-batch",
        2.4,
        41.2,
        1030.0,
        25.0,
        180.0,
    ));
    over(&mut e);
    for s in e.sessions.iter_mut().flatten() {
        s.identity_verified.get_or_insert(true);
    }
    e
}
fn evidence() -> PlaythroughEvidence {
    evidence_with(|_| {})
}
fn with_perf(p: PlaythroughPerf) -> PlaythroughEvidence {
    evidence_with(|e| e.perf = Some(p))
}
fn catalog(count: f64, sessions: Vec<PlaythroughSession>) -> PlaythroughEvidence {
    evidence_with(|e| {
        e.session_count = Some(count);
        e.sessions = Some(sessions);
    })
}
/// An evidence that carries only a catalogue, as a direct call to the session reader takes it.
fn bare(count: f64, sessions: Vec<PlaythroughSession>) -> PlaythroughEvidence {
    PlaythroughEvidence {
        session_count: Some(count),
        sessions: Some(sessions),
        ..Default::default()
    }
}

fn assess(claims: &[NumericClaim], run: &PlaythroughEvidence) -> Vec<ClaimAssessment> {
    assess_numeric_claims(claims, Some(run), None, None).unwrap()
}
fn assess_player(
    claims: &[NumericClaim],
    run: &PlaythroughEvidence,
    player: &PlaythroughEvidence,
) -> Vec<ClaimAssessment> {
    assess_numeric_claims(claims, Some(run), Some(player), None).unwrap()
}
fn assess_built(
    claims: &[NumericClaim],
    run: &PlaythroughEvidence,
    player: Option<&PlaythroughEvidence>,
    gdd: &str,
    built: &str,
) -> Vec<ClaimAssessment> {
    let options = AssessOptions {
        platform: Some(gdd_platform(Some(gdd)).unwrap()),
        built_target: Some(built.to_owned()),
        ..Default::default()
    };
    assess_numeric_claims(claims, Some(run), player, Some(&options)).unwrap()
}
fn contract(required: bool) -> AssessOptions {
    AssessOptions {
        outcome_required: Some(required),
        ..Default::default()
    }
}

fn find(a: &[ClaimAssessment], kind: ClaimKind) -> &ClaimAssessment {
    a.iter().find(|x| x.claim.kind == kind).unwrap()
}
fn level(a: &[ClaimAssessment]) -> &ClaimAssessment {
    find(a, ClaimKind::LevelCount)
}
fn floor_of(a: &[ClaimAssessment]) -> &ClaimAssessment {
    a.iter()
        .find(|x| x.claim.comparator == Comparator::Min)
        .unwrap()
}
fn statuses(a: &[ClaimAssessment]) -> Vec<&'static str> {
    a.iter().map(|x| x.status.as_str()).collect()
}
fn note(a: &ClaimAssessment) -> String {
    a.note.to_string_lossy()
}
fn said(a: &ClaimAssessment) -> (&'static str, bool) {
    (a.status.as_str(), a.blocking)
}
fn refusal(a: &[ClaimAssessment]) -> Option<String> {
    claims_refusal(a).map(|s| s.to_string_lossy())
}
fn lines(a: &[ClaimAssessment], truncated: usize, others: &[f64]) -> Vec<String> {
    describe_claims(a, truncated, others)
        .iter()
        .map(|s| s.to_string_lossy())
        .collect()
}
fn quote(c: &NumericClaim) -> String {
    c.text.to_string_lossy()
}
fn finished(e: &PlaythroughEvidence) -> Vec<f64> {
    finished_session_indices(Some(e), OutcomeRule::default())
}
fn requires_outcome(text: &str) -> bool {
    document_requires_an_outcome(Some(text)).unwrap()
}
fn allowance(text: &str) -> Option<f64> {
    extract_session_allowance_seconds(text).unwrap()
}

#[test]
fn reads_frame_rate_boot_budget_level_count_and_session_length_de_duplicated() {
    let got = read(GDD);
    assert_eq!(got.truncated, 0);
    assert_eq!(
        kinds(GDD),
        [
            ("fps", "min", 63.0),
            ("boot_seconds", "max", 3.0),
            ("level_count", "eq", 12.0),
            ("session_seconds", "max", 90.0),
            ("session_seconds", "min", 30.0),
            ("boot_seconds", "max", 0.5),
        ]
    );
    assert!(quote(&got.claims[1]).contains("load in under 3 seconds"));
    let multiplied = "The game ships 2 worlds with 12 levels each.";
    assert_eq!(
        kinds(multiplied)
            .iter()
            .map(|r| (r.0, r.2))
            .collect::<Vec<_>>(),
        [("level_count", 24.0)]
    );
}

#[test]
fn finds_nothing_in_prose_without_numbers_and_ignores_years_and_version_numbers() {
    assert_eq!(
        claims("A calm puzzle game released in 2026, version 1.4, with 1080p art."),
        []
    );
}

#[test]
fn answers_each_claim_from_the_play_through_timing() {
    let a = assess(&claims(GDD), &evidence());
    let rows: Vec<_> = a
        .iter()
        .map(|x| {
            (
                x.claim.kind.as_str(),
                x.claim.value,
                x.status.as_str(),
                x.blocking,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("fps", 63.0, "unmeasured", false),
            ("boot_seconds", 3.0, "unmeasured", false),
            ("level_count", 12.0, "unmeasured", false),
            ("session_seconds", 90.0, "met", true),
            ("session_seconds", 30.0, "met", false),
            ("boot_seconds", 0.5, "not_met", true),
        ]
    );
    assert!(note(&a[0]).contains("no evidence about the player's frame rate"));
    assert_eq!(a[0].measured, Some(25.0));
    let why = refusal(&a).unwrap();
    assert!(
        why.starts_with("THE GDD'S OWN NUMBERS ARE NOT MET: boot time ≤ 0.5 s measured 2.4 s"),
        "{why}"
    );
    assert!(!why.contains("frame rate"));
}

#[test]
fn nothing_measured_every_claim_is_listed_as_not_measured_and_nothing_blocks() {
    let a = assess_numeric_claims(&claims(GDD), None, None, None).unwrap();
    assert!(
        a.iter()
            .all(|x| x.status == ClaimStatus::Unmeasured && !x.blocking)
    );
    assert_eq!(refusal(&a), None);
    let l = lines(&a, 0, &[]);
    assert!(l[0].starts_with(
        "GDD frame rate ≥ 63 fps: NOT MEASURED — no play-through of this build was observed"
    ));
    assert!(l[3].contains("no play-through of this build was observed"));
    assert_eq!(l.len(), 6);
}

#[test]
fn a_player_built_for_the_wrong_platform_does_not_answer_a_handheld_frame_rate_claim() {
    let gdd = "Hold 47 fps on a handheld.";
    let phone = claims(gdd);
    let mut player = won(20.0);
    player.perf = Some(perf("player", 1.0, 10.0, 600.0, 60.0, 40.0));
    let desktop = assess_built(&phone, &evidence(), Some(&player), gdd, "StandaloneOSX");
    assert_eq!(said(&desktop[0]), ("unmeasured", false));
    assert_eq!(desktop[0].measured, Some(60.0));
    assert!(note(&desktop[0]).contains("this requirement is for a handheld"));
    let on_device = assess_built(&phone, &evidence(), Some(&player), gdd, "Android");
    assert_eq!(said(&on_device[0]), ("met", true));
}

#[test]
fn the_built_player_answers_the_frame_rate_claim_measured_and_blocking() {
    let claims = claims(GDD);
    let player = |avg: f64| with_perf(perf("player", 1.1, 10.0, (avg * 10.0).round(), avg, 40.0));
    let slow = assess_player(&claims, &evidence(), &player(42.0));
    assert_eq!(said(&slow[0]), ("not_met", true));
    assert_eq!(slow[0].measured, Some(42.0));
    assert!(note(&slow[0]).contains(
        "42.0 fps average over 420 frames in the built player (real rendering), worst frame 40 ms"
    ));
    assert!(
        refusal(&slow)
            .unwrap()
            .contains("frame rate ≥ 63 fps measured 42 fps")
    );
    let fast = assess_player(&claims, &evidence(), &player(66.0));
    assert_eq!(said(&fast[0]), ("met", true));
    assert_eq!(fast[0].measured, Some(66.0));
    let silent = assess_player(&claims, &evidence(), &evidence_with(|e| e.perf = None));
    assert_eq!(said(&silent[0]), ("unmeasured", false));
}

#[test]
fn level_count_unmeasured_without_a_session_catalog_measured_against_it_with_one() {
    let claims = claims(GDD);
    let none = assess(&claims, &evidence());
    assert_eq!(said(level(&none)), ("unmeasured", false));
    assert_eq!(
        note(level(&none)),
        "the game registers no Strada.Core.Play.ISessionCatalog, so its sessions cannot be counted"
    );
    let three = assess(
        &claims,
        &catalog(
            3.0,
            vec![
                session(1.0, "Won", 10.0, 5.0),
                session(2.0, "None", 60.0, 45.0),
            ],
        ),
    );
    assert_eq!(said(level(&three)), ("not_met", true));
    assert_eq!(level(&three).measured, Some(3.0));
    assert_eq!(
        note(level(&three)),
        "the game's session catalog reports 3; 1 of 2 played session(s) reached an outcome"
    );
    assert!(
        refusal(&three)
            .unwrap()
            .contains("level count = 12 measured 3")
    );
    let only = assess(&claims, &evidence_with(|e| e.session_count = Some(12.0)));
    assert_eq!(said(level(&only)), ("not_met", true));
    assert_eq!(level(&only).measured, Some(12.0));
    let all = assess(&claims, &catalog(12.0, run_of(1, 12, 10.0, 5.0)));
    assert_eq!(level(&all).status, ClaimStatus::Met);
    assert_eq!(level(&all).measured, Some(12.0));
    assert!(note(level(&all)).contains("12 of 12 played session(s) reached an outcome"));
    let not_met = |sessions: Vec<PlaythroughSession>| {
        let a = assess(&claims, &catalog(12.0, sessions));
        assert_eq!(level(&a).status, ClaimStatus::NotMet);
    };
    not_met(run_of(100, 12, 8.0, 3.0));
    not_met(run_of(0, 12, 0.0, 1.0));
    let mut unindexed = run_of(0, 12, 8.0, 3.0);
    for s in &mut unindexed {
        s.index = None;
    }
    not_met(unindexed);
    for actions in [0.5, 1.5, 7.25] {
        not_met(run_of(0, 12, actions, 3.0));
    }
    not_met(run_of(0, 12, -3.0, 3.0));
}

#[test]
fn the_last_session_of_a_catalog_counts_and_a_one_level_game_can_be_proven() {
    let two = claims("The game ships 2 levels.");
    let played = assess(&two, &catalog(2.0, at(&[1.0, 2.0], 7.0, 4.0)));
    assert_eq!(level(&played).status, ClaimStatus::Met);
    let three = claims("The game ships 3 levels.");
    let all = assess(&three, &catalog(3.0, at(&[1.0, 2.0, 3.0], 5.0, 3.0)));
    assert_eq!(level(&all).status, ClaimStatus::Met);
    let outside = assess(&three, &catalog(3.0, at(&[0.0, 4.0, 9.0], 5.0, 3.0)));
    assert_eq!(level(&outside).status, ClaimStatus::NotMet);
}

#[test]
fn distinct_sessions_distributive_wording_and_a_mandatory_floor() {
    let three = claims("The game ships 3 levels.");
    let repeated = assess(&three, &catalog(3.0, at(&[1.0, 1.0, 1.0], 5.0, 3.0)));
    assert_eq!(level(&repeated).status, ClaimStatus::NotMet);
    let distinct = assess(&three, &catalog(3.0, at(&[1.0, 2.0, 3.0], 5.0, 3.0)));
    assert_eq!(level(&distinct).status, ClaimStatus::Met);

    let all_values = |text: &str| values(&claims(text));
    assert_eq!(
        all_values("The game ships 2 worlds with 12 levels in total."),
        [12.0]
    );
    assert_eq!(
        all_values("The game ships 2 worlds with 12 levels each."),
        [24.0]
    );

    let thirteen = claims("The game ships 13 levels.");
    let one = assess(&thirteen, &catalog(13.0, at(&[1.0], 5.0, 3.0)));
    assert_eq!(said(level(&one)), ("not_met", true));
    let twelve = assess(&thirteen, &catalog(13.0, run_of(1, 12, 5.0, 3.0)));
    assert_eq!(said(level(&twelve)), ("not_met", true));

    assert_eq!(
        all_values("The game ships 2 worlds, each with 12 levels."),
        [24.0]
    );
    assert_eq!(
        all_values("The game ships 2 worlds with 12 levels in total."),
        [12.0]
    );

    let short = |play: f64, frames: f64| {
        with_perf(unworst("editor-playmode-batch", 1.0, play, frames, 30.0))
    };
    let denied = claims("A typical round lasts 30-60 seconds, with no mandatory timer.");
    let denied = assess(&denied, &short(5.0, 150.0));
    assert!(!floor_of(&denied).blocking);

    let both = claims(
        "A typical round lasts 30-60 seconds.\nEvery match has an unskippable timer of 30-60 seconds.",
    );
    let both = assess(&both, &short(5.0, 150.0));
    assert_eq!(said(floor_of(&both)), ("not_met", true));

    let mandatory = claims("Each round runs an unskippable timer of 30-60 seconds.");
    let floor = assess(&mandatory, &short(1.0, 30.0));
    assert_eq!(said(floor_of(&floor)), ("not_met", true));
}

#[test]
fn a_session_that_never_ended_has_no_length_and_a_blown_session_budget_blocks() {
    let claims = claims(GDD);
    let unfinished = assess(
        &claims,
        &evidence_with(|e| {
            e.ok = Some(false);
            e.outcome = Some("None".to_owned());
        }),
    );
    let length = find(&unfinished, ClaimKind::SessionSeconds);
    assert_eq!(said(length), ("unmeasured", false));
    let slow = assess(
        &claims,
        &with_perf(PlaythroughPerf {
            worst_frame_ms: None,
            ..perf("editor-playmode-batch", 1.0, 120.0, 3000.0, 25.0, 0.0)
        }),
    );
    let length = find(&slow, ClaimKind::SessionSeconds);
    assert_eq!(said(length), ("not_met", true));
    assert_eq!(length.measured, Some(120.0));
    assert!(
        refusal(&slow)
            .unwrap()
            .contains("session length ≤ 90 s measured 120 s")
    );
}

#[test]
fn describe_claims_names_met_with_the_measurement_and_the_medium() {
    let claims_of_gdd = claims(GDD);
    let l = lines(&assess(&claims_of_gdd, &evidence()), 0, &[]);
    assert!(l[1].contains(
        "GDD boot time ≤ 3 s: NOT MEASURED — 2.4 s from scene load to the bootstrapper's services"
    ));
    let plain = claims("# G\nThe game boots in under 3 seconds.");
    assert_eq!(
        lines(&assess(&plain, &evidence()), 0, &[])[0],
        "GDD boot time ≤ 3 s: MET — scene load → services in 2.4 s (editor play mode, batch)"
    );
    assert_eq!(
        lines(&[], 0, &[]),
        [
            "GDD numbers: none found (no frame-rate, load-time, level-count or session-length figure in the text)"
        ]
    );
    assert_eq!(
        lines(&assess(&claims_of_gdd, &evidence()), 2, &[])
            .last()
            .unwrap(),
        "GDD numbers: 2 further claim(s) not listed"
    );
}

#[test]
fn independent_level_counts_keep_the_largest() {
    assert_eq!(
        counts("Campaign contains 12 levels. The optional tutorial contains 3 puzzles."),
        [12.0]
    );
    assert_eq!(
        counts("The tutorial contains 3 puzzles. The campaign contains 12 levels."),
        [12.0]
    );
    assert_eq!(counts("The game ships 7 levels."), [7.0]);
}

#[test]
fn counts_a_session_once_only_inside_the_catalog_and_only_when_it_did_something() {
    let played = |index: f64, outcome: &str, actions: f64| PlaythroughSession {
        identity_verified: Some(true),
        index: Some(index),
        outcome: Some(outcome.to_owned()),
        actions: Some(actions),
        ..Default::default()
    };
    let run = bare(
        4.0,
        vec![
            played(1.0, "Won", 5.0),
            played(1.0, "Won", 9.0),
            played(4.0, "Lost", 3.0),
            played(5.0, "Won", 3.0),
            played(2.0, "None", 7.0),
            played(3.0, "Won", 0.0),
        ],
    );
    assert_eq!(finished(&run), [1.0, 4.0]);
    assert_eq!(
        finished_session_indices(None, OutcomeRule::default()),
        Vec::<f64>::new()
    );
}

#[test]
fn twelve_of_twenty_four_levels_is_not_met() {
    let claim = claims("The game ships 24 levels.");
    let half = assess(&claim, &catalog(24.0, run_of(1, 12, 5.0, 3.0)));
    assert_eq!(level(&half).status, ClaimStatus::NotMet);
    assert!(note(level(&half)).contains("12 of 24 levels are NOT yet played"));
    assert!(level(&half).blocking);
}

#[test]
fn every_level_played_to_an_outcome_is_met() {
    let claim = claims("The game ships 24 levels.");
    let all = assess(&claim, &catalog(24.0, run_of(1, 24, 5.0, 3.0)));
    assert_eq!(level(&all).status, ClaimStatus::Met);
}

#[test]
fn a_record_with_no_outcome_at_all_is_not_a_level_played() {
    let record = |index: f64, outcome: Option<&str>, reached: Option<bool>| PlaythroughSession {
        index: Some(index),
        outcome: outcome.map(str::to_owned),
        actions: Some(5.0),
        reached_outcome: reached,
        ..Default::default()
    };
    let run = bare(
        3.0,
        vec![
            record(1.0, Some(""), None),
            record(2.0, None, None),
            record(3.0, Some("Won"), Some(false)),
        ],
    );
    assert_eq!(finished(&run), Vec::<f64>::new());
}

#[test]
fn three_40_second_levels_satisfy_each_level_lasts_30_60_seconds() {
    let claim =
        claims("The game ships 3 levels. Each level lasts 30-60 seconds with a mandatory timer.");
    let run = |seconds: [f64; 3], play: f64| {
        evidence_with(|e| {
            e.session_count = Some(3.0);
            e.sessions = Some(
                (1..)
                    .zip(seconds)
                    .map(|(i, s)| session(f64::from(i), "Won", 5.0, s))
                    .collect(),
            );
            e.perf = Some(perf("playmode", 1.0, play, 600.0, 60.0, 20.0));
        })
    };
    let three = assess(&claim, &run([40.0, 40.0, 40.0], 120.0));
    let length = find(&three, ClaimKind::SessionSeconds);
    assert_eq!(length.status, ClaimStatus::Met);
    assert!(note(length).contains("3 session(s) reached an outcome"));
    let long = assess(&claim, &run([40.0, 95.0, 40.0], 175.0));
    assert_eq!(
        find(&long, ClaimKind::SessionSeconds).status,
        ClaimStatus::NotMet
    );
}

#[test]
fn reads_a_symbol_comparator() {
    assert_eq!(
        kinds("Time to interactive ≤ 39 s."),
        [("boot_seconds", "max", 39.0)]
    );
    assert_eq!(kinds("Boot <= 4s."), [("boot_seconds", "max", 4.0)]);
    assert_eq!(
        kinds("The game must load in under 3 seconds."),
        [("boot_seconds", "max", 3.0)]
    );
}

#[test]
fn a_level_load_is_not_a_cold_boot() {
    assert_eq!(
        kinds("Start-up finishes within 39 s. Each season map then loads within 2.9 s."),
        [
            ("boot_seconds", "max", 39.0),
            ("level_load_seconds", "max", 2.9),
        ]
    );
    assert_eq!(
        kinds("Loading a stage takes under 2 seconds."),
        [("level_load_seconds", "max", 2.0)]
    );
}

#[test]
fn names_the_level_load_requirement_as_unmeasured() {
    let claim = claims("Level load ≤ 2.9 s.");
    let a = assess(&claim[..1], &evidence());
    assert_eq!(said(&a[0]), ("unmeasured", false));
    assert!(note(&a[0]).contains("level-ready checkpoint"));
}

#[test]
fn reads_which_way_a_count_points_and_reads_thousands() {
    let count = |text: &str, comparator: &'static str, value: f64| {
        assert_eq!(kinds(text), [("level_count", comparator, value)], "{text}");
    };
    count("Ship at least 20 levels.", "min", 20.0);
    count("Ship 1,250+ levels.", "min", 1250.0);
    count("1,250 or more levels at release.", "min", 1250.0);
    count("Up to 20 levels.", "max", 20.0);
    count("The game ships 12 levels.", "eq", 12.0);
    count(
        "The boxed edition holds 1,080 levels. The tutorial has 4 puzzles.",
        "eq",
        1080.0,
    );
}

#[test]
fn a_game_that_ships_more_than_its_floor_is_delivered_and_one_that_ships_fewer_is_not() {
    let floor = claims("Ship at least 20 levels.");
    let run = |count: f64, played: usize| {
        assess(&floor, &catalog(count, run_of(1, played, 5.0, 30.0))).remove(0)
    };
    assert_eq!(run(24.0, 24).status, ClaimStatus::Met);
    assert_eq!(said(&run(19.0, 19)), ("not_met", true));
    assert_eq!(run(24.0, 11).status, ClaimStatus::NotMet);
}

#[test]
fn reads_the_action_budget_a_session_is_allowed_or_nothing() {
    assert_eq!(
        extract_action_budget("Up to 60 taps per session; 30 moves per level.").unwrap(),
        Some(60.0)
    );
    assert_eq!(
        extract_action_budget("A round lasts 90 seconds.").unwrap(),
        None
    );
}

#[test]
fn names_the_other_counts_the_document_states_instead_of_dropping_them() {
    let doc = "A demo build carries 23 levels; the boxed edition carries 137 levels, and its bonus disc another 47 levels.";
    let got = read(doc);
    assert_eq!(counts(doc), [137.0]);
    assert_eq!(got.other_level_counts, [47.0, 23.0]);
    let l = lines(
        &assess(&got.claims, &evidence()),
        got.truncated,
        &got.other_level_counts,
    );
    let said = l
        .iter()
        .find(|l| l.starts_with("GDD level count:"))
        .unwrap();
    assert!(said.contains("measured against 137"));
    assert!(said.contains("47, 23"));
    let single = read("The game ships 12 levels.");
    assert!(single.other_level_counts.is_empty());
    let l = lines(
        &assess(&single.claims, &evidence()),
        0,
        &single.other_level_counts,
    );
    assert!(!l.iter().any(|l| l.starts_with("GDD level count:")));
}

#[test]
fn a_timing_subject_is_read_inside_its_clause() {
    assert_eq!(
        kinds("The orchard map opens quickly; boot under 9 s."),
        [("boot_seconds", "max", 9.0)]
    );
    assert_eq!(
        kinds("The level loads in under 3 s. Start-up ≤ 9 s."),
        [
            ("level_load_seconds", "max", 3.0),
            ("boot_seconds", "max", 9.0),
        ]
    );
}

#[test]
fn a_frame_rate_cap_is_a_ceiling_not_a_floor() {
    assert_eq!(kinds("At most 30 fps."), [("fps", "max", 30.0)]);
    assert_eq!(
        kinds("Target 50 fps in the harvest view."),
        [("fps", "min", 50.0)]
    );
    let cap = claims("At most 30 fps to save battery.");
    let mut player = won(20.0);
    player.perf = Some(perf("player", 1.0, 40.0, 1200.0, 30.0, 40.0));
    assert_eq!(
        assess_player(&cap, &evidence(), &player)[0].status,
        ClaimStatus::Met
    );
}

#[test]
fn a_session_floor_is_not_a_ceiling() {
    assert_eq!(
        kinds("Each round lasts at least 90 seconds."),
        [("session_seconds", "min", 90.0)]
    );
    assert_eq!(
        kinds("Each round lasts 30-60 seconds."),
        [
            ("session_seconds", "max", 60.0),
            ("session_seconds", "min", 30.0),
        ]
    );
    assert_eq!(
        kinds("Each round lasts 45 seconds."),
        [("session_seconds", "max", 45.0)]
    );
}

#[test]
fn reads_a_count_through_the_words_that_describe_it_and_a_strict_bound_as_the_next_whole_number() {
    for (text, comparator, value) in [
        ("Ship 140 reviewed levels.", "eq", 140.0),
        ("Ship 1,250+ walled orchard levels.", "min", 1250.0),
        ("More than 12 levels.", "min", 13.0),
        ("Fewer than 12 levels.", "max", 11.0),
        ("At most 12 levels.", "max", 12.0),
        ("12 minutes across 5 levels.", "eq", 5.0),
    ] {
        assert_eq!(kinds(text), [("level_count", comparator, value)], "{text}");
    }
}

#[test]
fn holds_the_game_to_the_catalogue_it_ships_not_to_the_count_the_document_permits() {
    let at_most = claims("At most 12 levels.");
    let run = |count: f64, played: usize| {
        assess(&at_most, &catalog(count, run_of(1, played, 5.0, 30.0)))[0].status
    };
    assert_eq!(run(8.0, 8), ClaimStatus::Met);
    assert_eq!(run(13.0, 13), ClaimStatus::NotMet);
    assert_eq!(run(8.0, 3), ClaimStatus::NotMet);
}

#[test]
fn a_decimal_point_is_not_the_end_of_a_sentence() {
    assert_eq!(
        kinds("Each round lasts at least 1.5 seconds."),
        [("session_seconds", "min", 1.5)]
    );
    assert_eq!(
        kinds("Levels are short. Each round lasts 45 seconds."),
        [("session_seconds", "max", 45.0)]
    );
}

#[test]
fn reads_the_strict_and_inclusive_symbols_and_a_qualifier_after_the_noun() {
    for (text, comparator, value) in [
        ("Ship > 12 levels.", "min", 13.0),
        ("Ship < 12 levels.", "max", 11.0),
        ("Ship >= 12 levels.", "min", 12.0),
        ("Ship <= 12 levels.", "max", 12.0),
        ("12 levels or fewer.", "max", 12.0),
    ] {
        assert_eq!(kinds(text), [("level_count", comparator, value)], "{text}");
    }
}

#[test]
fn a_verb_is_not_a_descriptor() {
    assert_eq!(kinds("Players aged 62 complete levels."), []);
    assert_eq!(kinds("Most players finish 30 levels."), []);
    assert_eq!(
        kinds("Ship 140 reviewed levels."),
        [("level_count", "eq", 140.0)]
    );
}

#[test]
fn is_not_a_level_played_and_neither_is_an_unidentified_or_self_contradictory_one() {
    let played = |verified: Option<bool>, observed: Option<f64>| {
        let run = bare(
            12.0,
            vec![PlaythroughSession {
                reached_outcome: Some(true),
                identity_verified: verified,
                observed_index: observed,
                ..session(7.0, "Won", 5.0, 30.0)
            }],
        );
        finished(&run)
    };
    let nothing = Vec::<f64>::new();
    assert_eq!(played(Some(false), None), nothing);
    assert_eq!(played(Some(true), None), [7.0]);
    // A flag that is not a boolean has no other form here than absence.
    assert_eq!(played(None, None), nothing);
    assert_eq!(played(Some(true), Some(1.0)), nothing);
    assert_eq!(played(Some(true), Some(7.0)), [7.0]);
}

#[test]
fn keeps_the_level_count_honest_an_unidentified_session_does_not_close_it() {
    let claim = claims("The game ships 3 levels.");
    let mut three = at(&[1.0, 2.0, 3.0], 5.0, 30.0);
    for s in &mut three {
        s.reached_outcome = Some(true);
    }
    let identified = assess(&claim, &catalog(3.0, three.clone()));
    assert_eq!(identified[0].status, ClaimStatus::Met);
    three[0].identity_verified = Some(false);
    let adopted = assess(&claim, &catalog(3.0, three));
    assert_eq!(adopted[0].status, ClaimStatus::NotMet);
}

const SHIPPED: &str = "# GDD\n\nThe game ships 3 levels. Start-up under 9 seconds. Each round lasts under 60 seconds.";

fn editor_run() -> PlaythroughEvidence {
    evidence_with(|e| {
        e.session_count = Some(3.0);
        e.sessions = Some(at(&[1.0, 2.0, 3.0], 5.0, 10.0));
        e.perf = Some(perf("editor-playmode-batch", 0.2, 30.0, 900.0, 40.0, 60.0));
    })
}
fn player_run() -> PlaythroughEvidence {
    let mut e = won(20.0);
    e.perf = Some(perf("player", 12.0, 120.0, 3600.0, 30.0, 90.0));
    e
}

#[test]
fn takes_the_players_boot_time_and_session_length_over_the_editors() {
    let judged = assess_player(&claims(SHIPPED), &editor_run(), &player_run());
    let boot = find(&judged, ClaimKind::BootSeconds);
    assert_eq!(boot.status, ClaimStatus::NotMet);
    assert_eq!(boot.measured, Some(12.0));
    assert!(note(boot).contains("(player)"));
    let length = find(&judged, ClaimKind::SessionSeconds);
    assert_eq!(length.status, ClaimStatus::NotMet);
    assert_eq!(length.measured, Some(120.0));
}

#[test]
fn takes_the_players_session_catalogue_when_it_reported_one() {
    let mut player = player_run();
    player.session_count = Some(1.0);
    player.sessions = Some(vec![PlaythroughSession {
        identity_verified: Some(true),
        ..session(1.0, "Won", 5.0, 30.0)
    }]);
    let judged = assess_player(&claims(SHIPPED), &editor_run(), &player);
    assert_eq!(level(&judged).status, ClaimStatus::NotMet);
    assert_eq!(level(&judged).measured, Some(1.0));
}

#[test]
fn falls_back_to_the_editors_numbers_when_no_player_ran() {
    let judged = assess(&claims(SHIPPED), &editor_run());
    let boot = find(&judged, ClaimKind::BootSeconds);
    assert_eq!(boot.measured, Some(0.2));
    assert!(note(boot).contains("editor play mode, batch"));
    assert_eq!(level(&judged).status, ClaimStatus::Met);
}

#[test]
fn is_neither_a_floor_nor_a_ceiling_and_holds_within_a_stated_tolerance() {
    let claim = claims("Each round must last exactly 30 seconds.");
    assert_eq!(
        kinds("Each round must last exactly 30 seconds."),
        [("session_seconds", "eq", 30.0)]
    );
    let ran = |seconds: f64| {
        assess(
            &claim,
            &with_perf(perf("player", 1.0, seconds, 300.0, 30.0, 40.0)),
        )[0]
        .status
    };
    assert_eq!(ran(30.0), ClaimStatus::Met);
    assert_eq!(ran(29.0), ClaimStatus::Met);
    assert_eq!(ran(20.0), ClaimStatus::NotMet);
    assert_eq!(ran(40.0), ClaimStatus::NotMet);
}

#[test]
fn leaves_an_ordinary_duration_a_ceiling_and_a_floor_a_floor() {
    assert_eq!(
        claims("Each round lasts 30 seconds.")[0].comparator,
        Comparator::Max
    );
    assert_eq!(
        claims("Each round lasts at least 30 seconds.")[0].comparator,
        Comparator::Min
    );
}

fn judge_fps(gdd: &str, built: &str, fps: f64) -> ClaimAssessment {
    let claim = of_kind(gdd, ClaimKind::Fps);
    let player = with_perf(perf("player", 1.0, 10.0, 600.0, fps, 40.0));
    assess_built(&claim, &evidence(), Some(&player), gdd, built).remove(0)
}

#[test]
fn a_desktop_player_does_not_answer_an_android_requirement_and_the_android_player_does() {
    let gdd = "Ships on Windows and Android. At least 60 fps on Android.";
    let on_windows = judge_fps(gdd, "StandaloneWindows64", 60.0);
    assert_eq!(on_windows.status, ClaimStatus::Unmeasured);
    assert!(note(&on_windows).contains("this requirement is for android"));
    assert_eq!(judge_fps(gdd, "Android", 60.0).status, ClaimStatus::Met);
}

#[test]
fn unitys_own_target_spelling_answers_a_document_that_names_the_platform_plainly() {
    let gdd = "Ships on macOS. At least 60 fps.";
    assert_eq!(said(&judge_fps(gdd, "StandaloneOSX", 60.0)), ("met", true));
    assert_eq!(
        judge_fps(gdd, "StandaloneOSX", 12.0).status,
        ClaimStatus::NotMet
    );
}

#[test]
fn keeps_each_platforms_budget_to_its_own_clause() {
    let claim = of_kind(
        "Ships on Windows and Android. Windows at least 60 fps; Android at most 30 fps.",
        ClaimKind::Fps,
    );
    assert_eq!(bounds(&claim), [("min", 60.0), ("max", 30.0)]);
    assert!(!quote(&claim[0]).contains("Android"));
    assert!(!quote(&claim[1]).contains("Windows"));
}

#[test]
fn keeps_two_platforms_identical_numbers_as_two_requirements() {
    let claim = of_kind(
        "Ships on Windows and Android. Windows at least 60 fps. Android at least 60 fps.",
        ClaimKind::Fps,
    );
    assert_eq!(claim.len(), 2);
    let android: Vec<bool> = claim.iter().map(|c| quote(c).contains("Android")).collect();
    assert_eq!(android, [false, true]);
}

#[test]
fn measures_one_session_by_its_own_duration() {
    let claim = claims("Each round lasts at most 60 seconds.");
    let long = assess(
        &claim,
        &evidence_with(|e| {
            e.sessions = Some(vec![session(1.0, "Won", 9.0, 90.0)]);
            e.perf = Some(editor(1.0, 20.0));
        }),
    );
    assert_eq!(long[0].status, ClaimStatus::NotMet);
    assert_eq!(long[0].measured, Some(90.0));
    let aggregate = assess(&claim, &with_perf(editor(1.0, 20.0)));
    assert_eq!(aggregate[0].status, ClaimStatus::Met);
    assert_eq!(aggregate[0].measured, Some(20.0));
}

#[test]
fn reads_a_label_value_duration_table_and_the_prose_it_already_knew() {
    assert_eq!(
        allowance("Round time\n38–49 min, depending on the weather\n"),
        Some(2940.0)
    );
    assert_eq!(allowance("Each round lasts 30-60 seconds."), Some(60.0));
    assert_eq!(allowance("Session length: 7 minutes"), Some(420.0));
    assert_eq!(allowance("A puzzle game with 12 levels."), None);
}

#[test]
fn stops_at_the_clause_the_label_introduces_and_never_asks_for_a_sitting() {
    assert_eq!(
        allowance(
            "Round duration\nan evening sitting can run to 94 minutes; 23–51 minutes for the round itself"
        ),
        Some(3060.0)
    );
    assert_eq!(
        allowance("Round duration\n170 minutes"),
        Some(MAX_SESSION_ALLOWANCE_SECONDS)
    );
    assert_eq!(allowance("Round length\n43 min"), Some(2580.0));
}

#[test]
fn reads_the_value_across_blank_lines_and_every_mode_the_label_covers() {
    assert_eq!(allowance("Round duration\n\n\n5–12 min"), Some(720.0));
    assert_eq!(
        allowance("Round duration\n33–38 min solo; up to 53 min when a second player joins"),
        Some(3180.0)
    );
    assert_eq!(
        allowance(
            "Round length\nthe retention study counts players past 97 minutes in total; 31–42 minutes a round"
        ),
        Some(2520.0)
    );
}

#[test]
fn reads_a_qualified_label_and_every_subject_a_document_may_call_a_session() {
    for (text, seconds) in [
        ("Average stage time\n3–8 min", 480.0),
        ("Expected level length\n90 s", 90.0),
        ("Median puzzle duration\n45 s", 45.0),
        ("Target match time\n2–4 min", 240.0),
        ("Maximum run length\n11 min", 660.0),
    ] {
        assert_eq!(allowance(text), Some(seconds), "{text}");
    }
}

#[test]
fn drops_a_clause_that_states_a_rate_rather_than_a_session_length() {
    for (text, seconds) in [
        (
            "Round length\n8–12 min; about 70 minutes per week of planning",
            720.0,
        ),
        (
            "Average stage time\n6–9 min; 40 minutes per player across a tournament",
            540.0,
        ),
        (
            "Expected level length\n5–7 min; 22 minutes per DAU in the quarterly report",
            420.0,
        ),
        (
            "Round duration\n4 min; 95 minutes per day for a regular",
            240.0,
        ),
    ] {
        assert_eq!(allowance(text), Some(seconds), "{text}");
    }
}

#[test]
fn is_not_a_claim_nothing_is_judged_against_it() {
    let doc = "Round time\n38–49 min, depending on the weather";
    assert_eq!(of_kind(doc, ClaimKind::SessionSeconds), []);
}

const BOOT_GDD: &str =
    "Ships on Windows and Android. Boot under 2 s on Windows. Boot under 9 s on Android.";

fn judge_boot(built: &str, seconds: f64) -> Vec<ClaimAssessment> {
    let claim = of_kind(BOOT_GDD, ClaimKind::BootSeconds);
    let player = with_perf(perf("player", seconds, 10.0, 600.0, 60.0, 20.0));
    assess_built(&claim, &evidence(), Some(&player), BOOT_GDD, built)
}

#[test]
fn answers_the_boot_budget_of_the_platform_it_built_and_leaves_the_others_unmeasured() {
    let android = judge_boot("Android", 4.0);
    assert_eq!(statuses(&android), ["unmeasured", "met"]);
    assert!(!android[0].blocking);
    assert!(note(&android[0]).contains("this requirement is for windows"));
    assert_eq!(android[0].measured, Some(4.0));
    assert!(android[1].blocking);
    let windows = judge_boot("StandaloneWindows64", 4.0);
    assert_eq!(statuses(&windows), ["not_met", "unmeasured"]);
    assert!(windows[0].blocking);
}

#[test]
fn does_not_answer_a_platforms_budget_with_an_editor_measurement() {
    let claim = of_kind(BOOT_GDD, ClaimKind::BootSeconds);
    let on = |boot: f64| {
        assess_built(
            &claim,
            &with_perf(editor(boot, 10.0)),
            None,
            BOOT_GDD,
            "Android",
        )
    };
    let editor_only = on(1.2);
    assert_eq!(statuses(&editor_only), ["unmeasured", "unmeasured"]);
    assert!(editor_only.iter().all(|a| !a.blocking));
    assert_eq!(statuses(&on(4.0)), ["unmeasured", "unmeasured"]);
    let plain = claims("The game must load in under 3 seconds.");
    assert_eq!(
        assess(&plain, &with_perf(editor(1.2, 10.0)))[0].status,
        ClaimStatus::Met
    );
}

#[test]
fn ends_a_clause_at_a_semicolon_with_no_space_after_it() {
    let tight =
        claims("Ships on Windows and Android. Windows at least 60 fps;Android at most 30 fps.");
    assert_eq!(bounds(&tight), [("min", 60.0), ("max", 30.0)]);
    assert!(!quote(&tight[0]).contains("Android"));
    assert!(!quote(&tight[1]).contains("Windows"));
    let decimal = claims("Each round lasts at least 1.5 seconds.");
    assert_eq!(bounds(&decimal), [("min", 1.5)]);
    let after = of_kind(
        "Each round lasts 1.5 s and the game ships 12 levels.",
        ClaimKind::LevelCount,
    );
    assert_eq!(
        quote(&after[0]),
        "Each round lasts 1.5 s and the game ships 12 levels."
    );
}

#[test]
fn ends_a_clause_at_a_comma_between_platforms_and_not_inside_an_abbreviation() {
    let comma =
        claims("Ships on Windows and Android. Windows at least 60 fps, Android at most 30 fps.");
    assert_eq!(bounds(&comma), [("min", 60.0), ("max", 30.0)]);
    assert!(!quote(&comma[0]).contains("Android"));
    assert!(!quote(&comma[1]).contains("Windows"));
    let abbreviated = claims(
        "Ships on Windows and Android. Windows (e.g. desktop) at least 60 fps;Android at most 30 fps.",
    );
    assert!(quote(&abbreviated[0]).contains("Windows"));
    assert!(!quote(&abbreviated[0]).contains("Android"));
    let plain = claims("The game must load in under 3 seconds, even on a cold start.");
    assert!(quote(&plain[0]).contains("cold start"));
}

#[test]
fn takes_the_documents_platforms_when_the_clause_names_none() {
    let gdd = "Ships on Android only. Boot under 2 s.";
    let claim = of_kind(gdd, ClaimKind::BootSeconds);
    let player = with_perf(perf("player", 1.0, 10.0, 600.0, 60.0, 20.0));
    let on = |built: &str| assess_built(&claim, &evidence(), Some(&player), gdd, built).remove(0);
    let on_mac = on("StandaloneOSX");
    assert_eq!(on_mac.status, ClaimStatus::Unmeasured);
    assert!(note(&on_mac).contains("this requirement is for android"));
    assert_eq!(on("Android").status, ClaimStatus::Met);
}

#[test]
fn keeps_a_session_length_to_the_platform_its_clause_names() {
    let gdd = "Ships on Windows and Android. Each round on Android lasts at most 30 seconds.";
    let claim = of_kind(gdd, ClaimKind::SessionSeconds);
    let player = evidence_with(|e| {
        e.perf = Some(perf("player", 1.0, 90.0, 600.0, 60.0, 20.0));
        e.sessions = Some(vec![session(1.0, "Won", 9.0, 90.0)]);
    });
    let on = |built: &str| assess_built(&claim, &evidence(), Some(&player), gdd, built).remove(0);
    assert_eq!(said(&on("StandaloneWindows64")), ("unmeasured", false));
    assert_eq!(on("Android").status, ClaimStatus::NotMet);
}

#[test]
fn fails_a_mandatory_floor_on_a_session_that_lasted_no_time_and_says_how_many_were_timed() {
    let claim = claims("Each round must last at least 30 seconds.");
    let run = |first: Option<f64>, second: f64, play: f64| {
        let e = evidence_with(|e| {
            e.sessions = Some(vec![
                PlaythroughSession {
                    seconds: first,
                    ..session(1.0, "Won", 9.0, 0.0)
                },
                session(2.0, "Won", 9.0, second),
            ]);
            e.perf = Some(editor(1.0, play));
        });
        assess(&claim, &e).remove(0)
    };
    let both = run(Some(0.0), 30.0, 30.0);
    assert_eq!(said(&both), ("not_met", true));
    assert!(note(&both).contains("2 session(s)"));
    let untimed = run(None, 30.0, 30.0);
    assert_eq!(untimed.status, ClaimStatus::Unmeasured);
    assert!(note(&untimed).contains("1 further session(s) carry no clock"));
    assert_eq!(run(None, 5.0, 5.0).status, ClaimStatus::NotMet);
}

#[test]
fn says_yes_when_the_document_states_a_win_or_lose_condition() {
    for text in [
        "# GDD\n\nWin condition: harvest every tree in the orchard.",
        "# GDD\n\nThe player loses when the timer runs out (game over).",
        "# GDD\n\nComplete the level to unlock the next one.",
        "# GDD\n\nKazanma koşulu: bahçedeki tüm ağaçlar hasat edilir.",
    ] {
        assert!(requires_outcome(text), "{text}");
    }
}

#[test]
fn says_no_for_an_endless_game_a_sandbox_and_a_document_that_states_neither() {
    for text in [
        "# GDD\n\nAn endless runner: the player plays until they stop.",
        "# GDD\n\nA sandbox with no win state — build whatever you like.",
        "# GDD\n\nSonsuz bir oyun.",
        "# GDD\n\nA calm game about arranging tiles.",
        "",
    ] {
        assert!(!requires_outcome(text), "{text}");
    }
    assert!(!requires_outcome(
        "Story mode has a win condition. Endless mode never ends."
    ));
}

/// Sessions 1, 2, 3 that carry the given fingerprints, or none.
fn fingerprinted(prints: [Option<&str>; 3]) -> Vec<PlaythroughSession> {
    (1..)
        .zip(prints)
        .map(|(i, print)| PlaythroughSession {
            reached_outcome: Some(true),
            identity_verified: Some(true),
            observed_index: Some(f64::from(i)),
            content_fingerprint: print.map(str::to_owned),
            ..session(f64::from(i), "Won", 12.0, 20.0)
        })
        .collect()
}
fn verdict_of(prints: [Option<&str>; 3]) -> ClaimAssessment {
    let claim = of_kind("The game ships 3 levels.", ClaimKind::LevelCount);
    assess(&claim, &catalog(3.0, fingerprinted(prints))).remove(0)
}

#[test]
fn never_removes_a_session_the_fingerprint_is_evidence_not_an_equivalence() {
    let run = bare(3.0, fingerprinted([Some("abc-3-7"); 3]));
    assert_eq!(finished(&run), [1.0, 2.0, 3.0]);
}

#[test]
fn does_not_certify_three_levels_when_the_runner_saw_one_thing_three_times() {
    let verdict = verdict_of([Some("abc-3-7"); 3]);
    assert_eq!(verdict.status, ClaimStatus::Unmeasured);
    assert!(note(&verdict).contains("SAME content for session(s) 1, 2, 3"));
    assert!(!verdict.blocking);
}

#[test]
fn certifies_three_when_the_runner_saw_three_different_things_and_when_it_saw_none() {
    let distinct = verdict_of([Some("aaa-3-7"), Some("bbb-4-9"), Some("ccc-5-2")]);
    assert_eq!(distinct.status, ClaimStatus::Met);
    assert_eq!(verdict_of([None; 3]).status, ClaimStatus::Met);
}

const ENDLESS: &str = "# Drift\nAn endless sandbox with 3 levels. There is no win or lose condition; play continues until the player stops.";
const FINITE: &str =
    "# Climb\nThe game has 3 levels. You win by reaching the summit; falling loses the run.";

fn sandbox() -> PlaythroughEvidence {
    let mut e = won(60.0);
    e.outcome = Some("None".to_owned());
    e.session_count = Some(3.0);
    e.sessions = Some(
        (1..=3)
            .map(|i| PlaythroughSession {
                requested_index: Some(f64::from(i)),
                identity_verified: Some(true),
                reached_outcome: Some(false),
                ..session(f64::from(i), "None", 40.0, 45.0)
            })
            .collect(),
    );
    e
}
fn judged_level(
    gdd: &str,
    run: &PlaythroughEvidence,
    options: Option<&AssessOptions>,
) -> ClaimAssessment {
    let a = assess_numeric_claims(&claims(gdd), Some(run), None, options).unwrap();
    level(&a).clone()
}

#[test]
fn counts_an_identified_played_session_as_a_level_when_the_document_requires_no_outcome() {
    assert!(!requires_outcome(ENDLESS));
    let judged = judged_level(ENDLESS, &sandbox(), Some(&contract(false)));
    assert_eq!(said(&judged), ("met", true));
    assert_eq!(judged.measured, Some(3.0));
    assert!(note(&judged).contains(
        "3 of 3 played session(s) were identified and played (the document states no win or lose condition)"
    ));
}

#[test]
fn and_still_demands_the_outcome_when_the_document_states_a_win_or_lose_condition() {
    assert!(requires_outcome(FINITE));
    let judged = judged_level(FINITE, &sandbox(), Some(&contract(true)));
    assert_eq!(said(&judged), ("not_met", true));
    assert!(note(&judged).contains("0 of 3 played session(s) reached an outcome"));
    assert_eq!(
        judged_level(FINITE, &sandbox(), None).status,
        ClaimStatus::NotMet
    );
}

#[test]
fn a_session_the_game_refused_is_not_a_level_played_under_either_contract() {
    let mut refused = sandbox();
    refused.sessions.as_mut().unwrap()[0].outcome = Some("Refused".to_owned());
    let judged = judged_level(ENDLESS, &refused, Some(&contract(false)));
    assert_eq!(judged.status, ClaimStatus::NotMet);
    assert!(note(&judged).contains("2 of 3 played session(s)"));
}

#[test]
fn an_unidentified_session_is_still_no_level_outcome_contract_or_not() {
    let anonymous = sandbox();
    let mut unidentified = anonymous.clone();
    for s in unidentified.sessions.iter_mut().flatten() {
        s.identity_verified = Some(false);
    }
    let judged = judged_level(ENDLESS, &unidentified, Some(&contract(false)));
    assert_eq!(judged.status, ClaimStatus::NotMet);
    let rule = OutcomeRule {
        outcome_required: Some(false),
    };
    assert_eq!(
        finished_session_indices(Some(&anonymous), rule),
        [1.0, 2.0, 3.0]
    );
}

fn judge_start(text: &str, seconds: f64, medium: &str) -> ClaimAssessment {
    let mut run = won(5.0);
    run.perf = Some(unworst(medium, seconds, 10.0, 600.0, 60.0));
    let a = assess_player(&claims(text), &run, &run);
    find(&a, ClaimKind::BootSeconds).clone()
}

#[test]
fn discloses_a_screen_the_document_names_and_no_producer_records() {
    let to_screen = judge_start(
        "# G\nStart-up to the title screen in under 8 seconds.",
        1.0,
        "player",
    );
    assert_eq!(said(&to_screen), ("unmeasured", false));
    assert_eq!(to_screen.measured, Some(1.0));
    assert!(note(&to_screen).contains("to the bootstrapper's services"));
    assert!(note(&to_screen).contains("the time to a screen the player can use"));
    for clause in [
        "The main menu appears within 8 seconds of launch.",
        "Boot to gameplay in under 8 seconds.",
        "Boot until the first level is playable takes under 8 seconds.",
    ] {
        let judged = judge_start(&format!("# G\n{clause}"), 1.0, "player");
        assert_eq!(judged.status, ClaimStatus::Unmeasured, "{clause}");
    }
}

#[test]
fn discloses_a_device_class_nothing_here_establishes() {
    let device = judge_start(
        "# G\nThe game boots in under 8 seconds on a flagship tablet.",
        1.0,
        "player",
    );
    assert_eq!(said(&device), ("unmeasured", false));
    assert!(note(&device).contains("a class of device nothing here establishes"));
    let both = judge_start(
        "# G\nLaunch reaches menu within 8 s on high end consoles.",
        1.0,
        "player",
    );
    assert_eq!(said(&both), ("unmeasured", false));
    assert!(note(&both).contains(
        "the time to a screen the player can use and a class of device nothing here establishes"
    ));
}

#[test]
fn a_cold_start_is_the_players_own_launch_and_the_editors_scene_load_is_not_one() {
    let text = "# G\nThe game loads in under 8 seconds from a cold start.";
    assert_eq!(
        judge_start(text, 1.0, "editor-playmode-batch").status,
        ClaimStatus::Unmeasured
    );
    assert_eq!(judge_start(text, 1.0, "player").status, ClaimStatus::Met);
}

#[test]
fn over_the_budget_is_not_met_whatever_the_clause_asks_for() {
    let late = judge_start(
        "# G\nStart-up to the menu in under 8 seconds on a budget tablet.",
        11.0,
        "player",
    );
    assert_eq!(said(&late), ("not_met", true));
    assert_eq!(late.measured, Some(11.0));
    assert!(refusal(&[late]).unwrap().contains("boot time"));
}

#[test]
fn a_plain_clause_is_measured_and_blocking() {
    let judged = judge_start("# G\nThe game boots in under 8 seconds.", 1.0, "player");
    assert_eq!(said(&judged), ("met", true));
}

/// A run that played `played` seven-minute sessions of a 480-level game and finished `finished`.
fn judge_batch(played: usize, finished: usize, per_run: Option<f64>) -> ClaimAssessment {
    let claim = claims("# G\nThe game ships 480 levels. Each round lasts 420 seconds.");
    let mut run = won(10.0);
    run.session_count = Some(480.0);
    run.sessions = Some(
        (0..played)
            .map(|i| {
                let done = i < finished;
                PlaythroughSession {
                    requested_index: Some((i + 1) as f64),
                    identity_verified: Some(true),
                    reached_outcome: Some(done),
                    ..session(
                        (i + 1) as f64,
                        if done { "Won" } else { "None" },
                        10.0,
                        420.0,
                    )
                }
            })
            .collect(),
    );
    let options = AssessOptions {
        outcome_required: Some(true),
        sessions_per_run: per_run,
        ..Default::default()
    };
    let a = assess_numeric_claims(&claim, Some(&run), None, Some(&options)).unwrap();
    level(&a).clone()
}

#[test]
fn names_the_shortfall_of_a_run_that_finished_the_batch_it_could_play_and_still_blocks() {
    let five = judge_batch(5, 5, Some(5.0));
    assert_eq!(said(&five), ("not_met", true));
    assert!(note(&five).contains("one run plays at most 5"));
    assert_eq!(said(&judge_batch(5, 4, Some(5.0))), ("not_met", true));
}

#[test]
fn keeps_the_producers_cap_for_a_caller_that_says_nothing() {
    assert_eq!(said(&judge_batch(12, 12, None)), ("not_met", true));
    assert!(note(&judge_batch(12, 12, None)).contains("one run plays at most 12"));
    assert_eq!(said(&judge_batch(1, 1, None)), ("not_met", true));
    assert!(!note(&judge_batch(1, 1, None)).contains("one run plays at most"));
    assert!(note(&judge_batch(12, 12, Some(50.0))).contains("one run plays at most 12"));
    assert!(note(&judge_batch(13, 13, Some(50.0))).contains("one run plays at most 12"));
}

#[test]
fn is_the_producers_own_arithmetic_pinned() {
    assert_eq!(PLAY_RUN_BUDGET_MS, 45.0 * 60.0 * 1000.0);
    for (deadline, fit) in [
        (45.0, 52.0),
        (170.0, 15.0),
        (345.0, 7.0),
        (405.0, 6.0),
        (10_000.0, 0.0),
    ] {
        assert_eq!(sessions_that_fit_one_run(deadline, 30.0, None), fit);
    }
}

/// A run of the 13-level game that played these sessions, after `earlier` ones.
fn judge_across(indices: &[f64], earlier: &[f64]) -> ClaimAssessment {
    let claim = claims("# G\nThe game ships 13 levels. You win a level by clearing it.");
    let mut run = won(10.0);
    run.session = Some(indices.first().copied().unwrap_or(1.0));
    run.session_count = Some(13.0);
    run.sessions = Some(
        indices
            .iter()
            .map(|&i| PlaythroughSession {
                requested_index: Some(i),
                identity_verified: Some(true),
                reached_outcome: Some(true),
                ..session(i, "Won", 10.0, 20.0)
            })
            .collect(),
    );
    let options = AssessOptions {
        outcome_required: Some(true),
        sessions_per_run: Some(12.0),
        verified_sessions: Some(earlier.to_vec()),
        ..Default::default()
    };
    let a = assess_numeric_claims(&claim, Some(&run), None, Some(&options)).unwrap();
    level(&a).clone()
}

fn first_to(n: u32) -> Vec<f64> {
    (1..=n).map(f64::from).collect()
}

#[test]
fn completes_the_catalogue_when_the_last_batch_lands() {
    let first = judge_across(&first_to(12), &[]);
    assert_eq!(said(&first), ("not_met", true));
    assert!(note(&first).contains("12 of 12 played session(s) reached an outcome"));
    let second = judge_across(&[13.0], &first_to(12));
    assert_eq!(said(&second), ("met", true));
    assert!(
        note(&second).contains("13 session(s) reached an outcome across runs (1 of 1 in this one)")
    );
}

#[test]
fn counts_a_session_once_however_many_runs_played_it() {
    let repeated = judge_across(&first_to(3), &first_to(3));
    assert!(note(&repeated).contains("3 of 3 played session(s)"));
    assert_eq!(repeated.status, ClaimStatus::NotMet);
}

#[test]
fn a_run_that_played_nothing_keeps_the_coverage_it_already_had() {
    assert_eq!(judge_across(&[], &first_to(13)).status, ClaimStatus::Met);
}

#[test]
fn extract_numeric_claims_the_direction_a_bound_points() {
    let rows: [(&str, &[Row]); 14] = [
        (
            "The game must never drop below 30 fps.",
            &[("fps", "min", 30.0)],
        ),
        ("Run at no less than 60 fps.", &[("fps", "min", 60.0)]),
        ("30 fps'in altına düşmesin.", &[("fps", "min", 30.0)]),
        (
            "Cap it at no more than 30 fps to save battery.",
            &[("fps", "max", 30.0)],
        ),
        ("En fazla 30 fps.", &[("fps", "max", 30.0)]),
        (
            "Ship no fewer than 20 levels.",
            &[("level_count", "min", 20.0)],
        ),
        (
            "Ship no less than 20 levels.",
            &[("level_count", "min", 20.0)],
        ),
        (
            "Never more than 20 levels.",
            &[("level_count", "max", 20.0)],
        ),
        (
            "A level can always be finished in under 60 seconds.",
            &[("session_seconds", "max", 60.0)],
        ),
        (
            "Each level has at least 3 coins and lasts up to 60 seconds.",
            &[("session_seconds", "max", 60.0)],
        ),
        (
            "A round is never shorter than 30 seconds.",
            &[("session_seconds", "min", 30.0)],
        ),
        (
            "A level always lasts 30 seconds.",
            &[("session_seconds", "eq", 30.0)],
        ),
        (
            "Each level has exactly 3 coins and lasts 60 seconds.",
            &[("session_seconds", "max", 60.0)],
        ),
        (
            "A round is precisely set to 30 seconds.",
            &[("session_seconds", "eq", 30.0)],
        ),
    ];
    for (text, expected) in rows {
        assert_eq!(kinds(text), expected, "{text}");
    }
}

#[test]
fn extract_numeric_claims_a_frame_rate_with_a_fraction_or_a_range() {
    let rows: [(&str, &str, f64); 9] = [
        ("Hold 59.94 fps on a console.", "min", 59.94),
        ("Target 30-60 fps.", "min", 30.0),
        ("Target 30–60 FPS.", "min", 30.0),
        ("Run between 30 and 60 fps.", "min", 30.0),
        ("30 ile 60 fps arasında çalışmalı.", "min", 30.0),
        ("Cap it at no more than 30-60 fps.", "max", 60.0),
        ("Stage 12 - 60 fps.", "min", 60.0),
        ("iPhone 12 – 60 fps.", "min", 60.0),
        ("Windows 11 - 60 fps.", "min", 60.0),
    ];
    for (text, comparator, value) in rows {
        assert_eq!(bounds(&claims(text)), [(comparator, value)], "{text}");
    }
}

#[test]
fn extract_numeric_claims_a_duration_or_a_levels_own_parts_are_not_the_level_count() {
    let rows: [(&str, &[f64]); 17] = [
        (
            "There are 40 levels. Matches are 90 second rounds.",
            &[40.0],
        ),
        ("Each level contains 5 waves.", &[]),
        ("Each match is 3 rounds.", &[]),
        ("Expect 6 waves per level.", &[]),
        ("A level has 4 puzzles.", &[]),
        ("There are 40 levels and 90 waves.", &[40.0]),
        ("Survive 30 waves.", &[30.0]),
        ("The game has 40 puzzles.", &[40.0]),
        ("A match-3 with a level editor and 200 puzzles.", &[200.0]),
        (
            "Each level is hand-crafted, and the game ships 50 puzzles.",
            &[50.0],
        ),
        (
            "Every level is unique and the game ships 50 puzzles.",
            &[50.0],
        ),
        (
            "The game ships 30 rounds. A tutorial teaches the basics in 2 stages.",
            &[30.0],
        ),
        (
            "The game has 100 waves. The demo includes 2 levels.",
            &[100.0],
        ),
        ("The demo includes 2 levels.", &[2.0]),
        (
            "After the tutorial, 40 levels follow. Survive 90 waves.",
            &[40.0],
        ),
        ("There is a tutorial and 40 levels, with 90 waves.", &[40.0]),
        ("Each level of the game has 5 waves.", &[]),
    ];
    for (text, expected) in rows {
        assert_eq!(counts(text), expected, "{text}");
    }
}
