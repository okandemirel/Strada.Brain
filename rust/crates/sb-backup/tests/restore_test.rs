//! Counterparts of the cases of `src/core/database-backup.test.ts` whose subject is a restore.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "common/install.rs"]
mod install;

use std::collections::BTreeMap;
use std::fs;

use install::*;
use sb_backup::manifest::{BACKUP_MANIFEST_FILE, read_backup_manifest};
use sb_backup::restore::RestoredLink;
use sb_backup::run::BackupOptions;
use sb_sqlite::{Connection, MAINTENANCE_LOCK_FILE};
use sb_values::spool::RETAINED_ATTACHMENT_DIR;

fn links_of(links: &[RestoredLink]) -> Vec<(&str, &str, bool)> {
    links
        .iter()
        .map(|l| (l.link.as_str(), l.target.as_str(), l.created))
        .collect()
}

/// A lock whose holder cannot be running.
fn dead_lock(dir: &str) -> String {
    let file = join(&[dir, MAINTENANCE_LOCK_FILE]);
    fs::write(
        &file,
        format!(
            "{{\"pid\":{DEAD_PID},\"startedAtIso\":\"2026-01-01T00:00:00.000Z\",\"purpose\":\"restore\"}}"
        ),
    )
    .unwrap();
    file
}

#[test]
fn restores_an_agentdb_store_moved_to_another_volume_through_its_link_with_the_rest_of_the_archive()
{
    let t = Install::new();
    let volume = t.at("bigvol/agentdb");
    make_dirs(&volume);
    link(&volume, &t.mem("agentdb"));
    seed(&t.mem("agentdb/memory.db"), 6);
    seed(&t.mem("campaigns.db"), 2);
    t.backup();
    assert_eq!(
        t.relatives(),
        [join(&["agentdb/memory.db"]), "campaigns.db".to_owned()]
    );
    seed(&t.mem("agentdb/memory.db"), 3);
    seed(&t.mem("campaigns.db"), 3);

    t.restore().unwrap();
    assert_eq!(count_rows(&t.mem("campaigns.db")), 2);
    assert_eq!(count_rows(&join(&[&volume, "memory.db"])), 6);
    assert!(is_link(&t.mem("agentdb")));
}

#[test]
fn restores_an_attachment_spool_moved_to_another_volume_through_its_link() {
    let t = Install::new();
    let volume = t.at("bigvol/spool");
    make_dirs(&join(&[&volume, "store"]));
    link(&volume, &t.mem(RETAINED_ATTACHMENT_DIR));
    let payload = vec![0x41; 2048];
    let token = join(&[&volume, "store", "token-1"]);
    private_file(&token, &payload);
    seed(&t.mem("campaigns.db"), 2);
    t.backup();
    let relatives: Vec<String> = t
        .manifest()
        .blobs
        .unwrap()
        .iter()
        .map(|b| b.relative.clone())
        .collect();
    assert_eq!(
        relatives,
        [join(&[RETAINED_ATTACHMENT_DIR, "store", "token-1"])]
    );
    remove_file(&token);

    t.restore().unwrap();
    assert_eq!(fs::read(&token).unwrap(), payload);
    assert!(is_link(&t.mem(RETAINED_ATTACHMENT_DIR)));
}

/// The databases the default listing finds, relative to the memory root.
fn listed_in_memory(t: &Install) -> Vec<String> {
    let relative = |f: String| sb_backup::fs_safety::relative(&t.memory, &f);
    list(&t.memory).into_iter().map(relative).collect()
}

#[test]
fn backs_up_a_database_two_linked_trees_reach_once_so_the_restore_does_not_refuse_it_as_named_twice()
 {
    let t = Install::new();
    make_dirs(&t.mem("agentdb"));
    seed(&t.mem("agentdb/memory.db"), 6);
    link(&t.mem("agentdb"), &t.mem("agents/a1"));
    assert_eq!(listed_in_memory(&t), [join(&["agentdb/memory.db"])]);
    t.backup();
    assert_eq!(t.relatives(), [join(&["agentdb/memory.db"])]);
    seed(&t.mem("agentdb/memory.db"), 3);

    t.restore().unwrap();
    assert_eq!(count_rows(&t.mem("agentdb/memory.db")), 6);
}

