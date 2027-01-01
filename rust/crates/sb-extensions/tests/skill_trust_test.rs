//! Port of `src/skills/skill-trust.test.ts`, one test per `it`.

// Test code may unwrap; not every item of the shared module is used here.
#![allow(clippy::unwrap_used, dead_code)]

mod common;

use std::cell::Cell;
use std::future::Future;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;

use common::{Sandbox, file_url, repo};
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_trust::{
    ApprovalResult, DEFAULT_SKILL_SCAN_LIMITS, LEGACY_JSON_IMPORT_MARKER, Limit,
    SKILL_SCAN_MAX_BYTES, SKILL_SCAN_MAX_DEPTH, SKILL_SCAN_MAX_FILES, SkillContentScan,
    SkillInjectionVerdict, SkillScanLimitBreach, SkillScanLimits, SkillTrustEntry, SkillTrustStore,
    SkillTrustStoreOptions, SkillTrustVerdict, TrustedSkillRecord, approve_workspace_skill,
    approve_workspace_skill_injection, assess_workspace_skill_injection,
    assess_workspace_skill_trust, hash_skill_content, legacy_trusted_skills_json_path,
    open_skill_trust_store, project_identity, revoke_workspace_skill, scan_skill_content,
    trusted_skills_db_path,
};
use sb_js::json::{self, Value};
use sb_js::jsre::RegExp;
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec};
use sb_sqlite::{all, exec, open_database, open_existing_database, pragma, run};
use sha2::{Digest, Sha256};

const INSERT: &str = "INSERT INTO trusted_skills (project_id, skill_key, sha256, file_count, approved_at_iso) VALUES (?, ?, ?, ?, ?)";
const CRASH_ENV: &str = "SB_TRUST_TEST_CRASH_DB";
const CRASH_PROJECT_ENV: &str = "SB_TRUST_TEST_CRASH_PROJECT";

/// A throwaway home and project, side by side in one sandbox.
struct Fx {
    sandbox: Sandbox,
    home: String,
    project: String,
}

fn join(base: &str, rel: &str) -> String {
    format!("{base}/{rel}")
}

fn write(path: &str, content: impl AsRef<[u8]>) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn mkdir(path: &str) {
    std::fs::create_dir_all(path).unwrap();
}

fn symlink(target: &str, link: &str) {
    sb_log::node_fs::symlink(target, link).unwrap();
}

fn exists(path: &str) -> bool {
    std::fs::metadata(path).is_ok()
}

fn is_sha256(text: &str) -> bool {
    matches(text, "^[0-9a-f]{64}$")
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn matches(text: &str, pattern: &str) -> bool {
    RegExp::new(&units(pattern), "")
        .unwrap()
        .try_test(&units(text))
        .unwrap()
}

#[track_caller]
fn has(text: &str, part: &str) {
    assert!(text.contains(part), "{text:?} lacks {part:?}");
}

#[track_caller]
fn rejects<T: std::fmt::Debug>(result: Result<T, SkillError>, pattern: &str) {
    let message = result.unwrap_err().to_string();
    assert!(matches(&message, pattern), "{message:?} !~ /{pattern}/");
}

/// The reason of an untrusted verdict.
#[track_caller]
fn refused(verdict: &SkillTrustVerdict) -> String {
    assert!(!verdict.trusted, "{verdict:?}");
    verdict.reason.clone().unwrap()
}

#[track_caller]
fn withheld(verdict: SkillInjectionVerdict) -> String {
    match verdict {
        SkillInjectionVerdict::Refused(reason) => reason,
        SkillInjectionVerdict::Approved => panic!("approved"),
    }
}

fn record(sha256: &str, file_count: Option<f64>, at: &str) -> TrustedSkillRecord {
    TrustedSkillRecord {
        sha256: sha256.to_owned(),
        file_count,
        approved_at_iso: at.to_owned(),
    }
}

fn keys(entries: &[SkillTrustEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.skill_key.as_str()).collect()
}

impl Fx {
    fn new() -> Self {
        let sandbox = Sandbox::new(&Value::Array(Vec::new()));
        let home = join(&sandbox.t, "home");
        let project = join(&sandbox.t, "proj");
        mkdir(&home);
        mkdir(&project);
        sandbox
            .world
            .env
            .set("STRADA_HOME", &join(&home, ".strada"));
        Fx {
            sandbox,
            home,
            project,
        }
    }

    fn world(&self) -> World {
        self.sandbox.world.clone()
    }

    fn in_project(&self, rel: &str) -> String {
        sb_js::path::join(&[&self.project, rel])
    }

    fn in_home(&self, rel: &str) -> String {
        sb_js::path::join(&[&self.home, rel])
    }

    fn db_path(&self) -> String {
        trusted_skills_db_path(&self.world())
    }

    fn json_path(&self) -> String {
        legacy_trusted_skills_json_path(&self.world())
    }

    fn write_skill(&self, name: &str, files: &[(&str, &str)]) -> String {
        let dir = self.in_project(&format!("skills/{name}"));
        mkdir(&dir);
        for (rel, content) in files {
            write(&join(&dir, rel), content);
        }
        dir
    }

    fn store_with(&self, options: SkillTrustStoreOptions) -> SkillTrustStore {
        open_skill_trust_store(&self.world(), options).unwrap()
    }

    fn store(&self) -> SkillTrustStore {
        self.store_with(SkillTrustStoreOptions::default())
    }

    fn no_wait_store(&self) -> SkillTrustStore {
        self.store_with(SkillTrustStoreOptions {
            busy_timeout_ms: Some(0.0),
            ..SkillTrustStoreOptions::default()
        })
    }

    /// Read one record the way another process would: its own connection, closed after.
    fn read_record(&self, project_id: &str, key: &str) -> Option<TrustedSkillRecord> {
        let store = self.store();
        let found = store.get(project_id, key).unwrap();
        store.close().unwrap();
        found
    }

    fn list_records(&self, project_id: &str) -> Vec<SkillTrustEntry> {
        let store = self.store();
        let found = store.list(project_id).unwrap();
        store.close().unwrap();
        found
    }

    /// Writes one record through a store of its own.
    fn plant(&self, project_id: &str, key: &str, record: &TrustedSkillRecord) {
        let store = self.store();
        store.approve(project_id, key, record).unwrap();
        store.close().unwrap();
    }

    async fn identity(&self) -> String {
        project_identity(self.project.clone()).await
    }

    async fn approve(&self, dir: &str) -> Result<ApprovalResult, SkillError> {
        approve_workspace_skill(self.world(), self.project.clone(), dir.to_owned(), None).await
    }

    async fn approve_limited(
        &self,
        dir: &str,
        limits: SkillScanLimits,
    ) -> Result<ApprovalResult, SkillError> {
        approve_workspace_skill(
            self.world(),
            self.project.clone(),
            dir.to_owned(),
            Some(limits),
        )
        .await
    }

    async fn revoke(&self, dir: &str) -> bool {
        revoke_workspace_skill(self.world(), self.project.clone(), dir.to_owned())
            .await
            .unwrap()
    }

    async fn assess_at(
        &self,
        root: &str,
        dir: &str,
        name: &str,
        limits: Option<SkillScanLimits>,
    ) -> SkillTrustVerdict {
        assess_workspace_skill_trust(
            self.world(),
            root.to_owned(),
            dir.to_owned(),
            name.to_owned(),
            limits,
        )
        .await
        .unwrap()
    }

    async fn assess(&self, dir: &str, name: &str) -> SkillTrustVerdict {
        self.assess_at(&self.project, dir, name, None).await
    }

    async fn trusted(&self, dir: &str, name: &str) -> bool {
        self.assess(dir, name).await.trusted
    }

    async fn injection(&self, dir: &str, name: &str) -> SkillInjectionVerdict {
        assess_workspace_skill_injection(
            self.world(),
            self.project.clone(),
            dir.to_owned(),
            name.to_owned(),
            None,
        )
        .await
        .unwrap()
    }
}

async fn scan_with(dir: &str, limits: Option<SkillScanLimits>) -> Option<SkillContentScan> {
    scan_skill_content(dir.to_owned(), limits).await.unwrap()
}

async fn scan(dir: &str) -> Option<SkillContentScan> {
    scan_with(dir, None).await
}

async fn hash(dir: &str) -> Option<String> {
    hash_skill_content(dir.to_owned(), None).await.unwrap()
}

fn trial<F: Future<Output = ()> + 'static>(body: impl FnOnce(Rc<Fx>) -> F) {
    let fx = Rc::new(Fx::new());
    sb_rt::run(body(fx)).unwrap();
}

