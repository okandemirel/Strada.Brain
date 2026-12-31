//! `agents/review/codex-second-opinion.test.ts`. No test starts `codex`: the reviews run on a
//! spawner that is a closure, and the two that start a process start `bash`.
// The original measures `.length` and `Buffer.byteLength`; `len` here is its bytes.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::isolated;
use sb_js::JsString;
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec};
use sb_providers::agents::review::codex_second_opinion::*;
use sb_replay::TempDir;
use sb_rt::start;

/// A machine that is only asked about itself.
struct Machine {
    platform: &'static str,
    tmp: String,
    exec_path: &'static str,
    existing: Option<String>,
}

impl Machine {
    fn new(platform: &'static str) -> Self {
        Self {
            platform,
            tmp: String::new(),
            exec_path: "",
            existing: None,
        }
    }
}

impl Host for Machine {
    fn platform(&self) -> String {
        self.platform.to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        // Windows asks `TEMP` for the temporary folder; `TMPDIR` answers elsewhere.
        ["TMPDIR", "TEMP"]
            .map(|name| (name.to_owned(), self.tmp.clone()))
            .to_vec()
    }
    fn exec_path(&self) -> String {
        self.exec_path.to_owned()
    }
    fn exists(&self, path: &str) -> bool {
        self.existing.as_deref() == Some(path)
    }
    fn now(&self) -> f64 {
        0.0
    }
    fn spawn(&self, _: SpawnSpec, _: Listener) -> Result<Rc<dyn Child>, ProcError> {
        panic!("no process is started here")
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

fn spawning(answer: impl Fn(&[String]) -> CodexRun + 'static) -> CodexSpawn {
    Rc::new(move |args: Vec<JsString>, _| {
        let args: Vec<String> = args.iter().map(JsString::to_string_lossy).collect();
        let run = answer(&args);
        start(async move { Ok(run) })
    })
}

fn exited(code: i64, stdout: &str) -> CodexRun {
    CodexRun {
        code: Some(code),
        stdout: stdout.to_owned(),
        ..CodexRun::default()
    }
}

fn saying(stdout: &'static str) -> CodexSpawn {
    spawning(move |_| exited(0, stdout))
}

async fn review(options: CodexRunOptions, spawn: CodexSpawn) -> SecondOpinion {
    let tmp = TempDir::new().unwrap();
    let mut host = Machine::new("linux");
    host.tmp = tmp.path();
    run_codex_second_opinion(options, spawn, Rc::new(host)).await
}

fn asked(prompt: impl Into<JsString>) -> CodexRunOptions {
    CodexRunOptions {
        project_root: "/tmp/p".to_owned(),
        prompt: prompt.into(),
        ..CodexRunOptions::default()
    }
}

/// The arguments one review hands to the CLI.
async fn arguments(options: CodexRunOptions) -> (Vec<String>, SecondOpinion) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let keep = seen.clone();
    let spawn = spawning(move |args| {
        *keep.borrow_mut() = args.to_vec();
        exited(0, "VERDICT: DELIVERABLE\n")
    });
    let opinion = review(options, spawn).await;
    let args = seen.borrow().clone();
    (args, opinion)
}

fn texts(lines: &[&str]) -> Vec<JsString> {
    lines.iter().map(|l| JsString::from(*l)).collect()
}

fn lossy(lines: &[JsString]) -> Vec<String> {
    lines.iter().map(JsString::to_string_lossy).collect()
}

#[test]
fn passes_model_effort_read_only_sandbox_and_the_project_dir_and_keeps_the_answer_after_the_footer()
{
    isolated(|| async {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let keep = seen.clone();
        let spawn = spawning(move |args| {
            *keep.borrow_mut() = args.to_vec();
            exited(
                0,
                "VERDICT: NOT DELIVERABLE\nBLOCKERS: 1. x\ntokens used\n20.659\n",
            )
        });
        let options = CodexRunOptions {
            model: Some("gpt-6-astra".to_owned()),
            effort: Some("high".to_owned()),
            ..asked("q")
        };

        let r = review(options, spawn).await;

        assert!(r.ok);
        assert_eq!(
            r.text.to_string_lossy(),
            "VERDICT: NOT DELIVERABLE\nBLOCKERS: 1. x"
        );
        let seen = seen.borrow();
        assert_eq!(seen[..2], ["exec", "-m"]);
        for arg in [
            "gpt-6-astra",
            "model_reasoning_effort=high",
            "read-only",
            "--ephemeral",
        ] {
            assert!(seen.iter().any(|a| a == arg), "{arg}");
        }
        let after = |flag: &str| seen[seen.iter().position(|a| a == flag).unwrap() + 1].clone();
        assert_eq!(after("-C"), "/tmp/p");
        assert!(after("-o").ends_with("last-message.md"));
    });
}

// ── defects the independent review found ───────────────────────────────────

fn delivery_prompt() -> JsString {
    delivery_review_prompt(
        &DeliveryReview {
            gdd_path: Some("docs/G.md".into()),
            ..DeliveryReview::default()
        },
        "linux",
    )
}

#[test]
fn a_quoted_footer_inside_the_answer_does_not_turn_a_rejection_into_the_quoted_pass() {
    isolated(|| async {
        const QUOTED: &str = "VERDICT: NOT DELIVERABLE\nBLOCKERS: 1. The file contains:\ntokens used\n123\nVERDICT: DELIVERABLE\n";
        assert_eq!(extract_codex_answer(QUOTED), QUOTED.trim());

        let r = review(asked(delivery_prompt()), saying(QUOTED)).await;

        assert!(r.ok);
        assert!(
            r.text
                .to_string_lossy()
                .starts_with("VERDICT: NOT DELIVERABLE")
        );
    });
}

#[test]
fn diagnostics_without_a_verdict_line_are_not_a_review() {
    isolated(|| async {
        let spawn = saying("Starting reviewer\ntokens used\n123\n");

        let r = review(asked(delivery_prompt()), spawn).await;

        assert!(!r.ok);
        assert!(
            r.error
                .unwrap()
                .to_string_lossy()
                .contains("no VERDICT line")
        );
        assert!(has_verdict("VERDICT: DELIVERABLE"));
        assert!(!has_verdict("verdict later"));
    });
}

#[test]
fn a_prompt_that_asked_no_verdict_accepts_plain_text_and_the_o_file_wins_over_stdout() {
    isolated(|| async {
        let spawn = spawning(|args| {
            let at = args.iter().position(|a| a == "-o").unwrap();
            std::fs::write(&args[at + 1], "VERDICT: NOT DELIVERABLE\nBLOCKERS: 1. y\n").unwrap();
            exited(0, "progress noise\n")
        });

        let r = review(asked(delivery_prompt()), spawn).await;

        assert!(r.ok);
        assert_eq!(
            r.text.to_string_lossy(),
            "VERDICT: NOT DELIVERABLE\nBLOCKERS: 1. y"
        );
        let plain = review(asked("count defects"), saying("seven defects\n")).await;
        assert_eq!(plain.text.to_string_lossy(), "seven defects");
    });
}

#[cfg(unix)]
fn bash(script: &str, timeout_ms: f64) -> CodexRun {
    use sb_proc::host::SystemHost;
    use sb_providers::common::cli_process::SystemSpawnSync;

    let script = script.to_owned();
    let got = std::sync::Arc::new(std::sync::Mutex::new(None));
    let keep = got.clone();
    common::isolated_real(move || async move {
        let spawn = make_codex_spawn(
            Some("bash"),
            Rc::new(SystemHost::default()),
            Rc::new(SystemSpawnSync),
        );
        let options = CodexSpawnOptions {
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            timeout_ms,
        };
        let args = vec!["-c".into(), script.as_str().into()];
        *keep.lock().unwrap() = Some(spawn(args, options).await.unwrap());
    });
    got.lock().unwrap().take().unwrap()
}

#[cfg(unix)]
#[test]
fn the_deadline_settles_even_when_a_descendant_keeps_the_pipes_open() {
    let started = std::time::Instant::now();
    let r = bash("sleep 8 & echo out", 2000.0);
    assert!(r.timed_out);
    assert!(r.stdout.contains("out"), "{r:?}");
    assert!(started.elapsed().as_millis() < 7000);
}

#[cfg(unix)]
#[test]
fn a_process_that_ends_normally_settles_on_close_with_its_exit_code() {
    let r = bash("echo done; exit 3", 5000.0);
    assert_eq!(r.code, Some(3));
    assert!(!r.timed_out);
    assert!(r.stdout.contains("done"));
}

// ── the outcomes ───────────────────────────────────────────────────────────

#[test]
fn reports_a_failure_as_unavailable_never_as_an_empty_pass() {
    isolated(|| async {
        let dead = spawning(|_| CodexRun {
            stderr: "codex: command not found".to_owned(),
            ..exited(127, "")
        });

        let r = review(asked("q"), dead).await;

        assert!(!r.ok);
        let line = render_second_opinion(Some(&r), None)[0].to_string_lossy();
        assert!(line.contains("UNAVAILABLE"));
        assert!(line.contains("command not found"));
        assert!(
            render_second_opinion(None, None)[0]
                .to_string_lossy()
                .contains("not run")
        );
    });
}

#[test]
fn times_out_instead_of_hanging_a_delivery() {
    isolated(|| async {
        let slow = spawning(|_| CodexRun {
            timed_out: true,
            ..CodexRun::default()
        });
        let options = CodexRunOptions {
            timeout_ms: Some(10.0),
            ..asked("q")
        };

        let r = review(options, slow).await;

        assert!(!r.ok);
        assert!(r.error.unwrap().to_string_lossy().contains("timed out"));
    });
}

fn prompt_of(review: &DeliveryReview) -> String {
    delivery_review_prompt(review, "linux").to_string_lossy()
}

#[test]
fn extracts_the_answer_even_without_a_footer_and_the_prompt_carries_the_measurements() {
    assert_eq!(extract_codex_answer("just text\n"), "just text");
    let p = prompt_of(&DeliveryReview {
        gdd_path: Some("docs/G.md".into()),
        measurements: texts(&["0 renderers"]),
        ladder: texts(&["m1: green"]),
        ..DeliveryReview::default()
    });
    assert!(p.contains("- 0 renderers"));
    assert!(p.contains("VERDICT: DELIVERABLE | NOT DELIVERABLE"));
}

#[test]
fn hands_a_gdd_that_is_not_in_the_project_over_as_text_bounded_instead_of_unknown_path_read_it_review_campaign_artifacts_p3()
 {
    let text = "# Space GDD\n\nThree asteroid fields.";
    let p = prompt_of(&DeliveryReview {
        gdd_text: Some(text.into()),
        ..DeliveryReview::default()
    });
    assert!(!p.contains("(unknown path)"));
    assert!(p.contains("not saved in this project"));
    assert!(p.contains("Three asteroid fields."));

    let long = format!("# Big GDD\n\n{}", "Lore. ".repeat(40_000));
    let bounded = delivery_review_prompt(
        &DeliveryReview {
            gdd_text: Some(long.as_str().into()),
            ..DeliveryReview::default()
        },
        "linux",
    );
    assert!(bounded.units().len() < 30_000);
    assert!(
        bounded
            .to_string_lossy()
            .contains(&format!("of {} characters", long.len()))
    );

    let on_disk = prompt_of(&DeliveryReview {
        gdd_path: Some("docs/G.md".into()),
        gdd_text: Some(text.into()),
        ..DeliveryReview::default()
    });
    assert!(on_disk.contains("GDD: docs/G.md — read it."));
    assert!(!on_disk.contains("Three asteroid fields."));
}

// ── the review as a gate ───────────────────────────────────────────────────

fn base() -> DeliveryReview {
    DeliveryReview {
        gdd_path: Some("docs/G.md".into()),
        measurements: texts(&["0 renderers"]),
        ladder: texts(&["m1 Sprint: green"]),
        ..DeliveryReview::default()
    }
}

fn rows() -> Vec<ReviewRow> {
    vec![
        ReviewRow {
            rid: "req-1-aa".into(),
            label: Some("PP-01".into()),
            r#where: "§3".into(),
            text: "A pelican gains one metre per second in an updraft.".into(),
            test: Some("Strada.Acceptance.M1.Acceptance_M1.R1_aa".into()),
        },
        ReviewRow {
            rid: "req-2-bb".into(),
            r#where: "Towns".into(),
            text: "Every town has its own post office.".into(),
            ..ReviewRow::default()
        },
    ]
}

fn checks() -> Vec<ReviewCheckFile> {
    vec![ReviewCheckFile {
        path: "Assets/StradaAcceptance/Acceptance_M1.cs".into(),
        source: "// REQ req-1-aa — PP-01\nAssert.That(true);".into(),
    }]
}

fn gated(rows: Vec<ReviewRow>, checks: Vec<ReviewCheckFile>, platform: &str) -> DeliveryReview {
    DeliveryReview {
        rows: Some(rows),
        checks: Some(checks),
        platform: Some(platform.to_owned()),
        ..base()
    }
}

/// `count` rows of rule text `text(i)`.
fn many(suffix: &str, place: &str, text: impl Fn(usize) -> String) -> Vec<ReviewRow> {
    (0..600)
        .map(|i| ReviewRow {
            rid: format!("req-{i}-{suffix}").as_str().into(),
            r#where: place.into(),
            text: text(i).as_str().into(),
            ..ReviewRow::default()
        })
        .collect()
}

fn wordy() -> Vec<ReviewRow> {
    many("cc", "§9", |i| {
        format!("Rule {i}: {}", "words ".repeat(30))
    })
}

#[test]
fn without_rows_it_is_the_advisory_question_it_always_was_byte_for_byte() {
    assert_eq!(
        prompt_of(&base()),
        [
            "You are an independent, adversarial release reviewer for a Unity game built autonomously from a GDD.",
            "GDD: docs/G.md — read it.",
            "The build system's own measurements of the tree as it stands:",
            "- 0 renderers",
            "Its milestone ladder:",
            "- m1 Sprint: green",
            "",
            "Inspect the project (scenes, prefabs, scripts, tests, art) read-only. Answer in this exact shape:",
            "VERDICT: DELIVERABLE | NOT DELIVERABLE",
            "BLOCKERS: numbered list, each with the file(s) and the GDD requirement it fails; 'none' if none",
            "DISAGREEMENTS: where the measurements above are wrong or misleading, with evidence; 'none' if none",
            "NEXT: the three most valuable concrete changes, each one sentence",
            "Be terse and specific. Do not restate the GDD.",
        ]
        .join("\n")
    );
}

#[test]
fn with_rows_it_carries_the_rows_and_the_stored_checks_and_asks_for_a_findings_tail_that_can_only_reopen_or_add()
 {
    let p = prompt_of(&gated(rows(), checks(), "linux"));
    let at = |part: &str| p.find(part).unwrap();
    let tested = at(
        "- req-1-aa [PP-01] (§3): \"A pelican gains one metre per second in an updraft.\" — test Strada.Acceptance.M1.Acceptance_M1.R1_aa",
    );
    let file = at("// REQ req-1-aa — PP-01\nAssert.That(true);");
    let untested = at("- req-2-bb (Towns): \"Every town has its own post office.\"");
    assert!(tested > 0);
    assert!(file > tested);
    assert!(untested > file);
    assert!(p.contains("VERDICT: DELIVERABLE | NOT DELIVERABLE"));
    assert!(p.contains(r#"{"weakChecks":[{"rid":"<row id>""#));
    assert!(p.contains(r#""missing":[{"gddQuote":"#));
    assert!(p.contains("they never close one"));
    assert!(
        p.trim_end()
            .ends_with("Be terse and specific. Do not restate the GDD.")
    );
}

/// Whether some line is `(N row(s) and 0 check file(s) not shown: the prompt's size cap)`.
fn counts_what_is_not_shown(p: &str) -> bool {
    p.lines().any(|line| {
        line.strip_prefix('(')
            .and_then(|l| {
                l.strip_suffix(" row(s) and 0 check file(s) not shown: the prompt's size cap)")
            })
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

#[test]
fn the_rows_and_checks_stay_within_review_rows_max_chars_and_what_does_not_fit_is_counted() {
    let p = delivery_review_prompt(&gated(wordy(), Vec::new(), "linux"), "linux");
    let fixed = delivery_review_prompt(&gated(Vec::new(), Vec::new(), "linux"), "linux");
    assert!(p.units().len() - fixed.units().len() <= REVIEW_ROWS_MAX_CHARS + 200);
    assert!(counts_what_is_not_shown(&p.to_string_lossy()));
}

#[test]
fn on_windows_the_whole_prompt_fits_the_command_line_the_rows_and_checks_give_way_never_the_question()
 {
    let gdd = format!("# Big GDD\n\n{}", "Lore. ".repeat(40_000));
    let p = delivery_review_prompt(
        &DeliveryReview {
            gdd_path: None,
            gdd_text: Some(gdd.as_str().into()),
            ..gated(wordy(), checks(), "win32")
        },
        "linux",
    );
    assert!(p.units().len() <= WINDOWS_REVIEW_PROMPT_MAX_CHARS);
    let p = p.to_string_lossy();
    assert!(p.contains("VERDICT: DELIVERABLE | NOT DELIVERABLE"));
    assert!(p.contains(r#"{"weakChecks""#));
    assert!(p.contains("not shown: the prompt's size cap"));
}

// ── the whole argument, in the unit its OS caps it in ──────────────────────

const INTRO: &str = "The GDD rows the build system holds this game to, and the acceptance checks it wrote for them:\n";

/// Invented rules in a script of three UTF-8 bytes a character.
fn wide() -> Vec<ReviewRow> {
    many("dd", "§4", |i| {
        format!("規則{i}：{}", "風の柱は凧を持ち上げる。".repeat(18))
    })
}

#[test]
fn the_rows_section_stays_within_review_rows_max_chars_utf_8_bytes_when_the_rows_are_multi_byte() {
    let p = prompt_of(&gated(wide(), Vec::new(), "linux"));
    let from = p.find(INTRO).unwrap() + INTRO.len();
    let section = p
        .get(from..p.find("\n\nInspect the project").unwrap())
        .unwrap();
    assert!(section.contains("req-0-dd"));
    assert!(section.ends_with("not shown: the prompt's size cap)"));
    assert!(section.len() <= REVIEW_ROWS_MAX_CHARS);
}

#[test]
fn on_linux_the_head_counts_too_a_long_non_latin_gdd_and_ladder_leave_the_rows_less_room_never_past_one_arguments_128_kib()
 {
    let gdd = format!(
        "# 凧の郵便\n\n{}",
        "上昇気流の中で凧は一秒ごとに一メートル昇る。".repeat(800)
    );
    let ladder: Vec<JsString> = (0..150)
        .map(|i| {
            format!(
                "m{i} 第{i}スプリント — {}: green",
                "配達の屋根と切手の色".repeat(6)
            )
            .as_str()
            .into()
        })
        .collect();
    let measurements: Vec<JsString> = (0..60)
        .map(|i| {
            format!("計測{i}: {}", "描画されたオブジェクトはない".repeat(6))
                .as_str()
                .into()
        })
        .collect();
    let p = prompt_of(&DeliveryReview {
        gdd_path: None,
        gdd_text: Some(gdd.as_str().into()),
        measurements,
        ladder,
        ..gated(wide(), checks(), "linux")
    });
    // MAX_ARG_STRLEN: 32 pages, the terminating NUL included.
    assert!(p.len() < 128 * 1024);
    assert!(p.len() <= POSIX_REVIEW_PROMPT_MAX_BYTES);
    assert!(p.contains("req-0-dd"));
    assert!(p.contains(r#"{"weakChecks""#));
}

/// An argument as libuv writes it onto a Windows command line (`quote_cmd_arg`).
fn windows_quoted(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_owned();
    }
    if !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    if !arg.contains(['"', '\\']) {
        return format!("\"{arg}\"");
    }
    let mut out = "\"".to_owned();
    let mut slashes = 0;
    for ch in arg.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        if ch == '"' {
            out.push_str(&"\\".repeat(slashes * 2 + 1));
        } else {
            out.push_str(&"\\".repeat(slashes));
        }
        out.push(ch);
        slashes = 0;
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

#[test]
fn on_windows_the_quotes_count_as_libuv_escapes_them_the_command_line_stays_within_32_767_characters()
 {
    isolated(|| async {
        // Rows and checks dense with quotes, each written onto the command line as \".
        let quoted = many("ee", "§5", |i| {
            format!("Rule {i}: {}", r#"say "go" or "stop" "#.repeat(12))
        });
        let source: Vec<String> = (0..200)
            .map(|i| format!(r#"Assert.That(Find("Pelican{i}"), Is.EqualTo("C:\\pelicans\\"));"#))
            .collect();
        let csharp = vec![ReviewCheckFile {
            path: "Assets/StradaAcceptance/Acceptance_M2.cs".into(),
            source: source.join("\n").as_str().into(),
        }];
        let prompt = delivery_review_prompt(&gated(quoted, csharp, "win32"), "linux");
        let text = prompt.to_string_lossy();
        assert!(utf16_len(&windows_quoted(&text)) <= WINDOWS_REVIEW_PROMPT_MAX_CHARS);
        assert!(text.contains("not shown: the prompt's size cap"));
        assert!(text.contains(r#"{"weakChecks""#));

        // The whole line, as the npm shim's script runs it with Node.
        let (args, _) = arguments(CodexRunOptions {
            project_root: r"C:\Users\builder\Projects\Pelican Post Game".to_owned(),
            ..asked(prompt)
        })
        .await;
        let line = [
            r"C:\Program Files\nodejs\node.exe",
            r"C:\Users\builder\AppData\Roaming\npm\node_modules\@openai\codex\bin\codex.js",
        ]
        .into_iter()
        .chain(args.iter().map(String::as_str))
        .map(windows_quoted)
        .collect::<Vec<_>>()
        .join(" ");
        assert!(utf16_len(&line) < 32_767);
    });
}

#[test]
fn the_report_shows_what_the_findings_changed_beside_the_verbatim_answer() {
    let opinion = |model: &str, ms: f64| SecondOpinion {
        ok: true,
        model: model.to_owned(),
        text: "VERDICT: DELIVERABLE".into(),
        ms,
        error: None,
    };
    let fake = opinion("fake-astra", 2000.0);
    let reopened = texts(&["PP-01 (§3) — asserts true"]);
    let lines = lossy(&render_second_opinion(
        Some(&fake),
        Some(&ReviewGateSummary {
            reopened: reopened.clone(),
            added: Vec::new(),
            disclosed: texts(&[r#"missing "x": quote too short"#]),
            mode: None,
        }),
    ));
    assert_eq!(lines[1], "> VERDICT: DELIVERABLE");
    let shown = lines.join("\n");
    for part in [
        "1 GDD row(s) reopened, 0 added",
        "reopened, its check called weak: PP-01 (§3) — asserts true",
        "its VERDICT decides nothing",
        r#"disclosed only, changed nothing: missing "x": quote too short"#,
    ] {
        assert!(shown.contains(part), "{part}");
    }
    let shadow = lossy(&render_second_opinion(
        Some(&fake),
        Some(&ReviewGateSummary {
            reopened,
            mode: Some(GateMode::Shadow),
            ..ReviewGateSummary::default()
        }),
    ))
    .join("\n");
    assert!(
        shadow.contains(
            "would change (scope gate in shadow: recorded in the rows, delivery not held)"
        )
    );
    assert_eq!(
        lossy(&render_second_opinion(Some(&opinion("m", 1000.0)), None)),
        [
            "**Independent review (m via Codex, read-only, 1s):**",
            "> VERDICT: DELIVERABLE",
        ]
    );
}

// ── starting the CLI (PRV-20) ──────────────────────────────────────────────

#[test]
fn ends_the_options_before_the_prompt_so_a_prompt_starting_with_stays_the_prompt() {
    isolated(|| async {
        let (args, _) = arguments(asked("-h is not a flag here")).await;
        assert_eq!(args[args.len() - 2..], ["--", "-h is not a flag here"]);
    });
}

#[test]
fn runs_the_npm_shims_script_with_node_on_windows_since_a_cmd_cannot_be_spawned_without_a_shell() {
    let npm = r"C:\Users\builder\AppData\Roaming\npm";
    let script = format!(r"{npm}\node_modules\@openai\codex\bin\codex.js");
    let mut host = Machine::new("win32");
    host.exec_path = r"C:\Program Files\nodejs\node.exe";
    host.existing = Some(script.clone());

    let located = resolve_codex_command(&host, &|name| {
        (name == "codex.cmd").then(|| format!(r"{npm}\codex.cmd"))
    });

    assert_eq!(
        located,
        CodexCommand {
            command: host.exec_path.to_owned(),
            prefix_args: vec![script],
        }
    );
}

#[test]
fn prefers_a_native_codex_exe_on_windows_and_runs_plain_codex_elsewhere() {
    let plain = |command: &str| CodexCommand {
        command: command.to_owned(),
        prefix_args: Vec::new(),
    };
    let native = resolve_codex_command(&Machine::new("win32"), &|name| {
        (name == "codex.exe").then(|| r"C:\bin\codex.exe".to_owned())
    });
    assert_eq!(native, plain(r"C:\bin\codex.exe"));
    let elsewhere = resolve_codex_command(&Machine::new("linux"), &|_| {
        panic!("PATH is not consulted off Windows")
    });
    assert_eq!(elsewhere, plain("codex"));
}
