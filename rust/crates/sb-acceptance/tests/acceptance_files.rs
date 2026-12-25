//! `campaign/acceptance-files.test.ts`, case by case: rendering, the lint and the harness. The
//! cases on a project's tree are in `acceptance_files_disk.rs`.

#![allow(clippy::unwrap_used)]

mod acc3_project;

use acc3_project::*;
use sb_acceptance::campaign::acceptance_files::*;
use sb_acceptance::campaign::scope_types::*;
use sb_js::json;
use sb_js::{JsString, len16};

fn refused_only_for(result: &AcceptanceLintResult, why: &str) {
    assert!(!result.ok);
    assert!(matches(&result.problems.join("\n"), why), "{result:?}");
    assert!(
        result.problems.iter().all(|p| !p.contains("from the root")),
        "{result:?}"
    );
}

fn lint_with(body: &str, over: impl Fn(&mut RequirementRow)) -> AcceptanceLintResult {
    let mut r = row();
    over(&mut r);
    let c = AcceptanceCheckBody {
        rid: r.rid.clone(),
        body: Some(body.into()),
        ..Default::default()
    };
    lint_acceptance_body(&r, &c).unwrap()
}

fn lint(body: &str) -> AcceptanceLintResult {
    lint_with(body, |_| {})
}

fn accepted(result: &AcceptanceLintResult) {
    assert!(result.ok && result.problems.is_empty(), "{result:?}");
}

fn unrooted(source: &str, allowed: &[&str]) -> Vec<String> {
    let opts = UnrootedNamesOptions {
        allowed,
        ..Default::default()
    };
    unrooted_names(&source.into(), &opts).unwrap()
}

fn source_of(rendered: &RenderedAcceptanceFile) -> String {
    rendered.source.to_utf8().unwrap()
}

fn usings(source: &str) -> Vec<&str> {
    source
        .split('\n')
        .filter(|l| l.trim_start().starts_with("using "))
        .collect()
}

const LINQ_USING: &str = "    using static global::System.Linq.Enumerable;";

// ---- renderAcceptanceFile --------------------------------------------------------------------------

#[test]
fn renders_the_exact_file() {
    let rendered = render("m1", &[(row(), good_rule_check())]).unwrap();
    assert_eq!(rendered.path, "Assets/StradaAcceptance/Acceptance_M1.cs");
    let source = source_of(&rendered);
    // The first line stamps the rest, so a later restore can tell the system's own bytes from an
    // edit.
    let body = source.split_once('\n').unwrap().1;
    assert_eq!(source, stamped_like(body));
    let expected = [
        "// Strada acceptance checks for milestone \"m1\".",
        "// System-owned: Strada.Brain writes this file from the approved GDD and restores the",
        "// stored bytes before every commit and measurement. Edits are reverted and reported.",
        "// Every type is spelled from the root (global::); the file imports only LINQ's extension methods.",
        "",
        "namespace Strada.Acceptance.M1",
        "{",
        LINQ_USING,
        "",
        "    [global::NUnit.Framework.TestFixture, global::NUnit.Framework.Category(\"StradaAcceptance\")]",
        "    public sealed class Acceptance_M1 : global::Strada.Acceptance.AcceptanceFixture",
        "    {",
        "        // REQ req-007-a1b2c3d4e5f6 — The player must reach the exit within 90 seconds.",
        "        [global::UnityEngine.TestTools.UnityTest, global::NUnit.Framework.Timeout(120000)]",
        "        public global::System.Collections.IEnumerator R007_a1b2c3()",
        "        {",
        "            yield return Boot();",
        "            yield return StartSessionForSetup(1);",
        "            yield return Until(() => Driver.Outcome != global::Strada.Core.Play.PlaythroughOutcome.None, 95f);",
        "            global::NUnit.Framework.Assert.That(Driver.Outcome, global::NUnit.Framework.Is.EqualTo(global::Strada.Core.Play.PlaythroughOutcome.Won));",
        "        }",
        "    }",
        "}",
        "",
    ]
    .join("\n");
    assert_eq!(body, expected);
    assert_eq!(rendered.sha256, sha256(&source));
    assert_eq!(
        rendered.tests,
        [AcceptanceTestRef {
            rid: "req-007-a1b2c3d4e5f6".to_owned(),
            test_name: "Strada.Acceptance.M1.Acceptance_M1.R007_a1b2c3".to_owned(),
            body_sha: check_body_sha(&good_rule_check()),
            // What the check itself named, so the row's construct is evidence.
            constructs: Some(vec![
                "Strada.Core.Play.PlaythroughOutcome.None".to_owned(),
                "Strada.Core.Play.PlaythroughOutcome.Won".to_owned()
            ]),
            writer: None,
            check: None,
        }]
    );
    assert!(is_acceptance_test_name(&rendered.tests[0].test_name));
}