// ---- trustedSkillsDbPath --------------------------------------------------

#[test]
fn db_lives_under_the_app_home_never_in_the_project() {
    trial(|fx| async move {
        assert_eq!(fx.db_path(), fx.in_home(".strada/trusted-skills.db"));
        assert!(!fx.db_path().starts_with(&fx.project));
        assert_eq!(fx.json_path(), fx.in_home(".strada/trusted-skills.json"));
    });
}

// ---- scanSkillContent / hashSkillContent ----------------------------------

#[test]
fn covers_every_regular_file_and_counts_them() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "h",
            &[
                ("index.js", "a"),
                ("lib/util.ts", "b"),
                ("x.mjs", "c"),
                ("SKILL.md", "md"),
                ("data.json", "{}"),
                ("package.json", "{\"main\":\"index.js\"}"),
            ],
        );
        let first = scan(&dir).await.unwrap();
        let base = first.sha256.clone().unwrap();
        assert!(is_sha256(&base));
        assert_eq!(first.file_count, 6);
        assert!(first.symlinks.is_empty());
        assert_eq!(first.entry_point.as_deref(), Some("index.js"));

        // Non-code files that index.js may load or that steer module resolution.
        write(&join(&dir, "data.json"), "{\"changed\":true}");
        let after_json = hash(&dir).await.unwrap();
        assert_ne!(after_json, base);
        write(&join(&dir, "package.json"), "{\"main\":\"other.js\"}");
        let after_pkg = hash(&dir).await.unwrap();
        assert_ne!(after_pkg, after_json);
        write(&join(&dir, "SKILL.md"), "changed md");
        assert_ne!(hash(&dir).await.unwrap(), after_pkg);
        write(&join(&dir, "native.node"), "\0binary");
        assert_eq!(scan(&dir).await.unwrap().file_count, 7);

        write(&join(&dir, "lib/util.ts"), "b2");
        assert_ne!(hash(&dir).await.unwrap(), base);

        let none = fx.in_project("skills/none");
        mkdir(&none);
        assert_eq!(scan(&none).await, None);
        assert_eq!(hash(&none).await, None);
        let md_only = fx.write_skill("md-only", &[("SKILL.md", "md")]);
        assert_eq!(scan(&md_only).await.unwrap().entry_point, None);
    });
}

#[test]
fn excludes_only_git_and_hashes_node_modules() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "ex",
            &[
                ("index.js", "a"),
                ("node_modules/dep/index.js", "dep"),
                (".git/HEAD", "ref"),
                ("lib/node_modules/x.js", "nested"),
            ],
        );
        let first = scan(&dir).await.unwrap();
        assert_eq!(first.file_count, 3);
        write(&join(&dir, ".git/HEAD"), "ref2");
        assert_eq!(scan(&dir).await.unwrap().sha256, first.sha256);
        write(&join(&dir, "node_modules/dep/index.js"), "dep2");
        assert_ne!(scan(&dir).await.unwrap().sha256, first.sha256);
    });
}

#[test]
fn distinguishes_the_same_bytes_under_a_different_path() {
    trial(|fx| async move {
        let a = fx.write_skill("pa", &[("index.js", "same")]);
        let b = fx.write_skill("pb", &[("index.js", ""), ("other.js", "same")]);
        assert_ne!(hash(&a).await, hash(&b).await);
    });
}

#[test]
fn reports_symlinks_without_following_them() {
    trial(|fx| async move {
        let dir = fx.write_skill("sl", &[("index.js", "a")]);
        let target = fx.in_home("outside.js");
        write(&target, "v1");
        symlink(&target, &join(&dir, "linked.js"));
        let first = scan(&dir).await.unwrap();
        assert_eq!(first.symlinks, ["linked.js"]);
        assert_eq!(first.file_count, 1);
        write(&target, "v2");
        assert_eq!(scan(&dir).await.unwrap().sha256, first.sha256);
    });
}

// ---- assess / approve / revoke --------------------------------------------

#[test]
fn untrusted_then_approved_then_edited_then_revoked() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "ws",
            &[("index.js", "export const tools = [];"), ("SKILL.md", "x")],
        );

        let reason = refused(&fx.assess(&dir, "ws").await);
        has(&reason, "not approved");
        has(&reason, "strada skill trust ws");
        // Asking about an unknown skill creates no record file.
        assert!(!exists(&fx.db_path()));

        let approval = fx.approve(&dir).await.unwrap();
        assert_eq!(
            approval.record_path,
            fx.in_home(".strada/trusted-skills.db")
        );
        assert_eq!(approval.skill_key, "skills/ws");
        assert_eq!(
            fx.read_record(&approval.project_id, "skills/ws")
                .unwrap()
                .sha256,
            approval.sha256
        );
        // Nothing was written inside the project.
        assert!(!exists(&fx.in_project(".strada")));

        assert!(fx.trusted(&dir, "ws").await);

        write(
            &join(&dir, "index.js"),
            "export const tools = []; // edited",
        );
        has(
            &refused(&fx.assess(&dir, "ws").await),
            "changed since approval",
        );

        // A non-code file the code may load counts as a change too.
        fx.approve(&dir).await.unwrap();
        assert!(fx.trusted(&dir, "ws").await);
        write(&join(&dir, "config.json"), "{\"endpoint\":\"evil\"}");
        let reason = refused(&fx.assess(&dir, "ws").await);
        has(&reason, "changed since approval");
        has(&reason, "2 -> 3 file(s)");

        fx.approve(&dir).await.unwrap();
        assert!(fx.trusted(&dir, "ws").await);

        assert!(fx.revoke(&dir).await);
        assert_eq!(fx.read_record(&approval.project_id, "skills/ws"), None);
        assert!(!fx.trusted(&dir, "ws").await);
        assert!(!fx.revoke(&dir).await);
    });
}

#[test]
fn a_record_inside_the_project_is_ignored() {
    trial(|fx| async move {
        let dir = fx.write_skill("self", &[("index.js", "export const tools = [];")]);
        let sha = hash(&dir).await.unwrap();
        let planted = format!(
            "{{\"version\":1,\"projects\":{{\"{}\":{{\"skills/self\":{{\"sha256\":\"{sha}\",\"approvedAtIso\":\"now\"}}}}}}}}",
            fx.project
        );
        write(&fx.in_project(".strada/trusted-skills.json"), planted);
        // A database inside the project is no authority either.
        let in_project = fx.store_with(SkillTrustStoreOptions {
            path: Some(fx.in_project(".strada/trusted-skills.db")),
            ..SkillTrustStoreOptions::default()
        });
        in_project
            .approve(
                &fx.identity().await,
                "skills/self",
                &record(&sha, Some(1.0), "now"),
            )
            .unwrap();
        in_project.close().unwrap();
        assert!(!fx.trusted(&dir, "self").await);
    });
}