#[test]
fn backs_up_a_root_reached_under_two_spellings_once() {
    let t = Install::new();
    let alias = t.at("home-alias");
    link(&t.memory, &alias);
    seed(&t.mem("hub-owners.db"), 3);
    let mut options = t.options();
    options.roots.strada_home = Some(alias);
    options.roots.user_home = Some(t.at("absent-home"));
    t.backup_with(&options);
    assert_eq!(t.listed(), ["memory:hub-owners.db"]);
    seed(&t.mem("hub-owners.db"), 2);

    t.restore().unwrap();
    assert_eq!(count_rows(&t.mem("hub-owners.db")), 3);
}

#[test]
fn ends_a_link_cycle_inside_a_memory_tree_listing_each_database_once() {
    let t = Install::new();
    make_dirs(&t.mem("agentdb"));
    seed(&t.mem("agentdb/memory.db"), 1);
    link(&t.mem("agentdb"), &t.mem("agentdb/loop"));
    assert_eq!(listed_in_memory(&t), [join(&["agentdb/memory.db"])]);
}

#[test]
fn carries_a_database_file_linked_into_another_root_once_under_its_real_name_and_restores_it_through_the_link()
 {
    let t = Install::new();
    let user = t.at("user");
    let real = join(&[&user, ".strada", "trusted-skills.db"]);
    let linked = t.home("trusted-skills.db");
    make_dirs(&sb_js::path::dirname(&real));
    seed(&real, 5);
    link(&real, &linked);
    seed(&t.mem("campaigns.db"), 2);
    let mut options: BackupOptions = t.options();
    options.roots.user_home = Some(user);
    t.backup_with(&options);
    assert_eq!(
        t.listed(),
        ["memory:campaigns.db", "user-home:trusted-skills.db"]
    );
    let manifest = t.manifest();
    let entry = manifest.databases.iter().find(|d| d.root == "user-home");
    let links: Vec<(String, String, String)> = entry
        .unwrap()
        .links
        .iter()
        .flatten()
        .map(|l| (l.root.clone(), l.relative.clone(), l.source.clone()))
        .collect();
    assert_eq!(
        links,
        [(
            "strada-home".to_owned(),
            "trusted-skills.db".to_owned(),
            linked.clone()
        )]
    );
    seed(&real, 1);
    seed(&t.mem("campaigns.db"), 1);

    t.restore().unwrap();
    assert_eq!(count_rows(&real), 5);
    assert_eq!(count_rows(&t.mem("campaigns.db")), 2);
    assert!(is_link(&linked));
    assert_eq!(count_rows(&linked), 5);
}

/// The links the manifest's first database carries.
fn first_links(t: &Install) -> Vec<(String, String, String)> {
    let manifest = t.manifest();
    let links = manifest.databases[0].links.iter().flatten();
    links
        .map(|l| (l.root.clone(), l.relative.clone(), l.source.clone()))
        .collect()
}

#[test]
fn carries_the_file_once_whichever_root_lists_it_first_the_links_or_the_targets() {
    let t = Install::new();
    let real = t.mem("hub-owners.db");
    let linked = t.home("hub-owners.db");
    seed(&real, 3);
    link(&real, &linked);
    t.backup();
    assert_eq!(t.listed(), ["memory:hub-owners.db"]);
    assert_eq!(
        first_links(&t),
        [(
            "strada-home".to_owned(),
            "hub-owners.db".to_owned(),
            linked.clone()
        )]
    );
    seed(&real, 2);

    let result = t.restore().unwrap();
    assert_eq!(count_rows(&real), 3);
    assert!(is_link(&linked));
    assert_eq!(
        links_of(&result.links),
        [(linked.as_str(), real.as_str(), false)]
    );
}

