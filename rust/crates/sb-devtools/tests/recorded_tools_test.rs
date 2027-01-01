//! Each command of `strada-dev` against what the original script did in the same world.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::{Read, Write};

use common::{World, cases, each, pairs, recorded, same, strings, text, with_own_tar};
use sb_js::json::{Object, Value, parse, stringify_pretty};

fn code(case: &Value) -> Option<f64> {
    case.get("code").and_then(Value::as_number)
}

fn command(name: &str, args: Vec<String>) -> Vec<String> {
    std::iter::once(name.to_owned()).chain(args).collect()
}

/// The message of the error that ended a run, as `errorLine` of `record.ts` takes it.
fn error_line(stderr: &str) -> String {
    let line = stderr.lines().find(|l| l.contains("Error")).unwrap_or("");
    line.split_once(": ")
        .map_or("", |(_, rest)| rest)
        .to_owned()
}

#[test]
fn the_env_audit_gives_the_original_verdicts() {
    let recorded = recorded();
    each(&cases(&recorded, "audit"), |case| {
        let world = World::new(&recorded, case.get("world"));
        let ran = world.tool(
            &command("audit-env", strings(case.get("args").unwrap())),
            &[],
        );
        let mut out = Vec::new();
        same(&mut out, "code", ran.code, code(case));
        match case.get("error").and_then(Value::as_str) {
            Some(error) => same(
                &mut out,
                "error",
                error_line(&ran.err),
                error.to_string_lossy(),
            ),
            None => {
                same(&mut out, "stdout", ran.out, text(case, "out"));
                same(&mut out, "stderr", ran.err, String::new());
            }
        }
        out
    });
}

/// Answers 418 to whoever asks on `port`, until the test program ends.
fn hold_port(port: u16) {
    let server = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(
                b"HTTP/1.1 418 I'm a teapot\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            );
        }
    });
}

#[test]
fn the_boot_smoke_gives_the_original_verdicts() {
    let recorded = recorded();
    #[cfg_attr(unix, allow(unused_mut))]
    let mut list = cases(&recorded, "boot");
    // These end a daemon by a Unix signal, or start a `/bin/sh` script or another file that
    // only a mode bit makes a program, or print mode bits: left out of the Windows list.
    #[cfg(windows)]
    list.retain(|case| {
        ![
            "healthy",
            "default-entry",
            "bare-health",
            "odd-health",
            "home-kept",
            "entry-is-a-directory",
            "entry-without-extension",
            "kill-early",
            "cpu-limit-signal",
            "dies-of-signal",
            "bad-exit",
            "ignores-sigterm",
            "what-the-child-is-given",
        ]
        .contains(&text(case, "name").as_str())
    });
    each(&list, |case| {
        let world = World::new(&recorded, case.get("world"));
        let port = case.get("port").and_then(Value::as_number).unwrap();
        // Somebody else on the port, as the recording had it.
        if case.get("busy").and_then(Value::as_bool).unwrap() {
            hold_port(u16::try_from(port as i64).unwrap());
        }
        let ran = world.tool(&["boot-smoke".to_owned()], &pairs(case.get("env")));
        let mut out = Vec::new();
        same(&mut out, "code", ran.code, code(case));
        same(&mut out, "stdout", ran.out.clone(), text(case, "out"));
        same(&mut out, "stderr", ran.err.clone(), text(case, "err"));
        // The daemon is killed and the folder removed at once, as the original does: Windows
        // holds a killed process's files until it is gone, so whether anything is left is a race.
        if !(cfg!(windows) && text(case, "name") == "health-500") {
            same(
                &mut out,
                "left",
                world.left(),
                strings(case.get("left").unwrap()),
            );
        }
        let kept: Vec<String> = ["kept-home", "kept-install"]
            .into_iter()
            .filter(|d| world.root.join(d).exists())
            .map(str::to_owned)
            .collect();
        same(&mut out, "kept", kept, strings(case.get("kept").unwrap()));
        out
    });
}

/// The `report` of `record.ts`.
fn report(world: &World) -> Option<String> {
    let body = std::fs::read_to_string(world.root.join("tmp/out/report.json")).ok()?;
    let value = parse(&body).unwrap();
    let mut top = Object::default();
    for (key, entry) in value.as_object().unwrap().iter() {
        let key = key.to_string_lossy();
        let entry = match key.as_str() {
            "generatedAtIso" => Value::from("<ISO>"),
            "host" => Value::from("<HOST>"),
            "scenarios" => Value::Array(
                entry
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|scenario| {
                        let mut kept = Object::default();
                        for (k, v) in scenario.as_object().unwrap().iter() {
                            if k.to_string_lossy() == "durationMs" {
                                kept.insert(k.clone(), 0.0);
                            } else {
                                kept.insert(k.clone(), v.clone());
                            }
                        }
                        Value::Object(kept)
                    })
                    .collect(),
            ),
            _ => entry.clone(),
        };
        top.insert(key.as_str(), entry);
    }
    Some(world.mask(&stringify_pretty(&Value::Object(top), "  ").unwrap()))
}

#[test]
fn the_acceptance_matrix_gives_the_original_verdicts() {
    let recorded = recorded();
    #[cfg_attr(unix, allow(unused_mut))]
    let mut list = cases(&recorded, "acceptance");
    // Every other case runs the world's `npm` or `scripts/backup.sh`, both `/bin/sh` scripts:
    // Windows keeps the cases that end before either.
    #[cfg(windows)]
    list.retain(|case| {
        [
            "bad-flag",
            "no-dist",
            "nothing-selected",
            "temporary-folder-by-TMP",
            "no-temporary-folder",
        ]
        .contains(&text(case, "name").as_str())
    });
    each(&list, |case| {
        let world = World::new(&recorded, case.get("world"));
        let ran = world.tool(
            &command("release-acceptance", strings(case.get("args").unwrap())),
            &pairs(case.get("env")),
        );
        let mut out = Vec::new();
        same(&mut out, "code", ran.code, code(case));
        same(
            &mut out,
            "stdout",
            ran.out,
            with_own_tar(&text(case, "out")),
        );
        same(&mut out, "stderr", ran.err, text(case, "err"));
        same(
            &mut out,
            "report",
            report(&world),
            case.get("report")
                .and_then(Value::as_str)
                .map(|s| with_own_tar(&s.to_string_lossy())),
        );
        same(
            &mut out,
            "left",
            world.left(),
            strings(case.get("left").unwrap()),
        );
        out
    });
}

// every case drives the world's `strada`, a `/bin/sh` script.
#[cfg(unix)]
#[test]
fn the_release_smoke_gives_the_original_verdicts() {
    let recorded = recorded();
    each(&cases(&recorded, "smoke"), |case| {
        let world = World::new(&recorded, case.get("world"));
        let ran = world.tool(&["cli-release-smoke".to_owned()], &pairs(case.get("env")));
        let mut out = Vec::new();
        same(&mut out, "code", ran.code, code(case));
        same(&mut out, "stdout", ran.out, text(case, "out"));
        match case.get("error").and_then(Value::as_str) {
            Some(error) => same(
                &mut out,
                "error",
                error_line(&ran.err),
                error.to_string_lossy(),
            ),
            None => same(&mut out, "stderr", ran.err, String::new()),
        }
        same(
            &mut out,
            "left",
            world.left(),
            strings(case.get("left").unwrap()),
        );
        out
    });
}
