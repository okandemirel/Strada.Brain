//! `dotnet_build` and `dotnet_test` against a real .NET SDK: the original (run here through
//! `fixtures/sb-app/W12-REAL1/dotnet.ts`) and the port, each on its own copy of an invented xunit
//! project, call for call. The recorded run of the original (`dotnet.json`, Linux, SDK 8.0) is
//! the floor: verdicts, error flags and counts must be the same on every SDK.
//!
//! Needs a .NET SDK, Node and the packages restored into `rust/target/w12-real1-nuget`
//! (`dotnet restore rust/fixtures/sb-app/W12-REAL1/project --packages rust/target/w12-real1-nuget`,
//! on a copy of that folder). No feed is asked while it runs.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::{Object, Value};
use sb_js::jsre::{self, RegExp};
use sb_tools::agents::tools::dotnet_tools::{DotnetBuildTool, DotnetTestTool, reset_failed_builds};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

/// Times and the folder are the run's own (the same list as `dotnet.ts`).
fn mask(text: &str, project: &str) -> String {
    let mut out: Vec<u16> = text.replace(project, "<project>").encode_utf16().collect();
    for (pattern, with) in [
        (r"Time Elapsed [\d:.]+", "Time Elapsed <time>"),
        (r"Duration: [^\n-]+", "Duration: <time> "),
        (r"\[[\d.,]+ (ms|s|m)\]", "[<time>]"),
        (r"\[xUnit\.net [\d:.]+\]", "[xUnit.net <time>]"),
        (r"\(in [\d.,]+ (ms|sec|min)\)", "(in <time>)"),
        (r"strada-dotnet-test-\w+/\S+\.trx", "<report>.trx"),
        (r"compilation - [0-9a-f-]+", "compilation - <id>"),
    ] {
        let mut re = RegExp::from_str(pattern, "g").unwrap();
        let with: Vec<u16> = with.encode_utf16().collect();
        out = jsre::replace(&out, &mut re, &with);
    }
    String::from_utf16(&out).unwrap()
}

const RAW: &str = "\n--- Raw Output ---\n";

/// The tool's own text, and of the console output it appends the closing summary: the rest is
/// MSBuild's log, whose order and length are the run's own.
fn split(content: &str) -> (String, String) {
    match content.split_once(RAW) {
        Some((head, raw)) => {
            let closing = raw
                .rfind("\nBuild ")
                .and_then(|at| raw.get(at..))
                .unwrap_or_default()
                .to_owned();
            (format!("{head}{RAW}"), closing)
        }
        None => (content.to_owned(), String::new()),
    }
}

fn text(step: &Value, key: &str) -> String {
    step.get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

#[test]
#[ignore = "needs a .NET SDK and restored packages (see the module's head)"]
fn dotnet_build_and_dotnet_test_say_what_the_original_says() {
    let repository = repository();
    let packages = repository.join("rust/target/w12-real1-nuget");
    assert!(packages.is_dir(), "restore the packages into {packages:?}");
    let home = sb_replay::TempDir::new().unwrap();
    let home = Path::new(&home.path()).canonicalize().unwrap();
    let (original_dir, port_dir) = (home.join("orig"), home.join("port"));
    let answers = home.join("original.json");

    let script = repository.join("rust/fixtures/sb-app/W12-REAL1/dotnet.ts");
    let status = Command::new("node")
        .args(["--import", "tsx"])
        .arg(&script)
        .current_dir(&repository)
        .env("W12_PROJECT", &original_dir)
        .env("W12_NUGET", &packages)
        .env("SB_REPLAY_OUT", &answers)
        .status()
        .unwrap();
    assert!(status.success(), "the original's run failed");
    let original = sb_js::json::parse(&std::fs::read_to_string(&answers).unwrap()).unwrap();
    let original = original.as_array().unwrap().to_vec();

    let recorded =
        sb_replay::read_to_string(repository.join("rust/fixtures/sb-app/W12-REAL1/dotnet.json"));
    let recorded = sb_js::json::parse(&recorded.unwrap()).unwrap();
    let recorded = recorded.as_array().unwrap().to_vec();
    assert_eq!(recorded.len(), original.len());

    // The port's copy: the same files and the same package folder.
    std::fs::create_dir_all(&port_dir).unwrap();
    for name in ["Sample.csproj", "Tests.cs", "nuget.config"] {
        std::fs::copy(original_dir.join(name), port_dir.join(name)).unwrap();
    }
    let project = port_dir.to_str().unwrap().to_owned();
    reset_failed_builds();
    let steps = original.clone();
    sb_rt::run(async move {
        for (expected, floor) in steps.iter().zip(&recorded) {
            let name = &text(expected, "name");
            if name == "break" {
                std::fs::write(
                    port_dir.join("Broken.cs"),
                    "public class Broken { int Number() => \"text\"; }\n",
                )
                .unwrap();
            }
            if name.starts_with("mended") {
                std::fs::remove_file(port_dir.join("Broken.cs")).unwrap();
            }
            let tool: Box<dyn IToolBase> = match text(expected, "tool").as_str() {
                "dotnet_build" => Box::new(DotnetBuildTool::new()),
                _ => Box::new(DotnetTestTool::new()),
            };
            let input: Object = expected.get("input").unwrap().as_object().unwrap().clone();
            let at = ToolContext {
                project_path: project.clone(),
                working_directory: project.clone(),
                ..ToolContext::default()
            };
            let done = tool.execute(input, at).await.unwrap();

            let content = mask(&done.content.to_string_lossy(), &project);
            let (head, closing) = split(&content);
            let (original_head, original_closing) = split(&mask(
                &text(expected, "content"),
                original_dir.to_str().unwrap(),
            ));
            assert_eq!(head, original_head, "{name}");
            assert_eq!(closing, original_closing, "{name}");

            let is_error = done.is_error.unwrap_or(false);
            let mut extra = done.metadata.clone().unwrap_or_default().extra;
            extra.remove("durationMs");
            let metadata = Value::Object(extra);
            for (what, result) in [("the original here", expected), ("as recorded", floor)] {
                assert_eq!(
                    Some(is_error),
                    result.get("isError").and_then(Value::as_bool),
                    "{name}, {what}: {content}"
                );
                let theirs = result.get("metadata").unwrap();
                assert_eq!(
                    sb_js::json::stringify(&metadata),
                    sb_js::json::stringify(theirs),
                    "{name}, {what}"
                );
            }
        }
    })
    .unwrap();
}