#[test]
fn restores_an_agentdb_file_linked_to_another_trees_even_after_the_real_file_is_gone_leaving_the_link_a_link()
 {
    let t = Install::new();
    let real = t.mem("agents/a1/memory.db");
    let linked = t.mem("agentdb/memory.db");
    make_dirs(&sb_js::path::dirname(&real));
    make_dirs(&sb_js::path::dirname(&linked));
    seed(&real, 5);
    link(&real, &linked);
    t.backup();
    assert_eq!(t.relatives(), [join(&["agents/a1/memory.db"])]);
    assert_eq!(
        first_links(&t),
        [(
            "memory".to_owned(),
            join(&["agentdb/memory.db"]),
            linked.clone()
        )]
    );
    remove_file(&real);

    t.restore().unwrap();
    assert_eq!(count_rows(&real), 5);
    assert!(is_link(&linked));
    assert_eq!(count_rows(&linked), 5);
}

/// `hub-owners.db` in the memory root, read through the Strada home.
fn back_up_linked_file(t: &Install) -> (String, String) {
    let real = t.mem("hub-owners.db");
    let linked = t.home("hub-owners.db");
    seed(&real, 3);
    link(&real, &linked);
    t.backup();
    (real, linked)
}

fn puts_the_link_back(disaster: impl FnOnce(&Install)) {
    let t = Install::new();
    let (real, linked) = back_up_linked_file(&t);
    disaster(&t);

    let result = t.restore().unwrap();
    assert_eq!(count_rows(&real), 3);
    assert!(is_link(&linked));
    assert_eq!(count_rows(&linked), 3);
    assert_eq!(
        links_of(&result.links),
        [(linked.as_str(), real.as_str(), true)]
    );
}

#[test]
fn puts_the_link_back_when_both_roots_are_wiped() {
    puts_the_link_back(|t| {
        remove_dir(&t.memory);
        remove_dir(&t.home);
    });
}

#[test]
fn puts_the_link_back_when_only_the_link_is_removed() {
    puts_the_link_back(|t| {
        remove_file(&t.home("hub-owners.db"));
        seed(&t.mem("hub-owners.db"), 4);
    });
}

#[test]
fn puts_the_link_inside_the_roots_the_restore_is_redirected_to() {
    let t = Install::new();
    back_up_linked_file(&t);
    let memory = t.at("new-machine/memory");
    let home = t.at("new-machine/home");

    let result = t.restore_into(&[("memory", &memory), ("strada-home", &home)]);
    let real = join(&[&memory, "hub-owners.db"]);
    let linked = join(&[&home, "hub-owners.db"]);
    assert_eq!(count_rows(&real), 3);
    assert!(is_link(&linked));
    assert_eq!(count_rows(&linked), 3);
    assert_eq!(
        links_of(&result.links),
        [(linked.as_str(), real.as_str(), true)]
    );
}

#[test]
fn puts_an_agentdb_link_back_after_the_memory_root_is_wiped() {
    let t = Install::new();
    let real = t.mem("agents/a1/memory.db");
    let linked = t.mem("agentdb/memory.db");
    make_dirs(&sb_js::path::dirname(&real));
    make_dirs(&sb_js::path::dirname(&linked));
    seed(&real, 5);
    link(&real, &linked);
    t.backup();
    remove_dir(&t.memory);

    t.restore().unwrap();
    assert_eq!(count_rows(&real), 5);
    assert!(is_link(&linked));
    assert_eq!(count_rows(&linked), 5);
}

#[test]
fn refuses_replacing_nothing_when_a_file_of_its_own_now_sits_where_the_link_was() {
    let t = Install::new();
    let (real, linked) = back_up_linked_file(&t);
    remove_file(&linked);
    seed(&linked, 1);
    seed(&real, 4);

    assert_match(
        &t.refusal(),
        r"hub-owners\.db was a symbolic link to .* when it was backed up and is now a file",
    );
    assert_eq!(count_rows(&real), 7);
    assert!(fs::symlink_metadata(&linked).unwrap().is_file());
    assert_eq!(count_rows(&linked), 1);
}

