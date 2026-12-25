//! `tasks/publication.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use common::*;
use hashlink::LinkedHashSet;
use sb_workspace::tasks::publication::*;

fn paths(list: &[&str]) -> Option<Vec<String>> {
    Some(list.iter().map(|&s| s.to_owned()).collect())
}

fn commit(written: &[&str], conflicts: &[&str], quarantined: f64) -> LeaseCommitResult {
    LeaseCommitResult {
        written: paths(written),
        conflicts: paths(conflicts),
        removed: None,
        failed: None,
        quarantined: Some(quarantined),
    }
}

fn judge(result: &LeaseCommitResult) -> PublicationVerdict {
    judge_publication(result, None).unwrap()
}

fn has(text: &Option<String>, part: &str) -> bool {
    text.as_deref().unwrap().contains(part)
}

#[test]
fn calls_a_partial_publication_a_loss_and_names_what_did_not_land() {
    let v = judge(&commit(&["Assets/Other.cs"], &["Assets/Rules.cs"], 1.0));
    assert!(has(&v.loss, "Assets/Rules.cs"));
    assert!(has(&v.loss, "did not reach the project"));
    assert!(has(&v.loss, "1 other file(s) did publish"));
    assert_eq!(v.note, None);
}

#[test]
fn still_calls_a_total_conflict_an_unpreserved_one_and_a_failed_write_losses() {
    assert!(has(&judge(&commit(&[], &["A.cs"], 1.0)).loss, "A.cs"));
    assert!(has(
        &judge(&commit(&["B.cs"], &["A.cs"], 0.0)).loss,
        "ONLY in the workspace"
    ));
    let mut failed = commit(&["B.cs"], &[], 0.0);
    failed.failed = paths(&["A.cs"]);
    assert!(has(&judge(&failed).loss, "could not be written"));
    let mut both = commit(&[], &["A.cs"], 0.0);
    both.written = None;
    both.failed = paths(&["C.cs"]);
    assert!(has(&judge(&both).loss, "could not be written"));
}

#[test]
fn is_silent_about_a_clean_publication_and_only_notes_a_declined_deletion() {
    let empty = PublicationVerdict {
        loss: None,
        note: None,
    };
    let clean = LeaseCommitResult {
        written: paths(&["A.cs"]),
        conflicts: paths(&[]),
        removed: paths(&[]),
        failed: paths(&[]),
        quarantined: None,
    };
    assert_eq!(judge(&clean), empty);
    let mut removed = clean.clone();
    removed.removed = paths(&["Old.cs"]);
    let declined = judge(&removed);
    assert_eq!(declined.loss, None);
    assert!(has(&declined.note, "Old.cs"));
    let nothing = LeaseCommitResult {
        written: None,
        conflicts: None,
        removed: None,
        failed: None,
        quarantined: None,
    };
    assert_eq!(judge(&nothing), empty);
}

#[test]
fn a_conflict_on_generated_output_is_disclosed_and_the_publication_stands() {
    let written: Vec<String> = (0..12)
        .map(|i| format!("Assets/Scripts/File{i}.cs"))
        .collect();
    let mut result = commit(
        &[],
        &["Build/LedgerHost/obj/Ledger.Host.csproj.nuget.dgspec.json"],
        1.0,
    );
    result.written = Some(written);
    let v = judge(&result);
    assert_eq!(v.loss, None);
    assert!(has(&v.note, "the project writes these for itself"));
    assert!(has(&v.note, "Ledger.Host.csproj.nuget.dgspec.json"));
}

#[test]
fn a_conflict_on_anything_the_run_authored_is_still_a_loss() {
    let v = judge(&commit(
        &["Assets/Scripts/Other.cs"],
        &[
            "Build/X/obj/Host.csproj.nuget.dgspec.json",
            "Assets/Scripts/Rules.cs",
        ],
        2.0,
    ));
    assert!(has(
        &v.loss,
        "1 file(s) the run changed did not reach the project"
    ));
    assert!(has(&v.loss, "Assets/Scripts/Rules.cs"));
    assert!(!has(&v.loss, "dgspec"));
}

#[test]
fn an_authored_assembly_info_in_the_games_own_obj_folder_is_a_loss() {
    let v = judge(&commit(
        &["Assets/Scripts/Other.cs"],
        &["Assets/obj/Ledger.Runtime.AssemblyInfo.cs"],
        1.0,
    ));
    assert_eq!(v.note, None);
    assert!(has(&v.loss, "Assets/obj/Ledger.Runtime.AssemblyInfo.cs"));
    assert!(has(&v.loss, "did not reach the project"));
}

