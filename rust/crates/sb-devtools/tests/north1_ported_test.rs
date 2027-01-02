//! The original tests that ask one function, and the original's recorded answers to more inputs.

// Test code may unwrap and panic.
#![allow(clippy::unwrap_used, clippy::panic)]

mod north1;

use sb_devtools::scripts::eval::north_star_scorecard::cli::{default_paths, parse_expectations};
use sb_devtools::scripts::eval::north_star_scorecard::csharp_census::{report_path, strip_csharp};
use sb_devtools::scripts::eval::north_star_scorecard::platform::{
    SpecPlatform, read_spec_platform,
};
use sb_devtools::scripts::eval::north_star_scorecard::unity_readers::{
    Autorotate, screen_orientation_of,
};
use sb_devtools::scripts::eval::north_star_scorecard::vault_classifier::{
    classify_vault_path, path_argument,
};
use sb_js::JsString;
use sb_js::json::{Value, parse};
use sb_log::runtime_paths::{Env, Platform, RuntimePathOptions, resolve_runtime_paths};

fn spec(text: &str) -> SpecPlatform {
    read_spec_platform(&JsString::from(text)).unwrap()
}

#[test]
fn names_the_value_a_path_column_holds_in_place_of_text() {
    let refused = |value: Value| path_argument("paths[1]", &value).unwrap_err().to_string();
    let words = "TypeError [ERR_INVALID_ARG_TYPE]: The \"paths[1]\" argument must be of type string. Received";
    assert_eq!(
        refused(Value::Number(-0.0)),
        format!("{words} type number (-0)")
    );
    assert_eq!(
        refused(Value::Number(0.0)),
        format!("{words} type number (0)")
    );
    assert_eq!(refused(Value::Null), format!("{words} null"));
}

#[test]
fn reads_orientation_as_a_setting_not_as_a_picture_of_a_face() {
    let orientation = |text| {
        spec(text)
            .orientation
            .iter()
            .map(|o| o.value)
            .collect::<Vec<_>>()
    };
    assert_eq!(orientation("Orientation — landscape"), ["landscape"]);
    assert_eq!(
        orientation("A portrait-only layout for phones."),
        ["portrait"]
    );
    assert_eq!(
        orientation("| Screen orientation | Landscape |"),
        ["landscape"]
    );
    assert_eq!(orientation("Supports portrait and landscape."), ["any"]);
    assert!(
        orientation(
            "The keeper's portrait sits beside each letter; old letters are held in portrait frames."
        )
        .is_empty()
    );
}