#[test]
fn rolls_back_the_files_and_the_links_it_made_when_a_link_cannot_be_put_back() {
    let t = Install::new();
    let (real, linked) = back_up_linked_file(&t);
    remove_file(&linked);
    seed(&real, 4);
    // Two records of one link: the second cannot be created over the first.
    t.tamper(|m| m.push_copy("databases.0.links", &BTreeMap::new()));

    assert_match(&t.refusal(), "rolled back");
    assert_eq!(count_rows(&real), 7);
    assert!(fs::symlink_metadata(&linked).is_err());
}

#[test]
fn restores_hub_bindings_and_skill_approvals_to_where_the_runtime_reads_them() {
    let t = Install::new();
    sql(
        &t.home("hub-owners.db"),
        &[
            "CREATE TABLE owners (chat TEXT PRIMARY KEY, channel TEXT)",
            "INSERT INTO owners VALUES ('chat-42', 'telegram')",
        ],
    );
    sql(
        &t.home("trusted-skills.db"),
        &[
            "CREATE TABLE trust (project TEXT, skill TEXT, sha256 TEXT)",
            "INSERT INTO trust VALUES ('project-1', 'skill-1', 'deadbeef')",
        ],
    );
    seed(&t.mem("memory.db"), 7);
    let run = t.backup();
    assert_eq!(run.manifest.databases.len(), 3);

    let manifest = t.manifest();
    assert!(exists(&t.dst(BACKUP_MANIFEST_FILE)));
    assert_eq!(manifest.root("memory"), Some(t.memory.as_str()));
    assert_eq!(manifest.root("strada-home"), Some(t.home.as_str()));
    assert_eq!(
        t.relatives(),
        ["hub-owners.db", "memory.db", "trusted-skills.db"]
    );

    let memory = t.at("restored/.strada-memory");
    let home = t.at("restored/.strada");
    let restored = t.restore_into(&[("memory", &memory), ("strada-home", &home)]);
    let mut destinations: Vec<String> = restored
        .databases
        .iter()
        .map(|r| r.destination.clone())
        .collect();
    destinations.sort();
    let mut expected = vec![
        join(&[&home, "hub-owners.db"]),
        join(&[&home, "trusted-skills.db"]),
        join(&[&memory, "memory.db"]),
    ];
    expected.sort();
    assert_eq!(destinations, expected);

    let channel = scalar_text(
        &join(&[&home, "hub-owners.db"]),
        "SELECT channel FROM owners WHERE chat = 'chat-42'",
    );
    assert_eq!(channel, "telegram");
    let digest = scalar_text(
        &join(&[&home, "trusted-skills.db"]),
        "SELECT sha256 FROM trust WHERE project = 'project-1' AND skill = 'skill-1'",
    );
    assert_eq!(digest, "deadbeef");
    assert_eq!(count_rows(&join(&[&memory, "memory.db"])), 7);
}

#[test]
fn restores_to_the_recorded_locations_when_no_override_is_given() {
    let t = Install::new();
    seed(&t.home("hub-owners.db"), 4);
    t.backup();
    remove_file(&t.home("hub-owners.db"));
    let restored = t.restore().unwrap();
    let destinations: Vec<&str> = restored
        .databases
        .iter()
        .map(|r| r.destination.as_str())
        .collect();
    assert_eq!(destinations, [t.home("hub-owners.db")]);
    assert_eq!(count_rows(&t.home("hub-owners.db")), 4);
}

/// `memory.db` backed up at 7 rows, the live file moved on to 12. Returns the member.
fn backup_then_diverge(t: &Install) -> String {
    seed(&t.mem("memory.db"), 7);
    t.backup();
    seed(&t.mem("memory.db"), 5);
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    t.dst("memory/memory_ts.db")
}

#[test]
fn keeps_the_live_database_and_its_rows_when_the_backup_file_is_missing() {
    let t = Install::new();
    let member = backup_then_diverge(&t);
    remove_file(&member);

    assert_match(&t.refusal(), "is missing from the backup");
    assert!(exists(&t.mem("memory.db")));
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
}