#[test]
fn asserts_a_constant_or_range_row_against_the_rows_bounds() {
    let c = AcceptanceCheckBody {
        setup: Some("yield return StartSessionForSetup(1);".into()),
        // The model's own numbers inside its observation must not become the assertion.
        ..observe(
            &constant_row().rid,
            "Service<global::Game.Movement.IJumpRules>().CoyoteSeconds * 1.0",
        )
    };
    let source = source_of(&render("m2", &[(constant_row(), c)]).unwrap());
    assert!(source.contains("            double observed = (double)(Service<global::Game.Movement.IJumpRules>().CoyoteSeconds * 1.0);"));
    assert!(source.contains(
        "            global::NUnit.Framework.Assert.That(observed, global::NUnit.Framework.Is.InRange(0.14d, 0.22d), \"req-012-0123456789ab: Coyote time is 0.14–0.22 s.\");"
    ));
    // Exactly one assertion, and it is the system's.
    assert_eq!(source.matches("Assert.").count(), 1);
}

#[test]
fn spells_every_name_the_system_writes_from_the_root() {
    let c = AcceptanceCheckBody {
        // A local named after NUnit's class must not take the system's assertion over either.
        setup: Some("int Is = 3;".into()),
        ..observe(
            &constant_row().rid,
            "Service<global::Game.Movement.IJumpRules>().CoyoteSeconds",
        )
    };
    let rule = AcceptanceCheckBody {
        rid: "req-020-feedfacecafe".to_owned(),
        ..good_rule_check()
    };
    let other = RequirementRow {
        rid: "req-020-feedfacecafe".to_owned(),
        span: RowSpan {
            start: 900.0,
            end: 950.0,
        },
        ..row()
    };
    let source = source_of(&render("m2", &[(constant_row(), c), (other, rule)]).unwrap());
    let walk = |text: &str| unrooted(text, &ACCEPTANCE_HARNESS_MEMBERS);
    assert!(walk(&source).is_empty());
    assert_eq!(usings(&source), [LINQ_USING]);
    assert!(source.contains("            double observed = (double)(Service<global::Game.Movement.IJumpRules>().CoyoteSeconds);"));
    assert!(source.contains(
        "            global::NUnit.Framework.Assert.That(observed, global::NUnit.Framework.Is.InRange(0.14d, 0.22d), \"req-012-0123456789ab: Coyote time is 0.14–0.22 s.\");"
    ));
    let bare = |from: &str, to: &str| walk(&source.replacen(from, to, 1));
    assert_eq!(
        bare(
            "global::NUnit.Framework.Assert.That(observed",
            "Assert.That(observed"
        ),
        ["Assert"]
    );
    assert_eq!(bare("double observed", "var observed"), ["var"]);
    assert_eq!(
        bare("[global::UnityEngine.TestTools.UnityTest,", "[UnityTest,"),
        ["UnityTest"]
    );
    assert_eq!(
        bare(
            ": global::Strada.Acceptance.AcceptanceFixture",
            ": AcceptanceFixture"
        ),
        ["AcceptanceFixture"]
    );
}

#[test]
fn closes_the_observation_on_its_own_line_when_it_ends_in_a_comment() {
    let rid = constant_row().rid;
    let commented = observe(
        &rid,
        "Service<global::Game.IJumpRules>().CoyoteSeconds // seconds",
    );
    accepted(&lint_acceptance_body(&constant_row(), &commented).unwrap());
    let source = |c: AcceptanceCheckBody| source_of(&render("m2", &[(constant_row(), c)]).unwrap());
    assert!(source(commented).contains("            double observed = (double)(Service<global::Game.IJumpRules>().CoyoteSeconds // seconds\n            );\n"));
    // Read as the compiler reads it: with comments gone, the observation still closes before the
    // system's assertion.
    let multi = observe(
        &rid,
        "Service<global::Game.IJumpRules>()\n    .CoyoteSeconds /* raw */ // seconds",
    );
    let code = replace_all(&source(multi), r"\/\/.*$", "gm", "");
    let code = replace_all(&code, r"\/\*[\s\S]*?\*\/", "g", "");
    assert!(matches(
        &code,
        r"double observed = \(double\)\(Service<global::Game\.IJumpRules>\(\)\s*\.CoyoteSeconds\s*\);\s*global::NUnit\.Framework\.Assert\.That\(observed,"
    ));
    // Two slashes inside a string are not a comment: the observation stays on one line.
    let quoted = observe(&rid, "Service<global::Game.ILinks>().Count(\"a//b\")");
    assert!(source(quoted).contains(
        "            double observed = (double)(Service<global::Game.ILinks>().Count(\"a//b\"));\n"
    ));
}

fn numbered(
    rid: &str,
    kind: RequirementKind,
    text: &str,
    bounds: RequirementBounds,
) -> RequirementRow {
    RequirementRow {
        rid: rid.to_owned(),
        kind,
        text: text.into(),
        bounds: Some(bounds),
        ..row()
    }
}

