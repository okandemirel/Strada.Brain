//! `src/campaign/compile-gate.test.ts`: the delivery gate asks the compiler.

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::model::CampaignState;
use sb_contracts::AppError;

use crate::campaign::campaign_manager::scope_service::CompileVerdict;

use super::super::manager::VerifyCompile;
use super::{CampaignManager, Rig, cell, js, milestone, run_test};

fn verdict(ok: bool, ran: bool, errors: Option<f64>, detail: Option<&str>) -> CompileVerdict {
    CompileVerdict {
        ok,
        receipt: None,
        ran,
        errors,
        detail: detail.map(js),
        refused: None,
    }
}

fn answers(verdict: CompileVerdict) -> VerifyCompile {
    Rc::new(move |_, _| {
        let verdict = verdict.clone();
        Box::pin(async move { Ok(verdict) })
    })
}

async fn measure(verify: Option<VerifyCompile>) -> CompileVerdict {
    let rig = Rig::new("");
    std::fs::create_dir_all(rig.path("Assets")).unwrap();
    let mut options = rig.options();
    options.verify_compile = verify;
    CampaignManager::new(options)
        .measure_compile(None, None)
        .await
}

fn detail(v: &CompileVerdict) -> String {
    v.detail.as_ref().unwrap().to_string_lossy()
}

#[test]
fn a_missing_verifier_is_not_a_pass() {
    run_test(async {
        let v = measure(None).await;
        assert!(!v.ran);
        assert!(!v.ok);
        assert!(detail(&v).contains("no compile verifier"));
    });
}

#[test]
fn a_verifier_that_throws_is_not_a_pass_either() {
    run_test(async {
        let dies: VerifyCompile =
            Rc::new(|_, _| Box::pin(async { Err(AppError::new("bridge died")) }));
        let v = measure(Some(dies)).await;
        assert!(!v.ran);
        assert!(!v.ok);
        assert!(detail(&v).contains("bridge died"));
    });
}

#[test]
fn carries_the_error_count_through_when_the_compiler_answers() {
    run_test(async {
        let asked = verdict(false, true, Some(5.0), Some("5 error(s)"));
        let v = measure(Some(answers(asked.clone()))).await;
        assert_eq!(
            (v.ok, v.ran, v.errors, v.detail),
            (asked.ok, asked.ran, asked.errors, asked.detail)
        );
    });
}

#[test]
fn a_clean_compile_passes() {
    run_test(async {
        let v = measure(Some(answers(verdict(true, true, Some(0.0), None)))).await;
        assert!(v.ok);
        assert!(v.ran);
    });
}

#[test]
fn does_not_let_one_projects_verifier_be_asked_about_another_root() {
    run_test(async {
        let rig = Rig::new("");
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let asked = seen.clone();
        let mut options = rig.options();
        options.verify_compile = Some(Rc::new(move |root, _| {
            asked.borrow_mut().push(root);
            Box::pin(async { Ok(verdict(true, true, None, None)) })
        }));
        CampaignManager::new(options)
            .measure_compile(None, None)
            .await;
        assert_eq!(*seen.borrow(), std::slice::from_ref(&rig.project));
    });
}

async fn render(json: &str) -> String {
    let rig = Rig::new("");
    let mut campaign = rig.campaign("c1", CampaignState::Executing);
    campaign.gdd_path = Some("docs/G.md".into());
    campaign.milestones = vec![milestone(json)];
    let mut options = rig.options();
    options.max_milestone_attempts = Some(2.0);
    CampaignManager::new(options)
        .build_delivery_report(&cell(campaign), false)
        .await
        .unwrap()
        .to_string_lossy()
}

fn sprint(verdict: &str) -> String {
    format!(r#"{{"id":"m1","title":"Sprint 1","status":"green","compileVerdict":{verdict}}}"#)
}

#[test]
fn prints_does_not_compile_with_the_count() {
    run_test(async {
        let r = render(&sprint(
            r#"{"ok":false,"ran":true,"errors":5,"detail":"5 error(s)"}"#,
        ))
        .await;
        assert!(r.contains("DOES NOT COMPILE (5 errors)"), "{r}");
        assert!(r.contains("did not compile"));
    });
}

#[test]
fn prints_not_measured_rather_than_staying_silent() {
    run_test(async {
        let r = render(&sprint(
            r#"{"ok":false,"ran":false,"detail":"no verifier"}"#,
        ))
        .await;
        assert!(r.contains("compile NOT measured"), "{r}");
        assert!(r.contains("never compiled at the delivery gate"));
    });
}

#[test]
fn says_so_when_it_compiles() {
    run_test(async {
        let r = render(&sprint(r#"{"ok":true,"ran":true,"errors":0}"#)).await;
        assert!(r.contains("compiles"), "{r}");
    });
}
