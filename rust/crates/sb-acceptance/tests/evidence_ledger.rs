//! `evidence-ledger.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_acceptance::campaign::evidence_ledger::{
    ARTIFACT_DIGEST_VERSION, EvidenceLedger, Settled, artifact_digest, artifact_digest_async,
    artifact_manifest, describe_ledger_row,
};
use sb_acceptance::campaign::producer_evidence::{
    AskedMedium, EvidenceBinding, EvidenceDecision, EvidenceKind, EvidenceMedium, EvidenceTicket,
    ExecutionObservation, ReceiveOptions, receive_evidence, record_sha256,
};
use sb_js::JsString;
use sb_replay::TempDir;
use sb_sqlite::Db;
use sha2::{Digest, Sha256};

thread_local! {
    static RUNS: Cell<u32> = const { Cell::new(0) };
}

fn revision() -> String {
    "a".repeat(40)
}

fn ticket(change: impl FnOnce(&mut EvidenceBinding)) -> EvidenceTicket {
    let n = RUNS.get();
    RUNS.set(n + 1);
    let mut binding = EvidenceBinding {
        campaign_id: "c1".to_owned(),
        generation: 0.0,
        milestone_id: "mfinal1".to_owned(),
        attempt_id: "attempt_1".to_owned(),
        run_id: format!("{n:08x}-1111-4222-8333-444455556666"),
        kind: EvidenceKind::PlayerBuild,
        medium: AskedMedium::One(EvidenceMedium::Builder),
        revision: revision(),
        dirty: false,
        target: None,
        process_owned: None,
        owns_process: None,
        artifact_sha256: None,
    };
    change(&mut binding);
    EvidenceTicket {
        binding,
        issued_at: sb_rt::date_now(),
        requested_sessions: None,
    }
}

fn receive(t: &EvidenceTicket, bytes: Option<&JsString>) -> EvidenceDecision {
    receive_evidence(
        Some(t),
        bytes,
        &ExecutionObservation {
            completed: true,
            exit_code: Some(0.0),
            timed_out: false,
        },
        &ReceiveOptions {
            revision_now: Some(revision()),
            dirty_now: Some(false),
            ..ReceiveOptions::default()
        },
    )
}

struct Ledger {
    dir: TempDir,
    db: Db,
    ledger: EvidenceLedger,
}

fn ledger() -> Ledger {
    let dir = TempDir::new().expect("temp dir");
    let db = Db::spawn().expect("db thread");
    let ledger = EvidenceLedger::new(&db, &dir.join("ledger.db")).expect("ledger");
    Ledger { dir, db, ledger }
}

fn says(row: &sb_acceptance::campaign::evidence_ledger::LedgerRow) -> String {
    describe_ledger_row(row).to_string_lossy()
}

#[test]
fn records_a_dispatch_before_the_producer_runs_and_a_run_nobody_settled_stays_visible() {
    let mut l = ledger();
    let t = ticket(|b| b.target = Some("Android".to_owned()));
    l.ledger.issue(&t).unwrap();
    let pending = l.ledger.for_milestone("c1", "mfinal1").unwrap().remove(0);
    assert_eq!(pending.state, "pending");
    assert_eq!(pending.kind, "player-build");
    assert_eq!(pending.target.as_deref(), Some("Android"));
    assert!(says(&pending).contains("NOT SETTLED"));
    l.ledger.close().unwrap();
    l.ledger = EvidenceLedger::new(&l.db, &l.dir.join("ledger.db")).unwrap();
    assert_eq!(
        l.ledger.for_milestone("c1", "mfinal1").unwrap()[0].state,
        "pending"
    );
}

#[test]
fn keeps_the_decision_the_receiver_made_on_the_bytes_that_came_back() {
    let l = ledger();
    let t = ticket(|_| {});
    l.ledger.issue(&t).unwrap();
    let decision = receive(&t, None);
    assert!(matches!(decision, EvidenceDecision::Refused { .. }));
    assert_eq!(
        l.ledger.settle(&t.binding.run_id, None, &decision).unwrap(),
        Settled::Recorded
    );
    let row = l.ledger.for_milestone("c1", "mfinal1").unwrap().remove(0);
    assert_eq!(row.state, "refused");
    assert_eq!(row.refusal.as_deref(), Some("EVIDENCE_MISSING"));
    assert!(says(&row).contains("REFUSED (EVIDENCE_MISSING)"));
}