fn exact(value: f64, tolerance: f64) -> RequirementBounds {
    RequirementBounds::Exact {
        value,
        tolerance,
        unit: None,
    }
}

#[test]
fn writes_exact_values_with_tolerance_and_one_sided_or_exclusive_bounds() {
    use RequirementKind::{Constant, Range as Ranged};
    let ping = numbered(
        "req-001-aaaaaaaaaaaa",
        Constant,
        "Sonar ping interval is 4.5 s.",
        exact(4.5, 0.01),
    );
    let at_least = numbered(
        "req-002-bbbbbbbbbbbb",
        Ranged,
        "At least 3 divers in the crew.",
        range(Some(3.0), None, false),
    );
    let below = numbered(
        "req-003-cccccccccccc",
        Ranged,
        "Under 2 s, over 1 s.",
        range(Some(1.0), Some(2.0), true),
    );
    let checks = [
        observe(
            &ping.rid,
            "Service<global::Game.ISonar>().PingIntervalSeconds",
        ),
        observe(&at_least.rid, "Service<global::Game.ICrew>().Divers"),
        observe(&below.rid, "Service<global::Game.ITimer>().Seconds"),
    ];
    let [a, b, c] = checks;
    let source = source_of(&render("m3", &[(ping, a), (at_least, b), (below, c)]).unwrap());
    assert!(source.contains("Is.EqualTo(4.5d).Within(0.01d)"));
    assert!(source.contains("Is.GreaterThanOrEqualTo(3d)"));
    assert!(source.contains("Is.GreaterThan(1d).And.LessThan(2d)"));
}

#[test]
fn keeps_a_gdd_line_break_quote_or_backslash_inside_the_comment_and_the_message_string() {
    let tricky = numbered(
        "req-004-dddddddddddd",
        RequirementKind::Constant,
        "Speed \"max\" is 5\\s\nline two\u{2028}Assert.Pass();",
        exact(5.0, 0.0),
    );
    let c = observe(&tricky.rid, "Service<global::Game.ISpeed>().Max");
    let source = source_of(&render("m4", &[(tricky, c)]).unwrap());
    // Every line of the verbatim text stays a comment line.
    assert!(source.contains("        // REQ req-004-dddddddddddd — Speed \"max\" is 5\\s\n        //     line two\n        //     Assert.Pass();"));
    assert!(source.contains(
        "\"req-004-dddddddddddd: Speed \\\"max\\\" is 5\\\\s\\nline two\\u2028Assert.Pass();\""
    ));
    assert!(
        source
            .split('\n')
            .all(|l| !l.trim_start().starts_with("Assert.Pass"))
    );
}

#[test]
fn chooses_unique_names_in_a_file_and_names_the_file_after_the_milestone() {
    let spanned = |rid: &str, start: f64| RequirementRow {
        rid: rid.to_owned(),
        span: RowSpan {
            start,
            end: start + 10.0,
        },
        ..row()
    };
    let a = spanned("req-010-abcdef000001", 10.0);
    let b = spanned("req-010-abcdef000002", 30.0);
    let c = |rid: &str| {
        body_check(
            rid,
            &format!("{NUNIT}.Assert.That(Driver.IsSessionActive, {NUNIT}.Is.False);"),
        )
    };
    let mut tests = [(b.clone(), c(&b.rid)), (a.clone(), c(&a.rid))];
    let first = render("m5-tb1", &tests).unwrap();
    tests.reverse();
    let second = render("m5-tb1", &tests).unwrap();
    assert_eq!(first.source, second.source);
    assert_ne!(first.tests[0].test_name, first.tests[1].test_name);
    // GDD order, whatever order the writer answered in.
    assert_eq!([&first.tests[0].rid, &first.tests[1].rid], [&a.rid, &b.rid]);
    assert!(matches(
        &acceptance_ident("m5-tb1"),
        r"^[A-Za-z][A-Za-z0-9_]*$"
    ));
    assert_ne!(acceptance_ident("m5-tb1"), acceptance_ident("m5_tb1"));
    // Capitalizing is a change of spelling too.
    assert_eq!(acceptance_ident("m5"), "M5");
    assert_ne!(acceptance_ident("M5"), acceptance_ident("m5"));
    assert_eq!(
        acceptance_file_path("m5-tb1"),
        format!(
            "{ACCEPTANCE_DIR}/Acceptance_{}.cs",
            acceptance_ident("m5-tb1")
        )
    );
}

#[test]
fn refuses_to_render_what_it_cannot_make_honest() {
    let message = |tests: &[(RequirementRow, AcceptanceCheckBody)]| {
        render("m1", tests).unwrap_err().to_string()
    };
    let numeric = body_check(
        &constant_row().rid,
        &format!("{NUNIT}.Assert.That(1, {NUNIT}.Is.EqualTo(1));"),
    );
    assert!(message(&[(constant_row(), numeric)]).contains("observe"));
    let mismatched = AcceptanceCheckBody {
        rid: "req-999-000000000000".to_owned(),
        ..good_rule_check()
    };
    assert!(message(&[(row(), mismatched)]).contains("rid"));
    let twice = [(row(), good_rule_check()), (row(), good_rule_check())];
    assert!(message(&twice).contains("twice"));
}

