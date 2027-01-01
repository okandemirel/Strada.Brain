//! `src/core/setup-env-persistence.test.ts`, one test for each of its tests.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use sb_config::env_file::{
    EnvFileError, LockRecovery, LockTimings, LockVerdict, PersistSetupOptions, PersistSetupResult,
    describe_effective_budget, format_env_value, merge_env_content, parse_env_lines, persist_setup,
    recover_abandoned_lock, redact_effective_config, remove_lock_if_unchanged,
};
use sb_js::json::{self, Object, Value};
use sb_js::{Regex, len16};
use sb_log::node_fs::{identity, symlink};
use sb_log::node_process::host_name;
use sb_replay::TempDir;

const OWNED: [&str; 5] = [
    "UNITY_PROJECT_PATH",
    "PROVIDER_CHAIN",
    "KIMI_API_KEY",
    "DEEPSEEK_API_KEY",
    "STRADA_BUDGET_DAILY_USD",
];

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn owned(keys: &[&str]) -> PersistSetupOptions {
    PersistSetupOptions {
        owned_keys: strings(keys),
        ..PersistSetupOptions::default()
    }
}

fn block<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(future)
}

fn save(
    env_path: &str,
    lines: &[&str],
    options: &PersistSetupOptions,
) -> Result<PersistSetupResult, EnvFileError> {
    block(persist_setup(env_path, &strings(lines), options))
}

fn read(file: &str) -> String {
    fs::read_to_string(file).unwrap()
}

fn parsed(file: &str) -> Object {
    sb_config::dotenv::parse(&read(file)).unwrap()
}

fn get(object: &Object, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

fn pairs(object: &Object) -> Vec<(String, String)> {
    object
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
        .collect()
}

fn expected(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn names(dir: &str) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}

fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern, "").unwrap().test(text).unwrap()
}

/// A lock body, as `JSON.stringify` writes one.
fn body(token: Option<&str>, pid: u32, host: &str, started_at: f64) -> String {
    let mut out = Object::new();
    if let Some(token) = token {
        out.insert("token", token);
    }
    out.insert("pid", f64::from(pid));
    out.insert("host", host);
    out.insert("startedAt", started_at);
    json::stringify(&Value::Object(out)).unwrap()
}

fn age_to_1970(file: &str) {
    let opened = fs::File::options().write(true).open(file).unwrap();
    opened.set_modified(UNIX_EPOCH + Duration::ZERO).unwrap();
}

fn timings(timeout_ms: f64, stale_ms: f64) -> LockTimings {
    LockTimings {
        timeout_ms,
        stale_ms,
        ..LockTimings::default()
    }
}

// ── mergeEnvContent ────────────────────────────────────────────────────────

#[test]
fn replaces_owned_keys_in_place_keeps_comments_and_unknown_keys_appends_the_rest() {
    let existing = [
        "# header comment",
        "UNITY_PROJECT_PATH=/old",
        "",
        "# hand-added",
        "MY_KEY=keep-me",
        "LOG_LEVEL=debug",
        "",
    ]
    .join("\n");
    let updates = parse_env_lines(&[
        "# Generated",
        "UNITY_PROJECT_PATH=\"/new\"",
        "PROVIDER_CHAIN=\"kimi\"",
        "LOG_LEVEL=info",
    ])
    .unwrap();
    let options = PersistSetupOptions {
        default_keys: strings(&["LOG_LEVEL"]),
        ..owned(&OWNED)
    };

    let result = merge_env_content(&existing, &updates, &options).unwrap();

    assert_eq!(
        result.content.split('\n').collect::<Vec<_>>(),
        [
            "# header comment",
            "UNITY_PROJECT_PATH=\"/new\"",
            "",
            "# hand-added",
            "MY_KEY=keep-me",
            "LOG_LEVEL=debug",
            "",
            "# Added by Strada.Brain Setup Wizard",
            "PROVIDER_CHAIN=\"kimi\"",
            "",
        ]
    );
    assert_eq!(result.replaced, ["UNITY_PROJECT_PATH"]);
    assert_eq!(result.added, ["PROVIDER_CHAIN"]);
    assert!(result.preserved.contains(&"MY_KEY".to_owned()));
    assert!(result.preserved.contains(&"LOG_LEVEL".to_owned()));
}

