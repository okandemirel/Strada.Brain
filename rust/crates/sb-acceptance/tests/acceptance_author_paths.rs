//! `campaign/acceptance-author-paths.test.ts`: the writer's compile repair reads a compile
//! error's file the way the judge does.

#![allow(clippy::unwrap_used)]

#[path = "author/fakes.rs"]
mod fakes;

use std::collections::HashSet;
use std::rc::Rc;

use fakes::*;
use sb_acceptance::campaign::acceptance_files::{AcceptanceTestInput, render_acceptance_file};
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::{ExpectedAcceptanceTest, attribute_run};

fn lantern(rid: &str, line: f64, text: &str) -> RequirementRow {
    row(rid, text, ("Lanterns", "2.2"), line, RequirementKind::Rule)
}

fn lit_check(row: &RequirementRow, member: &str) -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        rid: row.rid.clone(),
        body: Some(
            format!(
                "{NUNIT}.Assert.That(Service<global::Glow.ILamp>().{member}, {NUNIT}.Is.True);"
            )
            .as_str()
            .into(),
        ),
        ..AcceptanceCheckBody::default()
    }
}

#[test]
fn an_error_in_any_spelling_of_the_files_path_is_the_files_for_the_repair_as_for_the_judge() {
    let lit = lantern(
        "req-001-aaaaaaaaaaaa",
        4.0,
        "A lantern stays lit while the moth rests on it.",
    );
    let dim = lantern(
        "req-002-bbbbbbbbbbbb",
        9.0,
        "A lantern dims when the moth leaves it.",
    );
    let (lit_body, dim_body) = (lit_check(&lit, "Lit"), lit_check(&dim, "Dimm"));
    let rendered = render_acceptance_file(
        "m2",
        &[
            AcceptanceTestInput {
                row: &lit,
                check: &lit_body,
            },
            AcceptanceTestInput {
                row: &dim,
                check: &dim_body,
            },
        ],
    )
    .unwrap();
    let file = AcceptanceSource {
        milestone_id: "m2".to_owned(),
        path: rendered.path.clone(),
        sha256: rendered.sha256.clone(),
        source: rendered.source.clone(),
        writer: AcceptanceWriter {
            provider: "writer-co".to_owned(),
            model: "writer-model".to_owned(),
            independence: WriterIndependence::DifferentModel,
        },
        revisions: 1.0,
        tests: rendered.tests.clone(),
    };
    let text = rendered.source.to_string_lossy();
    let line = text.split('\n').position(|l| l.contains(".Dimm")).unwrap() + 1;
    let ctx = AcceptanceWriteContext {
        rows: Some(vec![lit.clone(), dim.clone()]),
        surface_digest: "".into(),
        ..ctx()
    };
    let reported = [
        // an absolute path
        format!("/Users/someone/Projects/Glow/{}", rendered.path),
        // another case
        rendered.path.to_lowercase(),
        // backslashes and a leading ./
        format!(".\\{}", rendered.path.replace('/', "\\")),
    ];
    for path in reported {
        let errors = vec![AcceptanceCompileError {
            path: path.as_str().into(),
            line: Some(line as f64),
            code: Some("CS1061".into()),
            message: "'ILamp' does not contain a definition for 'Dimm'".into(),
        }];
        // The judge charges it to this file's never-compiled check …
        let judged = attribute_run(
            &AcceptanceRunResult {
                refusal: Some(AcceptanceRefusal {
                    kind: AcceptanceRefusalKind::CountMismatch,
                    detail: "short".into(),
                }),
                revision: "r".to_owned(),
                acceptance_compile_errors: errors.clone(),
                ..AcceptanceRunResult::default()
            },
            &rendered
                .tests
                .iter()
                .map(|t| ExpectedAcceptanceTest {
                    test_name: t.test_name.as_str().into(),
                    path: rendered.path.as_str().into(),
                })
                .collect::<Vec<_>>(),
            &HashSet::new(),
        );
        let outcomes: Vec<_> = judged
            .tests
            .iter()
            .map(|(_, t)| t.outcome.as_str())
            .collect();
        assert_eq!(outcomes, ["check-fault", "check-fault"], "{path}");
        // … so the repair must ask about it, not skip it.
        let source = Rc::new(Providers::new(
            &[WRITER],
            honest(&[lit.clone(), dim.clone()]),
        ));
        let (writer, file, ctx) = (author(&source), file.clone(), ctx.clone());
        let result = run(async move { writer.repair_compile(&file, &errors, &ctx).await.unwrap() });
        let calls = source.calls.borrow();
        assert_eq!(calls.len(), 1, "{path}");
        assert_eq!(asked_rids(&calls[0].user), std::slice::from_ref(&dim.rid));
        assert_eq!(
            result.checks.iter().map(|c| &c.rid).collect::<Vec<_>>(),
            [&dim.rid]
        );
    }
}