// ---- lintAcceptanceBody ----------------------------------------------------------------------------

#[test]
fn accepts_a_body_that_observes_the_game_and_asserts_on_it() {
    accepted(&lint_acceptance_body(&row(), &good_rule_check()).unwrap());
}

#[test]
fn rejects_a_reflection_only_guardrail() {
    let result = lint("Assert.That(typeof(IHull).GetProperties().Length, Is.GreaterThan(2));");
    assert!(!result.ok);
    assert!(result.problems.join("\n").contains("reflection"));
}

#[test]
fn rejects_reflection_laundered_through_a_local_and_literal_only_assertions() {
    refused_only_for(
        &lint(&format!(
            "var n = typeof(global::Game.Diving.Hull).GetInterfaces().Length;\n{NUNIT}.Assert.That(n, {NUNIT}.Is.GreaterThan(0));"
        )),
        "reflection",
    );
    refused_only_for(
        &lint(&format!(
            "{NUNIT}.Assert.AreEqual(\"Mover\", Service<global::Game.IMover>().GetType().Name);"
        )),
        "reflection",
    );
    refused_only_for(
        &lint(&format!(
            "{NUNIT}.Assert.IsTrue(typeof(global::Game.IMover).IsAssignableFrom(Service<global::Game.IMover>().GetType()));"
        )),
        "reflection",
    );
    refused_only_for(
        &lint(&format!(
            "{NUNIT}.Assert.That(2 + 2, {NUNIT}.Is.EqualTo(4));"
        )),
        "literal",
    );
    // Spelled from the root, as a check must be, the same shapes are read the same way.
    refused_only_for(
        &lint(&format!(
            "global::System.Int32 n = typeof(global::Game.Diving.Hull).GetInterfaces().Length;\n{NUNIT}.Assert.That(n, {NUNIT}.Is.GreaterThan(0));"
        )),
        "reflection",
    );
    refused_only_for(
        &lint(&format!(
            "var m = typeof(global::Game.Diving.Hull).GetFields().Length;\n{NUNIT}.Assert.That((global::System.Int64)m, {NUNIT}.Is.GreaterThan(0));"
        )),
        "reflection",
    );
    refused_only_for(
        &lint(&format!(
            "{NUNIT}.Assert.That(global::System.Type.GetType(\"Game.Mover\").GetMethods().Length, {NUNIT}.Is.GreaterThan(0));"
        )),
        "reflection",
    );
    refused_only_for(
        &lint(&format!(
            "{NUNIT}.Assert.That(global::System.Int32.MaxValue - global::UnityEngine.Mathf.PI, {NUNIT}.Is.GreaterThan(0));"
        )),
        "literal",
    );
}

#[test]
fn rejects_each_forbidden_construct() {
    let live = format!("{NUNIT}.Assert.That(Driver.IsSessionActive);");
    let bodies = [
        ("Assert.Pass", format!("{NUNIT}.Assert.Pass();")),
        (
            "Assert.Ignore",
            format!("{NUNIT}.Assert.Ignore(\"later\");"),
        ),
        (
            "Assert.Inconclusive",
            format!("{NUNIT}.Assert.Inconclusive();"),
        ),
        (
            "Assume",
            format!("{NUNIT}.Assume.That(Driver.IsSessionActive);\n{live}"),
        ),
        (
            "catch",
            format!("try {{ {live} }} catch (global::System.Exception) {{ }}"),
        ),
        ("#if", format!("#if UNITY_EDITOR\n{live}\n#endif")),
        (
            "System.IO",
            format!("global::System.IO.File.WriteAllText(\"x\", \"y\");\n{live}"),
        ),
        (
            "Process",
            format!("global::System.Diagnostics.Process.Start(\"sh\");\n{live}"),
        ),
        (
            ".Act(",
            format!(
                "Service<global::Game.IDriverLike>().Act();\n{NUNIT}.Assert.That(Driver.Outcome, {});",
                won()
            ),
        ),
        (
            "IPlaythroughDriver",
            format!(
                "var d = Service<global::Strada.Core.Play.IPlaythroughDriver>();\n{NUNIT}.Assert.That(d.Phase, {NUNIT}.Is.EqualTo(\"Playing\"));"
            ),
        ),
        (
            "[Category]",
            format!("[global::NUnit.Framework.Category(\"x\")] void Local() {{ }}\n{live}"),
        ),
        (
            "[Ignore]",
            format!("[global::NUnit.Framework.Ignore(\"x\")] void Local() {{ }}\n{live}"),
        ),
        (
            "yield break",
            format!("if (!Driver.IsSessionActive) yield break;\n{live}"),
        ),
        (
            "ignoreFailingMessages",
            format!(
                "global::UnityEngine.TestTools.LogAssert.ignoreFailingMessages = true;\n{live}"
            ),
        ),
        // What Assert.Pass and Assert.Ignore throw ends the test the same way.
        (
            "SuccessException",
            format!(
                "if (Driver.IsSessionActive) throw new global::NUnit.Framework.SuccessException(\"ok\");\n{live}"
            ),
        ),
        (
            "IgnoreException",
            "throw new global::NUnit.Framework.IgnoreException(\"later\");".to_owned(),
        ),
        (
            "UnityEditor",
            format!("global::UnityEditor.EditorApplication.isPlaying = false;\n{live}"),
        ),
    ];
    for (name, body) in bodies {
        let result = lint(&body);
        assert!(!result.ok, "{name}: {body}");
        // Refused for the construct, not for a name spelled bare.
        assert!(
            result.problems.iter().all(|p| !p.contains("from the root")),
            "{name}: {result:?}"
        );
    }
}

