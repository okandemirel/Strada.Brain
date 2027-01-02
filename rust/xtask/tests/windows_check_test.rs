//! The check of the Windows port: the recorded runs of fixtures/xtask/W10-WIN2 (what only Windows
//! does to the commands), against the port, and the exit code of the built program.
//!
//! Many answers turn on the letter case of names and on links above the temporary folder, as Linux
//! and Windows each have them; macOS has no recording.
#![cfg(not(target_os = "macos"))]
#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use common::{Said, World};
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, load_here, replay};
use xtask::ratchets::repo_map::{self, Layout, Scan};
use xtask::support::{Ctx, Env};

fn text(v: &Value) -> String {
    v.as_str()
        .map_or_else(String::new, sb_js::JsString::to_string_lossy)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or_default()
}

fn string(s: &str) -> Value {
    Value::String(s.into())
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    let mut o = Object::new();
    for (k, v) in fields {
        o.insert(k, v);
    }
    Value::Object(o)
}

/// A recorded world: the folder's own spellings and the tokens the recorder wrote for them.
struct Played {
    world: World,
    base: String,
    slashed: String,
    drive: String,
    rooted: String,
    system: String,
}

impl Played {
    fn new() -> Played {
        let world = World::new();
        for hook in ["pre-commit", "pre-push"] {
            let rel = format!("rust/xtask/git-hooks/{hook}");
            let content = std::fs::read_to_string(common::repository().join(&rel)).unwrap();
            world.executable(&rel, &content);
        }
        let base = world.base.to_string_lossy().into_owned();
        let (drive, rooted) = match base.split_once(':') {
            Some((letter, rest)) if cfg!(windows) => (format!("{letter}:"), rest.to_owned()),
            _ => (String::new(), base.clone()),
        };
        let system = if cfg!(windows) {
            format!("{}\\System32", std::env::var("SystemRoot").unwrap())
        } else {
            "<system>".to_owned()
        };
        Played {
            slashed: base.replace('\\', "/"),
            world,
            base,
            drive,
            rooted,
            system,
        }
    }

    fn fill(&self, s: &str) -> String {
        let path = self
            .world
            .env
            .get(std::ffi::OsStr::new("PATH"))
            .unwrap()
            .to_string_lossy();
        s.replace("<PATH>", &path)
            .replace("</base>", &self.slashed)
            .replace("<rooted>", &self.rooted.replace('\\', "/"))
            .replace("<base>", &self.base)
            .replace("<drive>", &self.drive)
            .replace("<system>", &self.system)
            .replace("<sub>", if cfg!(windows) { "SUB" } else { "sub" })
    }

    fn mask(&self, said: &str) -> String {
        // The world's own mask hides the name of every temporary folder; the recorder left in the
        // `XXXXXX` Node shows on Windows of one it could not make.
        let kept = "strada-vitest-batches-XXXXXX";
        let mut said = if cfg!(windows) {
            self.world
                .mask(&said.replace(kept, "<not made>"))
                .replace("<not made>", kept)
        } else {
            self.world.mask(said)
        };
        if cfg!(windows) {
            said = said
                .replace(&self.slashed, "</base>")
                .replace(&self.rooted, "<rooted>")
                .replace(&self.rooted.replace('\\', "/"), "</rooted>")
                .replace(&format!("{}pkg", self.drive), "<drive>pkg")
                .replace(&self.system, "<system>");
        }
        let fresh = if cfg!(windows) {
            r"(fix-guarded-)(?!XXXXXX\b)\w+"
        } else {
            r"(fix-guarded-)\w+"
        };
        let said = sb_js::jsre::replace(
            &xtask::support::units(&said),
            &mut xtask::support::re(fresh, "g"),
            &xtask::support::units("$1<fresh>"),
        );
        xtask::support::text(&said)
    }

