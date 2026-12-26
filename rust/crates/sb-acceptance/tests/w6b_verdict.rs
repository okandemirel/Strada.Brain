//! `src/campaign/playthrough-verdict.test.ts`.

#![allow(clippy::unwrap_used)]

mod w6b;

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sb_acceptance::campaign::file_freshness::FILE_MTIME_TOLERANCE_MS;
use sb_acceptance::campaign::gdd_claims::{OutcomeRule, finished_session_indices};
use sb_acceptance::campaign::playthrough_scenarios::*;
use sb_acceptance::campaign::playthrough_verdict::*;
use sb_acceptance::campaign::types::PlaythroughSession;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sha2::{Digest, Sha256};
use w6b::*;

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as f64
}

fn iso(ms: f64) -> String {
    sb_js::date::to_iso_string(ms).unwrap()
}

struct Project {
    _dir: TempDir,
    root: PathBuf,
}

fn project() -> Project {
    let dir = TempDir::new().unwrap();
    let root = PathBuf::from(dir.path()).join("project");
    fs::create_dir_all(&root).unwrap();
    Project { _dir: dir, root }
}

/// The verdict a live run leaves, with `patch` in place of the properties it names.
fn verdict(patch: &str) -> Value {
    let base = format!(
        r#"{{"ok":true,"reasons":[],"record":{{"scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"Won"}},"frames":{{"count":5,"flat":0,"maxMotionShare":0.31}},"measuredAt":"{}"}}"#,
        iso(now())
    );
    merged(&json::parse(&base).unwrap(), patch)
}

