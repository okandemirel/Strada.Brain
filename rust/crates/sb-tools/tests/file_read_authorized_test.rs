//! `agents/tools/file-read-authorized.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use std::sync::{Mutex, MutexGuard, PoisonError};

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_security::security::user_authorized_paths::extract_user_authorized_paths;
use sb_tools::agents::tools::file_read::FileReadTool;
use support::*;

/// One test at a time: one of them sets `HOME`, which the others read the environment beside.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

struct World {
    project_dir: TempDir,
    _elsewhere: TempDir,
    project: String,
    outside: String,
}

fn setup() -> World {
    let project_dir = TempDir::new("authz-project-");
    mkdir(&project_dir.join(&["Assets"]));
    write(&project_dir.join(&["Assets", "Inside.cs"]), "// inside");

    let elsewhere = TempDir::new("authz-outside-");
    let outside = elsewhere.join(&["gdd.md"]);
    write(
        &outside,
        "# Design notes\nA two-player card duel played over a shared river deck.",
    );
    write(&elsewhere.join(&["secrets.txt"]), "do not read me");
    World {
        project: project_dir.0.clone(),
        project_dir,
        _elsewhere: elsewhere,
        outside,
    }
}

fn ctx(project: &str, authorized: Option<Vec<String>>) -> ToolContext {
    ToolContext {
        project_path: project.to_owned(),
        user_authorized_paths: authorized,
        ..ToolContext::default()
    }
}

fn read_one(path: &str, ctx: ToolContext) -> ToolExecutionResult {
    let path = path.to_owned();
    sb_rt::run(async move { call(&FileReadTool, &[("path", text(&path))], &ctx).await }).unwrap()
}

#[test]
fn is_read_even_though_it_sits_outside_the_project() {
    let _alone = alone();
    let w = setup();
    let result = read_one(&w.outside, ctx(&w.project, Some(vec![w.outside.clone()])));
    assert_eq!(result.is_error, None);
    assert!(has(&result, "shared river deck"));
    assert!(has(&result, "you named this path"));
}

#[test]
fn is_refused_when_the_user_named_nothing() {
    let _alone = alone();
    let w = setup();
    let result = read_one(&w.outside, ctx(&w.project, None));
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "outside the project"));
}

#[test]
fn does_not_authorize_its_neighbours() {
    let _alone = alone();
    let w = setup();
    let sibling = join(&w.outside, &["..", "secrets.txt"]);
    let result = read_one(&sibling, ctx(&w.project, Some(vec![w.outside.clone()])));
    assert_eq!(result.is_error, Some(true));
}

#[test]
fn does_not_authorize_a_traversal_out_of_the_named_file() {
    let _alone = alone();
    let w = setup();
    let path = join(&w.outside, &["..", "..", "..", "etc", "passwd"]);
    let result = read_one(&path, ctx(&w.project, Some(vec![w.outside.clone()])));
    assert_eq!(result.is_error, Some(true));
}

#[test]
fn leaves_ordinary_in_project_reads_exactly_as_they_were() {
    let _alone = alone();
    let w = setup();
    let result = read_one(
        "Assets/Inside.cs",
        ctx(&w.project, Some(vec![w.outside.clone()])),
    );
    assert_eq!(result.is_error, None);
    assert!(has(&result, "// inside"));
    assert!(!has(&result, "you named this path"));
}

#[test]
fn stays_refused_inside_the_project_even_when_its_path_was_pasted() {
    let _alone = alone();
    let w = setup();
    let env_path = w.project_dir.join(&[".env"]);
    write(
        &env_path,
        "ANTHROPIC_API_KEY=sk-ant-TOTALLY-SECRET\nDB_PASSWORD=hunter2\n",
    );
    let result = read_one(&env_path, ctx(&w.project, Some(vec![env_path.clone()])));
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "sensitive"));
    assert!(!has(&result, "TOTALLY-SECRET"));
    assert!(!has(&result, "hunter2"));
}

#[test]
fn stays_refused_outside_the_project_even_when_its_path_was_pasted() {
    let _alone = alone();
    let w = setup();
    let ssh = TempDir::new("authz-ssh-");
    let key_path = ssh.join(&["id_rsa"]);
    write(
        &key_path,
        "-----BEGIN OPENSSH PRIVATE KEY-----\nPRIVATEKEYBODY\n",
    );
    let result = read_one(&key_path, ctx(&w.project, Some(vec![key_path.clone()])));
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "sensitive"));
    assert!(!has(&result, "PRIVATEKEYBODY"));
}

/// `HOME` as `vi.stubEnv` sets it, put back on drop.
#[cfg(unix)]
struct Home(Option<std::ffi::OsString>);

#[cfg(unix)]
impl Home {
    fn stub(home: &str) -> Self {
        let saved = std::env::var_os("HOME");
        // SAFETY: every test of this binary holds `alone()`.
        #[allow(unsafe_code, clippy::disallowed_methods)]
        unsafe {
            std::env::set_var("HOME", home);
        }
        Self(saved)
    }
}

#[cfg(unix)]
impl Drop for Home {
    fn drop(&mut self) {
        // SAFETY: as above.
        #[allow(unsafe_code, clippy::disallowed_methods)]
        unsafe {
            match &self.0 {
                Some(saved) => std::env::set_var("HOME", saved),
                None => std::env::remove_var("HOME"),
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn is_read_when_the_model_passes_the_path_as_the_user_wrote_it() {
    let _alone = alone();
    let w = setup();
    let home = TempDir::new("authz-home-");
    write(
        &home.join(&["Desktop", "My GDD.md"]),
        "# Tilde\nA paper maze drawn by hand.",
    );
    write(&home.join(&["Desktop", "other.md"]), "not named");
    write(
        &home.join(&[".aws", "credentials"]),
        "aws_secret_access_key = AWSSECRETBODY\n",
    );
    let _stubbed = Home::stub(&home.0);

    let authorized = extract_user_authorized_paths(
        "Build the game in \"~/Desktop/My GDD.md\", my keys are in ~/.aws/credentials",
    )
    .unwrap();
    let ask = |path: &str| read_one(path, ctx(&w.project, Some(authorized.clone())));

    let tilde = ask("~/Desktop/My GDD.md");
    assert_eq!(tilde.is_error, None);
    assert!(has(&tilde, "A paper maze"));
    let absolute = ask(&home.join(&["Desktop", "My GDD.md"]));
    assert!(has(&absolute, "A paper maze"));

    // Expansion widens nothing: a neighbour stays unnamed, a named secret stays blocked.
    assert_eq!(ask("~/Desktop/other.md").is_error, Some(true));
    let secret = ask("~/.aws/credentials");
    assert_eq!(secret.is_error, Some(true));
    assert!(!has(&secret, "AWSSECRETBODY"));
}