#[test]
fn does_not_mistake_a_forbidden_word_inside_a_string_or_a_comment_for_code() {
    accepted(&lint(&format!(
        "// Assert.Pass would be wrong here; catch nothing\n{NUNIT}.Assert.That(Driver.Phase, {NUNIT}.Is.Not.EqualTo(\"Assert.Pass catch #if\"));"
    )));
}

#[test]
fn rejects_a_body_that_escapes_its_method_or_does_not_assert_at_all() {
    refused_only_for(
        &lint(&format!(
            "{NUNIT}.Assert.That(Driver.IsSessionActive); }}\n[global::UnityEngine.TestTools.UnityTest] public global::System.Collections.IEnumerator Extra() {{ yield return null;"
        )),
        "balance",
    );
    let none = lint("yield return Frames(3);");
    assert!(!none.ok);
    assert!(matches(&none.problems.join("\n"), "[Aa]ssert"));
}

#[test]
fn rejects_a_harness_coroutine_that_is_called_but_not_yielded() {
    let result = lint_with(
        &format!("TapViewport(0.5f, 0.5f);\n{NUNIT}.Assert.That(Driver.IsSessionActive);"),
        |r| {
            r.kind = RequirementKind::Input;
        },
    );
    assert!(!result.ok);
    assert!(matches(
        &result.problems.join("\n"),
        "TapViewport.*yield return"
    ));
}

#[test]
fn an_input_row_must_act_through_the_harness_and_must_not_start_the_session_itself() {
    let input = |body: &str| {
        lint_with(body, |r| {
            r.kind = RequirementKind::Input;
            r.text = "The player taps to jump.".into();
        })
    };
    let no_tap = input(&format!(
        "Service<global::Game.IJumper>().Jump();\nyield return Frames(2);\n{NUNIT}.Assert.That(Service<global::Game.IJumper>().Airborne);"
    ));
    assert!(!no_tap.ok);
    assert!(no_tap.problems.join("\n").contains("Tap"));
    let starts = input(&format!(
        "yield return StartSessionForSetup(1);\nyield return TapViewport(0.5f, 0.5f);\n{NUNIT}.Assert.That(Service<global::Game.IJumper>().Airborne);"
    ));
    assert!(!starts.ok);
    assert!(starts.problems.join("\n").contains("StartSession"));
    accepted(&input(&format!(
        "yield return TapViewport(0.5f, 0.5f);\nyield return Frames(2);\n{NUNIT}.Assert.That(Service<global::Game.IJumper>().Airborne, {NUNIT}.Is.True);"
    )));
}

#[test]
fn a_numeric_row_takes_an_observation_only() {
    let r = constant_row();
    let lint = |c: AcceptanceCheckBody| lint_acceptance_body(&r, &c).unwrap();
    accepted(&lint(observe(
        &r.rid,
        "Service<global::Game.IJumpRules>().CoyoteSeconds",
    )));
    refused_only_for(
        &lint(body_check(
            &r.rid,
            &format!(
                "{NUNIT}.Assert.That(Service<global::Game.IJumpRules>().CoyoteSeconds, {NUNIT}.Is.EqualTo(0.3));"
            ),
        )),
        "observe",
    );
    assert!(!lint(observe(&r.rid, "0.3")).ok);
    assert!(
        !lint(observe(
            &r.rid,
            &format!("1; {NUNIT}.Assert.Pass(); var x = (0")
        ))
        .ok
    );
}

fn root_problem(result: &AcceptanceLintResult) -> &str {
    result
        .problems
        .iter()
        .find(|p| p.contains("from the root"))
        .map_or("", String::as_str)
}