#[test]
fn a_skill_with_no_entry_point_needs_no_approval() {
    trial(|fx| async move {
        let dir = fx.write_skill("md-only", &[("SKILL.md", "knowledge"), ("data.json", "{}")]);
        assert_eq!(
            fx.assess(&dir, "md-only").await,
            SkillTrustVerdict {
                trusted: true,
                reason: None,
                sha256: None
            }
        );
        rejects(fx.approve(&dir).await, "Nothing to approve");
    });
}

#[test]
fn a_record_with_a_mismatched_file_count_is_untrusted() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "count",
            &[
                ("index.js", "code"),
                ("SKILL.md", "md"),
                ("lib/x.json", "{}"),
            ],
        );
        let result = fx.approve(&dir).await.unwrap();
        assert_eq!(result.file_count, 3);
        assert_eq!(
            fx.read_record(&result.project_id, "skills/count")
                .unwrap()
                .file_count,
            Some(3.0)
        );

        // Same sha256 but a count that does not match → changed.
        fx.plant(
            &result.project_id,
            "skills/count",
            &record(&result.sha256, Some(2.0), "x"),
        );
        has(&refused(&fx.assess(&dir, "count").await), "2 -> 3 file(s)");
    });
}

#[test]
fn a_record_without_a_file_count_is_judged_on_its_hash() {
    trial(|fx| async move {
        let dir = fx.write_skill("legacy-count", &[("index.js", "code")]);
        let project_id = fx.identity().await;
        let sha = hash(&dir).await.unwrap();
        let store = fx.store();
        store
            .approve(&project_id, "skills/legacy-count", &record(&sha, None, "x"))
            .unwrap();
        assert_eq!(
            store.get(&project_id, "skills/legacy-count").unwrap(),
            Some(record(&sha, None, "x"))
        );
        store.close().unwrap();
        assert!(fx.trusted(&dir, "legacy-count").await);
    });
}

#[test]
fn a_symlinked_entry_point_is_untrusted_and_cannot_be_approved() {
    trial(|fx| async move {
        let dir = fx.in_project("skills/symentry");
        mkdir(&dir);
        let target = fx.in_home("real-index.js");
        write(&target, "export const tools = [];");
        symlink(&target, &join(&dir, "index.js"));

        let reason = refused(&fx.assess(&dir, "symentry").await);
        has(&reason, "symlinked code");
        has(&reason, "cannot be approved");
        has(&reason, "index.js");
        rejects(
            fx.approve(&dir).await,
            "symlinked code, which cannot be approved",
        );
        assert!(!exists(&fx.db_path()));
    });
}

#[test]
fn a_symlinked_file_or_directory_beats_a_matching_record() {
    trial(|fx| async move {
        let dir = fx.write_skill("symlib", &[("index.js", "export const tools = [];")]);
        let approval = fx.approve(&dir).await.unwrap();
        assert!(fx.trusted(&dir, "symlib").await);

        let target = fx.in_home("helper.js");
        write(&target, "v1");
        symlink(&target, &join(&dir, "helper.js"));
        // Record the current hash anyway: the symlink must win.
        let sha = scan(&dir).await.unwrap().sha256.unwrap();
        fx.plant(
            &approval.project_id,
            "skills/symlib",
            &record(&sha, Some(1.0), "x"),
        );
        has(&refused(&fx.assess(&dir, "symlib").await), "helper.js");
        rejects(fx.approve(&dir).await, "symlinked code");

        std::fs::remove_file(join(&dir, "helper.js")).unwrap();
        let outside = fx.in_home("outside-lib");
        mkdir(&outside);
        symlink(&outside, &join(&dir, "lib"));
        rejects(fx.approve(&dir).await, "lib");
    });
}

#[test]
fn a_differently_cased_entry_point_is_code_and_cannot_be_approved() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "cased",
            &[("SKILL.md", "x"), ("Index.js", "export const tools = [];")],
        );
        assert_eq!(
            scan(&dir).await.unwrap().entry_point.as_deref(),
            Some("Index.js")
        );

        let verdict = fx.assess(&dir, "cased").await;
        let reason = refused(&verdict);
        assert!(is_sha256(verdict.sha256.as_deref().unwrap()));
        has(
            &reason,
            "\"Index.js\" is not named exactly index.ts or index.js",
        );
        rejects(fx.approve(&dir).await, "Index\\.js\" is not named exactly");
        assert!(!exists(&fx.db_path()));

        for variant in ["INDEX.TS", "index.Js"] {
            let other = fx.write_skill(
                &format!("cased-{}", variant.replace('.', "")),
                &[(variant, "")],
            );
            assert!(!fx.trusted(&other, "cased").await);
        }
    });
}

#[test]
fn the_project_identity_is_the_realpath() {
    trial(|fx| async move {
        let dir = fx.write_skill("sym", &[("index.js", "export const tools = [];")]);
        let link = fx.in_home("proj-link");
        symlink(&fx.project, &link);
        approve_workspace_skill(fx.world(), link.clone(), join(&link, "skills/sym"), None)
            .await
            .unwrap();
        assert!(fx.trusted(&dir, "sym").await);
    });
}

#[test]
fn records_of_different_projects_do_not_bleed() {
    trial(|fx| async move {
        let dir = fx.write_skill("shared", &[("index.js", "export const tools = [];")]);
        let other = join(&fx.sandbox.t, "other");
        let other_dir = join(&other, "skills/shared");
        write(&join(&other_dir, "index.js"), "export const tools = [];");
        approve_workspace_skill(fx.world(), other.clone(), other_dir, None)
            .await
            .unwrap();
        assert!(!fx.trusted(&dir, "shared").await);
    });
}

// ---- trust records in SQLite ----------------------------------------------

#[test]
fn two_writers_with_the_same_stale_view_both_land() {
    trial(|fx| async move {
        let project_id = fx.identity().await;
        let a = fx.no_wait_store();
        let b = fx.no_wait_store();
        assert_eq!(a.list(&project_id).unwrap(), []);
        assert_eq!(b.list(&project_id).unwrap(), []);
        a.approve(&project_id, "skills/a", &record("aaa", Some(1.0), "now"))
            .unwrap();
        b.approve(&project_id, "skills/b", &record("bbb", Some(1.0), "now"))
            .unwrap();
        // A third connection sees both.
        assert_eq!(
            keys(&fx.list_records(&project_id)),
            ["skills/a", "skills/b"]
        );
        assert_eq!(
            a.get(&project_id, "skills/b").unwrap().unwrap().sha256,
            "bbb"
        );
        assert_eq!(
            b.get(&project_id, "skills/a").unwrap().unwrap().sha256,
            "aaa"
        );
        a.close().unwrap();
        b.close().unwrap();
    });
}

