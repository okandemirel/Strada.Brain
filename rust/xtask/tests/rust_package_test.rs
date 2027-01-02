//! What `package.json` and `scripts/native-binary.mjs` promise an install.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use sb_js::json::{self, Value};
use sb_replay::TempDir;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn package() -> Value {
    json::parse(&std::fs::read_to_string(repo().join("package.json")).unwrap()).unwrap()
}

fn at(value: &Value, keys: &[&str]) -> String {
    let mut value = value;
    for key in keys {
        let Value::Object(object) = value else {
            panic!("{key}: not in an object");
        };
        value = object
            .iter()
            .find(|(k, _)| k.to_string_lossy() == *key)
            .unwrap()
            .1;
    }
    let Value::String(text) = value else {
        panic!("{keys:?}: not a string");
    };
    text.to_string_lossy()
}

/// The case "is wired as this package prepublishOnly step": while the npm package is published
/// it stays the Node script, which needs no cargo.
#[test]
fn the_publish_lock_check_is_this_packages_prepublish_step() {
    assert_eq!(
        at(&package(), &["scripts", "prepublishOnly"]),
        "node scripts/ci/check-publish-lock.mjs"
    );
}

#[test]
fn a_development_node_that_lacks_zstd_is_warned_and_an_installed_one_is_not_refused() {
    let package = package();
    assert_eq!(
        at(&package, &["devEngines", "runtime", "version"]),
        ">=22.15.0"
    );
    assert_eq!(at(&package, &["devEngines", "runtime", "onFail"]), "warn");
    assert_eq!(at(&package, &["engines", "node"]), "^20.19.0 || >=22.12.0");
}

/// A package in `node_modules`, with the repository's script in it. No download can succeed: the
/// address is a closed port of this machine.
struct Installed {
    folder: TempDir,
}

impl Installed {
    fn new() -> Self {
        let installed = Self {
            folder: TempDir::new().unwrap(),
        };
        let root = installed.root();
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::copy(
            repo().join("scripts/native-binary.mjs"),
            root.join("scripts/native-binary.mjs"),
        )
        .unwrap();
        std::fs::write(root.join("package.json"), "{\"version\":\"9.8.7\"}").unwrap();
        installed
    }

    fn root(&self) -> PathBuf {
        Path::new(&self.folder.path()).join("node_modules/strada-brain")
    }

    /// What the `postinstall` step prints.
    fn install(&self, engine: Option<&str>) -> String {
        let mut command = Command::new("node");
        command
            .current_dir(self.root())
            .env_remove("STRADA_ENGINE")
            .args([
                "scripts/native-binary.mjs",
                "install",
                "--base-url",
                "http://127.0.0.1:9",
            ]);
        if let Some(engine) = engine {
            command.env("STRADA_ENGINE", engine);
        }
        let done = command.output().unwrap();
        assert!(done.status.success(), "{done:?}");
        String::from_utf8_lossy(&done.stdout).into_owned()
    }

    fn started(&self, folder: &str) {
        let store = Path::new(&self.folder.path())
            .join("node_modules")
            .join(folder)
            .join("node_modules/.strada-native");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join(".started"), "9.8.6").unwrap();
    }
}

#[test]
fn an_install_fetches_the_native_program_only_when_the_engine_is_asked_for() {
    let quiet = Installed::new();
    for engine in [None, Some(""), Some("node")] {
        assert_eq!(quiet.install(engine), "", "{engine:?}");
    }
    assert!(!quiet.root().join("node_modules").exists());
    let asked = Installed::new().install(Some("rust"));
    assert!(asked.contains("was not installed"), "{asked}");
}

#[test]
fn an_update_of_an_install_that_ran_the_engine_fetches_it_without_being_asked() {
    // npm keeps the replaced package beside the new one until the scripts are done.
    for folder in ["strada-brain", ".strada-brain-Ab12Cd34"] {
        let installed = Installed::new();
        installed.started(folder);
        let said = installed.install(None);
        assert!(said.contains("was not installed"), "{folder}: {said}");
    }
    let other = Installed::new();
    other.started(".another-package-Ab12Cd34");
    assert_eq!(other.install(None), "");
}