#[test]
fn refuses_a_bare_type_or_namespace_and_accepts_the_checks_own_names() {
    let bare = lint(
        "Assert.That(Time.timeScale, Is.EqualTo(0f));\nvar v = new Vector2(1f, 2f);\nif (Service<global::Game.IShapes>().Last is Corner(1, 2)) { }",
    );
    assert!(!bare.ok);
    for name in ["Assert", "Is", "Time", "Vector2", "Corner"] {
        assert!(root_problem(&bare).contains(&format!("`{name}`")), "{name}");
    }
    // A bare call is the check's own function, a harness member, or a method every class has.
    assert!(lint(&format!("bool Lit() => Service<global::Game.IShapes>().Lit;\nyield return Until(Lit);\n{NUNIT}.Assert.That(Lit().ToString(), {NUNIT}.Is.EqualTo(true.ToString()));")).ok);
    let shapes = lint(&format!(
        "{NUNIT}.Assert.That(Shapes().Count, {NUNIT}.Is.GreaterThan(0));"
    ));
    assert!(shapes.problems.join("\n").contains("`Shapes`"));
    // As the compiler reads it: an escape or a soft hyphen inside a name does not make it another
    // name.
    for body in [
        "As\\u0073ert.That(Driver.IsSessionActive);",
        "As\u{ad}sert.That(Driver.IsSessionActive);",
    ] {
        assert!(lint(body).problems.join("\n").contains("`Assert`"));
    }
    // Its own names are never looked up.
    let own = lint(
        &[
            "var hull = Service<global::Game.Diving.IHull>();".to_owned(),
            "int before = hull.Compartments;".to_owned(),
            "global::Game.Diving.Compartment first = hull.Sections.First(c => c.IsFlooded);".to_owned(),
            "yield return Until(() => hull.Sections.Any((global::Game.Diving.Compartment c) => c.IsDry), timeoutSeconds: 5f);".to_owned(),
            "foreach (var section in hull.Sections) { if (section.IsFlooded) before--; }".to_owned(),
            "if (hull.TryFind(3, out var found) && found is global::Game.Diving.Compartment dry) { before += dry.Load; }".to_owned(),
            "var loads = from c in hull.Sections where c.IsDry select c.Load;".to_owned(),
            "var marker = new global::Game.Diving.Marker { Depth = 1, Bearing = 2 };".to_owned(),
            "if (hull.TryFind(4, out _)) { before -= hull.Sections.Count(static c => c.IsDry); }".to_owned(),
            format!("string kind = Driver.Outcome switch {{ {OUTCOME}.Won => \"won\", _ => \"other\" }};"),
            "PlaythroughView view = Driver;".to_owned(),
            format!("{NUNIT}.Assert.That(before + loads.Count() + marker.Depth + first.Load + kind.Length, {NUNIT}.Is.GreaterThan(BootSeconds - view.Phase.Length));"),
        ]
        .join("\n"),
    );
    accepted(&own);
}

#[test]
fn caps_a_body_at_80_lines() {
    let long = format!(
        "{}\n{NUNIT}.Assert.That(Driver.IsSessionActive);",
        ["yield return Frames(1);"; 80].join("\n")
    );
    refused_only_for(&lint(&long), "at most 80");
}

// ---- a game namespace named like a framework type --------------------------------------------------

#[test]
fn checks_a_game_namespace_named_like_a_framework_type() {
    for ns in [
        "Grid", "Input", "Physics", "Camera", "Random", "Debug", "Is", "Has",
    ] {
        let root = Project::new();
        root.put(
            &format!("Assets/{ns}Game/{ns}Game.asmdef"),
            &asmdef(&format!("{ns}Game.Runtime"), &[]),
        );
        root.put(
            &format!("Assets/{ns}Game/Hull.cs"),
            &format!("namespace {ns}\n{{\n    public interface IHull\n    {{\n        int Compartments {{ get; }}\n    }}\n}}\n"),
        );
        let digest = digest(&root, "The hull has nine compartments.", None);
        assert!(
            digest.contains(&format!("public interface global::{ns}.IHull")),
            "{digest}"
        );
        let r = constant_row();
        let c = observe(
            &r.rid,
            &format!("Service<global::{ns}.IHull>().Compartments"),
        );
        accepted(&lint_acceptance_body(&r, &c).unwrap());
        // Spelled bare, the name is whatever a using imports under it, or a worker's type.
        let bare = observe(&r.rid, &format!("Service<{ns}.IHull>().Compartments"));
        let bare = lint_acceptance_body(&r, &bare).unwrap();
        assert!(root_problem(&bare).contains(&format!("`{ns}`")));
        let source = source_of(&render("m1", &[(r, c)]).unwrap());
        assert_eq!(usings(&source), [LINQ_USING]);
        assert!(unrooted(&source, &ACCEPTANCE_HARNESS_MEMBERS).is_empty());
        assert!(usings(acceptance_fixture_source()).is_empty());
    }
}

// ---- the harness -----------------------------------------------------------------------------------