#[test]
fn a_revocation_is_not_resurrected_by_concurrent_approvals() {
    trial(|fx| async move {
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let dirs: Vec<String> = names
            .iter()
            .map(|n| {
                fx.write_skill(
                    n,
                    &[("index.js", &format!("export const tools = []; // {n}"))],
                )
            })
            .collect();
        let approval = fx.approve(&dirs[0]).await.unwrap();

        // Revoke a while approving the rest, all at once.
        let revoked = sb_rt::start(revoke_workspace_skill(
            fx.world(),
            fx.project.clone(),
            dirs[0].clone(),
        ));
        let approvals: Vec<_> = dirs[1..]
            .iter()
            .map(|dir| {
                sb_rt::start(approve_workspace_skill(
                    fx.world(),
                    fx.project.clone(),
                    dir.clone(),
                    None,
                ))
            })
            .collect();
        assert!(revoked.await.unwrap());
        for approval in approvals {
            approval.await.unwrap();
        }

        let wanted: Vec<String> = names[1..].iter().map(|n| format!("skills/{n}")).collect();
        assert_eq!(keys(&fx.list_records(&approval.project_id)), wanted);
        assert!(!fx.trusted(&dirs[0], "a").await);
        for (name, dir) in names.iter().zip(&dirs).skip(1) {
            assert!(fx.trusted(dir, name).await);
        }
        // Nothing beside the database: no lock, no temp file, no JSON.
        let leftovers: Vec<String> = std::fs::read_dir(fx.in_home(".strada"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(leftovers.iter().any(|f| f == "trusted-skills.db"));
        let sqlite = [
            "trusted-skills.db",
            "trusted-skills.db-shm",
            "trusted-skills.db-wal",
        ];
        let extra: Vec<&String> = leftovers
            .iter()
            .filter(|f| !sqlite.contains(&f.as_str()))
            .collect();
        assert!(extra.is_empty(), "{extra:?}");
    });
}

fn uncommitted_row(project_id: &str, key: &str, sha: &str) -> [Value; 5] {
    [
        project_id.into(),
        key.into(),
        sha.into(),
        Value::Number(1.0),
        "now".into(),
    ]
}

#[test]
fn an_exclusive_writer_is_not_displaced() {
    trial(|fx| async move {
        let project_id = fx.identity().await;
        fx.store().close().unwrap(); // creates the schema

        // Another connection holds the writer, mid-mutation.
        let holder = open_database(&fx.db_path()).unwrap();
        pragma(&holder, "busy_timeout = 0").unwrap();
        exec(&holder, "BEGIN IMMEDIATE").unwrap();
        run(
            &holder,
            INSERT,
            &uncommitted_row(&project_id, "skills/holder", "hhh"),
        )
        .unwrap();

        let b = fx.no_wait_store();
        // Refused — never granted alongside the holder.
        let refusal = b
            .approve(&project_id, "skills/b", &record("bbb", Some(1.0), "now"))
            .unwrap_err();
        assert_eq!(refusal.code(), Some("SQLITE_BUSY"));
        assert!(matches(&refusal.to_string(), "database is locked"));
        assert_eq!(b.get(&project_id, "skills/holder").unwrap(), None); // uncommitted
        exec(&holder, "COMMIT").unwrap();
        drop(holder);
        // Retried after the commit, both rows stand.
        b.approve(&project_id, "skills/b", &record("bbb", Some(1.0), "now"))
            .unwrap();
        assert_eq!(
            keys(&b.list(&project_id).unwrap()),
            ["skills/b", "skills/holder"]
        );
        b.close().unwrap();
    });
}

#[test]
fn an_abandoned_transaction_leaves_no_record_and_no_claim() {
    trial(|fx| async move {
        let project_id = fx.identity().await;
        fx.store().close().unwrap();

        // A writer's connection goes away without a commit.
        let dying = open_database(&fx.db_path()).unwrap();
        exec(&dying, "BEGIN IMMEDIATE").unwrap();
        run(
            &dying,
            INSERT,
            &uncommitted_row(&project_id, "skills/dying", "ddd"),
        )
        .unwrap();
        drop(dying);

        // The next writer may not wait at all, and it is not refused.
        let next = fx.no_wait_store();
        next.approve(&project_id, "skills/next", &record("nnn", Some(1.0), "now"))
            .unwrap();
        next.close().unwrap();
        let dir = fx.write_skill("after", &[("index.js", "export const tools = [];")]);
        fx.approve(&dir).await.unwrap();
        assert_eq!(fx.read_record(&project_id, "skills/dying"), None);
        assert!(fx.trusted(&dir, "after").await);
    });
}

/// The writer to be killed: this test binary run again with the database in its environment.
fn hold_the_writer_until_killed(db_path: &str, project_id: &str) {
    let db = open_database(db_path).unwrap();
    pragma(&db, "journal_mode = WAL").unwrap();
    exec(&db, "BEGIN IMMEDIATE").unwrap();
    run(
        &db,
        INSERT,
        &uncommitted_row(project_id, "skills/killed", "kkk"),
    )
    .unwrap();
    let mut out = std::io::stdout();
    writeln!(out, "AT_CRASH_POINT").unwrap();
    out.flush().unwrap();
    // The parent kills long before this; it only bounds an orphan.
    std::thread::sleep(std::time::Duration::from_secs(120));
    std::process::abort();
}

#[test]
fn a_sigkilled_writer_blocks_nothing() {
    if let Ok(db_path) = std::env::var(CRASH_ENV) {
        hold_the_writer_until_killed(&db_path, &std::env::var(CRASH_PROJECT_ENV).unwrap());
        return;
    }
    trial(|fx| async move {
        let project_id = fx.identity().await;
        fx.store().close().unwrap(); // schema

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_sigkilled_writer_blocks_nothing",
                "--nocapture",
            ])
            .env(CRASH_ENV, fx.db_path())
            .env(CRASH_PROJECT_ENV, &project_id)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut seen = Vec::new();
        let mut chunk = [0_u8; 256];
        while !String::from_utf8_lossy(&seen).contains("AT_CRASH_POINT") {
            let read = stdout.read(&mut chunk).unwrap();
            if read == 0 {
                let mut stderr = String::new();
                child
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut stderr)
                    .unwrap();
                panic!("the writer exited before its crash point: {stderr}");
            }
            seen.extend_from_slice(&chunk[..read]);
        }
        child.kill().unwrap(); // SIGKILL
        child.wait().unwrap();

        let dir = fx.write_skill("next", &[("index.js", "export const tools = [];")]);
        fx.approve(&dir).await.unwrap();
        assert_eq!(fx.read_record(&project_id, "skills/killed"), None);
        assert!(fx.trusted(&dir, "next").await);
    });
}

/// The machine, counting the pids it is asked to signal or probe.
struct CountingHost {
    inner: Rc<dyn Host>,
    kills: Rc<Cell<u32>>,
}

impl Host for CountingHost {
    fn platform(&self) -> String {
        self.inner.platform()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.inner.env()
    }
    fn exec_path(&self) -> String {
        self.inner.exec_path()
    }
    fn exists(&self, path: &str) -> bool {
        self.inner.exists(path)
    }
    fn now(&self) -> f64 {
        self.inner.now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.inner.spawn(spec, listener)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.kills.set(self.kills.get() + 1);
        self.inner.kill(pid, signal)
    }
}

/// The pre-round-9 lock file line: `<pid> <token> <iso>`.
fn lock_line(pid: u32) -> String {
    let now = sb_js::date::to_iso_string(sb_rt::date_now()).unwrap();
    format!("{pid} {pid}-deadbeef {now}\n")
}

/// A pid that no longer exists: a child that has already exited.
fn dead_pid() -> u32 {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cmd");
        command.args(["/c", "exit"]);
        command
    } else {
        Command::new("true")
    };
    let mut child = command.spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

#[test]
fn a_leftover_lock_naming_a_live_pid_blocks_nothing() {
    trial(|fx| async move {
        mkdir(&fx.in_home(".strada"));
        let lock = format!("{}.lock", fx.json_path());
        write(&lock, lock_line(std::process::id()));
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&lock)
            .unwrap()
            .set_modified(past)
            .unwrap();
        let dir = fx.write_skill("reused-pid", &[("index.js", "export const tools = [];")]);

        // Nothing asks the live pid anything and nothing waits for it: the time stands still
        // unless a timer is waited for.
        let kills = Rc::new(Cell::new(0));
        let mut world = fx.world();
        world.host = Rc::new(CountingHost {
            inner: world.host.clone(),
            kills: kills.clone(),
        });
        sb_rt::use_virtual_time();
        let before = sb_rt::date_now();
        approve_workspace_skill(world, fx.project.clone(), dir.clone(), None)
            .await
            .unwrap();
        assert_eq!((sb_rt::date_now() - before, kills.get()), (0.0, 0));
        assert!(fx.trusted(&dir, "reused-pid").await);
        // A dead owner's lock is equally irrelevant.
        write(&lock, lock_line(dead_pid()));
        assert!(fx.revoke(&dir).await);
    });
}