#[test]
fn removes_an_owned_key_the_wizard_no_longer_emits_never_a_foreign_one() {
    let existing = concat!("DEEPSEEK_API_KEY=sk-", "stale\nFOREIGN=1\n");
    let updates = parse_env_lines(&[concat!("KIMI_API_KEY=\"sk-", "kimi\"")]).unwrap();
    let result = merge_env_content(existing, &updates, &owned(&OWNED)).unwrap();
    assert!(!result.content.contains("DEEPSEEK_API_KEY"));
    assert!(result.content.contains("FOREIGN=1"));
    assert_eq!(result.removed, ["DEEPSEEK_API_KEY"]);
}

#[test]
fn drops_a_later_duplicate_of_a_rewritten_key_so_the_new_value_is_what_dotenv_reads() {
    let existing = "PROVIDER_CHAIN=a\nX=1\nPROVIDER_CHAIN=b\n";
    let updates = parse_env_lines(&["PROVIDER_CHAIN=\"kimi\""]).unwrap();
    let result = merge_env_content(existing, &updates, &owned(&OWNED)).unwrap();
    assert_eq!(result.content.matches("PROVIDER_CHAIN=").count(), 1);
    assert!(result.content.contains("PROVIDER_CHAIN=\"kimi\""));
}

#[test]
fn moves_a_multi_line_quoted_value_as_one_block() {
    let existing = "CERT=\"line1\nline2\"\nUNITY_PROJECT_PATH=/old\n";
    let updates = parse_env_lines(&["UNITY_PROJECT_PATH=\"/new\""]).unwrap();
    let result = merge_env_content(existing, &updates, &owned(&OWNED)).unwrap();
    assert_eq!(
        result.content,
        "CERT=\"line1\nline2\"\nUNITY_PROJECT_PATH=\"/new\"\n"
    );
}

// ── persistSetup ───────────────────────────────────────────────────────────

#[test]
fn writes_generated_lines_verbatim_on_a_first_run_and_reads_the_effective_map_back() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    let result = save(
        &env_path,
        &[
            "# Generated",
            concat!("KIMI_API_KEY=\"sk-", "kimi\""),
            "STRADA_BUDGET_DAILY_USD=0",
        ],
        &owned(&[]),
    )
    .unwrap();
    assert_eq!(
        read(&env_path),
        concat!(
            "# Generated\nKIMI_API_KEY=\"sk-",
            "kimi\"\nSTRADA_BUDGET_DAILY_USD=0\n"
        )
    );
    assert_eq!(
        pairs(&result.effective),
        expected(&[
            ("KIMI_API_KEY", concat!("sk-", "kimi")),
            ("STRADA_BUDGET_DAILY_USD", "0")
        ])
    );
}

#[test]
fn keeps_a_hand_added_key_across_a_second_save() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "HAND_ADDED=yes\nKIMI_API_KEY=old\n").unwrap();
    let result = save(
        &env_path,
        &["KIMI_API_KEY=\"new\""],
        &owned(&["KIMI_API_KEY"]),
    )
    .unwrap();
    assert_eq!(
        pairs(&result.effective),
        expected(&[("HAND_ADDED", "yes"), ("KIMI_API_KEY", "new")])
    );
    assert_eq!(result.merge.preserved, ["HAND_ADDED"]);
}

// ── describeEffectiveBudget / redactEffectiveConfig ────────────────────────

fn effective(items: &[(&str, &str)]) -> Object {
    items.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
}

