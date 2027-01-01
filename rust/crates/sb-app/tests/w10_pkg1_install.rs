//! `scripts/native-binary.mjs`: installing the native program from a server on the loopback
//! address that serves invented releases, and handing a run to it.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Stdio;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

/// The name the program has in the store.
const PROGRAM: &str = if cfg!(windows) {
    "strada.exe"
} else {
    "strada"
};

fn platform() -> String {
    let os = if std::env::consts::OS == "macos" {
        "darwin"
    } else if cfg!(windows) {
        "win32"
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

/// A fake program of `version`: it says its version, or how it was run. It has what the sh fake
/// below has, without `die` and `wait`, which only the tests of Unix signals run.
#[cfg(windows)]
fn program(version: &str) -> Vec<u8> {
    static BUILT: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());
    let mut cache = BUILT.lock().unwrap();
    if let Some((_, bytes)) = cache.iter().find(|(held, _)| held == version) {
        return bytes.clone();
    }
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("fake.rs");
    fs::write(
        &source,
        r#"fn main() {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let version = env!("FAKE_VERSION");
            let first = args.first().map(String::as_str);
            if first == Some("--strada-native-version") {
                println!("{version}");
                return;
            }
            let var = |name: &str| std::env::var(name).unwrap_or_else(|_| "unset".to_owned());
            println!(
                "native {version} args={} entry={} launcher={}",
                args.join(" "),
                var("STRADA_NATIVE_ENTRY"),
                var("STRADA_LAUNCHER_PATH")
            );
            if first == Some("fail") {
                std::process::exit(3);
            }
        }
        "#,
    )
    .unwrap();
    let built = folder.path().join("fake.exe");
    let made = Command::new("rustc")
        .args(["--edition", "2024", "-o"])
        .arg(&built)
        .arg(&source)
        .env("FAKE_VERSION", version)
        .status()
        .unwrap();
    assert!(made.success(), "the fake was not built");
    let bytes = fs::read(built).unwrap();
    cache.push((version.to_owned(), bytes.clone()));
    bytes
}