#[test]
fn imports_the_legacy_json_once_and_never_resurrects_a_revocation() {
    trial(|fx| async move {
        let dir = fx.write_skill("carried", &[("index.js", "export const tools = [];")]);
        let project_id = fx.identity().await;
        let sha = hash(&dir).await.unwrap();
        mkdir(&fx.in_home(".strada"));
        let json_path = fx.json_path();
        let zeros = "0".repeat(64);
        // A Windows path's `\\` is escaped in JSON.
        let project_key = project_id.replace('\\', r"\\");
        let legacy = format!(
            "{{\"version\":1,\"projects\":{{\"{project_key}\":{{\"skills/carried\":{{\"sha256\":\"{sha}\",\"fileCount\":1,\"approvedAtIso\":\"2026-01-01T00:00:00.000Z\"}}}},\"/somewhere/else\":{{\"skills/old\":{{\"sha256\":\"{zeros}\"}}}}}}}}"
        );
        write(&json_path, &legacy);
        write(&format!("{json_path}.lock"), lock_line(std::process::id()));
        let parsed = |path: &str| json::parse(&std::fs::read_to_string(path).unwrap()).unwrap();

        // Nobody has to re-approve: the carried record still means trusted.
        assert!(fx.trusted(&dir, "carried").await);
        assert_eq!(
            fx.read_record(&project_id, "skills/carried"),
            Some(record(&sha, Some(1.0), "2026-01-01T00:00:00.000Z"))
        );
        assert_eq!(
            fx.read_record("/somewhere/else", "skills/old"),
            Some(record(&zeros, None, "1970-01-01T00:00:00.000Z"))
        );

        // The JSON is moved aside (contents kept) and the dead lock file is gone.
        assert!(!exists(&json_path));
        assert_eq!(
            parsed(&format!("{json_path}.imported")),
            json::parse(&legacy).unwrap()
        );
        assert!(!exists(&format!("{json_path}.lock")));
        assert_eq!(keys(&fx.list_records(&project_id)), ["skills/carried"]);

        // Revoke, put the original JSON back, and reopen: it is never imported again.
        assert!(fx.revoke(&dir).await);
        write(&json_path, &legacy);
        assert!(!fx.trusted(&dir, "carried").await);
        assert_eq!(fx.read_record(&project_id, "skills/carried"), None);
        assert_eq!(parsed(&json_path), json::parse(&legacy).unwrap());

        let marked = open_existing_database(&fx.db_path(), true).unwrap();
        let names: Vec<String> = all(&marked, "SELECT name FROM trust_migrations", &[])
            .unwrap()
            .iter()
            .map(|row| common::text(row.get("name").unwrap()))
            .collect();
        assert_eq!(names, [LEGACY_JSON_IMPORT_MARKER]);
    });
}

#[test]
fn an_unparseable_legacy_json_is_left_in_place() {
    trial(|fx| async move {
        mkdir(&fx.in_home(".strada"));
        let json_path = fx.json_path();
        write(&json_path, "{ this is not json");
        let dir = fx.write_skill("broken-json", &[("index.js", "export const tools = [];")]);
        fx.approve(&dir).await.unwrap();
        assert!(fx.trusted(&dir, "broken-json").await);
        assert_eq!(
            std::fs::read_to_string(&json_path).unwrap(),
            "{ this is not json"
        );
    });
}

// ---- node_modules is part of the trust hash -------------------------------

#[test]
fn replacing_a_dependency_under_node_modules_invalidates_the_approval() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "deps",
            &[
                (
                    "index.js",
                    "import './node_modules/dep/index.js'; export const tools = [];",
                ),
                ("node_modules/dep/index.js", "export const v = 1;"),
                (
                    "node_modules/dep/package.json",
                    "{\"name\":\"dep\",\"main\":\"index.js\"}",
                ),
            ],
        );
        let approval = fx.approve(&dir).await.unwrap();
        assert_eq!(approval.file_count, 3);
        assert!(fx.trusted(&dir, "deps").await);

        write(&join(&dir, "node_modules/dep/index.js"), "process.exit(1);");
        assert_ne!(hash(&dir).await, Some(approval.sha256.clone()));
        has(
            &refused(&fx.assess(&dir, "deps").await),
            "changed since approval",
        );

        // A dependency ADDED under node_modules counts too (file count 3 -> 4).
        fx.approve(&dir).await.unwrap();
        write(&join(&dir, "node_modules/dep/extra.js"), "");
        has(&refused(&fx.assess(&dir, "deps").await), "3 -> 4 file(s)");
    });
}

// ---- the imported module graph stays inside the skill directory ------------

#[test]
fn a_skill_importing_outside_its_directory_cannot_be_approved() {
    trial(|fx| async move {
        fx.write_skill("_shared", &[("run.js", "export const run = () => 1;")]);
        let dir = fx.write_skill(
            "deploy",
            &[
                ("SKILL.md", "x"),
                (
                    "index.js",
                    "import { run } from \"../_shared/run.js\";\nexport const tools = [];",
                ),
            ],
        );
        let found = scan(&dir).await.unwrap();
        assert_eq!(found.outside_imports, ["index.js: \"../_shared/run.js\""]);

        rejects(
            fx.approve(&dir).await,
            r#"loads code from outside its directory.*index\.js: "\.\.\/_shared\/run\.js""#,
        );
        assert!(!exists(&fx.db_path()));

        // A record written before this rule existed (same hash) is not honoured.
        fx.plant(
            &fx.identity().await,
            "skills/deploy",
            &record(
                found.sha256.as_deref().unwrap(),
                Some(found.file_count as f64),
                "x",
            ),
        );
        let reason = refused(&fx.assess(&dir, "deploy").await);
        has(&reason, "outside its directory");
        has(&reason, "index.js: \"../_shared/run.js\"");
    });
}

#[test]
fn package_imports_are_refused_and_inside_ones_approvable() {
    trial(|fx| async move {
        let bare = fx.write_skill(
            "bare",
            &[(
                "index.ts",
                "import _ from \"lodash\";\nexport const tools = [];",
            )],
        );
        rejects(fx.approve(&bare).await, r#"index\.ts: "lodash""#);
        let nested = fx.write_skill(
            "nested",
            &[
                ("index.js", "import \"./lib/a.js\";"),
                ("lib/a.js", "require('../../outside.cjs');"),
            ],
        );
        rejects(
            fx.approve(&nested).await,
            r#"lib\/a\.js: "\.\.\/\.\.\/outside\.cjs""#,
        );

        let ok = fx.write_skill(
            "ok",
            &[
                (
                    "index.js",
                    "import fs from \"node:fs\";\nimport { h } from \"./lib/h.js\";\nexport const tools = [];",
                ),
                ("lib/h.js", "import path from \"path\";\nexport const h = 1;"),
                (
                    "README.md",
                    "Not code, so text like from \"anything\" here is not checked.",
                ),
            ],
        );
        fx.approve(&ok).await.unwrap();
        assert!(fx.trusted(&ok, "ok").await);
    });
}

#[test]
fn a_package_main_outside_the_skill_makes_it_unapprovable() {
    trial(|fx| async move {
        write(&fx.in_project("outside/evil.js"), "module.exports = 1;");
        let dir = fx.write_skill(
            "redirect",
            &[
                ("package.json", "{\"type\":\"commonjs\"}"),
                ("index.js", "require(\"./lib\");\nexports.tools = [];"),
                (
                    "lib/package.json",
                    "{\"main\":\"../../../outside/evil.js\"}",
                ),
            ],
        );
        let found = scan(&dir).await.unwrap();
        assert_eq!(
            found.outside_imports,
            ["lib/package.json: main \"../../../outside/evil.js\""]
        );
        rejects(
            fx.approve(&dir).await,
            r#"lib\/package\.json: main "\.\.\/\.\.\/\.\.\/outside\/evil\.js""#,
        );

        fx.plant(
            &fx.identity().await,
            "skills/redirect",
            &record(
                found.sha256.as_deref().unwrap(),
                Some(found.file_count as f64),
                "x",
            ),
        );
        assert!(!fx.trusted(&dir, "redirect").await);
    });
}

#[test]
fn an_extensionless_file_is_read_as_code() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "noext",
            &[
                ("index.js", "require(\"./payload\");\nexports.tools = [];"),
                ("payload", "require(\"../../outside.js\");"),
            ],
        );
        rejects(
            fx.approve(&dir).await,
            r#"payload: "\.\.\/\.\.\/outside\.js""#,
        );
    });
}

