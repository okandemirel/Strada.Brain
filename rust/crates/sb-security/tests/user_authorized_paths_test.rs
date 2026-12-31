//! `src/security/user-authorized-paths.test.ts`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sb_js::path;
use sb_log::runtime_paths::home_dir;
use sb_security::security::user_authorized_paths::{
    AuthorizedStore, MAX_AUTHORIZED_CHATS, MAX_AUTHORIZED_PATHS_PER_CHAT,
    extract_user_authorized_paths, is_user_authorized_path, remember_user_authorized_paths,
};

fn extract(message: &str) -> Vec<String> {
    extract_user_authorized_paths(message).unwrap()
}

fn at_home(rest: &str) -> String {
    path::join(&[&home_dir(), rest])
}

/// `path.resolve(p)`: paths come back resolved, and on Windows a rooted `/a/b` is on the current
/// drive.
fn resolved(p: &str) -> String {
    path::resolve(&[p], || {
        std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    })
}

fn allowed(target: &str, authorized: &[String]) -> bool {
    is_user_authorized_path(target, Some(authorized))
}

fn remember(store: &mut AuthorizedStore, key: &str, paths: &[&str]) {
    let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
    remember_user_authorized_paths(store, key, &paths);
}

#[test]
fn takes_the_path_out_of_an_ordinary_sentence() {
    assert_eq!(
        extract("Read the design at /srv/briefs/brief.md and build it"),
        [resolved("/srv/briefs/brief.md")]
    );
}

#[test]
fn does_not_swallow_the_full_stop_that_ends_the_sentence() {
    assert_eq!(
        extract("Build what is in /docs/spec.md."),
        [resolved("/docs/spec.md")]
    );
}

#[test]
fn takes_several_and_each_only_once() {
    let mut found = extract("Compare /a/one.md with /b/two.md, then /a/one.md again");
    found.sort();
    assert_eq!(found, [resolved("/a/one.md"), resolved("/b/two.md")]);
}

#[test]
fn finds_a_quoted_path_spaces_and_all() {
    assert_eq!(
        extract("read \"/a/my file.md\""),
        [resolved("/a/my file.md")]
    );
    assert_eq!(
        extract("read '/a/my file.md' please"),
        [resolved("/a/my file.md")]
    );
    assert_eq!(extract("read `/a/my file.md`"), [resolved("/a/my file.md")]);
}

#[test]
fn authorizes_the_design_document_a_user_names_with_spaces_in_it() {
    let authorized = extract("Read \"/srv/briefs/Orchard Survey Brief.docx\" and build that game.");

    assert!(allowed(
        "/srv/briefs/Orchard Survey Brief.docx",
        &authorized
    ));
    assert!(!allowed("/srv/briefs/Orchard", &authorized));
}

#[test]
fn takes_an_icloud_drive_path_whole() {
    assert_eq!(
        extract("the spec is in \"/Users/o/Library/Mobile Documents/com~apple~CloudDocs/GDD.md\"."),
        [resolved(
            "/Users/o/Library/Mobile Documents/com~apple~CloudDocs/GDD.md"
        )]
    );
}

#[test]
fn reads_a_path_dragged_into_a_terminal_with_its_spaces_escaped() {
    assert_eq!(
        extract("read /srv/briefs/Orchard\\ Survey\\ Brief\\ \\(v2\\).docx and build it"),
        [resolved("/srv/briefs/Orchard Survey Brief (v2).docx")]
    );
}

#[test]
fn expands_a_path_written_from_the_home_directory() {
    assert_eq!(
        extract("read ~/briefs/brief.md"),
        [at_home("briefs/brief.md")]
    );
    assert_eq!(
        extract("read \"~/briefs/My Brief.md\""),
        [at_home("briefs/My Brief.md")]
    );
    // ~user is another account's home; it is not expanded or authorized.
    assert!(extract("read ~bob/brief.md").is_empty());
}

#[test]
fn takes_a_file_url_as_the_path_it_names() {
    let named = resolved("/srv/briefs/My Brief.docx");
    // `pathToFileURL(named).href`.
    let spelled = named.replace('\\', "/").replace(' ', "%20");
    let href = format!("file:///{}", spelled.trim_start_matches('/'));
    assert_eq!(extract(&format!("open {href} please")), [named]);
}

#[test]
fn is_not_thrown_off_by_apostrophes_or_quoted_words() {
    assert_eq!(
        extract("it's the user's doc at /a/b.md, isn't it"),
        [resolved("/a/b.md")]
    );
    assert_eq!(
        extract("call the project \"Fern Brook\" and read /a/b.md"),
        [resolved("/a/b.md")]
    );
}

