//! `scripts/native-binary.mjs`: installing the native program from a server on the loopback
//! address that serves invented releases, and handing a run to it.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");

/// What the server answers for a path.
#[derive(Clone)]
enum Served {
    Body(Vec<u8>),
    /// Announces more than it sends, then closes.
    CutOff(Vec<u8>),
}

struct Server {
    url: String,
    files: Arc<Mutex<HashMap<String, Served>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let files: Arc<Mutex<HashMap<String, Served>>> = Arc::default();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let (served, log) = (files.clone(), asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().and_then(Result::ok).unwrap_or_default();
                for line in lines.by_ref() {
                    if line.unwrap_or_default().is_empty() {
                        break;
                    }
                }
                let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                log.lock().unwrap().push(path.clone());
                let found = served.lock().unwrap().get(&path).cloned();
                let (status, length, body) = match found {
                    Some(Served::Body(body)) => ("200 OK", body.len(), body),
                    Some(Served::CutOff(body)) => ("200 OK", body.len() + 1000, body),
                    None => ("404 Not Found", 0, Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        Self { url, files, asked }
    }

    fn put(&self, name: &str, served: Served) {
        self.files
            .lock()
            .unwrap()
            .insert(format!("/{name}"), served);
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

fn platform() -> String {
    let os = if std::env::consts::OS == "macos" {
        "darwin"
    } else {
        "linux"
    };
    let arch = if std::env::consts::ARCH == "aarch64" {
        "arm64"
    } else {
        "x64"
    };
    format!("{os}-{arch}")
}

/// A fake program of `version`: it says its version, or how it was run.
fn program(version: &str) -> String {
    format!(
        "#!/bin/sh\n\
         if [ \"$1\" = --strada-native-version ]; then echo {version}; exit 0; fi\n\
         echo \"native {version} args=$* entry=${{STRADA_NATIVE_ENTRY-unset}} launcher=${{STRADA_LAUNCHER_PATH-unset}}\"\n\
         if [ \"$1\" = die ]; then kill -TERM $$; sleep 5; fi\n\
         if [ \"$1\" = wait ]; then trap 'echo got TERM; exit 7' TERM; echo ready; while :; do sleep 0.1; done; fi\n\
         if [ \"$1\" = fail ]; then exit 3; fi\n"
    )
}

/// An install: `package.json` at a version, the scripts of this repository, a `dist` that says it
/// ran.
struct Install {
    folder: tempfile::TempDir,
}

impl Install {
    fn new(version: &str) -> Self {
        let install = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        for file in [
            "scripts/native-binary.mjs",
            "scripts/source-launcher.mjs",
            "rust/ci/package-native.mjs",
            "bin/dist/index.js",
        ] {
            let to = install.at(file);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(Path::new(REPOSITORY).join(file), to).unwrap();
        }
        fs::create_dir_all(install.at("dist")).unwrap();
        fs::write(
            install.at("dist/index.js"),
            "console.log(`node app args=${process.argv.slice(2).join(\" \")}`);\n",
        )
        .unwrap();
        install.set_version(version);
        install
    }

    fn at(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    fn set_version(&self, version: &str) {
        fs::write(
            self.at("package.json"),
            format!("{{\"name\":\"strada-brain\",\"type\":\"module\",\"version\":\"{version}\"}}"),
        )
        .unwrap();
    }

    fn stored(&self, version: &str) -> PathBuf {
        self.at(&format!("node_modules/.strada-native/{version}/strada"))
    }

    /// The names of the version folders and of what an install left behind.
    fn store(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.at("node_modules/.strada-native"))
            .map(|entries| {
                entries
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .filter(|n| !n.starts_with(".unavailable-") && !n.starts_with(".said-"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn node(&self) -> Command {
        let mut command = Command::new("node");
        command
            .current_dir(self.folder.path())
            .env_remove("STRADA_ENGINE")
            .env_remove("STRADA_NATIVE_ENTRY")
            .env_remove("STRADA_LAUNCHER_PATH");
        command
    }

    /// Writes the release files of this install's version with the repository's own pack script,
    /// from a program that says `says`, and serves them.
    fn publish(&self, server: &Server, version: &str, says: &str) -> (String, String) {
        let source = self.at("built");
        fs::write(&source, program(says)).unwrap();
        let out = self.at(&format!("release-{version}"));
        for args in [
            vec![
                "archive",
                source.to_str().unwrap(),
                &platform(),
                out.to_str().unwrap(),
            ],
            vec!["sums", out.to_str().unwrap()],
        ] {
            let done = self
                .node()
                .arg("rust/ci/package-native.mjs")
                .args(args)
                .output()
                .unwrap();
            assert!(done.status.success(), "{done:?}");
        }
        let archive = format!("strada-{version}-{}.gz", platform());
        let sums = format!("strada-{version}-SHA256SUMS");
        for name in [&archive, &sums] {
            server.put(name, Served::Body(fs::read(out.join(name)).unwrap()));
        }
        (archive, sums)
    }

    /// `installNativeBinary`; `kill_at` ends the process before that step. Answers the state and
    /// what was printed.
    fn install(&self, url: &str, extra: &str, kill_at: Option<&str>) -> (String, String) {
        let script = format!(
            "const {{ installNativeBinary }} = await import(process.argv[2]);\n\
             const result = await installNativeBinary({{ baseUrl: process.argv[3], {extra}\n\
               onStep: (step) => {{ if (step === process.argv[4]) process.kill(process.pid, 'SIGKILL'); }} }});\n\
             console.error(result.state);"
        );
        let done = self
            .node()
            // The first argument is no file, so that the module does not take itself for the
            // program that was run.
            .args(["--input-type=module", "-e", &script, "drive"])
            .arg(self.at("scripts/native-binary.mjs"))
            .arg(url)
            .arg(kill_at.unwrap_or("none"))
            .output()
            .unwrap();
        let state = text(&done.stderr).trim().to_owned();
        if kill_at.is_some() {
            assert_eq!(done.status.signal(), Some(libc::SIGKILL), "{done:?}");
        } else {
            assert!(done.status.success(), "{done:?}");
        }
        (state, text(&done.stdout))
    }

    /// The npm package's `strada`.
    fn strada(&self, engine: Option<&str>, args: &[&str]) -> Output {
        let mut command = self.node();
        if let Some(engine) = engine {
            command.env("STRADA_ENGINE", engine);
        }
        command
            .arg(self.at("bin/dist/index.js"))
            .args(args)
            .output()
            .unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn a_right_release_is_installed_once() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    install.publish(&server, "9.8.7", "9.8.7");

    let (state, printed) = install.install(&server.url, "", None);
    assert_eq!(state, "installed");
    assert_eq!(
        printed,
        format!(
            "Strada: installed the native binary 9.8.7 ({}).\n",
            platform()
        )
    );
    assert_eq!(install.store(), ["9.8.7"]);
    let mode = fs::metadata(install.stored("9.8.7"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);

    let asked = server.asked();
    let (state, printed) = install.install(&server.url, "", None);
    assert_eq!((state.as_str(), printed.as_str()), ("present", ""));
    assert_eq!(server.asked(), asked, "a present program needs no network");
}

/// What a failed install leaves: Node, one message for the version however often it is tried.
fn refused(install: &Install, url: &str, reason: &str) {
    let (state, printed) = install.install(url, "", None);
    assert_eq!(state, "failed", "{printed}");
    assert!(
        printed.starts_with("Strada: the native binary 9.8.7 was not installed (")
            && printed.contains(reason)
            && printed.ends_with("). Strada keeps running on Node.\n"),
        "{printed}"
    );
    assert_eq!(install.store(), [""; 0], "{printed}");
    let (state, printed) = install.install(url, "", None);
    assert_eq!((state.as_str(), printed.as_str()), ("failed", ""));
}

#[test]
fn a_wrong_checksum_installs_nothing() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    let (archive, sums) = install.publish(&server, "9.8.7", "9.8.7");
    let wrong = format!("{}  {archive}\n", "0".repeat(64));
    server.put(&sums, Served::Body(wrong.into_bytes()));
    refused(&install, &server.url, "checksum mismatch for strada-9.8.7-");
}

#[test]
fn a_wrong_version_is_not_installed() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    install.publish(&server, "9.8.7", "9.8.6");
    refused(
        &install,
        &server.url,
        "the downloaded program says it is version 9.8.6, not 9.8.7",
    );
}

#[test]
fn a_download_that_is_cut_off_installs_nothing() {
    for which in [0, 1] {
        let server = Server::start();
        let install = Install::new("9.8.7");
        let (archive, sums) = install.publish(&server, "9.8.7", "9.8.7");
        let name = if which == 0 { sums } else { archive };
        server.put(&name, Served::CutOff(b"abc".to_vec()));
        refused(&install, &server.url, "could not download ");
    }
}

#[test]
fn a_release_without_this_platform_installs_nothing() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    let (_, sums) = install.publish(&server, "9.8.7", "9.8.7");
    let other = format!("{}  strada-9.8.7-plan9-x64.gz\n", "0".repeat(64));
    server.put(&sums, Served::Body(other.into_bytes()));
    refused(&install, &server.url, "SHA256SUMS lists no strada-9.8.7-");
}

#[test]
fn a_release_that_is_not_there_installs_nothing() {
    let server = Server::start();
    refused(&Install::new("9.8.7"), &server.url, "SHA256SUMS: HTTP 404");
}

#[test]
fn without_network_nothing_is_installed() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    refused(&Install::new("9.8.7"), &url, "SHA256SUMS: ECONNREFUSED");
}

#[test]
fn a_platform_without_a_program_asks_for_nothing() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    for (extra, named) in [
        ("platform: 'linux', arch: 'ia32',", "linux-ia32"),
        ("platform: 'win32', arch: 'arm64',", "win32-arm64"),
    ] {
        let (state, printed) = install.install(&server.url, extra, None);
        assert_eq!(state, "unsupported");
        if named == "linux-ia32" {
            assert_eq!(
                printed,
                "Strada: there is no native binary for linux-ia32. Strada keeps running on Node.\n"
            );
        } else {
            assert_eq!(printed, "", "once for the version");
        }
    }
    // A Linux without glibc.
    let musl = Install::new("9.8.7");
    let (state, printed) = musl.install(
        &server.url,
        "platform: 'linux', arch: 'x64', glibc: '',",
        None,
    );
    assert_eq!(state, "unsupported", "{printed}");
    assert_eq!(server.asked(), 0);
}

#[test]
fn the_version_before_is_kept_and_older_ones_go() {
    let server = Server::start();
    let install = Install::new("1.0.0");
    install.publish(&server, "1.0.0", "1.0.0");
    install.install(&server.url, "", None);

    // A release that does not check out leaves the working one alone, and it is not run.
    install.set_version("2.0.0");
    let (_, sums) = install.publish(&server, "2.0.0", "2.0.0");
    server.put(&sums, Served::Body(Vec::new()));
    assert_eq!(install.install(&server.url, "", None).0, "failed");
    assert_eq!(install.store(), ["1.0.0"]);
    let started = install.strada(Some("rust"), &["status"]);
    assert_eq!(text(&started.stdout), "node app args=status\n");

    install.publish(&server, "2.0.0", "2.0.0");
    assert_eq!(install.install(&server.url, "", None).0, "installed");
    assert_eq!(install.store(), ["1.0.0", "2.0.0"]);

    // The update is rolled back: the earlier program is there without a download.
    install.set_version("1.0.0");
    let asked = server.asked();
    assert_eq!(install.install(&server.url, "", None).0, "present");
    assert_eq!(server.asked(), asked);

    std::thread::sleep(Duration::from_millis(20));
    install.set_version("3.0.0");
    install.publish(&server, "3.0.0", "3.0.0");
    assert_eq!(install.install(&server.url, "", None).0, "installed");
    assert_eq!(install.store(), ["2.0.0", "3.0.0"]);
}

#[test]
fn a_program_that_no_longer_answers_is_replaced() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    install.publish(&server, "9.8.7", "9.8.7");
    install.install(&server.url, "", None);
    fs::write(install.stored("9.8.7"), "broken").unwrap();
    assert_eq!(install.install(&server.url, "", None).0, "installed");
    assert_eq!(install.store(), ["9.8.7"]);
}

#[test]
fn an_install_killed_at_any_step_leaves_an_install_that_starts() {
    for step in [
        "checksums",
        "archive",
        "write",
        "checksum",
        "unpack",
        "version",
        "replace",
        "rename",
        "prune",
    ] {
        let server = Server::start();
        let install = Install::new("1.0.0");
        install.publish(&server, "1.0.0", "1.0.0");
        install.install(&server.url, "", None);
        install.set_version("2.0.0");
        install.publish(&server, "2.0.0", "2.0.0");
        install.install(&server.url, "", Some(step));
        // A start after a killed install would fetch from the real releases; say it was tried.
        fs::write(
            install.at("node_modules/.strada-native/.unavailable-2.0.0"),
            "",
        )
        .unwrap();

        // The update was not applied: the old version with the old program.
        install.set_version("1.0.0");
        let old = install.strada(Some("rust"), &["status"]);
        assert!(
            text(&old.stdout).starts_with("native 1.0.0 "),
            "{step}: {old:?}"
        );
        // It was: the new program, or Node when the kill came before it was in place.
        install.set_version("2.0.0");
        let new = text(&install.strada(Some("rust"), &["status"]).stdout);
        let expected = if step == "prune" {
            "native 2.0.0 "
        } else {
            "node app "
        };
        assert!(new.starts_with(expected), "{step}: {new}");

        // The next install finishes the job and removes what the killed one left.
        install.install(&server.url, "", None);
        assert_eq!(install.store(), ["1.0.0", "2.0.0"], "{step}");
    }
}

#[test]
fn the_command_exits_0_whatever_happens() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    let done = install
        .node()
        .args(["scripts/native-binary.mjs", "install", "--base-url"])
        .arg(&server.url)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
    assert!(text(&done.stdout).contains("was not installed"), "{done:?}");
}

/// An install whose program of `version` is in place.
fn installed(version: &str) -> Install {
    let server = Server::start();
    let install = Install::new(version);
    install.publish(&server, version, version);
    assert_eq!(install.install(&server.url, "", None).0, "installed");
    install
}

#[test]
fn the_package_command_runs_the_program_only_for_the_rust_engine() {
    let install = installed("9.8.7");
    for engine in [None, Some("node"), Some("RUST")] {
        let done = install.strada(engine, &["status", "--json"]);
        assert_eq!(text(&done.stdout), "node app args=status --json\n");
        assert_eq!(text(&done.stderr), "");
    }
    let done = install.strada(Some("rust"), &["status", "--json"]);
    assert!(
        text(&done.stdout).starts_with("native 9.8.7 args=status --json entry=dist "),
        "{done:?}"
    );
    assert_eq!(done.status.code(), Some(0));
    assert_eq!(
        install.strada(Some("rust"), &["fail"]).status.code(),
        Some(3)
    );
    assert_eq!(
        install.strada(Some("rust"), &["die"]).status.signal(),
        Some(libc::SIGTERM)
    );
    let uninstall = install.strada(Some("rust"), &["uninstall"]);
    assert_eq!(text(&uninstall.stdout), "node app args=uninstall\n");
}

#[test]
fn a_term_to_the_package_command_reaches_the_program() {
    let install = installed("9.8.7");
    let mut child = install
        .node()
        .env("STRADA_ENGINE", "rust")
        .arg(install.at("bin/dist/index.js"))
        .arg("wait")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    while lines.next().unwrap().unwrap() != "ready" {}
    // SAFETY: the pid is our unreaped child's.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(i32::try_from(child.id()).unwrap(), libc::SIGTERM);
    }
    assert_eq!(lines.next().unwrap().unwrap(), "got TERM");
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(7));
}

/// `handOff` with a server in the place of the releases: whether the run was handed over.
fn hand_off(install: &Install, url: &str) -> Output {
    let script = "const { handOff } = await import(process.argv[2]);\n\
         if (!(await handOff(['status'], {}, { baseUrl: process.argv[3] }))) console.log('node');";
    install
        .node()
        .env("STRADA_ENGINE", "rust")
        .args(["--input-type=module", "-e", script, "drive"])
        .arg(install.at("scripts/native-binary.mjs"))
        .arg(url)
        .output()
        .unwrap()
}

/// npm 12 and `--ignore-scripts` run no install script: the first start fetches.
#[test]
fn a_start_fetches_when_no_install_ever_tried() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    install.publish(&server, "9.8.7", "9.8.7");
    let done = hand_off(&install, &server.url);
    assert!(
        text(&done.stdout).starts_with("native 9.8.7 args=status "),
        "{done:?}"
    );
    assert!(
        text(&done.stderr).contains("installed the native binary 9.8.7"),
        "{done:?}"
    );
}

#[test]
fn without_the_program_the_rust_engine_says_so_once_and_runs_node() {
    let server = Server::start();
    // No install ever tried: the start tries, says why not, and never asks again.
    let install = Install::new("9.8.7");
    let first = hand_off(&install, &server.url);
    assert_eq!(text(&first.stdout), "node\n");
    assert!(
        text(&first.stderr).starts_with("Strada: the native binary 9.8.7 was not installed ("),
        "{first:?}"
    );
    let asked = server.asked();
    let second = hand_off(&install, &server.url);
    assert_eq!(
        (text(&second.stdout).as_str(), text(&second.stderr).as_str()),
        ("node\n", "")
    );
    assert_eq!(server.asked(), asked);

    // An install tried and failed, where its output may have gone nowhere.
    let install = Install::new("9.8.7");
    install.install(&server.url, "", None);
    let first = install.strada(Some("rust"), &["status"]);
    assert_eq!(text(&first.stdout), "node app args=status\n");
    assert_eq!(
        text(&first.stderr),
        "Strada: there is no native binary 9.8.7 in this install. Strada keeps running on Node.\n"
    );
    let second = install.strada(Some("rust"), &["status"]);
    assert_eq!(text(&second.stdout), "node app args=status\n");
    assert_eq!(text(&second.stderr), "");
}

#[test]
fn the_source_launcher_hands_the_command_to_the_program() {
    let install = installed("9.8.7");
    // An entry that is the app's must not reach the program from the launcher.
    let done = install
        .node()
        .env("STRADA_ENGINE", "rust")
        .env("STRADA_NATIVE_ENTRY", "dist")
        .args([
            "scripts/source-launcher.mjs",
            "--wrapper-kind",
            "posix",
            "--wrapper-path",
            "/somewhere/strada",
            "start",
            "--channel",
            "web",
        ])
        .output()
        .unwrap();
    assert_eq!(
        text(&done.stdout),
        "native 9.8.7 args=start --channel web entry=unset launcher=/somewhere/strada\n",
        "{done:?}"
    );
}