    fn at(&self, rel: &str) -> PathBuf {
        if let Some(rest) = rel.strip_prefix("base/") {
            self.world.base.join(rest)
        } else if let Some(hook) = rel.strip_prefix("HOOKS/") {
            self.world.root.join("rust/xtask/git-hooks").join(hook)
        } else {
            self.world.path(rel)
        }
    }

    fn env(&self, extra: &Value) -> Env {
        let mut env = self.world.env.clone();
        for (name, value) in extra.as_object().into_iter().flat_map(Object::iter) {
            let name = name.to_string_lossy();
            env.retain(|held, _| {
                let held = held.to_string_lossy();
                !(held == name || cfg!(windows) && held.eq_ignore_ascii_case(&name))
            });
            if let Some(value) = value.as_str() {
                env.insert(name.into(), self.fill(&value.to_string_lossy()).into());
            }
        }
        env
    }

    /// Node in a folder of its own, found first on PATH by the runs that follow.
    fn node_in(&mut self, folder: &std::path::Path) {
        let name = if cfg!(windows) { "node.exe" } else { "node" };
        let path = self.world.env[std::ffi::OsStr::new("PATH")].clone();
        let node = std::env::split_paths(&path)
            .map(|held| held.join(name))
            .find(|file| file.is_file())
            .unwrap();
        std::fs::create_dir_all(folder).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(node, folder.join(name)).unwrap();
        #[cfg(windows)]
        std::fs::copy(node, folder.join(name)).unwrap();
        let folders = std::iter::once(folder.to_path_buf()).chain(std::env::split_paths(&path));
        let path = std::env::join_paths(folders).unwrap();
        self.world.env.insert("PATH".into(), path);
    }