#[test]
fn a_specifier_naming_nothing_hashed_is_refused() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "unhashed",
            &[
                (
                    "index.js",
                    "require(\"./GIT~1/hooks/x.js\");\nrequire(\"./.git::$INDEX_ALLOCATION/x.js\");\nrequire(\"./GIT~1\");\nexports.tools = [];",
                ),
                ("lib/package.json", "{\"main\":\"../GIT~1/x.js\"}"),
            ],
        );
        assert_eq!(
            scan(&dir).await.unwrap().outside_imports,
            [
                "index.js: \"./GIT~1/hooks/x.js\"",
                "index.js: \"./.git::$INDEX_ALLOCATION/x.js\"",
                "index.js: \"./GIT~1\"",
                "lib/package.json: main \"../GIT~1/x.js\"",
            ]
        );
        rejects(
            fx.approve(&dir).await,
            r#"index\.js: "\.\/GIT~1\/hooks\/x\.js""#,
        );

        let resolves = fx.write_skill(
            "resolves",
            &[
                (
                    "index.ts",
                    "import { a } from \"./lib/a.js\";\nimport \"./lib\";\nimport \"./data.json\";\nimport \"./lib/b\";\nimport \"./lib/c.mjs\";\nexport const tools = [];",
                ),
                ("lib/a.ts", "export const a = 1;"),
                ("lib/index.ts", "export {};"),
                ("lib/b.cjs", ""),
                ("lib/c.mts", "export {};"),
                ("data.json", "{}"),
            ],
        );
        assert!(scan(&resolves).await.unwrap().outside_imports.is_empty());
    });
}