#[test]
fn the_same_file_where_the_compiler_writes_it_is_disclosed_not_lost() {
    let mut result = commit(
        &[],
        &["Build/X/obj/Debug/net8.0/Ledger.Runtime.AssemblyInfo.cs"],
        1.0,
    );
    result.written = None;
    let v = judge(&result);
    assert_eq!(v.loss, None);
    assert!(has(&v.note, "the project writes these for itself"));
}

#[test]
fn a_generated_file_that_could_not_be_preserved_is_still_a_loss() {
    let mut result = commit(&[], &["Build/X/obj/Host.csproj.nuget.dgspec.json"], 0.0);
    result.written = None;
    assert!(has(&judge(&result).loss, "exist ONLY in the workspace"));
}

#[test]
fn a_conflict_on_the_runs_own_recording_is_disclosed() {
    let written: Vec<String> = (0..22)
        .map(|i| format!("Assets/Scripts/File{i}.cs"))
        .collect();
    let mut result = commit(&[], &["Recordings/tests/playmode-last.json"], 1.0);
    result.written = Some(written);
    let v = judge(&result);
    assert_eq!(v.loss, None);
    assert!(has(&v.note, "this run's own recordings"));
    assert!(has(&v.note, "Recordings/tests/playmode-last.json"));
}

#[test]
fn still_fails_on_authored_work_that_conflicted_beside_a_recording() {
    let v = judge(&commit(
        &["Assets/Scripts/Other.cs"],
        &[
            "Recordings/tests/playmode-last.json",
            "Assets/Scripts/Rules.cs",
        ],
        2.0,
    ));
    assert!(has(&v.loss, "Assets/Scripts/Rules.cs"));
    assert!(has(&v.loss, "1 file(s)"));
}

#[test]
fn keeps_a_hand_written_file_under_recordings_as_authored_work() {
    let mut result = commit(&[], &["Recordings/reference/art-direction.png"], 1.0);
    result.written = None;
    assert!(has(&judge(&result).loss, "art-direction.png"));
}

const FRAME: &str = "Recordings/playmode/frame_s00_00012.png";

fn capture(root: &str, dir: &str, marker: &str) {
    put(root, &format!("{dir}/frame_s00_00012.png"), "frame");
    let at = format!("{dir}/.strada-recording");
    match marker {
        "file" => drop(put(root, &at, "Written by Strada.MCP\n")),
        "dir" => mkdir(root, &at),
        "symlink" => {
            let elsewhere = put(root, "elsewhere", "x");
            link(&elsewhere, &format!("{root}/{at}"));
        }
        _ => {}
    }
}

fn owned(root: &str, conflicts: &[&str]) -> LinkedHashSet<String> {
    recorder_output_in(root, &paths(conflicts).unwrap())
}

#[test]
fn a_file_in_a_claimed_directory_is_the_runs_own_recording() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    capture(&root, "Recordings/playmode", "file");
    let found = owned(&root, &[FRAME, "Assets/Scripts/Rules.cs"]);
    assert_eq!(found.iter().collect::<Vec<_>>(), [FRAME]);
    let result = commit(&["Assets/Scripts/Other.cs"], &[FRAME], 1.0);
    let v = judge_publication(&result, Some(&found)).unwrap();
    assert_eq!(v.loss, None);
    assert!(has(&v.note, FRAME));
}

#[test]
fn is_still_lost_work_beside_authored_code_that_conflicted() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    capture(&root, "Recordings/playmode", "file");
    let conflicts = [FRAME, "Assets/Scripts/Rules.cs"];
    let mut result = commit(&[], &conflicts, 2.0);
    result.written = None;
    let v = judge_publication(&result, Some(&owned(&root, &conflicts))).unwrap();
    assert!(has(&v.loss, "Assets/Scripts/Rules.cs"));
    assert!(!has(&v.loss, "frame_s00"));
}

#[test]
fn is_lost_work_without_a_marker_of_its_own() {
    // The original's three rows: no marker, a directory named like it, a symlinked marker.
    for marker in ["none", "dir", "symlink"] {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        capture(&root, "Recordings/takes", marker);
        let found = owned(&root, &["Recordings/takes/frame_s00_00012.png"]);
        assert!(found.is_empty(), "{marker}");
    }
}

#[test]
fn needs_the_marker_in_the_files_own_directory() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    capture(&root, "Recordings/playmode", "file");
    put(&root, "Recordings/playmode/nested/notes.md", "mine");
    assert!(owned(&root, &["Recordings/playmode/nested/notes.md"]).is_empty());
}

#[test]
fn never_reads_a_marker_outside_recordings() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    capture(&root, "Assets/Art", "file");
    let found = owned(
        &root,
        &[
            "Assets/Art/frame_s00_00012.png",
            "Recordings/../Assets/Art/frame_s00_00012.png",
        ],
    );
    assert!(found.is_empty());
}