#[test]
fn is_idempotent_on_the_same_bytes_and_refuses_to_be_overwritten_by_different_ones() {
    let l = ledger();
    let t = ticket(|_| {});
    l.ledger.issue(&t).unwrap();
    let bytes = format!(r#"{{"schemaVersion":1,"runId":"{}"}}"#, t.binding.run_id);
    let given = JsString::from(bytes.as_str());
    let decision = receive(&t, Some(&given));
    let settle = |run: &str, bytes: &str| {
        l.ledger
            .settle(run, Some(&JsString::from(bytes)), &decision)
            .unwrap()
    };
    assert_eq!(settle(&t.binding.run_id, &bytes), Settled::Recorded);
    assert_eq!(settle(&t.binding.run_id, &bytes), Settled::Unchanged);
    assert_eq!(
        settle(&t.binding.run_id, &format!("{bytes} ")),
        Settled::Conflict
    );
    assert_eq!(
        l.ledger.for_milestone("c1", "mfinal1").unwrap()[0].record_sha256,
        Some(record_sha256(&bytes))
    );
    assert_eq!(settle("run-nobody-issued", &bytes), Settled::UnknownRun);
}

#[test]
fn keeps_each_milestones_runs_apart_oldest_first() {
    let l = ledger();
    let first = ticket(|b| {
        b.kind = EvidenceKind::Compile;
        b.medium = AskedMedium::One(EvidenceMedium::Compiler);
    });
    let mut second = ticket(|b| {
        b.kind = EvidenceKind::Playthrough;
        b.medium = AskedMedium::One(EvidenceMedium::Player);
    });
    second.issued_at = first.issued_at + 10.0;
    l.ledger.issue(&first).unwrap();
    l.ledger.issue(&second).unwrap();
    l.ledger
        .issue(&ticket(|b| b.milestone_id = "m2".to_owned()))
        .unwrap();
    let kinds = |m: &str| -> Vec<String> {
        l.ledger
            .for_milestone("c1", m)
            .unwrap()
            .into_iter()
            .map(|r| r.kind)
            .collect()
    };
    assert_eq!(kinds("mfinal1"), ["compile", "playthrough"]);
    assert_eq!(kinds("m2"), ["player-build"]);
    assert!(kinds("nothing-here").is_empty());
}

// ---------------------------------------------------------------- artifact digest

fn put(at: &str, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(Path::new(at).parent().unwrap()).unwrap();
    fs::write(at, bytes).unwrap();
}

fn digest(at: &str) -> Option<String> {
    artifact_digest(Some(at))
}

fn hex64(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| {
        sb_js::len16(v) == 64 && v.bytes().all(|b| b"0123456789abcdef".contains(&b))
    })
}

fn bundle(dir: &TempDir, name: &str, bytes: &[u8]) -> String {
    put(&dir.join(&format!("{name}/Contents/MacOS/Game")), bytes);
    dir.join(name)
}