#[test]
fn shows_0_as_zero_and_only_a_missing_key_as_unlimited() {
    let shown = |items: &[(&str, &str)]| {
        let budget = describe_effective_budget(&effective(items)).unwrap();
        (budget.daily_usd, budget.unlimited, budget.display)
    };
    assert_eq!(
        shown(&[("STRADA_BUDGET_DAILY_USD", "0")]),
        (Some(0.0), false, "$0.00".to_owned())
    );
    assert_eq!(
        shown(&[("STRADA_BUDGET_DAILY_USD", "12.5")]),
        (Some(12.5), false, "$12.50".to_owned())
    );
    assert_eq!(shown(&[]), (None, true, "unlimited".to_owned()));
}

#[test]
fn reduces_secrets_to_a_presence_marker() {
    let redacted = redact_effective_config(
        &effective(&[
            ("KIMI_API_KEY", concat!("sk-", "1")),
            ("ANTHROPIC_AUTH_TOKEN", "t"),
            ("LOG_LEVEL", "info"),
            ("EMPTY_API_KEY", ""),
        ]),
        None,
    )
    .unwrap();
    assert_eq!(
        pairs(&redacted),
        expected(&[
            ("KIMI_API_KEY", "<set>"),
            ("ANTHROPIC_AUTH_TOKEN", "<set>"),
            ("LOG_LEVEL", "info"),
            ("EMPTY_API_KEY", "")
        ])
    );
}

#[test]
fn returns_a_presence_marker_for_every_key_the_wizard_does_not_own() {
    let redacted = redact_effective_config(
        &effective(&[
            (
                "DATABASE_URL",
                concat!("postgres://user:", "s3cret@db.internal/app"),
            ),
            (
                "PRIVATE_KEY",
                concat!("-----BEGIN RSA PRIVATE", " KEY-----"),
            ),
            ("AWS_SECRET_ACCESS_KEY", "wJalrXUtnFEMI"),
            ("MY_CUSTOM_WEBHOOK_URL", "https://hooks.example/T0/B0/xyz"),
            ("LOG_LEVEL", "debug"),
            ("STRADA_BUDGET_DAILY_USD", "0"),
        ]),
        Some(&["LOG_LEVEL", "STRADA_BUDGET_DAILY_USD"]),
    )
    .unwrap();
    assert_eq!(
        pairs(&redacted),
        expected(&[
            ("DATABASE_URL", "<set>"),
            ("PRIVATE_KEY", "<set>"),
            ("AWS_SECRET_ACCESS_KEY", "<set>"),
            ("MY_CUSTOM_WEBHOOK_URL", "<set>"),
            ("LOG_LEVEL", "debug"),
            ("STRADA_BUDGET_DAILY_USD", "0"),
        ])
    );
    let written = json::stringify(&Value::Object(redacted)).unwrap();
    for secret in [
        "s3cret",
        concat!("RSA PRIVATE", " KEY"),
        "wJalrXUtnFEMI",
        "hooks.example",
    ] {
        assert!(!written.contains(secret), "{secret}");
    }
}

// ── atomicity and serialization ────────────────────────────────────────────

#[test]
fn replaces_the_file_by_rename_so_a_reader_never_sees_a_truncated_env() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "HAND_ADDED=yes\nKIMI_API_KEY=old\n").unwrap();
    let before = identity(&fs::metadata(&env_path).unwrap(), &env_path).unwrap();
    save(
        &env_path,
        &["KIMI_API_KEY=\"new\""],
        &owned(&["KIMI_API_KEY"]),
    )
    .unwrap();
    assert_ne!(
        identity(&fs::metadata(&env_path).unwrap(), &env_path).unwrap(),
        before
    );
    assert!(read(&env_path).contains("KIMI_API_KEY=\"new\""));
    assert!(!names(&dir.path()).iter().any(|n| n.ends_with(".tmp")));
}