fn merged(base: &Value, patch: &str) -> Value {
    let Value::Object(base) = base else {
        panic!("an object")
    };
    let mut out: sb_js::json::Object = base.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let patch = json::parse(patch).unwrap();
    let Value::Object(patch) = &patch else {
        panic!("an object")
    };
    for (k, v) in patch.iter() {
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

/// `{ ...ok, ...top, record: { ...ok.record, ...record } }`.
fn played(top: &str, record: &str) -> Value {
    let base = verdict(top);
    let record = merged(at(&base, "record"), record);
    let text = json::stringify(&record).unwrap();
    merged(&base, &format!(r#"{{"record":{text}}}"#))
}

const SAVE_ARTIFACT: &str = "Recordings/playthrough/save-slot-1.json";
const SAVE_BYTES: &str = r#"{"level":3,"coins":12}"#;

fn save_sha() -> String {
    Sha256::digest(SAVE_BYTES.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Project {
    fn dir(&self) -> PathBuf {
        let dir = self.root.join("Recordings/playthrough");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_text(&self, content: &str) -> PathBuf {
        self.dir();
        let path = self.root.join(PLAYTHROUGH_VERDICT_REL);
        fs::write(&path, content).unwrap();
        path
    }

    fn write(&self, content: &Value) -> PathBuf {
        self.write_text(&json::stringify(content).unwrap())
    }

    fn frames(&self, count: usize) {
        for i in 0..count {
            fs::write(self.dir().join(format!("frame_{i:05}.png")), "png").unwrap();
        }
    }

    fn save(&self) {
        self.dir();
        fs::write(self.root.join(SAVE_ARTIFACT), SAVE_BYTES).unwrap();
    }

    fn read_at(&self, since: f64, rel: &str, expect: Option<&str>) -> ScenarioPlaythroughEvidence {
        read_playthrough_verdict(&self.root.to_string_lossy(), since, rel, expect, now())
    }

    fn read(&self, since: f64) -> ScenarioPlaythroughEvidence {
        self.read_at(since, PLAYTHROUGH_VERDICT_REL, None)
    }
}

fn set_mtime(path: &PathBuf, ms: f64) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_millis(ms as u64))
        .unwrap();
}

fn row<'a>(e: &'a ScenarioPlaythroughEvidence, id: &str) -> &'a PlaythroughScenarioResult {
    e.scenarios
        .as_ref()
        .unwrap()
        .iter()
        .find(|r| r.id.as_str() == id)
        .unwrap()
}

fn status<'a>(e: &'a ScenarioPlaythroughEvidence, id: &str) -> &'a str {
    row(e, id).status.as_str()
}

fn said(e: &ScenarioPlaythroughEvidence) -> String {
    describe_playthrough(Some(e)).to_string_lossy()
}

fn directive(e: &ScenarioPlaythroughEvidence) -> String {
    playthrough_directive(Some(e)).to_string_lossy()
}

fn evidence(text: &str) -> ScenarioPlaythroughEvidence {
    verdict_evidence(&json::parse(text).unwrap())
}

fn json_of(e: &ScenarioPlaythroughEvidence) -> String {
    json::stringify(&evidence_out(e)).unwrap()
}

fn reasons(e: &ScenarioPlaythroughEvidence) -> Vec<String> {
    e.reasons
        .as_ref()
        .unwrap()
        .iter()
        .map(|r| r.to_string_lossy())
        .collect()
}

fn ok_of(e: &ScenarioPlaythroughEvidence) -> (bool, Option<bool>) {
    (e.found, e.ok)
}

fn texts(value: Option<&JsString>) -> Option<String> {
    value.map(JsString::to_string_lossy)
}

const WIN: &str = r#"{"id":"win","startAccepted":true,"reached":true,"reachedOutcome":true,"outcome":"Won","actions":2,"frames":{"before":0,"after":1}}"#;
const TWO_FRAMES: &str = r#"{"frames":{"count":2,"flat":0,"maxMotionShare":0.3}}"#;

fn scenarios(top: &str, rows: &[String]) -> Value {
    played(top, &format!(r#"{{"scenarios":[{}]}}"#, rows.join(",")))
}

fn save_row(artifact: &str) -> String {
    let sha = save_sha();
    let artifact = json::stringify(&Value::from(artifact)).unwrap();
    format!(
        r#"{{"id":"save-load","startAccepted":true,"reached":true,"actions":2,"frames":{{"before":0,"after":1}},"saveCompleted":true,"loadCompleted":true,"artifact":{artifact},"saveId":"x","loadedSaveId":"x","savedStateHash":"{sha}","loadedStateHash":"{sha}"}}"#
    )
}

// ---- scenario verdict integration ------------------------------------------------------------------

#[test]
fn carries_scenarios_through_the_reader() {
    let p = project();
    let rows = [
        "null".to_owned(),
        r#"{"id":{"toString":null}}"#.to_owned(),
        WIN.to_owned(),
        r#"{"id":"save-load","actions":0.5,"frames":{"after":"1"},"reason":{"toString":null}}"#
            .to_owned(),
    ];
    p.write(&scenarios("{}", &rows));
    p.frames(5);
    let read = p.read(0.0);
    let win = row(&read, "win");
    assert_eq!(win.status.as_str(), "reached");
    let e = win.evidence.as_ref().unwrap();
    assert_eq!(e.actions, Some(2.0));
    let frames = e.frames.unwrap();
    assert_eq!((frames.before, frames.after), (Some(0.0), Some(1.0)));
    let save = row(&read, "save-load");
    assert_eq!(save.status.as_str(), "not-reached");
    let e = save.evidence.as_ref().unwrap();
    let frames = e.frames.unwrap();
    assert_eq!((frames.before, frames.after), (None, None));
    assert_eq!(e.actions, None);
    assert!(e.reason.is_none());
    p.write(&played(
        r#"{"runId":"other"}"#,
        r#"{"scenarios":[{"id":"win"}]}"#,
    ));
    let other = p.read_at(0.0, PLAYTHROUGH_VERDICT_REL, Some("this-attempt"));
    assert_eq!(json_of(&other), r#"{"found":false,"stale":true}"#);
}

#[test]
fn old_files_report_scenarios_not_measured() {
    let p = project();
    p.write(&verdict("{}"));
    let read = p.read(0.0);
    assert_eq!(ok_of(&read), (true, Some(true)));
    assert_eq!(read.actions, Some(12.0));
    assert_eq!(texts(read.outcome.as_ref()).as_deref(), Some("Won"));
    let statuses: Vec<_> = read
        .scenarios
        .as_ref()
        .unwrap()
        .iter()
        .map(|r| r.status.as_str())
        .collect();
    assert_eq!(statuses, ["not-measured"; 5]);
    assert!(said(&read).contains("scenarios not measured"));
    assert!(directive(&read).contains("scenarios not measured"));
    p.write(&verdict(r#"{"ok":false,"reasons":["flat frames"]}"#));
    let read = p.read(0.0);
    assert_eq!(read.ok, Some(false));
    assert_eq!(reasons(&read), ["flat frames"]);
}

#[test]
fn gate_output_has_a_line_for_each_scenario() {
    let p = project();
    let rows = [
        WIN.to_owned(),
        r#"{"id":"save-load","startAccepted":false,"reason":"no save driver"}"#.to_owned(),
        r#"{"id":"lose","startAccepted":true,"reached":false}"#.to_owned(),
    ];
    p.write(&scenarios("{}", &rows));
    p.frames(5);
    let read = p.read(0.0);
    for output in [said(&read), directive(&read)] {
        let lines = output
            .split('\n')
            .filter(|l| l.starts_with("scenario "))
            .count();
        assert_eq!(lines, 5);
        assert!(output.contains("scenario win: REACHED — win shown; frames #0 → #1"));
        assert!(output.contains("scenario save-load: REFUSED — save/load; no save driver"));
        assert!(output.contains("scenario menu-to-game: not measured — menu → game"));
        assert!(output.contains("scenario lose: NOT REACHED — lose"));
        assert!(output.contains("scenario scene-transition: not measured — scene transition"));
    }
    assert!(said(&evidence(r#"{"found":false}"#)).contains("scenario win: not measured"));
}

// ---- a verdict is evidence, not a claim ------------------------------------------------------------

#[test]
fn reports_the_sha_of_the_bytes_it_parsed() {
    let p = project();
    let bytes = format!(
        r#"{{"ok":true,"reasons":[],"record":{{"actions":3,"outcome":"Won"}},"frames":{{"count":4}},"measuredAt":"{}"}}"#,
        iso(now())
    );
    p.write_text(&bytes);
    let read = p.read(0.0);
    assert!(read.found);
    let sha: String = Sha256::digest(bytes.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(read.bytes_sha256.as_deref(), Some(sha.as_str()));
}

#[test]
fn ok_without_play_behind_it_is_not_ok() {
    let p = project();
    let read = |text: &str| {
        p.write_text(text);
        p.read(0.0)
    };
    let no_play = read(
        r#"{"ok":true,"reasons":[],"record":{"scene":"Entry","session":1,"actions":0,"outcome":"None"},"frames":{"count":5}}"#,
    );
    assert_eq!(ok_of(&no_play), (true, Some(false)));
    assert!(reasons(&no_play).join(" ").contains("took no action"));
    let refused = read(
        r#"{"ok":true,"reasons":[],"record":{"scene":"Entry","session":1,"actions":0,"outcome":"Refused","startAccepted":false},"frames":{"count":3}}"#,
    );
    assert_eq!(ok_of(&refused), (true, Some(false)));
    let endless = read(
        r#"{"ok":true,"reasons":[],"record":{"scene":"Endless","session":1,"actions":240,"outcome":"None"},"frames":{"count":30}}"#,
    );
    assert_eq!(ok_of(&endless), (true, Some(true)));
    let fractional = read(
        r#"{"ok":true,"reasons":[],"record":{"scene":"Entry","session":1,"actions":0.5,"outcome":"Won"},"frames":{"count":0.5}}"#,
    );
    assert_eq!(ok_of(&fractional), (true, Some(false)));
    let no_frames = read(
        r#"{"ok":true,"reasons":[],"record":{"scene":"Entry","session":1,"actions":12,"outcome":"Won"},"frames":{"count":0}}"#,
    );
    assert_eq!(ok_of(&no_frames), (true, Some(false)));
    assert!(
        reasons(&no_frames)
            .join(" ")
            .contains("records no captured frame")
    );
    let bare = read(r#"{"ok":true,"reasons":[]}"#);
    assert_eq!(ok_of(&bare), (true, Some(false)));
    p.write(&verdict("{}"));
    let good = p.read(0.0);
    assert_eq!(ok_of(&good), (true, Some(true)));
    assert_eq!(texts(good.outcome.as_ref()).as_deref(), Some("Won"));
}

#[test]
fn a_hair_before_the_sprint_is_fresh_and_an_earlier_one_stale() {
    let p = project();
    let path = p.write(&verdict("{}"));
    let t = now();
    set_mtime(&path, t - 1.0);
    assert_eq!(ok_of(&p.read(t)), (true, Some(true)));
    let late = p.read(t + FILE_MTIME_TOLERANCE_MS + 10.0);
    assert_eq!((late.found, late.stale), (false, Some(true)));
}

#[test]
fn one_kernel_tick_before_the_sprint_is_fresh() {
    let p = project();
    let path = p.write(&verdict("{}"));
    let t = now();
    set_mtime(&path, t - 10.0);
    assert_eq!(ok_of(&p.read(t)), (true, Some(true)));
}

// ---- the verdict the campaign reads back -----------------------------------------------------------

#[test]
fn absent_stale_and_unreadable_are_three_facts() {
    let p = project();
    assert_eq!(json_of(&p.read(0.0)), r#"{"found":false}"#);
    let path = p.write(&verdict("{}"));
    set_mtime(&path, now() - 3_600_000.0);
    let stale = p.read(now() - 60_000.0);
    assert_eq!((stale.found, stale.stale), (false, Some(true)));
    let path = p.write_text("{not json");
    set_mtime(&path, now());
    let bad = p.read(0.0);
    assert_eq!((bad.found, bad.unreadable), (false, Some(true)));
}

#[test]
fn a_fresh_ok_verdict_carries_the_play() {
    let p = project();
    p.write(&verdict("{}"));
    let e = p.read(now() - 60_000.0);
    assert_eq!(ok_of(&e), (true, Some(true)));
    assert_eq!(texts(e.scene.as_ref()).as_deref(), Some("Entry"));
    assert_eq!(e.session, Some(1.0));
    assert_eq!(texts(e.outcome.as_ref()).as_deref(), Some("Won"));
    assert_eq!(e.actions, Some(12.0));
    assert_eq!(e.auto_started, Some(false));
    let frames = e.frames.as_ref().unwrap();
    assert_eq!(
        (frames.count, frames.flat, frames.max_motion_share),
        (5.0, 0.0, 0.31)
    );
    assert_eq!(
        said(&e),
        "play-through OK in Entry: session 1 played to Won in 12 actions; 5 frames, 0 flat, max motion 31.0%; the game does NOT start play by itself after boot (the driver's StartSession was called); no session catalog (level count not measurable)\n\
         scenarios not measured\nscenario menu-to-game: not measured — menu → game\nscenario win: not measured — win\n\
         scenario lose: not measured — lose\nscenario save-load: not measured — save/load\nscenario scene-transition: not measured — scene transition"
    );
    p.write(&played(
        "{}",
        r#"{"sessionCount":12,"sessions":[
          {"index":1,"startAccepted":true,"actions":12,"outcome":"Won","reachedOutcome":true,"seconds":8.5,"identityVerified":true,"requestedIndex":1,"observedIndex":1},
          {"index":2,"startAccepted":true,"actions":60,"outcome":"None","reachedOutcome":false,"seconds":45},
          {"index":3,"startAccepted":false,"actions":0,"outcome":"None","reachedOutcome":false,"seconds":0}]}"#,
    ));
    let many = p.read(0.0);
    assert_eq!(many.session_count, Some(12.0));
    let sessions = canon(&evidence_out(&many));
    assert_eq!(
        json::stringify(at(&sessions, "sessions")).unwrap(),
        concat!(
            r#"[{"actions":12,"identityVerified":true,"index":1,"observedIndex":1,"outcome":"Won","reachedOutcome":true,"requestedIndex":1,"seconds":8.5},"#,
            r#"{"actions":60,"index":2,"outcome":"None","reachedOutcome":false,"seconds":45},"#,
            r#"{"actions":0,"index":3,"outcome":"Refused","reachedOutcome":false,"seconds":0}]"#
        )
    );
    assert!(said(&many).contains("; played 3: #1 Won in 12, #2 None in 60, #3 Refused in 0;"));
    assert!(said(&many).contains("; catalog 12 session(s)\n"));
}

#[test]
fn the_built_players_verdict_has_its_own_path() {
    let p = project();
    fs::create_dir_all(p.root.join("Recordings/player-playthrough")).unwrap();
    let body = verdict(
        r#"{"perf":{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":600,"avgFps":60,"worstFrameMs":40}}"#,
    );
    fs::write(
        p.root.join(PLAYER_PLAYTHROUGH_VERDICT_REL),
        json::stringify(&body).unwrap(),
    )
    .unwrap();
    assert_eq!(json_of(&p.read(0.0)), r#"{"found":false}"#);
    let e = p.read_at(0.0, PLAYER_PLAYTHROUGH_VERDICT_REL, None);
    assert!(e.found);
    assert!(said(&e).contains("timing (built player, real rendering): boot 1.1 s, 60.0 fps average over 600 frames, worst frame 40 ms"));
}

#[test]
fn the_runtime_dump_rides_along() {
    let p = project();
    p.write(&played(
        "{}",
        r#"{"runtime":{"renderers":3,"worldRenderers":2,"spriteRenderers":2,"meshRenderers":0,"canvases":1,"particleSystems":0,"audioSources":1,"audioPlaying":0,"sprites":["ui_panel"],"meshes":[],"primitiveMeshes":0}}"#,
    ));
    let read = evidence_out(&p.read(0.0));
    assert_eq!(
        json::stringify(at(&read, "runtime")).unwrap(),
        r#"{"renderers":3,"worldRenderers":2,"spriteRenderers":2,"meshRenderers":0,"canvases":1,"particleSystems":0,"audioSources":1,"audioPlaying":0,"sprites":["ui_panel"],"meshes":[],"primitiveMeshes":0}"#
    );
    p.write(&verdict("{}"));
    assert!(p.read(0.0).runtime.is_none());
}

#[test]
fn timing_is_named_by_its_medium_or_absent() {
    let p = project();
    p.write(&verdict(
        r#"{"perf":{"medium":"editor-playmode-batch","bootSeconds":2.4,"playSeconds":41.2,"playFrames":1030,"avgFps":25.0,"worstFrameMs":180.2}}"#,
    ));
    let e = p.read(0.0);
    let read = evidence_out(&e);
    assert_eq!(
        json::stringify(at(&read, "perf")).unwrap(),
        r#"{"medium":"editor-playmode-batch","bootSeconds":2.4,"playSeconds":41.2,"playFrames":1030,"avgFps":25,"worstFrameMs":180.2}"#
    );
    assert!(said(&e).contains("; timing (editor play mode, batch — not the shipped player): boot 2.4 s, 25.0 fps average over 1030 frames, worst frame 180 ms"));
    p.write(&verdict("{}"));
    assert!(p.read(0.0).perf.is_none());
    assert!(!said(&p.read(0.0)).contains("timing"));
}

#[test]
fn a_failed_verdict_names_its_reasons() {
    let p = project();
    p.write(&verdict(
        r#"{"ok":false,"reasons":["session 1 never ended after 60 actions (phases seen: Playing)","every frame is flat (one colour): nothing visible was drawn"]}"#,
    ));
    let e = p.read(0.0);
    assert_eq!(e.ok, Some(false));
    let text = said(&e);
    assert!(text.starts_with("play-through FAILED in Entry: session 1 never ended"));
    assert!(text.contains("; every frame is flat"));
    let d = directive(&e);
    assert!(
        d.starts_with("PLAY-THROUGH REQUIRED: the last play-through FAILED: session 1 never ended")
    );
    assert!(d.contains("Strada.Core.Play.IPlaythroughDriver"));
    assert!(d.contains("Run unity_playthrough"));
}

#[test]
fn a_game_with_no_driver_is_unplayable() {
    let p = project();
    let missing = "the game registers no Strada.Core.Play.IPlaythroughDriver — it cannot be played by the framework";
    p.write(&verdict(&format!(
        r#"{{"ok":false,"reasons":["{missing}"],"record":{{"scene":"Entry","session":1,"autoStarted":false,"actions":0,"missing":"{missing}"}}}}"#
    )));
    let e = p.read(0.0);
    assert!(
        texts(e.missing.as_ref())
            .unwrap()
            .contains("registers no Strada.Core.Play.IPlaythroughDriver")
    );
    assert!(!said(&e).contains("does NOT start play by itself"));
}

#[test]
fn missing_and_stale_have_their_own_wording() {
    let missing = evidence(r#"{"found":false}"#);
    let stale = evidence(r#"{"found":false,"stale":true}"#);
    assert!(
        directive(&missing).contains("no play-through of the game as it now stands was observed")
    );
    assert!(directive(&stale).contains("from BEFORE this sprint began"));
    assert!(
        describe_playthrough(None)
            .to_string_lossy()
            .contains("NOT observed")
    );
    assert!(said(&stale).contains("predates this sprint"));
}

// ---- sessions --------------------------------------------------------------------------------------

#[test]
fn names_whose_word_each_identity_is() {
    let p = project();
    let two = |second: &str| {
        let session = |index: u8, source: &str| {
            format!(
                r#"{{"index":{index},"outcome":"Won","actions":4,"seconds":5,"startAccepted":true,"reachedOutcome":true,"identityVerified":true,"identitySource":"{source}"}}"#
            )
        };
        played(
            "{}",
            &format!(
                r#"{{"sessionCount":3,"sessions":[{},{}]}}"#,
                session(1, "active-session"),
                session(2, second)
            ),
        )
    };
    p.write(&two("start-acceptance"));
    let e = p.read(0.0);
    let second = &e.sessions.as_ref().unwrap()[1];
    assert_eq!(
        texts(second.identity_source.as_ref()).as_deref(),
        Some("start-acceptance")
    );
    assert!(
        said(&e).contains(
            "identity: 1 session(s) named by the game, 1 on the driver's acceptance alone"
        )
    );
    p.write(&two("active-session"));
    assert!(!said(&p.read(0.0)).contains("acceptance alone"));
}

#[test]
fn omitted_session_fields_stay_omitted() {
    let p = project();
    let read = |sessions: &str, count: u8| {
        p.write(&played(
            "{}",
            &format!(r#"{{"sessionCount":{count},"sessions":{sessions}}}"#),
        ));
        p.read(0.0).evidence.sessions.unwrap()
    };
    let parsed = read(
        r#"[{"outcome":"Won","seconds":1},{"index":1,"outcome":"Won","actions":4,"seconds":2}]"#,
        2,
    );
    let won = |index, actions, seconds| PlaythroughSession {
        outcome: Some("Won".into()),
        index,
        actions,
        seconds,
        ..PlaythroughSession::default()
    };
    assert_eq!(parsed[0], won(None, None, Some(1.0)));
    assert_eq!(parsed[1], won(Some(1.0), Some(4.0), Some(2.0)));
    let prints = read(
        r#"[{"index":1,"outcome":"Won","actions":4,"seconds":5,"contentFingerprint":"aaa-3-7"},{"index":2,"outcome":"Won","actions":4,"seconds":5}]"#,
        2,
    );
    assert_eq!(
        texts(prints[0].content_fingerprint.as_ref()).as_deref(),
        Some("aaa-3-7")
    );
    assert!(prints[1].content_fingerprint.is_none());
    let clocks = read(
        r#"[{"index":1,"outcome":"Won","actions":4},{"index":2,"outcome":"Won","actions":4,"seconds":0}]"#,
        2,
    );
    assert_eq!((clocks[0].seconds, clocks[1].seconds), (None, Some(0.0)));
    let impossible = read(
        r#"[{"index":-1,"outcome":"Won","actions":3,"seconds":1}]"#,
        2,
    );
    assert_eq!(impossible[0].index, Some(-1.0));
}

#[test]
fn every_non_object_json_is_unreadable() {
    let p = project();
    for body in ["null", "7", "[]", r#""ok""#, "{"] {
        p.write_text(body);
        let read = p.read(0.0);
        assert_eq!((read.found, read.unreadable), (false, Some(true)), "{body}");
    }
}

#[test]
fn keeps_only_string_reasons() {
    let p = project();
    p.write_text(r#"{"ok":false,"reasons":[{"toString":null},"compile failed",7]}"#);
    let parsed = p.read(0.0);
    assert!(parsed.found);
    assert_eq!(reasons(&parsed), ["compile failed"]);
    p.write_text(r#"{"ok":true,"reasons":{"nope":true},"record":{"actions":[1]},"frames":{"count":{"n":1}}}"#);
    assert_eq!(p.read(0.0).ok, Some(false));
}

#[test]
fn another_attempts_verdict_is_refused() {
    let p = project();
    p.write(&verdict(r#"{"runId":"m3-1-1700000000000"}"#));
    let read = |run: &str| p.read_at(0.0, PLAYTHROUGH_VERDICT_REL, Some(run));
    assert_eq!(ok_of(&read("m3-1-1700000000000")), (true, Some(true)));
    let other = read("m3-2-1700000000009");
    assert_eq!((other.found, other.stale), (false, Some(true)));
    p.write(&verdict("{}"));
    assert_eq!(ok_of(&read("m3-1-1700000000000")), (true, Some(true)));
}

#[test]
fn the_writers_own_stamp_is_held_to_the_sprint() {
    let p = project();
    let read = |content: Value| {
        p.write(&content);
        p.read(now() - 60_000.0)
    };
    for stamp in ["2000-01-01T00:00:00.000Z", "2099-01-01T00:00:00.000Z"] {
        let e = read(verdict(&format!(r#"{{"measuredAt":"{stamp}"}}"#)));
        assert_eq!((e.found, e.stale), (false, Some(true)), "{stamp}");
    }
    assert_eq!(ok_of(&read(verdict("{}"))), (true, Some(true)));
    let bare = verdict("{}");
    let Value::Object(object) = &bare else {
        unreachable!()
    };
    let mut unstamped: sb_js::json::Object =
        object.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    unstamped.remove("measuredAt");
    assert_eq!(ok_of(&read(Value::Object(unstamped))), (true, Some(true)));
}

#[test]
fn a_contradictory_session_is_not_counted() {
    let p = project();
    p.write(&played(
        "{}",
        r#"{"sessionCount":1,"sessions":[{"index":1,"startAccepted":true,"actions":1,"outcome":"Won","reachedOutcome":false,"seconds":2}]}"#,
    ));
    let read = p.read(now() - 60_000.0);
    assert_eq!(
        read.sessions.as_ref().unwrap()[0].reached_outcome,
        Some(false)
    );
    assert!(finished_session_indices(Some(&read.evidence), OutcomeRule::default()).is_empty());
}

// ---- the reader keeps absence absent ---------------------------------------------------------------

#[test]
fn drops_a_negative_observed_index_and_keeps_zero() {
    let p = project();
    let read = |observed: i32| {
        p.write(&played(
            "{}",
            &format!(
                r#"{{"sessionCount":1,"sessions":[{{"index":1,"startAccepted":true,"actions":9,"outcome":"Won","reachedOutcome":true,"seconds":4,"identityVerified":true,"identitySource":"start-acceptance","requestedIndex":1,"observedIndex":{observed}}}]}}"#
            ),
        ));
        p.read(0.0).evidence.sessions.unwrap().remove(0)
    };
    let unobserved = read(-1);
    assert_eq!(unobserved.observed_index, None);
    assert_eq!(unobserved.identity_verified, Some(true));
    assert_eq!(
        texts(unobserved.identity_source.as_ref()).as_deref(),
        Some("start-acceptance")
    );
    assert_eq!(read(0).observed_index, Some(0.0));
}

#[test]
fn refuses_a_scenario_with_no_captures_or_save_on_disk() {
    let p = project();
    p.write(&scenarios(
        TWO_FRAMES,
        &[WIN.to_owned(), save_row(SAVE_ARTIFACT)],
    ));
    let claimed = p.read(0.0);
    assert_eq!(status(&claimed, "win"), "not-reached");
    assert!(
        texts(row(&claimed, "win").reason.as_ref())
            .unwrap()
            .contains("none are on disk")
    );
    assert_eq!(status(&claimed, "save-load"), "not-reached");
    p.frames(2);
    let frames_only = p.read(0.0);
    assert_eq!(status(&frames_only, "win"), "reached");
    assert_eq!(status(&frames_only, "save-load"), "not-reached");
    p.save();
    assert_eq!(status(&p.read(0.0), "save-load"), "reached");
}

#[test]
fn accepts_a_save_whose_name_contains_dots() {
    let p = project();
    let dotted = "Recordings/playthrough/save..slot-1.bak";
    p.dir();
    fs::write(p.root.join(dotted), SAVE_BYTES).unwrap();
    p.write(&scenarios(TWO_FRAMES, &[save_row(dotted)]));
    p.frames(2);
    assert_eq!(status(&p.read(0.0), "save-load"), "reached");
}

#[test]
fn a_save_that_names_no_artifact_is_not_measured() {
    let p = project();
    let named = save_row(SAVE_ARTIFACT);
    let nameless = named.replace(&format!(r#""artifact":"{SAVE_ARTIFACT}","#), "");
    assert_ne!(named, nameless);
    p.write(&scenarios(TWO_FRAMES, &[nameless]));
    p.frames(2);
    let read = p.read(0.0);
    assert_eq!(status(&read, "save-load"), "not-reached");
    assert!(
        texts(row(&read, "save-load").reason.as_ref())
            .unwrap()
            .contains("no save artifact was named")
    );
}

#[test]
fn an_artifact_outside_the_project_is_refused() {
    let p = project();
    let outside = p.root.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("save.json"), "{}").unwrap();
    p.write(&scenarios(TWO_FRAMES, &[save_row("../outside/save.json")]));
    p.frames(2);
    assert_eq!(status(&p.read(0.0), "save-load"), "not-reached");
}

#[cfg(unix)]
#[test]
fn neither_the_verdict_a_folder_nor_a_link_is_a_save() {
    let p = project();
    let outside = p.root.parent().unwrap().join("outside-artifact");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("save.json"), SAVE_BYTES).unwrap();
    fs::create_dir_all(p.dir().join("a-directory")).unwrap();
    std::os::unix::fs::symlink(outside.join("save.json"), p.dir().join("linked.json")).unwrap();
    let write = |artifact: &str| {
        p.write(&scenarios(TWO_FRAMES, &[save_row(artifact)]));
        p.frames(2);
    };
    for artifact in [
        "Recordings/playthrough/playthrough-verdict.json",
        "Recordings/playthrough/a-directory",
        "Recordings/playthrough/linked.json",
        "Recordings/playthrough/frame_00000.png",
    ] {
        write(artifact);
        assert_eq!(
            status(&p.read(0.0), "save-load"),
            "not-reached",
            "{artifact}"
        );
    }
    write(SAVE_ARTIFACT);
    p.save();
    assert_eq!(status(&p.read(0.0), "save-load"), "reached");
    fs::write(p.root.join(SAVE_ARTIFACT), "{}").unwrap();
    assert_eq!(status(&p.read(0.0), "save-load"), "not-reached");
}

#[test]
fn a_folder_named_like_a_capture_is_not_a_capture() {
    let p = project();
    p.write(&scenarios(TWO_FRAMES, &[WIN.to_owned()]));
    let at_98 = p.dir().join("frame_00098.png");
    let at_99 = p.dir().join("frame_00099.png");
    fs::write(&at_98, "png").unwrap();
    fs::write(&at_99, "png").unwrap();
    assert_eq!(status(&p.read(0.0), "win"), "reached");
    fs::remove_file(&at_98).unwrap();
    fs::remove_file(&at_99).unwrap();
    fs::create_dir_all(p.dir().join("frame_00000.png")).unwrap();
    fs::create_dir_all(p.dir().join("frame_00001.png")).unwrap();
    assert_eq!(status(&p.read(0.0), "win"), "not-reached");
}

// ---- path rules ------------------------------------------------------------------------------------

#[test]
fn inside_root_accepts_windows_paths() {
    let win = |root: &str, path: &str| is_inside_root(root, path, &WIN32_RULES);
    assert!(win("C:\\project", "C:\\project\\Recordings\\save.json"));
    assert!(!win("C:\\project", "C:\\project"));
    assert!(!win("C:\\project", "C:\\elsewhere\\save.json"));
    assert!(!win("C:\\project", "C:\\project-sibling\\save.json"));
    assert!(is_inside_root(
        "/project",
        "/project/Recordings/save.json",
        &POSIX_RULES
    ));
    assert!(!is_inside_root(
        "/project",
        "/project-sibling/save.json",
        &POSIX_RULES
    ));
}

#[test]
fn knows_a_windows_absolute_path() {
    for absolute in [
        "C:\\saves\\save.json",
        "\\saves\\save.json",
        "\\\\server\\share\\save.json",
    ] {
        assert!(!is_project_scoped_relative_path(absolute, &WIN32_RULES));
    }
    assert!(is_project_scoped_relative_path(
        "Recordings\\playthrough\\save.json",
        &WIN32_RULES
    ));
    assert!(!is_project_scoped_relative_path(
        "/saves/save.json",
        &POSIX_RULES
    ));
}

#[test]
fn refuses_a_climb_with_either_separator() {
    for climb in [
        "../outside/save.json",
        "..\\outside\\save.json",
        "Recordings/../../save.json",
    ] {
        assert!(!is_project_scoped_relative_path(climb, &WIN32_RULES));
        assert!(!is_project_scoped_relative_path(climb, &POSIX_RULES));
    }
    assert!(is_project_scoped_relative_path(
        "Recordings/playthrough/save..bak",
        &POSIX_RULES
    ));
    assert!(is_project_scoped_relative_path(
        "Recordings/playthrough/..hidden/save.json",
        &POSIX_RULES
    ));
}
