//! To Windows, and so to its `process.env`, letter case says nothing about a variable's name.

#![cfg(windows)]

use sb_extensions::env::ProcessEnv;

#[test]
fn a_name_is_the_same_in_any_letter_case() {
    let env = ProcessEnv::from_entries(vec![("Path".to_owned(), "old".to_owned())]);
    assert_eq!(env.get("PATH").as_deref(), Some("old"));
    env.set("PATH", "new");
    // The spelling already there stays, and there is one variable.
    assert_eq!(env.entries(), [("Path".to_owned(), "new".to_owned())]);
    env.remove("path");
    assert!(env.entries().is_empty());
}