#[test]
fn serializes_two_saves_of_one_file_so_each_readback_describes_its_own_save() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "HAND_ADDED=yes\nKIMI_API_KEY=old\n").unwrap();
    let options = owned(&["KIMI_API_KEY"]);
    let (first, second) = (
        strings(&["KIMI_API_KEY=\"first\""]),
        strings(&["KIMI_API_KEY=\"second\""]),
    );
    let (a, b) = block(async {
        tokio::join!(
            persist_setup(&env_path, &first, &options),
            persist_setup(&env_path, &second, &options)
        )
    });
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(get(&a.effective, "KIMI_API_KEY"), "first");
    assert_eq!(get(&b.effective, "KIMI_API_KEY"), "second");
    assert_eq!(a.merge.preserved, ["HAND_ADDED"]);
    assert_eq!(b.merge.preserved, ["HAND_ADDED"]);
    assert_eq!(get(&parsed(&env_path), "KIMI_API_KEY"), "second");
}

// ── across processes ───────────────────────────────────────────────────────
// A thread has its own queue of saves, as a second copy of the module has: only the lock file
// orders the two.

fn two_at_once(
    env_path: &str,
    first: (&str, &[&str]),
    second: (&str, &[&str]),
) -> (PersistSetupResult, PersistSetupResult) {
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let run = |(line, keys): (&str, &[&str])| {
            start.wait();
            save(env_path, &[line], &owned(keys)).unwrap()
        };
        let a = scope.spawn(move || run(first));
        let b = scope.spawn(move || run(second));
        (a.join().unwrap(), b.join().unwrap())
    })
}

#[test]
fn does_not_lose_one_processs_merge_to_the_others_stale_read() {
    for _ in 0..20 {
        let dir = TempDir::new().unwrap();
        let env_path = dir.join(".env");
        fs::write(&env_path, "HAND_ADDED=yes\n").unwrap();
        two_at_once(&env_path, ("A_KEY=1", &[]), ("B_KEY=2", &[]));
        let on_disk = parsed(&env_path);
        assert_eq!(get(&on_disk, "HAND_ADDED"), "yes");
        assert_eq!(get(&on_disk, "A_KEY"), "1");
        assert_eq!(get(&on_disk, "B_KEY"), "2");
    }
}

#[test]
fn attributes_each_readback_to_the_save_that_committed_it() {
    for _ in 0..20 {
        let dir = TempDir::new().unwrap();
        let env_path = dir.join(".env");
        fs::write(&env_path, "KIMI_API_KEY=old\n").unwrap();
        let (a, b) = two_at_once(
            &env_path,
            ("KIMI_API_KEY=\"first\"", &["KIMI_API_KEY"]),
            ("KIMI_API_KEY=\"second\"", &["KIMI_API_KEY"]),
        );
        assert_eq!(get(&a.effective, "KIMI_API_KEY"), "first");
        assert_eq!(get(&b.effective, "KIMI_API_KEY"), "second");
    }
}

#[test]
fn leaves_no_lock_file_behind_after_a_save() {
    let dir = TempDir::new().unwrap();
    save(&dir.join(".env"), &["KIMI_API_KEY=k"], &owned(&[])).unwrap();
    assert_eq!(names(&dir.path()), [".env"]);
}

// ── the lock does not become a deadlock ────────────────────────────────────

#[test]
fn breaks_a_lock_whose_owning_process_is_gone() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "HAND_ADDED=yes\n").unwrap();
    let lock = format!("{env_path}.lock");
    fs::write(&lock, body(Some("x"), 0x7fff_fffe, &host_name(), 1.0)).unwrap();
    let result = save(&env_path, &["KIMI_API_KEY=k"], &owned(&[])).unwrap();
    assert_eq!(get(&result.effective, "KIMI_API_KEY"), "k");
    assert!(result.disk_matches_commit);
    assert!(!Path::new(&lock).exists());
}

