//! The phone builds that failed. What the boot stage makes of the builder's answer
//! (`buildEvidenceFromToolResult`) is the original's own, recorded
//! (`fixtures/sb-campaign/W9-CAMT3/record-failed-builds.ts`).

use std::path::Path;

use sb_replay::Outcome;

use super::*;

const TIDE: &str = "Assets/Scripts/Shell.cs(4,2): error CS0103: The name 'Tide' does not exist in the current context";
const OTHER: &str = if cfg!(target_os = "macos") {
    "android"
} else {
    "ios"
};

/// `failedBuild(runId, …)`: the recorded evidence of that name, stamped for this run.
fn failed_build(name: &str, run_id: &str) -> PlayerBuildEvidence {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAMT3/failed-builds.json");
    let cases = sb_replay::load(&path).unwrap();
    let case = cases.iter().find(|case| case.name == name).unwrap();
    let Outcome::Ok(said) = &case.expect else {
        panic!("{name} did not answer");
    };
    let said = said.as_object().unwrap();
    // A property left undefined is an absent one.
    let text = |key: &str| said.get(key).and_then(|v| v.as_str()).cloned();
    let number = |key: &str| said.get(key).and_then(|v| v.as_number());
    let reasons = said.get("reasons").and_then(|v| v.as_array()).unwrap();
    PlayerBuildEvidence {
        ran: said.get("ran").and_then(|v| v.as_bool()).unwrap(),
        ok: said.get("ok").and_then(|v| v.as_bool()),
        reasons: Some(reasons.iter().filter_map(|v| v.as_str().cloned()).collect()),
        target: text("target"),
        ios_sdk: text("iosSdk"),
        builder_exit_code: number("builderExitCode"),
        duration_ms: number("durationMs"),
        scenes: number("scenes"),
        detail: text("detail"),
        measured_at: text("measuredAt"),
        receipt: text("receipt").map(|r| {
            r.to_string_lossy()
                .replace("RUN-ID", run_id)
                .as_str()
                .into()
        }),
        ..PlayerBuildEvidence::default()
    }
}