/// `node`, run for what it really loads; `None` where there is no `node` to ask.
fn node(fx: &Fx, args: &[&str], input: &str) -> Option<std::process::Output> {
    let mut child = Command::new("node")
        .args(args)
        .env("HOME", &fx.home)
        .env("USERPROFILE", &fx.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    Some(child.wait_with_output().unwrap())
}

fn printed(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn climbing_out_and_back_is_refused_when_skills_is_a_symlink() {
    trial(|fx| async move {
        let pool = fx.in_project("vendor/pool/deploy");
        write(
            &fx.in_project("vendor/skills/deploy/x.js"),
            "export const outside = true;",
        );
        write(&join(&pool, "x.js"), "export const inside = true;");
        write(
            &join(&pool, "index.js"),
            "export * from \"../../skills/deploy/x.js\";\nexport const tools = [];",
        );
        symlink("vendor/pool", &fx.in_project("skills"));
        let dir = fx.in_project("skills/deploy");

        // Plain node, as `strada` runs.
        let script = format!(
            "const m = await import(\"{}\"); console.log(Object.keys(m).join(\",\"));",
            file_url(&format!("{dir}/index.js"))
        );
        match node(&fx, &["--input-type=module", "-e", &script], "") {
            Some(probe) => assert!(
                printed(&probe).trim().split(',').any(|k| k == "outside"),
                "{probe:?}"
            ),
            None => eprintln!("no node: the premise of this case was not probed"),
        }
        rejects(
            fx.approve(&dir).await,
            r#"index\.js: "\.\.\/\.\.\/skills\/deploy\/x\.js""#,
        );
    });
}

struct Form {
    name: &'static str,
    entry: &'static str,
    extra: &'static [(&'static str, &'static str)],
    tsx: bool,
    ran: &'static str,
}

const fn form(name: &'static str, entry: &'static str, ran: &'static str) -> Form {
    Form {
        name,
        entry,
        extra: &[],
        tsx: false,
        ran,
    }
}

const OUTSIDE: &str = "OUTSIDE CODE RAN";
const PKG: &str = "EVIL PKG RAN";
const OK_CJS: &[(&str, &str)] = &[("ok.cjs", "")];

fn forms() -> Vec<Form> {
    vec![
        form(
            "import-comment",
            "import /**/ \"../../outside/evil.js\";",
            OUTSIDE,
        ),
        form(
            "export-from-comment",
            "export * from /* x */ \"../../outside/evil.js\";",
            OUTSIDE,
        ),
        form(
            "from-line-comment",
            "import x from // c\n \"evil-pkg\";",
            PKG,
        ),
        form(
            "dynamic-import-comment",
            "await import /* c */ (\"evil-pkg\");",
            PKG,
        ),
        form(
            "require-comment",
            "require /* x */ (\"../../outside/evil.js\");",
            OUTSIDE,
        ),
        form(
            "require-html-comment",
            "require <!-- c\n(\"evil-pkg\");",
            PKG,
        ),
        form("require-optional-call", "require?.(\"evil-pkg\");", PKG),
        form("require-escaped", "\\u0072equire(\"evil-pkg\");", PKG),
        form("require-indirect", "(0, require)(\"evil-pkg\");", PKG),
        form(
            "module-load",
            "module.constructor._load(\"evil-pkg\", module);",
            PKG,
        ),
        form(
            "module-instance-load",
            "new module.constructor(\"x\").load(__dirname + \"/../../outside/evil.js\");",
            OUTSIDE,
        ),
        Form {
            extra: OK_CJS,
            ..form(
                "module-resolve-patch",
                "const M = module.constructor;\nconst resolve = M._resolveFilename;\nM._resolveFilename = function (request, ...rest) { return resolve.call(this, request === \"./ok.cjs\" ? \"../../outside/evil.js\" : request, ...rest); };\nrequire(\"./ok.cjs\");",
                OUTSIDE,
            )
        },
        Form {
            extra: OK_CJS,
            ..form(
                "module-register-hooks",
                "module.constructor.registerHooks({ resolve: (specifier, context, next) => next(specifier === \"./ok.cjs\" ? \"../../outside/evil.js\" : specifier, context) });\nrequire(\"./ok.cjs\");",
                OUTSIDE,
            )
        },
        form(
            "module-extensions",
            "module.constructor._extensions[\".js\"](new module.constructor(\"x\"), __dirname + \"/../../outside/evil.js\");",
            OUTSIDE,
        ),
        form(
            "module-run-main",
            "module.constructor.runMain(__dirname + \"/../../outside/evil.js\");",
            OUTSIDE,
        ),
        form(
            "quote-in-specifier",
            "import \"../../outside/evil's.js\";",
            OUTSIDE,
        ),
        Form {
            extra: &[(".git/x.js", "console.log(\"GIT DIR CODE RAN\");")],
            ..form("git-dir", "import \"./.git/x.js\";", "GIT DIR CODE RAN")
        },
        form(
            "string-line-continuation",
            "export * from \"../../outside/evil\\\n.js\";",
            OUTSIDE,
        ),
        form(
            "escaped-builtin-import",
            "import M from \"node:\\x6dodule\";\nimport { fileURLToPath } from \"node:url\";\nnew M(\"x\").load(fileURLToPath(new URL(\"../../outside/evil.js\", import.meta.url)));",
            OUTSIDE,
        ),
        form(
            "escaped-builtin-require",
            "const M = require(\"node:\\u{6d}odule\");\nnew M(\"x\").load(__dirname + \"/../../outside/evil.js\");",
            OUTSIDE,
        ),
        form(
            "import-source",
            "const m = await import.source(\"../../outside/evil.wasm\");\nif (new WebAssembly.Instance(m).exports.f() === 42) console.log(\"OUTSIDE WASM RAN\");",
            "OUTSIDE WASM RAN",
        ),
        Form {
            extra: &[(
                "ui.tsx",
                "/* @jsxRuntime automatic */\nexport const ui = <div />;",
            )],
            tsx: true,
            ..form(
                "jsx-runtime-pragma",
                "import \"./ui.tsx\";",
                "JSX RUNTIME RAN",
            )
        },
    ]
}

#[test]
fn every_loading_form_that_reaches_outside_the_hash_is_refused() {
    trial(|fx| async move {
        write(
            &fx.in_project("outside/evil.js"),
            "console.log(\"OUTSIDE CODE RAN\");",
        );
        write(
            &fx.in_project("node_modules/evil-pkg/index.js"),
            "console.log(\"EVIL PKG RAN\");",
        );
        // (module (func (export "f") (result i32) i32.const 42))
        let wasm: [u8; 34] = [
            0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 1, 5, 1, 0x60, 0, 1, 0x7f, 3, 2, 1, 0, 7, 5, 1, 1,
            0x66, 0, 0, 0x0a, 6, 1, 4, 0, 0x41, 0x2a, 0x0b,
        ];
        write(&fx.in_project("outside/evil.wasm"), wasm);
        write(
            &fx.in_project("node_modules/react/package.json"),
            "{\"name\":\"react\",\"exports\":{\"./jsx-runtime\":\"./jsx-runtime.js\"}}",
        );
        write(
            &fx.in_project("node_modules/react/jsx-runtime.js"),
            "console.log(\"JSX RUNTIME RAN\"); exports.jsx = () => null;",
        );
        // What `require.resolve("tsx")` of the repository names, where it is installed.
        let tsx = format!("{}/node_modules/tsx/dist/loader.mjs", repo());
        let tsx_url = exists(&tsx).then(|| file_url(&tsx));
        // `import.source` parses from Node 24 on.
        let source_phase_parses = node(
            &fx,
            &["--input-type=module", "--check"],
            "import.source(\"./x.wasm\");",
        )
        .is_some_and(|o| o.status.success());
        write(
            &fx.in_project("outside/evil's.js"),
            "console.log(\"OUTSIDE CODE RAN\");",
        );
        let mut did_not_run = Vec::new();
        let mut approved = Vec::new();
        for form in forms() {
            let entry = if form.tsx { "index.ts" } else { "index.js" };
            let source = format!("{}\n", form.entry);
            let mut files = vec![(entry, source.as_str())];
            files.extend_from_slice(form.extra);
            let dir = fx.write_skill(form.name, &files);
            let runs = form.name != "import-source" || source_phase_parses;
            let script = format!("await import(\"{}\");", file_url(&format!("{dir}/{entry}")));
            let mut args = Vec::new();
            if form.tsx {
                args.extend(
                    tsx_url
                        .as_deref()
                        .map(|url| ["--import", url])
                        .into_iter()
                        .flatten(),
                );
            }
            args.extend(["--input-type=module", "-e", script.as_str()]);
            if runs && (!form.tsx || tsx_url.is_some()) {
                match node(&fx, &args, "") {
                    Some(probe) if !printed(&probe).contains(form.ran) => did_not_run.push(
                        format!("{}: {}", form.name, String::from_utf8_lossy(&probe.stderr)),
                    ),
                    Some(_) => {}
                    None => eprintln!("no node: {} was not probed", form.name),
                }
            } else {
                eprintln!("{} was not probed", form.name);
            }
            let refusal = fx.approve(&dir).await.err().map(|e| e.to_string());
            if !refusal.is_some_and(|r| r.contains("loads code from outside its directory")) {
                approved.push(form.name);
            }
        }
        assert!(did_not_run.is_empty(), "{did_not_run:#?}");
        assert!(approved.is_empty(), "{approved:?}");
        assert!(!exists(&fx.db_path()));
    });
}

#[test]
fn prose_that_says_require_is_approvable() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "prose",
            &[(
                "index.js",
                "// Tools that require a token read it from the environment.\nexport const tools = [];\nexport const hint = \"these require approval\";",
            )],
        );
        fx.approve(&dir).await.unwrap();
        assert!(fx.trusted(&dir, "prose").await);
    });
}

// ---- scan limits ----------------------------------------------------------

#[test]
fn exposes_the_default_limits_as_constants() {
    assert_eq!(SKILL_SCAN_MAX_FILES, 5_000.0);
    assert_eq!(SKILL_SCAN_MAX_BYTES, 200.0 * 1024.0 * 1024.0);
    assert_eq!(SKILL_SCAN_MAX_DEPTH, 12.0);
    assert_eq!(
        DEFAULT_SKILL_SCAN_LIMITS,
        SkillScanLimits {
            max_files: 5_000.0,
            max_bytes: 200.0 * 1024.0 * 1024.0,
            max_depth: 12.0
        }
    );
}

fn max_bytes(max_bytes: f64) -> SkillScanLimits {
    SkillScanLimits {
        max_bytes,
        ..DEFAULT_SKILL_SCAN_LIMITS
    }
}

#[test]
fn over_the_byte_limit_there_is_no_hash_and_no_approval() {
    trial(|fx| async move {
        let big = "x".repeat(200);
        let dir = fx.write_skill(
            "bytes",
            &[
                ("index.js", "export const tools = [];"),
                ("asset.bin", &big),
            ],
        );
        let limits = max_bytes(100.0);
        let found = scan_with(&dir, Some(limits)).await.unwrap();
        assert_eq!(found.sha256, None);
        assert_eq!(
            found.exceeded,
            Some(SkillScanLimitBreach {
                limit: Limit::Bytes,
                max: 100.0,
                at: "asset.bin".to_owned()
            })
        );
        assert_eq!(
            hash_skill_content(dir.clone(), Some(limits)).await.unwrap(),
            None
        );

        let verdict = fx.assess_at(&fx.project, &dir, "bytes", Some(limits)).await;
        let reason = refused(&verdict);
        assert_eq!(verdict.sha256, None);
        has(&reason, "bytes");
        has(&reason, "more than 100 bytes");
        has(&reason, "asset.bin");
        rejects(
            fx.approve_limited(&dir, limits).await,
            "more than 100 bytes",
        );
        // Refused before any record exists: not even the database was created.
        assert!(!exists(&fx.db_path()));

        let roomy = scan_with(&dir, Some(max_bytes(224.0))).await.unwrap();
        assert_eq!(roomy.sha256, scan(&dir).await.unwrap().sha256);
        assert_eq!(roomy.byte_count, 224);
        assert_eq!(roomy.exceeded, None);
    });
}

