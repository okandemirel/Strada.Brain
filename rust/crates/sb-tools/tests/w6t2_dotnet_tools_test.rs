//! `dotnet-tools.test.ts`, case for case (an `it.each` is one test per row). The process
//! runner the original mocks is played here by the host under the port's own runner.

#![allow(clippy::unwrap_used)]

mod w6t2_shell_support;

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::{Object, Value};
use sb_js::path;
use sb_proc::host::SpawnSpec;
use sb_security::security::read_only_guard::{check_read_only_block, get_read_only_system_prompt};
use sb_tools::agents::tools::dotnet_tools::{
    DotnetBuildTool, DotnetTestTool, parse_build_output, parse_trx_report, reset_failed_builds,
};
use sb_tools::agents::tools::shell_exec::ShellExecTool;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use w6t2_shell_support::World;
use w6t2_shell_support::calls::{Done, ScriptHost, content, is_error, json, meta, quoted};

fn run<F: Future<Output = ()> + 'static>(body: F) {
    reset_failed_builds();
    sb_rt::run(body).unwrap();
}

/// What the original's mock answers when there is no `dotnet`.
fn missing() -> Done {
    Done {
        stderr: "spawn dotnet ENOENT: command not found".to_owned(),
        exit_code: -1,
        ..Done::default()
    }
}

fn printed(stdout: &str, exit_code: i64) -> Done {
    Done {
        stdout: stdout.to_owned(),
        exit_code,
        ..Done::default()
    }
}

/// One project folder and the machine under the tools.
struct Bench {
    world: World,
    host: Rc<ScriptHost>,
}

impl Bench {
    fn new() -> Self {
        let world = World::new();
        let host = ScriptHost::new(world.env(&[]), |_| missing());
        Bench { world, host }
    }

    fn with(script: impl Fn(&SpawnSpec) -> Done + 'static) -> Self {
        let bench = Bench::new();
        bench.play(script);
        bench
    }

    fn play(&self, script: impl Fn(&SpawnSpec) -> Done + 'static) {
        *self.host.script.borrow_mut() = Rc::new(script);
    }

    fn at(&self) -> ToolContext {
        context(&self.world.root)
    }

    async fn call(&self, name: &str, arguments: &str, at: ToolContext) -> ToolExecutionResult {
        let tool: Box<dyn IToolBase> = match name {
            "dotnet_build" => Box::new(DotnetBuildTool::with_host(self.host.clone())),
            "dotnet_test" => Box::new(DotnetTestTool::with_host(self.host.clone())),
            "shell_exec" => Box::new(ShellExecTool::with_host(self.host.clone())),
            other => panic!("no tool {other}"),
        };
        let Value::Object(ref input) = json(arguments) else {
            panic!("no input");
        };
        tool.execute(input.clone(), at).await.unwrap()
    }

    async fn build(&self, arguments: &str) -> ToolExecutionResult {
        self.call("dotnet_build", arguments, self.at()).await
    }

    async fn test(&self, arguments: &str) -> ToolExecutionResult {
        self.call("dotnet_test", arguments, self.at()).await
    }
}

fn context(root: &str) -> ToolContext {
    ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        ..ToolContext::default()
    }
}

fn read_only(at: ToolContext) -> ToolContext {
    ToolContext {
        read_only: true,
        ..at
    }
}

fn track(
    verifier: &mut SelfVerification,
    name: &str,
    input: &str,
    content: &str,
    is_error: Option<bool>,
    metadata: Option<Object>,
) {
    let Value::Object(ref input) = json(input) else {
        panic!("no input");
    };
    let result = ToolResult {
        tool_call_id: "t".into(),
        content: content.into(),
        is_error,
        metadata,
    };
    verifier.track(name, input, &result).unwrap();
}

fn tracked(verifier: &mut SelfVerification, name: &str, input: &str, result: &ToolExecutionResult) {
    let metadata = result.metadata.as_ref().map(|m| m.extra.clone());
    track(
        verifier,
        name,
        input,
        &result.content.to_string_lossy(),
        result.is_error,
        metadata,
    );
}

