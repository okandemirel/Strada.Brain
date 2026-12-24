//! `src/common/path-containment.test.ts`.

use sb_rt::common::path_containment::{Posix, Win32, is_at_or_inside, is_strictly_inside};

#[test]
fn counts_the_root_itself_as_at_or_inside_and_not_as_strictly_inside() {
    assert!(is_at_or_inside("/p", "/p", &Posix));
    assert!(!is_strictly_inside("/p", "/p", &Posix));
    assert!(is_at_or_inside("/p", "/p/", &Posix));
}

#[test]
fn accepts_a_path_below_the_root() {
    assert!(is_at_or_inside("/p", "/p/a/b.cs", &Posix));
    assert!(is_strictly_inside("/p", "/p/a/b.cs", &Posix));
}

#[test]
fn refuses_a_sibling_that_merely_shares_the_roots_prefix() {
    assert!(!is_at_or_inside("/p", "/pp/a", &Posix));
    assert!(!is_at_or_inside("/p", "/p-old", &Posix));
}

#[test]
fn refuses_a_climb_including_one_hidden_in_a_non_normalised_path() {
    assert!(!is_at_or_inside("/p", "/p/../q", &Posix));
    assert!(!is_at_or_inside("/p", "/", &Posix));
    assert!(!is_at_or_inside("/p/a", "/p", &Posix));
}

#[test]
fn accepts_a_child_whose_name_merely_begins_with_two_dots() {
    assert!(is_at_or_inside("/p", "/p/..cache", &Posix));
    assert!(is_strictly_inside("/p", "/p/..cache/x", &Posix));
}

#[test]
fn works_with_the_filesystem_root_as_the_root() {
    assert!(is_at_or_inside("/", "/anything", &Posix));
    assert!(!is_strictly_inside("/", "/", &Posix));
    assert!(is_at_or_inside("C:\\", "C:\\Users\\x", &Win32));
}

#[test]
fn judges_windows_paths_by_windows_rules_case_both_separators_another_drive() {
    assert!(is_at_or_inside(
        "C:\\Proj",
        "c:\\proj\\Assets\\a.cs",
        &Win32
    ));
    assert!(is_at_or_inside("C:\\Proj", "C:/Proj/Assets/a.cs", &Win32));
    assert!(!is_at_or_inside("C:\\Proj", "D:\\Proj\\a.cs", &Win32));
    assert!(!is_at_or_inside("C:\\Proj", "C:\\Proj2\\a.cs", &Win32));
}