#[test]
fn breaks_an_unreadable_lock_once_it_is_older_than_stale_ms() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(format!("{env_path}.lock"), "not json at all").unwrap();
    let options = PersistSetupOptions {
        lock: timings(15_000.0, 0.0),
        ..owned(&[])
    };
    let result = save(&env_path, &["KIMI_API_KEY=k"], &options).unwrap();
    assert_eq!(get(&result.effective, "KIMI_API_KEY"), "k");
}

#[test]
fn does_not_steal_a_live_owners_lock_for_being_old() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "KIMI_API_KEY=held\n").unwrap();
    let lock = format!("{env_path}.lock");
    let held = body(Some("live"), std::process::id(), &host_name(), 0.0);
    fs::write(&lock, &held).unwrap();
    age_to_1970(&lock);
    let options = PersistSetupOptions {
        lock: timings(60.0, 0.0),
        ..owned(&["KIMI_API_KEY"])
    };
    let refused = save(&env_path, &["KIMI_API_KEY=\"stolen\""], &options).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains(&format!("held by pid {}", std::process::id())),
        "{refused}"
    );
    assert_eq!(read(&env_path), "KIMI_API_KEY=held\n");
    assert_eq!(read(&lock), held);
    assert!(!names(&dir.path()).iter().any(|n| n.contains(".abandoned.")));
}

#[test]
fn still_breaks_an_ancient_lock_from_another_host_which_nobody_here_can_ask_about() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    let lock = format!("{env_path}.lock");
    fs::write(&lock, body(Some("x"), 1, "some-other-machine", 0.0)).unwrap();
    // Older than `staleMs = 0` without depending on the clock moving on.
    age_to_1970(&lock);
    let options = PersistSetupOptions {
        lock: timings(15_000.0, 0.0),
        ..owned(&[])
    };
    let result = save(&env_path, &["KIMI_API_KEY=k"], &options).unwrap();
    assert_eq!(get(&result.effective, "KIMI_API_KEY"), "k");
    assert!(!Path::new(&lock).exists());
}

#[test]
fn refuses_the_save_writing_nothing_while_a_live_process_holds_the_lock() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "KIMI_API_KEY=old\n").unwrap();
    let held = body(Some("x"), std::process::id(), &host_name(), 1.0);
    fs::write(format!("{env_path}.lock"), held).unwrap();
    let options = PersistSetupOptions {
        lock: timings(60.0, 60_000.0),
        ..owned(&["KIMI_API_KEY"])
    };
    let refused = save(&env_path, &["KIMI_API_KEY=\"new\""], &options).unwrap_err();
    assert!(refused.to_string().contains("still saving"), "{refused}");
    assert_eq!(read(&env_path), "KIMI_API_KEY=old\n");
    assert!(!names(&dir.path()).iter().any(|n| n.ends_with(".tmp")));
}

// ── recovery never leaves the path unlocked ────────────────────────────────

fn dead() -> String {
    body(Some("dead"), 0x7fff_fffe, &host_name(), 0.0)
}

fn live() -> String {
    body(Some("live"), std::process::id(), &host_name(), 0.0)
}

fn mine() -> String {
    body(Some("mine"), std::process::id(), &host_name(), 1.0)
}

fn recover(lock: &str, body: &str, judged: &str) -> LockRecovery {
    let judged = LockVerdict::Abandoned(judged.to_owned());
    block(recover_abandoned_lock(lock, body, &judged, 30_000.0, None)).unwrap()
}

#[test]
fn a_stale_judgement_cannot_remove_the_live_lock_that_replaced_it() {
    let dir = TempDir::new().unwrap();
    let lock = dir.join(".env.lock");
    fs::write(&lock, live()).unwrap();
    assert_eq!(recover(&lock, &mine(), &dead()), LockRecovery::Live);
    assert_eq!(read(&lock), live());
    assert_eq!(names(&dir.path()), [".env.lock"]);
}

