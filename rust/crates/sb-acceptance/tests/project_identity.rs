//! `project-identity.test.ts`, and the cases of `campaign-assumptions.test.ts` about what the
//! identity judge hands the store.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::project_identity::{
    IdentityVerdict, PROJECT_SETTINGS_PATH, ProjectIdentity, ScreenOrientation,
    identity_answers_spec, read_project_identity, spec_orientation,
};
use sb_js::json::{Object, Value};

fn settings(fields: &str) -> String {
    [
        "%YAML 1.1",
        "%TAG !u! tag:unity3d.com,2011:",
        "--- !u!129 &1",
        "PlayerSettings:",
        "  m_ObjectHideFlags: 0",
        fields,
    ]
    .join("\n")
}

fn read(fields: &str) -> ProjectIdentity {
    let text = settings(fields);
    read_project_identity("/p", &|_| Ok(text.clone())).unwrap()
}

fn ids(pairs: &[(&str, &str)]) -> Object {
    let mut out = Object::new();
    for (k, v) in pairs {
        out.insert(*k, Value::from(*v));
    }
    out
}

#[test]
fn reads_the_fields_a_store_submission_needs() {
    let identity = read(
        "  companyName: Harbor Works\n  productName: Harbor Light\n  defaultScreenOrientation: 1\n  applicationIdentifier:\n    Android: com.harborworks.harborlight\n    iPhone: com.harborworks.harborlight",
    );
    assert!(identity.read);
    assert_eq!(identity.company_name.as_deref(), Some("Harbor Works"));
    assert_eq!(identity.product_name.as_deref(), Some("Harbor Light"));
    assert_eq!(identity.orientation, Some(ScreenOrientation::Portrait));
    assert_eq!(
        identity.bundle_ids,
        ids(&[
            ("Android", "com.harborworks.harborlight"),
            ("iPhone", "com.harborworks.harborlight")
        ])
    );
}

#[test]
fn reads_unitys_own_default_company_as_nobody_having_set_one() {
    let identity = read("  companyName: DefaultCompany\n  applicationIdentifier: {}");
    assert_eq!(identity.company_name, None);
    assert!(identity.bundle_ids.is_empty());
}

#[test]
fn says_it_could_not_read_rather_than_reporting_empty_fields() {
    let identity = read_project_identity("/p", &|_| Err("ENOENT".to_owned())).unwrap();
    assert!(!identity.read);
    assert!(identity.why.unwrap().contains(PROJECT_SETTINGS_PATH));
}

#[test]
fn names_no_orientation_for_a_code_unity_does_not_define() {
    assert_eq!(read("  defaultScreenOrientation: 9").orientation, None);
    assert_eq!(read("  companyName: X").orientation, None);
    assert_eq!(
        read("  defaultScreenOrientation: 4").orientation,
        Some(ScreenOrientation::Auto)
    );
}

fn asked(text: &str) -> Option<ScreenOrientation> {
    spec_orientation(Some(text)).unwrap()
}

#[test]
fn reads_an_unambiguous_statement() {
    assert_eq!(
        asked("The game is portrait only."),
        Some(ScreenOrientation::Portrait)
    );
    assert_eq!(
        asked("Landscape, 16:9."),
        Some(ScreenOrientation::Landscape)
    );
}

#[test]
fn reads_nothing_from_a_document_that_names_both_or_neither() {
    assert_eq!(asked("Portrait on phones, landscape on tablets."), None);
    assert_eq!(asked("A raft drifts down a river."), None);
    assert_eq!(spec_orientation(None).unwrap(), None);
}

fn identity(company: bool, id: bool, orientation: ScreenOrientation) -> ProjectIdentity {
    ProjectIdentity {
        read: true,
        company_name: company.then(|| "Harbor Works".to_owned()),
        bundle_ids: if id {
            ids(&[("Android", "com.x.y")])
        } else {
            Object::new()
        },
        orientation: Some(orientation),
        ..ProjectIdentity::default()
    }
}

fn judge(identity: &ProjectIdentity, gdd: &str, handheld: bool) -> IdentityVerdict {
    identity_answers_spec(identity, Some(gdd), handheld).unwrap()
}

