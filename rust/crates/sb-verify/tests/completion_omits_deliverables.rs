//! `src/agents/autonomy/completion-omits-deliverables.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_verify::agents::autonomy::completion_review::completion_omits_named_deliverables;

fn task() -> String {
    [
        "Finish the hilltop weather-station simulator; Station_Spec.md is the reference.",
        "",
        "Open items from the last review:",
        "1. A PlayMode test that runs a storm front past the station and checks the logged gusts.",
        "2. WindVane: 0 files. Wind direction is never sampled.",
        "3. Barometer drift: readings are taken once at start-up and never corrected.",
        "4. Uplink retry with backoff after the modem drops its link.",
        "5. Solar charge model: the battery level is a constant.",
    ]
    .join("\n")
}

fn omits(task: &str, draft: &str) -> Vec<String> {
    let (task, draft): (JsString, JsString) = (task.into(), draft.into());
    completion_omits_named_deliverables(Some(&task), Some(&draft))
        .unwrap()
        .iter()
        .map(JsString::to_string_lossy)
        .collect()
}

fn nothing(task: &str, draft: &str) {
    assert_eq!(omits(task, draft), Vec::<String>::new(), "{draft}");
}

#[test]
fn names_the_deliverables_a_completion_claim_walked_past() {
    let missing = omits(
        &task(),
        "Done. Barometer drift is corrected every ten minutes and the uplink backoff doubles per retry.",
    );
    let has = |name: &str| missing.iter().any(|m| m == name);

    assert!(has("WindVane"));
    assert!(has("Solar charge model"));
    assert!(missing.iter().any(|m| m.contains("PlayMode test")));
    assert!(!has("Barometer drift"));
    assert!(!has("Uplink retry with backoff"));
}

#[test]
fn stays_silent_when_every_deliverable_is_accounted_for() {
    let draft = [
        "Done. The WindVane driver samples direction once a second, barometer drift is corrected",
        "against the reference sensor, the uplink retries with backoff, the solar charge model drains",
        "the battery overnight, and a PlayMode test runs a storm front past the station.",
    ]
    .join(" ");
    nothing(&task(), &draft);
}

#[test]
fn accepts_a_deliverable_that_is_named_and_reported_blocked() {
    let draft = [
        "Done with what I could reach: the WindVane driver, barometer drift, uplink backoff and the solar",
        "charge model are in. The PlayMode test is blocked: the simulator scene will not load in batch mode here.",
    ]
    .join(" ");
    nothing(&task(), &draft);
}

#[test]
fn does_not_fire_on_a_draft_that_never_claims_completion() {
    nothing(
        &task(),
        "Wiring the anemometer next; no item on the list is closed yet.",
    );
}

#[test]
fn does_not_fire_on_a_task_that_lists_nothing() {
    nothing(
        "Fix the compile error in Anemometer.cs.",
        "Done. Fixed the compile error.",
    );
}

#[test]
fn treats_wind_vane_wind_vane_and_windvane_as_the_same_word() {
    for spelling in [
        "wind-vane",
        "wind vane",
        "windvane",
        "WindVane",
        "Wind Vane",
    ] {
        let draft = format!(
            "Done. The {spelling} driver, barometer drift, uplink backoff, the solar charge model and the PlayMode test are all in."
        );
        nothing(&task(), &draft);
    }
}

#[test]
fn needs_two_listed_deliverables_before_it_objects_to_anything() {
    nothing(
        "Finish the station.\n- WindVane: 0 files. Sample the wind direction.",
        "Done. Fixed the build.",
    );
}

#[test]
fn reads_play_mode_as_the_playmode_deliverable() {
    let draft = [
        "Done. The WindVane driver, barometer drift, uplink backoff and the solar charge model are in,",
        "and the Play Mode test runs a storm front past the station.",
    ]
    .join(" ");
    nothing(&task(), &draft);
}

#[test]
fn does_not_quote_a_sentence_fragment_back_as_if_it_were_a_name() {
    let task = [
        "- Tide tables load but never reach the chart view.",
        "- A PlayMode test that plots one full tide cycle.",
    ]
    .join("\n");
    assert_eq!(
        omits(&task, "Done. Everything builds."),
        ["Tide tables load", "A PlayMode test"]
    );
}