#[test]
fn a_stale_judgement_of_an_equally_dead_but_different_lock_is_refused_too() {
    let dir = TempDir::new().unwrap();
    let lock = dir.join(".env.lock");
    let other = body(Some("other"), 0x7fff_fffd, &host_name(), 0.0);
    fs::write(&lock, &other).unwrap();
    assert_eq!(recover(&lock, &mine(), &dead()), LockRecovery::Retry);
    assert_eq!(read(&lock), other);
}

#[test]
fn recovery_hands_the_name_to_the_recoverer_never_to_nobody() {
    let dir = TempDir::new().unwrap();
    let lock = dir.join(".env.lock");
    fs::write(&lock, dead()).unwrap();
    let mine = mine();
    assert_eq!(recover(&lock, &mine, &dead()), LockRecovery::Acquired);
    assert_eq!(read(&lock), mine);
    assert_eq!(names(&dir.path()), [".env.lock"]);
}

#[test]
fn a_recovery_in_progress_blocks_a_second_recoverer_and_nothing_of_theirs_is_touched() {
    let dir = TempDir::new().unwrap();
    let lock = dir.join(".env.lock");
    let recovery = format!("{lock}.recovery");
    fs::write(&lock, dead()).unwrap();
    fs::write(&recovery, live()).unwrap();
    assert_eq!(recover(&lock, &mine(), &dead()), LockRecovery::Live);
    assert_eq!(read(&lock), dead());
    assert!(Path::new(&recovery).exists());
}

#[test]
fn a_recoverer_that_died_mid_recovery_blocks_recovery_until_a_person_clears_it() {
    let dir = TempDir::new().unwrap();
    let lock = dir.join(".env.lock");
    let recovery = format!("{lock}.recovery");
    fs::write(&lock, dead()).unwrap();
    fs::write(&recovery, dead()).unwrap();
    assert_eq!(recover(&lock, &mine(), &dead()), LockRecovery::Live);
    assert_eq!(read(&recovery), dead());
    assert_eq!(read(&lock), dead());
    fs::remove_file(&recovery).unwrap();
    assert_eq!(recover(&lock, &mine(), &dead()), LockRecovery::Acquired);
    assert!(!Path::new(&recovery).exists());
}

#[test]
fn a_save_blocked_by_another_processs_recovery_refuses_at_the_deadline_instead_of_spinning() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "KIMI_API_KEY=held\n").unwrap();
    fs::write(format!("{env_path}.lock"), dead()).unwrap();
    let recovery = format!("{env_path}.lock.recovery");
    let live = live();
    fs::write(&recovery, &live).unwrap();
    let options = PersistSetupOptions {
        lock: timings(50.0, 60_000.0),
        ..owned(&["KIMI_API_KEY"])
    };
    let refuse = || {
        save(&env_path, &["KIMI_API_KEY=\"new\""], &options)
            .unwrap_err()
            .to_string()
    };
    assert!(matches(r"recovery of .* did not finish", &refuse()));
    assert!(matches(r"delete .*\.recovery", &refuse()));
    assert_eq!(read(&env_path), "KIMI_API_KEY=held\n");
    assert_eq!(read(&recovery), live);
    let left = names(&dir.path());
    assert!(
        !left
            .iter()
            .any(|n| n.contains(".abandoned.") || n.ends_with(".tmp"))
    );
}

// ── a symlinked .env is the file it points at ──────────────────────────────

fn linked() -> (TempDir, String, String) {
    let dir = TempDir::new().unwrap();
    let shared = dir.join("shared.env");
    let link = dir.join(".env");
    fs::write(&shared, "HAND_ADDED=yes\nKIMI_API_KEY=old\n").unwrap();
    symlink(&shared, &link).unwrap();
    (dir, shared, link)
}

fn is_link(file: &str) -> bool {
    fs::symlink_metadata(file).unwrap().file_type().is_symlink()
}