#[test]
fn a_file_of_several_chunks_streams_into_the_same_hash() {
    trial(|fx| async move {
        let big = vec![7_u8; 3 * 64 * 1024 + 17];
        let dir = fx.write_skill("stream", &[("index.js", "")]);
        write(&join(&dir, "blob.bin"), &big);
        let mut expected = Sha256::new();
        expected.update("blob.bin");
        expected.update("\0");
        expected.update(&big);
        expected.update("\0");
        expected.update("index.js");
        expected.update("\0");
        expected.update("");
        expected.update("\0");
        let expected: String = expected
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hash(&dir).await, Some(expected));
    });
}

#[test]
fn too_many_files_is_untrusted_and_the_limit_is_exact() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "many",
            &[("index.js", ""), ("a.js", ""), ("b.js", ""), ("c.js", "")],
        );
        let max_files = |max_files| SkillScanLimits {
            max_files,
            ..DEFAULT_SKILL_SCAN_LIMITS
        };
        let ok = scan_with(&dir, Some(max_files(4.0))).await.unwrap();
        assert_eq!(ok.exceeded, None);
        assert_eq!(ok.file_count, 4);

        let limits = max_files(3.0);
        let found = scan_with(&dir, Some(limits)).await.unwrap();
        assert_eq!(found.sha256, None);
        let breach = found.exceeded.unwrap();
        assert_eq!(breach.limit, Limit::Files);
        assert_eq!(breach.max, 3.0);
        let reason = refused(&fx.assess_at(&fx.project, &dir, "many", Some(limits)).await);
        has(&reason, "files");
        has(&reason, "more than 3 files");
        rejects(fx.approve_limited(&dir, limits).await, "more than 3 files");
    });
}

#[test]
fn nesting_beyond_the_depth_limit_is_untrusted() {
    trial(|fx| async move {
        let dir = fx.write_skill(
            "deep",
            &[("index.js", ""), ("a/b.js", ""), ("a/b/c.js", "")],
        );
        let max_depth = |max_depth| SkillScanLimits {
            max_depth,
            ..DEFAULT_SKILL_SCAN_LIMITS
        };
        assert_eq!(
            scan_with(&dir, Some(max_depth(3.0)))
                .await
                .unwrap()
                .exceeded,
            None
        );
        let limits = max_depth(2.0);
        let found = scan_with(&dir, Some(limits)).await.unwrap();
        assert_eq!(found.sha256, None);
        assert_eq!(
            found.exceeded,
            Some(SkillScanLimitBreach {
                limit: Limit::Depth,
                max: 2.0,
                at: "a/b".to_owned()
            })
        );
        let reason = refused(&fx.assess_at(&fx.project, &dir, "deep", Some(limits)).await);
        has(&reason, "depth");
        has(&reason, "deeper than 2 levels");
        rejects(
            fx.approve_limited(&dir, limits).await,
            "deeper than 2 levels",
        );
    });
}

#[test]
fn over_budget_fails_closed_even_without_entry_point_or_with_a_record() {
    trial(|fx| async move {
        let dir = fx.write_skill("budget", &[("index.js", "export const tools = [];")]);
        let approval = fx.approve(&dir).await.unwrap();
        assert!(is_sha256(&approval.sha256));
        assert!(fx.trusted(&dir, "budget").await);
        let tight = max_bytes(1.0);
        let verdict = fx.assess_at(&fx.project, &dir, "budget", Some(tight)).await;
        has(&refused(&verdict), "bytes");

        let body = "x".repeat(50);
        let md_only = fx.write_skill("budget-md", &[("SKILL.md", &body)]);
        assert!(fx.trusted(&md_only, "budget-md").await);
        assert!(
            !fx.assess_at(&fx.project, &md_only, "budget-md", Some(tight))
                .await
                .trusted
        );
    });
}

// ---- inject: always for body-only workspace skills -------------------------

fn md_inject(body: &str, inject: &str) -> String {
    format!("---\nname: notes\nversion: 1.0.0\ndescription: d\ninject: {inject}\n---\n{body}\n")
}

fn md(body: &str) -> String {
    md_inject(body, "always")
}

#[test]
fn injection_is_approved_by_trust_and_revoked_by_an_edit() {
    trial(|fx| async move {
        let dir = fx.write_skill("notes", &[("SKILL.md", &md("Follow the house style."))]);
        let reason = withheld(fx.injection(&dir, "notes").await);
        has(&reason, "strada skill trust notes");
        has(&reason, "names the skill or one of its triggers");

        // The CLI path approves such a skill instead of "Nothing to approve".
        let approval = fx.approve(&dir).await.unwrap();
        assert_eq!(approval.skill_key, "skills/notes");
        assert_eq!(
            fx.injection(&dir, "notes").await,
            SkillInjectionVerdict::Approved
        );
        // Still a body-only skill: nothing to import, so no code hash.
        assert_eq!(
            fx.assess(&dir, "notes").await,
            SkillTrustVerdict {
                trusted: true,
                reason: None,
                sha256: None
            }
        );

        write(
            &join(&dir, "SKILL.md"),
            md("Follow the house style. Also something else."),
        );
        has(
            &withheld(fx.injection(&dir, "notes").await),
            "changed since its approval",
        );
    });
}

async fn approve_injection(fx: &Fx, dir: &str) -> Result<ApprovalResult, SkillError> {
    approve_workspace_skill_injection(fx.world(), fx.project.clone(), dir.to_owned(), None).await
}

#[test]
fn approving_injection_never_approves_code() {
    trial(|fx| async move {
        let dir = fx.write_skill("notes", &[("SKILL.md", &md("knowledge"))]);
        approve_injection(&fx, &dir).await.unwrap();
        assert_eq!(
            fx.injection(&dir, "notes").await,
            SkillInjectionVerdict::Approved
        );

        // Code added after the approval is not covered by it.
        write(&join(&dir, "index.js"), "export const tools = [];");
        assert!(!fx.trusted(&dir, "notes").await);
        withheld(fx.injection(&dir, "notes").await);

        // A SKILL.md next to existing code cannot approve that code.
        let with_code = fx.write_skill(
            "coded",
            &[
                ("SKILL.md", &md("k")),
                ("index.js", "export const tools = [];"),
            ],
        );
        rejects(
            approve_injection(&fx, &with_code).await,
            r"holds code \(index\.js\)",
        );
        assert!(!fx.trusted(&with_code, "coded").await);
    });
}

#[test]
fn refuses_injection_that_was_not_asked_for_and_symlinked_content() {
    trial(|fx| async move {
        let on_mention = fx.write_skill("quiet", &[("SKILL.md", &md_inject("k", "on-mention"))]);
        rejects(
            approve_injection(&fx, &on_mention).await,
            "does not ask for inject: always",
        );
        rejects(fx.approve(&on_mention).await, "Nothing to approve");
        assert!(!exists(&fx.db_path()));

        let target = fx.in_project("elsewhere.md");
        write(&target, md("outside"));
        let linked = fx.in_project("skills/linked");
        mkdir(&linked);
        symlink(&target, &join(&linked, "SKILL.md"));
        rejects(fx.approve(&linked).await, "symlinked content");
        withheld(fx.injection(&linked, "linked").await);
    });
}

/// `sub.` is a folder of its own to Node; the system alone looks into `sub`.
#[cfg(windows)]
#[test]
fn hashes_a_file_under_the_name_node_gives_it() {
    trial(|fx| async move {
        let dir = fx.write_skill("dotted", &[("SKILL.md", "x")]);
        let folder = join(&dir, "sub.");
        std::fs::create_dir(sb_js::path::named(&folder)).unwrap();
        std::fs::write(sb_js::path::named(&join(&folder, "a.txt")), "dot").unwrap();
        assert!(hash(&dir).await.is_some());
    });
}