fn by_hand(app: &str, files: &[(&str, &[u8])]) -> String {
    let mut hash = Sha256::new();
    hash.update(format!("{ARTIFACT_DIGEST_VERSION}\n"));
    hash.update(format!("{}\n", sb_js::path::basename(app)));
    for (rel, bytes) in files {
        hash.update(format!("{rel}:{}\n", bytes.len()));
        hash.update(bytes);
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn tells_two_artifacts_of_the_same_size_apart() {
    let dir = TempDir::new().unwrap();
    let a = digest(&bundle(&dir, "A.app", &[1; 26_648]));
    let b = digest(&bundle(&dir, "B.app", &[2; 26_648]));
    assert!(hex64(&a));
    assert_ne!(a, b);
}

#[test]
fn reads_a_large_artifact_in_pieces_and_without_blocking_the_event_loop_to_the_same_digest() {
    let dir = TempDir::new().unwrap();
    let game = vec![3_u8; 3 * 1024 * 1024 + 17];
    let plist: &[u8] = b"<plist/>";
    let make = |name: &str| {
        let app = bundle(&dir, name, &game);
        put(&format!("{app}/Contents/Info.plist"), plist);
        app
    };
    let streamed = make("Streamed.app");
    let nothing = dir.join("Nothing.app");
    let listed: [(&str, &[u8]); 2] = [
        ("/Contents/Info.plist", plist),
        ("/Contents/MacOS/Game", &game),
    ];
    let expected = by_hand(&streamed, &listed);
    let ticks = Rc::new(Cell::new(0));
    let counted = ticks.clone();
    let (answer, missing) = sb_rt::run(async move {
        let done = Rc::new(Cell::new(false));
        let (stop, count) = (done.clone(), counted.clone());
        let _counting = sb_rt::start(async move {
            while !stop.get() {
                sb_rt::set_immediate().await;
                count.set(count.get() + 1);
            }
        });
        let answer = artifact_digest_async(Some(&streamed), None).await;
        done.set(true);
        (answer, artifact_digest_async(Some(&nothing), None).await)
    })
    .unwrap();
    assert_eq!(answer, Some(expected));
    assert!(ticks.get() > 0);
    assert_eq!(missing, None);
    let chunked = make("Chunked.app");
    assert_eq!(digest(&chunked), Some(by_hand(&chunked, &listed)));
}

#[test]
fn a_remembered_digest_is_not_reused_once_the_bytes_change_even_at_the_same_size_and_mtime() {
    let dir = TempDir::new().unwrap();
    let app = bundle(&dir, "Same.app", &[1; 4096]);
    let exe = format!("{app}/Contents/MacOS/Game");
    let before = digest(&app);
    let ask = app.clone();
    let streamed =
        sb_rt::run(async move { artifact_digest_async(Some(&ask), None).await }).unwrap();
    assert_eq!(streamed, before);
    let mtime = fs::metadata(&exe).unwrap().modified().unwrap();
    fs::write(&exe, [2_u8; 4096]).unwrap();
    fs::File::options()
        .write(true)
        .open(&exe)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    assert_ne!(digest(&app), before);
    let ask = app.clone();
    let streamed =
        sb_rt::run(async move { artifact_digest_async(Some(&ask), None).await }).unwrap();
    assert_eq!(streamed, digest(&app));
}

#[test]
fn is_stable_for_the_same_bytes_and_absent_for_an_artifact_that_is_not_there() {
    let dir = TempDir::new().unwrap();
    let first = digest(&bundle(&dir, "C.app", &[7; 1024]));
    assert_eq!(digest(&dir.join("C.app")), first);
    assert_eq!(digest(&dir.join("Nothing.app")), None);
    assert_eq!(artifact_digest(None), None);
}

#[test]
fn names_its_scheme_so_a_digest_written_under_an_older_one_cannot_pass_as_this() {
    assert_eq!(ARTIFACT_DIGEST_VERSION, "strada-artifact-v3-layout");
}

fn player(dir: &TempDir, target: &str, level: &str) -> String {
    put(
        &dir.join(&format!("{target}/Game.x86_64")),
        "the executable",
    );
    put(&dir.join(&format!("{target}/Game_Data/level0")), level);
    put(&dir.join(&format!("{target}/UnityPlayer.so")), "runtime");
    dir.join(&format!("{target}/Game.x86_64"))
}

#[test]
fn moves_when_the_data_folder_changes_with_the_executable_untouched() {
    let dir = TempDir::new().unwrap();
    let exe = player(&dir, "linux", "level one");
    let before = digest(&exe);
    assert!(hex64(&before));
    let level = dir.join("linux/Game_Data/level0");
    put(&level, "level one, edited");
    assert_ne!(digest(&exe), before);
    put(&level, "level one");
    assert_eq!(digest(&exe), before);
    put(&dir.join("linux/UnityPlayer.so"), "a different runtime");
    assert_ne!(digest(&exe), before);
}

#[test]
fn adopts_only_a_layout_it_can_recognise() {
    let dir = TempDir::new().unwrap();
    let tool = dir.join("loose/tool");
    put(&tool, "the executable");
    let before = digest(&tool);
    put(&dir.join("loose/notes.txt"), "unrelated");
    assert_eq!(digest(&tool), before);
    assert_ne!(before, digest(&player(&dir, "linux2", "level one")));
}

#[test]
fn tells_two_players_shipped_side_by_side_apart() {
    let dir = TempDir::new().unwrap();
    put(&dir.join("both/Game.x86_64"), "one");
    put(&dir.join("both/Other.x86_64"), "two");
    put(&dir.join("both/Game_Data/level0"), "shared");
    assert_ne!(
        digest(&dir.join("both/Game.x86_64")),
        digest(&dir.join("both/Other.x86_64"))
    );
}

// ---------------------------------------------------------------- build manifest

const MANIFEST: &str = ".strada-artifact.json";

struct Build {
    dir: TempDir,
    exe: String,
}

impl Build {
    /// A player with the manifest its producer writes beside it.
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let exe = dir.join("linux/Game.x86_64");
        put(&exe, "the executable");
        put(&dir.join("linux/Game_Data/level0"), "level one");
        let build = Self { dir, exe };
        build.manifest(&["Game.x86_64", "Game_Data/level0"]);
        build
    }

    fn at(&self, rel: &str) -> String {
        self.dir.join(rel)
    }

    fn put(&self, rel: &str, body: &str) {
        put(&self.at(rel), body);
    }

    fn manifest(&self, files: &[&str]) {
        write_manifest(&self.exe, files);
    }

    fn listed(&self) -> Option<Vec<String>> {
        listed(&self.exe)
    }

    fn digest(&self) -> Option<String> {
        digest(&self.exe)
    }
}

fn write_manifest(artifact: &str, files: &[&str]) {
    let list: Vec<String> = files
        .iter()
        .map(|f| format!("\"{}\"", f.replace('\\', "\\\\")))
        .collect();
    put(
        &format!("{artifact}{MANIFEST}"),
        format!(
            r#"{{"version":"strada-manifest-v1","files":[{}]}}"#,
            list.join(",")
        ),
    );
}

fn listed(artifact: &str) -> Option<Vec<String>> {
    artifact_manifest(artifact).map(|m| m.files.iter().map(|f| f.to_string_lossy()).collect())
}

#[test]
fn measures_the_listed_files_and_ignores_runtime_output_beside_them() {
    let b = Build::new();
    let built = b.digest();
    assert!(hex64(&built));
    b.put("linux/player.log", "started\n");
    assert_eq!(b.digest(), built);
    b.put("linux/Game_Data/level0", "level one, edited");
    assert_ne!(b.digest(), built);
}

#[test]
fn a_manifest_that_leaves_the_game_out_is_not_adopted_the_executables_bytes_stay_in_the_identity() {
    let b = Build::new();
    b.put("linux/readme.txt", "read me");
    b.manifest(&["readme.txt"]);
    assert_eq!(b.listed(), None);
    let before = b.digest();
    assert!(hex64(&before));
    b.put("linux/Game.x86_64", "THE EXECUTABLE");
    assert_ne!(b.digest(), before);
}

#[test]
fn a_manifest_lists_the_whole_game_beside_a_player_or_it_is_not_adopted() {
    let b = Build::new();
    b.put("linux/Game_Data/level1", "level two");
    b.put("linux/UnityPlayer.so", "the runtime");
    b.put("linux/MonoBleedingEdge/etc/config", "mono");
    let whole = [
        "Game.x86_64",
        "Game_Data/level0",
        "Game_Data/level1",
        "UnityPlayer.so",
        "MonoBleedingEdge/etc/config",
    ];
    for omitted in whole {
        let rest: Vec<&str> = whole.iter().copied().filter(|f| *f != omitted).collect();
        b.manifest(&rest);
        assert_eq!(b.listed(), None, "without {omitted}");
    }
    b.manifest(&whole);
    assert_eq!(b.listed().as_deref(), Some(&whole.map(str::to_owned)[..]));
    let adopted = b.digest();
    assert!(hex64(&adopted));
    b.put("linux/player.log", "started\n");
    assert_eq!(b.digest(), adopted);
    b.put("linux/Game_Data/level1", "LEVEL TWO");
    let data_changed = b.digest();
    assert_ne!(data_changed, adopted);
    b.put("linux/UnityPlayer.so", "THE RUNTIME");
    assert_ne!(b.digest(), data_changed);
    let windows = whole.map(|f| f.replace('/', "\\"));
    b.manifest(&windows.each_ref().map(String::as_str));
    assert_eq!(b.listed().as_deref(), Some(&whole.map(str::to_owned)[..]));
}

#[test]
fn native_plugins_beside_a_player_are_runtime_too_and_a_data_folder_in_any_case_is_the_data_folder()
{
    let b = Build::new();
    b.put("linux/Plugins/native.so", "native code");
    b.manifest(&["Game.x86_64", "Game_Data/level0"]);
    assert_eq!(b.listed(), None);
    b.manifest(&["Game.x86_64", "Game_Data/level0", "Plugins/native.so"]);
    let adopted = b.digest();
    assert!(hex64(&adopted));
    b.put("linux/Plugins/native.so", "NATIVE CODE");
    assert_ne!(b.digest(), adopted);
    let odd = b.at("odd/Game.x86_64");
    b.put("odd/Game.x86_64", "the executable");
    b.put("odd/Game_data/level0", "level one");
    write_manifest(&odd, &["Game.x86_64"]);
    assert_eq!(listed(&odd), None);
    let walked = digest(&odd);
    b.put("odd/Game_data/level0", "LEVEL ONE");
    assert_ne!(digest(&odd), walked);
}

fn link_out(b: &Build) {
    b.put("elsewhere/other.bin", "other build");
    std::os::unix::fs::symlink(b.at("elsewhere/other.bin"), b.at("linux/escape.bin")).unwrap();
}

#[test]
fn a_declared_file_that_is_missing_means_no_digest_whatever_its_position_in_the_list() {
    let b = Build::new();
    link_out(&b);
    b.manifest(&["escape.bin", "missing.bin"]);
    assert_eq!(b.digest(), None);
    b.manifest(&["missing.bin", "escape.bin"]);
    assert_eq!(b.digest(), None);
}

#[test]
fn membership_is_by_resolved_identity_a_case_twin_does_not_stand_in_for_the_executable() {
    let b = Build::new();
    b.put("twins/Game_Data/level0", "level one");
    b.put("twins/Game.x86_64", "the executable");
    b.put("twins/game.x86_64", "a decoy twin");
    let exe = b.at("twins/Game.x86_64");
    // One file under two spellings on a file system that folds case.
    if fs::read_to_string(&exe).unwrap() == "the executable" {
        write_manifest(&exe, &["game.x86_64", "Game_Data/level0"]);
        assert_eq!(listed(&exe), None);
    } else {
        write_manifest(&exe, &["game.x86_64", "game_data/level0"]);
        assert!(listed(&exe).is_some());
    }
}

#[test]
fn an_android_player_is_its_apk_with_the_expansion_file_beside_it() {
    let dir = TempDir::new().unwrap();
    let apk = dir.join("android/Game.apk");
    put(&apk, "the apk");
    put(&dir.join("android/Game.main.obb"), "the data");
    put(&dir.join("android/Game2.main.obb"), "another game's data");
    let walked = digest(&apk);
    assert!(hex64(&walked));
    put(&dir.join("android/Game.main.obb"), "THE DATA");
    let changed = digest(&apk);
    assert_ne!(changed, walked);
    put(&dir.join("android/Game2.main.obb"), "ANOTHER GAME'S DATA");
    assert_eq!(digest(&apk), changed);
    write_manifest(&apk, &["Game.apk"]);
    assert_eq!(listed(&apk), None);
    write_manifest(&apk, &["Game.apk", "Game.main.obb"]);
    assert_eq!(
        listed(&apk).unwrap(),
        ["Game.apk".to_owned(), "Game.main.obb".to_owned()]
    );
}

#[test]
fn nothing_outside_the_layout_a_symlink_to_another_build_refuses_the_manifest() {
    let b = Build::new();
    link_out(&b);
    b.manifest(&["Game.x86_64", "Game_Data/level0", "escape.bin"]);
    assert_eq!(b.listed(), None);
    assert!(hex64(&b.digest()));
}

#[test]
fn a_declared_file_the_tree_does_not_have_means_no_digest_not_a_walk_of_what_is_left() {
    let b = Build::new();
    b.manifest(&["Game.x86_64", "missing.bin"]);
    assert_eq!(b.digest(), None);
}

#[test]
fn a_bundles_manifest_lists_the_bundle_in_full_a_decoy_beside_the_binary_is_not_the_binary() {
    let dir = TempDir::new().unwrap();
    let app = dir.join("mac/Game.app");
    put(&format!("{app}/Contents/MacOS/Game"), "mach-o");
    put(&format!("{app}/Contents/MacOS/readme.txt"), "decoy");
    put(&format!("{app}/Contents/Info.plist"), "<plist/>");
    put(
        &format!("{app}/Contents/Resources/Data/level0"),
        "level one",
    );
    let full = [
        "Game.app/Contents/Info.plist",
        "Game.app/Contents/MacOS/Game",
        "Game.app/Contents/MacOS/readme.txt",
        "Game.app/Contents/Resources/Data/level0",
    ];
    let without: Vec<&str> = full
        .iter()
        .copied()
        .filter(|f| !f.ends_with("/Game"))
        .collect();
    write_manifest(&app, &without);
    assert_eq!(listed(&app), None);
    write_manifest(&app, &full);
    assert_eq!(listed(&app).unwrap(), full.map(str::to_owned));
    let adopted = digest(&app);
    assert!(hex64(&adopted));
    put(&dir.join("mac/Player.log"), "ran");
    assert_eq!(digest(&app), adopted);
    put(&format!("{app}/Contents/MacOS/Game"), "MACH-O");
    assert_ne!(digest(&app), adopted);
}

#[test]
fn a_webgl_player_is_index_html_with_its_build_folder() {
    let dir = TempDir::new().unwrap();
    let web = dir.join("web");
    let page = dir.join("web/index.html");
    put(&page, "<html/>");
    put(&dir.join("web/Build/game.wasm"), "wasm bytes");
    let walked = digest(&page);
    assert!(hex64(&walked));
    put(&dir.join("web/Build/game.wasm"), "WASM BYTES");
    assert_ne!(digest(&page), walked);
    write_manifest(&page, &["index.html"]);
    assert_eq!(listed(&page), None);
    write_manifest(&page, &["index.html", "Build/game.wasm"]);
    assert_eq!(
        listed(&page).unwrap(),
        ["index.html".to_owned(), "Build/game.wasm".to_owned()]
    );
    write_manifest(&web, &["web/index.html"]);
    assert_eq!(listed(&web), None);
}

#[test]
fn a_reformatted_manifest_is_the_same_artifact_and_a_dropped_file_is_not() {
    let b = Build::new();
    let built = b.digest();
    put(
        &format!("{}{MANIFEST}", b.exe),
        r#"{"version":"strada-manifest-v1","files":["Game_Data/level0","Game.x86_64"],"note":"reordered"}"#,
    );
    assert_eq!(b.digest(), built);
}

#[test]
fn a_manifest_that_drops_a_file_is_a_different_manifest() {
    let b = Build::new();
    let built = b.digest();
    b.manifest(&["Game.x86_64"]);
    assert_ne!(b.digest(), built);
}

#[test]
fn a_manifest_it_cannot_use_is_no_manifest_the_layout_answers_instead() {
    let b = Build::new();
    for bad in [
        "{not json",
        r#"{"version":"strada-manifest-v1","files":["../x"]}"#,
        r#"{"version":"strada-manifest-v0","files":["Game.x86_64"]}"#,
        r#"{"files":["Game.x86_64"]}"#,
        r#"{"version":"strada-manifest-v1","files":[]}"#,
        r#"{"version":"strada-manifest-v1","files":"Game.x86_64"}"#,
    ] {
        put(&format!("{}{MANIFEST}", b.exe), bad);
        let from_layout = b.digest();
        assert!(hex64(&from_layout));
        b.put(
            "linux/player.log",
            &format!("started {}\n", sb_js::len16(bad)),
        );
        assert_ne!(b.digest(), from_layout);
    }
}

#[test]
fn a_file_the_manifest_names_and_the_tree_does_not_have_has_no_digest() {
    let b = Build::new();
    b.manifest(&["Game.x86_64", "Game_Data/absent"]);
    assert_eq!(b.digest(), None);
}

#[test]
fn a_data_folder_nested_as_deep_as_a_path_allows_is_walked_to_the_bottom() {
    let dir = TempDir::new().unwrap();
    let exe = player(&dir, "deep", "level one");
    // A path is 1024 bytes on macOS and 4096 on Linux.
    let levels = if cfg!(target_os = "macos") { 300 } else { 1900 };
    let mut at = dir.join("deep/Game_Data");
    let mut made = Vec::new();
    for _ in 0..levels {
        at.push_str("/a");
        fs::create_dir(&at).unwrap();
        made.push(at.clone());
    }
    put(&format!("{at}/f"), "bottom");
    let walked = digest(&exe);
    assert!(hex64(&walked));
    let ask = exe.clone();
    let streamed =
        sb_rt::run(async move { artifact_digest_async(Some(&ask), None).await }).unwrap();
    assert_eq!(streamed, walked);
    write_manifest(&exe, &["Game.x86_64"]);
    assert_eq!(listed(&exe), None);
    // Bottom up: removing the tree at once holds a descriptor a level.
    fs::remove_file(format!("{at}/f")).unwrap();
    for folder in made.iter().rev() {
        fs::remove_dir(folder).unwrap();
    }
}