/// A fake program of `version`: it says its version, or how it was run.
#[cfg(unix)]
fn program(version: &str) -> Vec<u8> {
    format!(
        "#!/bin/sh\n\
         if [ \"$1\" = --strada-native-version ]; then echo {version}; exit 0; fi\n\
         echo \"native {version} args=$* entry=${{STRADA_NATIVE_ENTRY-unset}} launcher=${{STRADA_LAUNCHER_PATH-unset}}\"\n\
         if [ \"$1\" = die ]; then kill -TERM $$; sleep 5; fi\n\
         if [ \"$1\" = wait ]; then trap 'echo got TERM; exit 7' TERM; echo ready; while :; do sleep 0.1; done; fi\n\
         if [ \"$1\" = fail ]; then exit 3; fi\n"
    )
    .into_bytes()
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
        self.at(&format!("node_modules/.strada-native/{version}/{PROGRAM}"))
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
            "const {{ pathToFileURL }} = await import('node:url');\n\
             const {{ installNativeBinary }} = await import(pathToFileURL(process.argv[2]));\n\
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
            // Windows has no signals: a process that was ended left with a code.
            #[cfg(unix)]
            assert_eq!(done.status.signal(), Some(libc::SIGKILL), "{done:?}");
            assert!(!done.status.success(), "{done:?}");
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
    #[cfg(unix)]
    {
        let mode = fs::metadata(install.stored("9.8.7"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }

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

    // The update is rolled back: the earlier program is there without a download, and is the one
    // the next update keeps.
    install.set_version("1.0.0");
    let asked = server.asked();
    assert_eq!(install.install(&server.url, "", None).0, "present");
    assert_eq!(server.asked(), asked);

    std::thread::sleep(Duration::from_millis(20));
    install.set_version("3.0.0");
    install.publish(&server, "3.0.0", "3.0.0");
    assert_eq!(install.install(&server.url, "", None).0, "installed");
    assert_eq!(install.store(), ["1.0.0", "3.0.0"]);
}

/// Installs, with no start between them, do not remove the program that runs.
#[test]
fn the_version_started_last_is_kept() {
    let server = Server::start();
    let install = Install::new("1.0.0");
    for version in ["1.0.0", "2.0.0", "3.0.0", "4.0.0"] {
        install.set_version(version);
        install.publish(&server, version, version);
        assert_eq!(install.install(&server.url, "", None).0, "installed");
        if version == "1.0.0" {
            install.strada(Some("rust"), &["status"]);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(install.store(), [".started", "1.0.0", "3.0.0", "4.0.0"]);
}

/// npm puts a new folder in the place of the package's, and runs its scripts while the old one
/// is still beside it.
#[test]
fn an_update_of_the_npm_package_keeps_the_program_before() {
    let server = Server::start();
    let modules = tempfile::tempdir().unwrap();
    let folder = modules.path().join("node_modules");
    fs::create_dir(&folder).unwrap();
    let (root, replaced) = (
        folder.join("strada-brain"),
        folder.join(".strada-brain-Ab12Cd34"),
    );
    let install = Install::new("1.0.0");
    install.publish(&server, "1.0.0", "1.0.0");
    install.install(&server.url, "", None);
    install.strada(Some("rust"), &["status"]);
    fs::rename(install.folder.path(), &replaced).unwrap();

    let update = Install::new("2.0.0");
    update.publish(&server, "2.0.0", "2.0.0");
    fs::rename(update.folder.path(), &root).unwrap();
    let run = |url: &str| {
        Command::new("node")
            .arg(root.join("scripts/native-binary.mjs"))
            .args(["install", "--base-url", url])
            .output()
            .unwrap()
    };
    let store = root.join("node_modules/.strada-native");
    // A download that fails keeps it too.
    let failed = run(&format!("{}/nowhere", server.url));
    assert!(text(&failed.stdout).contains("HTTP 404"), "{failed:?}");
    assert!(store.join("1.0.0").join(PROGRAM).exists());
    fs::remove_dir_all(&store).unwrap();

    let done = run(&server.url);
    assert!(text(&done.stdout).contains("installed"), "{done:?}");
    assert!(store.join("2.0.0").join(PROGRAM).exists());
    fs::remove_dir_all(&replaced).unwrap();
    let kept = Command::new(store.join("1.0.0").join(PROGRAM))
        .arg("--strada-native-version")
        .output()
        .unwrap();
    assert_eq!(text(&kept.stdout), "1.0.0\n");
    assert_eq!(
        fs::read_to_string(store.join(".started")).unwrap(),
        "1.0.0",
        "the program of the running version"
    );
}

/// A package that another user installed: its store cannot be made.
#[test]
fn a_store_that_cannot_be_written_to_asks_for_nothing_and_says_so_once() {
    let server = Server::start();
    let install = Install::new("9.8.7");
    install.publish(&server, "9.8.7", "9.8.7");
    fs::create_dir(install.at("node_modules")).unwrap();
    fs::write(install.at("node_modules/.strada-native"), "no folder").unwrap();
    fs::create_dir(install.at("tmp")).unwrap();
    let start = || {
        hand_off_command(&install, &server.url)
            .env("TMPDIR", install.at("tmp"))
            // What `os.tmpdir` reads on Windows.
            .env("TEMP", install.at("tmp"))
            .env("TMP", install.at("tmp"))
            .output()
            .unwrap()
    };
    let first = start();
    assert_eq!(text(&first.stdout), "node\n");
    assert!(
        text(&first.stderr).starts_with("Strada: the native binary 9.8.7 was not installed ("),
        "{first:?}"
    );
    let second = start();
    assert_eq!(
        (text(&second.stdout).as_str(), text(&second.stderr).as_str()),
        ("node\n", "")
    );
    assert_eq!(server.asked(), 0);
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

/// It is not run either when there is nothing to put in its place.
#[test]
fn a_program_of_another_version_is_not_run() {
    let server = Server::start();
    let install = installed("9.8.7");
    fs::write(install.stored("9.8.7"), program("9.8.6")).unwrap();
    assert_eq!(install.install(&server.url, "", None).0, "failed");
    assert_eq!(install.store(), [""; 0]);
    let started = install.strada(Some("rust"), &["status"]);
    assert_eq!(text(&started.stdout), "node app args=status\n");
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
        assert_eq!(install.store(), [".started", "1.0.0", "2.0.0"], "{step}");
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
    #[cfg(unix)]
    assert_eq!(
        install.strada(Some("rust"), &["die"]).status.signal(),
        Some(libc::SIGTERM)
    );
    let uninstall = install.strada(Some("rust"), &["uninstall"]);
    assert_eq!(text(&uninstall.stdout), "node app args=uninstall\n");
}

#[cfg(unix)]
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
    assert_eq!(child.wait().unwrap().code(), Some(7));
}

/// `handOff` with a server in the place of the releases: whether the run was handed over.
fn hand_off(install: &Install, url: &str) -> Output {
    hand_off_command(install, url).output().unwrap()
}

fn hand_off_command(install: &Install, url: &str) -> Command {
    let script = "const { pathToFileURL } = await import('node:url');\n\
         const { handOff } = await import(pathToFileURL(process.argv[2]));\n\
         if (!(await handOff(['status'], {}, { baseUrl: process.argv[3] }))) console.log('node');";
    let mut command = install.node();
    command
        .env("STRADA_ENGINE", "rust")
        .args(["--input-type=module", "-e", script, "drive"])
        .arg(install.at("scripts/native-binary.mjs"))
        .arg(url);
    command
}

/// The program keeps the folder it was started in; the Node that waits for it does not, so that
/// the process list does not name it as a second runtime there.
#[test]
fn the_waiting_command_leaves_the_folder_it_was_started_in() {
    let install = installed("9.8.7");
    let script = "const { pathToFileURL } = await import('node:url');\n\
         const { handOff } = await import(pathToFileURL(process.argv[2]));\n\
         if (await handOff(['status'], {})) console.log(`waits in ${process.cwd()}`);";
    let done = install
        .node()
        .current_dir(install.at(""))
        .env("STRADA_ENGINE", "rust")
        .args(["--input-type=module", "-e", script, "drive"])
        .arg(install.at("scripts/native-binary.mjs"))
        .output()
        .unwrap();
    let out = text(&done.stdout);
    // `/`, or the root of the drive.
    let folder = install.at("");
    let root = format!("waits in {}", folder.ancestors().last().unwrap().display());
    assert!(out.lines().any(|line| line == root), "{done:?}");
    assert!(out.contains("native 9.8.7 args=status "), "{done:?}");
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

/// A checkout just cloned has no `node_modules`, which is what makes the launcher install the
/// dependencies: looking for the program must not make that folder.
#[test]
fn a_fresh_checkout_installs_its_dependencies_first() {
    let install = Install::new("9.8.7");
    for folder in ["src", "web-portal", "fake"] {
        fs::create_dir(install.at(folder)).unwrap();
    }
    fs::write(install.at("src/index.ts"), "").unwrap();
    fs::write(install.at("built"), program("9.8.7")).unwrap();
    #[cfg(unix)]
    {
        fs::write(
            install.at("fake/npm"),
            "#!/bin/sh\n\
             echo \"$*\" >> npm.log\n\
             if [ \"$1\" = install ]; then\n\
             mkdir -p node_modules/.strada-native/9.8.7\n\
             cp built node_modules/.strada-native/9.8.7/strada\n\
             fi\n",
        )
        .unwrap();
        for file in ["fake/npm", "built"] {
            fs::set_permissions(install.at(file), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    // Windows runs no npm from PATH: the launcher takes the `npm-cli.js` beside the Node that
    // STRADA_NODE_PATH names, before the one beside its own.
    #[cfg(windows)]
    {
        let cli = install.at("fake/node_modules/npm/bin/npm-cli.js");
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        fs::write(
            cli,
            "const fs = require('node:fs');\n\
             const args = process.argv.slice(2);\n\
             fs.appendFileSync('npm.log', `${args.join(' ')}\\n`);\n\
             if (args[0] === 'install') {\n\
             fs.mkdirSync('node_modules/.strada-native/9.8.7', { recursive: true });\n\
             fs.copyFileSync('built', 'node_modules/.strada-native/9.8.7/strada.exe');\n\
             }\n",
        )
        .unwrap();
        // A `.js` file is CommonJS here, whatever the checkout's `package.json` says.
        fs::write(install.at("fake/node_modules/npm/package.json"), "{}").unwrap();
    }
    let search = std::env::join_paths(
        std::iter::once(install.at("fake"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let launch = |command: &str| {
        let mut launcher = install.node();
        launcher
            .env("STRADA_ENGINE", "rust")
            .env("PATH", &search)
            .env("HOME", install.at("home"));
        #[cfg(windows)]
        launcher
            .env("USERPROFILE", install.at("home"))
            .env("LOCALAPPDATA", install.at("home/local"))
            .env("STRADA_NODE_PATH", install.at("fake").join("node.exe"));
        launcher
            .args(["scripts/source-launcher.mjs", command])
            .output()
            .unwrap()
    };
    // The launcher's own commands need no dependencies.
    let done = launch("uninstall-command");
    assert!(
        text(&done.stdout).contains("Removed Strada user-local command bindings."),
        "{done:?}"
    );
    assert!(!install.at("node_modules").exists());
    assert!(!install.at("npm.log").exists());

    let done = launch("status");
    assert!(
        text(&done.stdout)
            .starts_with("Preparing Strada dependencies...\nnative 9.8.7 args=status "),
        "{done:?}"
    );
    assert_eq!(
        fs::read_to_string(install.at("npm.log")).unwrap(),
        "--version\ninstall\n"
    );
}

/// A worktree whose `node_modules` is a link to the main checkout's: the program runs for the
/// worktree.
#[test]
fn the_program_runs_for_the_install_that_started_it() {
    let (main, worktree) = (Install::new("2.0.0"), Install::new("2.0.0"));
    let program = main.stored("2.0.0");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    let built = env!("CARGO_BIN_EXE_strada");
    if fs::hard_link(built, &program).is_err() {
        fs::copy(built, &program).unwrap();
    }
    link_folder(&main.at("node_modules"), &worktree.at("node_modules"));
    // `status` only says on Windows that it is not supported there: `version-info` names the root
    // too. It is a git install there, which asks no npm, with no remote to fetch from.
    let command = if cfg!(windows) {
        "version-info"
    } else {
        "status"
    };
    for (install, named) in [(&main, "main"), (&worktree, "worktree")] {
        let home = install.at("home");
        fs::create_dir(&home).unwrap();
        // `status` asks npm for its global folder.
        #[cfg(unix)]
        {
            fs::write(home.join("npm"), "#!/bin/sh\nexit 1\n").unwrap();
            fs::set_permissions(home.join("npm"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(windows)]
        assert!(
            Command::new("git")
                .args(["init", "--quiet"])
                .current_dir(install.folder.path())
                .status()
                .unwrap()
                .success()
        );
        let search = std::env::join_paths(
            std::iter::once(home.clone())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut run = install.node();
        run.env_clear()
            .env("PATH", search)
            .env("HOME", &home)
            .env("STRADA_ENGINE", "rust")
            // Inherited, and not for this install.
            .env("STRADA_NATIVE_ROOT", main.folder.path());
        // Without these, Node and git do not start on Windows.
        #[cfg(windows)]
        for name in ["SystemRoot", "ComSpec", "PATHEXT", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(name) {
                run.env(name, value);
            }
        }
        #[cfg(windows)]
        run.env("USERPROFILE", &home);
        let done = run
            .arg(install.at("bin/dist/index.js"))
            .arg(command)
            .output()
            .unwrap();
        let root = sb_log::node_fs::canonicalize(install.folder.path()).unwrap();
        #[cfg(unix)]
        assert!(
            text(&done.stdout).contains(&format!("Install root: {}\n", root.display())),
            "{named}: {done:?}"
        );
        // Node and this test may spell one folder differently there (a short name).
        #[cfg(windows)]
        assert!(
            text(&done.stdout)
                .lines()
                .filter_map(|line| line.strip_prefix("Install root: "))
                .any(|said| sb_log::node_fs::canonicalize(said).is_ok_and(|said| said == root)),
            "{named}: {done:?}"
        );
    }
}

/// `node_modules` as a link to another: a junction on Windows, which asks for no privilege.
fn link_folder(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let made = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .unwrap();
        assert!(made.success(), "no junction was made");
    }
}