/// `noModule(runId, platform, sdk)`.
fn no_module(platform: &str, sdk: Option<&str>, run_id: &str) -> PlayerBuildEvidence {
    let simulator = if sdk.is_some() { ", simulator" } else { "" };
    failed_build(&format!("no {platform} module{simulator}"), run_id)
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > falls back to the ordinary build when the simulator export states no SDK (an older Strada.Core)
#[test]
fn falls_back_to_the_ordinary_build_when_the_export_states_no_sdk() {
    run_case(|h| async move {
        let root = h.project_root.clone();
        let answers: Answers = Rc::new(move |platform, sdk, run_id| {
            (platform == "ios").then(|| match sdk {
                None => phone(&root, "ios", None),
                Some(_) => failed_build("no SDK stated", run_id),
            })
        });
        let r = phone_route(&h, IOS_ONLY, answers, Route::default()).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert_eq!(asked_of(&r), ["project", "ios-simulator", "ios"]);
        let out = format!("{}/Builds/ios", h.project_root);
        assert_eq!(r.w.installs.borrow()[0], (out, "ios".to_owned()));
        assert!(!text.contains("PHONE BUILD FAILED"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > tries the other phone platform when the Editor has no module for the first
#[test]
fn tries_the_other_phone_platform_when_there_is_no_module_for_the_first() {
    run_case(|h| async move {
        let answers: Answers = Rc::new(|platform, sdk, run_id| {
            (platform == PREFERRED).then(|| no_module(PREFERRED, sdk, run_id))
        });
        let r = phone_route(&h, NO_SYSTEM, answers, Route::default()).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert_eq!(
            asked_of(&r),
            ["project", asked_for(PREFERRED), asked_for(OTHER)]
        );
        assert_eq!(platforms(&r.w.installs), [OTHER]);
        assert!(text.contains(&format!("names no system, so {OTHER} was chosen")));
        assert!(text.contains(&format!("the {PREFERRED} build support module is missing")));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > delivers, saying which phone build was not made and how to get it, when neither module is there
#[test]
fn delivers_saying_which_phone_build_was_not_made_when_neither_module_is_there() {
    run_case(|h| async move {
        let answers: Answers = Rc::new(|platform, sdk, run_id| {
            ["android", "ios"]
                .contains(&platform)
                .then(|| no_module(platform, sdk, run_id))
        });
        let r = phone_route(&h, NO_SYSTEM, answers, Route::default()).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert!(r.w.installs.borrow().is_empty());
        assert!(text.contains("names no system, and NO PHONE BUILD was made"));
        assert!(text.contains("the android build support module is missing"));
        assert!(text.contains("the ios build support module is missing"));
        assert!(text.contains("Unity Hub"));
    });
}

fn failure_kinds(h: &Harness, id: &str) -> Vec<String> {
    last_milestone(h, id)
        .evidence
        .delivery_failure_kinds
        .unwrap()
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > gives the worker the compiler's words when a build the document names fails
#[test]
fn gives_the_worker_the_compilers_words_when_a_named_build_fails() {
    run_case(|h| async move {
        let answers: Answers = Rc::new(|platform, _, run_id| {
            (platform == "windows").then(|| failed_build("compiler, windows", run_id))
        });
        let gdd = "# GDD\n\nA tide-pool sorting game for Windows.";
        let r = phone_route(&h, gdd, answers, Route::default()).await;
        settle_final(&h, &r.w.id).await;
        h.wait_submitted(4).await;
        assert!(h.tasks().prompt(3).contains("PLAYER BUILD FAILED"));
        assert!(h.tasks().prompt(3).contains(TIDE));
        let build = last_milestone(&h, &r.w.id).evidence.build_verdict.unwrap();
        assert!(build.ran);
        assert_eq!(build.ok, Some(false));
        assert!(failure_kinds(&h, &r.w.id).contains(&"buildBroken".to_owned()));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > sends a phone build that fails for the game's own reasons back to work with its errors
#[test]
fn sends_a_phone_build_that_fails_back_to_work_with_its_errors() {
    run_case(|h| async move {
        let broken = Rc::new(Cell::new(true));
        let (root, failing) = (h.project_root.clone(), broken.clone());
        let answers: Answers = Rc::new(move |platform, sdk, run_id| {
            (platform == "ios").then(|| {
                if failing.get() {
                    failed_build("compiler, simulator", run_id)
                } else {
                    phone(&root, "ios", sdk)
                }
            })
        });
        let r = phone_route(&h, IOS_ONLY, answers, Route::default()).await;
        let id = r.w.id.clone();
        settle_final(&h, &id).await;
        h.wait_submitted(4).await;
        assert!(h.tasks().prompt(3).contains("PHONE BUILD FAILED"));
        assert!(h.tasks().prompt(3).contains(TIDE));
        assert!(h.tasks().prompt(3).contains(r#"iosSdk "simulator""#));
        assert_eq!(state(&h, &id), CampaignState::Executing);
        assert!(proofs_missing(&h, &id).contains("the ios one failed"));
        assert!(failure_kinds(&h, &id).contains(&"buildBroken".to_owned()));
        broken.set(false);
        settle_final(&h, &id).await;
        assert!(
            delivered(&h, &id)
                .await
                .contains("ON A DEVICE (ios): installed and ran")
        );
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > is not delivered while the phone build keeps failing, and the report says it failed
#[test]
fn is_not_delivered_while_the_phone_build_keeps_failing() {
    run_case(|h| async move {
        let answers: Answers = Rc::new(|platform, _, run_id| {
            (platform == "ios").then(|| failed_build("compiler again, simulator", run_id))
        });
        let r = phone_route(&h, IOS_ONLY, answers, Route::default()).await;
        settle_while_executing(&h, &r.w.id).await;
        assert_ne!(state(&h, &r.w.id), CampaignState::Done);
        h.wait_for(|| report(&h).contains("ios was chosen and its build FAILED"))
            .await;
    });
}