#[test]
fn reads_a_frame_rate_cap_as_a_cap_and_a_figure_as_a_floor_and_names_the_pipeline() {
    let fps = |text| {
        spec(text)
            .fps
            .iter()
            .map(|(t, quote)| (t.comparator, t.value, quote.to_string_lossy()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        fps("Runs at no more than 24 fps on battery"),
        [("max", 24.0, "24 fps".to_owned())]
    );
    assert_eq!(
        fps("Smooth play at 75 frames per second"),
        [("min", 75.0, "75 frames per second".to_owned())]
    );
    let pipeline = |text| {
        spec(text)
            .pipeline
            .iter()
            .map(|p| p.value)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        pipeline("Built on the High Definition Render Pipeline"),
        ["hdrp"]
    );
    assert_eq!(pipeline("Uses URP for its 2D lights"), ["urp"]);
    assert!(pipeline("a leaking faucet is not a pipeline").is_empty());
}

#[test]
fn maps_unitys_orientation_codes_and_auto_rotation_allowances() {
    let none = Autorotate {
        portrait: Some(0.0),
        portrait_upside_down: Some(0.0),
        landscape_right: Some(0.0),
        landscape_left: Some(0.0),
    };
    let unsaid = Autorotate {
        portrait: None,
        portrait_upside_down: None,
        landscape_right: None,
        landscape_left: None,
    };
    let value = |code, autorotate| screen_orientation_of(Some(code), autorotate).value;
    assert_eq!(value(0.0, unsaid), Some("portrait"));
    assert_eq!(value(3.0, unsaid), Some("landscape"));
    assert_eq!(value(4.0, none), Some("none"));
    assert_eq!(value(4.0, unsaid), Some("any"));
    let missing = screen_orientation_of(None, unsaid);
    assert_eq!(missing.value, None);
    assert_eq!(
        missing.why.as_deref(),
        Some("defaultScreenOrientation is not in ProjectSettings.asset")
    );
}

#[test]
fn parses_the_expect_values_and_refuses_anything_else() {
    let parsed = parse_expectations(Some("Landscape"), Some("<=30"), Some("builtin")).unwrap();
    assert_eq!(
        sb_js::json::stringify(&parsed.json()),
        sb_js::json::stringify(
            &parse(
                r#"{"orientation":"landscape","fps":{"comparator":"max","value":30},"pipeline":"built-in"}"#
            )
            .unwrap()
        )
    );
    let bare = parse_expectations(None, Some("48"), None).unwrap();
    assert_eq!(
        bare.fps.map(|t| (t.comparator, t.value)),
        Some(("eq", 48.0))
    );
    let refused = |o, f, p| parse_expectations(o, f, p).unwrap_err().to_string();
    assert!(
        refused(Some("diagonal"), None, None)
            .contains("--expect-orientation must be portrait, landscape or any")
    );
    assert!(refused(None, Some("fast"), None).contains("--expect-fps must be a frame rate"));
    assert!(
        refused(None, None, Some("vulkan"))
            .contains("--expect-pipeline must be urp, hdrp or built-in")
    );
}

#[test]
fn reads_a_windows_path_as_the_same_path() {
    assert_eq!(
        report_path("Modules\\Flight\\Scripts\\GliderFlight.cs"),
        "Modules/Flight/Scripts/GliderFlight.cs"
    );
    assert_eq!(
        report_path("Modules/Flight/Scripts/GliderFlight.cs"),
        "Modules/Flight/Scripts/GliderFlight.cs"
    );
    assert_eq!(report_path("GliderFlight.cs"), "GliderFlight.cs");
}

#[test]
fn classifies_a_vault_path_the_same_way_whichever_separator_it_arrives_with() {
    let windows = "D:\\work\\project\\Packages\\Submodules\\Strada.Core\\Runtime\\Bootstrap\\GameBootstrapper.cs";
    let posix =
        "/work/project/Packages/Submodules/Strada.Core/Runtime/Bootstrap/GameBootstrapper.cs";
    assert_eq!(
        classify_vault_path(windows, None).unwrap(),
        classify_vault_path(posix, None).unwrap()
    );
}

const HOME_DIR: &str = "/invented-user";

/// An environment, the install root and the platform.
type Root<'a> = (Vec<(&'a str, &'a str)>, &'a str, &'a str);

/// A Brain install root: a source checkout when it holds .git.
fn install_root(work: &north1::Folder, name: &str, checkout: bool) -> String {
    let dir = work.0.join(name);
    std::fs::create_dir_all(if checkout {
        dir.join(".git")
    } else {
        dir.clone()
    })
    .unwrap();
    dir.to_str().unwrap().to_owned()
}

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

#[test]
fn finds_the_log_and_the_databases_where_the_runtime_keeps_them_in_a_source_checkout_the_checkout_itself()
 {
    let work = north1::Folder::new();
    let checkout = install_root(&work, "checkout", true);
    let paths = default_paths(&env(&[]), HOME_DIR, &checkout, "darwin");
    assert_eq!(paths.home, checkout);
    assert_eq!(paths.memory_dir, sb_js::path::join(&[&checkout, ".strada-memory"]));
    assert_eq!(paths.log, sb_js::path::join(&[&checkout, "strada-brain.log"]));
    assert!(paths.source_checkout);
}

#[test]
fn agrees_with_resolve_runtime_paths_on_the_config_root() {
    let work = north1::Folder::new();
    let checkout = install_root(&work, "checkout", true);
    let installed = install_root(&work, "installed", false);
    let elsewhere = sb_js::path::join(&[work.path(), "elsewhere"]);
    let appdata = sb_js::path::join(&[work.path(), "appdata"]);
    let cases: [Root; 8] = [
        (vec![], &checkout, "darwin"),
        (vec![("STRADA_HOME", &elsewhere)], &checkout, "linux"),
        (
            vec![
                ("STRADA_SOURCE_CHECKOUT", "false"),
                ("STRADA_HOME", &elsewhere),
            ],
            &checkout,
            "linux",
        ),
        (
            vec![("STRADA_SOURCE_CHECKOUT", "false")],
            &checkout,
            "linux",
        ),
        (vec![], &installed, "linux"),
        (vec![("STRADA_HOME", &elsewhere)], &installed, "darwin"),
        (
            vec![("STRADA_SOURCE_CHECKOUT", "true")],
            &installed,
            "linux",
        ),
        (vec![("LOCALAPPDATA", &appdata)], &installed, "win32"),
    ];
    for (pairs, root, platform) in cases {
        let env = env(&pairs);
        let runtime = resolve_runtime_paths(&RuntimePathOptions {
            env: Some(env.clone()),
            home_dir: Some(HOME_DIR.to_owned()),
            install_root: Some(root.to_owned()),
            platform: Some(if platform == "win32" {
                Platform::Win32
            } else {
                Platform::Posix
            }),
            cwd: Some(work.path().to_owned()),
            ..RuntimePathOptions::default()
        });
        assert_eq!(
            default_paths(&env, HOME_DIR, root, platform).home,
            runtime.config_root,
            "{pairs:?}"
        );
    }
}

#[test]
fn resolves_memory_db_path_and_log_file_against_that_root_as_the_runtime_does_after_it_moves_there()
{
    let work = north1::Folder::new();
    let checkout = install_root(&work, "checkout", true);
    let paths = default_paths(
        &env(&[
            ("MEMORY_DB_PATH", "state/memory"),
            ("LOG_FILE", "logs/brain.log"),
        ]),
        HOME_DIR,
        &checkout,
        "linux",
    );
    assert_eq!(paths.memory_dir, sb_js::path::join(&[&checkout, "state/memory"]));
    assert_eq!(paths.log, sb_js::path::join(&[&checkout, "logs/brain.log"]));
}

#[test]
fn empties_literals_and_drops_comments_without_losing_code_around_them() {
    let src = [
        "var url = \"http://x/{\"; var c = '{'; Call(); // trailing { comment",
        "var v = @\"line \"\"quoted\"\" }\"; /* block { */ Next();",
        "var i = $\"{name} }\"; Last();",
    ]
    .join("\n");
    let want = [
        "var url = \"\"; var c = ''; Call(); ",
        "var v = \"\";  Next();",
        "var i = \"\"; Last();",
    ]
    .join("\n");
    assert_eq!(
        strip_csharp(&JsString::from(src.as_str())).to_string_lossy(),
        want
    );
}

fn option(args: &Value, key: &str) -> Option<String> {
    args.get(key).map(|_| north1::text(args, key))
}

fn autorotate(given: Option<&Value>) -> Autorotate {
    let field = |key| given.and_then(|g| g.get(key)).map(sb_replay::to_number);
    Autorotate {
        portrait: field("portrait"),
        portrait_upside_down: field("portraitUpsideDown"),
        landscape_right: field("landscapeRight"),
        landscape_left: field("landscapeLeft"),
    }
}

#[test]
fn odd_single_functions_answer_as_recorded() {
    let recorded = north1::recorded();
    let calls = north1::list(&recorded, "calls");
    assert!(calls.len() > 40);
    let mut failures = Vec::new();
    for call in calls {
        let args = north1::list(call, "args");
        let first = args.first().unwrap();
        let text = || first.as_str().unwrap();
        let got: Result<Value, String> = match north1::text(call, "fn").as_str() {
            "stripCSharp" => Ok(Value::String(strip_csharp(text()))),
            "readSpecPlatform" => read_spec_platform(text())
                .map(|s| s.json())
                .map_err(|e| e.to_string()),
            "parseExpectations" => parse_expectations(
                option(first, "expectOrientation").as_deref(),
                option(first, "expectFps").as_deref(),
                option(first, "expectPipeline").as_deref(),
            )
            .map(|e| e.json())
            .map_err(|e| e.to_string()),
            "screenOrientationOf" => {
                let code = (*first != Value::Null).then(|| sb_replay::to_number(first));
                Ok(screen_orientation_of(code, autorotate(args.get(1))).json())
            }
            "classifyVaultPath" => classify_vault_path(&text().to_string_lossy(), None)
                .map(|kind| Value::String(JsString::from(kind.as_str())))
                .map_err(|e| e.to_string()),
            other => panic!("no such function: {other}"),
        };
        let shown = |r: &Result<Value, String>| match r {
            Ok(value) => format!("{:?}", sb_js::json::stringify(value)),
            Err(message) => format!("threw {message}"),
        };
        let want = match call.get("error") {
            Some(_) => Err(north1::text(call, "error")),
            None => Ok(call.get("value").cloned().unwrap_or_default()),
        };
        if shown(&got) != shown(&want) {
            failures.push(format!(
                "{} {:?}\n got {}\nwant {}",
                north1::text(call, "fn"),
                sb_js::json::stringify(first),
                shown(&got),
                shown(&want)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