#[test]
fn knows_no_game_and_offers_every_member_the_writer_is_told_about() {
    let fixture = acceptance_fixture_source();
    let doc = harness_api_doc(None);
    for member in [
        "IEnumerator Boot()",
        "IEnumerator Frames(int count)",
        "IEnumerator Seconds(float seconds)",
        "PlaythroughView Driver",
        "IEnumerator StartSessionForSetup(int index)",
        "T Service<T>()",
        "bool AnyAudioPlaying()",
        "IReadOnlyList<string> ActiveScreens()",
        "string InputInjectable",
        "IEnumerator TapViewport(float x, float y)",
        "IEnumerator TapScreen(global::UnityEngine.Vector2 position)",
        "IEnumerator TapObject(global::UnityEngine.GameObject target)",
        "IEnumerator Drag(global::UnityEngine.Vector2 from, global::UnityEngine.Vector2 to, float seconds = 0.25f)",
        "IEnumerator Press(string key)",
    ] {
        assert!(fixture.contains(member), "{member}");
        assert!(doc.contains(member), "{member}");
    }
    // The read-only driver view never offers the driver's own action.
    assert!(!matches(fixture, r"\.Act\s*\("));
    assert!(fixture.contains("global::Strada.Core.Bootstrap.GameBootstrapper.Services"));
    assert!(fixture.contains("global::UnityEngine.SceneManagement.SceneManager.LoadSceneAsync(0, global::UnityEngine.SceneManagement.LoadSceneMode.Single)"));
    // What the writer may name bare is what the harness declares for it.
    for member in ACCEPTANCE_HARNESS_MEMBERS {
        assert!(
            matches(fixture, &format!(r"\bprotected\b[^;{{]*\b{member}\b")),
            "{member}"
        );
        assert!(matches(&doc, &format!(r"\b{member}\b")), "{member}");
    }
}

#[test]
fn every_conditional_symbol_the_harness_compiles_on_is_one_its_assembly_defines() {
    let root = Project::new();
    root.put(
        "Assets/Game/Game.Runtime.asmdef",
        &asmdef("Game.Runtime", &[]),
    );
    let plan = plan_acceptance_assembly(&root.path).unwrap();
    let parsed = json::parse(&plan.asmdef).unwrap();
    let defined: Vec<String> = parsed
        .get("versionDefines")
        .and_then(json::Value::as_array)
        .unwrap()
        .iter()
        .map(|d| {
            d.get("define")
                .and_then(json::Value::as_str)
                .unwrap()
                .to_string_lossy()
        })
        .collect();
    let used: Vec<String> = sb_js::Regex::new(r"\bSTRADA_ACCEPTANCE_[A-Z0-9_]+", "g")
        .unwrap()
        .match_all(acceptance_fixture_source())
        .unwrap()
        .into_iter()
        .filter_map(|m| m.groups[0].clone())
        .collect();
    assert!(!used.is_empty());
    for symbol in used {
        assert!(defined.contains(&symbol), "{symbol}");
    }
}

#[test]
fn routes_injected_input_to_the_game_and_puts_the_projects_settings_back() {
    let fixture = acceptance_fixture_source();
    let at = fixture
        .find("protected global::System.Collections.IEnumerator Boot()")
        .unwrap();
    let boot = fixture.get(at..).unwrap();
    let routed = boot
        .find("EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView")
        .unwrap();
    assert!(routed > 0);
    assert!(routed < boot.find("LoadSceneAsync").unwrap());
    assert!(boot.contains("InputSettings.BackgroundBehavior.IgnoreFocus"));
    // The project's settings asset is swapped for a copy, never edited.
    assert!(boot.contains("UnityEngine.Object.Instantiate(current)"));
    assert!(matches(
        fixture,
        r"\[global::NUnit\.Framework\.TearDown\]\s*public void RestoreHarnessState\(\)[\s\S]*InputSystem\.settings = _projectInputSettingsAsset;"
    ));
    // A scene that never loads is the harness's fault, not a test timeout.
    assert!(
        boot.contains("HarnessFault(\"no-scene\", \"build scene 0 did not finish loading in \"")
    );
}

#[test]
fn imports_nothing_and_spells_every_type_it_names_from_the_root() {
    let fixture = acceptance_fixture_source();
    assert!(usings(fixture).is_empty());
    assert!(unrooted(fixture, &[]).is_empty());
    let bare = fixture.replace(
        "global::Strada.Core.Bootstrap.GameBootstrapper.Services",
        "GameBootstrapper.Services",
    );
    assert_eq!(unrooted(&bare, &[]), ["GameBootstrapper"]);
    let teardown = fixture.replacen("[global::NUnit.Framework.TearDown]", "[TearDown]", 1);
    assert_eq!(unrooted(&teardown, &[]), ["TearDown"]);
    assert_eq!(
        unrooted(
            &fixture.replacen("float deadline =", "var deadline =", 1),
            &[]
        ),
        ["var"]
    );
}

#[test]
fn stamps_its_own_bytes() {
    let fixture = acceptance_fixture_source();
    assert_eq!(fixture, stamped_like(fixture.split_once('\n').unwrap().1));
}