#[test]
fn writes_through_the_link_and_leaves_the_link_in_place() {
    let (dir, shared, link) = linked();
    let result = save(&link, &["KIMI_API_KEY=\"new\""], &owned(&["KIMI_API_KEY"])).unwrap();
    assert_eq!(get(&result.effective, "KIMI_API_KEY"), "new");
    assert!(result.disk_matches_commit);
    assert_eq!(get(&parsed(&shared), "KIMI_API_KEY"), "new");
    assert_eq!(get(&parsed(&shared), "HAND_ADDED"), "yes");
    assert!(is_link(&link));
    assert_eq!(
        fs::canonicalize(&link).unwrap(),
        fs::canonicalize(&shared).unwrap()
    );
    let left = names(&dir.path());
    assert!(
        !left
            .iter()
            .any(|n| n.ends_with(".tmp") || n.contains(".lock"))
    );
}

#[test]
fn both_names_take_one_lock_so_the_two_saves_cannot_interleave() {
    let (_dir, shared, link) = linked();
    let options = owned(&["KIMI_API_KEY"]);
    let (first, second) = (
        strings(&["KIMI_API_KEY=\"first\""]),
        strings(&["KIMI_API_KEY=\"second\""]),
    );
    let (a, b) = block(async {
        tokio::join!(
            persist_setup(&link, &first, &options),
            persist_setup(&shared, &second, &options)
        )
    });
    let (a, b) = (a.unwrap(), b.unwrap());
    let mut read_back = [
        get(&a.effective, "KIMI_API_KEY"),
        get(&b.effective, "KIMI_API_KEY"),
    ];
    read_back.sort();
    assert_eq!(read_back, ["first", "second"]);
    assert!(a.disk_matches_commit && b.disk_matches_commit);
    assert_eq!(a.merge.preserved, ["HAND_ADDED"]);
    assert_eq!(b.merge.preserved, ["HAND_ADDED"]);
    assert!(is_link(&link));
}

// ── a lock is only removed if it is still the one judged ───────────────────

#[test]
fn refuses_to_delete_a_file_that_was_replaced_since_it_was_judged_and_leaves_it_intact() {
    let dir = TempDir::new().unwrap();
    let target = dir.join(".env.lock.recovery");
    let judged = body(None, 0x7fff_fffe, &host_name(), 0.0);
    let replacement = body(None, std::process::id(), &host_name(), 1.0);
    fs::write(&target, &replacement).unwrap();
    assert!(!block(remove_lock_if_unchanged(&target, &judged)).unwrap());
    assert_eq!(read(&target), replacement);
    assert_eq!(names(&dir.path()), [".env.lock.recovery"]);
}

#[test]
fn removes_exactly_the_file_it_judged_and_reports_a_file_that_is_already_gone() {
    let dir = TempDir::new().unwrap();
    let target = dir.join(".env.lock.recovery");
    let judged = body(None, 0x7fff_fffe, &host_name(), 0.0);
    fs::write(&target, &judged).unwrap();
    assert!(block(remove_lock_if_unchanged(&target, &judged)).unwrap());
    assert!(!Path::new(&target).exists());
    assert!(!block(remove_lock_if_unchanged(&target, &judged)).unwrap());
}

#[test]
fn a_live_recoverers_file_survives_a_second_recoverers_whole_attempt() {
    let dir = TempDir::new().unwrap();
    let lock = dir.join(".env.lock");
    let recovery = format!("{lock}.recovery");
    let breaker = body(None, std::process::id(), &host_name(), 1.0);
    fs::write(&lock, dead()).unwrap();
    fs::write(&recovery, &breaker).unwrap();
    assert_eq!(recover(&lock, "mine", &dead()), LockRecovery::Live);
    assert_eq!(read(&recovery), breaker);
    assert_eq!(read(&lock), dead());
}

