//! `strada-dev`: the release tooling. Each command is the script of that name.

use std::process::ExitCode;
use std::rc::Rc;

use sb_devtools::scripts::bench::{make_corpus, retrieval_quality};
use sb_devtools::scripts::ci::{
    boot_smoke, first_run_rehearsal, live_verify_providers, live_verify_weights, release_acceptance,
};
use sb_devtools::scripts::eval::{cache_hit_report, north_star_scorecard};
use sb_devtools::scripts::release::cli_release_smoke;
use sb_devtools::scripts::{audit_env_coverage, memory_index, provider_smoke};
use sb_log::runtime_paths::{self, Env};

const USAGE: &str = "usage: strada-dev <release-acceptance|cli-release-smoke|boot-smoke|audit-env|make-corpus|retrieval-quality|memory-index|live-verify-providers|live-verify-weights|north-star|cache-hit-report|first-run-rehearsal|provider-smoke> [args]";

/// The checkout the tool belongs to: the one `STRADA_DEV_REPO_ROOT` names, or else the
/// nearest folder above the program whose `package.json` names this package.
fn repo_root(env: &Env, program: &str) -> String {
    match env.get("STRADA_DEV_REPO_ROOT").filter(|r| !r.is_empty()) {
        Some(root) => root.clone(),
        None => runtime_paths::resolve_install_root(&sb_js::path::dirname(program)),
    }
}

struct Terminal;

impl provider_smoke::Console for Terminal {
    fn log(&self, text: &str) {
        println!("{text}");
    }

    fn error(&self, text: &str) {
        eprintln!("{text}");
    }

    fn write(&self, text: &str) {
        print!("{text}");
        // A closed stdout loses the text, as it does in Node.
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
}

impl boot_smoke::Console for Terminal {
    fn log(&self, text: &str) {
        println!("{text}");
    }

    fn error(&self, text: &str) {
        eprintln!("{text}");
    }
}

fn main() -> ExitCode {
    let env = runtime_paths::process_env();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let program = std::env::current_exe()
        .and_then(sb_log::node_fs::canonicalize)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_owned());
    let root = repo_root(&env, &program);
    // The `strada` built beside this program is the one under test.
    let binary = env
        .get("STRADA_DEV_BINARY")
        .filter(|b| !b.is_empty())
        .cloned()
        .unwrap_or_else(|| sb_js::path::join(&[&sb_js::path::dirname(&program), "strada"]));
    let mut out = |line: &str| println!("{line}");
    let mut err = |line: &str| eprintln!("{line}");

    let Some((command, rest)) = args.split_first() else {
        err(USAGE);
        return ExitCode::from(2);
    };
    let code = match command.as_str() {
        "audit-env" => audit_env_coverage::main(rest, &root, &cwd, &mut out, &mut err),
        "boot-smoke" => {
            let checkout = boot_smoke::Checkout {
                repo_root: root,
                binary,
            };
            boot_smoke::main(env, checkout, Rc::new(Terminal))
        }
        "release-acceptance" => {
            let tools = release_acceptance::Tools {
                env,
                repo_root: root,
                cwd,
                boot_smoke: vec![program, "boot-smoke".to_owned()],
            };
            release_acceptance::main(rest, &tools, &mut out, &mut err)
        }
        "cli-release-smoke" => cli_release_smoke::main(&env, &root, &binary, &mut out, &mut err),
        "north-star" => north_star_scorecard::cli::main(rest, &env, &root, &mut out, &mut err),
        "cache-hit-report" => cache_hit_report::main(rest, &env, &root, &mut out, &mut err),
        "make-corpus" => make_corpus::main(rest, &env, &root, &cwd, &mut out, &mut err),
        "retrieval-quality" => retrieval_quality::main(rest, &env, &root, &cwd, &mut out, &mut err),
        "memory-index" => memory_index::main(rest, &root, &mut out, &mut err),
        "first-run-rehearsal" => {
            let tools = first_run_rehearsal::Tools {
                env,
                repo_root: root,
                cwd,
                doctor: vec![binary, "doctor".to_owned()],
                persist: first_run_rehearsal::production_persist(),
            };
            first_run_rehearsal::main(rest, tools, &mut out, &mut err)
        }
        "provider-smoke" => {
            let world = provider_smoke::World {
                env,
                root,
                http: sb_providers::agents::providers::http::default_http(),
                console: Rc::new(Terminal),
            };
            provider_smoke::main(rest, world)
        }
        "live-verify-providers" => {
            live_verify_providers::main(rest, &env, &root, &mut out, &mut err)
        }
        "live-verify-weights" => {
            let adopt = [program, "live-verify-weights".to_owned()];
            let world = live_verify_weights::World {
                env: &env,
                root: &root,
                cwd: &cwd,
                adopt_command: &adopt,
            };
            live_verify_weights::main(rest, &world, &mut out, &mut err)
        }
        _ => {
            err(USAGE);
            2
        }
    };
    ExitCode::from(code)
}