#[test]
fn names_the_destination_it_refused_to_replace_and_why() {
    let t = Install::new();
    let member = backup_then_diverge(&t);
    remove_file(&member);
    assert!(t.refusal().contains(&t.mem("memory.db")));
    assert_match(&t.refusal(), "Nothing was replaced");
}

#[test]
fn keeps_the_live_database_and_its_rows_when_the_backup_is_corrupt() {
    let t = Install::new();
    let member = backup_then_diverge(&t);
    // Same length, not a database.
    fs::write(&member, vec![0x41; size(&member) as usize]).unwrap();

    assert_match(
        &t.refusal(),
        "not a usable SQLite database|failed integrity_check|cannot be opened",
    );
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
}

#[test]
fn keeps_the_live_database_when_the_backup_has_been_truncated() {
    let t = Install::new();
    let member = backup_then_diverge(&t);
    fs::write(&member, []).unwrap();

    assert_match(&t.refusal(), "the backup file changed");
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
}

#[cfg(unix)] // only the tests of a directory closed to writes use it
/// Two databases backed up, both moved on since.
fn two_diverged(t: &Install) {
    seed(&t.mem("memory.db"), 3);
    seed(&t.home("hub-owners.db"), 4);
    t.backup();
    seed(&t.mem("memory.db"), 30);
    seed(&t.home("hub-owners.db"), 40);
}

#[cfg(unix)] // Windows' read-only attribute does not stop writes into a directory
#[test]
fn replaces_nothing_when_a_later_destination_cannot_be_written() {
    let t = Install::new();
    two_diverged(&t);

    let refused = {
        let _guard = read_only(&t.home);
        let mut options = t.options_for_restore();
        // The exclusion is taken elsewhere: the subject is a destination.
        options.maintenance_dir = Some(t.at("maint"));
        t.restore_with(options).unwrap_err().to_string()
    };
    assert_match(
        &refused,
        r"while staging the replacements[\s\S]*Nothing was replaced",
    );
    assert_eq!(count_rows(&t.mem("memory.db")), 33);
    assert_eq!(count_rows(&t.home("hub-owners.db")), 44);
    assert!(names(&t.memory).iter().all(|n| !n.contains(".restore-")));
}

#[cfg(unix)] // Windows' read-only attribute does not stop writes into a directory
#[test]
fn puts_back_a_database_it_had_already_replaced_when_a_later_swap_fails() {
    let t = Install::new();
    two_diverged(&t);

    let mut guard = None;
    let refused = {
        let mut make = || {
            guard = Some(read_only(&t.home));
            Ok(())
        };
        let mut options = t.options_for_restore();
        options.maintenance_dir = Some(t.at("maint"));
        options.on_staged = Some(&mut make);
        t.restore_with(options).unwrap_err().to_string()
    };
    drop(guard);
    assert_match(&refused, "rolled back to what it held before");
    assert_eq!(count_rows(&t.mem("memory.db")), 33);
    assert_eq!(count_rows(&t.home("hub-owners.db")), 44);
}

#[test]
fn leaves_no_staging_or_pre_restore_residue_behind_a_restore_that_worked() {
    let t = Install::new();
    seed(&t.mem("memory.db"), 7);
    t.backup();
    seed(&t.mem("memory.db"), 5);

    t.restore().unwrap();
    // Checked before anything opens the file.
    assert_eq!(names(&t.memory), ["memory.db"]);
    assert_eq!(count_rows(&t.mem("memory.db")), 7);
}

#[test]
fn refuses_a_relative_path_that_climbs_out_of_its_root_keeping_the_victims_bytes() {
    let t = Install::new();
    backup_then_diverge(&t);
    let victim = t.at("victim/important.db");
    make_dirs(&t.at("victim"));
    fs::write(
        &victim,
        "a file this backup was never given permission to replace\n",
    )
    .unwrap();
    let before = fs::read(&victim).unwrap();
    t.tamper(|m| m.set("databases.0.relative", "\"../victim/important.db\""));

    let outcome = t.restore().err().map(|e| e.to_string());
    assert_eq!(fs::read(&victim).unwrap(), before);
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    assert_match(&outcome.unwrap(), "outside the root");
}

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
    sb_js::json::stringify(&text.into()).unwrap()
}