#[test]
fn tags_its_own_failures_so_a_judge_can_tell_a_harness_fault_from_a_game_failure() {
    assert!(acceptance_fixture_source().contains("\"[strada-acceptance:\" + code + \"] \""));
    let fault = |m: &str| harness_fault_of(&JsString::from(m));
    assert_eq!(
        fault(
            "[strada-acceptance:no-driver] the game registers no Strada.Core.Play.IPlaythroughDriver"
        ),
        Some(HarnessFaultCode::NoDriver)
    );
    assert_eq!(fault("Expected: True\n  But was: False"), None);
    assert_eq!(fault("[strada-acceptance:made-up] x"), None);
}

// ---- what the writer is shown ----------------------------------------------------------------------

#[test]
fn lists_public_signatures_of_runtime_code_only() {
    let root = Project::new();
    root.put("Assets/Modules/Jump/Jump.asmdef", &asmdef("Game.Jump", &[]));
    root.put(
        "Assets/Modules/Jump/JumpRules.cs",
        &[
            "using UnityEngine;",
            "namespace Game.Jump",
            "{",
            "    public interface IJumpRules",
            "    {",
            "        float CoyoteSeconds { get; }",
            "        bool TryJump(int playerId);",
            "    }",
            "    public sealed class JumpRules : IJumpRules",
            "    {",
            "        private float _secret = 0.3f;",
            "        public float CoyoteSeconds => _secret;",
            "        public int Jumps { get; private set; }",
            "        public bool TryJump(int playerId) { Debug.Log(\"SECRET_BODY\"); return true; }",
            "        internal void Hidden() { }",
            // Braces that open no block: an interpolation hole, an expression body's initializer.
            "        public void PlayLevel(int level) => Debug.Log($\"level_{level}_{(level > 1 ? \"x\" : \"y\")}\");",
            "        public static string[] Keys() => new[] { \"a\", \"b\" };",
            "        public int[] Defaults => new[] { 1, 2 };",
            "    }",
            "    public enum JumpState { Grounded, Airborne }",
            "    public record JumpEvent(int PlayerId, float Height);",
            "    public static class JumpLimits { public static readonly int[] PerLevel = { 1, 2 }; }",
            "    public delegate void Landed(int playerId, float height);",
            "    internal delegate void HiddenDelegate();",
            "}",
        ]
        .join("\n"),
    );
    root.put(
        "Assets/Modules/Jump/Tests/Jump.Tests.asmdef",
        &asmdef(
            "Game.Jump.Tests",
            &[("defineConstraints", &["UNITY_INCLUDE_TESTS"])],
        ),
    );
    root.put(
        "Assets/Modules/Jump/Tests/JumpTests.cs",
        "namespace Game.Jump.Tests { public class WorkerTestMarker { public void T() { } } }",
    );
    root.put(
        "Assets/Modules/Jump/Editor/JumpEditor.cs",
        "namespace Game.Jump { public class EditorMarker { } }",
    );
    root.put(
        "Assets/Scripts/Loose.cs",
        "namespace Game { public class AssemblyCSharpMarker { } }",
    );

    let digest = digest(&root, "Jump rules", None);
    for present in [
        "public interface global::Game.Jump.IJumpRules",
        "float CoyoteSeconds { get; }",
        "bool TryJump(int playerId)",
        "public sealed class global::Game.Jump.JumpRules : IJumpRules",
        "public int Jumps { get; }",
        "public enum global::Game.Jump.JumpState { Grounded, Airborne }",
        "public record global::Game.Jump.JumpEvent(int PlayerId, float Height)",
        "  public static readonly int[] PerLevel\n",
        "public delegate void global::Game.Jump.Landed(int playerId, float height)",
        "  public void PlayLevel(int level)\n  public static string[] Keys()\n  public int[] Defaults { get; }\n",
        "public enum global::Strada.Core.Play.PlaythroughOutcome",
    ] {
        assert!(digest.contains(present), "{present}\n{digest}");
    }
    for absent in [
        "SECRET_BODY",
        "_secret",
        "Hidden",
        "WorkerTestMarker",
        "EditorMarker",
        "AssemblyCSharpMarker",
        "0.3f",
    ] {
        assert!(!digest.contains(absent), "{absent}");
    }
}

#[test]
fn ranks_the_types_a_row_is_about_first_and_discloses_what_the_cap_left_out() {
    let root = Project::new();
    root.put("Assets/Game/Game.asmdef", &asmdef("Game.Runtime", &[]));
    for i in 0..40 {
        root.put(&format!("Assets/Game/Filler{i}.cs"), &format!("namespace Game {{ public class Filler{i} {{ public int Value{i} {{ get; set; }} }} }}"));
    }
    root.put(
        "Assets/Game/Lives.cs",
        "namespace Game { public class LivesCounter { public int Lives { get; } } }",
    );
    let digest = digest(&root, "The player starts with three lives.", Some(1200));
    assert!(len16(&digest) <= 1200);
    assert!(digest.contains("Game.LivesCounter"));
    assert!(matches(&digest, r"more type\(s\) not shown"));
}
