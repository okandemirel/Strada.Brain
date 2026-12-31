//! `runtime-unity-project.test.ts`. The process table is injected; no program is started.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_app::core::runtime_unity_project::{
    RuntimeUnityProjectDeps, detect_active_unity_project_paths,
    parse_unity_project_path_from_command_line, resolve_runtime_unity_project_path,
};
use sb_contracts::AppError;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};

struct ProcessTable(Vec<String>);

impl SpawnSync for ProcessTable {
    fn spawn_sync(
        &self,
        command: &str,
        args: &[&str],
        _options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        assert_eq!((command, args), ("ps", &["-ax", "-o", "command="][..]));
        Ok(SyncResult {
            status: Some(0),
            stdout: Some(self.0.join("\n")),
            error: None,
        })
    }
}

fn editor(path: &str, more: &str) -> String {
    format!("/Applications/Unity.app/Contents/MacOS/Unity -projectpath {path} {more}")
}

fn deps(lines: Vec<String>) -> RuntimeUnityProjectDeps {
    RuntimeUnityProjectDeps {
        spawn_sync: Rc::new(ProcessTable(lines)),
        platform: Some("darwin".to_owned()),
        exists_sync: Some(Rc::new(|_| true)),
        is_directory: Some(Rc::new(|_| true)),
    }
}

#[test]
fn runtime_unity_project_parses_unity_project_paths_with_spaces_from_process_command_lines() {
    let command_line = editor("/Users/test/My Game", "-acceptSoftwareTerms");
    assert_eq!(
        parse_unity_project_path_from_command_line(&command_line).as_deref(),
        Some("/Users/test/My Game")
    );
}

#[test]
fn runtime_unity_project_deduplicates_active_unity_project_paths_from_editor_and_worker_processes()
{
    let worker =
        "/Applications/Unity.app/Contents/MacOS/Unity -projectPath /Users/test/My Game -batchMode";
    let detected = detect_active_unity_project_paths(&deps(vec![
        editor("/Users/test/My Game", "-flag"),
        worker.to_owned(),
    ]));
    assert_eq!(detected, ["/Users/test/My Game"]);
}

#[test]
fn runtime_unity_project_keeps_the_configured_project_when_it_matches_an_active_unity_editor() {
    let resolution = resolve_runtime_unity_project_path(
        "/Users/test/My Game",
        &deps(vec![editor("/Users/test/My Game", "-flag")]),
    );
    assert_eq!(resolution.source, "configured");
    assert_eq!(resolution.effective_project_path, "/Users/test/My Game");
    assert_eq!(resolution.notice, None);
}

#[test]
fn runtime_unity_project_keeps_the_configured_project_and_emits_a_notice_when_another_unity_project_is_active()
 {
    let resolution = resolve_runtime_unity_project_path(
        "/Users/test/Old Project",
        &deps(vec![editor("/Users/test/New Project", "-flag")]),
    );
    assert_eq!(resolution.source, "configured");
    assert_eq!(resolution.effective_project_path, "/Users/test/Old Project");
    assert_eq!(
        resolution.notice.as_deref(),
        Some(
            "Configured UNITY_PROJECT_PATH points to /Users/test/Old Project, but the only \
             active Unity editor project is /Users/test/New Project. Strada will stay scoped to \
             the configured project; update setup if you intended to switch projects."
        )
    );
}

#[test]
fn runtime_unity_project_keeps_the_configured_project_when_multiple_active_unity_projects_are_detected()
 {
    let resolution = resolve_runtime_unity_project_path(
        "/Users/test/Configured",
        &deps(vec![
            editor("/Users/test/One", "-flag"),
            editor("/Users/test/Two", "-flag"),
        ]),
    );
    assert_eq!(resolution.source, "configured");
    assert_eq!(resolution.effective_project_path, "/Users/test/Configured");
    assert_eq!(
        resolution.notice.as_deref(),
        Some(
            "Configured UNITY_PROJECT_PATH points to /Users/test/Configured, but active Unity \
             editors were detected for /Users/test/One, /Users/test/Two. Strada kept the \
             configured project because the active editor selection is ambiguous."
        )
    );
}