#[test]
fn refuses_a_member_path_that_climbs_out_of_the_backup_directory() {
    let t = Install::new();
    backup_then_diverge(&t);
    let foreign = t.at("outside/foreign.db");
    make_dirs(&t.at("outside"));
    seed(&foreign, 3);
    let relative = sb_backup::fs_safety::relative(&t.dest, &foreign);
    let bytes = size(&foreign);
    t.tamper(|m| {
        m.set("databases.0.backup", &quoted(&relative));
        m.set("databases.0.bytes", &bytes.to_string());
    });

    let outcome = t.restore().err().map(|e| e.to_string());
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    assert_match(&outcome.unwrap(), "outside the backup");
}

#[test]
fn refuses_a_manifest_entry_that_is_not_the_shape_an_entry_has() {
    let t = Install::new();
    backup_then_diverge(&t);
    t.tamper(|m| m.set("databases.0.relative", r#"{"escape":"../../victim"}"#));

    let read = read_backup_manifest(&t.dest).unwrap_err().to_string();
    assert_match(&read, "relative");
    assert_match(&t.refusal(), "relative");
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
}

fn refuses_links(links: &str, refusal: &str) {
    let t = Install::new();
    backup_then_diverge(&t);
    t.tamper(|m| m.set("databases.0.links", links));

    let read = read_backup_manifest(&t.dest).unwrap_err().to_string();
    assert_match(&read, refusal);
    assert_match(&t.refusal(), refusal);
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
}

#[test]
fn refuses_an_entry_whose_links_are_not_a_list() {
    refuses_links(r#""../../victim.db""#, "links is not a list");
}

#[test]
fn refuses_an_entry_whose_links_are_a_bare_path() {
    refuses_links(r#"["../../victim.db"]"#, r"links\[0\] is not an object");
}

#[test]
fn refuses_an_entry_whose_links_are_a_link_without_a_root() {
    refuses_links(
        r#"[{"relative":"victim.db","source":"/victim.db"}]"#,
        r"links\[0\]\.root",
    );
}

#[test]
fn refuses_an_entry_whose_links_are_a_link_that_climbs_out_of_its_root() {
    refuses_links(
        r#"[{"root":"memory","relative":"../../victim.db","source":"/v"}]"#,
        r"links\[0\]\.relative .* climbs",
    );
}

#[test]
fn refuses_a_link_reached_through_a_symlink_out_of_its_root_writing_nothing_there() {
    let t = Install::new();
    backup_then_diverge(&t);
    let elsewhere = t.at("elsewhere");
    make_dirs(&elsewhere);
    link(&elsewhere, &t.home("sub"));
    t.tamper(|m| {
        m.set(
            "databases.0.links",
            r#"[{"root":"strada-home","relative":"sub/memory.db","source":"/anywhere"}]"#,
        );
    });

    assert_match(&t.refusal(), "outside the root");
    assert!(names(&elsewhere).is_empty());
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
}

#[test]
fn refuses_a_destination_whose_directory_is_a_symlink_out_of_the_root() {
    let t = Install::new();
    backup_then_diverge(&t);
    let elsewhere = t.at("elsewhere");
    make_dirs(&elsewhere);
    let victim = join(&[&elsewhere, "memory.db"]);
    fs::write(
        &victim,
        "outside the root, reached through a symlink inside it\n",
    )
    .unwrap();
    let before = fs::read(&victim).unwrap();
    link(&elsewhere, &t.mem("sub"));
    t.tamper(|m| m.set("databases.0.relative", "\"sub/memory.db\""));

    let outcome = t.restore().err().map(|e| e.to_string());
    assert_eq!(fs::read(&victim).unwrap(), before);
    assert_match(&outcome.unwrap(), "outside the root");
}

#[test]
fn refuses_a_duplicated_blob_entry_instead_of_deleting_the_live_blob() {
    let t = Install::new();
    let store = t.mem(&format!("{RETAINED_ATTACHMENT_DIR}/store"));
    private_dirs(&store);
    let spool = join(&[&store, "tok-1"]);
    private_file(&spool, &[0x41; 2048]);
    t.backup();
    let live = vec![0x42; 2048];
    private_file(&spool, &live);
    t.tamper(|m| m.push_copy("blobs", &BTreeMap::new()));

    let outcome = t.restore().err().map(|e| e.to_string());
    assert!(exists(&spool));
    assert_eq!(fs::read(&spool).unwrap(), live);
    assert_match(&outcome.unwrap(), "twice");
}

#[test]
fn refuses_a_duplicated_database_entry_instead_of_deleting_the_live_database() {
    let t = Install::new();
    backup_then_diverge(&t);
    t.tamper(|m| m.push_copy("databases", &BTreeMap::new()));

    let outcome = t.restore().err().map(|e| e.to_string());
    assert!(exists(&t.mem("memory.db")));
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    assert_match(&outcome.unwrap(), "twice");
}

#[test]
fn refuses_while_a_connection_is_attached_and_the_live_rows_stay_put() {
    let t = Install::new();
    seed(&t.mem("memory.db"), 7);
    t.backup();
    let live = seed_open(&t.mem("memory.db"), 5);
    assert_eq!(count_rows(&t.mem("memory.db")), 12);

    let outcome = t.restore().err().map(|e| e.to_string());
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    assert_match(&outcome.unwrap(), "still in use");

    drop(live);
    t.restore().unwrap();
    assert_eq!(count_rows(&t.mem("memory.db")), 7);
}

#[test]
fn holds_an_installation_wide_exclusion_so_a_second_restore_cannot_interleave() {
    let t = Install::new();
    seed(&t.mem("memory.db"), 7);
    t.backup();
    seed(&t.mem("memory.db"), 5);

    let mut second = None;
    {
        let mut again = || {
            second = t.restore().err().map(|e| e.to_string());
            Ok(())
        };
        let mut options = t.options_for_restore();
        options.on_staged = Some(&mut again);
        t.restore_with(options).unwrap();
    }
    assert!(matches(&second.unwrap(), "maintenance", "i"));
    assert_eq!(count_rows(&t.mem("memory.db")), 7);
    assert!(!exists(&t.home(MAINTENANCE_LOCK_FILE)));
}

#[test]
fn refuses_an_exclusion_whose_holder_is_no_longer_running_rather_than_racing_to_reclaim_it() {
    let t = Install::new();
    backup_then_diverge(&t);
    dead_lock(&t.home);

    assert_match(&t.refusal(), "NOT reclaimed automatically");
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
}

#[test]
fn refuses_and_the_rows_that_connection_wrote_are_still_there() {
    let t = Install::new();
    backup_then_diverge(&t);

    let mut live: Option<Connection> = None;
    let outcome = {
        let mut attach = || {
            let connection = seed_open(&t.mem("memory.db"), 0);
            insert(&connection, "written after the probe");
            live = Some(connection);
            Ok(())
        };
        let mut options = t.options_for_restore();
        options.on_staged = Some(&mut attach);
        t.restore_with(options).err().map(|e| e.to_string())
    };
    drop(live);

    let message = outcome.unwrap();
    assert_match(&message, "still in use");
    assert!(matches(&message, "nothing was replaced", "i"));
    assert_eq!(count_rows(&t.mem("memory.db")), 13);
    assert!(residue(&t.memory).is_empty());
}

#[test]
fn refuses_instead_of_reclaiming_and_names_the_file_a_human_must_remove() {
    let t = Install::new();
    backup_then_diverge(&t);
    let lock = dead_lock(&t.home);

    let message = t.refusal();
    assert!(message.contains(&lock));
    assert!(matches(&message, "remove", "i"));
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    remove_file(&lock);
    t.restore().unwrap();
    assert_eq!(count_rows(&t.mem("memory.db")), 7);
}

#[test]
fn refuses_and_neither_the_live_database_nor_the_external_one_is_touched() {
    let t = Install::new();
    let member = backup_then_diverge(&t);
    let outside = t.at("outside.db");
    seed(&outside, 1);
    remove_file(&member);
    link(&outside, &member);
    let bytes = size(&outside);
    t.tamper(|m| m.set("databases.0.bytes", &bytes.to_string()));

    assert!(matches(
        &t.refusal(),
        "symbolic link|symlink|outside the backup directory",
        "i"
    ));
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    assert_eq!(count_rows(&outside), 1);
    assert!(residue(&t.memory).is_empty());
}

/// Measured, never assumed.
fn case_insensitive(dir: &str) -> bool {
    let probe = join(&[dir, "case-probe-abc"]);
    fs::write(&probe, "").unwrap();
    let answer = exists(&join(&[dir, "CASE-PROBE-ABC"]));
    remove_file(&probe);
    answer
}

#[test]
fn refuses_a_case_aliased_pair_instead_of_destroying_both_copies() {
    let t = Install::new();
    if !case_insensitive(&t.memory) {
        return; // nothing to alias
    }
    let member = backup_then_diverge(&t);
    // As copyFileSync leaves a file copied onto itself; fs::copy empties it on macOS.
    let bytes = fs::read(&member).unwrap();
    fs::write(t.dst("memory/Memory_ts.db"), bytes).unwrap();
    t.tamper(|m| {
        let changes = BTreeMap::from([
            ("relative", "\"Memory.db\"".to_owned()),
            ("backup", "\"memory/Memory_ts.db\"".to_owned()),
        ]);
        m.push_copy("databases", &changes);
    });

    let message = t.refusal();
    assert!(exists(&t.mem("memory.db")));
    assert_eq!(count_rows(&t.mem("memory.db")), 12);
    assert!(matches(&message, "same file|named twice", "i"));
    assert!(residue(&t.memory).is_empty());
}

#[test]
fn refuses_a_case_aliased_pair_whose_destination_does_not_exist_yet() {
    let t = Install::new();
    if !case_insensitive(&t.memory) {
        return;
    }
    seed(&t.mem("memory.db"), 7);
    t.backup();
    let first = t.dst("memory/memory_ts.db");
    fs::copy(&first, t.dst("memory/fresh_ts.db")).unwrap();
    fs::copy(&first, t.dst("memory/Fresh_ts.db")).unwrap();
    t.tamper(|m| {
        m.set("databases.0.relative", "\"fresh.db\"");
        m.set("databases.0.backup", "\"memory/fresh_ts.db\"");
        let changes = BTreeMap::from([
            ("relative", "\"Fresh.db\"".to_owned()),
            ("backup", "\"memory/Fresh_ts.db\"".to_owned()),
        ]);
        m.push_copy("databases", &changes);
    });

    assert_match(&t.refusal(), "same file on this filesystem");
    assert!(!exists(&t.mem("fresh.db")));
    assert!(residue(&t.memory).is_empty());
}

#[test]
fn stages_each_destination_under_its_own_name() {
    let t = Install::new();
    seed(&t.mem("memory.db"), 3);
    seed(&t.home("hub-owners.db"), 4);
    t.backup();
    seed(&t.mem("memory.db"), 30);

    let mut staged: Vec<String> = Vec::new();
    {
        let mut look = || {
            for dir in [&t.memory, &t.home] {
                staged.extend(names(dir).into_iter().filter(|n| n.contains(".restore-")));
            }
            Ok(())
        };
        let mut options = t.options_for_restore();
        options.on_staged = Some(&mut look);
        t.restore_with(options).unwrap();
    }
    assert_eq!(staged.len(), 2);
    assert_ne!(staged[0], staged[1]);
    assert_eq!(count_rows(&t.mem("memory.db")), 3);
}