#[test]
fn finds_nothing_in_a_message_with_no_path() {
    assert!(extract("build me a match-3 game").is_empty());
    assert!(extract("").is_empty());
}

#[test]
fn ignores_a_bare_slash() {
    assert!(extract("use / as the separator").is_empty());
}

fn named_brief() -> Vec<String> {
    extract("read /srv/briefs/brief.md")
}

#[test]
fn allows_exactly_the_named_file() {
    assert!(allowed("/srv/briefs/brief.md", &named_brief()));
}

#[test]
fn refuses_a_sibling_in_the_same_directory() {
    assert!(!allowed("/srv/briefs/secrets.txt", &named_brief()));
}

#[test]
fn refuses_the_directory_that_contains_it() {
    assert!(!allowed("/srv/briefs", &named_brief()));
}

#[test]
fn refuses_a_traversal_that_resolves_elsewhere() {
    assert!(!allowed(
        "/srv/briefs/brief.md/../../.ssh/id_rsa",
        &named_brief()
    ));
    assert!(!allowed("/srv/briefs/../../../etc/passwd", &named_brief()));
}

#[test]
fn refuses_a_path_that_merely_starts_with_the_same_characters() {
    assert!(!allowed("/srv/briefs/brief.md.bak", &named_brief()));
}

#[test]
fn refuses_everything_when_the_user_named_nothing() {
    assert!(!is_user_authorized_path("/etc/passwd", Some(&[])));
    assert!(!is_user_authorized_path("/etc/passwd", None));
}

#[test]
fn matches_an_equivalent_spelling_of_the_same_file() {
    assert!(allowed("/srv/briefs/./brief.md", &named_brief()));
}

#[test]
fn reads_a_tilde_the_way_the_user_meant_it() {
    let from_home = extract("read ~/briefs/brief.md");

    assert!(allowed("~/briefs/brief.md", &from_home));
    assert!(allowed(&at_home("briefs/brief.md"), &from_home));
    assert!(!allowed("~/briefs/other.md", &from_home));
    assert!(!allowed("~/briefs/brief.md/../../.ssh/id_rsa", &from_home));
}

#[test]
fn adds_to_a_chats_paths_without_duplicating_them() {
    let mut store = AuthorizedStore::new();
    remember(&mut store, "chat", &["/a.md"]);
    remember(&mut store, "chat", &["/a.md", "/b.md"]);

    assert_eq!(
        store.get("chat"),
        Some(&vec!["/a.md".to_owned(), "/b.md".to_owned()])
    );
}

#[test]
fn writes_nothing_for_a_message_that_named_nothing() {
    let mut store = AuthorizedStore::new();
    remember(&mut store, "chat", &[]);

    assert!(!store.contains_key("chat"));
}

#[test]
fn keeps_a_bounded_number_of_chats_dropping_the_least_recently_written() {
    let mut store = AuthorizedStore::new();
    for i in 0..=MAX_AUTHORIZED_CHATS + 10 {
        remember(&mut store, &format!("chat-{i}"), &[&format!("/f{i}.md")]);
        if i == MAX_AUTHORIZED_CHATS - 6 {
            remember(&mut store, "chat-0", &["/again.md"]);
        }
    }

    assert_eq!(store.len(), MAX_AUTHORIZED_CHATS);
    assert!(!store.contains_key("chat-1"));
    // Written again late, so it outlived the chats written after it first was.
    assert!(store.contains_key("chat-0"));
    assert!(store.contains_key(&format!("chat-{}", MAX_AUTHORIZED_CHATS + 10)));
}

#[test]
fn keeps_a_bounded_number_of_paths_per_chat_dropping_the_oldest() {
    let mut store = AuthorizedStore::new();
    let many: Vec<String> = (0..MAX_AUTHORIZED_PATHS_PER_CHAT + 5)
        .map(|i| format!("/p{i}.md"))
        .collect();
    remember_user_authorized_paths(&mut store, "chat", &many);

    let kept = store.get("chat").unwrap();
    assert_eq!(kept.len(), MAX_AUTHORIZED_PATHS_PER_CHAT);
    assert!(!kept.contains(&"/p0.md".to_owned()));
    assert!(kept.contains(&format!("/p{}.md", MAX_AUTHORIZED_PATHS_PER_CHAT + 4)));
}
