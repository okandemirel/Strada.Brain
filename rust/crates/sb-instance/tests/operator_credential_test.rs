//! `core/operator-credential.test.ts`: where the credential file lives, who can read it, and
//! that a run removes only its own.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
// Unix only: the mode bits.
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;

use sb_instance::core::operator_credential::{
    OperatorCredential, OperatorCredentialRead, generate_operator_token, operator_credential_path,
    publish_operator_credential, read_operator_credential, withdraw_operator_credential,
};
use sb_instance::core::runtime_lock::install_lock_path;
use sb_js::{JsString, path};
use sb_replay::TempDir;
use sb_rt::start;

fn block<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}

fn credential() -> OperatorCredential {
    OperatorCredential {
        base_url: JsString::from("http://127.0.0.1:3100"),
        pid: 4242.0,
        token: JsString::from(generate_operator_token().unwrap().as_str()),
    }
}

async fn publish(file: &str, credential: &OperatorCredential) -> String {
    let (file, credential) = (file.to_owned(), credential.clone());
    start(async move { publish_operator_credential(&file, &credential).await })
        .await
        .unwrap()
}

async fn read(file: &str) -> OperatorCredentialRead {
    let file = file.to_owned();
    start(async move { read_operator_credential(&file).await }).await
}

#[test]
fn sits_beside_the_installs_runtime_lock_under_the_config_root_keyed_the_same_way() {
    let file = operator_credential_path("/cfg", "/opt/strada");
    let lock = install_lock_path("/cfg", "/opt/strada", "runtime");
    assert_eq!(path::dirname(&file), path::dirname(&lock));
    let name = |p: &str| p.rsplit('/').next().unwrap().to_owned();
    assert_eq!(
        name(&file),
        name(&lock).replace(".runtime.lock", ".operator.json")
    );
    assert_ne!(operator_credential_path("/cfg", "/opt/other"), file);
}

#[test]
fn writes_a_credential_only_this_os_user_can_read_and_reads_it_back() {
    let dir = TempDir::new().unwrap();
    let file = dir.join(".strada/locks/k.operator.json");
    let written = credential();
    block(async move {
        publish(&file, &written).await;
        // Unix only: the mode bits of the file.
        #[cfg(unix)]
        {
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(read(&file).await, OperatorCredentialRead::Ok(written));
    });
}

#[test]
fn tells_a_missing_file_from_an_unreadable_or_a_malformed_one() {
    let dir = TempDir::new().unwrap();
    let (none, directory) = (dir.join("none.json"), dir.join("dir.json"));
    fs::create_dir(&directory).unwrap();
    let garbage = dir.join("garbage.json");
    fs::write(&garbage, "{not json").unwrap();
    let wrong_shape = dir.join("shape.json");
    let shape = format!(
        r#"{{"baseUrl":"file:///etc/passwd","pid":1,"token":"{}"}}"#,
        "x".repeat(43)
    );
    fs::write(&wrong_shape, shape).unwrap();
    block(async move {
        assert_eq!(read(&none).await, OperatorCredentialRead::Missing);
        assert!(matches!(
            read(&directory).await,
            OperatorCredentialRead::Unreadable { .. }
        ));
        assert_eq!(read(&garbage).await, OperatorCredentialRead::Invalid);
        assert_eq!(read(&wrong_shape).await, OperatorCredentialRead::Invalid);
    });
}

#[test]
fn removes_the_file_this_run_wrote_and_leaves_one_another_run_has_replaced() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("k.operator.json");
    block(async move {
        let ours = publish(&file, &credential()).await;
        assert!(withdraw_operator_credential(&file, &ours).await.unwrap());
        assert!(fs::metadata(&file).is_err());

        let stale = publish(&file, &credential()).await;
        let newer = publish(&file, &credential()).await;
        assert!(!withdraw_operator_credential(&file, &stale).await.unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), newer);
    });
}

#[test]
fn makes_a_new_random_token_every_run() {
    use base64::Engine as _;
    let tokens: HashSet<String> = (0..20)
        .map(|_| generate_operator_token().unwrap())
        .collect();
    assert_eq!(tokens.len(), 20);
    for token in &tokens {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token);
        assert_eq!(bytes.unwrap().len(), 32);
    }
}

#[test]
fn a_withdrawal_waits_for_the_system_over_turns_of_the_loop() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("op.json");
    fs::write(&file, "x").unwrap();
    let (done, seen) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let turns = block(async move {
        let (settled, count) = (done.clone(), seen.clone());
        let withdrawn = start(async move {
            let removed = withdraw_operator_credential(&file, "x").await;
            settled.set(true);
            removed
        });
        for _ in 0..100 {
            sb_rt::yield_now().await;
        }
        assert!(
            !done.get(),
            "the queue of promises alone does not settle it"
        );
        while !done.get() {
            sb_rt::set_immediate().await;
            count.set(count.get() + 1);
        }
        assert!(withdrawn.await.unwrap());
        seen.get()
    });
    // The rename, the read and the removal.
    assert_eq!(turns, 3);
}

/// Node asks Windows for `toNamespacedPath(p)`, in which `op.json.` is not `op.json`.
#[cfg(windows)]
#[test]
fn a_name_that_ends_in_a_dot_is_a_file_of_its_own_on_windows() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.join("op.json"), "{").unwrap();
    let found = block(async move {
        [
            read(&dir.join("op.json")).await,
            read(&dir.join("op.json.")).await,
        ]
    });
    assert_eq!(
        found,
        [
            OperatorCredentialRead::Invalid,
            OperatorCredentialRead::Missing
        ]
    );
}