#[test]
fn a_recovery_file_replaced_between_judging_and_removing_survives() {
    let dir = TempDir::new().unwrap();
    let lock = dir.join(".env.lock");
    let recovery = format!("{lock}.recovery");
    let stale = body(None, 0x7fff_fffd, &host_name(), 0.0);
    let breaker = body(None, std::process::id(), &host_name(), 1.0);
    fs::write(&lock, dead()).unwrap();
    fs::write(&recovery, stale).unwrap();
    // B takes over the critical section in the gap.
    let take_over = std::pin::pin!(async { fs::write(&recovery, &breaker).unwrap() });
    let judged = LockVerdict::Abandoned(dead());
    let verdict = block(recover_abandoned_lock(
        &lock,
        "mine",
        &judged,
        30_000.0,
        Some(take_over),
    ))
    .unwrap();
    assert_eq!(verdict, LockRecovery::Live);
    assert_eq!(read(&recovery), breaker);
    assert_eq!(read(&lock), dead());
}

// ── formatEnvValue: what the wizards write is what dotenv reads ────────────

fn read_back(value: &str) -> Object {
    let quoted = format_env_value(Some(value)).unwrap();
    sb_config::dotenv::parse(&format!("KEY={quoted}\nNEXT='kept'\n")).unwrap()
}

#[test]
fn round_trips_j() {
    for value in [
        r"C:\repos\new\x",
        r"C:\Users\rachel\newgame",
        r"C:\",
        concat!("sk-", "ant-a\"b"),
        concat!("sk-", "it's"),
        r#"O'Brien "quoted" C:\new"#,
        r"it's `ticked` C:\path",
        "key#fragment",
        "  padded  ",
        "",
    ] {
        let parsed = read_back(value);
        assert_eq!(get(&parsed, "KEY"), value);
        assert_eq!(get(&parsed, "NEXT"), "kept");
        assert_eq!(len16(&get(&parsed, "KEY")), len16(value));
    }
}

#[test]
fn drops_raw_line_breaks_so_a_value_can_never_add_a_line() {
    assert_eq!(
        pairs(&read_back("value\nINJECTED=true")),
        expected(&[("KEY", "valueINJECTED=true"), ("NEXT", "kept")])
    );
    assert_eq!(format_env_value(None).unwrap(), "''");
}

#[test]
fn refuses_a_value_no_dotenv_quoting_can_carry_unchanged() {
    for value in ["a'b\"c`d", r"it's `x` C:\new"] {
        let refused = format_env_value(Some(value)).unwrap_err();
        assert!(refused.to_string().contains("cannot be stored"));
    }
}

#[test]
fn a_merge_reads_a_quoted_value_ending_in_a_backslash_as_one_line() {
    let existing = "UNITY_PROJECT_PATH='C:\\'\nMY_KEY=kept\nOTHER='x'\n";
    let line = format!(
        "UNITY_PROJECT_PATH={}",
        format_env_value(Some("D:\\Game")).unwrap()
    );
    let updates = parse_env_lines(&[line]).unwrap();
    let result = merge_env_content(existing, &updates, &owned(&["UNITY_PROJECT_PATH"])).unwrap();
    assert_eq!(
        pairs(&sb_config::dotenv::parse(&result.content).unwrap()),
        expected(&[
            ("UNITY_PROJECT_PATH", "D:\\Game"),
            ("MY_KEY", "kept"),
            ("OTHER", "x")
        ])
    );
}

/// Node asks Windows for `toNamespacedPath(p)`, in which `.env.` is a file beside `.env`.
#[cfg(windows)]
#[test]
fn a_name_that_ends_in_a_dot_is_a_file_of_its_own_on_windows() {
    let dir = TempDir::new().unwrap();
    let (plain, dotted) = (dir.join(".env"), dir.join(".env."));
    fs::write(&plain, "A=1\n").unwrap();
    save(&dotted, &["C=3"], &PersistSetupOptions::default()).unwrap();
    assert_eq!(fs::read_to_string(&plain).unwrap(), "A=1\n");
    let written = fs::read_to_string(sb_log::node_fs::named(&dotted)).unwrap();
    assert!(written.contains("C=3"), "{written}");
}