fn written(path: &str) -> SelfVerification {
    let mut verifier = SelfVerification::new();
    track(
        &mut verifier,
        "file_write",
        &format!(r#"{{"path":{}}}"#, quoted(path)),
        "written",
        Some(false),
        None,
    );
    verifier
}

#[test]
fn parses_msbuild_errors() {
    let parsed = parse_build_output(
        "\nBuild started...\nAssets/Scripts/Player.cs(15,10): error CS0246: The type or namespace name 'Foo' could not be found\nAssets/Scripts/Enemy.cs(30,5): error CS1002: ; expected\nBuild FAILED.\n",
    )
    .unwrap();
    assert_eq!(parsed.errors.len(), 2);
    let first = &parsed.errors[0];
    assert_eq!(first.file, "Assets/Scripts/Player.cs");
    assert_eq!((first.line, first.column), (15.0, 10.0));
    assert_eq!(first.code, "CS0246");
    assert_eq!(first.severity, "error");
    assert_eq!(parsed.errors[1].code, "CS1002");
}

#[test]
fn parses_msbuild_warnings() {
    let parsed = parse_build_output(
        "\nAssets/Scripts/Util.cs(5,1): warning CS0168: The variable 'x' is declared but never used\nBuild succeeded.\n",
    )
    .unwrap();
    assert!(parsed.errors.is_empty());
    assert_eq!(parsed.warnings.len(), 1);
    assert_eq!(parsed.warnings[0].code, "CS0168");
    assert_eq!(parsed.warnings[0].severity, "warning");
}

#[test]
fn handles_clean_build_output() {
    let parsed = parse_build_output(
        "\nBuild started...\n  Restoring packages...\n  MyProject -> /output/MyProject.dll\n\nBuild succeeded.\n    0 Warning(s)\n    0 Error(s)\n",
    )
    .unwrap();
    assert!(parsed.errors.is_empty());
    assert!(parsed.warnings.is_empty());
}

#[test]
fn parses_mixed_errors_and_warnings() {
    let parsed = parse_build_output(
        "\nFoo.cs(1,1): error CS0001: err1\nFoo.cs(2,2): warning CS0002: warn1\nBar.cs(3,3): error CS0003: err2\n",
    )
    .unwrap();
    assert_eq!(parsed.errors.len(), 2);
    assert_eq!(parsed.warnings.len(), 1);
}

#[test]
fn counts_error_timeout_and_aborted_results_as_failures_and_decodes_the_message() {
    let xml = [
        r#"<TestRun><Results>"#,
        r#"<UnitTestResult testName="Ns.T.Equal(a: &quot;x&quot;)" outcome="Failed"><Output><ErrorInfo><Message>Assert.Equal() Failure&#xA;Expected: 4 &amp; Actual: 3 &lt;none&gt; &amp;lt;b&amp;gt;</Message></ErrorInfo></Output></UnitTestResult>"#,
        r#"<UnitTestResult testName="Ns.T.Hangs" outcome="Timeout" />"#,
        r#"<UnitTestResult testName="Ns.T.Fine" outcome="Passed" />"#,
        r#"</Results><ResultSummary outcome="Failed">"#,
        r#"<Counters total="4" executed="4" passed="1" failed="1" error="1" timeout="1" aborted="0" notExecuted="0" />"#,
        r#"</ResultSummary></TestRun>"#,
    ]
    .join("\n");
    let report = parse_trx_report(&xml).unwrap().unwrap();
    let s = report.summary;
    assert_eq!(
        (s.total, s.passed, s.failed, s.skipped),
        (4.0, 1.0, 3.0, 0.0)
    );
    let names: Vec<String> = report
        .failures
        .iter()
        .map(|f| f.name.to_string_lossy())
        .collect();
    assert_eq!(names, [r#"Ns.T.Equal(a: "x")"#, "Ns.T.Hangs"]);
    assert_eq!(
        report.failures[0]
            .error_message
            .as_ref()
            .map(|m| m.to_string_lossy())
            .as_deref(),
        Some("Assert.Equal() Failure\nExpected: 4 & Actual: 3 <none> &lt;b&gt;")
    );
}

#[test]
fn reads_a_skipped_test_as_neither_passed_nor_failed() {
    let s = parse_trx_report(&failing_trx()).unwrap().unwrap().summary;
    assert_eq!(
        (s.total, s.passed, s.failed, s.skipped),
        (5.0, 3.0, 1.0, 1.0)
    );
}

#[test]
fn returns_null_not_an_empty_run_for_a_report_with_no_summary() {
    assert!(
        parse_trx_report(r#"<TestRun id="x"><Results>"#)
            .unwrap()
            .is_none()
    );
    assert!(parse_trx_report("").unwrap().is_none());
}

#[test]
fn a_run_that_exited_non_zero_is_not_reported_as_passed() {
    run(async {
        let b = Bench::with(|_| {
            Done {
            stdout: "  Game.Tests -> /work/bin/Game.Tests.dll\nTest run for /work/bin/Game.Tests.dll (.NETCoreApp,Version=v8.0)\n".to_owned(),
            stderr: "The active test run was aborted. Reason: Test host process crashed".to_owned(),
            exit_code: 1,
            ..Done::default()
        }
        });
        let result = b.test("{}").await;
        assert!(is_error(&result));
        assert!(content(&result).contains("Result: FAILED"));
        assert!(!content(&result).contains("Result: PASSED"));
    });
}

const PRUNE_LINE: &str = "         Failed to load prune package data from PrunePackageData folder, loading from targeting packs instead";

fn turkish_passing_console() -> String {
    [
        "     1>AddPrunePackageReferences:",
        "         Loading prune package data from PrunePackageData folder",
        PRUNE_LINE,
        "         Game.Tests -> /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll",
        "/work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll (.NETCoreApp,Version=v10.0) için test çalıştırması",
        "Toplam 1 test dosyası belirtilen desenle eşleşti.",
        "  Başarılı Game.Tests.BoardTests.ClearsRow [4 ms]",
        "  Başarılı Game.Tests.BoardTests.Cases(n: 1) [< 1 ms]",
        "",
        "Test Çalıştırması Başarılı.",
        "Toplam test sayısı: 2",
        "     Geçti: 2",
        " Toplam süre: 0,4120 Saniye",
    ]
    .join("\n")
}

fn turkish_failing_console() -> String {
    [
        "     1>AddPrunePackageReferences:",
        "         Loading prune package data from PrunePackageData folder",
        PRUNE_LINE,
        "  Başarılı Game.Tests.BoardTests.ClearsRow [4 ms]",
        "  Atlandı Game.Tests.BoardTests.Later [1 ms]",
        "  Başarılı Game.Tests.BoardTests.Cases(n: 1) [< 1 ms]",
        "  Başarılı Game.Tests.BoardTests.Cases(n: 2) [< 1 ms]",
        "  Başarısız Game.Tests.BoardTests.BoardSwapFails [< 1 ms]",
        "  Hata İletisi:",
        "   swap broke",
        "  Yığın İzleme:",
        "     at Game.Tests.BoardTests.BoardSwapFails() in /work/Game.Tests/UnitTest1.cs:line 9",
        "",
        "Test Çalıştırması Başarısız.",
        "Toplam test sayısı: 5",
        "     Geçti: 3",
        "     Başarısız: 1",
        "    Atlandı: 1",
        " Toplam süre: 0,5091 Saniye",
    ]
    .join("\n")
}

fn trx_result(name: &str, outcome: &str, message: Option<&str>) -> String {
    let head = format!(
        "    <UnitTestResult executionId=\"e-{name}\" testId=\"t-{name}\" testName=\"{name}\" computerName=\"host\" duration=\"00:00:00.0003766\" testType=\"13cdc9d9-ddb5-4fa4-a97d-d965ccfc6d4b\" outcome=\"{outcome}\" testListId=\"8c84fa94-04c1-424b-9868-57a2d4851a1d\""
    );
    match message {
        None => format!("{head} />"),
        Some(message) => format!(
            "{head}>\n      <Output>\n        <ErrorInfo>\n          <Message>{message}</Message>\n          <StackTrace>   at {name}() in /work/Game.Tests/UnitTest1.cs:line 9</StackTrace>\n        </ErrorInfo>\n      </Output>\n    </UnitTestResult>"
        ),
    }
}

/// `[total, executed, passed, failed]`.
fn trx(counters: [u32; 4], results: &[String]) -> String {
    let [total, executed, passed, failed] = counters;
    let outcome = if failed > 0 { "Failed" } else { "Completed" };
    let mut lines = vec![
        "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>".to_owned(),
        "<TestRun id=\"d2eff84b\" name=\"@host 2026-10-11 14:09:00\" xmlns=\"http://microsoft.com/schemas/VisualStudio/TeamTest/2010\">".to_owned(),
    ];
    if !results.is_empty() {
        lines.push("  <Results>".to_owned());
        lines.extend_from_slice(results);
        lines.push("  </Results>".to_owned());
    }
    lines.push(format!("  <ResultSummary outcome=\"{outcome}\">"));
    lines.push(format!(
        "    <Counters total=\"{total}\" executed=\"{executed}\" passed=\"{passed}\" failed=\"{failed}\" error=\"0\" timeout=\"0\" aborted=\"0\" inconclusive=\"0\" passedButRunAborted=\"0\" notRunnable=\"0\" notExecuted=\"0\" disconnected=\"0\" warning=\"0\" completed=\"0\" inProgress=\"0\" pending=\"0\" />"
    ));
    lines.push("  </ResultSummary>".to_owned());
    lines.push("</TestRun>".to_owned());
    lines.join("\n")
}

fn failing_trx() -> String {
    trx(
        [5, 4, 3, 1],
        &[
            trx_result("Game.Tests.BoardTests.ClearsRow", "Passed", None),
            trx_result("Game.Tests.BoardTests.Cases(n: 2)", "Passed", None),
            trx_result("Game.Tests.BoardTests.Cases(n: 1)", "Passed", None),
            trx_result(
                "Game.Tests.BoardTests.Later",
                "NotExecuted",
                Some("not yet"),
            ),
            trx_result(
                "Game.Tests.BoardTests.BoardSwapFails",
                "Failed",
                Some("swap broke"),
            ),
        ],
    )
}

fn passing_trx() -> String {
    trx(
        [2, 2, 2, 0],
        &[
            trx_result("Game.Tests.BoardTests.ClearsRow", "Passed", None),
            trx_result("Game.Tests.BoardTests.Cases(n: 1)", "Passed", None),
        ],
    )
}

/// What a filter that matches nothing leaves behind: a report of zero tests.
fn zero_test_trx() -> String {
    trx([0, 0, 0, 0], &[])
}

fn results_directory(spec: &SpawnSpec) -> Option<String> {
    let at = spec.args.iter().position(|a| a == "--results-directory")?;
    spec.args.get(at + 1).cloned()
}

/// One `dotnet test` run: the console it printed, its exit code, and the TRX reports it left
/// in the directory it was told to write them to.
#[derive(Default, Clone)]
struct TestRun {
    stdout: String,
    exit_code: i64,
    trx: Vec<String>,
    timed_out: bool,
}

fn dotnet_test_run(b: &Bench, run: TestRun) -> Rc<RefCell<Option<String>>> {
    let made = Rc::new(RefCell::new(None));
    let seen = made.clone();
    b.play(move |spec| {
        let dir = results_directory(spec);
        seen.borrow_mut().clone_from(&dir);
        if let Some(dir) = dir.filter(|_| !run.trx.is_empty()) {
            fs::create_dir_all(&dir).unwrap();
            for (i, xml) in run.trx.iter().enumerate() {
                let name = format!("host_2026-10-11_14_09_0{i}_net10.0.trx");
                fs::write(path::join(&[&dir, &name]), xml).unwrap();
            }
        }
        Done {
            stdout: run.stdout.clone(),
            exit_code: run.exit_code,
            hangs: run.timed_out,
            ..Done::default()
        }
    });
    made
}

/// The result of `dotnet_test` of `arguments` over one such run.
fn measured(
    arguments: &'static str,
    one: TestRun,
    check: impl FnOnce(ToolExecutionResult) + 'static,
) {
    run(async move {
        if one.timed_out {
            sb_rt::use_virtual_time();
        }
        let b = Bench::new();
        dotnet_test_run(&b, one);
        check(b.test(arguments).await);
    });
}

fn outcome(stdout: &str, exit_code: i64, trx: Vec<String>) -> TestRun {
    TestRun {
        stdout: stdout.to_owned(),
        exit_code,
        trx,
        timed_out: false,
    }
}

#[test]
fn reads_an_all_passing_run_as_passed_whatever_language_the_console_spoke() {
    let one = outcome(&turkish_passing_console(), 0, vec![passing_trx()]);
    measured("{}", one, |result| {
        let text = content(&result);
        assert!(text.contains("Result: PASSED"));
        assert!(text.contains("Total: 2 | Passed: 2 | Failed: 0 | Skipped: 0"));
        assert!(!text.contains("FAILED"));
        assert!(!text.contains("prune package data"));
        assert_eq!(result.is_error, Some(false));
    });
}

#[test]
fn names_the_test_that_failed_and_its_message_not_a_log_line_that_starts_with_failed() {
    let one = outcome(&turkish_failing_console(), 1, vec![failing_trx()]);
    measured("{}", one, |result| {
        let text = content(&result);
        assert!(text.contains("Result: FAILED"));
        assert!(text.contains("Total: 5 | Passed: 3 | Failed: 1 | Skipped: 1"));
        assert!(text.contains("✗ Game.Tests.BoardTests.BoardSwapFails"));
        assert!(text.contains("swap broke"));
        assert!(!text.contains("✗ to load prune package data"));
        assert!(is_error(&result));
    });
}

#[test]
fn says_not_measured_never_passed_when_a_filter_matched_no_test() {
    let one = outcome(
        "No test matches the given testcase filter `FullyQualifiedName~Nope` in /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll",
        0,
        vec![zero_test_trx()],
    );
    let arguments = r#"{"filter":"FullyQualifiedName~Nope","no_build":true}"#;
    measured(arguments, one, |result| {
        let text = content(&result);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(!text.contains("PASSED"));
        assert!(text.contains("No test matches the given testcase filter"));
    });
}

#[test]
fn says_not_measured_when_the_run_wrote_no_report_at_all_nothing_to_test_was_found() {
    let one = outcome(
        "  Game.Core -> /work/Game.Core/bin/Debug/net10.0/Game.Core.dll\n\nBuild succeeded.\n    0 Warning(s)\n    0 Error(s)",
        0,
        Vec::new(),
    );
    measured("{}", one, |result| {
        assert!(content(&result).contains("Result: NOT MEASURED"));
        assert!(!content(&result).contains("PASSED"));
    });
}

#[test]
fn is_never_green_on_a_report_it_cannot_read_whatever_the_console_claims() {
    let one = outcome(
        "Passed!  - Failed:     0, Passed:     3, Skipped:     0, Total:     3, Duration: 8 ms - Game.Tests.dll (net8.0)",
        0,
        vec![
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<TestRun id=\"x\" name=\"cut short\">\n  <Results>\n"
                .to_owned(),
        ],
    );
    measured("{}", one, |result| {
        assert!(content(&result).contains("Result: NOT MEASURED"));
        assert!(!content(&result).contains("PASSED"));
    });
}

#[test]
fn says_not_measured_when_every_test_was_skipped() {
    let skipped = trx_result(
        "Game.Tests.BoardTests.Later",
        "NotExecuted",
        Some("not yet"),
    );
    let one = outcome("", 0, vec![trx([1, 0, 0, 0], &[skipped])]);
    measured("{}", one, |result| {
        assert!(content(&result).contains("Result: NOT MEASURED"));
        assert!(content(&result).contains("Skipped: 1"));
    });
}

#[test]
fn is_failed_when_the_report_records_a_failure_even_if_dotnet_exited_0() {
    measured("{}", outcome("", 0, vec![failing_trx()]), |result| {
        assert!(content(&result).contains("Result: FAILED"));
        assert!(is_error(&result));
    });
}

#[test]
fn sums_the_reports_of_every_test_project_in_a_solution() {
    let one = outcome("", 1, vec![failing_trx(), passing_trx()]);
    measured("{}", one, |result| {
        assert!(content(&result).contains("Total: 7 | Passed: 5 | Failed: 1 | Skipped: 1"));
    });
}

#[test]
fn shows_the_output_when_the_run_failed_before_any_test_did_a_build_error() {
    let one = outcome(
        "/work/Game/Board.cs(12,5): error CS1002: ; expected [/work/Game/Game.csproj]\n\nBuild FAILED.",
        1,
        Vec::new(),
    );
    measured("{}", one, |result| {
        assert!(content(&result).contains("Result: FAILED"));
        assert!(content(&result).contains("error CS1002"));
    });
}

#[test]
fn is_failed_and_says_it_was_stopped_when_a_run_hung_past_its_time_limit() {
    let one = TestRun {
        timed_out: true,
        ..outcome(
            "  Passed Game.Tests.BoardTests.ClearsRow [4 ms]",
            124,
            Vec::new(),
        )
    };
    measured("{}", one, |result| {
        assert!(content(&result).contains("Result: FAILED"));
        assert!(content(&result).contains("stopped at its time limit"));
        assert!(is_error(&result));
    });
}

#[test]
fn removes_the_report_directory_it_made() {
    run(async {
        let b = Bench::new();
        let made = dotnet_test_run(&b, outcome("", 0, vec![passing_trx()]));
        b.test("{}").await;
        let dir = made.borrow().clone().unwrap();
        assert!(!w6t2_shell_support::path_exists(&dir));
    });
}

const COMPILE_ERROR: &str = "  Determining projects to restore...\n  All projects are up-to-date for restore.\n/work/Game.Tests/UnitTest1.cs(8,11): error CS1002: ; expected [/work/Game.Tests/Game.Tests.csproj]\n\nBuild FAILED.\n\n/work/Game.Tests/UnitTest1.cs(8,11): error CS1002: ; expected [/work/Game.Tests/Game.Tests.csproj]\n    0 Warning(s)\n    1 Error(s)";
const TESTS: &str = "Game.Tests/Game.Tests.csproj";
const ON_TESTS: &str = r#"{"project":"Game.Tests/Game.Tests.csproj"}"#;
const NO_BUILD: &str = r#"{"project":"Game.Tests/Game.Tests.csproj","no_build":true}"#;

#[derive(Clone, Copy)]
enum Failure {
    Prints(&'static str),
    TimesOut,
}

/// The source on disk: whether it compiles and whether its tests fail.
struct Source {
    compiles: Cell<bool>,
    tests_fail: bool,
    compile_failure: Failure,
}

/// dotnet over one project: a build (or a building test) compiles the source as it is now;
/// `--no-build` runs the last DLL that compiled, whose one test passes. A shell line runs its
/// `&&`/`;` commands the way bash would, `> file` takes a command's output away from the line,
/// and `> file 2>&1` its errors as well.
struct OnDisk {
    bench: Bench,
    source: Rc<Source>,
    calls: Rc<RefCell<Vec<Vec<String>>>>,
}

fn dotnet(source: &Source, calls: &RefCell<Vec<Vec<String>>>, args: &[String]) -> Done {
    calls.borrow_mut().push(args.to_vec());
    if !args.iter().any(|a| a == "--no-build") && !source.compiles.get() {
        return match source.compile_failure {
            Failure::Prints(stdout) => printed(stdout, 1),
            Failure::TimesOut => Done {
                exit_code: 124,
                hangs: true,
                ..Done::default()
            },
        };
    }
    if args.first().map(String::as_str) == Some("build") {
        return printed(
            "  Game.Tests -> /work/bin/Game.Tests.dll\n\nBuild succeeded.",
            0,
        );
    }
    if let Some(at) = args.iter().position(|a| a == "--results-directory") {
        let dir = &args[at + 1];
        fs::create_dir_all(dir).unwrap();
        let report = if source.tests_fail {
            failing_trx()
        } else {
            passing_trx()
        };
        fs::write(path::join(&[dir, "host_net10.0.trx"]), report).unwrap();
    }
    if source.tests_fail {
        Done {
            stdout: "  Failed Game.Tests.BoardTests.BoardSwapFails [1 ms]\nFailed!  - Failed:     1, Passed:     3, Skipped:     1, Total:     5, Duration: 9 ms - Game.Tests.dll (net10.0)\n\nBuild FAILED.\n    0 Warning(s)\n    0 Error(s)".to_owned(),
            stderr: "[xUnit.net 00:00:00.13]     Game.Tests.BoardTests.BoardSwapFails [FAIL]\n".to_owned(),
            exit_code: 1,
            ..Done::default()
        }
    } else {
        printed(
            "Passed!  - Failed:     0, Passed:     1, Skipped:     0, Total:     1, Duration: 6 ms - Game.Tests.dll (net10.0)",
            0,
        )
    }
}

fn shell_line(source: &Source, calls: &RefCell<Vec<Vec<String>>>, line: &str) -> Done {
    let mut parts: Vec<(&str, &str)> = Vec::new();
    let mut joined = ";";
    let mut rest = line;
    loop {
        let next = [("&&", rest.split_once("&&")), (";", rest.split_once(';'))]
            .into_iter()
            .filter_map(|(op, cut)| cut.map(|(before, after)| (op, before, after)))
            .min_by_key(|(_, before, _)| before.encode_utf16().count());
        let Some((op, before, after)) = next else {
            parts.push((joined, rest.trim()));
            break;
        };
        parts.push((joined, before.trim()));
        joined = op;
        rest = after;
    }
    let mut out = Done::default();
    for (op, part) in parts {
        if op == "&&" && out.exit_code != 0 {
            continue;
        }
        let words: Vec<&str> = part.split_whitespace().collect();
        let to = words.iter().position(|w| *w == ">");
        let redirect = words.iter().position(|w| *w == ">" || *w == "2>&1");
        let ran = if words.first() == Some(&"dotnet") {
            let args: Vec<String> = words[1..redirect.unwrap_or(words.len())]
                .iter()
                .map(|w| (*w).to_owned())
                .collect();
            dotnet(source, calls, &args)
        } else {
            Done::default()
        };
        if to.is_none() {
            out.stdout.push_str(&ran.stdout);
            out.stdout.push('\n');
        }
        if to.is_none_or(|i| !words[i..].contains(&"2>&1")) {
            out.stderr.push_str(&ran.stderr);
        }
        out.exit_code = ran.exit_code;
        if ran.hangs {
            out.hangs = true;
            break;
        }
    }
    out
}

fn on_disk(compiles: bool, tests_fail: bool, compile_failure: Failure) -> OnDisk {
    let source = Rc::new(Source {
        compiles: Cell::new(compiles),
        tests_fail,
        compile_failure,
    });
    let calls = Rc::new(RefCell::new(Vec::new()));
    let (s, c) = (source.clone(), calls.clone());
    let bench = workspace();
    bench.play(move |spec| {
        if spec.file == "dotnet" {
            dotnet(&s, &c, &spec.args)
        } else {
            shell_line(&s, &c, spec.args.last().unwrap())
        }
    });
    OnDisk {
        bench,
        source,
        calls,
    }
}

fn broken() -> OnDisk {
    on_disk(false, false, Failure::Prints(COMPILE_ERROR))
}

fn failing_tests() -> OnDisk {
    on_disk(true, true, Failure::Prints(COMPILE_ERROR))
}

fn workspace() -> Bench {
    let b = Bench::new();
    for name in ["Game.Core", "Game.Tests"] {
        b.world.write(
            &format!("{name}/{name}.csproj"),
            "<Project Sdk=\"Microsoft.NET.Sdk\" />",
        );
    }
    b
}

/// The test runs the stand-in was asked for.
fn test_calls(disk: &OnDisk) -> usize {
    disk.calls
        .borrow()
        .iter()
        .filter(|args| args[0] == "test")
        .count()
}

impl OnDisk {
    async fn line(&self, command: &str) -> ToolExecutionResult {
        let arguments = format!(r#"{{"command":{}}}"#, quoted(command));
        self.bench
            .call("shell_exec", &arguments, self.bench.at())
            .await
    }
}

#[test]
fn does_not_run_the_last_good_dll_after_the_build_failed_and_names_the_failure() {
    run(async {
        let disk = broken();
        let b = &disk.bench;
        let mut verifier = written("Game.Tests/UnitTest1.cs");

        let build = b.build(ON_TESTS).await;
        assert!(is_error(&build));
        tracked(&mut verifier, "dotnet_build", ON_TESTS, &build);

        let result = b.test(NO_BUILD).await;
        let text = content(&result);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(!text.contains("PASSED"));
        assert!(text.contains("CS1002"));
        assert!(text.contains(&sb_js::path::join(&[TESTS])));
        assert_eq!(result.is_error, Some(false));
        assert_eq!(test_calls(&disk), 0);

        tracked(&mut verifier, "dotnet_test", NO_BUILD, &result);
        assert!(verifier.needs_verification());
    });
}

#[test]
fn runs_again_once_a_build_of_the_same_target_has_succeeded() {
    run(async {
        let disk = broken();
        let b = &disk.bench;
        b.build(ON_TESTS).await;
        disk.source.compiles.set(true);
        assert_eq!(b.build(ON_TESTS).await.is_error, Some(false));
        assert!(content(&b.test(NO_BUILD).await).contains("Result: PASSED"));
    });
}

#[test]
fn is_refused_after_a_failed_build_of_another_project_in_the_workspace_a_referenced_library_is_stale_too()
 {
    run(async {
        let disk = broken();
        let b = &disk.bench;
        b.build(r#"{"project":"Game.Core/Game.Core.csproj"}"#).await;
        disk.source.compiles.set(true);
        b.build(ON_TESTS).await;
        let text = content(&b.test(NO_BUILD).await);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(text.contains(&sb_js::path::join(&["Game.Core/Game.Core.csproj"])));
    });
}

#[test]
fn treats_a_building_dotnet_test_that_failed_to_compile_as_a_failed_build_and_one_that_exited_0_as_a_clean_one()
 {
    run(async {
        let disk = broken();
        let b = &disk.bench;
        assert!(content(&b.test(ON_TESTS).await).contains("Result: FAILED"));
        assert!(content(&b.test(NO_BUILD).await).contains("Result: NOT MEASURED"));
        disk.source.compiles.set(true);
        assert!(content(&b.test(ON_TESTS).await).contains("Result: PASSED"));
        assert!(content(&b.test(NO_BUILD).await).contains("Result: PASSED"));
    });
}

#[test]
fn does_not_read_a_building_run_whose_tests_failed_as_a_failed_build() {
    run(async {
        let disk = failing_tests();
        let b = &disk.bench;
        assert!(content(&b.test(ON_TESTS).await).contains("Result: FAILED"));
        let text = content(&b.test(NO_BUILD).await);
        assert!(text.contains("Result: FAILED"));
        assert!(text.contains("✗ Game.Tests.BoardTests.BoardSwapFails"));
    });
}

#[test]
fn does_not_hold_one_workspace_s_failed_build_against_another() {
    run(async {
        let disk = broken();
        let b = &disk.bench;
        b.build(ON_TESTS).await;
        let other = workspace();
        let result = b.call("dotnet_test", NO_BUILD, other.at()).await;
        assert!(content(&result).contains("Result: PASSED"));
    });
}

fn a_report_less_failure(failure: Failure, named: &'static str) {
    run(async move {
        if matches!(failure, Failure::TimesOut) {
            sb_rt::use_virtual_time();
        }
        let disk = on_disk(false, false, failure);
        let b = &disk.bench;
        assert!(content(&b.test(ON_TESTS).await).contains("Result: FAILED"));
        let text = content(&b.test(NO_BUILD).await);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(!text.contains("PASSED"));
        assert!(text.contains(named), "{text}");
    });
}

#[test]
fn a_failed_build_an_analyzer_error_whose_code_is_mixed_case() {
    a_report_less_failure(
        Failure::Prints(
            "/work/Game.Tests/UnitTest1.cs(9,17): error xUnit1001: Fact methods cannot have parameters. [/work/Game.Tests/Game.Tests.csproj]\n\nBuild FAILED.\n    0 Warning(s)\n    1 Error(s)",
        ),
        "xUnit1001",
    );
}

#[test]
fn a_failed_build_an_error_with_no_code() {
    a_report_less_failure(
        Failure::Prints(
            "/work/Game.Tests/Game.Tests.csproj : error : The project file could not be loaded.\n\nBuild FAILED.",
        ),
        "error : The project file",
    );
}

#[test]
fn a_failed_build_a_run_stopped_at_its_time_limit_before_any_test_host_started() {
    a_report_less_failure(Failure::TimesOut, "timed out");
}

#[test]
fn does_not_run_dotnet_test_no_build_after_dotnet_build_failed_and_the_gate_keeps_the_debt() {
    run(async {
        let disk = broken();
        let mut verifier = written("Game.Tests/UnitTest1.cs");
        disk.bench.build(ON_TESTS).await;

        let command = format!("dotnet test {TESTS} --no-build");
        let result = disk.line(&command).await;
        let text = content(&result);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(text.contains("CS1002"));
        assert!(!text.contains("Passed!"));
        assert_eq!(test_calls(&disk), 0);

        let input = format!(r#"{{"command":{}}}"#, quoted(&command));
        tracked(&mut verifier, "shell_exec", &input, &result);
        assert!(verifier.needs_verification());
    });
}

#[test]
fn records_a_shell_dotnet_build_that_failed_so_dotnet_test_no_build_is_refused() {
    run(async {
        let disk = broken();
        assert!(is_error(&disk.line(&format!("dotnet build {TESTS}")).await));
        let text = content(&disk.bench.test(NO_BUILD).await);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(text.contains("dotnet build"));
        assert!(text.contains("CS1002"));
    });
}

fn a_hidden_build(command: &'static str) {
    run(async move {
        let disk = broken();
        let b = &disk.bench;
        let mut verifier = written("Game.Tests/UnitTest1.cs");

        let build = disk.line(command).await;
        assert!(is_error(&build));
        assert!(!content(&build).contains("CS1002"));

        let result = b.test(NO_BUILD).await;
        let text = content(&result);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(!text.contains("PASSED"));
        assert!(text.contains("shell_exec dotnet build"));
        assert!(text.contains("exit code 1"));
        tracked(&mut verifier, "dotnet_test", NO_BUILD, &result);
        assert!(verifier.needs_verification());
        let again = disk.line(&format!("dotnet test {TESTS} --no-build")).await;
        assert!(content(&again).contains("Result: NOT MEASURED"));
        assert_eq!(test_calls(&disk), 0);

        disk.source.compiles.set(true);
        assert_eq!(disk.line(command).await.is_error, Some(false));
        assert!(content(&b.test(NO_BUILD).await).contains("Result: PASSED"));
    });
}

#[test]
fn records_a_shell_dotnet_build_by_its_exit_code_sent_to_dev_null() {
    a_hidden_build("dotnet build Game.Tests/Game.Tests.csproj > /dev/null");
}

#[test]
fn records_a_shell_dotnet_build_by_its_exit_code_sent_to_a_log_with_its_errors() {
    a_hidden_build("dotnet build Game.Tests/Game.Tests.csproj > build.log 2>&1");
}

#[test]
fn records_a_shell_dotnet_build_by_its_exit_code_sent_to_dev_null_after_cd() {
    a_hidden_build("cd Game.Tests && dotnet build > /dev/null");
}

fn a_silent_line(command: &'static str) {
    run(async move {
        let disk = broken();
        let b = &disk.bench;
        let mut verifier = written("Game.Tests/UnitTest1.cs");

        let line = disk.line(command).await;
        assert!(is_error(&line));
        assert!(!content(&line).contains("CS1002"));

        let result = b.test(NO_BUILD).await;
        let text = content(&result);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(!text.contains("PASSED"));
        assert!(text.contains("exit code 1"));
        tracked(&mut verifier, "dotnet_test", NO_BUILD, &result);
        assert!(verifier.needs_verification());

        disk.source.compiles.set(true);
        assert_eq!(disk.line(command).await.is_error, Some(false));
        assert!(content(&b.test(NO_BUILD).await).contains("Result: PASSED"));
    });
}

#[test]
fn records_a_silent_line_a_hidden_build_then_a_no_build_test_that_never_ran() {
    a_silent_line(
        "dotnet build Game.Tests/Game.Tests.csproj > /dev/null && dotnet test Game.Tests/Game.Tests.csproj --no-build",
    );
}

#[test]
fn records_a_silent_line_a_building_dotnet_test_with_its_output_hidden() {
    a_silent_line("dotnet test Game.Tests/Game.Tests.csproj > /dev/null");
}

#[test]
fn records_a_silent_line_a_building_dotnet_test_with_its_output_and_errors_in_a_log() {
    a_silent_line("dotnet test Game.Tests/Game.Tests.csproj > test.log 2>&1");
}

#[test]
fn holds_a_line_that_printed_nothing_against_its_build_even_when_its_tests_were_what_failed() {
    run(async {
        let disk = failing_tests();
        let b = &disk.bench;
        let line = disk
            .line(&format!("dotnet test {TESTS} > test.log 2>&1"))
            .await;
        assert!(is_error(&line));

        let text = content(&b.test(NO_BUILD).await);
        assert!(text.contains("Result: NOT MEASURED"));
        assert!(!text.contains("PASSED"));

        assert_eq!(b.build(ON_TESTS).await.is_error, Some(false));
        let measured = content(&b.test(NO_BUILD).await);
        assert!(measured.contains("Result: FAILED"));
        assert!(measured.contains("✗ Game.Tests.BoardTests.BoardSwapFails"));
    });
}

fn failed_tests_are_no_failed_build(command: &'static str) {
    run(async move {
        let disk = failing_tests();
        assert!(is_error(&disk.line(command).await));
        let text = content(&disk.bench.test(NO_BUILD).await);
        assert!(text.contains("Result: FAILED"));
        assert!(!text.contains("NOT MEASURED"));
    });
}

#[test]
fn a_line_whose_tests_failed_a_building_dotnet_test_with_its_output_hidden() {
    failed_tests_are_no_failed_build("dotnet test Game.Tests/Game.Tests.csproj > /dev/null");
}

#[test]
fn a_line_whose_tests_failed_a_hidden_build_that_compiled_then_a_no_build_test() {
    failed_tests_are_no_failed_build(
        "dotnet build Game.Tests/Game.Tests.csproj > /dev/null && dotnet test Game.Tests/Game.Tests.csproj --no-build",
    );
}

#[test]
fn a_line_whose_tests_failed_a_hidden_build_that_compiled_then_a_hidden_no_build_test() {
    failed_tests_are_no_failed_build(
        "dotnet build Game.Tests/Game.Tests.csproj > /dev/null && dotnet test Game.Tests/Game.Tests.csproj --no-build > /dev/null",
    );
}

#[test]
fn says_not_measured_when_the_line_s_own_build_failed_before_its_no_build_test_ran() {
    run(async {
        let disk = broken();
        let result = disk.line("dotnet build; dotnet test --no-build").await;
        assert!(content(&result).contains("Result: NOT MEASURED"));
        assert_eq!(
            meta(&result, "verdict"),
            Some(w6t2_shell_support::text("NOT MEASURED"))
        );
    });
}

#[test]
fn runs_a_line_that_rebuilds_before_its_no_build_test_and_a_clean_shell_build_clears_the_failure_for_dotnet_test_too()
 {
    run(async {
        let disk = broken();
        let b = &disk.bench;
        b.build(ON_TESTS).await;
        disk.source.compiles.set(true);

        let line = disk
            .line(&format!(
                "dotnet build {TESTS} 2>&1 && dotnet test {TESTS} --no-build"
            ))
            .await;
        assert_eq!(line.is_error, Some(false));
        assert!(content(&line).contains("Passed!"));
        assert!(!content(&line).contains("NOT MEASURED"));
        assert!(content(&b.test(NO_BUILD).await).contains("Result: PASSED"));
    });
}

#[test]
fn keeps_a_line_whose_own_build_failed_under_an_error_and_says_its_tests_were_not_measured() {
    run(async {
        let disk = broken();
        let result = disk.line("dotnet build && dotnet test --no-build").await;
        assert!(is_error(&result));
        assert!(content(&result).contains("Result: NOT MEASURED"));
        assert_eq!(test_calls(&disk), 0);
    });
}

#[test]
fn does_not_read_a_shell_dotnet_test_whose_tests_failed_as_a_failed_build() {
    run(async {
        let disk = failing_tests();
        assert!(is_error(&disk.line(&format!("dotnet test {TESTS}")).await));
        let text = content(&disk.line(&format!("dotnet test {TESTS} --no-build")).await);
        assert!(!text.contains("NOT MEASURED"));
        assert!(text.contains("Failed!"));
    });
}

async fn gate_after(one: TestRun) -> SelfVerification {
    let b = Bench::new();
    let mut verifier = written("Game.Tests/BoardTests.cs");
    dotnet_test_run(&b, one);
    let result = b.test("{}").await;
    tracked(&mut verifier, "dotnet_test", "{}", &result);
    verifier
}

#[test]
fn keeps_the_written_tests_owed_after_a_run_of_zero_tests() {
    run(async {
        let mut verifier = gate_after(outcome("", 0, vec![zero_test_trx()])).await;
        assert!(verifier.needs_verification());
        assert!(
            verifier
                .get_prompt()
                .unwrap()
                .to_string_lossy()
                .contains("[TESTS NOT RUN]")
        );
    });
}

#[test]
fn still_clears_them_after_a_run_that_passed() {
    run(async {
        let one = outcome(&turkish_passing_console(), 0, vec![passing_trx()]);
        assert!(!gate_after(one).await.needs_verification());
    });
}

fn has_properties(tool: &dyn IToolBase, names: &[&str]) {
    let Some(Value::Object(ref properties)) = tool.input_schema().get("properties").cloned() else {
        panic!("no properties");
    };
    for name in names {
        assert!(properties.get(*name).is_some(), "{name}");
    }
}

#[test]
fn dotnet_build_has_correct_metadata() {
    let tool = DotnetBuildTool::new();
    assert_eq!(tool.name(), "dotnet_build");
    has_properties(&tool, &["project", "configuration"]);
}

fn blocked_in_read_only_mode(name: &'static str) {
    run(async move {
        let b = Bench::new();
        let result = b.call(name, "{}", read_only(b.at())).await;
        assert!(is_error(&result));
        assert!(content(&result).contains("read-only"));
        assert!(b.host.specs.borrow().is_empty());
    });
}

#[test]
fn dotnet_build_blocks_in_read_only_mode() {
    blocked_in_read_only_mode("dotnet_build");
}

#[test]
fn dotnet_build_handles_dotnet_not_installed_gracefully() {
    run(async {
        let result = Bench::new().build("{}").await;
        assert!(!result.content.units().is_empty());
    });
}

#[test]
fn takes_a_configuration_name_only_for_build_and_test_alike_tls_17() {
    run(async {
        let b = Bench::new();
        for configuration in [r#""-p:Foo=bar""#, r#""Release; x""#, r#""""#, "7"] {
            for name in ["dotnet_build", "dotnet_test"] {
                let arguments = format!(r#"{{"configuration":{configuration}}}"#);
                let result = b.call(name, &arguments, b.at()).await;
                assert!(
                    content(&result).contains("'configuration' must be a build configuration name"),
                    "{configuration}"
                );
                assert!(b.host.specs.borrow().is_empty());
            }
        }
        b.build(r#"{"configuration":"Staging"}"#).await;
        let args = b.host.specs.borrow().last().unwrap().args.clone();
        assert!(args.windows(2).any(|w| w == ["-c", "Staging"]));
    });
}

#[test]
fn dotnet_test_has_correct_metadata() {
    let tool = DotnetTestTool::new();
    assert_eq!(tool.name(), "dotnet_test");
    has_properties(&tool, &["filter", "no_build"]);
}

#[test]
fn dotnet_test_blocks_in_read_only_mode() {
    blocked_in_read_only_mode("dotnet_test");
}

#[test]
fn dotnet_test_handles_dotnet_not_installed_gracefully() {
    run(async {
        let result = Bench::new().test("{}").await;
        assert!(!result.content.units().is_empty());
    });
}

#[test]
fn is_refused_by_the_guard_before_the_tool_has_to_refuse_it() {
    for name in ["dotnet_build", "dotnet_test"] {
        let verdict = check_read_only_block(name, true);
        assert!(!verdict.allowed);
        assert!(verdict.suggestion.unwrap().contains("bin/ and obj/"));
    }
}

#[test]
fn is_not_promised_by_the_read_only_system_prompt() {
    let prompt = get_read_only_system_prompt();
    assert!(!prompt.contains("Running builds and tests (read-only verification)"));
    let after = prompt.split_once("Blocked Operations").unwrap().1;
    assert!(after.contains("Running builds and tests"));
}

#[test]
fn still_refuses_at_the_tool_when_called_directly_in_read_only_mode() {
    blocked_in_read_only_mode("dotnet_build");
    blocked_in_read_only_mode("dotnet_test");
}

fn withholds_secrets(name: &'static str) {
    run(async move {
        let b = Bench::new();
        let env = b.world.env(&[(
            "STRADA_TEST_PROVIDER_API_KEY".to_owned(),
            "must-not-leak".to_owned(),
        )]);
        let host = ScriptHost::new(env, |_| missing());
        let b = Bench { host, ..b };
        b.call(name, "{}", b.at()).await;
        let specs = b.host.specs.borrow();
        let env = specs.last().unwrap().env.clone().unwrap();
        let held = |key: &str| env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        assert!(env.iter().all(|(_, v)| v != "must-not-leak"));
        assert_eq!(
            held("PATH").unwrap(),
            b.world
                .env(&[])
                .iter()
                .find(|(k, _)| k == "PATH")
                .unwrap()
                .1
        );
        assert_eq!(held("DOTNET_NOLOGO"), Some("1"));
        assert_eq!(held("DOTNET_CLI_TELEMETRY_OPTOUT"), Some("1"));
        assert_eq!(held("DOTNET_CLI_UI_LANGUAGE"), Some("en"));
    });
}

#[test]
fn dotnet_build_withholds_secrets_and_keeps_what_dotnet_needs() {
    withholds_secrets("dotnet_build");
}

#[test]
fn dotnet_test_withholds_secrets_and_keeps_what_dotnet_needs() {
    withholds_secrets("dotnet_test");
}

/// The runner is handed the signal when a signal that is aborted while the program hangs
/// stops the run, long before its time limit.
fn hands_the_signal_on(name: &'static str) {
    run(async move {
        sb_rt::use_virtual_time();
        let controller = Rc::new(sb_rt::AbortController::new());
        let abort = controller.clone();
        let b = Bench::with(move |_| {
            let abort = abort.clone();
            sb_rt::detach("cancel", async move {
                sb_rt::next_tick().await;
                sb_rt::next_tick().await;
                abort.abort(sb_rt::AbortReason::Aborted);
                Ok(())
            });
            Done {
                hangs: true,
                ..Done::default()
            }
        });
        let at = ToolContext {
            signal: Some(controller.signal().clone()),
            ..b.at()
        };
        let result = b.call(name, "{}", at).await;
        assert!(content(&result).contains("cancel"), "{}", content(&result));
    });
}

#[test]
fn dotnet_build_hands_the_run_s_signal_to_the_process() {
    hands_the_signal_on("dotnet_build");
}

#[test]
fn dotnet_test_hands_the_run_s_signal_to_the_process() {
    hands_the_signal_on("dotnet_test");
}

/// Not a case of the original's tests: the time limits the two tools give the runner.
#[test]
fn a_hung_dotnet_is_stopped_at_the_tool_s_own_limit() {
    for (name, limit) in [("dotnet_build", 120_000.0), ("dotnet_test", 300_000.0)] {
        run(async move {
            sb_rt::use_virtual_time();
            let b = Bench::with(|_| Done {
                hangs: true,
                ..Done::default()
            });
            let before = sb_rt::date_now();
            let result = b.call(name, "{}", b.at()).await;
            let took = sb_rt::date_now() - before;
            assert!(took >= limit && took < limit + 10_000.0, "{name}: {took}");
            assert!(is_error(&result), "{}", content(&result));
        });
    }
}
