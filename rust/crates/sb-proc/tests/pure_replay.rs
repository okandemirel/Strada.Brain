//! The functions that touch nothing, against the original's recorded answers.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use common::{list, strings, text};
use sb_js::json::Value;
use sb_proc::agents::tools::shell_env_policy::{
    GIT_ENV_NAMES, PASSTHROUGH_VAR, PROXY_NAMES, SHELL_ENV_ALLOWED_PREFIXES, SHELL_ENV_ALLOWLIST,
    build_shell_env, parse_passthrough_names,
};
use sb_proc::daemon::deployment::bounded_process::{
    EXIT_DRAIN_GRACE_MS, KILL_GRACE_MS, resolve_node_cli_command,
};
use sb_proc::utils::process_runner::{TreeKillPlan, plan_tree_kill};
use sb_replay::{Case, Outcome, load, number, object, replay, to_number};

fn names(list: &[&str]) -> Value {
    Value::from(list.iter().map(|s| Value::from(*s)).collect::<Vec<_>>())
}

fn pair(key: String, value: String) -> Value {
    Value::from(vec![Value::from(key), Value::from(value)])
}

fn run(case: &Case) -> Outcome {
    let input = list(&case.input);
    Outcome::Ok(match case.op.as_str() {
        "constants" => object([
            ("allow", names(SHELL_ENV_ALLOWLIST)),
            ("prefixes", names(SHELL_ENV_ALLOWED_PREFIXES)),
            ("proxy", names(PROXY_NAMES)),
            ("git", names(GIT_ENV_NAMES)),
            ("passthrough", PASSTHROUGH_VAR.into()),
            (
                "grace",
                Value::from(vec![number(EXIT_DRAIN_GRACE_MS), number(KILL_GRACE_MS)]),
            ),
        ]),
        "parse" => parse_passthrough_names(input.first().map(text).as_deref()).into(),
        "env" => {
            let source: Vec<(String, Option<String>)> = list(&input[0])
                .iter()
                .map(|entry| {
                    let entry = list(entry);
                    (
                        text(&entry[0]),
                        (entry[1] != Value::Null).then(|| text(&entry[1])),
                    )
                })
                .collect();
            let also = strings(&input[1]);
            let also: Vec<&str> = also.iter().map(String::as_str).collect();
            let out = build_shell_env(&source, &also);
            object([
                (
                    "env",
                    Value::from(
                        out.env
                            .into_iter()
                            .map(|(k, v)| pair(k, v))
                            .collect::<Vec<_>>(),
                    ),
                ),
                ("withheld", out.withheld.into()),
                ("viaPassthrough", out.via_passthrough.into()),
            ])
        }
        "plan" => {
            let env: Vec<(String, String)> = list(&input[3])
                .iter()
                .map(|entry| (text(&list(entry)[0]), text(&list(entry)[1])))
                .collect();
            let plan = plan_tree_kill(
                &text(&input[0]),
                to_number(&input[1]),
                &text(&input[2]),
                &env,
            );
            match plan {
                TreeKillPlan::Group { pid, signal } => object([
                    ("kind", "group".into()),
                    ("pid", number(pid)),
                    ("signal", signal.into()),
                ]),
                TreeKillPlan::Taskkill { command, args } => object([
                    ("kind", "taskkill".into()),
                    ("command", command.into()),
                    ("args", args.into()),
                ]),
            }
        }
        "cli" => {
            let asked = RefCell::new(Vec::<String>::new());
            let found = input[4].as_bool().unwrap();
            let (command, args) = resolve_node_cli_command(
                &text(&input[0]),
                &strings(&input[1]),
                &text(&input[2]),
                &text(&input[3]),
                |file| {
                    asked.borrow_mut().push(file.to_owned());
                    found
                },
            );
            object([
                ("command", command.into()),
                ("args", args.into()),
                ("asked", asked.into_inner().into()),
            ])
        }
        other => panic!("unknown op {other}"),
    })
}

#[test]
fn every_recorded_call_answers_the_same() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-proc");
    let mut paths = vec![
        fixtures.join("pure.json"),
        fixtures.join("heldout-pure.json"),
    ];
    if let Some(other) = std::env::var_os("SB_PROC_PURE") {
        paths = vec![PathBuf::from(other)];
    }
    for path in paths {
        let cases = load(&path).unwrap();
        assert!(!cases.is_empty());
        let report = replay(&cases, run);
        assert!(report.failed == 0, "{}: {report}", path.display());
    }
}
