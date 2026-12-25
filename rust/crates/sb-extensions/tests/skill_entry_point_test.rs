//! `src/skills/skill-entry-point.test.ts`: the trust scan and the loader decide a skill's entry
//! point by one rule, from the directory listing.

use sb_extensions::skills::skill_entry_point::{
    SKILL_ENTRY_POINTS, SkillEntryPointMatch, find_skill_entry_point,
};

fn found(name: &str, exact: bool) -> Option<SkillEntryPointMatch> {
    Some(SkillEntryPointMatch {
        name: name.to_owned(),
        exact,
    })
}

#[test]
fn prefers_the_exact_names_in_loader_order() {
    assert_eq!(SKILL_ENTRY_POINTS, ["index.ts", "index.js"]);
    assert_eq!(
        find_skill_entry_point(&["SKILL.md", "index.js", "index.ts"]),
        found("index.ts", true)
    );
    assert_eq!(
        find_skill_entry_point(&["index.js", "Index.ts"]),
        found("index.js", true)
    );
}

#[test]
fn reports_a_name_that_only_differs_in_case_as_a_non_exact_entry_point() {
    assert_eq!(
        find_skill_entry_point(&["SKILL.md", "Index.js"]),
        found("Index.js", false)
    );
    assert_eq!(
        find_skill_entry_point(&["INDEX.TS"]),
        found("INDEX.TS", false)
    );
    // Letters that upcase onto ASCII (dotless i, long s), as a case-insensitive filesystem
    // compares them.
    assert_eq!(
        find_skill_entry_point(&["\u{131}ndex.js"]),
        found("\u{131}ndex.js", false)
    );
    assert_eq!(
        find_skill_entry_point(&["index.j\u{17f}"]),
        found("index.j\u{17f}", false)
    );
}

#[test]
fn ignores_names_that_are_not_an_entry_point_in_any_case() {
    assert_eq!(find_skill_entry_point::<&str>(&[]), None);
    assert_eq!(
        find_skill_entry_point(&[
            "SKILL.md",
            "index.mjs",
            "index.jsx",
            "my-index.js",
            "index.js.bak"
        ]),
        None
    );
}