#[test]
fn refuses_a_handheld_delivery_with_no_company_name_and_no_identifier() {
    let verdict = judge(
        &identity(false, false, ScreenOrientation::Portrait),
        "Portrait only.",
        true,
    );
    let refusal = verdict.refusal.unwrap();
    for part in [
        "handheld",
        "companyName",
        "applicationIdentifier",
        PROJECT_SETTINGS_PATH,
    ] {
        assert!(refusal.contains(part), "{part}");
    }
}

#[test]
fn discloses_the_same_gap_without_refusing_when_no_handheld_platform_is_asked_for() {
    let verdict = judge(
        &identity(false, false, ScreenOrientation::Landscape),
        "Windows, landscape.",
        false,
    );
    assert_eq!(verdict.refusal, None);
    assert!(verdict.lines.join("\n").contains("no handheld platform"));
}

#[test]
fn refuses_an_orientation_the_document_states_and_the_project_contradicts() {
    let verdict = judge(
        &identity(true, true, ScreenOrientation::Landscape),
        "Portrait only.",
        true,
    );
    let refusal = verdict.refusal.unwrap();
    assert!(refusal.contains("asks for portrait"));
    assert!(refusal.contains("set to landscape"));
}

#[test]
fn takes_auto_rotation_as_answering_a_portrait_document() {
    let verdict = judge(
        &identity(true, true, ScreenOrientation::Auto),
        "Portrait only.",
        true,
    );
    assert_eq!(verdict.refusal, None);
}

#[test]
fn calls_an_orientation_the_document_never_states_an_assumption_not_a_defect() {
    let verdict = judge(
        &identity(true, true, ScreenOrientation::Landscape),
        "A raft drifts down a river.",
        true,
    );
    assert_eq!(verdict.refusal, None);
    assert!(verdict.lines.join("\n").contains("assumption"));
}

#[test]
fn refuses_nothing_it_could_not_measure_and_says_the_measurement_did_not_happen() {
    let unread = ProjectIdentity {
        why: Some("no file".to_owned()),
        ..ProjectIdentity::default()
    };
    let verdict = judge(&unread, "Portrait only.", true);
    assert_eq!(verdict.refusal, None);
    assert!(!verdict.measured);
    assert!(verdict.lines[0].contains("NOT measured"));
}

#[test]
fn says_it_measured_whenever_the_file_was_read_refusal_or_not() {
    let bare = identity(false, false, ScreenOrientation::Portrait);
    assert!(judge(&bare, "Portrait only.", true).measured);
    let wrong = identity(true, true, ScreenOrientation::Landscape);
    assert!(judge(&wrong, "Portrait only.", true).measured);
}

fn assumed(fields: ProjectIdentity, gdd: &str, handheld: bool) -> IdentityVerdict {
    judge(
        &ProjectIdentity {
            read: true,
            ..fields
        },
        gdd,
        handheld,
    )
}

#[test]
fn names_the_orientation_it_shipped_when_the_document_states_none() {
    let verdict = assumed(
        ProjectIdentity {
            company_name: Some("W".to_owned()),
            bundle_ids: ids(&[("Android", "a.b")]),
            orientation: Some(ScreenOrientation::Landscape),
            ..ProjectIdentity::default()
        },
        "A raft drifts down a river.",
        true,
    );
    let [only] = &verdict.assumptions[..] else {
        panic!("one assumption");
    };
    assert_eq!(
        (only.kind.as_str(), only.what.as_str(), only.value.as_str()),
        ("platform", "screen orientation", "landscape")
    );
    assert!(only.why.contains("states no orientation"));
}

#[test]
fn names_shipping_without_an_application_identity_on_a_desktop_document() {
    let verdict = assumed(
        ProjectIdentity {
            orientation: Some(ScreenOrientation::Landscape),
            ..ProjectIdentity::default()
        },
        "Windows, landscape.",
        false,
    );
    assert!(
        verdict
            .assumptions
            .iter()
            .any(|a| a.what == "application identity")
    );
}

#[test]
fn assumes_nothing_where_the_document_decided() {
    let verdict = assumed(
        ProjectIdentity {
            company_name: Some("W".to_owned()),
            bundle_ids: ids(&[("Android", "a.b")]),
            orientation: Some(ScreenOrientation::Portrait),
            ..ProjectIdentity::default()
        },
        "Portrait only. Android.",
        true,
    );
    assert!(verdict.assumptions.is_empty());
}

#[test]
fn assumes_nothing_it_could_not_measure() {
    let verdict = judge(&ProjectIdentity::default(), "Portrait only.", true);
    assert!(verdict.assumptions.is_empty());
}