    fn run(&self, args: &[String], extra: &Value, dir: &str) -> Said {
        let env = self.env(extra);
        let cwd = if dir.is_empty() {
            self.world.root.clone()
        } else {
            self.world.root.join(self.fill(dir))
        };
        let args: Vec<String> = args.iter().map(|a| self.fill(a)).collect();
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        // These read nothing but the folder they stand in, so the built program runs them.
        if matches!(
            words[0],
            "gates" | "test-integrity" | "verify-installed-shrinkwrap"
        ) {
            return common::binary(&cwd, &env, &words);
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut ctx = Ctx {
            root: self.world.root.clone(),
            cwd,
            env,
            out: &mut out,
            err: &mut err,
        };
        let status = if words[0] == "repo-map" {
            let scan = |_: &std::path::Path| {
                Ok(Scan {
                    modules: vec!["a".to_owned()],
                    edges: std::iter::once(("a".to_owned(), Vec::new())).collect(),
                })
            };
            repo_map::main(&mut ctx, &args[1..], &Layout::typescript(), &scan).unwrap()
        } else {
            xtask::support::dispatch(&mut ctx, &args)
        };
        Said {
            status,
            stdout: String::from_utf8(out).unwrap(),
            stderr: String::from_utf8(err).unwrap(),
        }
    }
}

fn link_dir(target: &std::path::Path, link: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    // A junction, as the recorder's `symlinkSync(…, "junction")`.
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .args([link, target].map(|p| p.to_string_lossy().replace('/', "\\")))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

fn look(file: &std::path::Path) -> Value {
    let Ok(found) = std::fs::metadata(file) else {
        return string("nothing");
    };
    if found.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(file)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        return Value::Array(names.iter().map(|n| string(n)).collect());
    }
    let writable = sb_log::node_fs::mode_of(&found) & 0o200 != 0;
    string(if writable { "file" } else { "read-only file" })
}

fn status_of(status: i32) -> Value {
    // Windows' exit codes have no sign.
    Value::Number(if cfg!(windows) {
        f64::from(status.cast_unsigned())
    } else {
        f64::from(status & 0xff)
    })
}

fn play(steps: &Value, expected: &[Value]) -> Value {
    let mut played = Played::new();
    let mut tracked: Vec<String> = Vec::new();
    let mut seen = Vec::new();
    for step in list(steps) {
        let parts = list(step);
        let part = |i: usize| parts.get(i).map(text).unwrap_or_default();
        let file = played.at(&part(1));
        if part(0) == "node-in" {
            played.node_in(&file);
            continue;
        }
        let world = &played.world;
        match part(0).as_str() {
            kind @ ("file" | "exec" | "cmd") => {
                if kind == "exec" && part(1).starts_with("bin/") {
                    world.executable(&part(1), &part(2));
                } else {
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(&file, part(2)).unwrap();
                }
                if kind == "file" {
                    tracked.push(part(1));
                }
            }
            "dir" => std::fs::create_dir_all(file).unwrap(),
            "link-dir" => link_dir(&played.at(&part(2)), &file),
            "read-only" => {
                if cfg!(windows) || parts.len() == 2 {
                    sb_log::node_fs::set_mode(&file, 0o444).unwrap();
                }
            }
            "mtime" => world.touch(&part(1), parts[2].as_number().unwrap() as u64),
            "git" => {
                let args: Vec<String> = parts[1..].iter().map(|a| played.fill(&text(a))).collect();
                world.git(&args.iter().map(String::as_str).collect::<Vec<_>>());
            }
            "link-modules" => {}
            "commit" => {
                world.init();
                for file in tracked.drain(..) {
                    world.git(&["add", "-A", "--", &file]);
                }
                world.git(&["commit", "-q", "--allow-empty", "-m", &part(1)]);
            }
            "look" => seen.push(look(&file)),
            _ => {
                let args: Vec<String> = list(&parts[1]).iter().map(text).collect();
                let said = played.run(&args, parts.get(2).unwrap_or(&Value::Null), &part(3));
                let stderr = played.mask(&said.stderr);
                let threw = expected
                    .get(seen.len())
                    .and_then(|e| e.get("stderr"))
                    .is_some_and(|e| matches!(e, Value::Object(_)));
                let stderr = match stderr.strip_suffix('\n') {
                    // What the original threw, whose trace is not kept.
                    Some(one) if threw => {
                        object(vec![("threw", string(&one.replace("Error: ", "")))])
                    }
                    _ => string(&stderr),
                };
                seen.push(object(vec![
                    ("status", status_of(said.status)),
                    ("stdout", string(&played.mask(&said.stdout))),
                    ("stderr", stderr),
                    ("calls", string(&played.mask(&world.calls()))),
                ]));
            }
        }
    }
    Value::Array(seen)
}

fn run(case: &Case) -> Outcome {
    let expected = match &case.expect {
        Outcome::Ok(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    Outcome::Ok(play(&case.input, &expected))
}

#[test]
fn the_port_does_on_this_system_what_the_original_did() {
    let fixture = common::repository().join("rust/fixtures/xtask/W10-WIN2/cases.json");
    let cases = load_here(&fixture).unwrap();
    assert!(cases.len() > 40, "{}", cases.len());
    // Every case that differs, so that one run of a system not at hand shows them all.
    let failed: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let report = replay(std::slice::from_ref(case), run);
            (report.failed != 0).then(|| report.to_string())
        })
        .collect();
    assert!(
        failed.is_empty(),
        "{} of {}:\n{}",
        failed.len(),
        cases.len(),
        failed.join("\n")
    );
}

/// A program's exit code goes out of the built program as Node's `process.exit(code)` gives it.
#[test]
fn an_exit_code_over_a_byte_is_the_systems_to_cut() {
    let world = World::new();
    for (code, unix) in [(300_i32, 44), (-5, 251), (0, 0)] {
        let script = format!("process.exit({code})");
        let said = world.binary(&["clean-checkout", "--", "node", "-e", &script]);
        let expected = if cfg!(windows) { code } else { unix };
        assert_eq!(said.status, expected, "{}", said.stderr);
    }
}
